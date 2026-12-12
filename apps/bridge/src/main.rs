//! `licash-bridge`: a Nostr Wallet Connect service over a Licash wallet of
//! its own, paying and paid through its hub, for its owner alone or, with
//! `--open`, for anyone registering an account.

use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use anyhow::Context;
use clap::{Parser, Subcommand};
use licash::spend::ChainProfile;
use licash_bridge::{Bridge, Config};
use licash_transport::Http;
use licash_wallet::{Msat, Wallet};
use rand_core::{OsRng, RngCore};

#[derive(Parser)]
#[command(name = "licash-bridge", version, about)]
struct Cli {
    /// Where the bridge keeps its wallet, wallet.sqlite: back it up.
    #[arg(long, env = "LICASH_BRIDGE_DATA", default_value = "licash-bridge")]
    data: PathBuf,
    /// Log as JSON lines.
    #[arg(long, env = "LICASH_BRIDGE_LOG_JSON")]
    log_json: bool,
    /// Reach hubs, and the relays zap receipts are published to, through
    /// this SOCKS5 proxy, such as Tor's.
    #[arg(long, env = "LICASH_BRIDGE_PROXY")]
    proxy: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Make the bridge: a wallet of its own at its hub, and the pairing
    /// code its owner registers with, printed.
    Init {
        /// bitcoin, signet, mutinynet or regtest.
        #[arg(long, default_value = "bitcoin")]
        network: ChainProfile,
        /// The hub to pay and be paid through.
        #[arg(long)]
        hub: String,
    },
    /// Serve the management API and NWC.
    Run {
        #[arg(long, env = "LICASH_BRIDGE_LISTEN", default_value = "127.0.0.1:8090")]
        listen: SocketAddr,
        /// The hub to pay through: the wallet's only one if not given.
        #[arg(long, env = "LICASH_BRIDGE_HUB")]
        hub: Option<String>,
        /// The swap provider to pay and be paid over Lightning through, as
        /// hubs run no Lightning gateway: trusted for its fees, it sees
        /// each payment's amount and links the bridge's receipts.
        #[arg(long, env = "LICASH_BRIDGE_VIA")]
        via: String,
        /// A Nostr relay to serve NWC on: once each.
        #[arg(
            long = "relay",
            env = "LICASH_BRIDGE_RELAYS",
            value_delimiter = ',',
            required = true
        )]
        relays: Vec<String>,
        /// Let anyone register an account, not only the owner.
        #[arg(long)]
        open: bool,
        /// What the bridge calls itself.
        #[arg(long)]
        name: Option<String>,
        /// The most an account may hold, in sat.
        #[arg(long)]
        max_balance: Option<u64>,
        /// The most one payment may be, in sat.
        #[arg(long)]
        max_payment: Option<u64>,
        /// Where the bridge is reached publicly, https://domain, such as
        /// its onion address too: once each, at least one. A wallet signs
        /// each request for the URL it reached the bridge at, and the
        /// bridge answers none for another, so that a request a wallet
        /// signed for another bridge is not replayed here. The first is
        /// where it serves its accounts' Lightning Addresses, name@domain,
        /// and zaps.
        #[arg(
            long = "public-url",
            env = "LICASH_BRIDGE_PUBLIC_URL",
            value_delimiter = ',',
            required = true
        )]
        public_urls: Vec<String>,
        /// Open, the most accounts it keeps [default: 10000].
        #[arg(long, requires = "open")]
        max_accounts: Option<u64>,
        /// Open, the most accounts it registers in any hour.
        #[arg(long, default_value_t = 60)]
        registrations_per_hour: u64,
        /// Open, announce the bridge at its --public-url on its relays, for
        /// wallets to find it (`licash-wallet discover --bridges`).
        #[arg(long, requires = "open")]
        announce: bool,
        /// Seconds between rounds following payments and invoices.
        #[arg(long, default_value_t = 5)]
        interval: u64,
    },
    /// What the bridge owes its accounts and what its wallet holds.
    Status,
    /// The pairing code the owner registers with, if not used yet.
    Pairing {
        /// A new one, handing the owner's account to whoever registers
        /// with it next, such as the owner's new wallet.
        #[arg(long)]
        renew: bool,
    },
    /// Freeze the bridge for good and seal its notes to KEY, a wallet's
    /// key here (`licash-wallet bridge show` names it), for that wallet to
    /// claim in a recovery should the hub stop cooperating: printed, or
    /// written to --out. Every account's notes: an open bridge's operator
    /// exports them to a wallet of its own. Stop `run` first.
    Export {
        to: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Pay out again after an export, once the wallet the notes went to
    /// discarded them (`licash-wallet bridge discard`): a note claimed by
    /// both is lost to both.
    Unfreeze {
        #[arg(long)]
        yes: bool,
    },
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let logs = tracing_subscriber::fmt().with_env_filter(filter);
    if cli.log_json {
        logs.json().init();
    } else {
        logs.with_ansi(false)
            .with_writer(|| licash_api::text::TerminalWriter(std::io::stderr()))
            .init();
    }
    match run(cli) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn transport(proxy: Option<&str>) -> anyhow::Result<Http> {
    Http::new(proxy).context("the HTTP client")
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let path = cli.data.join("wallet.sqlite");
    let runtime = tokio::runtime::Runtime::new()?;
    match cli.command {
        Command::Init { network, hub } => {
            let mut dir = std::fs::DirBuilder::new();
            dir.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
            dir.create(&cli.data)
                .with_context(|| format!("create {}", cli.data.display()))?;
            anyhow::ensure!(
                !path.exists(),
                "{} exists already: never replaced",
                path.display()
            );
            let mut seed = [0; 32];
            OsRng.fill_bytes(&mut seed);
            let wallet = Wallet::create(&path, &seed, network, transport(cli.proxy.as_deref())?)
                .context("create the wallet")?;
            runtime
                .block_on(wallet.add_hub(&hub))
                .with_context(|| format!("add hub {hub}"))?;
            let pairing = Bridge::init(&wallet)?;
            eprintln!(
                "Bridge made. Back up wallet.sqlite in {}. Pair its owner's wallet with:",
                cli.data.display()
            );
            println!("{pairing}");
            Ok(())
        }
        Command::Run {
            listen,
            hub,
            via,
            relays,
            open,
            name,
            max_balance,
            max_payment,
            public_urls,
            max_accounts,
            registrations_per_hour,
            announce,
            interval,
        } => {
            let wallet =
                Wallet::open(&path, transport(cli.proxy.as_deref())?).context("open the wallet")?;
            let hub = match hub {
                Some(hub) => hub,
                None => only_hub(&wallet)?,
            };
            let config = Config {
                hub,
                via: Some(via),
                open,
                name,
                relays,
                max_balance: max_balance.map(|sat| sat.saturating_mul(1000)),
                max_payment: max_payment.map(|sat| sat.saturating_mul(1000)),
                public_urls,
                max_accounts,
                registrations_per_hour: Some(registrations_per_hour),
            };
            let bridge = Arc::new(Bridge::open(wallet, config)?);
            let route = match &cli.proxy {
                Some(proxy) => licash_nostr::Route::socks(proxy)?,
                None => licash_nostr::Route::Direct,
            };
            let announce = announce.then_some(route.clone());
            let every = Duration::from_secs(interval.max(1));
            runtime.block_on(serve(bridge, listen, every, announce, route))
        }
        Command::Status => {
            let wallet = Wallet::open(&path, transport(cli.proxy.as_deref())?)?;
            let config = Config {
                hub: only_hub(&wallet).unwrap_or_default(),
                ..Config::default()
            };
            let bridge = Bridge::open(wallet, config)?;
            let status = bridge.status()?;
            println!("Accounts  {}", status.accounts);
            let (owed, held) = (Msat::from_msat(status.owed), Msat::from_msat(status.held));
            println!("Owed      {owed}");
            println!("Held      {held}");
            if status.frozen {
                println!("Frozen    its notes were exported: it pays nothing out");
            }
            if held < owed {
                println!("Short     {}", owed.saturating_sub(held));
            }
            Ok(())
        }
        Command::Export { to, out } => {
            let mut key = [0u8; 32];
            hex::decode_to_slice(to.trim(), &mut key).context("KEY: a key in hex, of 32 bytes")?;
            let wallet = Wallet::open(&path, transport(cli.proxy.as_deref())?)?;
            let bridge = Bridge::open(wallet, Config::default())?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let exported = runtime.block_on(bridge.export(&key))?;
            let text = hex::encode(&exported.export.0);
            match out {
                Some(out) => std::fs::write(&out, format!("{text}\n"))
                    .with_context(|| format!("writing {}", out.display()))?,
                None => println!("{text}"),
            }
            eprintln!(
                "Frozen: {} notes worth {} exported. It pays nothing out until unfrozen.",
                exported.notes, exported.amount
            );
            if exported.locks > 0 {
                eprintln!(
                    "With the refunds of {} payments stuck on its hub, worth {}.",
                    exported.locks, exported.locked
                );
            }
            Ok(())
        }
        Command::Unfreeze { yes } => {
            anyhow::ensure!(
                yes,
                "only once the wallet its notes went to discarded them: --yes says it did"
            );
            let wallet = Wallet::open(&path, transport(cli.proxy.as_deref())?)?;
            let bridge = Bridge::open(wallet, Config::default())?;
            match bridge.unfreeze()? {
                true => println!("Unfrozen: it pays out again."),
                false => println!("Not frozen."),
            }
            Ok(())
        }
        Command::Pairing { renew } => {
            let wallet = Wallet::open(&path, transport(cli.proxy.as_deref())?)?;
            let bridge = Bridge::open(wallet, Config::default())?;
            match bridge.pairing(renew)? {
                Some(code) => println!("{code}"),
                None => eprintln!("Paired already: `--renew` hands the account to a new wallet."),
            }
            Ok(())
        }
    }
}

fn only_hub(wallet: &Wallet<Http>) -> anyhow::Result<String> {
    let hubs = wallet.hubs()?;
    match hubs.as_slice() {
        [(url, _)] => Ok(url.clone()),
        [] => anyhow::bail!("the wallet knows no hub: give --hub"),
        _ => anyhow::bail!("the wallet knows several hubs: give --hub"),
    }
}

/// Announce `bridge` at its public URLs on its relays, reached by `route`,
/// for good.
async fn announce(bridge: Arc<Bridge<Http>>, route: licash_nostr::Route) {
    let config = bridge.config();
    let announcement = licash_nostr::Announcement {
        urls: bridge.audiences().to_vec(),
        network: bridge.wallet().network().name().to_owned(),
        name: config.name.clone(),
    };
    // The key its info names: wallets take only what it announced.
    let secret = bridge.keys().secret_key().to_secret_bytes();
    let role = licash_nostr::Role::Bridge;
    match licash_nostr::Announcer::new(&secret, role, &config.relays, &route).await {
        Ok(announcer) => announcer.run(announcement).await,
        Err(e) => tracing::error!("announcing on Nostr: {e:#}"),
    }
}

async fn serve(
    bridge: Arc<Bridge<Http>>,
    listen: SocketAddr,
    every: Duration,
    announcing: Option<licash_nostr::Route>,
    zaps: licash_nostr::Route,
) -> anyhow::Result<()> {
    let hub = bridge.config().hub.clone();
    bridge
        .wallet()
        .add_hub(&hub)
        .await
        .with_context(|| format!("reach hub {hub}"))?;
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("listen on {listen}"))?;
    tracing::info!(%listen, %hub, open = bridge.config().open, "bridge serving");
    let router =
        licash_bridge::router(bridge.clone()).layer(tower_http::trace::TraceLayer::new_for_http());
    let rounds = tokio::spawn(licash_bridge::rounds(bridge.clone(), every));
    let announced = announcing.map(|route| tokio::spawn(announce(bridge.clone(), route)));
    // Relays come and go: served again a while after they fail.
    let nwc = tokio::spawn(async move {
        loop {
            if let Err(e) = licash_bridge::nwc::run(bridge.clone(), zaps.clone()).await {
                tracing::warn!("NWC stopped, starting again in 10 s: {e:#}");
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
    let shutdown = async {
        let terminate = async {
            #[cfg(unix)]
            if let Ok(mut s) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                s.recv().await;
                return;
            }
            std::future::pending::<()>().await
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate => {}
        }
    };
    licash_serve::listen(listener, router, shutdown).await;
    nwc.abort();
    rounds.abort();
    if let Some(announced) = announced {
        announced.abort();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Cli, clap::Error> {
        let mut all = vec!["licash-bridge", "run", "--via", "https://via.test"];
        all.extend(["--relay", "wss://relay.test"]);
        all.extend(args);
        Cli::try_parse_from(all)
    }

    fn urls(cli: Cli) -> Vec<String> {
        match cli.command {
            Command::Run { public_urls, .. } => public_urls,
            _ => unreachable!("a run"),
        }
    }

    /// A bridge answers requests addressed to its public URLs alone, so
    /// it does not start with none, open or not.
    #[test]
    fn a_bridge_does_not_run_without_a_public_url() {
        for args in [&[][..], &["--open"][..], &["--open", "--announce"][..]] {
            let refused = run(args).err().expect("refused");
            assert_eq!(
                refused.kind(),
                clap::error::ErrorKind::MissingRequiredArgument,
                "{args:?}"
            );
            assert!(refused.to_string().contains("--public-url"), "{refused}");
        }
    }

    #[test]
    fn a_bridge_runs_at_each_public_url_given() {
        let cli = run(&["--public-url", "https://pay.test"]).unwrap();
        assert_eq!(urls(cli), ["https://pay.test"]);
        let both = [
            "--public-url",
            "https://pay.test",
            "--public-url",
            "http://abc.onion",
        ];
        assert_eq!(
            urls(run(&both).unwrap()),
            ["https://pay.test", "http://abc.onion"]
        );
        // Announcing needs no more than being open now.
        let open = ["--open", "--announce", "--public-url", "https://pay.test"];
        assert!(run(&open).is_ok());
    }
}
