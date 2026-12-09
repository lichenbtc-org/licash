//! `licash-hub`: create, run and watch a Licash hub.

use std::{
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use clap::{Args, Parser, Subcommand, ValueEnum};
use licash::amount::Msat;
use licash::spend::ChainProfile;
use licash_chain_client::Source;
use licash_contracts::hub::Openings;
use licash_hub::{generation::Serving, Fee, Hub, Ledger, Policy, Timing};
use licash_hub_service::{
    announce::announce,
    dashboard, deposit,
    inbox::Inbox,
    lightning,
    notify::{self, Notifier},
    payouts, peer,
    tweaks::{self, Tweaks},
    watch::watch,
    Services,
};
use licash_nostr::Route;

/// The revision the hub tells in its info: this build's
/// (`LICASH_REVISION` at build time) if `tell` and it has one.
fn revision(tell: bool) -> Option<String> {
    if !tell {
        return None;
    }
    let rev = option_env!("LICASH_REVISION")
        .map(str::trim)
        .filter(|rev| !rev.is_empty());
    if rev.is_none() {
        tracing::warn!("--tell-revision: this build has no revision to tell (no LICASH_REVISION)");
    }
    rev.map(str::to_owned)
}

/// The image of the prover machines rented run, of this build's revision
/// (`LICASH_REVISION` at build time, as CI publishes the image, tagged
/// `sha-` and its first 7 digits), if it has one.
fn prover_image() -> Option<String> {
    let rev = option_env!("LICASH_REVISION")?.trim();
    let short = rev.get(..7)?;
    short
        .chars()
        .all(|c| c.is_ascii_hexdigit())
        .then(|| format!("ghcr.io/lichenbtc-org/licash-hub-prover:sha-{short}"))
}
use licash_notify::{Message, Priority, Target};
use licash_tor::{Onion, Tor};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "licash-hub",
    version,
    about = "Create, run and watch a Licash hub"
)]
struct Cli {
    /// The hub's directory: its database `hub.sqlite`, and its seed unless
    /// `--seed` says otherwise.
    #[arg(long, global = true, env = "LICASH_HUB_DATA", default_value = "data")]
    data: PathBuf,
    /// The seed file, the hub's one secret: `<data>/seed` unless given.
    #[arg(long, global = true, env = "LICASH_HUB_SEED")]
    seed: Option<PathBuf>,
    /// Run as a standby of the hub, on a copy of its ledger and without
    /// its seed: with the keys its hub wrote for it (`standby-keys`), it
    /// answers the disputes of the contracts open as `run --respond-only`
    /// does, and no more. It issues no note, opens and takes over no
    /// contract.
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        env = "LICASH_HUB_STANDBY_KEYS",
        conflicts_with = "seed"
    )]
    standby_keys: Option<PathBuf>,
    /// Log lines on stderr as text or JSON, filtered by RUST_LOG.
    #[arg(long, global = true, env = "LICASH_HUB_LOG", value_enum, default_value_t = Log::Text)]
    log: Log,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Notify {
    /// Notify of the hub's events at this Apprise-style URL: gotify://,
    /// tgram://, ntfy://, json:// or apprise:// (see docs/hub.md). Repeat it,
    /// or separate URLs with commas, for more targets.
    #[arg(
        long = "notify",
        value_name = "URL",
        env = "LICASH_HUB_NOTIFY",
        value_delimiter = ',',
        hide_env_values = true
    )]
    urls: Vec<String>,
    /// The name heading notification titles, to tell hubs apart.
    #[arg(long, env = "LICASH_HUB_NAME", default_value = "licash-hub")]
    name: String,
}

impl Notify {
    /// The targets, refused without quoting their URLs, which hold tokens.
    fn targets(&self) -> anyhow::Result<Vec<Target>> {
        self.urls
            .iter()
            .enumerate()
            .filter(|(_, url)| !url.trim().is_empty())
            .map(|(i, url)| {
                url.parse()
                    .with_context(|| format!("notification target {}", i + 1))
            })
            .collect()
    }
}

/// The GPU machines the hub rents to prove (docs/hub.md, "Rented
/// provers").
#[derive(Args)]
struct Rent {
    /// Rent GPU machines on a marketplace to prove when the hub's own
    /// prover is not enough, or not there (docs/hub.md, "Rented
    /// provers"): `<market>=<file>`, the market (clore, vast) and a file
    /// holding its API key. Repeat for several markets: one down or out of
    /// funds, the next rents. The hub then plans each proof as made by its
    /// own prover and by `--rent-machines` rented ones, up within about 45
    /// minutes. A market's account is the hub's alone: a standby has its
    /// own.
    #[arg(
        long = "rent-key",
        value_name = "MARKET=FILE",
        env = "LICASH_HUB_RENT_KEYS",
        value_delimiter = ','
    )]
    rent_keys: Vec<String>,
    /// The most machines rented at once (`--rent-key`): as many proofs as
    /// these make at once, the hub admits and defends. Fixed: the hub
    /// never rents more.
    #[arg(
        long = "rent-machines",
        value_name = "N",
        env = "LICASH_HUB_RENT_MACHINES",
        default_value_t = 1
    )]
    rent_machines: usize,
    /// The most a machine rented may cost, USD an hour.
    #[arg(
        long = "rent-usd-hour",
        value_name = "USD",
        env = "LICASH_HUB_RENT_USD_HOUR",
        default_value_t = 1.0
    )]
    rent_usd_hour: f64,
    /// The GPU models a machine rented may have, parts of their names
    /// (`RTX 4090`) [default: those tested, RTX 3090 and RTX 4090].
    #[arg(
        long = "rent-gpu",
        value_name = "MODEL",
        env = "LICASH_HUB_RENT_GPUS",
        value_delimiter = ','
    )]
    rent_gpus: Vec<String>,
    /// The image machines rented run, apps/hub/Dockerfile's
    /// `prover-worker` [default: ghcr.io/lichenbtc-org/licash-hub-prover
    /// of this build's revision, where it has one].
    #[arg(
        long = "rent-image",
        value_name = "IMAGE",
        env = "LICASH_HUB_RENT_IMAGE"
    )]
    rent_image: Option<String>,
}

/// The chain the hub follows, for locks.
#[derive(Args)]
struct Chain {
    /// Follow Bitcoin at this URL: a node's JSON-RPC,
    /// `http[s]://[user:pass@]host:port[?cookie=PATH]`, or an Esplora API,
    /// `esplora+http[s]://host[:port][/path]`. Without it, locks are refused.
    #[arg(
        long = "chain",
        value_name = "URL",
        env = "LICASH_HUB_CHAIN",
        hide_env_values = true
    )]
    url: Option<String>,
    /// The network the chain must be: bitcoin, regtest, signet or mutinynet.
    #[arg(long, env = "LICASH_HUB_NETWORK", default_value_t = ChainProfile::Core30Mainnet)]
    network: ChainProfile,
    /// Seconds between rounds of the scan and of deposits, below `--max-lag`.
    #[arg(long, env = "LICASH_HUB_CHAIN_POLL", default_value_t = 10,
          value_parser = clap::value_parser!(u64).range(1..))]
    chain_poll: u64,
    /// Index the silent payment tweaks of the chain's blocks, in
    /// `<data>/tweaks.sqlite`, and serve them to light wallets.
    #[arg(long, env = "LICASH_HUB_TWEAKS",
          value_parser = clap::builder::BoolishValueParser::new())]
    tweaks: bool,
    /// The first block to index the tweaks of, when the index is new
    /// [default: the tip]. Delete the index to start from another.
    #[arg(
        long,
        env = "LICASH_HUB_TWEAKS_FROM",
        value_name = "HEIGHT",
        requires = "tweaks"
    )]
    tweaks_from: Option<u32>,
    /// Open recovery contracts with wallets, kept in
    /// `<data>/openings.sqlite`, F funded and signed by the wallet of the
    /// node `--contracts-wallet` names, else `--chain`. On regtest under
    /// the mock authority, a contract there protecting nothing; on signet
    /// under the genuine programs; none elsewhere yet.
    #[arg(long, env = "LICASH_HUB_CONTRACTS",
          value_parser = clap::builder::BoolishValueParser::new())]
    contracts: bool,
    /// Fund and sign contracts with the wallet of the node at this URL, its
    /// JSON-RPC as `--chain` takes it, such as
    /// `http://host:port/wallet/NAME?cookie=PATH`: one apart from the chain
    /// followed, which may be an Esplora API. By default, `--chain`'s.
    #[arg(
        long = "contracts-wallet",
        value_name = "URL",
        env = "LICASH_HUB_CONTRACTS_WALLET",
        hide_env_values = true,
        requires = "contracts"
    )]
    contracts_wallet: Option<String>,
    /// Pay the hub's share of each new contract to a new address of the
    /// wallet of the node at this URL, as `--contracts-wallet` takes one,
    /// rather than of the wallet that funds it: a wallet without private
    /// keys watching a descriptor whose keys are offline, so that what
    /// contracts return at their end is out of this host's reach. Contracts
    /// open before keep the address they were signed with; no contract
    /// opens while this wallet gives no address.
    #[arg(
        long = "contracts-payout-wallet",
        value_name = "URL",
        env = "LICASH_HUB_CONTRACTS_PAYOUT_WALLET",
        hide_env_values = true,
        requires = "contracts"
    )]
    contracts_payout_wallet: Option<String>,
    /// Scale the prover's estimate of each proof by this, as the hub admits
    /// contracts (it opens one only if its prover could prove an exit of
    /// every contract it holds at once, in an assert window) and as it
    /// responds to claims (only to those it can prove in time). Above 1 for
    /// a prover slower than its benchmark, below 1 for one faster: it is
    /// told when proofs count on it. Nothing measures that: a proof not
    /// made in time is a claim paid all it asks.
    #[arg(
        long = "contracts-proof-scale",
        value_name = "FACTOR",
        env = "LICASH_HUB_CONTRACTS_PROOF_SCALE",
        default_value_t = 1.0,
        requires = "contracts"
    )]
    contracts_proof_scale: f64,
    /// Machines rented to prove, if any markets are configured.
    #[command(flatten)]
    rent: Rent,
    /// The most sat a contract protects, its cap, taken down to one a
    /// payout pays exactly. Holders choose theirs from
    /// `--contracts-min-cap` to this, and how long it lasts up to
    /// `--contracts-max-blocks`; a holder's deposit funds her part, the
    /// hub lending the rest as `--contracts-lend` lets it, at
    /// `--contracts-rate`.
    #[arg(
        long = "contracts-max-cap",
        value_name = "SAT",
        env = "LICASH_HUB_CONTRACTS_MAX_CAP",
        default_value_t = licash_contracts::hub::terms::RANGE.max_cap,
        requires = "contracts"
    )]
    contracts_max_cap: u32,
    /// The least sat a contract protects: 131 071 at least, taken up to a
    /// cap a payout pays exactly.
    #[arg(
        long = "contracts-min-cap",
        value_name = "SAT",
        env = "LICASH_HUB_CONTRACTS_MIN_CAP",
        default_value_t = licash_contracts::hub::terms::CAP,
        requires = "contracts"
    )]
    contracts_min_cap: u32,
    /// The most the hub lends of one contract's cap, in sat: the part its
    /// holder does not fund, which the hub locks in it from its wallet
    /// besides its reserve and earns `--contracts-rate` on. None by default
    /// but the few sat (511 at most) that round a holder's part up to a
    /// cap: holders fund their own contracts.
    #[arg(
        long = "contracts-lend",
        value_name = "SAT",
        env = "LICASH_HUB_CONTRACTS_LEND",
        default_value_t = 0,
        requires = "contracts"
    )]
    contracts_lend: u32,
    /// The most the hub lends of all its live contracts' caps together, in
    /// sat: none by default.
    #[arg(
        long = "contracts-lend-total",
        value_name = "SAT",
        env = "LICASH_HUB_CONTRACTS_LEND_TOTAL",
        default_value_t = 0,
        requires = "contracts"
    )]
    contracts_lend_total: u64,
    /// The most blocks a contract a holder chooses lasts: its network's
    /// fewest at least (1 296 on Bitcoin's, 4 032 on Mutinynet). By default
    /// a year of Bitcoin's blocks (about 18 days of Mutinynet's).
    #[arg(
        long = "contracts-max-blocks",
        value_name = "BLOCKS",
        env = "LICASH_HUB_CONTRACTS_MAX_BLOCKS",
        default_value_t = licash_api::YEAR_BLOCKS,
        requires = "contracts"
    )]
    contracts_max_blocks: u32,
    /// What a contract costs over the hub's fee, in millionths of the
    /// part of its cap the hub lends for each year it lasts (52 560
    /// blocks, Mutinynet's 1 051 200): 50 000 is 5% a year, the price of
    /// the hub's own bitcoin locked. Its reserve and fee are not counted.
    #[arg(
        long = "contracts-rate",
        value_name = "PPM",
        env = "LICASH_HUB_CONTRACTS_RATE",
        default_value_t = licash_contracts::hub::terms::RANGE.ppm_year,
        requires = "contracts"
    )]
    contracts_rate: u32,
    /// Likewise, of the part of its cap its holder funds herself: none
    /// by default, her own coin locked for her own notes.
    #[arg(
        long = "contracts-rate-funded",
        value_name = "PPM",
        env = "LICASH_HUB_CONTRACTS_RATE_FUNDED",
        default_value_t = 0,
        requires = "contracts"
    )]
    contracts_rate_funded: u32,
    /// The hub's fee for opening a contract, in sat, besides the holder's
    /// reserve and the rate on its part: what it charges for what it
    /// brings. Past half its
    /// most contracts live, it doubles at each eighth more.
    #[arg(
        long = "contracts-fee",
        value_name = "SAT",
        env = "LICASH_HUB_CONTRACTS_FEE",
        default_value_t = licash_contracts::hub::terms::OPENING_FEE,
        requires = "contracts"
    )]
    contracts_fee: u64,
    /// Open contracts under their holders' own Groth16 setups (docs/sp1.md,
    /// "A setup of her own"), for SAT more than the fee each, unsurcharged:
    /// what keeping and checking hers costs (gigabytes uploaded, hours of
    /// a check, a test proof). A holder pays SAT, a spend of notes to the
    /// hub, before uploading hers: one payment buys one check. Their
    /// setups are kept in `setups/` of the data directory, which a standby
    /// is to have too. None unless set.
    #[arg(
        long = "contracts-own-setup-fee",
        value_name = "SAT",
        env = "LICASH_HUB_CONTRACTS_OWN_SETUP_FEE",
        requires = "contracts"
    )]
    contracts_own_setup_fee: Option<u64>,
    /// The most contracts live at once, signed and not ended or under
    /// way: as many as the hub proves the exits of, all at once, within
    /// an assertion window, twice over. Past half of them its fee doubles
    /// at each eighth more, up to 16 times; at the most, it opens none.
    #[arg(
        long = "contracts-max-live",
        value_name = "N",
        env = "LICASH_HUB_CONTRACTS_MAX_LIVE",
        default_value_t = licash_contracts::hub::MAX_LIVE,
        value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..),
        requires = "contracts"
    )]
    contracts_max_live: usize,
    /// Dispute the claims of up to this many contracts, in all, whose
    /// holders ask it to though they are owed whole: each such dispute is
    /// lost, and pays its claim and the hub's reserve. For tests of
    /// holders' contests, on test networks only (refused on Bitcoin's).
    /// None by default.
    #[cfg(feature = "forced-disputes")]
    #[arg(
        long = "contracts-forced-disputes",
        value_name = "N",
        env = "LICASH_HUB_CONTRACTS_FORCED_DISPUTES",
        default_value_t = 0,
        requires = "contracts"
    )]
    contracts_forced_disputes: u32,
    /// Blocks of work the hub's statement reads on top of a holder's
    /// request's response, in the contracts it quotes from now on: the
    /// work a private chain must carry to fool a proof, so the more value
    /// its contracts protect, the more to ask. From the network's floor
    /// (1 on regtest, 6 on signet) to 144 more; the assertion window and
    /// the shortest contract grow as much, its prover's time unchanged.
    /// By default, the floor.
    #[arg(
        long = "contracts-work-depth",
        value_name = "BLOCKS",
        env = "LICASH_HUB_CONTRACTS_WORK_DEPTH",
        requires = "contracts"
    )]
    contracts_work_depth: Option<u32>,
    /// Blocks the hub has to respond to a holder's request in, at least,
    /// in the contracts it quotes from now on: how long it may be down
    /// before a claim is paid all it asks. Longer for a hub that may be
    /// down a while, shorter to recover holders sooner. 8 to 1 008 (a
    /// week); `--lock-window` must be at least as long. By default its
    /// network's (144 on Bitcoin's and Mutinynet, 12 on signet).
    #[arg(
        long = "contracts-response-window",
        value_name = "BLOCKS",
        env = "LICASH_HUB_CONTRACTS_RESPONSE_WINDOW",
        requires = "contracts"
    )]
    contracts_response_window: Option<u16>,
    /// Blocks from the hub's response to its assertion's deadline, at the
    /// network's floor of work, in the contracts it quotes from now on:
    /// its proof made and its assertion confirmed. More work asked adds
    /// to it. Up to a week of the network's time and its floor of work
    /// (1 014 blocks on Bitcoin's and signet, 20 166 on Mutinynet). By
    /// default its network's (144 on Bitcoin's, 2 880 on
    /// Mutinynet, 48 on signet).
    #[arg(
        long = "contracts-assert-window",
        value_name = "BLOCKS",
        env = "LICASH_HUB_CONTRACTS_ASSERT_WINDOW",
        requires = "contracts"
    )]
    contracts_assert_window: Option<u16>,
    /// Blocks the hub has to answer a holder's challenge of its proof in,
    /// in the contracts it quotes from now on: 2 to 1 008. By default its
    /// network's (144 on Bitcoin's and Mutinynet, 12 on signet).
    #[arg(
        long = "contracts-answer-window",
        value_name = "BLOCKS",
        env = "LICASH_HUB_CONTRACTS_ANSWER_WINDOW",
        requires = "contracts"
    )]
    contracts_answer_window: Option<u16>,
    /// Blocks a holder has to challenge the hub's proof in, in the
    /// contracts it quotes from now on: its network's floor (144) to
    /// 1 008. By default its network's (288 on Bitcoin's and Mutinynet,
    /// 144 on signet).
    #[arg(
        long = "contracts-challenge-window",
        value_name = "BLOCKS",
        env = "LICASH_HUB_CONTRACTS_CHALLENGE_WINDOW",
        requires = "contracts"
    )]
    contracts_challenge_window: Option<u16>,
    #[command(flatten)]
    witnesses: WitnessArgs,
}

