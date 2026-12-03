//! Payments at once through the hub service over HTTP: wallets in a ring,
//! each paying the next while it takes in what the last paid it. What
//! they measure (payments a second, each one's time) is printed; what they
//! check is that every payment lands once, and that the notes paid in
//! less the hub's fees are what the wallets hold after.
//!
//! The quick one runs with the rest. The sweep, many wallets at once to
//! find where the hub stops keeping up, is ignored:
//! `cargo test --release --manifest-path apps/Cargo.toml -p licash-hub-service --test stress -- --ignored --nocapture`.
//! `LICASH_STRESS_WALLETS` (comma separated) and `LICASH_STRESS_SENDS`
//! choose its sizes, `LICASH_STRESS_HUB_DIR` where the hub keeps its files.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use licash::amount::Msat;
use licash::spend::ChainProfile;
use licash_hub::{Hub, Policy};
use licash_hub_service::Services;
use licash_transport::Http;
use licash_wallet::Wallet;

/// The largest note the hub's keyset makes: 2^16 sat.
const NOTE_POW: u32 = 16;
/// What each payment pays.
const AMOUNT: Msat = Msat::sats(100);

/// A hub service on a port of its own, of `dir`: its URL and the hub.
async fn hub(dir: &Path) -> Result<(String, Arc<Hub>)> {
    let (seed, db) = (dir.join("seed"), dir.join("hub.sqlite"));
    Hub::init(&seed, &db, NOTE_POW)?;
    let hub = Arc::new(Hub::open(&seed, &db, Policy::default())?);
    // Regtest's genesis, for it to prove its identity there.
    let genesis = bitcoin::constants::genesis_block(bitcoin::Network::Regtest).header;
    hub.add_checkpoint(&licash::chain::Checkpoint::new(
        ChainProfile::Core30DefaultRegtest,
        0,
        bitcoin::consensus::serialize(&genesis)
            .try_into()
            .expect("80 bytes"),
        vec![genesis.time],
        None,
    )?)?;
    // Its inbox too, as a hub's binary opens it: each payment kept for its
    // payee is written there, on a connection of its own to the same file.
    let inbox = licash_hub_service::inbox::Inbox::open(&db, Default::default())?;
    let services = Services {
        inbox: Some(Arc::new(inbox)),
        ..Services::default()
    };
    let app = licash_hub_service::router(hub.clone(), services);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    // As the hub's binary serves it: each request's peer known. On a
    // runtime of its own, so that the wallets' work (theirs, on the test's
    // runtime) does not stall its threads: what is measured is the hub.
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    let listener = listener.into_std()?;
    std::thread::spawn(move || {
        // Its threads named, and kept, for [`hub_cpu`] to count; on the
        // CPUs `LICASH_STRESS_HUB_CPUS` names alone, if it does.
        let cpus = hub_cpus();
        let mut runtime = tokio::runtime::Builder::new_multi_thread();
        if let Some(cpus) = cpus.clone() {
            pin(&cpus);
            runtime.worker_threads(cpus.len());
            runtime.on_thread_start(move || pin(&cpus));
        }
        let runtime = runtime
            .thread_name(HUB_THREADS)
            .thread_keep_alive(Duration::from_secs(3600))
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("a listener");
            axum::serve(listener, app).await
        })
    });
    Ok((url, hub))
}

/// The CPUs `LICASH_STRESS_HUB_CPUS` names, as `0-3` or `0,2`: the hub's
/// threads on them alone, the wallets' on the others, to tell what the hub
/// does with so many cores.
fn hub_cpus() -> Option<Vec<usize>> {
    let named = std::env::var("LICASH_STRESS_HUB_CPUS").ok()?;
    let mut cpus = Vec::new();
    for part in named.split(',') {
        match part.split_once('-') {
            Some((from, to)) => {
                cpus.extend(from.trim().parse::<usize>().ok()?..=to.trim().parse().ok()?)
            }
            None => cpus.push(part.trim().parse().ok()?),
        }
    }
    Some(cpus)
}

/// The CPUs of this machine but those of the hub, if it is given some.
fn wallet_cpus() -> Option<Vec<usize>> {
    let hub = hub_cpus()?;
    let all = std::thread::available_parallelism().ok()?.get();
    Some((0..all).filter(|cpu| !hub.contains(cpu)).collect())
}

