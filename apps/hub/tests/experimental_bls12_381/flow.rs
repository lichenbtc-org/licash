//! The flow: her setup uploaded to a hub in this process, checked and
//! tested there, then two contracts of graph 26 under it, each claimed stale
//! and disputed to its end on a regtest node. In the first she challenges
//! the hub's assertion of its proof and the hub answers it; in the second
//! the hub asserts a false proof and her challenge takes her claim.
//!
//! Every command the hub runs is this binary ([`crate::standin`]), or, with
//! `LICASH_TEST_GENUINE=1`, the real ones the environment names:
//! `LICASH_HP_PROVER`, `LICASH_HP_PROVER_BLS12_381`,
//! `LICASH_SETUP_BLS12_381`, `LICASH_SETUP_BLS12_381_CIRCUIT`, and her
//! setup at `LICASH_TEST_SETUP_DIR`. `LICASH_TEST_HUB_DATA` names a data
//! directory of the hub's to use and keep, holding at most its provers'
//! benchmarks (`sp1-proofs/bench.json`, `sp1-proofs/bench-bls12-381.json`),
//! and `LICASH_TEST_RESULTS` a file the measurements are appended to. The
//! real prover of BLS12-381 benchmarks under her setup once the hub installs
//! it (`LICASH_SP1_BLS12_381_BENCH_SETUP`, set to it unless given).
//!
//! Blocks are mined only while the hub proves nothing: its windows are
//! planned at 10 minutes a block, and a genuine proof takes as long on a
//! chain that mines at once. So in genuine mode the hub plans its proofs at
//! a tenth of its benchmark (`--contracts-proof-scale`, or
//! `LICASH_TEST_PROOF_SCALE`): on a CPU, it would admit no contract else,
//! the worst exit of one planned at hours, more than a window's 10 minutes
//! a block, which its deadlines here, waiting for it, are not.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use bitcoin::{Amount, FeeRate, OutPoint, Txid, Weight};
use licash::amount::Msat;
use licash::spend::ChainProfile;
use licash_contracts::holder::recovery::{self, Recovery, Stage};
use licash_contracts::holder::{self, Ask, Node};
use licash_contracts::setup::{key, Status};
use licash_contracts::SIGNET;
use licash_transport::Http;
use licash_wallet::Wallet;
use lichen_babe::sp1::Key;
use lichen_babe::statement::{proof_from_seal, Kind};
use lichen_babe::Suite;
use lichen_btc::regtest::Regtest;
use serde_json::{json, Value};

use crate::hub::{self, InHub, OPENING_FEE, OWN_SETUP_FEE};
use crate::measure::{self, Results};
use crate::standin;
use crate::{forge::Trapdoor, standin::VK};

const SUITE: Suite = Suite::Bls12_381;

/// What a contract under her setup costs her, without its interest.
const PRICE: u64 = OPENING_FEE + OWN_SETUP_FEE;
/// The coin an opening spends whole.
const COIN: u64 = PRICE + 1_000;
/// Her coins on Bitcoin: that one, one to pay her forced close's fees, and
/// one to set aside for a challenge on BLS12-381.
const COINS: [u64; 3] = [COIN, 50_000, 100_000];
/// A coin more for a challenge's fee.
const CHALLENGE_COIN: u64 = 100_000;
const CAP: u32 = 131_071;

const HUB_COMMANDS: [&str; 4] = [
    "LICASH_HP_PROVER",
    "LICASH_HP_PROVER_BLS12_381",
    "LICASH_SETUP_BLS12_381",
    "LICASH_SETUP_BLS12_381_CIRCUIT",
];

/// The setup the real prover of BLS12-381 probes and benchmarks under: in
/// genuine mode, unless set, hers as the hub installs it, the one setup on
/// the curve there is.
const BENCH_SETUP: &str = "LICASH_SP1_BLS12_381_BENCH_SETUP";

/// What the hub scales its proofs' estimates by in genuine mode, unless
/// `LICASH_TEST_PROOF_SCALE` says, which sets it in either mode.
const GENUINE_PROOF_SCALE: f64 = 0.1;

