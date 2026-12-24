//! The machines the hub rents on GPU marketplaces to prove (docs/hub.md,
//! "Rented provers"): as many as its plan needs, at most as many as its
//! operator configured, through licash-rent's [`Fleet`].
//!
//! Every [`TICK`] the prover says what it wants ([`Prover::wanted`]): a
//! machine is rented, waited for, probed over SSH and handed to the prover
//! as a slot of its own; one idle and not needed is let go of. Machines
//! failing one after another pause the renting for a while (a market or the
//! image at fault, not one machine), and the operator is told. A hub with
//! no GPU of its own plans rented machines by one's benchmark, made once
//! per image and kept in `rent/bench.json`.
//!
//! What a rented machine is sent (a dispute's evidence) it sees: its host
//! is trusted with that, not with the proof, which the hub verifies.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
    },
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use base64::Engine as _;
use futures_util::future::BoxFuture;
use licash_rent::{Clore, Fleet, Machine, Market, Need, Policy, Pull, Vast};
use tokio::sync::mpsc;

use super::{
    prover::{Pool, Prover, Report, Speed},
    remote::{self, Outcome, Remote},
    Alert,
};

/// What the operator configured.
#[derive(Clone)]
pub struct Config {
    /// Each market's name ([`MARKETS`]) and its API key.
    pub keys: Vec<(String, String)>,
    /// The most machines rented at once.
    pub machines: usize,
    /// The most a machine may cost, USD an hour.
    pub usd_hour: f64,
    /// GPU models accepted, as parts of their names: those tested unless
    /// told ([`GPUS`]).
    pub gpus: Vec<String>,
    /// The image machines run (apps/hub/Dockerfile's `prover-worker`).
    pub image: String,
}

/// The markets the hub rents on.
pub const MARKETS: &[&str] = &["clore", "vast"];

/// The GPUs proofs were tested on: 24 GB, the Groth16 wrap's 21 GB fits.
pub const GPUS: &[&str] = &["RTX 3090", "RTX 4090"];

/// The port a machine's SSH server listens on.
const PORT: u16 = 2222;
/// Between two looks at what the prover wants.
pub(super) const TICK: Duration = Duration::from_secs(15);
/// Between two settlings of the ledger with the markets, and preflights.
const RECONCILE: Duration = Duration::from_secs(5 * 60);
/// A machine's probe takes at most this long.
const PROBE_WITHIN: Duration = Duration::from_secs(180);
/// A machine's benchmark takes at most this long.
const BENCH_WITHIN: Duration = Duration::from_secs(45 * 60);
/// Machines failing one after another so many times pause the renting.
const BREAKER: u32 = 3;
/// The first pause; each next one twice the last, up to [`MOST_PAUSE`].
const PAUSE: Duration = Duration::from_secs(10 * 60);
const MOST_PAUSE: Duration = Duration::from_secs(4 * 3600);
/// Between two benchmarks tried.
const BENCH_AGAIN: Duration = Duration::from_secs(60);
/// A rent that failed in every market is tried again after this, doubling
/// up to [`MOST_RENT_AGAIN`] while it fails.
const RENT_AGAIN: Duration = Duration::from_secs(60);
const MOST_RENT_AGAIN: Duration = Duration::from_secs(10 * 60);
/// A problem told of that changes (a balance, an error) is told again
/// at most this often: its changes meanwhile are logged.
const REMIND: Duration = Duration::from_secs(6 * 3600);
/// A machine nobody logs in to for so long exits by itself: one whose hub
/// is gone (let go of once idle 10 minutes by a hub that runs).
const IDLE_EXIT: u64 = 3600;

/// Its keys redacted: a log of it is no leak.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let markets: Vec<&str> = self.keys.iter().map(|(m, _)| m.as_str()).collect();
        f.debug_struct("Config")
            .field("markets", &markets)
            .field("machines", &self.machines)
            .field("usd_hour", &self.usd_hour)
            .field("gpus", &self.gpus)
            .field("image", &self.image)
            .finish()
    }
}

impl Config {
    /// What is wrong with it, if anything: told at startup.
    pub fn check(&self) -> Result<()> {
        ensure!(!self.keys.is_empty(), "no market configured");
        for (name, key) in &self.keys {
            ensure!(
                MARKETS.contains(&name.as_str()),
                "no market {name:?}: one of {}",
                MARKETS.join(", ")
            );
            ensure!(!key.trim().is_empty(), "the key of {name} is empty");
        }
        ensure!(self.machines >= 1, "at most 0 machines rented");
        ensure!(
            self.usd_hour.is_finite() && self.usd_hour > 0.0,
            "a machine at most {} USD an hour",
            self.usd_hour
        );
        ensure!(!self.image.trim().is_empty(), "no image for the machines");
        Ok(())
    }

    fn markets(&self) -> Result<Vec<Box<dyn Market>>> {
        self.keys
            .iter()
            .map(|(name, key)| -> Result<Box<dyn Market>> {
                let key = key.trim().to_owned();
                Ok(match name.as_str() {
                    "clore" => Box::new(Clore::new(key)),
                    "vast" => Box::new(Vast::new(key)),
                    other => bail!("no market {other:?}"),
                })
            })
            .collect()
    }

    fn policy(&self) -> Policy {
        // The host's side of a proof took 42 GB at its peak; the wrap is
        // bound by its CPU.
        let need = Need {
            gpus: self.gpus.clone(),
            gpu_ram_gb: 24.0,
            ram_gb: 64.0,
            cpus: 16,
            disk_gb: 40,
            usd_hour: self.usd_hour,
        };
        let mut policy = Policy::new(need, self.image.clone(), self.machines);
        policy.port = PORT;
        policy
    }
}

/// Seconds from a rent to a machine proving, at worst: one that does not
/// come up let go of, another rented and up, and probed.
pub(super) fn lead(policy: &Policy) -> f64 {
    2.0 * policy.up_within.as_secs_f64() + PROBE_WITHIN.as_secs_f64()
}