/// Whom the hub writes each contract's one-time answers to before it
/// signs them: `--contracts-witnesses none`, or a set and its witnesses.
#[derive(clap::Args, Debug, Clone)]
struct WitnessArgs {
    /// `none`: keep each contract's one-time answers in `hub.sqlite` alone,
    /// on regtest or signet. A restore of it older than an answer, or a
    /// second copy of the hub, may then sign another, which gives the
    /// holder the hub's outputs. Refused on mainnet, and once its contracts
    /// are witnessed.
    #[arg(
        long = "contracts-witnesses",
        value_name = "none",
        env = "LICASH_HUB_CONTRACTS_WITNESSES",
        value_parser = ["none"],
        conflicts_with = "contracts_witness_set",
    )]
    contracts_witnesses: Option<String>,
    /// The id of the set of the hub's contract witnesses
    /// (`licash-witness init`), each named with `--contracts-witness`.
    #[arg(
        long = "contracts-witness-set",
        value_name = "SET_ID",
        env = "LICASH_HUB_CONTRACTS_WITNESS_SET",
        requires = "contracts_witness"
    )]
    contracts_witness_set: Option<String>,
    /// A witness of the set, as `https://host:port#<pin>`, its pin the
    /// SHA-256 of its certificate as `licash-witness show` prints it. The
    /// hub writes each one-time answer to every one before it signs it,
    /// and signs none unless all keep the same: two on mainnet at least,
    /// apart from the hub and from each other. Repeat, or separate with
    /// commas.
    #[arg(
        long = "contracts-witness",
        value_name = "URL#PIN",
        env = "LICASH_HUB_CONTRACTS_WITNESS",
        value_delimiter = ',',
        requires = "contracts_witness_set"
    )]
    contracts_witness: Vec<String>,
}

/// Where the hub's keys come from: its seed, or, for a standby, the keys
/// its hub wrote for it (`--standby-keys`).
#[derive(Clone, Debug)]
enum Keys {
    Seed(PathBuf),
    Standby(PathBuf),
}

impl Keys {
    /// The hub on the ledger at `db`: a standby with a standby's keys.
    fn open(&self, db: &Path, policy: Policy) -> anyhow::Result<Hub> {
        match self {
            Self::Seed(seed) => Hub::open(seed, db, policy).context("open the hub"),
            Self::Standby(keys) => {
                Hub::open_standby(keys, db, policy).context("open the hub's standby")
            }
        }
    }

    /// The key the hub signs what its contract witnesses keep with.
    fn witness_secret(&self) -> anyhow::Result<[u8; 32]> {
        match self {
            Self::Seed(seed) => licash_hub::witness_secret_of(seed),
            Self::Standby(keys) => licash_hub::standby_witness_secret(keys),
        }
        .context("the hub's witness key")
    }

    /// The seed, for `what` a standby never does.
    fn seed(&self, what: &str) -> anyhow::Result<&Path> {
        match self {
            Self::Seed(seed) => Ok(seed),
            Self::Standby(_) => anyhow::bail!(
                "a standby (--standby-keys) does not {what}: that is its hub's, with its seed"
            ),
        }
    }
}

impl WitnessArgs {
    /// The witnesses named, with the hub's witness key of `keys`: none
    /// named is refused, never taken as `none`.
    fn witnesses(&self, keys: &Keys) -> anyhow::Result<licash_contracts::hub::Witnesses> {
        use licash_contracts::hub::Witnesses;
        if self.contracts_witnesses.is_some() {
            return Ok(Witnesses::none());
        }
        let set = self.contracts_witness_set.as_deref().context(
            "contracts need witnesses: --contracts-witness-set and --contracts-witness, or \
             --contracts-witnesses none on regtest or signet",
        )?;
        let set = <[u8; 32]>::try_from(hex::decode(set).unwrap_or_default())
            .map_err(|_| anyhow::anyhow!("--contracts-witness-set: 32 bytes in hex"))?;
        let members = self
            .contracts_witness
            .iter()
            .map(|w| licash_witness::client::Client::parse(w))
            .collect::<anyhow::Result<Vec<_>>>()?;
        Witnesses::of(set, members, keys.witness_secret()?)
    }
}

impl Rent {
    /// What the hub rents to prove, if any markets are configured.
    fn config(
        &self,
        proof_scale: f64,
    ) -> anyhow::Result<Option<licash_contracts::hub::RentConfig>> {
        if self.rent_keys.is_empty() {
            return Ok(None);
        }
        anyhow::ensure!(
            proof_scale >= 1.0,
            "--contracts-proof-scale below 1 counts on machines rented by hand; with \
             --rent-key the hub plans with the machines it rents (--rent-machines) instead"
        );
        let mut keys = Vec::new();
        for spec in &self.rent_keys {
            let (market, file) = spec
                .split_once('=')
                .with_context(|| format!("--rent-key {spec:?}: <market>=<file>"))?;
            let key = std::fs::read_to_string(file)
                .with_context(|| format!("--rent-key: the key file of {market}, {file}"))?;
            keys.push((market.trim().to_owned(), key.trim().to_owned()));
        }
        let image = match (&self.rent_image, prover_image()) {
            (Some(image), _) => image.clone(),
            (None, Some(image)) => image,
            (None, None) => anyhow::bail!(
                "--rent-image: this build has no revision to name the prover's image by"
            ),
        };
        let gpus = match self.rent_gpus.is_empty() {
            true => licash_contracts::hub::RENT_GPUS
                .iter()
                .map(|g| g.to_string())
                .collect(),
            false => self.rent_gpus.clone(),
        };
        let config = licash_contracts::hub::RentConfig {
            keys,
            machines: self.rent_machines,
            usd_hour: self.rent_usd_hour,
            gpus,
            image,
        };
        config.check().context("--rent-key")?;
        Ok(Some(config))
    }
}

impl Chain {
    /// The contract terms holders choose among.
    fn range(&self) -> licash_contracts::hub::terms::Range {
        licash_contracts::hub::terms::Range {
            min_cap: self.contracts_min_cap,
            max_cap: self.contracts_max_cap,
            max_blocks: self.contracts_max_blocks,
            ppm_year: self.contracts_rate,
            ppm_year_funded: self.contracts_rate_funded,
        }
    }

    /// What the hub lends its holders.
    fn lending(&self) -> licash_contracts::hub::terms::Lending {
        licash_contracts::hub::terms::Lending {
            per_contract: self.contracts_lend,
            total: self.contracts_lend_total,
        }
    }

    /// The windows of a recovery without the hub its operator chose.
    fn windows(&self) -> licash_contracts::hub::terms::Windows {
        licash_contracts::hub::terms::Windows {
            response: self.contracts_response_window,
            assert: self.contracts_assert_window,
            answer: self.contracts_answer_window,
            challenge: self.contracts_challenge_window,
        }
    }

    fn source(&self, policy: &Policy) -> anyhow::Result<Option<(Source, ChainProfile, Duration)>> {
        let Some(url) = &self.url else {
            return Ok(None);
        };
        anyhow::ensure!(
            self.chain_poll < policy.timing.max_lag,
            "--chain-poll must be below --max-lag"
        );
        let source = url.parse().context("--chain")?;
        let every = Duration::from_secs(self.chain_poll);
        Ok(Some((source, self.network, every)))
    }
}