/// The subcommands whose running is the hub proving.
const PROVING: [&str; 3] = ["hp-prove", "chain-prove", "setup-test"];

/// How long the hub has for each thing waited on.
#[derive(Clone, Copy)]
struct Within {
    ready: Duration,
    proof: Duration,
    /// What an assertion it owes may take to show as a proof under way.
    settle: Duration,
    poll: Duration,
}

impl Within {
    fn of(genuine: bool) -> Self {
        let minutes = |m: u64| Duration::from_secs(60 * m);
        match genuine {
            true => Self {
                ready: minutes(16 * 60),
                proof: minutes(90),
                settle: minutes(1),
                poll: Duration::from_secs(5),
            },
            false => Self {
                ready: minutes(10),
                proof: minutes(5),
                settle: Duration::from_secs(5),
                poll: Duration::from_millis(500),
            },
        }
    }
}

/// What her recovery pays without an estimate, as on regtest.
fn rate() -> Result<FeeRate> {
    FeeRate::from_sat_per_vb(2).context("a rate")
}

fn set(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn repository() -> Result<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.canonicalize()
        .with_context(|| root.display().to_string())
}

/// Where the run's files go: `$TMPDIR`, else the repository's `tmp/`, never
/// `/tmp`, which may be held in memory.
fn base() -> Result<PathBuf> {
    let base = match set("TMPDIR").filter(|d| !d.starts_with("/tmp")) {
        Some(dir) => dir,
        None => repository()?.join("tmp/flow"),
    };
    std::fs::create_dir_all(&base)?;
    Ok(base.canonicalize()?)
}

/// Her setup's directory, the hub's commands set: the real ones' as the
/// environment has them, or this binary's, with a stand-in setup and circuit
/// in `dir`.
fn commands(genuine: bool, dir: &Path) -> Result<PathBuf> {
    if genuine {
        for name in HUB_COMMANDS.iter().chain(&["LICASH_TEST_SETUP_DIR"]) {
            ensure!(set(name).is_some(), "LICASH_TEST_GENUINE=1 needs {name}");
        }
        return set("LICASH_TEST_SETUP_DIR").context("her setup");
    }
    let (setup, circuit) = (dir.join("setup"), dir.join("circuit"));
    standin::holder_setup(&setup, &Trapdoor::random())?;
    standin::circuit(&circuit)?;
    let this = std::env::current_exe()?;
    for name in &HUB_COMMANDS[..3] {
        std::env::set_var(name, &this);
    }
    std::env::set_var(HUB_COMMANDS[3], &circuit);
    std::env::set_var(standin::PROVE_SECONDS, "5");
    Ok(setup)
}

pub fn run() -> Result<()> {
    licash_contracts::experiment_bls12_381(ChainProfile::Core30DefaultRegtest)?;
    let genuine = std::env::var("LICASH_TEST_GENUINE").is_ok_and(|v| v == "1");
    let base = base()?;
    // The regtest node's too: a container mounts it.
    std::env::set_var("TMPDIR", &base);
    if set("LICHEN_BITCOIND").is_none() {
        std::env::set_var(
            "LICHEN_BITCOIND",
            repository()?.join("regtest/bitcoind-docker.sh"),
        );
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "warn,licash_contracts=info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();

    let dir = tempfile::Builder::new().prefix("flow-").tempdir_in(&base)?;
    let setup = commands(genuine, dir.path())?;
    let data = match set("LICASH_TEST_HUB_DATA") {
        Some(data) => {
            ensure!(
                !data.join("hub.sqlite").exists(),
                "{} holds an earlier run's hub: keep only its sp1-proofs/bench*.json",
                data.display()
            );
            data
        }
        None => dir.path().join("hub"),
    };
    if genuine && set(BENCH_SETUP).is_none() {
        let vk = std::fs::read(setup.join(VK)).context("her key")?;
        let digest = hex::encode(key(SUITE, &vk)?.digest());
        let installed = std::path::absolute(&data)?
            .join("setups-bls12-381")
            .join(digest)
            .join("sp1");
        std::env::set_var(BENCH_SETUP, installed);
    }
    let results = Results::to(set("LICASH_TEST_RESULTS"))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(flow(dir.path(), &data, &setup, genuine, results));
    if outcome.is_err() {
        eprintln!("kept for a look: {}", dir.keep().display());
    }
    outcome
}

struct Flow<'a> {
    rt: Regtest,
    hub: InHub,
    chain: Node,
    dir: &'a Path,
    key: Arc<Key>,
    within: Within,
    results: Results,
}