/// The machines failing one after another, and the pause they make.
#[derive(Default)]
struct Breaker {
    failures: u32,
    until: Option<Instant>,
    /// The next pause.
    pause: Duration,
    /// What the operator is told while paused.
    why: Option<String>,
}

/// The hub's renting: see the module.
pub(super) struct Renting {
    fleet: Fleet,
    prover: Prover,
    dir: PathBuf,
    image: String,
    /// The SSH client: `ssh`, unless a test's.
    ssh: String,
    lead: f64,
    /// The key the hub logs in to its machines with, made at each start.
    client: PathBuf,
    client_public: String,
    /// The machines rented, by the prover's slot.
    held: Mutex<HashMap<u64, Machine>>,
    breaker: Mutex<Breaker>,
    /// Whether rented machines' reference speed is known.
    referenced: AtomicBool,
    /// A benchmark running, and when one may be tried again.
    benching: AtomicBool,
    bench_again: Mutex<Option<Instant>>,
    /// What the operator was told of, by key, when, and whether it is
    /// still so: one gone and back within [`REMIND`] is logged.
    told: Mutex<BTreeMap<String, (String, Instant, bool)>>,
    /// While rents fail in every market: when to try again, and the wait
    /// after that.
    rent_again: Mutex<(Option<Instant>, Duration)>,
    /// Why the image can't be pulled, as its registry said last: nothing
    /// is rented meanwhile, as every machine would fail, billed.
    unpullable: Mutex<Option<String>>,
    /// Whether an image may be pulled by anyone: its registry asked,
    /// unless a test's.
    pullable: Arc<dyn Fn(String) -> BoxFuture<'static, Pull> + Send + Sync>,
    alert: OnceLock<Arc<Alert>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Renting {
    /// Rent for `prover` as `config` says, its state in `data/rent`. To be
    /// called before the prover admits any claim.
    pub(super) async fn start(data: &Path, config: &Config, prover: Prover) -> Result<Arc<Self>> {
        config.check()?;
        let (renting, reports) =
            Self::open(data, config.markets()?, config.policy(), prover, "ssh")?;
        tracing::info!(
            machines = config.machines,
            usd_hour = config.usd_hour,
            image = config.image,
            lead_min = renting.lead / 60.0,
            "renting machines to prove when needed"
        );
        Ok(Arc::new(renting).spawn(reports, TICK))
    }

    /// Run, looking at what the prover wants every `tick`.
    fn spawn(
        self: Arc<Self>,
        reports: mpsc::UnboundedReceiver<Report>,
        tick: Duration,
    ) -> Arc<Self> {
        tokio::spawn(self.clone().run(reports, tick));
        self
    }

    /// Renting on `markets` by `policy`, reaching machines with the SSH
    /// client `ssh`; not started.
    fn open(
        data: &Path,
        markets: Vec<Box<dyn Market>>,
        policy: Policy,
        prover: Prover,
        ssh: &str,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Report>)> {
        let dir = data.join("rent");
        let lead = lead(&policy);
        let machines = policy.machines;
        let image = policy.image.clone();
        let fleet = Fleet::open(&dir, markets, policy)?;
        let client = dir.join("client");
        remote::keygen(&client, "licash-hub")?;
        let client_public = remote::public_key(&client)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let pool = Pool {
            machines,
            lead,
            speed: None,
            why: "no machine rented is benchmarked yet".into(),
        };
        prover.rent_with(
            pool,
            Arc::new(move |report| {
                let _ = tx.send(report);
            }),
        )?;
        let renting = Self {
            fleet,
            prover,
            dir,
            image,
            ssh: ssh.to_owned(),
            lead,
            client,
            client_public,
            held: Mutex::default(),
            breaker: Mutex::default(),
            referenced: AtomicBool::new(false),
            benching: AtomicBool::new(false),
            bench_again: Mutex::default(),
            told: Mutex::default(),
            rent_again: Mutex::new((None, RENT_AGAIN)),
            unpullable: Mutex::default(),
            pullable: Arc::new(|image| {
                Box::pin(async move { licash_rent::pullable(&image).await })
            }),
            alert: OnceLock::new(),
        };
        Ok((renting, rx))
    }

    /// Tell the operator through `f` from now on.
    pub(super) fn alert_with(&self, f: Arc<Alert>) {
        let _ = self.alert.set(f);
    }

    async fn run(self: Arc<Self>, mut reports: mpsc::UnboundedReceiver<Report>, tick: Duration) {
        // Those an earlier run left: released.
        self.reconcile().await;
        let mut tick = tokio::time::interval(tick);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut reconciled = Instant::now();
        loop {
            tokio::select! {
                Some(report) = reports.recv() => self.on_report(report).await,
                _ = tick.tick() => {
                    self.reference();
                    self.step();
                    if reconciled.elapsed() >= RECONCILE {
                        reconciled = Instant::now();
                        self.reconcile().await;
                    }
                    self.tell();
                }
            }
        }
    }

    async fn reconcile(&self) {
        if let Err(e) = self.fleet.reconcile().await {
            tracing::warn!("renting: settling the ledger: {e:#}");
        }
        self.fleet.preflight().await;
        self.check_image().await;
    }

    /// Whether the markets can pull the image: a registry that does not
    /// say changes nothing.
    async fn check_image(&self) {
        let pull = (self.pullable)(self.image.clone()).await;
        let mut unpullable = lock(&self.unpullable);
        match pull {
            Pull::Yes => *unpullable = None,
            Pull::No(why) => *unpullable = Some(why),
            Pull::Unknown(why) => tracing::warn!("renting: checking the image: {why}"),
        }
    }

    /// Whether nothing may be rented now: paused, or the image unpullable.
    fn held_back(&self) -> bool {
        self.paused() || lock(&self.unpullable).is_some()
    }

    /// Rent what the prover wants, and let go of what it does not.
    fn step(self: &Arc<Self>) {
        let want = self.prover.wanted();
        if let Some(slot) = want.release {
            tracing::info!(slot, "a machine rented is idle and not needed: let go of");
            // Its slot stops, and tells so ([`Renting::on_report`]).
            self.prover.release(slot);
        }
        if want.rent == 0 || self.held_back() {
            return;
        }
        if lock(&self.rent_again)
            .0
            .is_some_and(|at| at > Instant::now())
        {
            return;
        }
        tracing::info!(machines = want.rent, "renting machines to prove");
        for _ in 0..want.rent {
            let slot = self
                .prover
                .renting(Instant::now() + Duration::from_secs_f64(self.lead));
            let me = self.clone();
            tokio::spawn(async move {
                if let Some((m, remote)) = me.bring_up(slot).await {
                    if !me.prover.up(slot, remote) {
                        me.forget(slot, &m, "no longer needed").await;
                    }
                }
            });
        }
    }

    /// Rented machines' reference speed, once: the hub's own GPU's, else
    /// the benchmark kept of this image, else one made on a machine rented.
    fn reference(self: &Arc<Self>) {
        if self.referenced.load(Ordering::SeqCst) || self.benching.load(Ordering::SeqCst) {
            return;
        }
        if !self.prover.probed() {
            return;
        }
        let known = match self.prover.own_gpu() {
            Some(own) => Some((own, "the hub's own GPU")),
            None => self.kept_bench().map(|speed| (speed, "rent/bench.json")),
        };
        if let Some((speed, from)) = known {
            tracing::info!(
                device = speed.device,
                segment_s = speed.segment,
                from,
                "rented machines are planned by a benchmark"
            );
            self.prover.reference(Ok(speed));
            self.referenced.store(true, Ordering::SeqCst);
            return;
        }
        if self.held_back() || lock(&self.bench_again).is_some_and(|at| at > Instant::now()) {
            return;
        }
        self.benching.store(true, Ordering::SeqCst);
        let me = self.clone();
        tokio::spawn(async move {
            me.bench().await;
            *lock(&me.bench_again) = Some(Instant::now() + BENCH_AGAIN);
            me.benching.store(false, Ordering::SeqCst);
        });
    }

    /// The benchmark kept of this image, if any.
    fn kept_bench(&self) -> Option<Speed> {
        let bytes = std::fs::read(self.dir.join("bench.json")).ok()?;
        let kept: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        if kept["image"].as_str() != Some(self.image.as_str()) {
            return None;
        }
        plausible(&kept["speed"], f64::INFINITY).ok()
    }

    /// Benchmark a machine rented, kept for this image; the machine then
    /// proves as any other.
    async fn bench(self: &Arc<Self>) {
        tracing::warn!("benchmarking a machine rented, as the hub has no GPU: minutes");
        let slot = self
            .prover
            .renting(Instant::now() + Duration::from_secs_f64(self.lead));
        let Some((m, remote)) = self.bring_up(slot).await else {
            self.prover
                .reference(Err("no machine could be rented to benchmark yet".into()));
            return;
        };
        let out = self.dir.join(format!("bench-{slot}"));
        let program = hex::encode(self.prover.program());
        let started = Instant::now();
        let (ran, out) = run_blocking(
            remote.clone(),
            "bench",
            vec!["bench.json".into(), program],
            out,
            BENCH_WITHIN,
            &["bench.json", "stdout"],
        )
        .await;
        let wall = started.elapsed().as_secs_f64();
        let measured = ran.and_then(|()| {
            let bytes = std::fs::read(out.join("bench.json")).context("no bench.json")?;
            let v: serde_json::Value = serde_json::from_slice(&bytes)?;
            Ok((plausible(&v, wall)?, v))
        });
        match measured {
            Ok((speed, v)) => {
                let _ = std::fs::remove_dir_all(&out);
                let kept = serde_json::json!({ "image": self.image, "speed": v });
                if let Err(e) = std::fs::write(self.dir.join("bench.json"), kept.to_string()) {
                    tracing::warn!("rent/bench.json not kept: {e}");
                }
                tracing::info!(
                    device = speed.device,
                    segment_s = speed.segment,
                    tail_s = speed.tail,
                    wall_s = wall,
                    "a machine rented benchmarked: rented machines are planned by it"
                );
                self.prover.reference(Ok(speed));
                self.referenced.store(true, Ordering::SeqCst);
                lock(&self.breaker).failures = 0;
                if !self.prover.up(slot, remote) {
                    self.forget(slot, &m, "no longer needed").await;
                }
            }
            Err(e) => {
                let why = format!("its benchmark failed: {e:#}");
                self.prover.reference(Err(format!(
                    "the benchmark of a machine rented failed, trying again: {e:#}"
                )));
                self.lose(slot, &m, &why, false).await;
            }
        }
    }

    /// Rent a machine for `slot`, wait for it, and probe it: one that is
    /// not up or does not prove as the hub's would is let go of. None:
    /// no machine, `slot` let go of.
    async fn bring_up(&self, slot: u64) -> Option<(Machine, Remote)> {
        let hosts = self.dir.join("hosts");
        let made = std::fs::create_dir_all(&hosts)
            .map_err(anyhow::Error::from)
            .and_then(|()| {
                remote::key_pair(&hosts.join(format!("{slot}.key")), "licash-hub-prover")
            });
        let (host_key, host_public) = match made {
            Ok(made) => made,
            Err(e) => {
                self.prover.release(slot);
                tracing::error!("renting: a machine's host key: {e:#}");
                return None;
            }
        };
        let env = launch_env(&self.client_public, &host_key);
        let m = match self.fleet.rent(&env).await {
            Ok(m) => m,
            Err(e) => {
                // The fleet tells the operator once no market rents.
                self.prover.release(slot);
                let mut again = lock(&self.rent_again);
                tracing::warn!(again_s = again.1.as_secs(), "renting a machine: {e:#}");
                // Once a round: rents failing together wait as one.
                if again.0.is_none_or(|at| at <= Instant::now()) {
                    *again = (
                        Some(Instant::now() + again.1),
                        (again.1 * 2).min(MOST_RENT_AGAIN),
                    );
                }
                return None;
            }
        };
        *lock(&self.rent_again) = (None, RENT_AGAIN);
        lock(&self.held).insert(slot, m.clone());
        let (host, port) = match self.fleet.wait_up(&m).await {
            Ok(at) => at,
            Err(e) => {
                // Let go of and avoided by the fleet.
                lock(&self.held).remove(&slot);
                self.prover.release(slot);
                self.failed(
                    &format!("{} machine {} not up: {e:#}", m.market, m.id),
                    false,
                );
                return None;
            }
        };
        let known_hosts = hosts.join(format!("{slot}.known"));
        if let Err(e) = std::fs::write(&known_hosts, remote::known_host(&host, port, &host_public))
        {
            self.lose(slot, &m, &format!("its known_hosts: {e}"), false)
                .await;
            return None;
        }
        let remote = Remote {
            ssh: self.ssh.clone(),
            host,
            port,
            key: self.client.clone(),
            known_hosts,
        };
        let out = self.dir.join(format!("probe-{slot}"));
        let program = hex::encode(self.prover.program());
        let (ran, out) = run_blocking(
            remote.clone(),
            "probe",
            vec![program],
            out,
            PROBE_WITHIN,
            &["stdout"],
        )
        .await;
        let verdict = ran.map_err(|e| (format!("{e:#}"), false)).and_then(|()| {
            let bytes = std::fs::read(out.join("stdout"))
                .map_err(|e| (format!("its probe: {e}"), false))?;
            let probe: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|e| (format!("its probe: {e}"), false))?;
            self.prover.fits_machine(&probe)
        });
        match verdict {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(&out);
                tracing::info!(
                    slot,
                    market = m.market,
                    id = m.id,
                    usd_hour = m.usd_hour,
                    "a machine rented is up"
                );
                Some((m, remote))
            }
            Err((why, image)) => {
                self.lose(slot, &m, &format!("its probe: {why}"), image)
                    .await;
                None
            }
        }
    }

    /// The machine of `slot` failed: let go of, avoided, and counted.
    async fn lose(&self, slot: u64, m: &Machine, why: &str, image: bool) {
        lock(&self.held).remove(&slot);
        self.prover.release(slot);
        self.fleet.fail(m, why).await;
        self.failed(
            &format!("{} machine {} failed: {why}", m.market, m.id),
            image,
        );
    }

    /// The machine of `slot` is let go of, not having failed.
    async fn forget(&self, slot: u64, m: &Machine, why: &str) {
        lock(&self.held).remove(&slot);
        self.prover.release(slot);
        if let Err(e) = self.fleet.release(&m.tag, why).await {
            tracing::warn!("renting: {e:#}");
        }
    }

    async fn on_report(&self, report: Report) {
        match report {
            Report::Did(slot) => {
                let m = lock(&self.held).get(&slot).cloned();
                if let Some(m) = m {
                    self.fleet.proven(&m);
                }
                *lock(&self.breaker) = Breaker::default();
            }
            Report::Lost(slot, why) => {
                let m = lock(&self.held).remove(&slot);
                if let Some(m) = m {
                    self.fleet.fail(&m, &why).await;
                    self.failed(
                        &format!("{} machine {} failed: {why}", m.market, m.id),
                        false,
                    );
                }
            }
            Report::Stopped(slot) => {
                let m = lock(&self.held).remove(&slot);
                if let Some(m) = m {
                    if let Err(e) = self.fleet.release(&m.tag, "not needed").await {
                        tracing::warn!("renting: {e:#}");
                    }
                }
            }
        }
    }

    /// A machine failed before it did its work: `image`, the image at
    /// fault, pauses the renting at once; else so many one after another.
    fn failed(&self, why: &str, image: bool) {
        tracing::warn!("renting: {why}");
        let mut b = lock(&self.breaker);
        b.failures += 1;
        if !image && b.failures < BREAKER {
            return;
        }
        let pause = match b.pause.is_zero() {
            true => PAUSE,
            false => b.pause,
        };
        b.until = Some(Instant::now() + pause);
        b.pause = (pause * 2).min(MOST_PAUSE);
        let what = match image {
            true => why.to_owned(),
            false => format!(
                "{} machines failed one after another, the last: {why}",
                b.failures
            ),
        };
        b.failures = 0;
        b.why = Some(format!(
            "renting paused for {} min: {what}",
            pause.as_secs() / 60
        ));
    }

    /// Whether renting is paused now.
    fn paused(&self) -> bool {
        let mut b = lock(&self.breaker);
        match b.until {
            Some(until) if until > Instant::now() => true,
            Some(_) => {
                b.until = None;
                b.why = None;
                false
            }
            None => false,
        }
    }

    /// Tell the operator of each problem as it starts, and again if it
    /// changed or came back, at most every [`REMIND`]: meanwhile logged.
    fn tell(&self) {
        let Some(alert) = self.alert.get() else {
            return;
        };
        let mut now: BTreeMap<String, String> = self
            .fleet
            .problems()
            .into_iter()
            .map(|p| (p.key, p.what))
            .collect();
        if let Some(why) = lock(&self.breaker).why.clone() {
            now.insert("paused".into(), why);
        }
        if let Some(why) = lock(&self.unpullable).clone() {
            now.insert(
                "image".into(),
                format!(
                    "nothing is rented, as no market could run the machines' image {}: {why} \
                     (a package of ghcr.io is private until made public, docs/hub.md)",
                    self.image
                ),
            );
        }
        let mut told = lock(&self.told);
        for (key, (what, _, live)) in told.iter_mut() {
            if *live && !now.contains_key(key) {
                tracing::info!(key, "renting: no longer: {what}");
                *live = false;
            }
        }
        told.retain(|_, (_, at, live)| *live || at.elapsed() < REMIND);
        for (key, what) in now {
            match told.get_mut(&key) {
                Some((was, _, live)) if *live && *was == what => {}
                Some((was, at, live)) if at.elapsed() < REMIND => {
                    tracing::warn!(key, "renting: {what}");
                    *was = what;
                    *live = true;
                }
                _ => {
                    alert(&format!("renting machines to prove: {what}"));
                    told.insert(key, (what, Instant::now(), true));
                }
            }
        }
    }
}