/// The calling thread on `cpus` alone, and the threads it starts after.
fn pin(cpus: &[usize]) {
    // SAFETY: a zeroed cpu_set_t is the empty set; sched_setaffinity reads
    // the set it is given, of the size given, for the calling thread (0).
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for cpu in cpus {
            libc::CPU_SET(*cpu, &mut set);
        }
        let size = std::mem::size_of::<libc::cpu_set_t>();
        assert_eq!(
            libc::sched_setaffinity(0, size, &set),
            0,
            "pinned to {cpus:?}"
        );
    }
}

/// The bytes this process caused to be written to storage so far, on
/// Linux: the hub's, the wallets' files being in memory.
fn written() -> Option<u64> {
    let io = std::fs::read_to_string("/proc/self/io").ok()?;
    let line = io.lines().find(|l| l.starts_with("write_bytes:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// The size of the hub's files in `dir`, its ledger and its log.
fn ledger_size(dir: &Path) -> u64 {
    ["hub.sqlite", "hub.sqlite-wal"]
        .iter()
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .map(|m| m.len())
        .sum()
}

/// The CPU time this whole process took so far: the hub's and the
/// wallets'.
fn process_cpu() -> Option<Duration> {
    // SAFETY: getrusage fills the rusage it is given, zeroed before.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        (libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0).then_some(usage)?
    };
    let time = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    Some(time(usage.ru_utime) + time(usage.ru_stime))
}

/// The name of the threads the hub service runs on.
const HUB_THREADS: &str = "stress-hub";

/// The CPU time the hub service's threads took so far, on Linux: none
/// elsewhere.
fn hub_cpu() -> Option<Duration> {
    let mut ticks = 0u64;
    for task in std::fs::read_dir("/proc/self/task").ok()? {
        let stat = std::fs::read_to_string(task.ok()?.path().join("stat")).ok()?;
        // "pid (name) state ...": the name may hold spaces, not ')'.
        let (head, rest) = stat.rsplit_once(')')?;
        if !head.ends_with(HUB_THREADS) {
            continue;
        }
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // utime and stime, the 14th and 15th fields of the whole line.
        ticks += fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    }
    // USER_HZ, 100 on every Linux the tests run on.
    Some(Duration::from_millis(ticks * 10))
}

/// A payment of `amount` to `to` at `hub` (seed file `seed`, reached at
/// `url`), its fee paid, from notes its keys made for someone outside any
/// wallet.
fn pay(
    hub: &Hub,
    seed: &Path,
    url: &str,
    to: &licash::address::Address,
    amount: Msat,
) -> Result<licash_api::Payment> {
    use licash::address::{Ephemeral, OwnerKeys};
    use licash::authorization::{Authorization, SignedProposal};
    use licash::claim::Branch;
    use licash::note::{Evidence, IssuerKeys, Note};
    use licash::spend::{Output, Proposal};
    use licash::unlink::Nonce;

    let mut bytes = [0; 32];
    hex::decode_to_slice(std::fs::read_to_string(seed)?.trim(), &mut bytes)?;
    let keys = IssuerKeys::from_seed(&bytes, 0, NOTE_POW)?;
    let keyset = keys.keyset()?;
    // Largest first: of the keyset's denominations, the fewest notes.
    let split = |mut amount: Msat| {
        let mut denoms = Vec::new();
        for d in keyset.denominations().rev() {
            while amount >= d {
                denoms.push(d);
                amount = amount.saturating_sub(d);
            }
        }
        denoms
    };
    let info = hub.info();
    let made = split(amount).len();
    let total = amount + info.policy.fees().spending().due(amount, made);
    let payer = OwnerKeys::from_seed(&[0xfa; 32])?;
    let mut inputs = Vec::new();
    for denom in split(total) {
        let d = Ephemeral::random().derive(&payer.address(), denom, Branch::Pay, 0)?;
        let output = Output::from_derivation(&d)?;
        let proof = keys.prove_blinded(denom, output.blinded())?;
        let note = Note::from_parts(
            &keyset,
            *keyset.id(),
            d.message().clone(),
            proof.open_point(&keyset, &d)?,
            Evidence::Linked {
                dleq: proof.dleq(),
                blinding: *d.blinding(),
                commit: Nonce::new(&keyset, &output)?.commit()?,
            },
        )?;
        inputs.push((note, d));
    }
    let notes: Vec<Note> = inputs.iter().map(|(note, _)| note.clone()).collect();
    let ephemeral = Ephemeral::random();
    let to_hub = split(total.saturating_sub(amount))
        .into_iter()
        .map(|d| (d, &info.address));
    let outputs = split(amount)
        .into_iter()
        .map(|d| (d, to))
        .chain(to_hub)
        .enumerate()
        .map(|(i, (d, to))| Output::from_derivation(&ephemeral.derive(to, d, Branch::Pay, i)?))
        .collect::<Result<Vec<_>, _>>()?;
    let proposal = Proposal::new(&keyset, &notes, ephemeral.public(), outputs, None)?;
    let grant = hub.offer(&proposal, &notes)?;
    let owners = inputs
        .iter()
        .map(|(_, d)| d.ownership().owner_secret(payer.spend_secret()))
        .collect::<Result<Vec<_>, _>>()?;
    let signed = SignedProposal::sign(
        &keyset,
        proposal,
        &notes,
        Authorization::Granted(Box::new(grant)),
        &owners,
    )?;
    let unlock = hub.release(&signed, &notes)?;
    Ok(licash_api::Payment::new(url, &signed, &notes, &unlock))
}

fn available(wallet: &Wallet<Http>) -> Result<Msat> {
    Ok(wallet.balance()?.iter().map(|b| b.available).sum())
}

/// What a ring of payments measured.
#[derive(Debug)]
struct Ring {
    wallets: usize,
    payments: usize,
    failed: usize,
    elapsed: Duration,
    /// The CPU time the hub took for them, if told.
    hub_cpu: Option<Duration>,
    /// The CPU time the wallets took for them, if told.
    wallets_cpu: Option<Duration>,
    /// Each payment's time, sorted.
    times: Vec<Duration>,
    paying: Io,
    /// Their notes unlinked after.
    unlinking: Unlinking,
    /// The hub's ledger uses as they paid, then as they unlinked.
    ledger: [Vec<ledger::Use>; 2],
}

impl Ring {
    fn rate(&self) -> f64 {
        self.payments as f64 / self.elapsed.as_secs_f64()
    }

    fn at(&self, q: f64) -> Duration {
        let i = ((self.times.len() as f64 - 1.0) * q).round() as usize;
        self.times.get(i).copied().unwrap_or_default()
    }

    fn show(&self) {
        // The hub's CPU a payment: what bounds a hub of N cores to N over
        // it a second, whatever else the machine runs.
        let cpu = match self.hub_cpu {
            Some(cpu) => format!(
                ", hub CPU {:.1} ms a payment ({:.2} cores busy), wallets' {:.1} ms",
                cpu.as_secs_f64() * 1000.0 / self.payments.max(1) as f64,
                cpu.as_secs_f64() / self.elapsed.as_secs_f64(),
                self.wallets_cpu.unwrap_or_default().as_secs_f64() * 1000.0
                    / self.payments.max(1) as f64,
            ),
            None => String::new(),
        };
        eprintln!(
            "{:>4} wallets: {:>5} payments ({} failed) in {:>6.2} s, {:>7.1}/s, p50 {:>4} ms, p99 {:>4} ms, max {:>5} ms{cpu}",
            self.wallets,
            self.payments,
            self.failed,
            self.elapsed.as_secs_f64(),
            self.rate(),
            self.at(0.5).as_millis(),
            self.at(0.99).as_millis(),
            self.times.last().copied().unwrap_or_default().as_millis(),
        );
        let per = |io: &Io, n: usize| {
            let n = n.max(1) as f64;
            let written = io
                .written
                .map_or("?".into(), |w| format!("{:.1}", w as f64 / n / 1024.0));
            format!(
                "{written} KiB written, ledger +{:.1} KiB",
                io.grown as f64 / n / 1024.0
            )
        };
        eprintln!(
            "{:>4} wallets: a payment {}",
            self.wallets,
            per(&self.paying, self.payments)
        );
        let u = &self.unlinking;
        let cpu = match u.hub_cpu {
            Some(cpu) => format!(
                ", hub CPU {:.2} ms a note",
                cpu.as_secs_f64() * 1000.0 / u.notes.max(1) as f64
            ),
            None => String::new(),
        };
        eprintln!(
            "{:>4} wallets: {:>5} notes unlinked after ({} refused, tried again), {:.1} a payment, in {:>6.2} s, {:>7.1}/s{cpu}, a note {}",
            self.wallets,
            u.notes,
            u.refused,
            u.notes as f64 / self.payments.max(1) as f64,
            u.elapsed.as_secs_f64(),
            u.notes as f64 / u.elapsed.as_secs_f64(),
            per(&u.io, u.notes),
        );
        ledger::show("paying", &self.ledger[0], self.elapsed);
        ledger::show("unlinking", &self.ledger[1], u.elapsed);
    }
}

/// `wallets` wallets at one hub, each paid enough for `sends` payments of
/// [`AMOUNT`] and their fees, two at least, each paying the next that many times at once
/// with the others, each taking in what the last pays it as it comes.
/// Every payment that fails is counted, not retried.
async fn ring(wallets: usize, sends: usize) -> Result<Ring> {
    // One alone would pay itself, a payment it holds received already.
    ensure!(wallets >= 2, "a ring of {wallets} wallets");
    // The hub's files where `LICASH_STRESS_HUB_DIR` says, to measure it on
    // another disk (or none: /dev/shm); else in the temporary directory.
    let dir = match std::env::var_os("LICASH_STRESS_HUB_DIR") {
        Some(at) => tempfile::tempdir_in(at)?,
        None => tempfile::tempdir()?,
    };
    let (url, hub) = hub(dir.path()).await?;
    if let Ok(n) = std::env::var("LICASH_STRESS_PREFILL") {
        prefill(
            &dir.path().join("hub.sqlite"),
            n.parse().context("LICASH_STRESS_PREFILL")?,
        )?;
    }
    let fee = hub.info().policy.fees().spending().due(AMOUNT, 2);
    // The wallets' files in memory where it can be: theirs are on other
    // devices, their syncs not queued with the hub's on its disk.
    let shm = Path::new("/dev/shm");
    let files = match shm.is_dir() {
        true => tempfile::tempdir_in(shm)?,
        false => tempfile::tempdir()?,
    };
    let mut parties = Vec::new();
    for i in 0..wallets {
        let path = files.path().join(format!("w{i}.sqlite"));
        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        let wallet = Wallet::create(
            &path,
            &seed,
            ChainProfile::Core30DefaultRegtest,
            Http::new(None)?,
        )?;
        wallet.add_hub(&url).await?;
        // Some over, for a change note's fee.
        let funds = (AMOUNT + fee).saturating_mul(sends as u64 * 2);
        let payment = pay(
            &hub,
            &dir.path().join("seed"),
            &url,
            &wallet.address(),
            funds,
        )?;
        wallet.receive(&payment)?;
        parties.push(wallet);
    }
    let paid_in: Msat = parties.iter().map(available).sum::<Result<Msat>>()?;

    let (senders, inboxes): (Vec<_>, Vec<_>) = (0..wallets)
        .map(|_| tokio::sync::mpsc::unbounded_channel::<licash_api::Payment>())
        .unzip();
    ledger::take();
    let (start, cpu, all) = (Instant::now(), hub_cpu(), process_cpu());
    let (wrote, size) = (written(), ledger_size(dir.path()));
    let mut tasks = Vec::new();
    for (i, (wallet, mut inbox)) in parties.into_iter().zip(inboxes).enumerate() {
        let to = senders[(i + 1) % wallets].clone();
        let url = url.clone();
        tasks.push(tokio::spawn(async move {
            let mut times = Vec::new();
            let mut failed = 0;
            let mut received = 0;
            // A code with a mailbox, as a wallet's: its payments kept.
            let payee = licash_wallet::LicashCode {
                network: ChainProfile::Core30DefaultRegtest,
                address: to_address(i + 1, wallets),
                mailbox: Some([7; 32]),
                hubs: Vec::new(),
                locations: Vec::new(),
            };
            for _ in 0..sends {
                while let Ok(p) = inbox.try_recv() {
                    wallet.receive(&p)?;
                    received += 1;
                }
                let at = Instant::now();
                match wallet.pay_code(&url, &payee, AMOUNT).await {
                    Ok(paid) => {
                        anyhow::ensure!(paid.kept, "a payment not kept");
                        times.push(at.elapsed());
                        let _ = to.send(paid.payment);
                    }
                    Err(e) => {
                        eprintln!("wallet {i}: a payment failed: {e}");
                        failed += 1;
                    }
                }
            }
            drop(to);
            anyhow::Ok((wallet, inbox, times, failed, received))
        }));
    }
    let mut done = Vec::new();
    for task in tasks {
        done.push(task.await??);
    }
    let elapsed = start.elapsed();
    let hub_cpu = hub_cpu()
        .zip(cpu)
        .map(|(after, before)| after.saturating_sub(before));
    let paying_ledger = ledger::take();
    let wallets_cpu = (process_cpu().zip(all))
        .zip(hub_cpu)
        .map(|((after, before), hub)| after.saturating_sub(before).saturating_sub(hub));
    let paying = Io {
        written: written().zip(wrote).map(|(after, before)| after - before),
        grown: ledger_size(dir.path()).saturating_sub(size),
    };
    // What is left in each inbox, now every payment is made.
    let mut times = Vec::new();
    let (mut failed, mut received, mut fees, mut held) = (0, 0, Msat::ZERO, Msat::ZERO);
    let mut parties = Vec::new();
    for (wallet, mut inbox, t, f, r) in done {
        received += r;
        while let Ok(p) = inbox.try_recv() {
            wallet.receive(&p)?;
            received += 1;
        }
        times.extend(t);
        failed += f;
        fees += wallet.sends()?.iter().map(|s| s.fee).sum::<Msat>();
        held += available(&wallet)?;
        parties.push(wallet);
    }
    times.sort();
    let payments = times.len();
    ensure!(
        received == payments,
        "{received} of {payments} payments received"
    );
    ensure!(
        held + fees == paid_in,
        "{held} held and {fees} in fees of {paid_in} paid in"
    );

    // Then the notes each payment made, change and received, unlinked by
    // every wallet at once, as each would after its payments.
    let before = linked(files.path(), wallets)?;
    ledger::take();
    let (start, cpu) = (Instant::now(), crate::hub_cpu());
    let (wrote, size) = (written(), ledger_size(dir.path()));
    // A hub too busy refuses some: counted, each wallet trying again soon.
    let tasks: Vec<_> = (parties.into_iter())
        .map(|wallet| {
            tokio::spawn(async move {
                let mut refused = 0;
                loop {
                    match wallet.unlink().await {
                        Ok(_) => break anyhow::Ok(refused),
                        Err(e) if e.to_string().contains("too busy") => {
                            refused += 1;
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
            })
        })
        .collect();
    let mut refused = 0;
    for task in tasks {
        refused += task.await??;
    }
    let unlinking_ledger = ledger::take();
    let unlinked = before - linked(files.path(), wallets)?;
    let unlinking = Unlinking {
        notes: unlinked,
        refused,
        io: Io {
            written: written().zip(wrote).map(|(after, before)| after - before),
            grown: ledger_size(dir.path()).saturating_sub(size),
        },
        elapsed: start.elapsed(),
        hub_cpu: crate::hub_cpu()
            .zip(cpu)
            .map(|(after, before)| after.saturating_sub(before)),
    };
    Ok(Ring {
        wallets,
        payments,
        failed,
        elapsed,
        hub_cpu,
        wallets_cpu,
        times,
        paying,
        unlinking,
        ledger: [paying_ledger, unlinking_ledger],
    })
}

/// `payments` payments made up, released, in the hub's ledger at `db`: as
/// in a hub's that served them, their rows keyed at random, to measure one
/// no longer small. Each spends four notes and issues seven, its grant
/// 10 KiB.
fn prefill(db: &Path, payments: i64) -> Result<()> {
    let mut file = rusqlite::Connection::open(db)?;
    let tx = file.transaction()?;
    let keyset: Vec<u8> = tx.query_row("SELECT id FROM keysets LIMIT 1", [], |r| r.get(0))?;
    tx.execute("CREATE TEMP TABLE made (id BLOB)", [])?;
    tx.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
         INSERT INTO made SELECT randomblob(32) FROM n",
        [payments],
    )?;
    tx.execute(
        "INSERT INTO proposals SELECT id, ?1, unixepoch(), NULL FROM made",
        [&keyset],
    )?;
    tx.execute(
        "INSERT INTO grants (id, offer, salt, boot, signed, released_at)
         SELECT id, randomblob(4000), randomblob(32), randomblob(16), randomblob(6000), unixepoch()
         FROM made",
        [],
    )?;
    tx.execute(
        "WITH RECURSIVE p(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM p WHERE i < 3)
         INSERT INTO spent SELECT randomblob(33), id, i, randomblob(250) FROM made, p",
        [],
    )?;
    tx.execute(
        "WITH RECURSIVE p(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM p WHERE i < 6)
         INSERT INTO issued (keyset, denom, blinded, commitment, proposal, position)
         SELECT ?1, 1, randomblob(33), randomblob(33), id, i FROM made, p",
        [&keyset],
    )?;
    tx.execute("DROP TABLE made", [])?;
    tx.commit()?;
    file.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    Ok(())
}

/// The hub's ledger reads and writes, as it tells them at debug level
/// (`ledger written`, `ledger read`): gathered while a sweep runs.
mod ledger {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::time::Duration;

    use tracing::field::{Field, Visit};
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::Layer;

    /// One read or write: where it was asked from, what it was, its wait,
    /// run, commit and wait for another's commit in µs, and the writes of
    /// the batch it committed, if it did.
    #[derive(Debug, Default, Clone)]
    pub struct Use {
        at: String,
        what: String,
        waited: u64,
        ran: u64,
        committed: u64,
        settled: u64,
        batch: u64,
    }

    static TOLD: Mutex<Vec<Use>> = Mutex::new(Vec::new());

    impl Visit for Use {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            match field.name() {
                "at" => self.at = format!("{value:?}"),
                "message" => self.what = format!("{value:?}"),
                _ => {}
            }
        }

        fn record_u64(&mut self, field: &Field, value: u64) {
            match field.name() {
                "waited_us" => self.waited = value,
                "ran_us" => self.ran = value,
                "committed_us" => self.committed = value,
                "settled_us" => self.settled = value,
                "batch" => self.batch = value,
                _ => {}
            }
        }
    }

    struct Gather;

    impl<S: tracing::Subscriber> Layer<S> for Gather {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut told = Use::default();
            event.record(&mut told);
            TOLD.lock().unwrap().push(told);
        }
    }

    /// Gather them from now on, once for the whole process.
    pub fn gather() {
        let only = tracing_subscriber::filter::Targets::new()
            .with_target("licash_hub::ledger", tracing::Level::DEBUG);
        let subscriber = tracing_subscriber::registry().with(Gather.with_filter(only));
        let _ = tracing::subscriber::set_global_default(subscriber);
    }

    /// Those gathered since last taken.
    pub fn take() -> Vec<Use> {
        std::mem::take(&mut *TOLD.lock().unwrap())
    }

    /// Of `uses` over `elapsed`: how long the ledger was held (its use,
    /// one at a time), and by each kind of use where it was asked from,
    /// how many, their mean wait, p99 wait, mean run, mean commit and
    /// mean wait for another's commit; and the writes a commit.
    pub fn show(label: &str, uses: &[Use], elapsed: Duration) {
        if uses.is_empty() {
            return;
        }
        let held: u64 = uses.iter().map(|u| u.ran + u.committed).sum();
        let commits = uses.iter().filter(|u| u.batch > 0).count();
        let written: u64 = uses.iter().map(|u| u.batch).sum();
        eprintln!(
            "  {label}: ledger held {:.0}% of {:.2} s, {} uses, {commits} commits of {:.1} writes",
            held as f64 / 1e4 / elapsed.as_secs_f64(),
            elapsed.as_secs_f64(),
            uses.len(),
            written as f64 / commits.max(1) as f64,
        );
        let mut by: BTreeMap<(String, String), Vec<&Use>> = BTreeMap::new();
        for u in uses {
            let at = u.at.rsplit('/').next().unwrap_or(&u.at).to_owned();
            by.entry((u.what.clone(), at)).or_default().push(u);
        }
        let mean = |v: &[&Use], f: fn(&Use) -> u64| {
            v.iter().map(|u| f(u)).sum::<u64>() as f64 / v.len() as f64 / 1000.0
        };
        for ((what, at), v) in by {
            let mut waits: Vec<u64> = v.iter().map(|u| u.waited).collect();
            waits.sort();
            let p99 = waits[((waits.len() - 1) as f64 * 0.99) as usize] as f64 / 1000.0;
            eprintln!(
                "    {what:>14} {at:<22} {:>6}x  wait {:>7.2} ms (p99 {:>7.2})  run {:>6.2} ms  commit {:>6.2} ms  settle {:>6.2} ms",
                v.len(),
                mean(&v, |u| u.waited),
                p99,
                mean(&v, |u| u.ran),
                mean(&v, |u| u.committed),
                mean(&v, |u| u.settled),
            );
        }
    }
}

/// The notes the `wallets` wallets in `held` hold that their hub could
/// still tell the issuance of: as [`Wallet::unlink`] finds them.
fn linked(held: &Path, wallets: usize) -> Result<usize> {
    let mut linked = 0;
    for i in 0..wallets {
        let file = rusqlite::Connection::open(held.join(format!("w{i}.sqlite")))?;
        linked += file.query_row(
            "SELECT count(*) FROM notes WHERE spent_by IS NULL AND gone_at IS NULL AND unlinked = 0",
            [],
            |row| row.get::<_, i64>(0),
        )? as usize;
    }
    Ok(linked)
}

/// What the hub wrote: to storage, and its ledger's growth.
#[derive(Debug)]
struct Io {
    written: Option<u64>,
    grown: u64,
}

/// What a ring's unlinking measured.
#[derive(Debug)]
struct Unlinking {
    notes: usize,
    /// Unlinkings the hub refused, too busy, each tried again.
    refused: usize,
    io: Io,
    elapsed: Duration,
    hub_cpu: Option<Duration>,
}

/// The address of the wallet [`ring`] makes `i`th (mod `wallets`).
fn to_address(i: usize, wallets: usize) -> licash::address::Address {
    let mut seed = [0u8; 32];
    seed[..8].copy_from_slice(&((i % wallets) as u64 + 1).to_be_bytes());
    licash::address::OwnerKeys::from_seed(&seed)
        .expect("a seed")
        .address()
}

/// Eight wallets paying at once, ten payments each: every one lands
/// once, none fails, and no sat is made or lost.
#[tokio::test(flavor = "multi_thread")]
async fn wallets_paying_at_once_each_land_once_and_lose_nothing() -> Result<()> {
    let ring = ring(8, 10).await?;
    ring.show();
    ensure!(ring.failed == 0, "{ring:?}");
    ensure!(ring.payments == 80, "{ring:?}");
    Ok(())
}

/// Ever more wallets paying at once, to where the hub stops keeping up:
/// each size's rate and times printed, its payments checked as above.
#[test]
#[ignore = "a long sweep: run with --ignored --nocapture"]
fn a_sweep_of_wallets_paying_at_once() -> Result<()> {
    // The wallets off the hub's CPUs, if it is given some.
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    if let Some(cpus) = wallet_cpus() {
        pin(&cpus);
        runtime.worker_threads(cpus.len());
        runtime.on_thread_start(move || pin(&cpus));
    }
    runtime.enable_all().build()?.block_on(sweep())
}

async fn sweep() -> Result<()> {
    ledger::gather();
    let sizes = std::env::var("LICASH_STRESS_WALLETS").unwrap_or_else(|_| "2,4,16,64,256".into());
    let sends: usize = match std::env::var("LICASH_STRESS_SENDS") {
        Ok(s) => s.parse().context("LICASH_STRESS_SENDS")?,
        Err(_) => 20,
    };
    for size in sizes.split(',') {
        let wallets: usize = size.trim().parse().context("LICASH_STRESS_WALLETS")?;
        ring(wallets, sends).await?.show();
    }
    Ok(())
}