async fn flow(
    dir: &Path,
    data: &Path,
    setup: &Path,
    genuine: bool,
    mut results: Results,
) -> Result<()> {
    let whole = Instant::now();
    results.record(json!({
        "phase": "start",
        "mode": if genuine { "genuine" } else { "standin" },
    }))?;
    let vk = setup.join(VK);
    let her_key = key(
        SUITE,
        &std::fs::read(&vk).with_context(|| format!("{}", vk.display()))?,
    )?;
    let rt = Regtest::start_standard()?;
    let hub = hub::start(&rt, data).await?;
    let scale = match std::env::var("LICASH_TEST_PROOF_SCALE") {
        Ok(by) => Some(by.parse().context("LICASH_TEST_PROOF_SCALE")?),
        Err(_) => genuine.then_some(GENUINE_PROOF_SCALE),
    };
    if let Some(by) = scale {
        hub.openings.scale_proofs(by)?;
        results.record(json!({ "phase": "proof scale", "by": by }))?;
    }
    let chain = Node(hub.source.clone());
    let mut flow = Flow {
        rt,
        hub,
        chain,
        dir,
        key: Arc::new(her_key),
        within: Within::of(genuine),
        results,
    };

    let first = flow.wallet("a", [61; 32]).await?;
    flow.set_up(&first, setup).await?;

    let claim = flow.stale_claim("a", first, [61; 32]).await?;
    recovery::doubt_assertions(true);
    flow.hub.openings.refuse_evidence();
    let done = flow.dispute("A", &claim).await?;
    recovery::doubt_assertions(false);
    flow.hub_answered(&claim, &done)?;

    let second = flow.wallet("b", [62; 32]).await?;
    let claim = flow.stale_claim("b", second, [62; 32]).await?;
    flow.hub.openings.assert_false_proofs();
    let done = flow.dispute("B", &claim).await?;
    flow.holder_won(&claim, &done)?;

    flow.results.phase("whole flow", whole)?;
    println!("experimental_bls12_381: both disputes ran to their ends");
    Ok(())
}

/// A stale claim at the hub, not yet made: a copy of her wallet from before
/// it paid a note away, restored.
struct Claim {
    name: &'static str,
    wallet: Wallet<Http>,
    file: PathBuf,
    id: [u8; 32],
    funding: Txid,
    hub_reserve: u64,
}