/// The cycles of a unit of a benchmark (sp1/host/src/bench.rs, `UNIT`).
const BENCH_UNIT: u64 = 1 << 22;

/// Whether a machine's benchmark (`v`, its `bench.json`), which took
/// `wall` seconds here, is one to plan by: of the unit the prover
/// measures, on a GPU, no faster than the GPUs rented are (an RTX 3090
/// takes 1.33 s a unit and 45 s for the wrap, docs/sp1.md), and accounting
/// for a third of the time it took at least (a compressed proof of its
/// `cycles`, then a Groth16 one of them). The machine is not trusted: one
/// that lies slow makes the hub rent more; one that lies fast is caught,
/// within a few times.
fn plausible(v: &serde_json::Value, wall: f64) -> Result<Speed> {
    let speed = Speed::from_json(v).context("its bench.json")?;
    ensure!(speed.device != "cpu", "it benchmarked no GPU");
    ensure!(
        speed.segment_cycles == BENCH_UNIT,
        "a benchmark of units of {} cycles",
        speed.segment_cycles
    );
    ensure!(
        speed.segment.is_finite() && speed.segment >= 0.25,
        "a unit in {} s",
        speed.segment
    );
    ensure!(
        speed.tail.is_finite() && speed.tail >= 10.0,
        "a wrap in {} s",
        speed.tail
    );
    if wall.is_finite() {
        let units =
            (v["cycles"].as_u64().unwrap_or(0) as f64 / BENCH_UNIT as f64).clamp(1.0, 1024.0);
        let worked = 2.0 * speed.segment * units + speed.tail;
        ensure!(
            worked <= wall && worked >= wall / 3.0,
            "its benchmark says {worked:.0} s of {wall:.0} s taken"
        );
    }
    Ok(speed)
}