/// The hub's announcement on Nostr, for wallets to discover it.
#[derive(Args)]
struct AnnounceArgs {
    /// Announce the hub on this Nostr relay, such as `wss://relay.example`.
    /// Repeat it, or separate relays with commas, for more. Needs
    /// `--announce-url` and `--chain`, whose network it announces.
    #[arg(
        long = "nostr-relay",
        value_name = "URL",
        env = "LICASH_HUB_NOSTR_RELAYS",
        value_delimiter = ','
    )]
    nostr_relays: Vec<String>,
    /// A URL wallets reach the hub at: `https://`, or an onion service's
    /// `http://`. Repeat it, up to 4 with `--onion`'s.
    #[arg(
        long = "announce-url",
        value_name = "URL",
        env = "LICASH_HUB_ANNOUNCE_URLS",
        value_delimiter = ','
    )]
    announce_urls: Vec<String>,
    /// The name the announcement shows.
    #[arg(long = "announce-name", env = "LICASH_HUB_ANNOUNCE_NAME")]
    announce_name: Option<String>,
    /// A Nostr relay of its wallets' mailboxes, named in the hub's info:
    /// where payers send its notes to their payees. Repeat it, or separate
    /// relays with commas, for more; the `--nostr-relay` relays by default.
    #[arg(
        long = "mailbox-relay",
        value_name = "URL",
        env = "LICASH_HUB_MAILBOX_RELAYS",
        value_delimiter = ',',
        value_parser = relay
    )]
    mailbox_relays: Vec<String>,
}

/// A relay's URL, `ws://` or `wss://`.
fn relay(url: &str) -> Result<String, String> {
    let host = url
        .strip_prefix("wss://")
        .or_else(|| url.strip_prefix("ws://"));
    match host {
        Some(host) if !host.is_empty() => Ok(url.to_owned()),
        _ => Err("a relay is at a ws:// or wss:// URL".into()),
    }
}

impl AnnounceArgs {
    /// The relays of its wallets' mailboxes.
    fn mailboxes(&self) -> Vec<String> {
        let relays = match self.mailbox_relays.is_empty() {
            true => &self.nostr_relays,
            false => &self.mailbox_relays,
        };
        relays.iter().filter(|r| !r.is_empty()).cloned().collect()
    }

    /// The relays and the announcement's URLs and name, if it announces:
    /// with `onion`, the onion service's URL is added once it runs.
    fn announcing(self, onion: bool) -> anyhow::Result<Option<Announcing>> {
        let relays: Vec<String> = self
            .nostr_relays
            .into_iter()
            .filter(|r| !r.is_empty())
            .collect();
        let urls: Vec<String> = self
            .announce_urls
            .into_iter()
            .filter(|u| !u.is_empty())
            .collect();
        if relays.is_empty() {
            anyhow::ensure!(urls.is_empty(), "--announce-url needs --nostr-relay");
            return Ok(None);
        }
        // `--onion`'s URL joins them once its service runs.
        if !(onion && urls.is_empty()) {
            check(&urls).context("--announce-url")?;
        }
        Ok(Some(Announcing {
            relays,
            route: Route::Direct,
            urls,
            name: self.announce_name,
        }))
    }
}

/// Whether wallets can use the announced `urls`.
fn check(urls: &[String]) -> anyhow::Result<()> {
    licash_nostr::check_announced(urls)
}

/// Announce through `tor`, and at `onion`'s URL too, if the service
/// announces.
fn announce_over(
    announcing: &mut Option<Announcing>,
    tor: &Tor,
    onion: Option<&Onion>,
) -> anyhow::Result<()> {
    let Some(announcing) = announcing else {
        return Ok(());
    };
    announcing.route = Route::Tor(tor.clone());
    if let Some(onion) = onion {
        announcing.urls.push(onion.url().to_owned());
        check(&announcing.urls).context("--onion")?;
    }
    Ok(())
}

/// The hub's announcement: the relays, how it reaches them, and the URLs
/// and name it announces.
#[derive(Clone)]
struct Announcing {
    relays: Vec<String>,
    route: Route,
    urls: Vec<String>,
    name: Option<String>,
}

/// The fee a hub charges on everything unless told otherwise: a tenth of
/// a sat and a hundredth of a percent of what moves.
const FEE: Fee = Fee {
    base: Msat::from_msat(100),
    ppm: 100,
};

/// And, on a spend or a branch of a lock, a tenth of a sat for each note
/// made for others than the hub.
const OUTPUT_FEE_MSAT: u64 = 100;

/// The least a spend pays in all for the hub to keep its payment unless
/// told otherwise: 2 sat, far below what wallets agree to pay by default,
/// so that a payment to a code is kept, and a flood of tiny ones costs.
const KEEP_MIN_FEE: Msat = Msat::sats(2);
/// The days a payment is kept in the inbox by default: four years.
const KEEP_DAYS: u32 = (licash_api::inbox::DEFAULT_KEPT_FOR / (24 * 60 * 60)) as u32;

/// An amount given in satoshis, with up to three decimals for the
/// millisatoshis below one: `0.1` is 100 msat.
#[derive(Clone, Copy)]
struct Sat(Msat);

impl std::str::FromStr for Sat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        s.parse().map(Sat)
    }
}

impl std::fmt::Display for Sat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = self.0.to_string();
        f.write_str(shown.trim_end_matches(" sat"))
    }
}

/// What the hub charges and the locks it admits.
#[derive(Args)]
struct PolicyArgs {
    /// The fee on each spend, in satoshis, of up to three decimals.
    #[arg(long, env = "LICASH_HUB_SPEND_FEE_BASE", default_value_t = Sat(FEE.base))]
    spend_fee_base: Sat,
    /// The fee on each spend, in parts per million of its inputs.
    #[arg(long, env = "LICASH_HUB_SPEND_FEE_PPM", default_value_t = FEE.ppm, value_parser = ppm())]
    spend_fee_ppm: u64,
    /// The fee in a lock's pay branch, in satoshis, of up to three decimals.
    #[arg(long, env = "LICASH_HUB_LOCK_FEE_BASE", default_value_t = Sat(FEE.base))]
    lock_fee_base: Sat,
    /// The fee in a lock's pay branch, in parts per million of its inputs.
    #[arg(long, env = "LICASH_HUB_LOCK_FEE_PPM", default_value_t = FEE.ppm, value_parser = ppm())]
    lock_fee_ppm: u64,
    /// The fee in a lock's refund branch, in satoshis, of up to three decimals.
    #[arg(long, env = "LICASH_HUB_REFUND_FEE_BASE", default_value_t = Sat(FEE.base))]
    refund_fee_base: Sat,
    /// The fee in a lock's refund branch, in parts per million of its inputs.
    #[arg(long, env = "LICASH_HUB_REFUND_FEE_PPM", default_value_t = FEE.ppm, value_parser = ppm())]
    refund_fee_ppm: u64,
    /// The fee on each note a spend, or a branch of a lock, makes for
    /// others than the hub, in millisatoshis.
    #[arg(long, env = "LICASH_HUB_OUTPUT_FEE_MSAT", default_value_t = OUTPUT_FEE_MSAT)]
    output_fee_msat: u64,
    /// The least a spend pays the hub in all, its fee counted, for the hub
    /// to keep its payment for the payee in its inbox, in satoshis, of up
    /// to three decimals: what prices the inbox against a flood of tiny
    /// payments, without the hub's learning what each pays. One paying
    /// less is released all the same, not kept: its payer mails it or
    /// hands it over. 0 keeps every payment asked.
    #[arg(long, env = "LICASH_HUB_KEEP_MIN_FEE", default_value_t = Sat(KEEP_MIN_FEE))]
    keep_min_fee: Sat,
    /// How long the hub keeps a payment in its inbox, in days, from its
    /// release: it tells its wallets, and forgets what it kept longer, so
    /// that a payer then mails the payment or hands it over.
    #[arg(
        long,
        env = "LICASH_HUB_KEEP_DAYS",
        default_value_t = KEEP_DAYS,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    keep_days: u32,
    /// A lock's expiry, depth and reaction fit within this many blocks of
    /// the scanned tip: how long a lock lives at most. Swap providers read
    /// it as the hub's response window too: with --contracts, the hub
    /// refuses to start with one below its contracts' response window.
    #[arg(long, env = "LICASH_HUB_LOCK_WINDOW", default_value_t = Timing::default().window)]
    lock_window: u32,
    /// Blocks the hub needs to produce and confirm a response.
    #[arg(long, env = "LICASH_HUB_LOCK_REACTION", default_value_t = Timing::default().reaction)]
    lock_reaction: u32,
    /// Least activation depth of a lock. Keep it above 1 on mainnet.
    #[arg(long, env = "LICASH_HUB_LOCK_MIN_DEPTH", default_value_t = Timing::default().min_depth)]
    lock_min_depth: u32,
    /// Blocks from its checkpoint within which a lock is decided.
    #[arg(long, env = "LICASH_HUB_LOCK_MAX_HEADERS", default_value_t = Timing::default().max_headers)]
    lock_max_headers: u32,
    /// Confirmations of a block before it becomes a checkpoint. Wallets
    /// refuse a contract its quote's checkpoint shortens by more than 36
    /// blocks: keep it well below that.
    #[arg(long, env = "LICASH_HUB_CHECKPOINT_BURY", default_value_t = Timing::default().bury)]
    checkpoint_bury: u32,
    /// Seconds after the scan last reached the tip that the hub stops
    /// admitting locks.
    #[arg(long, env = "LICASH_HUB_MAX_LAG", default_value_t = Timing::default().max_lag)]
    max_lag: u64,
}

/// The hub's deposits on Bitcoin.
#[derive(Args)]
struct DepositArgs {
    /// Take deposits on Bitcoin, claiming their coins to this address:
    /// a payment confirmed locks the hub's own notes to its payer.
    #[arg(long, value_name = "ADDRESS", env = "LICASH_HUB_DEPOSIT_SWEEP_ADDRESS")]
    deposit_sweep_address: Option<String>,
    /// The fee on each deposit, in satoshis, paid on top of its notes.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_FEE_BASE",
          default_value_t = deposits().fee.base.sat_ceil())]
    deposit_fee_base: u64,
    /// The fee on each deposit, in parts per million of its notes.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_FEE_PPM", default_value_t = deposits().fee.ppm,
          value_parser = ppm())]
    deposit_fee_ppm: u64,
    /// The least notes a deposit locks, in satoshis.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_MIN", default_value_t = deposits().min)]
    deposit_min: u64,
    /// The most notes a deposit locks, in satoshis.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_MAX", default_value_t = deposits().max)]
    deposit_max: u64,
    /// Confirmations a deposit's payment needs.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_DEPTH", default_value_t = deposits().depth)]
    deposit_depth: u32,
    /// Blocks from a request within which its payment must confirm.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_WINDOW", default_value_t = deposits().window)]
    deposit_window: u32,
    /// Blocks a deposit's notes stay locked to its payer.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_LOCK_BLOCKS", default_value_t = deposits().lock_blocks)]
    deposit_lock_blocks: u32,
    /// Blocks the hub may be down while a deposit is locked.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_DOWNTIME", default_value_t = deposits().downtime)]
    deposit_downtime: u32,
    /// Blocks the hub's claim of a deposit has to confirm in before its
    /// payer may take the coins back.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_SWEEP_BLOCKS", default_value_t = deposits().sweep_blocks)]
    deposit_sweep_blocks: u32,
    /// The least fee rate of claims, in sat/vB, also used while the chain
    /// estimates none.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_MIN_FEE_RATE",
          default_value_t = deposits().min_fee_rate.to_sat_per_vb_ceil(),
          value_parser = clap::value_parser!(u64).range(1..=10_000))]
    deposit_min_fee_rate: u64,
    /// The most deposits asked and not yet paid at once: new ones are
    /// refused past it, never retries or those under way.
    #[arg(long, env = "LICASH_HUB_DEPOSIT_MAX_OPEN", default_value_t = deposits().max_open)]
    deposit_max_open: u32,
}

/// How long a deposit settled waits for its wallet to sign the claim of its
/// coin by the key path, which it asks for once it received its notes,
/// over Tor maybe, before the hub claims it by the script.
const COSIGN_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// The defaults of deposits.
fn deposits() -> deposit::Config {
    deposit::Config::new(bitcoin::ScriptBuf::new())
}

impl DepositArgs {
    /// The gateway's configuration, if the hub takes deposits on `profile`.
    fn config(&self, profile: ChainProfile) -> anyhow::Result<Option<deposit::Config>> {
        let Some(address) = &self.deposit_sweep_address else {
            return Ok(None);
        };
        let network = licash_chain_client::network(profile);
        let address = address
            .parse::<bitcoin::Address<bitcoin::address::NetworkUnchecked>>()
            .context("--deposit-sweep-address")?
            .require_network(network)
            .with_context(|| format!("--deposit-sweep-address: not an address on {profile}"))?;
        let min_fee_rate = bitcoin::FeeRate::from_sat_per_vb(self.deposit_min_fee_rate)
            .context("--deposit-min-fee-rate: too high")?;
        Ok(Some(deposit::Config {
            fee: Fee {
                base: Msat::sats(self.deposit_fee_base),
                ppm: self.deposit_fee_ppm,
            },
            min: self.deposit_min,
            max: self.deposit_max,
            depth: self.deposit_depth,
            window: self.deposit_window,
            lock_blocks: self.deposit_lock_blocks,
            downtime: self.deposit_downtime,
            sweep_blocks: self.deposit_sweep_blocks,
            min_fee_rate,
            max_open: self.deposit_max_open,
            ..deposit::Config::new(address.script_pubkey())
        }))
    }
}

fn ppm() -> clap::builder::RangedU64ValueParser<u64> {
    clap::value_parser!(u64).range(0..=1_000_000)
}