impl Flow<'_> {
    async fn wallet(&self, name: &str, seed: [u8; 32]) -> Result<Wallet<Http>> {
        let mine = self.dir.join(name);
        hub::holder_wallet(&self.rt, &self.chain, &mine, &self.hub.url, seed, &COINS).await
    }

    /// Her setup paid for and uploaded, then checked, installed and tested
    /// by wall clock, no block mined, and the hub's provers measured.
    async fn set_up(&mut self, wallet: &Wallet<Http>, setup: &Path) -> Result<()> {
        let digest = self.key.digest();
        let spend = self.hub.hub.info().policy.fees().spending().due(1);
        // A wallet pays a hub only with change left, a msat at least.
        let note = Msat::sats(OWN_SETUP_FEE) + spend + Msat::from_msat(1);
        self.hub.pay(wallet, note)?;
        let since = Instant::now();
        let mut status = self.hub.upload(wallet, setup, &self.key).await?;
        self.results.phase("upload", since)?;
        ensure!(
            hub::available(wallet)? == 0,
            "her notes not spent on the fee"
        );

        let since = Instant::now();
        let mut told = None;
        loop {
            if told.as_ref() != Some(&status) {
                self.results.record(json!({
                    "phase": "setup status",
                    "status": status,
                    "after_s": since.elapsed().as_secs_f64(),
                }))?;
                told = Some(status.clone());
            }
            match &status {
                Status::Ready => break,
                Status::Failed { reason } => bail!("the hub refused her setup: {reason}"),
                _ => {}
            }
            ensure!(
                since.elapsed() < self.within.ready,
                "her setup is not ready: {status:?}"
            );
            tokio::time::sleep(self.within.poll).await;
            self.poll().await?;
            status = self.hub.setup_status(&digest).await?;
        }
        self.results.phase("check to ready", since)?;

        let since = Instant::now();
        let measured = ["bench.json", "bench-bls12-381.json"]
            .map(|name| self.hub.data.join("sp1-proofs").join(name));
        while !measured.iter().all(|m| m.exists()) {
            ensure!(
                since.elapsed() < self.within.ready,
                "the hub's provers are not measured: see sp1-proofs/bench*.log"
            );
            tokio::time::sleep(self.within.poll).await;
            self.poll().await?;
        }
        self.results.phase("benchmarks", since)?;
        // Probed under her setup before it was installed, the prover of
        // BLS12-381 was not ready, as told: no contract waited on it.
        for alert in self.hub.forget_alerts() {
            self.results
                .record(json!({ "phase": "alert before ready", "alert": alert }))?;
        }
        Ok(())
    }

    /// The hub's poll of its contracts: none failing, none withheld.
    async fn round(&self) -> Result<()> {
        self.poll().await?;
        self.hub.responds()
    }

    /// The hub's poll of its contracts, none failing.
    async fn poll(&self) -> Result<()> {
        let round = self.hub.openings.answer_requests().await?;
        ensure!(round.failed == 0, "the hub's round: {round:?}");
        Ok(())
    }

    /// A contract of graph 26 opened by `wallet` under her setup, four notes
    /// of 32 768 sat in it, then one paid away after the wallet was copied:
    /// the copy, which would claim it.
    async fn stale_claim(
        &mut self,
        name: &'static str,
        wallet: Wallet<Http>,
        seed: [u8; 32],
    ) -> Result<Claim> {
        let (url, mine) = (self.hub.url.clone(), self.dir.join(name));
        let file = mine.join("wallet.sqlite");
        let ask = Ask {
            blocks: 300,
            max_price: PRICE + 2_000,
            cap: Some(CAP),
            inbound: 0,
            deposit: None,
            setup: Some(self.key.clone()),
        };
        let since = Instant::now();
        let opened = holder::open(&wallet, &self.chain, &file, &url, ask).await?;
        self.results.phase(&format!("open {name}"), since)?;
        let since = Instant::now();
        self.hub
            .funded(&self.rt, &wallet, &self.chain, &file)
            .await?;
        self.results.phase(&format!("fund {name}"), since)?;

        let contract = holder::resume(&wallet, &self.chain, &file)
            .await?
            .into_iter()
            .find(|c| c.id == opened.id)
            .context("her contract gone")?;
        let terms = holder::inspect(&wallet, &file, &opened.id, self.rt.height()?)?;
        ensure!(terms.suite == SUITE, "not of graph 26: {:?}", terms.suite);
        ensure!(!contract.mock, "a mock contract");
        ensure!(
            terms.program == hex::encode(SIGNET),
            "of program {}",
            terms.program
        );
        ensure!(contract.cap == CAP, "a cap of {}", contract.cap);
        let funding = contract.funding.context("no F")?;
        self.results.record(json!({
            "phase": "contract",
            "dispute": name,
            "id": hex::encode(opened.id),
            "price_sat": contract.price,
            "hub_reserve_sat": terms.hub_reserve,
            "locked_sat": terms.locked,
        }))?;
        measure::instances(&mut self.results, &self.hub.data)?;

        for _ in 0..4 {
            self.hub.pay(&wallet, Msat::sats(32_768))?;
        }
        self.rt.mine(1)?;
        holder::resume(&wallet, &self.chain, &file).await?;
        let funded = contract.funded;
        ensure!(hub::available(&wallet)? == 131_072 + funded);

        drop(wallet);
        let stale = self.dir.join(format!("{name}-stale"));
        std::fs::create_dir(&stale)?;
        for entry in std::fs::read_dir(&mine)? {
            let entry = entry?;
            std::fs::copy(entry.path(), stale.join(entry.file_name()))?;
        }
        let wallet = Wallet::open(&file, Http::new(None)?)?;
        let bob = licash::address::OwnerKeys::from_seed(&[seed[0] ^ 0x80; 32])?.address();
        // More than her funded notes are worth, so that one of the four
        // goes: her claim leaves the funded ones out.
        let paid = 32_768.max(funded + 1);
        wallet.send(&url, &bob, Msat::sats(paid)).await?;
        drop(wallet);

        let file = stale.join("wallet.sqlite");
        Ok(Claim {
            name,
            wallet: Wallet::open(&file, Http::new(None)?)?,
            file,
            id: opened.id,
            funding,
            hub_reserve: terms.hub_reserve,
        })
    }

    /// Her forced close of `claim`, played to its end by her and the hub.
    async fn dispute(&mut self, name: &str, claim: &Claim) -> Result<Recovery> {
        let since = Instant::now();
        let from = self.rt.height()?;
        let rate = rate()?;
        let Claim {
            wallet, file, id, ..
        } = claim;
        let to = wallet.fallback_address()?.script_pubkey();
        self.rt.fund(&to, Amount::from_sat(CHALLENGE_COIN))?;
        self.rt.mine(1)?;
        hub::scan(wallet, &self.chain).await?;
        let coin: OutPoint = wallet
            .silent_coins()?
            .iter()
            .find(|c| c.value == CHALLENGE_COIN)
            .context("no coin for a challenge")?
            .outpoint;

        let forced = recovery::force_close(wallet, &self.chain, file, id, rate).await?;
        ensure!((forced.claimed, forced.notes) == (131_071, 4), "{forced:?}");
        self.rt
            .mine_to_height(forced.next_at.context("no lock")? - 1)?;
        recovery::advance(wallet, &self.chain, file, rate).await?;
        self.rt.mine(1)?;

        let mut mined = 0;
        let mut waiting: Option<(String, Instant)> = None;
        let mut stage = None;
        let mut idle: Option<Instant> = None;
        let proof = self.hub.data.join("sp1-proofs").join(hex::encode(id));
        let proof = proof.join("proof.json");
        let done = loop {
            self.round().await?;
            let r = recovery::advance(wallet, &self.chain, file, rate).await?[0].clone();
            ensure!(r.stage != Stage::Lost, "{r:?}");
            if stage != Some(r.stage) {
                self.results.record(json!({
                    "phase": "stage",
                    "dispute": name,
                    "stage": format!("{:?}", r.stage),
                    "height": self.rt.height()?,
                    "after_s": since.elapsed().as_secs_f64(),
                }))?;
                stage = Some(r.stage);
            }
            if r.stage == Stage::Done {
                break r;
            }
            // Its worker takes what the round asked of it.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let proving = proving(&self.hub.data)?;
            if let Some((what, begun)) = &waiting {
                if proving.as_ref() != Some(what) {
                    self.results.record(json!({
                        "phase": "hub proving",
                        "dispute": name,
                        "what": what,
                        "seconds": begun.elapsed().as_secs_f64(),
                    }))?;
                    waiting = None;
                }
            }
            match proving {
                Some(what) => {
                    idle = None;
                    let (what, begun) = waiting.get_or_insert((what, Instant::now()));
                    ensure!(
                        begun.elapsed() < self.within.proof,
                        "{what} not done in {:?}: see the hub's prover.log under {}",
                        self.within.proof,
                        self.hub.data.display()
                    );
                    tokio::time::sleep(self.within.poll).await;
                }
                None => {
                    let owes = r.stage == Stage::Contested && !proof.exists();
                    if owes && idle.get_or_insert_with(Instant::now).elapsed() < self.within.settle
                    {
                        continue;
                    }
                    idle = None;
                    ensure!(mined < 800, "never paid: {r:?}");
                    self.rt.mine(1)?;
                    mined += 1;
                }
            }
        };
        self.results.phase(&format!("dispute {name}"), since)?;
        self.proof_time(name, id)?;
        measure::transactions(
            &mut self.results,
            &self.rt,
            name,
            claim.funding,
            &done,
            from,
        )?;

        let challenge = done.challenge.context("she never challenged")?;
        paid_its_way(&self.rt, &done.assertion.context("no assertion")?)?;
        paid_its_way(&self.rt, &challenge)?;
        paid_with_child(&self.rt, &challenge, 2)?;
        ensure!(!self.rt.is_unspent(&coin)?, "the coin set aside unspent");
        let marker = recovery::challenge_marker(&done.id);
        ensure!(wallet
            .silent_coins()?
            .iter()
            .all(|c| c.spending != Some(marker)));
        Ok(done)
    }

    /// From the input the hub froze to its proof of it.
    fn proof_time(&mut self, name: &str, id: &[u8; 32]) -> Result<()> {
        let dir = self.hub.data.join("sp1-proofs").join(hex::encode(id));
        let written =
            |file: &str| -> Result<_> { Ok(std::fs::metadata(dir.join(file))?.modified()?) };
        let taken = written("proof.json")?.duration_since(written("input.bin")?)?;
        self.results.record(json!({
            "phase": "proof",
            "dispute": name,
            "seconds": taken.as_secs_f64(),
        }))
    }

    /// The hub's own proof of `claim`'s statement, a genuine one under her
    /// key.
    fn proof_verifies(&self, claim: &Claim) -> Result<()> {
        let path = self
            .hub
            .data
            .join("sp1-proofs")
            .join(hex::encode(claim.id))
            .join("proof.json");
        let proof: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        let field = |name: &str| -> Result<Vec<u8>> {
            Ok(hex::decode(
                proof[name].as_str().with_context(|| format!("no {name}"))?,
            )?)
        };
        ensure!(field("image_id")? == SIGNET, "a proof of another program");
        let kind = Kind::Sp1Own(SIGNET, self.key.clone());
        let seal = proof_from_seal(SUITE, &field("seal")?)?;
        ensure!(
            kind.verify(&field("journal")?, &seal),
            "the hub's proof does not verify under her key"
        );
        Ok(())
    }

    /// Her claim of more than she holds is met: the hub proves what it
    /// responded and asserts it, she challenges it all the same, and it
    /// answers. Paid by that answer, not by a timeout, she gets what is left.
    fn hub_answered(&mut self, claim: &Claim, done: &Recovery) -> Result<()> {
        self.proof_verifies(claim)?;
        ensure!(done.response.is_some(), "no response: {done:?}");
        ensure!(
            done.payout.is_some() && done.timeout.is_none(),
            "not paid by the hub's answer: {done:?}"
        );
        ensure!(done.corrected == Some(98_304), "{done:?}");
        let received = self.swept(done, 98_304)?;
        self.conclude(claim, done, received, "the hub answered her challenge")
    }

    /// The hub's assertion proves nothing: her challenge of it stands, and
    /// her timeout pays her all she claimed, and the hub's reserve.
    fn holder_won(&mut self, claim: &Claim, done: &Recovery) -> Result<()> {
        ensure!(!done.proved, "a false proof taken for one: {done:?}");
        ensure!(
            done.payout.is_some() && done.timeout == done.payout,
            "not paid by her timeout: {done:?}"
        );
        ensure!(done.corrected == Some(98_304), "{done:?}");
        let received = self.swept(done, done.claimed)?;
        ensure!(received > 98_304, "{received}, no more than she is owed");
        self.conclude(claim, done, received, "her challenge took her claim")
    }

    /// What her sweep paid her, `owed` of it from the payout: no more, and
    /// less by no more than an output too small to sweep.
    fn swept(&self, done: &Recovery, owed: u64) -> Result<u64> {
        let sweep = self.rt.get_tx(&done.sweep.context("no sweep")?)?;
        let received = done.received.context("nothing received")?;
        ensure!(
            sweep.output.len() == 1 && sweep.output[0].value.to_sat() == received,
            "{done:?}"
        );
        let payout = done.payout.context("no payout")?;
        let (mut from_payout, mut all, mut widest) = (0, 0, 0);
        for input in &sweep.input {
            let weight = Weight::from_wu(41 * 4 + input.witness.size() as u64);
            widest = widest.max(rate()?.fee_wu(weight).context("a fee")?.to_sat());
            let prev = &input.previous_output;
            let value = self.rt.get_tx(&prev.txid)?.output[prev.vout as usize]
                .value
                .to_sat();
            all += value;
            if prev.txid == payout {
                from_payout += value;
            }
        }
        let fee = rate()?.fee_vb(sweep.vsize() as u64).context("a fee")?;
        ensure!(all - received == fee.to_sat(), "swept {all}: {done:?}");
        ensure!(
            from_payout <= owed && owed - from_payout < 2 * widest,
            "{from_payout} of the payout swept, {owed} owed: {done:?}"
        );
        ensure!(received < done.claimed, "{received} of {}", done.claimed);
        Ok(received)
    }

    fn conclude(
        &mut self,
        claim: &Claim,
        done: &Recovery,
        received: u64,
        outcome: &str,
    ) -> Result<()> {
        let payout = self.rt.get_tx(&done.payout.context("no payout")?)?;
        self.results.record(json!({
            "phase": "outcome",
            "dispute": claim.name,
            "outcome": outcome,
            "claimed_sat": done.claimed,
            "corrected_sat": done.corrected,
            "received_sat": received,
            "hub_reserve_sat": claim.hub_reserve,
            "payout_outputs_sat": payout.output.iter().map(|o| o.value.to_sat()).sum::<u64>(),
            "proved": done.proved,
        }))
    }
}