/// What a machine is started with (apps/hub/prover-worker/entrypoint.sh):
/// the hub's key to log in with, the host key it pins, the port, and its
/// exit once idle.
fn launch_env(client_public: &str, host_key: &[u8]) -> Vec<(String, String)> {
    [
        ("LICASH_PROVER_SSH_KEYS", client_public.to_owned()),
        (
            "LICASH_PROVER_HOST_KEY",
            base64::engine::general_purpose::STANDARD.encode(host_key),
        ),
        ("LICASH_PROVER_SSH_PORT", PORT.to_string()),
        ("LICASH_PROVER_IDLE_EXIT", IDLE_EXIT.to_string()),
    ]
    .map(|(k, v)| (k.to_owned(), v))
    .into()
}

/// Check renting as `config` says, with no hub running: each market's key,
/// balance and offers that fit; with `machine`, one rented, waited for,
/// probed for `programs` over SSH and released (some cents). Its ledger is
/// `data/rent-test`, apart from the hub's. What it found, line by line;
/// an error if no market could rent, or the machine failed.
pub async fn rent_test(
    data: &Path,
    config: &Config,
    programs: &[[u8; 32]],
    machine: bool,
    say: &dyn Fn(&str),
) -> Result<()> {
    config.check()?;
    let policy = config.policy();
    let need = policy.need.clone();
    let mut usable = 0;
    for market in config.markets()? {
        let name = market.name().to_owned();
        let balance = match market.balance().await {
            Ok(b) => b,
            Err(e) => {
                say(&format!("{name}: {e}"));
                continue;
            }
        };
        let mut offers = match market.offers(&need).await {
            Ok(offers) => offers,
            Err(e) => {
                say(&format!(
                    "{name}: key accepted, balance {balance:.2} USD; offers: {e}"
                ));
                continue;
            }
        };
        offers.retain(|o| need.fits(o));
        offers.sort_by(|a, b| a.usd_hour.total_cmp(&b.usd_hour));
        let lease = f64::from(policy.lease_hours.max(1));
        match offers.first() {
            None => say(&format!(
                "{name}: key accepted, balance {balance:.2} USD; no offer fits (GPUs {}, \
                 {:.0} GB of GPU memory, {:.0} GB of memory, {} threads, at most {:.2} USD an hour)",
                need.gpus.join(", "),
                need.gpu_ram_gb,
                need.ram_gb,
                need.cpus,
                need.usd_hour
            )),
            Some(cheapest) => {
                let funded = balance >= cheapest.usd_hour * lease;
                say(&format!(
                    "{name}: key accepted, balance {balance:.2} USD{}; {} offers fit, the \
                     cheapest {:.2} USD an hour ({}, {:.0} GB, {} threads)",
                    match funded {
                        true => "",
                        false => " (under a lease of the cheapest: it rents none)",
                    },
                    offers.len(),
                    cheapest.usd_hour,
                    cheapest.gpu,
                    cheapest.ram_gb,
                    cheapest.cpus
                ));
                usable += usize::from(funded);
            }
        }
    }
    ensure!(usable > 0, "no market could rent a machine now");
    match licash_rent::pullable(&config.image).await {
        Pull::Yes => say(&format!(
            "the image {} may be pulled by anyone",
            config.image
        )),
        Pull::No(why) => bail!(
            "no market could run the image {}: {why} (a package of ghcr.io is private until \
             made public)",
            config.image
        ),
        Pull::Unknown(why) => say(&format!("the image {}: unknown, {why}", config.image)),
    }
    if !machine {
        return Ok(());
    }
    let dir = data.join("rent-test");
    let mut policy = policy;
    policy.machines = 1;
    let fleet = Fleet::open(&dir, config.markets()?, policy)?;
    // One an earlier test left: released.
    fleet.reconcile().await?;
    let client = dir.join("client");
    remote::keygen(&client, "licash-hub")?;
    let (host_key, host_public) = remote::key_pair(&dir.join("host"), "licash-hub-prover")?;
    let env = launch_env(&remote::public_key(&client)?, &host_key);
    say("renting a machine: up within some minutes");
    let started = Instant::now();
    let m = fleet.rent(&env).await?;
    say(&format!(
        "rented {} machine {} at {:.2} USD an hour, waiting for it",
        m.market, m.id, m.usd_hour
    ));
    let tested = async {
        let (host, port) = fleet.wait_up(&m).await?;
        say(&format!(
            "up at {host}:{port} after {} s, probing it",
            started.elapsed().as_secs()
        ));
        let known_hosts = dir.join("known_hosts");
        std::fs::write(&known_hosts, remote::known_host(&host, port, &host_public))?;
        let remote = Remote {
            ssh: "ssh".into(),
            host,
            port,
            key: client.clone(),
            known_hosts,
        };
        let program = hex::encode(programs.first().context("no program")?);
        let (ran, out) = run_blocking(
            remote,
            "probe",
            vec![program],
            dir.join("probe"),
            PROBE_WITHIN,
            &["stdout"],
        )
        .await;
        ran?;
        let report = std::fs::read(out.join("stdout"))?;
        let probe: serde_json::Value = serde_json::from_slice(&report)?;
        say(&format!("its probe: {probe}"));
        super::prover::machine_fits(&probe, programs).map_err(|(why, _)| anyhow::anyhow!(why))
    }
    .await;
    match &tested {
        Ok(()) => fleet.release(&m.tag, "tested").await?,
        Err(e) => fleet.fail(&m, &format!("{e:#}")).await,
    }
    say(&format!("released {} machine {}", m.market, m.id));
    tested.context("the machine rented")?;
    say("it proves as the hub's own prover would");
    Ok(())
}