impl PolicyArgs {
    fn policy(&self) -> Policy {
        let fee = |base: Sat, ppm| Fee { base: base.0, ppm };
        Policy {
            spend: fee(self.spend_fee_base, self.spend_fee_ppm),
            lock: fee(self.lock_fee_base, self.lock_fee_ppm),
            refund: fee(self.refund_fee_base, self.refund_fee_ppm),
            output_msat: Msat::from_msat(self.output_fee_msat),
            timing: Timing {
                window: self.lock_window,
                reaction: self.lock_reaction,
                min_depth: self.lock_min_depth,
                max_headers: self.lock_max_headers,
                bury: self.checkpoint_bury,
                max_lag: self.max_lag,
            },
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Log {
    Text,
    Json,
}

/// Who the hub admits deposits and receipts by, behind a proxy.
#[derive(Args)]
struct IngressArgs {
    /// A reverse proxy in front of `--listen` whose `X-Forwarded-For`
    /// the hub believes, as an address or a CIDR block; repeat (or
    /// separate by commas) for more. Deposits and receipts asked and
    /// not paid are bounded by client address: without it, every
    /// client behind the proxy is the proxy's one address. The proxy
    /// must replace the header its clients send, and nothing else may
    /// reach `--listen`.
    #[arg(long = "trusted-proxy", env = "LICASH_HUB_TRUSTED_PROXY",
          value_name = "CIDR", value_delimiter = ',',
          value_parser = licash_serve::trusted_proxy)]
    trusted_proxies: Vec<ipnet::IpNet>,
}

#[derive(Subcommand)]
enum Command {
    /// Create the hub: a fresh seed and an empty ledger. Never replaces
    /// either.
    Init {
        /// The largest denomination, as a power of two.
        #[arg(long, default_value_t = 40, value_parser = clap::value_parser!(u32).range(0..=licash_hub::MAX_POW as i64))]
        max_pow: u32,
    },
    /// Serve the hub's HTTP API until SIGINT or SIGTERM.
    Run {
        #[arg(long, env = "LICASH_HUB_LISTEN", default_value = "127.0.0.1:8338")]
        listen: SocketAddr,
        #[command(flatten)]
        ingress: Box<IngressArgs>,
        #[command(flatten)]
        policy: PolicyArgs,
        #[command(flatten)]
        chain: Box<Chain>,
        #[command(flatten)]
        notify: Notify,
        #[command(flatten)]
        deposits: Box<DepositArgs>,
        #[command(flatten)]
        announce: Box<AnnounceArgs>,
        /// Also serve the API as an onion service of a Tor client of the
        /// hub's own, at the same address on every start (its key in
        /// `<data>/tor`), and announce it, reaching relays through Tor too.
        #[arg(long, env = "LICASH_HUB_ONION",
              value_parser = clap::builder::BoolishValueParser::new())]
        onion: bool,
        /// Whether `--onion`'s service asks its clients for a proof of work
        /// while it is under load, which prices each new circuit to it.
        #[arg(long, env = "LICASH_HUB_ONION_POW", default_value_t = true,
              action = clap::ArgAction::Set,
              value_parser = clap::builder::BoolishValueParser::new())]
        onion_pow: bool,
        /// Run even though own locks of the hub, which it may yet pay, are
        /// backed by no deposit, swap, or Lightning receipt of an earlier
        /// release, it keeps, as
        /// once such a file was restored older than `hub.sqlite`: alerting
        /// the operator, rather than refusing to start.
        #[arg(long, env = "LICASH_HUB_ALLOW_UNBACKED_LOCKS",
              value_parser = clap::builder::BoolishValueParser::new())]
        allow_unbacked_locks: bool,
        /// Tell in `/v1/info` the revision the hub was built of
        /// (`LICASH_REVISION` at build time), beside its name and major
        /// version: off by default, as a revision tells anyone which hubs
        /// a flaw found in it is in.
        #[arg(long, env = "LICASH_HUB_TELL_REVISION",
              value_parser = clap::builder::BoolishValueParser::new())]
        tell_revision: bool,
        /// Notify only of these kinds of event [default: all but locked].
        #[arg(long, value_name = "KIND", env = "LICASH_HUB_NOTIFY_KINDS", value_delimiter = ',',
              value_parser = clap::builder::PossibleValuesParser::new(notify::KINDS))]
        notify_kinds: Vec<String>,
        /// Only answer the disputes of the contracts open, as a standby
        /// copy of the hub: no API but `/health`, no new contract, fold,
        /// deposit, swap, announcement nor onion service. As a
        /// copy runs once another took its contracts over
        /// (`contracts-takeover`). Needs `--contracts` and witnesses.
        #[arg(long, env = "LICASH_HUB_RESPOND_ONLY",
              value_parser = clap::builder::BoolishValueParser::new())]
        respond_only: bool,
    },
    /// Send a test notification to each `--notify` target. Fails if any
    /// target does not take it.
    TestNotify {
        #[command(flatten)]
        notify: Notify,
    },
    /// Check renting machines to prove (`--rent-key`), with no hub
    /// running: each market's key, balance and the offers that fit. With
    /// `--machine`, also rent one, wait for it, probe it over SSH and
    /// release it, for some cents. Fails if no market could rent, or the
    /// machine fails.
    RentTest {
        #[command(flatten)]
        rent: Rent,
        /// Rent a machine and probe it too.
        #[arg(long)]
        machine: bool,
    },
    /// Counts over the ledger, beside the running hub or without it.
    Status {
        #[arg(long)]
        json: bool,
        /// Include internal note and event counts.
        #[arg(long)]
        details: bool,
    },
    /// The spends the ledger retired notes for that a contract's dispute
    /// cannot cite, read-only and of a ledger of this release or the one
    /// before: a claim on Bitcoin of any of their notes goes unanswered and
    /// is paid whole. Run before closing the contracts of an earlier
    /// release. Fails if it finds any.
    Audit {
        #[arg(long)]
        json: bool,
        /// The notes of one spend the contracts' statement reads: their
        /// Base's `max_authorizations`, as quoted.
        #[arg(long, default_value_t = 128)]
        max_authorizations: u64,
    },
    /// An interactive dashboard of the hub's records, beside the running
    /// hub or without it: payments, fees, reserves, contracts, privacy and
    /// health, over a range (30 days at first) against the one before.
    Dashboard {
        #[command(flatten)]
        dashboard: licash_dashboard::Args,
        /// The running hub's URL, asked for its health [default: http://
        /// and `LICASH_HUB_LISTEN`, or 127.0.0.1:8338].
        #[arg(long)]
        url: Option<String>,
        /// The hub's network, for the time blocks take: bitcoin, regtest,
        /// signet or mutinynet.
        #[arg(long, env = "LICASH_HUB_NETWORK", default_value_t = ChainProfile::Core30Mainnet)]
        network: ChainProfile,
    },
    /// Resume the watch over payments out, paused on finding notes
    /// retired that its ledger never issued, beside the running hub (which
    /// resumes within half a minute) or without it. What its ledger shows
    /// now is taken as known: more found later pause again. Look at the
    /// alert and the ledger first: such notes were made with the hub's
    /// seed outside it, unless its ledger was restored from an older copy.
    ResumePayouts,
    /// Mint notes to a wallet of the operator's, such as a swap
    /// provider's, asking the running hub, which mints them fresh as its
    /// own lock, settled. No more, in all, than the hub lent its contracts
    /// whose funding is buried and unspent, unless `--beyond-lent`. Prints
    /// the `licash-wallet lock claim` that takes them.
    Mint {
        /// The address to pay, in hex, as `licash-wallet address` shows.
        #[arg(long)]
        to: String,
        /// How much, in sat.
        #[arg(long)]
        sat: u64,
        /// Mint past what the hub lent, on your word: notes no bitcoin of
        /// the hub's locked in a contract backs.
        #[arg(long)]
        beyond_lent: bool,
        /// How long to wait for the running hub's answer, in seconds.
        #[arg(long, default_value_t = 60)]
        wait: u64,
    },
    /// The x-only public key of the hub's witness key, of its seed, in hex:
    /// what `licash-witness init --hub-key` takes.
    WitnessKey,
    /// Write the keys a standby of this hub runs with (`--standby-keys`),
    /// beside the running hub or with it stopped: its keysets and address,
    /// which it publishes, and its witness key. Whoever holds them with a
    /// copy of `hub.sqlite` answers the contracts' disputes as the hub,
    /// and mints nothing: keep them as you keep that copy.
    StandbyKeys {
        /// The file to write: never over one there.
        out: PathBuf,
    },
    /// Give the hub's contract witnesses, all new, the contracts it opened
    /// before it had them, with the hub stopped: each enrolled, each answer
    /// it signed kept as it signed it, and each it may have signed with
    /// what it no longer knows (marked as about to be signed, nothing
    /// pinned) kept never to be signed. Then the witnesses are sealed and
    /// `hub.sqlite` bound to their set. Run again if it fails; refused on
    /// mainnet, which never runs contracts without witnesses.
    ContractsWitnessImport {
        #[command(flatten)]
        witnesses: WitnessArgs,
        /// The hub's network: bitcoin, regtest, signet or mutinynet.
        #[arg(long, env = "LICASH_HUB_NETWORK")]
        network: ChainProfile,
    },
    /// Take the contracts over for this copy of the hub, on the copy that
    /// is to open contracts from now on: the next epoch, kept by every
    /// witness, naming this copy (its id in `<data>/contracts-instance`,
    /// never to be backed up or copied). Every other copy then opens no
    /// contract and serves no wallet, and answers the disputes of those
    /// open, as each may. Fails, taking nothing, where a witness cannot be
    /// reached; where one is of an earlier release, upgrade it and run
    /// again.
    ContractsTakeover {
        #[command(flatten)]
        witnesses: WitnessArgs,
    },
    /// Make this copy of `hub.sqlite` the one that serves wallets, with
    /// the hub stopped and its seed: a copy restored or moved here, which
    /// `run` holds to responding only, as a ledger older than the one last
    /// served, or a second one beside it, would take again the notes spent
    /// since. Only once this copy is the newest, and every other is
    /// stopped for good: those keep serving where they started.
    LedgerPromote,
    /// The hub's events as JSON lines, oldest first.
    Events {
        /// Only events after this sequence number.
        #[arg(long, default_value_t = 0)]
        after: u64,
        /// At most this many events, or per poll with `--follow`.
        #[arg(long, default_value_t = 100)]
        limit: u32,
        /// Keep printing new events as they come.
        #[arg(long)]
        follow: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    logging(cli.log);
    let structured = matches!(cli.log, Log::Json);
    match command(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.downcast_ref::<Restore>().is_some() => {
            tracing::warn!("{e}");
            ExitCode::from(Restore::CODE)
        }
        Err(e) => {
            if structured {
                tracing::error!("{e:#}");
            } else {
                eprintln!("error: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

fn logging(format: Log) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(match format {
            Log::Text => "info,licash_wallet=warn,nostr_sdk=off",
            Log::Json => "info",
        })
    });
    let logs = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(std::io::stderr);
    match format {
        Log::Text => logs.without_time().with_target(false).init(),
        Log::Json => logs.json().init(),
    }
}

fn command(cli: Cli) -> anyhow::Result<()> {
    let db = cli.data.join("hub.sqlite");
    // Whatever the command: files of an earlier layout are never read, nor
    // replaced.
    licash_store::refuse_legacy(
        &cli.data,
        &[
            "deposits.sqlite",
            "lightning.sqlite",
            "inbox.sqlite",
            "openings.sqlite",
            "responses.sqlite",
        ],
        "hub.sqlite",
    )?;
    let keys = match cli.standby_keys {
        Some(keys) => Keys::Standby(keys),
        None => Keys::Seed(cli.seed.unwrap_or_else(|| cli.data.join("seed"))),
    };
    match cli.command {
        Command::Init { max_pow } => {
            let seed = keys.seed("create a hub")?;
            init(&cli.data, seed, &db, max_pow, cli.log)
        }
        Command::Run {
            listen,
            ingress,
            policy,
            chain,
            notify,
            deposits,
            announce,
            onion,
            onion_pow,
            allow_unbacked_locks,
            tell_revision,
            notify_kinds,
            respond_only,
        } => {
            // Held, not asked: told, as its operator must promote it.
            let asked = respond_only || matches!(keys, Keys::Standby(_));
            let respond_only = match responding_only(respond_only, &chain, &keys, &cli.data)? {
                Some(why) => {
                    tracing::warn!("responding only: {why}");
                    true
                }
                None => false,
            };
            let keeping = licash_api::inbox::Terms {
                min_fee: policy.keep_min_fee.0,
                kept_for: i64::from(policy.keep_days) * 24 * 60 * 60,
            };
            let policy = policy.policy();
            let lock_window = policy.timing.window;
            let (indexing, tweaks_from) = (chain.tweaks, chain.tweaks_from);
            let contracting = chain.contracts;
            let response_poll = Duration::from_secs(chain.chain_poll);
            let range = chain.range();
            let lending = chain.lending();
            let max_live = chain.contracts_max_live;
            #[cfg(feature = "forced-disputes")]
            let forced_disputes = chain.contracts_forced_disputes;
            let proof_scale = chain.contracts_proof_scale;
            anyhow::ensure!(
                chain.rent.rent_keys.is_empty() || contracting,
                "--rent-key rents machines to prove contracts' disputes: with --contracts"
            );
            let renting = chain.rent.config(chain.contracts_proof_scale)?;
            let work_depth = chain.contracts_work_depth;
            let windows = chain.windows();
            let witnessing = chain.witnesses.clone();
            let opening_fee = chain.contracts_fee;
            let own_setup_fee = chain.contracts_own_setup_fee;
            let wallet = match (&chain.contracts_wallet, &chain.url) {
                (Some(url), _) => Some(url.parse::<Source>().context("--contracts-wallet")?),
                (None, Some(url)) if contracting && url.starts_with("esplora+") => anyhow::bail!(
                    "opening contracts (--contracts) on an Esplora API needs --contracts-wallet, a node's JSON-RPC"
                ),
                (None, _) => None,
            };
            let payout_wallet = match &chain.contracts_payout_wallet {
                Some(url) => {
                    anyhow::ensure!(
                        !url.trim_start().starts_with("esplora+"),
                        "--contracts-payout-wallet: a node's JSON-RPC, not an Esplora API"
                    );
                    Some(url.parse::<Source>().context("--contracts-payout-wallet")?)
                }
                None => None,
            };
            let chain = chain.source(&policy)?;
            anyhow::ensure!(
                !indexing || chain.is_some(),
                "indexing tweaks (--tweaks) needs --chain"
            );
            anyhow::ensure!(
                !contracting || chain.is_some(),
                "opening contracts (--contracts) needs --chain"
            );
            let depositing = match &chain {
                Some(_) if respond_only => None,
                // Polling the chain as often as the hub follows it.
                Some((source, profile, every)) => deposits.config(*profile)?.map(|config| {
                    let config = deposit::Config {
                        poll: *every,
                        ..config
                    };
                    (source.clone(), *profile, config)
                }),
                None => {
                    anyhow::ensure!(
                        deposits.deposit_sweep_address.is_none(),
                        "taking deposits (--deposit-sweep-address) needs --chain"
                    );
                    None
                }
            };
            let relays = announce.mailboxes();
            let onion = onion && !respond_only;
            let mut announcing = match respond_only {
                true => None,
                false => (*announce).announcing(onion)?,
            };
            anyhow::ensure!(
                announcing.is_none() || chain.is_some(),
                "announcing on Nostr (--nostr-relay) needs --chain"
            );
            let swaps_dir = cli.data.join("swaps");
            if !respond_only {
                check_swaps_idle(&swaps_dir)?;
            }
            let targets = notify.targets()?;
            // Before the hub opens, so that new targets hear of its start.
            let notifier = if targets.is_empty() {
                None
            } else {
                let cursors = cli.data.join("notify.json");
                let notifier = Notifier::new(&db, &notify.name, targets, &cursors, notify_kinds)
                    .context("set up notifications")?;
                Some(notifier)
            };
            let hub = Arc::new(keys.open(&db, policy)?);
            match respond_only {
                // Bound now, should it be new, as it serves wallets.
                false => hub
                    .bind(&db)
                    .context("bind the ledger to its data directory")?,
                true if asked => {}
                true => {
                    if let Serving::Held(why) = licash_hub::generation::serving(&db)? {
                        let message = format!("responding only: {why}");
                        if let Err(e) = hub.alert(&message) {
                            tracing::error!("notifying an alert: {e:#}");
                        }
                    }
                }
            }
            if respond_only {
                // What its gateways and swaps owe is collected by the copy
                // that leads, if one does: told, as no one here does.
                let owed = [
                    check_swaps_idle(&swaps_dir),
                    check_gateway_idle(&hub, &db, false),
                    check_gateway_idle(&hub, &db, true),
                ];
                for e in owed.into_iter().filter_map(Result::err) {
                    let message = format!(
                        "responding only, this copy collects nothing it is owed: {e:#}. The copy \
                         that leads must have them done before their locks expire"
                    );
                    tracing::error!("{message}");
                    if let Err(e) = hub.alert(&message) {
                        tracing::error!("notifying an alert: {e:#}");
                    }
                }
            } else {
                check_gateway_idle(&hub, &db, false)?;
                if depositing.is_none() {
                    check_gateway_idle(&hub, &db, true)?;
                }
            }
            // Paused as it was when the hub stopped, before anything is paid.
            let guard = payouts::Guard::open(&cli.data);
            let deposits = match depositing {
                Some((source, profile, config)) => {
                    let deposits =
                        deposit::Gateway::open(hub.clone(), source, profile, config, &db)
                            .context("open the deposits")?
                            .wait_for_cosigned_sweeps(COSIGN_GRACE);
                    Some(Arc::new(deposits))
                }
                None => None,
            };
            peer::coordinate(deposits.as_ref(), &cli.data);
            let tweaks = match indexing {
                true => {
                    let path = cli.data.join("tweaks.sqlite");
                    let index = Tweaks::open(&path).context("open the tweak index")?;
                    Some(Arc::new(index))
                }
                false => None,
            };
            let inbox = Inbox::open(&db, keeping).context("open the inbox")?;
            let inbox = Some(Arc::new(inbox));
            let runtime = tokio::runtime::Runtime::new()?;
            let _entered = runtime.enter();
            let contracts = match (contracting, &chain) {
                (true, Some((source, _, _))) => {
                    let keyset = hub.issuing();
                    let wallet = wallet.unwrap_or_else(|| source.clone());
                    let witnesses = witnessing.witnesses(&keys)?;
                    let opening = Openings::with_wallet(
                        &cli.data,
                        source.clone(),
                        wallet,
                        keyset.clone(),
                        range,
                    );
                    let openings = runtime.block_on(opening).context("open the contracts")?;
                    let count = witnesses.count();
                    runtime
                        .block_on(openings.witnessed_by(witnesses))
                        .context("the contracts' witnesses")?;
                    match count {
                        0 => tracing::warn!(
                            "contracts without witnesses (--contracts-witnesses none): a \
                             restore of hub.sqlite older than an answer, or a second copy of \
                             the hub, may sign another"
                        ),
                        n => tracing::info!(witnesses = n, "contracts witnessed"),
                    }
                    // Before the lock window is checked against its
                    // response window.
                    openings
                        .choose_windows(windows)
                        .context("--contracts-*-window")?;
                    openings
                        .check_lock_window(lock_window)
                        .context("--lock-window")?;
                    openings.warn_if_short(lock_window, policy.timing.reaction);
                    if let Some(payout) = payout_wallet {
                        runtime
                            .block_on(openings.pay_out_to(payout))
                            .context("--contracts-payout-wallet")?;
                    }
                    openings.limit_live(max_live);
                    #[cfg(feature = "forced-disputes")]
                    if forced_disputes > 0 {
                        runtime
                            .block_on(openings.dispute_on_request(forced_disputes))
                            .context("--contracts-forced-disputes")?;
                        tracing::warn!(
                            forced_disputes,
                            "disputing the claims of contracts their holders ask to, each lost: a test hub"
                        );
                    }
                    openings.lend(lending);
                    openings.charge_opening(opening_fee);
                    if let Some(fee) = own_setup_fee {
                        openings
                            .open_own_setups(fee)
                            .context("--contracts-own-setup-fee")?;
                    }
                    openings
                        .check_own_setups()
                        .context("the contracts under their holders' own setups")?;
                    if let Some(depth) = work_depth {
                        openings.ask_work(depth).context("--contracts-work-depth")?;
                    }
                    openings
                        .scale_proofs(proof_scale)
                        .context("--contracts-proof-scale")?;
                    // Machines rented to prove: before the alerts, which
                    // its own prover's not being ready then is not.
                    if let Some(config) = renting {
                        runtime
                            .block_on(openings.rent_provers(config))
                            .context("--rent-key")?;
                    }
                    // What each holder agrees to pay at most from now on.
                    openings.charging(hub.info().policy.fees());
                    // Holders' exits are played as they come: the hub
                    // decides each claim against its ledger, and proves
                    // what it answers.
                    licash_hub_service::answer_from(&openings, hub.clone());
                    // Contracts open on its lock checkpoints, so that every
                    // later lock is judged on their chain.
                    licash_hub_service::open_on_lock_checkpoints(&openings, hub.clone());
                    // The deposits her reserve returns to, bound to her
                    // contract, where the hub takes deposits (none from
                    // the slim graph, which holds no reserve of hers).
                    match &deposits {
                        Some(deposits) => {
                            licash_hub_service::close_with_deposits(&openings, deposits.clone())
                        }
                        None if respond_only || !openings.quotes_holder_reserve() => {}
                        None => tracing::warn!(
                            "contracts are on and deposits are not (--deposit-sweep-address): no \
                             contract of the graph quoted opens, for none has a deposit to return \
                             its holder's reserve to"
                        ),
                    }
                    // Its prover not ready, failing or short of time, a
                    // notification.
                    let notify = hub.clone();
                    openings.alert_with(Arc::new(move |message| {
                        if let Err(e) = notify.alert(message) {
                            tracing::error!("notifying an alert: {e:#}");
                        }
                    }));
                    // A standby leaves each step to a live hub until
                    // halfway through its window, and stops for a newer
                    // copy of its ledger where its own is older than that.
                    if matches!(keys, Keys::Standby(_)) {
                        openings.defer_as_standby();
                    }
                    tracing::info!(
                        mock = openings.advertise().mock,
                        ?range,
                        "opening contracts"
                    );
                    Some(openings)
                }
                _ => {
                    match licash_contracts::hub::signed(&cli.data) {
                        Ok(0) => {}
                        Ok(signed) => tracing::warn!(
                            signed,
                            "contracts signed in the hub's database, and --contracts is off"
                        ),
                        Err(e) => tracing::warn!("the contracts in the hub's database: {e:#}"),
                    }
                    None
                }
            };
            // Their holders agreed to what it charged then, and no more.
            match licash_contracts::hub::opened_for_less(&cli.data, &hub.info().policy.fees()) {
                Ok(0) => {}
                Ok(contracts) => tracing::warn!(
                    contracts,
                    "contracts were opened while the hub charged less: their holders pay it nothing more until they agree to its fees now"
                ),
                Err(e) => tracing::warn!("the fees kept in the hub's database: {e:#}"),
            }
            let tor = match onion {
                true => Some(Tor::new(&cli.data.join("tor")).context("a Tor client")?),
                false => None,
            };
            // Once the files of what backs them are open, and up to date.
            // Responding only, it pays no lock: it says so, and answers.
            check_backed(&hub, &cli.data, allow_unbacked_locks || respond_only)?;
            // Minting is the hub's with its seed, and leading.
            let minter = match (&keys, respond_only) {
                (Keys::Seed(seed), false) => Some(licash_hub_service::minting::Minter::new(
                    hub.clone(),
                    &cli.data,
                    licash_hub::mint_key_of(seed).context("the hub's key to mint with")?,
                    contracts.clone(),
                )),
                _ => None,
            };
            let announced = announcing.as_ref().map(|a| a.urls.clone());
            let urls = Arc::new(std::sync::RwLock::new(announced.unwrap_or_default()));
            // Sweeping idle openings and playing exits as they come.
            let responding = contracts.clone().map(|c| (c, response_poll));
            let services = Services {
                deposits: deposits.clone(),
                tweaks: tweaks.clone(),
                inbox,
                relays,
                contracts,
                urls: urls.clone(),
                ingress: Arc::new(licash_hub_service::Ingress::new(ingress.trusted_proxies)),
                revision: revision(tell_revision),
            };
            let router = match respond_only {
                true => licash_hub_service::responding(hub.clone()),
                false => licash_hub_service::router(hub.clone(), services),
            };
            // Served until the hub stops.
            let _onion = match &tor {
                Some(tor) if onion => {
                    let onion = tor.serve("licash-hub", router.clone(), onion_pow)?;
                    tracing::info!(url = onion.url(), "serving as an onion service");
                    announce_over(&mut announcing, tor, Some(&onion))?;
                    let mut urls = urls
                        .write()
                        .map_err(|_| anyhow::anyhow!("the URLs' lock"))?;
                    if !urls.iter().any(|url| url == onion.url()) {
                        urls.push(onion.url().to_owned());
                    }
                    Some(onion)
                }
                _ => None,
            };
            let tasks = Tasks {
                contracts: responding,
                respond_only,
                chain,
                notifier,
                guard,
                deposits,
                announcing,
                tweaks: tweaks.map(|index| (index, tweaks_from)),
                minter,
            };
            let serving = serve(hub, router, listen, policy, tasks);
            runtime.block_on(serving)
        }
        Command::TestNotify { notify } => test_notify(&notify),
        Command::RentTest { rent, machine } => rent_test(&cli.data, &rent, machine),
        Command::Status { json, details } => status(&db, json, details),
        Command::Audit {
            json,
            max_authorizations,
        } => audit(&db, json, max_authorizations),
        Command::ResumePayouts => resume_payouts(&cli.data),
        Command::Mint {
            to,
            sat,
            beyond_lent,
            wait,
        } => {
            let seed = keys.seed("mint")?;
            mint(&cli.data, seed, &to, sat, beyond_lent, wait)
        }
        Command::WitnessKey => {
            let secret = keys.witness_secret()?;
            println!("{}", hex::encode(licash_witness::public_key(&secret)?));
            Ok(())
        }
        Command::StandbyKeys { out } => {
            let seed = keys.seed("write a standby's keys")?;
            licash_hub::write_standby_keys(seed, &db, &out).context("write the standby's keys")?;
            println!(
                "Wrote {}: the hub's witness key and what it publishes of itself. With a copy \
                 of hub.sqlite it answers the contracts' disputes as the hub.",
                out.display()
            );
            Ok(())
        }
        Command::ContractsWitnessImport { witnesses, network } => {
            anyhow::ensure!(
                network != ChainProfile::Core30Mainnet,
                "an import is refused on mainnet: its contracts are witnessed from the first"
            );
            anyhow::ensure!(db.exists(), "no hub at {}", db.display());
            anyhow::ensure!(
                witnesses.contracts_witnesses.is_none(),
                "an import is into witnesses: --contracts-witness-set and --contracts-witness"
            );
            keys.seed("import contracts into witnesses")?;
            // Held until the import is done: no hub signs beside it.
            let _stopped = licash_hub::stopped(&db)?;
            let witnesses = witnesses.witnesses(&keys)?;
            let runtime = tokio::runtime::Runtime::new()?;
            let imported = runtime.block_on(witnesses.import(&cli.data))?;
            println!(
                "enrolled {} contracts, kept {} answers signed and {} never to be signed; sealed",
                imported.enrolled, imported.answers, imported.burnt
            );
            Ok(())
        }
        Command::ContractsTakeover { witnesses } => {
            anyhow::ensure!(db.exists(), "no hub at {}", db.display());
            anyhow::ensure!(
                witnesses.contracts_witnesses.is_none(),
                "a takeover is kept by witnesses: --contracts-witness-set and --contracts-witness"
            );
            keys.seed("take the contracts over")?;
            let witnesses = witnesses.witnesses(&keys)?;
            let runtime = tokio::runtime::Runtime::new()?;
            let epoch = runtime.block_on(witnesses.take_over(&cli.data))?;
            println!(
                "took the contracts over at epoch {epoch}: every other copy of the hub answers \
                 their disputes only"
            );
            Ok(())
        }
        Command::LedgerPromote => {
            let seed = keys.seed("promote a ledger")?;
            licash_hub::generation::promote(seed, &db).context("promote the ledger")?;
            println!(
                "{} serves wallets from {} from its next start. Keep every other copy of the \
                 hub stopped: those serve where they started.",
                db.display(),
                cli.data.display()
            );
            Ok(())
        }
        Command::Dashboard {
            dashboard,
            url,
            network,
        } => show(&cli.data, network, dashboard, url),
        Command::Events {
            after,
            limit,
            follow,
        } => events(&db, after, limit, follow),
    }
}

fn init(data: &Path, seed: &Path, db: &Path, max_pow: u32, log: Log) -> anyhow::Result<()> {
    let mut dir = std::fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.create(data)
        .with_context(|| format!("create {}", data.display()))?;
    Hub::init(seed, db, max_pow).context("create the hub")?;
    if matches!(log, Log::Json) {
        tracing::info!(db = %db.display(), seed = %seed.display(), max_pow, "hub created: keep a copy of the seed");
    } else {
        eprintln!("Hub created. Back up {}.", seed.display());
    }
    Ok(())
}

/// Refuse to run while the swap provider an earlier release ran in `dir`,
/// if any, has swaps into the hub under way: the notes the hub locked for
/// them are backed once the provider claims the clients' locks, which this
/// release, running none, would not. Read only: an idle one is left as it
/// is, its notes for the operator to take on.
fn check_swaps_idle(dir: &Path) -> anyhow::Result<()> {
    licash_store::refuse_legacy(dir, &["swaps.sqlite", "contracts.sqlite"], "wallet.sqlite")?;
    let wallet = dir.join("wallet.sqlite");
    if !wallet.exists() {
        return Ok(());
    }
    let open = licash_swaps::own_under_way(&wallet).with_context(|| {
        format!(
            "cannot establish that the swaps of {} are done",
            wallet.display()
        )
    })?;
    anyhow::ensure!(
        open == 0,
        "{open} swaps into the hub are under way in {}, and hubs of this release provide no \
         swaps: run the release before it, with --swaps, until they are done",
        wallet.display()
    );
    tracing::warn!(
        file = %wallet.display(),
        "the hub provides no swaps: the notes of the wallet its provider left are taken on \
         by running a swap provider (licash-swaps) on it"
    );
    Ok(())
}

/// Backing on disk is not enough: a disabled gateway cannot collect it.
/// Read without creating or upgrading anything: a gateway that never ran in
/// the hub's database `db` has nothing to collect. Open records alone cost no
/// notes, except when a crash left their own lock recorded only in the hub.
/// The Lightning gateway is never on: hubs of this release run none, and
/// what one of an earlier release owes is followed by that release.
fn check_gateway_idle(hub: &Hub, db: &Path, deposits: bool) -> anyhow::Result<()> {
    let (component, table, flag, remedy) = if deposits {
        (
            "deposits",
            "deposits",
            "--deposit-sweep-address",
            "enable --deposit-sweep-address to follow them",
        )
    } else {
        (
            "lightning",
            "lightning_receipts",
            "the Lightning gateway (--lnd)",
            "this release runs none: run the release before it, with --lnd, until they are done",
        )
    };
    let check = || -> anyhow::Result<(usize, usize)> {
        // A payment out still pending keeps its lock from a refund until
        // the gateway learns how it ended. In the hub's own schema, so
        // whether or not the gateway's tables were made.
        let forwarding = match deposits {
            true => 0,
            false => hub.forwards()?.len(),
        };
        let Some(conn) = peer::reader(db, component)? else {
            return Ok((forwarding, 0));
        };
        // A deposit bound to a contract is a promise of months: owed, though
        // nothing is paid to it yet. None where the table was never made.
        let bound: std::collections::HashSet<[u8; 32]> = match deposits {
            true => conn
                .prepare("SELECT hash FROM deposit_closes WHERE contract IS NOT NULL")
                .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
                .unwrap_or_default(),
            false => Default::default(),
        };
        let mut stmt = conn.prepare(&format!("SELECT hash, lock, state, done_at FROM {table}"))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, [u8; 32]>(0)?,
                r.get::<_, Option<Vec<u8>>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?;
        let (mut required, mut open) = (forwarding, 0);
        for row in rows {
            let (hash, lock, state, done) = row?;
            let owes = match state.as_str() {
                "locked" => true,
                "settled" => deposits && done.is_none(),
                "canceled" => false,
                "open" => {
                    open += 1;
                    lock.is_some()
                        || bound.contains(&hash)
                        || hub
                            .own_lock_of(&hash)?
                            .is_some_and(|l| l.settled != Some(licash_hub::Settled::Refund))
                }
                other => anyhow::bail!("unknown {table} state {other}"),
            };
            required += usize::from(owes);
        }
        Ok((required, open))
    };
    let (required, open) = check().with_context(|| {
        format!(
            "{flag} is off: cannot establish that the {component} are idle in {}",
            db.display()
        )
    })?;
    anyhow::ensure!(
        required == 0,
        "{flag} is off but {required} obligations in {} still need it; {remedy}",
        db.display()
    );
    if open > 0 {
        tracing::warn!(file = %db.display(), open, "{flag} is off: open payments wait for its gateway");
    }
    Ok(())
}

/// Refuse to run, unless `allow`ed, while own locks of `hub` it may yet pay
/// are backed by no deposit, Lightning receipt or swap under way in `data`:
/// each was recorded before its lock, so such a record was lost, or the
/// swap provider's file restored older than `hub.sqlite` (the deposits and
/// receipts are in it, restored as one), and the hub would pay the notes it
/// locked without collecting what was paid for them. Allowed, the operator
/// is alerted. Opens no file while no own lock is live.
fn check_backed(hub: &Hub, data: &Path, allow: bool) -> anyhow::Result<()> {
    let live = hub.live_own_locks().context("read the hub's own locks")?;
    if live.is_empty() {
        return Ok(());
    }
    let hashes: Vec<[u8; 32]> = live
        .iter()
        .filter_map(|lock| Some(*lock.proposal.lock()?.terms().hash()))
        .collect();
    let db = data.join("hub.sqlite");
    let swaps = data.join("swaps").join("wallet.sqlite");
    let mut backed = std::collections::HashSet::new();
    let mut unreadable = Vec::new();
    let mut read = |path: &Path, found: Result<_, String>| match found {
        Ok(found) => backed.extend(found),
        Err(e) => unreadable.push(format!("{} ({e})", path.display())),
    };
    let held = deposit::Gateway::holding(&db, &hashes).map_err(|e| e.to_string());
    read(&db, held);
    let held = lightning::holding(&db, &hashes).map_err(|e| e.to_string());
    read(&db, held);
    let held = licash_swaps::backing_own(&swaps, &hashes).map_err(|e| e.to_string());
    read(&swaps, held);
    // Minted on the operator's word, which the ledger keeps.
    let minted: Result<std::collections::HashSet<_>, _> = hashes
        .iter()
        .filter_map(|hash| match hub.minted(hash) {
            Ok(minted) => minted.map(|_| Ok(*hash)),
            Err(e) => Some(Err(e.to_string())),
        })
        .collect();
    read(&db, minted);
    let unbacked: Vec<String> = live
        .iter()
        .filter_map(|lock| {
            let terms = lock.proposal.lock()?.terms();
            if backed.contains(terms.hash()) {
                return None;
            }
            let amount: Msat = lock
                .proposal
                .outputs()
                .iter()
                .map(|o| o.denomination())
                .sum();
            Some(format!(
                "lock {} under hash {}, {amount}, expiring at {}",
                hex::encode(lock.proposal.id().as_bytes()),
                hex::encode(terms.hash()),
                terms.expiry()
            ))
        })
        .collect();
    if unbacked.is_empty() {
        return Ok(());
    }
    let mut message = format!(
        "{} own locks of the hub, which it may yet pay, are backed by no deposit, Lightning \
         receipt or swap under way in {}: {}. Restore hub.sqlite and \
         swaps/wallet.sqlite as recent as each other.",
        unbacked.len(),
        data.display(),
        unbacked.join("; ")
    );
    if !unreadable.is_empty() {
        message.push_str(&format!(" Unreadable: {}.", unreadable.join(", ")));
    }
    anyhow::ensure!(
        allow,
        "{message} Or run with --allow-unbacked-locks, to pay them unbacked."
    );
    hub.alert(&message).context("alert the operator")?;
    Ok(())
}

/// What runs beside the API, if configured.
struct Tasks {
    /// The contracts, their exits played every so often.
    contracts: Option<(Arc<Openings>, Duration)>,
    /// Whether it only answers their disputes: opening none, it leaves
    /// openings to the copy that leads, and follows no leadership.
    respond_only: bool,
    chain: Option<(Source, ChainProfile, Duration)>,
    notifier: Option<Notifier>,
    /// The watch over the hub's payments out.
    guard: Arc<payouts::Guard>,
    deposits: Option<Arc<deposit::Gateway>>,
    announcing: Option<Announcing>,
    /// With the first block to index if the index is new.
    tweaks: Option<(Arc<Tweaks>, Option<u32>)>,
    /// What mints the operator's asks (`licash-hub mint`).
    minter: Option<licash_hub_service::minting::Minter>,
}

async fn serve(
    hub: Arc<Hub>,
    router: axum::Router,
    listen: SocketAddr,
    policy: Policy,
    tasks: Tasks,
) -> anyhow::Result<()> {
    let Tasks {
        contracts,
        respond_only,
        chain,
        notifier,
        guard,
        deposits,
        announcing,
        tweaks,
        minter,
    } = tasks;
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("listen on {listen}"))?;
    tracing::debug!(policy = %serde_json::to_string(&policy)?, "hub policy");
    // Said plainly: the defaults charge, which a hub upgraded from one that
    // charged nothing unless told to should see.
    let said = |fee: Fee| format!("{} + {} ppm", fee.base, fee.ppm);
    tracing::info!(
        spend = %said(policy.spend),
        lock = %said(policy.lock),
        refund = %said(policy.refund),
        output_msat = policy.output_msat.msat(),
        "charging fees"
    );
    tracing::info!("serving at {}", listener.local_addr()?);
    let notifying = notifier.clone().map(|notifier| {
        tracing::info!(
            "notifications enabled ({} targets)",
            notifier.targets().len()
        );
        tokio::spawn(notifier.run(hub.clone()))
    });
    // What the hub can't do without: one stopping stops it.
    let mut critical = Critical::default();
    let standby = contracts.as_ref().map(|(openings, _)| openings.clone());
    if let Some((openings, every)) = contracts {
        if !respond_only {
            critical.spawn(
                "the idle openings' sweeper",
                openings.clone().sweep_every_minute(),
            );
            // Superseded, it stops: started again, it responds only.
            let (leading, notify) = (openings.clone(), hub.clone());
            critical.spawn("the lead of the contracts", async move {
                let epoch = leading.lead_until_superseded(LEADERSHIP).await;
                let message = superseded(epoch);
                tracing::error!("{message}");
                let _ = tokio::task::spawn_blocking(move || notify.alert(&message)).await;
            });
        }
        critical.spawn("the contracts' responder", openings.respond_every(every));
    }
    if let (Some((source, network, every)), Some((index, from))) = (&chain, tweaks) {
        let notify = hub.clone();
        let alert = move |message: &str| {
            let (hub, message) = (notify.clone(), message.to_owned());
            tokio::task::spawn_blocking(move || {
                if let Err(e) = hub.alert(&message) {
                    tracing::error!("notifying an alert: {e:#}");
                }
            });
        };
        let indexing = tweaks::index(index, source.clone(), *network, from, *every, alert);
        critical.spawn("the tweaks' index", indexing);
    }
    match chain {
        Some((source, network, every)) => {
            critical.spawn(
                "the chain's watch",
                watch(hub.clone(), source, network, every),
            );
        }
        None => tracing::warn!("following no chain (--chain): locks are refused"),
    }
    if guard.paused() {
        tracing::error!(
            "the watch over payments out is paused (payouts.json): notes were retired that the \
             ledger never issued. `licash-hub resume-payouts` resumes it"
        );
    }
    critical.spawn("the watch over payments out", guard.run(hub.clone()));
    // Not critical: an ask it fails is answered so, and asked again.
    let _minting = minter.map(|minter| tokio::spawn(minter.run()));
    if let Some(deposits) = deposits {
        tracing::info!("taking deposits on Bitcoin");
        critical.spawn("the deposits", deposits.run());
    }
    let announcing = announcing.map(|a| {
        let (relays, urls) = (a.relays.join(", "), a.urls.join(", "));
        tracing::debug!(%relays, %urls, "announcement configuration");
        tracing::info!("announcing on Nostr");
        tokio::spawn(announce(hub.clone(), a.relays, a.route, a.urls, a.name))
    });
    // Stopped by a signal, or by a critical task's end: then with an
    // error, for the hub's supervisor (its container's restart policy) to
    // start it again. Dropped, the others are aborted.
    let (tell, mut told) = tokio::sync::oneshot::channel();
    let stop = async move {
        tokio::select! {
            () = shutdown() => {}
            why = critical.stopped() => {
                tracing::error!("stopping: {why}");
                let _ = tell.send(why);
            }
        }
    };
    // Each request knows its peer: deposits and receipts are capped by its
    // address, or its client's behind a trusted proxy
    // (licash_hub_service::AdmissionSource).
    licash_serve::listen(listener, router, stop).await;
    if let Some(task) = announcing {
        task.abort();
    }
    // A standby stopping for a newer ledger is started again at once: not
    // a stop to tell of.
    let restore = standby.is_some_and(|openings| openings.stale());
    if let (Some(notifying), Some(notifier)) = (notifying, notifier) {
        // Events not yet sent go out after the next start.
        notifying.abort();
        if !restore {
            notifier.stopped().await;
        }
    }
    if let Ok(why) = told.try_recv() {
        if restore {
            return Err(Restore.into());
        }
        anyhow::bail!("{why}");
    }
    tracing::info!("stopped");
    Ok(())
}

/// A standby stopped for its ledger to be restored from the hub's newest
/// replica, then started again: exit code [`Restore::CODE`].
#[derive(Debug)]
struct Restore;

impl Restore {
    /// `EX_TEMPFAIL`: to be started again, not a failure.
    const CODE: u8 = 75;
}

impl std::fmt::Display for Restore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the standby's ledger is older than a contract's step: stopped, for hub.sqlite to \
             be restored from the hub's newest replica and the standby started again"
        )
    }
}