/// What the hub proves now, if anything: a prover of its own running, or an
/// input it froze with no proof of it yet. Seen in its processes and files,
/// whichever prover it runs.
fn proving(data: &Path) -> Result<Option<String>> {
    let this = std::process::id().to_string();
    let mut running = BTreeSet::new();
    for process in std::fs::read_dir("/proc")? {
        let process = process?.path();
        // Gone meanwhile, or no process.
        let Ok(stat) = std::fs::read_to_string(process.join("stat")) else {
            continue;
        };
        let parent = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1));
        if parent != Some(this.as_str()) {
            continue;
        }
        let Ok(line) = std::fs::read(process.join("cmdline")) else {
            continue;
        };
        for arg in line.split(|b| *b == 0) {
            if let Some(command) = PROVING.iter().find(|c| c.as_bytes() == arg) {
                running.insert(*command);
            }
        }
    }
    if let Some(command) = running.first() {
        return Ok(Some((*command).into()));
    }
    let proofs = data.join("sp1-proofs");
    for entry in std::fs::read_dir(proofs)? {
        let dir = entry?.path();
        if dir.join("input.bin").exists() && !dir.join("proof.json").exists() {
            return Ok(Some("a frozen input".into()));
        }
    }
    Ok(None)
}

/// That `txid` confirmed, paying a sat a vbyte at least of its own.
fn paid_its_way(rt: &Regtest, txid: &Txid) -> Result<()> {
    let tx = rt.get_tx(txid)?;
    let (fee, vsize) = (measure::fee_of(rt, &tx)?, tx.vsize() as u64);
    ensure!(fee >= vsize, "{txid} pays {fee} sat for {vsize} vB");
    ensure!(rt.confirmations(txid)?.is_some(), "{txid} unconfirmed");
    Ok(())
}

/// That `txid` confirmed with its poster's fee child, spending its anchor
/// (output 1) in its block, the pair paying `rate` sat/vB at least.
fn paid_with_child(rt: &Regtest, txid: &Txid, rate: u64) -> Result<()> {
    let link = rt.get_tx(txid)?;
    let at = rt.confirmations(txid)?.context("unconfirmed")?;
    let anchor = OutPoint {
        txid: *txid,
        vout: 1,
    };
    let child = rt
        .block_txs(at)?
        .into_iter()
        .find(|tx| tx.input.iter().any(|i| i.previous_output == anchor))
        .with_context(|| format!("no fee child of {txid} in block {at}"))?;
    let fee = measure::fee_of(rt, &link)? + measure::fee_of(rt, &child)?;
    let vsize = (link.vsize() + child.vsize()) as u64;
    ensure!(
        fee >= rate * vsize,
        "{txid} and its child pay {fee} sat for {vsize} vB"
    );
    Ok(())
}