/// Run `command args` on `remote` off the runtime, in `out` (made): how it
/// ended, and `out`.
async fn run_blocking(
    remote: Remote,
    command: &'static str,
    args: Vec<String>,
    out: PathBuf,
    within: Duration,
    outputs: &'static [&'static str],
) -> (Result<()>, PathBuf) {
    let dir = out.clone();
    let ran = tokio::task::spawn_blocking(move || -> Result<()> {
        std::fs::create_dir_all(&dir)?;
        let log = dir.join("prover.log");
        let job = remote::Job {
            command,
            args,
            inputs: Vec::new(),
            outputs,
            out: &dir,
            log: &log,
            within,
        };
        match remote.run(&job, &|| false) {
            Outcome::Done => Ok(()),
            Outcome::Stopped => bail!("{command} stopped"),
            Outcome::Failed(why) | Outcome::Lost(why) => bail!("{command}: {why}"),
        }
    })
    .await;
    let ran = ran.unwrap_or_else(|e| Err(anyhow::anyhow!("{command} panicked: {e}")));
    (ran, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use licash_rent::{Error, Launch, Offer, Rental, State};
    use lichen_babe::Suite;
    use std::process::Command;

    /// A market of one offer, its machine's SSH port at `port` here.
    struct Fake {
        port: u16,
        book: Arc<Mutex<Book>>,
    }

    #[derive(Default)]
    struct Book {
        rentals: Vec<Rental>,
        env: Vec<(String, String)>,
        released: Vec<String>,
    }

    #[async_trait]
    impl Market for Fake {
        fn name(&self) -> &str {
            "vast"
        }
        async fn offers(&self, need: &Need) -> Result<Vec<Offer>, Error> {
            let offer = Offer {
                id: "1".into(),
                host: "h1".into(),
                gpu: "RTX 4090".into(),
                gpu_ram_gb: 24.0,
                ram_gb: 128.0,
                cpus: 32,
                usd_hour: 0.4,
            };
            Ok([offer].into_iter().filter(|o| need.fits(o)).collect())
        }
        async fn rent(&self, _: &Offer, launch: &Launch) -> Result<Option<String>, Error> {
            let mut b = lock(&self.book);
            let id = format!("r{}", b.rentals.len() + 1);
            b.env = launch.env.clone();
            b.rentals.push(Rental {
                id: id.clone(),
                host: "h1".into(),
                image: launch.image.clone(),
                created: licash_store::now(),
                tag: Some(launch.tag.clone()),
                usd_hour: 0.4,
                state: State::Running,
                ports: vec![(launch.port, "8.8.8.8".into(), self.port)],
                ends: None,
            });
            Ok(Some(id))
        }
        async fn rentals(&self) -> Result<Vec<Rental>, Error> {
            Ok(lock(&self.book).rentals.clone())
        }
        async fn extend(&self, _: &str, _: i64) -> Result<(), Error> {
            Ok(())
        }
        async fn release(&self, id: &str) -> Result<(), Error> {
            let mut b = lock(&self.book);
            b.rentals.retain(|r| r.id != id);
            b.released.push(id.to_owned());
            Ok(())
        }
        async fn balance(&self) -> Result<f64, Error> {
            Ok(10.0)
        }
    }

    /// A benchmark is planned by if it is one a GPU rented could make in
    /// the time it took: not one too fast, nor of times that are none.
    #[test]
    fn a_machines_benchmark_is_not_taken_at_its_word() {
        let bench = |segment: f64, tail: f64| {
            serde_json::json!({
                "device": "cuda",
                "cycles": 65_400_000u64,
                "segment_cycles": BENCH_UNIT,
                "segment": segment,
                "tail": tail,
            })
        };
        // An RTX 3090's (docs/sp1.md), in the time a benchmark takes.
        assert!(plausible(&bench(1.33, 45.0), 150.0).is_ok());
        assert!(plausible(&bench(1.33, 45.0), f64::INFINITY).is_ok());
        // Faster than it took, or than it ran.
        assert!(plausible(&bench(1.33, 45.0), 80.0).is_err());
        assert!(plausible(&bench(0.3, 12.0), 150.0).is_err());
        // No GPU's, or no times.
        assert!(plausible(&bench(0.01, 45.0), 150.0).is_err());
        assert!(plausible(&bench(1.33, -500.0), 150.0).is_err());
        assert!(plausible(&bench(f64::NAN, 45.0), 150.0).is_err());
        let mut cpu = bench(1.33, 45.0);
        cpu["device"] = "cpu".into();
        assert!(plausible(&cpu, 150.0).is_err());
        let mut other = bench(1.33, 45.0);
        other["segment_cycles"] = 1_000_000.into();
        assert!(plausible(&other, 150.0).is_err());
    }

    /// A problem is told as it starts, not again as its details change,
    /// nor as it comes and goes: once gone for long and back, again.
    #[tokio::test]
    async fn a_problem_is_told_once_not_as_its_details_change() {
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let prover = super::super::prover::tests::fake(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["no GPU"]}'"#,
        );
        let market = Fake {
            port: 1,
            book: Arc::default(),
        };
        let policy = Config {
            keys: vec![("vast".into(), "k".into())],
            machines: 1,
            usd_hour: 1.0,
            gpus: GPUS.iter().map(|g| g.to_string()).collect(),
            image: "ghcr.io/x/prover:1".into(),
        }
        .policy();
        let (renting, _reports) =
            Renting::open(dir.path(), vec![Box::new(market)], policy, prover, "ssh").unwrap();
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        renting.alert_with(Arc::new(move |m| lock(&kept).push(m.to_owned())));
        let why = |what: Option<&str>| lock(&renting.breaker).why = what.map(str::to_owned);
        why(Some("paused: 7.10 USD left"));
        renting.tell();
        renting.tell();
        assert_eq!(lock(&told).len(), 1);
        why(Some("paused: 7.05 USD left"));
        renting.tell();
        assert_eq!(lock(&told).len(), 1, "a detail changed: logged");
        // Gone and back soon after (a price near the cap, flapping): logged.
        why(None);
        renting.tell();
        why(Some("paused: 7.00 USD left"));
        renting.tell();
        assert_eq!(lock(&told).len(), 1, "{:?}", lock(&told));
        // Back after long: told again.
        why(None);
        renting.tell();
        for (_, at, _) in lock(&renting.told).values_mut() {
            *at -= REMIND;
        }
        why(Some("paused: 6.90 USD left"));
        renting.tell();
        assert_eq!(lock(&told).len(), 2, "{:?}", lock(&told));
    }

    /// An image no market could pull: nothing rented, the operator told;
    /// a registry that does not say changes nothing.
    #[tokio::test]
    async fn nothing_is_rented_with_an_image_no_market_could_pull() {
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let prover = super::super::prover::tests::fake(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["no GPU"]}'"#,
        );
        let market = Fake {
            port: 1,
            book: Arc::default(),
        };
        let policy = Config {
            keys: vec![("vast".into(), "k".into())],
            machines: 1,
            usd_hour: 1.0,
            gpus: GPUS.iter().map(|g| g.to_string()).collect(),
            image: "ghcr.io/x/prover:1".into(),
        }
        .policy();
        let (mut renting, _reports) =
            Renting::open(dir.path(), vec![Box::new(market)], policy, prover, "ssh").unwrap();
        let said: Arc<Mutex<Pull>> = Arc::new(Mutex::new(Pull::No("404".into())));
        let says = said.clone();
        renting.pullable = Arc::new(move |_| {
            let pull = lock(&says).clone();
            Box::pin(async move { pull })
        });
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        renting.alert_with(Arc::new(move |m| lock(&kept).push(m.to_owned())));
        renting.check_image().await;
        assert!(renting.held_back());
        renting.tell();
        assert!(
            lock(&told).iter().any(|m| m.contains("ghcr.io/x/prover:1")),
            "{:?}",
            lock(&told)
        );
        *lock(&said) = Pull::Unknown("down".into());
        renting.check_image().await;
        assert!(renting.held_back());
        *lock(&said) = Pull::Yes;
        renting.check_image().await;
        assert!(!renting.held_back());
    }

    /// A hub with no GPU rents a machine, benchmarks it, keeps the
    /// benchmark, proves a dispute's statement on it, and lets it go.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hub_without_a_gpu_benchmarks_a_machine_rented_and_proves_on_it() {
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // The machine's SSH server, as far as being up goes.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Ok((mut conn, _)) = listener.accept().await {
                let _ = conn.write_all(b"SSH-2.0-fake\r\n").await;
            }
        });
        let program = hex::encode([7u8; 32]);
        let machine = dir.path().join("machine");
        std::fs::create_dir_all(&machine).unwrap();
        let ssh = remote::test_machine(
            &machine,
            &format!(
                r#"case "$1" in
probe) echo '{{"device":"cuda","programs":["{program}"],"problems":[]}}' ;;
bench) sleep 11; echo '{{"device":"cuda","cycles":4194304,"segment_cycles":4194304,"segment":0.25,"tail":10.0}}' > "$2" ;;
hp-prove) echo "{{\"image_id\":\"$4\",\"seal\":\"0a0b\"}}" > proof.json ;;
*) exit 3 ;;
esac"#
            ),
        )
        .ssh;
        let prover = super::super::prover::tests::fake(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["no GPU"]}'"#,
        );
        let book = Arc::new(Mutex::new(Book::default()));
        let market = Fake {
            port,
            book: book.clone(),
        };
        let mut policy = Config {
            keys: vec![("vast".into(), "k".into())],
            machines: 1,
            usd_hour: 1.0,
            gpus: GPUS.iter().map(|g| g.to_string()).collect(),
            image: "ghcr.io/x/prover:1".into(),
        }
        .policy();
        policy.up_within = Duration::from_secs(30);
        let (mut renting, reports) = Renting::open(
            dir.path(),
            vec![Box::new(market)],
            policy,
            prover.clone(),
            &ssh,
        )
        .unwrap();
        renting.fleet.simulate_public_machine();
        renting.pullable = Arc::new(|_| Box::pin(async { Pull::Yes }));
        let renting = Arc::new(renting).spawn(reports, Duration::from_millis(200));
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        renting.alert_with(Arc::new(move |m| lock(&kept).push(m.to_owned())));
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !f() {
                assert!(start.elapsed() < Duration::from_secs(60), "{what}");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let r = renting.clone();
        tokio::task::spawn_blocking(move || {
            until("benchmarked", &|| r.referenced.load(Ordering::SeqCst));
        })
        .await
        .unwrap();
        // Started with the hub's keys and its pinned host key.
        let env = lock(&book).env.clone();
        let value = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(value("LICASH_PROVER_SSH_PORT").as_deref(), Some("2222"));
        assert!(value("LICASH_PROVER_SSH_KEYS")
            .unwrap()
            .starts_with("ssh-ed25519 "));
        assert!(value("LICASH_PROVER_HOST_KEY").is_some());
        let kept = std::fs::read_to_string(dir.path().join("rent/bench.json")).unwrap();
        assert!(kept.contains("ghcr.io/x/prover:1"), "{kept}");
        // A dispute's proof: the machine benchmarked makes it.
        prover.freeze(&[1; 32], b"input", None).unwrap();
        prover.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        let p = prover.clone();
        tokio::task::spawn_blocking(move || {
            until("proved there", &|| {
                p.proof(&[1; 32], &[7; 32]).unwrap() == Some(vec![10, 11])
            });
        })
        .await
        .unwrap();
        // Let go of: released on its market.
        let slot = *lock(&renting.held).keys().next().unwrap();
        prover.release(slot);
        let b = book.clone();
        tokio::task::spawn_blocking(move || {
            until("released", &|| lock(&b).released == ["r1"]);
        })
        .await
        .unwrap();
        assert!(lock(&told).is_empty(), "{:?}", lock(&told));
    }

    /// A hub with no GPU keeping a header chain, its rented machines'
    /// benchmark kept: a dispute waits for a batch of the chain, so a
    /// machine is rented and proves it, then the dispute's statement, and
    /// then waits. The hub's prover stays free and the machine is let go
    /// of on its market. (Its thread held the prover's state for good once
    /// done, spinning: renting, responding and requests all stopped.)
    #[test]
    fn a_hub_without_a_gpu_proves_a_disputes_batch_and_statement_on_a_machine_rented() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.block_on(proves_a_disputes_batch_and_statement_on_a_machine_rented())
        }));
        // Not waited for: a worker the prover held would never end.
        runtime.shutdown_timeout(Duration::from_secs(1));
        if let Err(panic) = ran {
            std::panic::resume_unwind(panic);
        }
    }

    async fn proves_a_disputes_batch_and_statement_on_a_machine_rented() {
        use super::super::prover::tests::{chained, fake_with, lockable};
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Ok((mut conn, _)) = listener.accept().await {
                let _ = conn.write_all(b"SSH-2.0-fake\r\n").await;
            }
        });
        let (program, chain_program) = (hex::encode([7u8; 32]), hex::encode([9u8; 32]));
        let machine = dir.path().join("machine");
        std::fs::create_dir_all(&machine).unwrap();
        let ssh = remote::test_machine(
            &machine,
            &format!(
                r#"case "$1" in
probe) echo '{{"device":"cuda","programs":["{program}","{chain_program}"],"problems":[]}}' ;;
chain-prove) echo receipt > receipt ;;
hp-prove) echo "{{\"image_id\":\"$4\",\"seal\":\"0a0b\"}}" > proof.json ;;
*) exit 3 ;;
esac"#
            ),
        )
        .ssh;
        // The hub's own prover: no GPU; the receipts it checks verify.
        let chain = chained(dir.path(), None).await;
        let prover = fake_with(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["no GPU"]}'"#,
            Some(chain.clone()),
        );
        let image = "ghcr.io/x/prover:1";
        std::fs::create_dir_all(dir.path().join("rent")).unwrap();
        let speed = r#"{"device":"cuda","cycles":4194304,"segment_cycles":4194304,"segment":0.25,"tail":10.0}"#;
        std::fs::write(
            dir.path().join("rent/bench.json"),
            format!(r#"{{"image":"{image}","speed":{speed}}}"#),
        )
        .unwrap();
        let book = Arc::new(Mutex::new(Book::default()));
        let market = Fake {
            port,
            book: book.clone(),
        };
        let mut policy = Config {
            keys: vec![("vast".into(), "k".into())],
            machines: 1,
            usd_hour: 1.0,
            gpus: GPUS.iter().map(|g| g.to_string()).collect(),
            image: image.into(),
        }
        .policy();
        policy.up_within = Duration::from_secs(30);
        let (mut renting, reports) = Renting::open(
            dir.path(),
            vec![Box::new(market)],
            policy,
            prover.clone(),
            &ssh,
        )
        .unwrap();
        renting.fleet.simulate_public_machine();
        renting.pullable = Arc::new(|_| Box::pin(async { Pull::Yes }));
        let renting = Arc::new(renting).spawn(reports, Duration::from_millis(200));
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        renting.alert_with(Arc::new(move |m| lock(&kept).push(m.to_owned())));
        let until = |what: &'static str, f: Box<dyn Fn() -> bool + Send>| async move {
            tokio::task::spawn_blocking(move || {
                let start = Instant::now();
                while !f() {
                    assert!(start.elapsed() < Duration::from_secs(60), "{what}");
                    std::thread::sleep(Duration::from_millis(50));
                }
            })
            .await
            .unwrap();
        };
        // A dispute waits for the chain through block 8: a machine is
        // rented for it, and proves it.
        chain.demand(8);
        let c = chain.clone();
        until(
            "the batch proven there",
            Box::new(move || c.receipt_through(8).is_some()),
        )
        .await;
        assert_eq!(lock(&book).rentals.len(), 1);
        // Its statement, frozen with the receipt: proven there too.
        prover.freeze(&[1; 32], b"input", None).unwrap();
        prover.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        let p = prover.clone();
        until(
            "the statement proven there",
            Box::new(move || p.proof(&[1; 32], &[7; 32]).unwrap() == Some(vec![10, 11])),
        )
        .await;
        // Not the runtime's timer: a worker the prover held would stop it.
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            lockable(&prover, Duration::from_secs(3)),
            "the machine's thread holds the prover"
        );
        // Let go of: released on its market, by the renting still running.
        let slot = *lock(&renting.held).keys().next().unwrap();
        prover.release(slot);
        let b = book.clone();
        until("released", Box::new(move || lock(&b).released == ["r1"])).await;
        assert_eq!(lock(&book).rentals.len(), 0);
        assert!(lock(&told).is_empty(), "{:?}", lock(&told));
    }
}