impl std::error::Error for Restore {}

/// How often a hub that opens contracts asks its witnesses whether another
/// copy took them over.
const LEADERSHIP: Duration = Duration::from_secs(60);

/// What a hub superseded at `epoch` tells its operator.
fn superseded(epoch: u64) -> String {
    format!(
        "another copy of the hub took the contracts over (epoch {epoch}): this one now only \
         answers their disputes, serving no wallet, until it takes them back \
         (licash-hub contracts-takeover)"
    )
}

/// Why `run` responds only, if it does: asked (`respond_only`, or a
/// standby's keys, which do no more: refused without contracts and
/// witnesses), its ledger a copy not promoted
/// ([`licash_hub::generation`]), or another copy of the hub took the
/// contracts over, as its witnesses say. Not known (a witness unreachable),
/// it responds only if it last saw itself superseded
/// ([`licash_contracts::hub::superseded`]), else runs as asked: as its
/// witnesses unreachable stop its signing anyway.
fn responding_only(
    respond_only: bool,
    chain: &Chain,
    keys: &Keys,
    data: &Path,
) -> anyhow::Result<Option<String>> {
    use licash_contracts::hub::Leadership;
    let witnessed = chain.contracts && chain.witnesses.contracts_witness_set.is_some();
    if matches!(keys, Keys::Standby(_)) {
        anyhow::ensure!(
            witnessed,
            "a standby (--standby-keys) answers the contracts' disputes beside the copy that \
             leads: it needs --contracts and their witnesses"
        );
        return Ok(Some(
            "a standby, without the hub's seed (--standby-keys)".into(),
        ));
    }
    if respond_only {
        anyhow::ensure!(
            witnessed,
            "--respond-only answers the contracts' disputes beside the copy that leads: it \
             needs --contracts and their witnesses"
        );
        return Ok(Some("asked (--respond-only)".into()));
    }
    if let Serving::Held(why) = licash_hub::generation::serving(&data.join("hub.sqlite"))? {
        return Ok(Some(why));
    }
    if !witnessed {
        return Ok(None);
    }
    let witnesses = chain.witnesses.witnesses(keys)?;
    let asked = tokio::runtime::Runtime::new()?.block_on(witnesses.leadership(data));
    Ok(match asked {
        Ok(Leadership::Superseded(epoch)) => Some(superseded(epoch)),
        Ok(Leadership::Unfenced | Leadership::Leads(_)) => None,
        Err(e) => {
            tracing::warn!("which copy of the hub leads, not known: {e:#}");
            licash_contracts::hub::superseded(data)?.map(superseded)
        }
    })
}

/// The tasks the hub can't serve without, each looping for as long as it
/// runs: one that returns or panics stops the hub.
#[derive(Default)]
struct Critical {
    set: tokio::task::JoinSet<()>,
    names: std::collections::HashMap<tokio::task::Id, &'static str>,
}

impl Critical {
    fn spawn(
        &mut self,
        name: &'static str,
        task: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        let id = self.set.spawn(task).id();
        self.names.insert(id, name);
    }

    /// Why the first of them stopped; pending forever if none runs.
    async fn stopped(&mut self) -> String {
        let name = |id| self.names.get(&id).copied().unwrap_or("a task");
        match self.set.join_next_with_id().await {
            None => std::future::pending().await,
            Some(Ok((id, ()))) => format!("{} stopped", name(id)),
            Some(Err(e)) if e.is_panic() => format!("{} panicked", name(e.id())),
            Some(Err(e)) => format!("{} was cancelled", name(e.id())),
        }
    }
}

fn mint(
    data: &Path,
    seed: &Path,
    to: &str,
    sat: u64,
    beyond_lent: bool,
    wait: u64,
) -> anyhow::Result<()> {
    use licash_hub_service::minting::{ask, Answer, Request};
    let bytes = hex::decode(to.trim()).context("an address is hex")?;
    let to = licash::address::Address::from_bytes(&bytes).context("not an address")?;
    anyhow::ensure!(sat > 0, "nothing to mint");
    let key = licash_hub::mint_key_of(seed).context("the hub's seed")?;
    let request = Request::new(&key, &to, Msat::sats(sat), beyond_lent);
    match ask(data, &request, Duration::from_secs(wait))? {
        Answer::Minted {
            lock,
            preimage,
            msat,
        } => {
            println!(
                "Minted {}. Its wallet takes it with:",
                Msat::from_msat(msat)
            );
            println!("licash-wallet lock claim --hub <this hub's URL> {lock} {preimage}");
            Ok(())
        }
        Answer::Refused { why } => anyhow::bail!("the hub minted nothing: {why}"),
    }
}

fn resume_payouts(data: &Path) -> anyhow::Result<()> {
    let (paused, now) = payouts::resume(data)?;
    match paused {
        Some(why) => println!("The watch over payments out resumed. It was paused: {why}."),
        None => println!("The watch over payments out was not paused."),
    }
    for e in &now.baseline {
        println!(
            "known: {} notes of {} of keyset {} retired beyond those issued",
            e.notes, e.denom, e.keyset
        );
    }
    println!(
        "A running hub takes this within {} s.",
        payouts::EVERY.as_secs()
    );
    Ok(())
}

/// `rent-test`: the programs probed for are the genuine ones (signet's).
fn rent_test(data: &Path, rent: &Rent, machine: bool) -> anyhow::Result<()> {
    let config = rent
        .config(1.0)?
        .context("no market to test: give --rent-key <market>=<file>")?;
    let trust = licash_contracts::trust(ChainProfile::Core30Signet)?;
    let mut programs = vec![trust.program];
    programs.extend(trust.chained);
    tokio::runtime::Runtime::new()?.block_on(licash_contracts::hub::rent_test(
        data,
        &config,
        &programs,
        machine,
        &|line| println!("{line}"),
    ))
}

fn test_notify(notify: &Notify) -> anyhow::Result<()> {
    let targets = notify.targets()?;
    anyhow::ensure!(!targets.is_empty(), "no target: give --notify URL");
    let client = licash_notify::client()?;
    let message = notify::titled(
        &notify.name,
        Message::new(
            Priority::Normal,
            "Test",
            "Notifications of this hub reach you here.",
        ),
    );
    let failed = tokio::runtime::Runtime::new()?.block_on(async {
        let mut failed = 0;
        for target in &targets {
            match target.send(&client, &message).await {
                Ok(()) => println!("sent    {target}"),
                Err(e) => {
                    println!("failed  {target}: {e:#}");
                    failed += 1;
                }
            }
        }
        failed
    });
    anyhow::ensure!(failed == 0, "{failed} of {} targets failed", targets.len());
    Ok(())
}

async fn shutdown() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
        tokio::select! {
            _ = interrupt => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = interrupt.await;
    tracing::info!("stopping: finishing the requests in flight");
}

fn show(
    data: &Path,
    network: ChainProfile,
    args: licash_dashboard::Args,
    url: Option<String>,
) -> anyhow::Result<()> {
    // Blocks are told in the time of its network's.
    licash_dashboard::set_block_seconds(network.block_seconds());
    let url = url.unwrap_or_else(|| {
        let listen = std::env::var("LICASH_HUB_LISTEN");
        format!("http://{}", listen.as_deref().unwrap_or("127.0.0.1:8338"))
    });
    let probe = licash_dashboard::Probe::new(&url, licash_hub_service::HEALTH)?;
    let data = data.to_owned();
    args.run(move || dashboard::report(&data, Some(&probe)))
}

fn audit(db: &Path, json: bool, max_authorizations: u64) -> anyhow::Result<()> {
    let found = licash_hub::uncitable(db, max_authorizations).context("audit the ledger")?;
    if json {
        println!("{}", serde_json::to_string(&found)?);
    } else if found.is_empty() {
        println!("Every spend the ledger retired notes for can be cited.");
    } else {
        for spend in &found {
            println!("{} ({} notes): {}", spend.proposal, spend.notes, spend.why);
        }
    }
    anyhow::ensure!(
        found.is_empty(),
        "{} spends no dispute can cite: a claim of any of their notes is paid whole",
        found.len()
    );
    Ok(())
}

fn status(db: &Path, json: bool, details: bool) -> anyhow::Result<()> {
    let stats = Ledger::open(db).context("read the hub")?.stats()?;
    if json {
        println!("{}", serde_json::to_string(&stats)?);
        return Ok(());
    }
    // What it earned first, then what it did.
    let n = |v: u64| licash_dashboard::grouped(v as i64);
    let mut rows = vec![
        ("income", licash_notify::msat(stats.income)),
        ("payments", format!("{} released", n(stats.released))),
        ("locks", format!("{} open", n(stats.open_locks))),
    ];
    if details {
        rows.extend([
            ("offers", n(stats.offers)),
            ("all locks", n(stats.locks)),
            (
                "notes",
                format!(
                    "{} issued, {} spent, {} unlinked",
                    n(stats.issued),
                    n(stats.spent),
                    n(stats.unlinked)
                ),
            ),
            ("events", n(stats.events)),
        ]);
    }
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    for (name, value) in rows {
        println!("{name:<width$}  {value}");
    }
    Ok(())
}

fn events(db: &Path, mut after: u64, limit: u32, follow: bool) -> anyhow::Result<()> {
    let ledger = Ledger::open(db).context("read the hub")?;
    let mut out = std::io::stdout().lock();
    loop {
        let page = ledger.events(after, limit)?;
        for event in &page {
            let printed =
                writeln!(out, "{}", serde_json::to_string(event)?).and_then(|()| out.flush());
            match printed {
                // The reader is gone, as `events --follow | head` leaves it.
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
                printed => printed?,
            }
            after = event.seq;
        }
        if !follow {
            return Ok(());
        }
        if page.is_empty() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{responding_only, Cli, Command, Critical, Keys};

    #[tokio::test]
    async fn the_first_critical_task_to_stop_or_panic_is_named() {
        let mut critical = Critical::default();
        critical.spawn("forever", std::future::pending());
        critical.spawn("the watch", async {});
        assert_eq!(critical.stopped().await, "the watch stopped");
        critical.spawn("the responder", async { panic!("a bug") });
        assert_eq!(critical.stopped().await, "the responder panicked");
        let waited = tokio::time::timeout(std::time::Duration::from_millis(50), critical.stopped());
        assert!(waited.await.is_err(), "the one that runs on stopped");
    }

    fn mailboxes(args: &[&str]) -> Vec<String> {
        let cli = Cli::try_parse_from([&["licash-hub", "run"], args].concat()).unwrap();
        match cli.command {
            Command::Run { announce, .. } => announce.mailboxes(),
            _ => unreachable!(),
        }
    }

    /// Contracts are of terms holders choose, a deposit funding her part,
    /// the hub lending none of the rest by default, at 5% a year of what
    /// it lends.
    #[test]
    fn contracts_are_chosen_within_a_range_at_five_percent_lent_none() {
        let range = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["licash-hub", "run"], args].concat()).unwrap();
            match cli.command {
                Command::Run { chain, .. } => (chain.range(), chain.lending()),
                _ => unreachable!(),
            }
        };
        let chosen = range(&["--contracts"]).0;
        assert_eq!(
            (
                chosen.min_cap,
                chosen.max_cap,
                chosen.max_blocks,
                chosen.ppm_year,
                chosen.ppm_year_funded
            ),
            (131_071, 33_554_431, licash_api::YEAR_BLOCKS, 50_000, 0)
        );
        assert_eq!(range(&["--contracts"]).1, Default::default());
        // Without contracts, the defaults are not an error.
        range(&[]);
        let (set, lends) = range(&[
            "--contracts",
            "--contracts-min-cap",
            "1048575",
            "--contracts-max-cap",
            "2097151",
            "--contracts-rate",
            "10000",
            "--contracts-lend",
            "500000",
            "--contracts-lend-total",
            "5000000",
        ]);
        assert_eq!(
            (set.min_cap, set.max_cap, set.ppm_year),
            (1_048_575, 2_097_151, 10_000)
        );
        assert_eq!((lends.per_contract, lends.total), (500_000, 5_000_000));
        // Set without contracts: refused, as before.
        let refused = Cli::try_parse_from(["licash-hub", "run", "--contracts-max-cap", "2097151"]);
        assert!(refused.is_err());
    }

    /// The inbox keeps a payment four years unless the operator chooses
    /// otherwise, and never for no time.
    #[test]
    fn the_inbox_keeps_payments_four_years_unless_chosen() {
        let days = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["licash-hub", "run"], args].concat()).unwrap();
            match cli.command {
                Command::Run { policy, .. } => policy.keep_days,
                _ => unreachable!(),
            }
        };
        assert_eq!(days(&[]), 1461);
        assert_eq!(days(&["--keep-days", "1"]), 1);
        for zero in ["0", "-1"] {
            let refused = Cli::try_parse_from(["licash-hub", "run", "--keep-days", zero]);
            assert!(refused.is_err(), "{zero}");
        }
    }

    /// A recovery's windows are the network's unless the operator chooses
    /// them, each on its own, and only with contracts.
    #[test]
    fn a_recoverys_windows_are_the_networks_unless_chosen() {
        let windows = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["licash-hub", "run"], args].concat()).unwrap();
            match cli.command {
                Command::Run { chain, .. } => chain.windows(),
                _ => unreachable!(),
            }
        };
        assert_eq!(windows(&["--contracts"]), Default::default());
        let chosen = windows(&[
            "--contracts",
            "--contracts-response-window",
            "288",
            "--contracts-assert-window",
            "432",
            "--contracts-answer-window",
            "288",
            "--contracts-challenge-window",
            "144",
        ]);
        assert_eq!(
            chosen,
            licash_contracts::hub::terms::Windows {
                response: Some(288),
                assert: Some(432),
                answer: Some(288),
                challenge: Some(144),
            }
        );
        let one = windows(&["--contracts", "--contracts-answer-window", "6"]);
        assert_eq!((one.answer, one.response), (Some(6), None));
        for flag in [
            "--contracts-response-window",
            "--contracts-assert-window",
            "--contracts-answer-window",
            "--contracts-challenge-window",
        ] {
            assert!(Cli::try_parse_from(["licash-hub", "run", flag, "144"]).is_err());
            // Past what a window's blocks are counted in.
            let long = Cli::try_parse_from(["licash-hub", "run", "--contracts", flag, "65536"]);
            assert!(long.is_err(), "{flag}");
        }
    }

    /// A hub tells its revision only if asked to.
    #[test]
    fn a_hub_tells_its_revision_only_if_asked() {
        let told = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["licash-hub", "run"], args].concat()).unwrap();
            match cli.command {
                Command::Run { tell_revision, .. } => tell_revision,
                _ => unreachable!(),
            }
        };
        assert!(!told(&[]));
        assert!(told(&["--tell-revision"]));
        assert_eq!(super::revision(false), None);
    }

    /// Asked to respond only, a hub does so only with contracts witnessed;
    /// unasked, it never does without witnesses to say another copy
    /// leads, nor asks them anything.
    #[test]
    fn a_hub_responds_only_as_asked_with_witnesses_or_superseded() {
        let only = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["licash-hub", "run"], args].concat()).unwrap();
            match cli.command {
                Command::Run {
                    chain,
                    respond_only,
                    ..
                } => {
                    let dir = tempfile::tempdir().unwrap();
                    let keys = match cli.standby_keys {
                        Some(keys) => Keys::Standby(keys),
                        None => Keys::Seed(dir.path().join("seed")),
                    };
                    responding_only(respond_only, &chain, &keys, dir.path())
                }
                _ => unreachable!(),
            }
        };
        let witnessed = [
            "--contracts",
            "--contracts-witness-set",
            &"03".repeat(32),
            "--contracts-witness",
            &format!("https://127.0.0.1:1#{}", "ab".repeat(32)),
        ];
        for refused in [&["--respond-only"][..], &["--respond-only", "--contracts"]] {
            assert!(only(refused).is_err(), "{refused:?}");
        }
        let unwitnessed = [
            "--respond-only",
            "--contracts",
            "--contracts-witnesses",
            "none",
        ];
        assert!(only(&unwitnessed).is_err());
        let asked = [&["--respond-only"][..], &witnessed].concat();
        assert!(only(&asked).unwrap().is_some());
        assert_eq!(only(&[]).unwrap(), None);
        assert_eq!(
            only(&["--contracts", "--contracts-witnesses", "none"]).unwrap(),
            None
        );
        // A standby's keys respond only, asked or not, and under the same
        // rule: never without contracts and their witnesses.
        let standby = ["--standby-keys", "standby.json"];
        let why = only(&[&standby[..], &witnessed].concat()).unwrap();
        assert!(why.unwrap().contains("a standby"));
        let both = [&standby[..], &["--respond-only"], &witnessed].concat();
        assert!(only(&both).unwrap().unwrap().contains("a standby"));
        assert!(only(&standby).is_err());
        assert!(only(&[&standby[..], &["--contracts"]].concat()).is_err());
        let unwitnessed = [&standby[..], &unwitnessed[1..]].concat();
        assert!(only(&unwitnessed).is_err());
        // Its keys or the seed, not both.
        let both = [
            "licash-hub",
            "--seed",
            "seed",
            "--standby-keys",
            "k",
            "status",
        ];
        assert!(Cli::try_parse_from(both).is_err());
    }

    /// A standby's keys do what its hub's seed alone does in no command:
    /// none creates a hub, writes keys, takes the contracts over or
    /// imports them into witnesses.
    #[test]
    fn a_standbys_keys_are_refused_what_the_seed_alone_does() {
        let keys = Keys::Standby("standby.json".into());
        for what in ["create a hub", "take the contracts over"] {
            let error = keys.seed(what).unwrap_err().to_string();
            assert!(error.contains(&format!("does not {what}")), "{error}");
        }
        let seed = Keys::Seed("seed".into());
        assert_eq!(
            seed.seed("create a hub").unwrap(),
            std::path::Path::new("seed")
        );
        // Its witness key is its hub's: what the witnesses check.
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        licash_hub::Hub::init(&seed, &db, 6).unwrap();
        let out = dir.path().join("standby.json");
        licash_hub::write_standby_keys(&seed, &db, &out).unwrap();
        let (hub, standby) = (Keys::Seed(seed), Keys::Standby(out));
        assert_eq!(
            standby.witness_secret().unwrap(),
            hub.witness_secret().unwrap()
        );
        let policy = licash_hub::Policy::default();
        assert!(!hub.open(&db, policy).unwrap().standby());
        assert!(standby.open(&db, policy).unwrap().standby());
    }

    /// Its witnesses unreachable, a hub responds only if it last saw
    /// another copy take its contracts over, and otherwise runs as asked.
    #[test]
    fn a_hub_once_superseded_responds_only_while_its_witnesses_are_unreachable() {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        licash_hub::Hub::init(&seed, &db, 6).unwrap();
        let witness = format!("https://127.0.0.1:1#{}", "ab".repeat(32));
        let args = [
            "licash-hub",
            "run",
            "--contracts",
            "--contracts-witness-set",
            &"03".repeat(32),
            "--contracts-witness",
            &witness,
        ];
        let Command::Run { chain, .. } = Cli::try_parse_from(args).unwrap().command else {
            unreachable!()
        };
        let seed = Keys::Seed(seed);
        assert_eq!(
            responding_only(false, &chain, &seed, dir.path()).unwrap(),
            None
        );
        let marker = dir.path().join(licash_contracts::hub::SUPERSEDED_FILE);
        std::fs::write(&marker, "3").unwrap();
        let why = responding_only(false, &chain, &seed, dir.path()).unwrap();
        assert!(why.unwrap().contains("epoch 3"));
    }

    /// A ledger not bound to its data directory where it was bound to
    /// another, as one restored or copied, responds only, witnesses or
    /// not; bound by the hub's first start, it runs as asked.
    #[test]
    fn a_restored_ledger_responds_only_until_promoted() {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        licash_hub::Hub::init(&seed, &db, 6).unwrap();
        let args = ["licash-hub", "run"];
        let Command::Run { chain, .. } = Cli::try_parse_from(args).unwrap().command else {
            unreachable!()
        };
        let keys = Keys::Seed(seed.clone());
        let only = || responding_only(false, &chain, &keys, dir.path()).unwrap();
        assert_eq!(only(), None);
        let hub = keys.open(&db, licash_hub::Policy::default()).unwrap();
        hub.bind(&db).unwrap();
        drop(hub);
        assert_eq!(only(), None);
        let file = dir.path().join(licash_hub::generation::FILE);
        std::fs::remove_file(&file).unwrap();
        assert!(only().unwrap().contains("ledger-promote"));
        licash_hub::generation::promote(&seed, &db).unwrap();
        assert_eq!(only(), None);
    }

    #[test]
    fn mailboxes_are_on_the_announcement_relays_unless_named() {
        assert!(mailboxes(&[]).is_empty());
        let announced = ["--nostr-relay", "wss://a.example,wss://b.example"];
        assert_eq!(
            mailboxes(&announced),
            ["wss://a.example", "wss://b.example"]
        );
        let named = [&announced[..], &["--mailbox-relay", "ws://c.example"]].concat();
        assert_eq!(mailboxes(&named), ["ws://c.example"]);
    }

    /// Markets configured, the hub rents machines of the tested GPUs, at
    /// most as many as told; a key file read and trimmed. Not with proofs
    /// scaled below their benchmark, nor of a market it does not know.
    #[test]
    fn renting_is_configured_by_key_files_and_fixed_limits() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("vast");
        std::fs::write(&key, "secret\n").unwrap();
        let renting = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["licash-hub", "run", "--contracts"], args].concat())
                .unwrap();
            match cli.command {
                Command::Run { chain, .. } => chain.rent.config(chain.contracts_proof_scale),
                _ => unreachable!(),
            }
        };
        assert!(renting(&[]).unwrap().is_none());
        let vast = format!("vast={}", key.display());
        let image = ["--rent-image", "ghcr.io/x/prover:1"];
        let config =
            renting(&[&["--rent-key", &vast, "--rent-machines", "3"], &image[..]].concat())
                .unwrap()
                .unwrap();
        assert_eq!(config.keys, [("vast".to_owned(), "secret".to_owned())]);
        assert_eq!((config.machines, config.usd_hour), (3, 1.0));
        assert_eq!(config.gpus, ["RTX 3090", "RTX 4090"]);
        assert_eq!(config.image, "ghcr.io/x/prover:1");
        let scaled = [
            &["--rent-key", &vast, "--contracts-proof-scale", "0.5"],
            &image[..],
        ]
        .concat();
        assert!(renting(&scaled).unwrap_err().to_string().contains("scale"));
        let other = format!("akash={}", key.display());
        assert!(renting(&[&["--rent-key", &other], &image[..]].concat()).is_err());
        let missing = format!("vast={}", dir.path().join("none").display());
        assert!(renting(&[&["--rent-key", &missing], &image[..]].concat()).is_err());
    }
}
