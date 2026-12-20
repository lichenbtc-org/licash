//! The machines a hub rents, through every market the operator
//! configured.
//!
//! [`Fleet::rent`] takes the cheapest offer that fits among all markets,
//! writing the rental to the ledger before asking; one market down, out of
//! funds or refusing, it goes on with the next offer. [`Fleet::wait_up`]
//! waits for the machine's port to answer, and lets go of a machine that
//! does not in time, avoiding it for a while. [`Fleet::release`] ends one.
//! [`Fleet::reconcile`], run at start and every few minutes, settles the
//! ledger with what the markets list: a rental a market made without
//! telling is found, one asked of no avail is closed, one this process
//! does not hold (left by an earlier run) or that went down is released,
//! a release that failed is tried again, and the leases of those held are
//! extended. Only what the ledger names is ever released. After a machine
//! failed, those that did their work before ([`Fleet::proven`]) are rented
//! first for a while; [`Fleet::preflight`] tells, without renting, whether
//! any market could rent now.
//!
//! What the operator is to hear of is in [`Fleet::problems`]: a rent that
//! failed in every market, a release that keeps failing, a market not
//! listed while ours are open, a lease not extended, and an old rental
//! labelled as ours that the ledger does not name (told of, never
//! released). A market down while another rents is no problem, only
//! logged.

use std::{
    collections::{BTreeMap, HashSet},
    net::SocketAddr,
    path::Path,
    sync::Mutex,
    time::Duration,
};

use anyhow::{bail, Context, Result};
use rand_core::{OsRng, RngCore};
use tokio::{io::AsyncReadExt, net::TcpStream, time::timeout};
use tracing::{info, warn};

use crate::{
    ledger::{Entry, Ledger},
    Error, Launch, Market, Need, Offer, Rental, State,
};

/// What the fleet rents and how. Set by the operator.
#[derive(Clone, Debug)]
pub struct Policy {
    pub need: Need,
    pub image: String,
    /// The port the image serves.
    pub port: u16,
    /// What the port's server says first (`SSH-`), if anything: a port
    /// that takes a connection but says not that is not up yet.
    pub greeting: Option<String>,
    /// The most machines rented at once, released ones not counted; all
    /// open rentals, those included, are at most twice as many.
    pub machines: usize,
    /// Hours a market keeps a machine unless extended, where it keeps a
    /// lease: what a machine costs at most once the fleet is gone.
    pub lease_hours: u32,
    /// How long a machine may take to be up, from its rent.
    pub up_within: Duration,
    /// How long a market may take to list a rental it did not tell of.
    pub listed_within: Duration,
    /// How long a machine that failed is avoided.
    pub avoid_for: Duration,
}

impl Policy {
    /// A policy for `image` with `need`, at most `machines`, otherwise as
    /// tried on clore.ai and vast.ai.
    pub fn new(need: Need, image: String, machines: usize) -> Self {
        Self {
            need,
            image,
            port: 22,
            greeting: Some("SSH-".into()),
            machines,
            lease_hours: 3,
            up_within: Duration::from_secs(20 * 60),
            listed_within: Duration::from_secs(10 * 60),
            avoid_for: Duration::from_secs(24 * 3600),
        }
    }
}

/// A rented machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub tag: String,
    pub market: String,
    /// The market's id for it.
    pub id: String,
    pub host: String,
    pub usd_hour: f64,
}

/// What the operator is to hear of, by a key that stays the same while
/// it lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub key: String,
    pub what: String,
}

/// After a machine failed, for so long, the machines that did their work
/// before are rented first, cheaper or not: one that fails on purpose (a
/// host stalling the hub's proofs) is not to be met again and again by
/// listing itself cheapest.
const WARY: i64 = 6 * 3600;

/// Offers tried at most for one rent.
const TRIES: usize = 6;
/// How long a release may keep failing before the operator hears of it.
const RELEASE_FAILING: i64 = 15 * 60;
/// A lease extended when it ends sooner than this.
const LEASE_MARGIN: i64 = 45 * 60;
/// Seconds between our ask and its market's time for the rental, either
/// way: their clocks' skew, and a create paced or tried again (clore's,
/// at most about 150 s). An order made outside it is not found: an orphan
/// its lease ends.
const SKEW: i64 = 300;
/// Every rental's tag starts so.
const TAG_PREFIX: &str = "licash-";
/// A labelled rental unknown to the ledger is told of once this old (a
/// fleet sharing the account holds its own for a proof's while, not so
/// long).
const STRAY_AFTER: i64 = 12 * 3600;

pub struct Fleet {
    markets: Vec<Box<dyn Market>>,
    policy: Policy,
    ledger: Mutex<Ledger>,
    /// The rentals this process rented and has not let go of.
    held: Mutex<HashSet<String>>,
    /// What the operator is to hear of, and until when if it ends by
    /// itself.
    problems: Mutex<BTreeMap<String, (String, Option<i64>)>>,
    /// Since when each market could not be listed, while it cannot.
    unlisted: Mutex<BTreeMap<String, i64>>,
    /// Taken by a rent and a reconcile, one at a time: a rent's count and
    /// choice of machine stay true, and a reconcile never sees a rent
    /// half done.
    turn: tokio::sync::Mutex<()>,
    /// Between two looks at a market for a rental (a test's is short).
    poll: Duration,
    /// When a machine last failed ([`Fleet::fail`]).
    failed_at: Mutex<Option<i64>>,
    wire: Wire,
}

fn now() -> i64 {
    licash_store::now()
}

/// The first of `addrs`, what `host` resolved to, that is public: every
/// one is checked, a literal address and a local name as well.
fn public_address(host: &str, addrs: Vec<SocketAddr>) -> Result<SocketAddr> {
    addrs
        .into_iter()
        .find(|a| licash_api::host::public_ip(a.ip()))
        .with_context(|| format!("{host} is at no public address"))
}

/// How a machine's host is looked up and connected to. The tests' is
/// faked, with no network.
#[derive(Default)]
struct Wire {
    #[cfg(any(test, feature = "testing"))]
    fake: Option<FakeWire>,
}

impl Wire {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(fake) = &self.fake {
            return Ok(fake.resolve(host, port));
        }
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }

    async fn connect(&self, to: SocketAddr) -> std::io::Result<TcpStream> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(fake) = &self.fake {
            return fake.connect(to).await;
        }
        TcpStream::connect(to).await
    }
}

#[cfg(any(test, feature = "testing"))]
const PUBLIC: &str = "8.8.8.8";

/// What the names of a test resolve to, and every address connected to,
/// which is reached on this machine's own port of that number.
#[cfg(any(test, feature = "testing"))]
#[derive(Default)]
struct FakeWire {
    names: std::collections::HashMap<String, Vec<std::net::IpAddr>>,
    /// What a name not in `names` resolves to.
    otherwise: Vec<std::net::IpAddr>,
    dialed: Mutex<Vec<SocketAddr>>,
}

#[cfg(any(test, feature = "testing"))]
impl FakeWire {
    fn resolve(&self, host: &str, port: u16) -> Vec<SocketAddr> {
        let ips = self.names.get(host).unwrap_or(&self.otherwise);
        ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect()
    }

    async fn connect(&self, to: SocketAddr) -> std::io::Result<TcpStream> {
        self.dialed.lock().unwrap().push(to);
        TcpStream::connect(("127.0.0.1", to.port())).await
    }
}

impl Fleet {
    /// The fleet of `markets`, its ledger `dir/rentals.sqlite` (made, with
    /// `dir`, if there is none).
    pub fn open(dir: &Path, markets: Vec<Box<dyn Market>>, policy: Policy) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
        let mut names = HashSet::new();
        for m in &markets {
            if !names.insert(m.name().to_string()) {
                bail!("market {} configured twice", m.name());
            }
        }
        let ledger = Ledger::open(&dir.join("rentals.sqlite"))?;
        Ok(Self {
            markets,
            policy,
            ledger: Mutex::new(ledger),
            held: Mutex::new(HashSet::new()),
            problems: Mutex::new(BTreeMap::new()),
            unlisted: Mutex::new(BTreeMap::new()),
            turn: tokio::sync::Mutex::new(()),
            poll: Duration::from_secs(5),
            failed_at: Mutex::new(None),
            wire: Wire::default(),
        })
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    fn ledger(&self) -> std::sync::MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn market(&self, name: &str) -> Option<&dyn Market> {
        self.markets.iter().find(|m| m.name() == name).map(|m| &**m)
    }

    fn problem(&self, key: &str, what: Option<String>) {
        self.problem_until(key, what, None);
    }

    /// A problem that ends by itself at `until`, if not before.
    fn problem_until(&self, key: &str, what: Option<String>, until: Option<i64>) {
        let mut problems = self.problems.lock().unwrap_or_else(|e| e.into_inner());
        match what {
            Some(what) => {
                problems.insert(key.to_string(), (what, until));
            }
            None => {
                problems.remove(key);
            }
        }
    }

    /// What the operator is to hear of now.
    pub fn problems(&self) -> Vec<Problem> {
        let mut problems = self.problems.lock().unwrap_or_else(|e| e.into_inner());
        let now = now();
        problems.retain(|_, (_, until)| until.is_none_or(|u| u > now));
        problems
            .iter()
            .map(|(key, (what, _))| Problem {
                key: key.clone(),
                what: what.clone(),
            })
            .collect()
    }

    /// The machines this process holds.
    pub fn held(&self) -> Result<Vec<Machine>> {
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Ok(self
            .ledger()
            .open_entries()?
            .into_iter()
            .filter(|e| held.contains(&e.tag) && e.release_at.is_none())
            .filter_map(|e| machine_of(&e))
            .collect())
    }

    /// Rent a machine to run the policy's image with `env`: the cheapest
    /// that fits among the markets, once made (not yet up: see
    /// [`Fleet::wait_up`]).
    pub async fn rent(&self, env: &[(String, String)]) -> Result<Machine> {
        let _turn = self.turn.lock().await;
        let open = self.ledger().open_entries()?;
        if let Some(full) = self.full()? {
            bail!("{full}");
        }
        let busy: HashSet<(String, String)> = open
            .iter()
            .map(|e| (e.market.clone(), e.host.clone()))
            .collect();
        let mut why = Vec::new();
        let mut offers: Vec<(usize, Offer)> = Vec::new();
        for (i, market) in self.markets.iter().enumerate() {
            let avoided = self.ledger().avoided(market.name(), now())?;
            match market.offers(&self.policy.need).await {
                Ok(found) => {
                    let n = found.len();
                    offers.extend(
                        found
                            .into_iter()
                            .filter(|o| !avoided.contains(&o.host))
                            .filter(|o| {
                                !busy.contains(&(market.name().to_string(), o.host.clone()))
                            })
                            .map(|o| (i, o)),
                    );
                    if n == 0 {
                        why.push(format!("{}: no offer fits", market.name()));
                    }
                }
                Err(e) => {
                    warn!(market = market.name(), "offers: {e}");
                    why.push(format!("{}: {e}", market.name()));
                }
            }
        }
        offers.sort_by(|a, b| a.1.usd_hour.total_cmp(&b.1.usd_hour));
        let failed = *self.failed_at.lock().unwrap_or_else(|e| e.into_inner());
        if failed.is_some_and(|at| now() - at < WARY) {
            let mut proven = HashSet::new();
            for market in &self.markets {
                for host in self.ledger().proven_hosts(market.name())? {
                    proven.insert((market.name().to_string(), host));
                }
            }
            // Stable: the cheapest first among each.
            offers.sort_by_key(|(i, o)| {
                !proven.contains(&(self.markets[*i].name().to_string(), o.host.clone()))
            });
        }

        let mut skipped: HashSet<usize> = HashSet::new();
        let mut funded: HashSet<usize> = HashSet::new();
        let mut tries = 0;
        for (i, offer) in offers {
            if skipped.contains(&i) || tries >= TRIES {
                continue;
            }
            if let Some(full) = self.full()? {
                why.push(full);
                break;
            }
            let market = &*self.markets[i];
            if !funded.contains(&i) {
                let need = offer.usd_hour * f64::from(self.policy.lease_hours.max(1));
                match market.balance().await {
                    Ok(b) if b >= need => {
                        funded.insert(i);
                    }
                    Ok(b) => {
                        why.push(format!(
                            "{}: a balance of {b:.2} USD, under a lease's {need:.2}",
                            market.name()
                        ));
                        skipped.insert(i);
                        continue;
                    }
                    Err(e) => {
                        why.push(format!("{}: balance: {e}", market.name()));
                        skipped.insert(i);
                        continue;
                    }
                }
            }
            tries += 1;
            match self.try_rent(market, &offer, env).await {
                Ok(m) => {
                    self.problem("rent", None);
                    return Ok(m);
                }
                Err((e, skip)) => {
                    warn!(market = market.name(), offer = offer.id, "rent: {e}");
                    why.push(format!("{} offer {}: {e}", market.name(), offer.id));
                    if skip {
                        skipped.insert(i);
                    }
                }
            }
        }
        let what = if why.is_empty() {
            "no market configured".to_string()
        } else {
            why.join("; ")
        };
        self.problem("rent", Some(format!("no machine could be rented: {what}")));
        bail!("no machine rented: {what}")
    }

    /// Why no machine is to be rented now, if the ledger holds as many as
    /// the policy allows: `machines` rented and not released, or twice that
    /// many open, those released and not yet ended being billed still.
    fn full(&self) -> Result<Option<String>> {
        let open = self.ledger().open_entries()?;
        let live = open.iter().filter(|e| e.release_at.is_none()).count();
        let most = self.policy.machines;
        Ok(if live >= most {
            Some(format!("{live} machines rented, the most configured"))
        } else if open.len() >= most.saturating_mul(2) {
            Some(format!(
                "{} rentals open, {} of them released and not yet ended, \
                 the most allowed",
                open.len(),
                open.len() - live
            ))
        } else {
            None
        })
    }

    /// Rent one offer: the machine, or why not and whether its market is
    /// to be tried no more for this rent.
    async fn try_rent(
        &self,
        market: &dyn Market,
        offer: &Offer,
        env: &[(String, String)],
    ) -> Result<Machine, (anyhow::Error, bool)> {
        let tag = new_tag();
        let entry = Entry {
            tag: tag.clone(),
            market: market.name().to_string(),
            offer: offer.id.clone(),
            host: offer.host.clone(),
            image: self.policy.image.clone(),
            usd_hour: offer.usd_hour,
            asked_at: now(),
            id: None,
            release_at: None,
            ended_at: None,
            note: None,
            said_made: false,
        };
        // Held only once rented: one this rent made and did not return
        // (its error, or its future dropped) is released by reconcile.
        self.ledger().ask(&entry).map_err(|e| (e.into(), true))?;
        let launch = Launch {
            image: self.policy.image.clone(),
            env: env.to_vec(),
            port: self.policy.port,
            disk_gb: self.policy.need.disk_gb,
            hours: self.policy.lease_hours,
            tag: tag.clone(),
        };
        let told = market.rent(offer, &launch).await;
        let unknown = matches!(told, Err(Error::Unknown(_)));
        let ended = |why: &str| self.ledger().ended(&tag, why);
        let id = match told {
            Ok(Some(id)) => Some(id),
            Ok(None) | Err(Error::Unknown(_)) => None,
            Err(e) => {
                ended(&format!("never made: {e}")).map_err(|e| (e.into(), true))?;
                let skip = matches!(e, Error::Funds(_) | Error::Auth(_) | Error::Down(_));
                if matches!(e, Error::Refused(_)) {
                    let until = now() + self.policy.avoid_for.as_secs() as i64;
                    let _ = self
                        .ledger()
                        .avoid(market.name(), &offer.host, until, &e.to_string());
                }
                return Err((e.into(), skip));
            }
        };
        if id.is_none() && !unknown {
            // Marked before it is looked for: a rent dropped meanwhile
            // still leaves it known.
            let _ = self.ledger().said_made(&tag);
        }
        let (id, rental) = match id {
            Some(id) => {
                self.ledger()
                    .made(&tag, &id)
                    .map_err(|e| (e.into(), true))?;
                // Its price as billed, not as offered: a host may have
                // raised it meanwhile. One not listed yet is checked as
                // it comes up ([`Fleet::wait_up`]).
                let listed = market.rentals().await.ok();
                let rental = listed.and_then(|rs| rs.into_iter().find(|r| r.id == id));
                (id, rental)
            }
            None => match self.find_soon(market, &entry).await {
                Some(r) => {
                    self.ledger()
                        .made(&tag, &r.id)
                        .map_err(|e| (e.into(), true))?;
                    (r.id.clone(), Some(r))
                }
                None => {
                    // Asked, maybe made: reconcile settles it; it counts
                    // as rented till then.
                    let what = if unknown { "no answer" } else { "not listed" };
                    return Err((anyhow::anyhow!("{what}, to be looked for again"), true));
                }
            },
        };
        info!(
            market = market.name(),
            id,
            tag,
            usd_hour = offer.usd_hour,
            "rented"
        );
        if let Some(why) = rental.as_ref().and_then(|r| self.too_dear(r)) {
            let unreleased = self.release(&tag, &why).await.is_err();
            return Err((anyhow::anyhow!(why), unreleased));
        }
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(tag.clone());
        Ok(Machine {
            tag,
            market: market.name().to_string(),
            id,
            host: offer.host.clone(),
            usd_hour: offer.usd_hour,
        })
    }

    /// Why `rental` is not kept, if billed at more than the policy
    /// allows.
    fn too_dear(&self, rental: &Rental) -> Option<String> {
        (rental.usd_hour > self.policy.need.usd_hour * 1.001).then(|| {
            format!(
                "rented at {:.3} USD an hour, more than allowed",
                rental.usd_hour
            )
        })
    }

    /// The rental an entry asked for, looked for a little while.
    async fn find_soon(&self, market: &dyn Market, entry: &Entry) -> Option<Rental> {
        for _ in 0..6 {
            tokio::time::sleep(self.poll).await;
            if let Ok(rentals) = market.rentals().await {
                let ours = self.ledger().ids(market.name()).ok()?;
                if let Some(r) = matching(&rentals, entry, &ours) {
                    return Some(r.clone());
                }
            }
        }
        None
    }

    /// Wait for a machine to be up: its port published and answering.
    /// One that is not within the policy's time, or goes down, is let go
    /// of and avoided.
    pub async fn wait_up(&self, m: &Machine) -> Result<(String, u16)> {
        let asked = self
            .ledger()
            .entry(&m.tag)?
            .map_or_else(now, |e| e.asked_at);
        let market = self
            .market(&m.market)
            .context("its market is not configured")?;
        let mut last: String;
        loop {
            match market.rentals().await {
                Ok(rentals) => match rentals.iter().find(|r| r.id == m.id) {
                    None => last = "not listed".into(),
                    Some(r) if self.too_dear(r).is_some() => {
                        let why = self.too_dear(r).unwrap_or_default();
                        self.fail(m, &why).await;
                        bail!(why);
                    }
                    Some(r) => match &r.state {
                        State::Down(why) => {
                            let why = format!("went down: {why}");
                            self.fail(m, &why).await;
                            bail!(why);
                        }
                        State::Ended => {
                            let why = "ended by its market".to_string();
                            self.fail(m, &why).await;
                            bail!(why);
                        }
                        State::Starting => last = "starting".into(),
                        State::Running => match r.reached(self.policy.port) {
                            None => last = "its port not published".into(),
                            Some(at) => match self.answers(&at).await {
                                Ok(to) => return Ok((to.ip().to_string(), to.port())),
                                Err(e) => last = format!("{}:{}: {e}", at.0, at.1),
                            },
                        },
                    },
                },
                Err(e) => last = e.to_string(),
            }
            if now() - asked > self.policy.up_within.as_secs() as i64 {
                let why = format!("not up within {:?}: {last}", self.policy.up_within);
                self.fail(m, &why).await;
                bail!(why);
            }
            tokio::time::sleep(self.poll * 2).await;
        }
    }

    /// Whether the port at `at` takes a connection and says what it is to:
    /// the public address it was reached at, resolved once for this try
    /// and the only one connected to, so that a market's host (or its
    /// DNS) cannot send the hub to a machine or network of its own, and
    /// the caller's SSH goes to the very address that answered.
    async fn answers(&self, at: &(String, u16)) -> Result<SocketAddr> {
        let (to, mut conn) = timeout(Duration::from_secs(10), async {
            let to = public_address(&at.0, self.wire.resolve(&at.0, at.1).await?)?;
            Ok::<_, anyhow::Error>((to, self.wire.connect(to).await?))
        })
        .await
        .context("no connection")??;
        let Some(greeting) = &self.policy.greeting else {
            return Ok(to);
        };
        let mut said = vec![0; greeting.len()];
        timeout(Duration::from_secs(10), conn.read_exact(&mut said))
            .await
            .context("nothing said")?
            .context("closed")?;
        if said != greeting.as_bytes() {
            bail!("it said {:?}", String::from_utf8_lossy(&said));
        }
        Ok(to)
    }

    /// The machine `m` did its work: preferred after another fails.
    pub fn proven(&self, m: &Machine) {
        if let Err(e) = self.ledger().proven(&m.market, &m.host, now()) {
            warn!(tag = m.tag, "proven: {e}");
        }
    }

    /// Whether a machine could be rented now, as far as the markets tell
    /// without renting: a problem while none can (its key refused, no
    /// offer fitting, a balance under a lease of the cheapest), none while
    /// one can. One market failing while another can is no problem.
    pub async fn preflight(&self) {
        let mut why = Vec::new();
        for market in &self.markets {
            let name = market.name();
            let offers = match market.offers(&self.policy.need).await {
                Ok(offers) => offers,
                Err(e) => {
                    why.push(format!("{name}: {e}"));
                    continue;
                }
            };
            let avoided = self.ledger().avoided(name, now()).unwrap_or_default();
            let cheapest = offers
                .iter()
                .filter(|o| !avoided.contains(&o.host))
                .map(|o| o.usd_hour)
                .min_by(f64::total_cmp);
            let Some(cheapest) = cheapest else {
                why.push(format!("{name}: no offer fits"));
                continue;
            };
            let need = cheapest * f64::from(self.policy.lease_hours.max(1));
            match market.balance().await {
                Ok(b) if b >= need => {
                    self.problem("preflight", None);
                    return;
                }
                Ok(b) => why.push(format!(
                    "{name}: a balance of {b:.2} USD, under a lease's {need:.2}"
                )),
                Err(e) => why.push(format!("{name}: balance: {e}")),
            }
        }
        let what = match why.is_empty() {
            true => "no market configured".to_string(),
            false => why.join("; "),
        };
        self.problem(
            "preflight",
            Some(format!(
                "no machine could be rented if a proof needed one: {what}"
            )),
        );
    }

    /// Let go of a machine that failed, and avoid it.
    pub async fn fail(&self, m: &Machine, why: &str) {
        *self.failed_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(now());
        let until = now() + self.policy.avoid_for.as_secs() as i64;
        let avoided = self.ledger().avoid(&m.market, &m.host, until, why);
        if let Err(e) = avoided {
            warn!(tag = m.tag, "avoid: {e}");
        }
        if let Err(e) = self.release(&m.tag, why).await {
            warn!(tag = m.tag, "release: {e}");
        }
    }

    /// End a rental: written first, so that one whose market does not
    /// answer is released by [`Fleet::reconcile`].
    pub async fn release(&self, tag: &str, why: &str) -> Result<()> {
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(tag);
        self.ledger().release(tag, why)?;
        let entry = self.ledger().entry(tag)?.context("no such rental")?;
        let Some(id) = &entry.id else {
            // Not known to be made: reconcile finds it and releases it.
            return Ok(());
        };
        let market = self
            .market(&entry.market)
            .context("its market is not configured")?;
        market.release(id).await.map_err(|e| {
            self.release_failing(&entry, &e);
            anyhow::anyhow!("release {} {id}: {e}", entry.market)
        })?;
        info!(market = entry.market, id, tag, why, "released");
        self.ledger().ended(tag, "released")?;
        self.problem(&format!("release {tag}"), None);
        Ok(())
    }

    fn release_failing(&self, entry: &Entry, e: &Error) {
        let since = entry.release_at.unwrap_or_else(now);
        if now() - since >= RELEASE_FAILING {
            let id = entry.id.as_deref().unwrap_or("?");
            self.problem(
                &format!("release {}", entry.tag),
                Some(format!(
                    "{} rental {id} not released for {} minutes, billed meanwhile: {e}",
                    entry.market,
                    (now() - since) / 60
                )),
            );
        }
    }

    /// Settle the ledger with what the markets list (see the module's
    /// words). A market that cannot be read is left for the next time.
    pub async fn reconcile(&self) -> Result<()> {
        let _turn = self.turn.lock().await;
        for market in &self.markets {
            let name = market.name();
            let rentals = match market.rentals().await {
                Ok(r) => {
                    self.unlisted
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(name);
                    self.problem(&format!("market {name}"), None);
                    r
                }
                Err(e) => {
                    warn!(market = name, "reconcile: {e}");
                    self.unlistable(name, &e)?;
                    continue;
                }
            };
            let open: Vec<Entry> = self
                .ledger()
                .open_entries()?
                .into_iter()
                .filter(|e| e.market == name)
                .collect();
            let held = self.held.lock().unwrap_or_else(|e| e.into_inner()).clone();
            // Those settled in this pass, by a listing now out of date.
            let seen: HashSet<String> = open.iter().map(|e| e.tag.clone()).collect();
            for mut entry in open {
                if entry.id.is_none() {
                    let ours = self.ledger().ids(name)?;
                    match matching(&rentals, &entry, &ours) {
                        Some(r) => {
                            info!(
                                market = name,
                                id = r.id,
                                tag = entry.tag,
                                "found a rental made untold"
                            );
                            self.ledger().made(&entry.tag, &r.id)?;
                            entry.id = Some(r.id.clone());
                        }
                        None => {
                            let asked = now() - entry.asked_at;
                            if asked > self.policy.listed_within.as_secs() as i64 + SKEW {
                                self.ledger().ended(&entry.tag, "never made: not listed")?;
                                self.problem(&format!("release {}", entry.tag), None);
                                if entry.said_made {
                                    let lease = i64::from(self.policy.lease_hours) * 3600;
                                    self.problem_until(
                                        &format!("unlisted {}", entry.tag),
                                        Some(format!(
                                            "{name} said it made rental {} on machine {} at {}, \
                                             yet never listed it: if it did, it is billed \
                                             until its lease ends, or until released by hand",
                                            entry.tag, entry.host, entry.asked_at
                                        )),
                                        Some(entry.asked_at + lease),
                                    );
                                }
                            }
                            continue;
                        }
                    }
                }
                let id = entry.id.clone().unwrap_or_default();
                let listed = rentals.iter().find(|r| r.id == id);
                let release = match listed.map(|r| &r.state) {
                    None | Some(State::Ended) => {
                        self.held
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&entry.tag);
                        self.ledger().ended(&entry.tag, "over: not listed")?;
                        self.problem(&format!("release {}", entry.tag), None);
                        continue;
                    }
                    Some(State::Down(why)) => Some(format!("down: {why}")),
                    _ if entry.release_at.is_some() => Some("released before".into()),
                    _ if !held.contains(&entry.tag) => {
                        Some("not held: left by an earlier run".into())
                    }
                    _ => None,
                };
                if let Some(why) = release {
                    if matches!(listed.map(|r| &r.state), Some(State::Down(_))) {
                        let until = now() + self.policy.avoid_for.as_secs() as i64;
                        self.ledger().avoid(name, &entry.host, until, &why)?;
                    }
                    if let Err(e) = self.release(&entry.tag, &why).await {
                        warn!(market = name, tag = entry.tag, "{e}");
                    }
                    continue;
                }
                if let Some(ends) = listed.and_then(|r| r.ends) {
                    if ends - now() < LEASE_MARGIN {
                        let until = now() + i64::from(self.policy.lease_hours) * 3600;
                        let key = format!("extend {}", entry.tag);
                        match market.extend(&id, until).await {
                            Ok(()) => self.problem(&key, None),
                            Err(e) => {
                                warn!(market = name, id, "extend: {e}");
                                if ends - now() < LEASE_MARGIN / 3 {
                                    // Over once the lease is.
                                    self.problem_until(
                                        &key,
                                        Some(format!(
                                            "{name} rental {id}'s lease, ending at {ends}, \
                                             not extended: it may end mid-proof: {e}"
                                        )),
                                        Some(ends),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            // One of ours ended in the ledger before this pass, yet listed
            // (by its id, or its label where the market keeps one):
            // released again.
            let again = format!("release again {name} ");
            let stray = format!("stray {name} ");
            let mut failing = BTreeMap::new();
            for r in rentals.iter().filter(|r| r.state != State::Ended) {
                let by_id = self.ledger().tag_of(name, &r.id)?;
                let by_label = match (&by_id, &r.tag) {
                    (None, Some(t)) => self.ledger().entry(t)?.filter(|e| e.market == name),
                    _ => None,
                };
                let Some(tag) = by_id.or(by_label.map(|e| e.tag)) else {
                    // Labelled as a fleet labels its rentals, unknown to this
                    // ledger, and older than any we hold: maybe ours, its
                    // record lost (a ledger restored or removed), billed
                    // with no lease to end it. Maybe another fleet's on the
                    // account: told of, never released.
                    let labelled = r.tag.as_deref().is_some_and(|t| t.starts_with(TAG_PREFIX));
                    if labelled && now() - r.created >= STRAY_AFTER {
                        failing.insert(
                            format!("{stray}{}", r.id),
                            (
                                format!(
                                    "{name} rental {} ({}), labelled as this fleet labels \
                                     its own, is unknown to its ledger and {} hours old: \
                                     unless another hub of yours rents on this account, \
                                     destroy it by hand, it is billed",
                                    r.id,
                                    r.tag.as_deref().unwrap_or_default(),
                                    (now() - r.created) / 3600
                                ),
                                None,
                            ),
                        );
                    }
                    continue;
                };
                if seen.contains(&tag) {
                    continue;
                }
                let ended = self.ledger().entry(&tag)?.and_then(|e| e.ended_at);
                if let Some(ended) = ended {
                    warn!(
                        market = name,
                        id = r.id,
                        tag,
                        "released, yet listed: released again"
                    );
                    let refused = match market.release(&r.id).await {
                        Ok(()) => String::new(),
                        Err(e) => {
                            warn!(market = name, id = r.id, "release: {e}");
                            format!(": {e}")
                        }
                    };
                    if now() - ended >= RELEASE_FAILING {
                        let what = format!(
                            "{name} rental {} still listed {} minutes after its \
                             release, billed meanwhile{refused}",
                            r.id,
                            (now() - ended) / 60
                        );
                        failing.insert(format!("{again}{}", r.id), (what, None));
                    }
                }
            }
            // Replaced at once, so that one still failing never seems over.
            let mut problems = self.problems.lock().unwrap_or_else(|e| e.into_inner());
            problems.retain(|k, _| !k.starts_with(&again) && !k.starts_with(&stray));
            problems.extend(failing);
            drop(problems);
        }
        Ok(())
    }

    /// A market that could not be listed: a problem at once if its key is
    /// refused, after a while otherwise, while the ledger has rentals of
    /// it open (unknown to be released, or billed).
    fn unlistable(&self, name: &str, e: &Error) -> Result<()> {
        let since = *self
            .unlisted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(name.to_string())
            .or_insert_with(now);
        let open = self
            .ledger()
            .open_entries()?
            .iter()
            .filter(|e| e.market == name)
            .count();
        if open > 0 && (matches!(e, Error::Auth(_)) || now() - since >= RELEASE_FAILING) {
            self.problem(
                &format!("market {name}"),
                Some(format!(
                    "{name}'s rentals not listed for {} minutes, {open} of ours among them, \
                     maybe billed: {e}",
                    (now() - since) / 60
                )),
            );
        }
        Ok(())
    }

    #[cfg(test)]
    fn fast(mut self) -> Self {
        self.poll = Duration::from_millis(5);
        self.simulate_public_machine();
        self
    }

    /// Simulate a public machine with a listener on the same port on loopback.
    #[cfg(any(test, feature = "testing"))]
    pub fn simulate_public_machine(&mut self) {
        self.wire.fake = Some(FakeWire {
            otherwise: vec![PUBLIC.parse().unwrap()],
            ..FakeWire::default()
        });
    }
}

fn machine_of(e: &Entry) -> Option<Machine> {
    Some(Machine {
        tag: e.tag.clone(),
        market: e.market.clone(),
        id: e.id.clone()?,
        host: e.host.clone(),
        usd_hour: e.usd_hour,
    })
}

/// The rental `entry` asked for among `rentals`: by its tag, or, where
/// the market keeps none (clore), by its machine, image and a time near
/// its ask, and not one the ledger names already. So two fleets (a hub
/// and its standby) are not to share a clore account: one's order may be
/// taken for the other's lost one, and released.
fn matching<'r>(
    rentals: &'r [Rental],
    entry: &Entry,
    ours: &HashSet<String>,
) -> Option<&'r Rental> {
    rentals
        .iter()
        .find(|r| r.tag.as_deref() == Some(entry.tag.as_str()))
        .or_else(|| {
            rentals.iter().find(|r| {
                r.tag.is_none()
                    && r.host == entry.host
                    && same_image(&r.image, &entry.image)
                    && (r.created - entry.asked_at).abs() <= SKEW
                    && !ours.contains(&r.id)
            })
        })
}

/// Whether two names are of one image, as a market may write it
/// shorter or longer than it was given.
fn same_image(a: &str, b: &str) -> bool {
    fn short(i: &str) -> &str {
        let i = i.strip_prefix("docker.io/").unwrap_or(i);
        let i = i.strip_prefix("library/").unwrap_or(i);
        i.strip_suffix(":latest").unwrap_or(i)
    }
    short(a) == short(b)
}

fn new_tag() -> String {
    let mut b = [0u8; 8];
    OsRng.fill_bytes(&mut b);
    format!("{TAG_PREFIX}{}", hex::encode(b))
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex as StdMutex},
    };

    use async_trait::async_trait;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    use super::*;

    /// How the fake answers a rent.
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        /// Made, its id told or not.
        Made {
            tells: bool,
        },
        /// Made, the answer lost.
        Lost,
        /// Not made, the answer lost.
        Unmade,
        Gone,
        Refused,
        Funds,
        Down,
        /// Made, its answer never coming.
        Hangs,
        /// Said made, telling no id, and never made.
        Phantom,
    }

    #[derive(Default)]
    struct Book {
        rentals: Vec<Rental>,
        answers: VecDeque<Answer>,
        next: u64,
        released: Vec<String>,
        extended: Vec<String>,
        release_fails: u32,
        offers_down: bool,
        balance: f64,
        /// The port its machines publish 22 at.
        port: u16,
        /// What a rental is billed at, if not its offer's.
        dearer: Option<f64>,
        /// The ledger, which must name a rental before it is asked.
        ledger: Option<std::path::PathBuf>,
        asked: usize,
        /// Its listing refused, or failing.
        list_auth: bool,
        list_down: bool,
        extend_fails: bool,
    }

    struct Fake {
        name: &'static str,
        /// Whether it keeps labels (vast) or not (clore).
        labels: bool,
        offers: Vec<Offer>,
        book: Arc<StdMutex<Book>>,
    }

    #[async_trait]
    impl Market for Fake {
        fn name(&self) -> &str {
            self.name
        }
        async fn offers(&self, need: &Need) -> Result<Vec<Offer>, Error> {
            if self.book.lock().unwrap().offers_down {
                return Err(Error::Down("unreachable".into()));
            }
            Ok(self
                .offers
                .iter()
                .filter(|o| need.fits(o))
                .cloned()
                .collect())
        }
        async fn rent(&self, offer: &Offer, launch: &Launch) -> Result<Option<String>, Error> {
            let (told, hangs) = self.rent_now(offer, launch);
            if hangs {
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            told
        }
        async fn rentals(&self) -> Result<Vec<Rental>, Error> {
            let b = self.book.lock().unwrap();
            if b.list_auth {
                return Err(Error::Auth("key refused".into()));
            }
            if b.list_down {
                return Err(Error::Down("503".into()));
            }
            Ok(b.rentals.clone())
        }
        async fn extend(&self, id: &str, until: i64) -> Result<(), Error> {
            let mut b = self.book.lock().unwrap();
            if b.extend_fails {
                return Err(Error::Refused("past the host's longest rental".into()));
            }
            b.extended.push(id.to_string());
            for r in b.rentals.iter_mut().filter(|r| r.id == id) {
                r.ends = Some(until);
            }
            Ok(())
        }
        async fn release(&self, id: &str) -> Result<(), Error> {
            let mut b = self.book.lock().unwrap();
            if b.release_fails > 0 {
                b.release_fails -= 1;
                return Err(Error::Unknown("no answer".into()));
            }
            b.released.push(id.to_string());
            b.rentals.retain(|r| r.id != id);
            Ok(())
        }
        async fn balance(&self) -> Result<f64, Error> {
            Ok(self.book.lock().unwrap().balance)
        }
    }

    impl Fake {
        /// A rent's answer, and whether it never comes.
        fn rent_now(
            &self,
            offer: &Offer,
            launch: &Launch,
        ) -> (Result<Option<String>, Error>, bool) {
            let mut b = self.book.lock().unwrap();
            b.asked += 1;
            if let Some(path) = &b.ledger {
                let ledger = Ledger::open(path).unwrap();
                let e = ledger
                    .entry(&launch.tag)
                    .unwrap()
                    .expect("written before asked");
                assert_eq!(
                    (e.market.as_str(), e.offer.as_str()),
                    (self.name, offer.id.as_str())
                );
            }
            let answer = b
                .answers
                .pop_front()
                .unwrap_or(Answer::Made { tells: self.labels });
            let made = |b: &mut Book| {
                b.next += 1;
                let id = format!("{}{}", self.name, b.next);
                let port = b.port;
                b.rentals.push(Rental {
                    id: id.clone(),
                    host: offer.host.clone(),
                    image: launch.image.clone(),
                    created: now(),
                    tag: self.labels.then(|| launch.tag.clone()),
                    usd_hour: b.dearer.unwrap_or(offer.usd_hour),
                    state: State::Running,
                    ports: vec![(22, "127.0.0.1".into(), port)],
                    ends: Some(now() + i64::from(launch.hours) * 3600),
                });
                id
            };
            let told = match answer {
                Answer::Made { tells } => {
                    let id = made(&mut b);
                    Ok(tells.then_some(id))
                }
                Answer::Lost | Answer::Hangs => {
                    made(&mut b);
                    Err(Error::Unknown("timed out".into()))
                }
                Answer::Unmade => Err(Error::Unknown("HTTP 500".into())),
                Answer::Phantom => Ok(None),
                Answer::Gone => Err(Error::Gone("taken".into())),
                Answer::Refused => Err(Error::Refused("bad".into())),
                Answer::Funds => Err(Error::Funds("broke".into())),
                Answer::Down => Err(Error::Down("429".into())),
            };
            (told, matches!(answer, Answer::Hangs))
        }
    }

    fn offer(id: &str, usd_hour: f64) -> Offer {
        Offer {
            id: id.into(),
            host: format!("h{id}"),
            gpu: "RTX 3090".into(),
            gpu_ram_gb: 24.0,
            ram_gb: 64.0,
            cpus: 16,
            usd_hour,
        }
    }

    fn market(name: &'static str, labels: bool, offers: Vec<Offer>) -> (Fake, Arc<StdMutex<Book>>) {
        let book = Arc::new(StdMutex::new(Book {
            balance: 10.0,
            ..Book::default()
        }));
        let fake = Fake {
            name,
            labels,
            offers,
            book: book.clone(),
        };
        (fake, book)
    }

    fn policy(machines: usize) -> Policy {
        let need = Need {
            gpus: vec!["RTX 3090".into()],
            gpu_ram_gb: 24.0,
            ram_gb: 64.0,
            cpus: 16,
            disk_gb: 40,
            usd_hour: 0.5,
        };
        Policy::new(need, "ghcr.io/x/prover:1".into(), machines)
    }

    fn fleet(dir: &Path, markets: Vec<Fake>, policy: Policy) -> Fleet {
        let markets = markets
            .into_iter()
            .map(|m| Box::new(m) as Box<dyn Market>)
            .collect();
        Fleet::open(dir, markets, policy).unwrap().fast()
    }

    fn entries(f: &Fleet) -> Vec<Entry> {
        f.ledger().open_entries().unwrap()
    }

    #[tokio::test]
    async fn rents_the_cheapest_among_markets_written_first() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.3), offer("2", 0.9)]);
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2), offer("6", 0.25)]);
        for b in [&cb, &vb] {
            b.lock().unwrap().ledger = Some(dir.path().join("rentals.sqlite"));
        }
        let f = fleet(dir.path(), vec![clore, vast], policy(3));
        let m = f.rent(&[("K".into(), "v".into())]).await.unwrap();
        assert_eq!(
            (m.market.as_str(), m.id.as_str(), m.host.as_str()),
            ("vast", "vast1", "h5")
        );
        // Its machine is not offered twice; clore's, told of no id, is
        // found by machine and time.
        let m2 = f.rent(&[]).await.unwrap();
        assert_eq!(m2.host, "h6");
        let m3 = f.rent(&[]).await.unwrap();
        assert_eq!((m3.market.as_str(), m3.id.as_str()), ("clore", "clore1"));
        assert_eq!(f.held().unwrap().len(), 3);
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("the most configured"), "{e}");
        assert!(f.problems().is_empty(), "the most rented is no problem");
    }

    #[tokio::test]
    async fn goes_past_a_market_down_out_of_funds_or_a_machine_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1), offer("2", 0.15)]);
        let (vast, vb) = market(
            "vast",
            true,
            vec![offer("5", 0.2), offer("6", 0.3), offer("7", 0.4)],
        );
        cb.lock().unwrap().balance = 0.2;
        vb.lock().unwrap().answers = [Answer::Gone, Answer::Refused].into();
        let f = fleet(dir.path(), vec![clore, vast], policy(3));
        let m = f.rent(&[]).await.unwrap();
        assert_eq!(
            m.host, "h7",
            "clore's balance under a lease, 5 gone, 6 refused"
        );
        assert_eq!(cb.lock().unwrap().asked, 0);
        assert!(f.ledger().avoided("vast", now()).unwrap().contains("h6"));
        assert_eq!(entries(&f).len(), 1, "what was not made is closed");

        vb.lock().unwrap().offers_down = true;
        cb.lock().unwrap().balance = 5.0;
        let m = f.rent(&[]).await.unwrap();
        assert_eq!(m.market, "clore", "vast down");
        assert!(f.problems().is_empty());
    }

    #[tokio::test]
    async fn a_rent_failing_everywhere_is_a_problem_until_one_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1)]);
        let (vast, vb) = market("vast", true, vec![]);
        cb.lock().unwrap().answers = [Answer::Funds].into();
        let f = fleet(dir.path(), vec![clore, vast], policy(3));
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(
            e.contains("not enough funds") && e.contains("vast: no offer fits"),
            "{e}"
        );
        let problems = f.problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].key, "rent");
        vb.lock().unwrap().answers = [Answer::Made { tells: true }].into();
        f.rent(&[]).await.unwrap();
        assert!(f.problems().is_empty());
    }

    #[tokio::test]
    async fn a_lost_answer_found_by_machine_and_time_never_another_order() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1)]);
        // The operator's own order on that machine, older.
        cb.lock().unwrap().rentals.push(Rental {
            id: "theirs".into(),
            host: "h1".into(),
            image: "ghcr.io/x/prover:1".into(),
            created: now() - 3600,
            tag: None,
            usd_hour: 0.1,
            state: State::Running,
            ports: vec![],
            ends: None,
        });
        cb.lock().unwrap().answers = [Answer::Lost].into();
        let f = fleet(dir.path(), vec![clore], policy(3));
        let m = f.rent(&[]).await.unwrap();
        assert_eq!(m.id, "clore1");
        f.release(&m.tag, "done").await.unwrap();
        f.reconcile().await.unwrap();
        assert_eq!(cb.lock().unwrap().released, ["clore1"], "theirs untouched");
    }

    #[tokio::test]
    async fn an_answer_lost_and_not_listed_counts_till_settled() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2), offer("6", 0.3)]);
        vb.lock().unwrap().answers = [Answer::Unmade, Answer::Unmade].into();
        let mut p = policy(1);
        p.listed_within = Duration::ZERO;
        let f = fleet(dir.path(), vec![vast], p);
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("no answer"), "{e}");
        assert_eq!(
            vb.lock().unwrap().asked,
            1,
            "a market that did not answer is asked no more"
        );
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(
            e.contains("the most configured"),
            "an ask unsettled counts: {e}"
        );
        // Kept while a market may yet list it, allowing for our clock's
        // skew; closed once not listed past that.
        f.reconcile().await.unwrap();
        let tag = entries(&f)[0].tag.clone();
        f.ledger().backdate(&tag, SKEW + 1).unwrap();
        f.reconcile().await.unwrap();
        assert!(entries(&f).is_empty());
        assert!(vb.lock().unwrap().released.is_empty());

        // Listed after all, by its label: released.
        vb.lock().unwrap().rentals.push(Rental {
            id: "later".into(),
            host: "h5".into(),
            image: "ghcr.io/x/prover:1".into(),
            created: now(),
            tag: Some(tag),
            usd_hour: 0.2,
            state: State::Starting,
            ports: vec![],
            ends: None,
        });
        f.reconcile().await.unwrap();
        assert_eq!(vb.lock().unwrap().released, ["later"]);
    }

    #[tokio::test]
    async fn a_market_busy_when_asked_is_passed_over_for_this_rent() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1), offer("2", 0.15)]);
        let (vast, _) = market("vast", true, vec![offer("5", 0.2)]);
        cb.lock().unwrap().answers = [Answer::Down].into();
        let f = fleet(dir.path(), vec![clore, vast], policy(3));
        let m = f.rent(&[]).await.unwrap();
        assert_eq!(m.market, "vast");
        assert_eq!(cb.lock().unwrap().asked, 1);
        assert!(
            f.ledger().avoided("clore", now()).unwrap().is_empty(),
            "its machine not blamed"
        );
    }

    #[tokio::test]
    async fn one_made_untold_found_later_and_released() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        let f = fleet(dir.path(), vec![vast], policy(2));
        vb.lock().unwrap().answers = [Answer::Unmade].into();
        assert!(f.rent(&[]).await.is_err());
        let tag = entries(&f)[0].tag.clone();
        // It shows up after all.
        vb.lock().unwrap().rentals.push(Rental {
            id: "late".into(),
            host: "h5".into(),
            image: "ghcr.io/x/prover:1".into(),
            created: now(),
            tag: Some(tag.clone()),
            usd_hour: 0.2,
            state: State::Running,
            ports: vec![],
            ends: None,
        });
        f.reconcile().await.unwrap();
        assert_eq!(vb.lock().unwrap().released, ["late"], "not held: released");
        assert!(entries(&f).is_empty());
    }

    #[tokio::test]
    async fn a_restart_releases_what_is_left_and_never_another_order() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2), offer("6", 0.3)]);
        let f = fleet(dir.path(), vec![vast], policy(3));
        let kept = f.rent(&[]).await.unwrap();
        f.rent(&[]).await.unwrap();
        vb.lock().unwrap().rentals.push(Rental {
            id: "theirs".into(),
            host: "h9".into(),
            image: "x".into(),
            created: now(),
            tag: Some("their-label".into()),
            usd_hour: 1.0,
            state: State::Running,
            ports: vec![],
            ends: None,
        });
        // Held: kept, and its lease extended as it nears its end.
        for r in vb.lock().unwrap().rentals.iter_mut() {
            r.ends = Some(now() + 60);
        }
        f.reconcile().await.unwrap();
        assert!(vb.lock().unwrap().released.is_empty());
        assert_eq!(vb.lock().unwrap().extended, ["vast1", "vast2"]);

        drop(f);
        let (vast, _) = market("vast", true, vec![]);
        let vast = Fake {
            book: vb.clone(),
            ..vast
        };
        let f = fleet(dir.path(), vec![vast], policy(3));
        f.reconcile().await.unwrap();
        assert_eq!(vb.lock().unwrap().released, ["vast1", "vast2"]);
        assert_eq!(vb.lock().unwrap().rentals.len(), 1, "theirs left");
        assert!(entries(&f).is_empty());
        assert!(f.held().unwrap().is_empty());
        let _ = kept;
    }

    #[tokio::test]
    async fn a_release_failing_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        let f = fleet(dir.path(), vec![vast], policy(3));
        let m = f.rent(&[]).await.unwrap();
        vb.lock().unwrap().release_fails = 5;
        assert!(f.release(&m.tag, "done").await.is_err());
        assert_eq!(entries(&f).len(), 1, "kept to be released");
        assert!(f.held().unwrap().is_empty());
        vb.lock().unwrap().release_fails = 0;
        f.reconcile().await.unwrap();
        assert_eq!(vb.lock().unwrap().released, ["vast1"]);
        assert!(entries(&f).is_empty());
    }

    #[tokio::test]
    async fn rentals_pending_release_stay_within_twice_the_machines() {
        let dir = tempfile::tempdir().unwrap();
        let offers = (0..8).map(|i| offer(&i.to_string(), 0.2)).collect();
        let (vast, vb) = market("vast", true, offers);
        let f = fleet(dir.path(), vec![vast], policy(1));
        vb.lock().unwrap().release_fails = 50;
        let mut rented = 0;
        for _ in 0..5 {
            if let Ok(m) = f.rent(&[]).await {
                rented += 1;
                assert!(f.release(&m.tag, "not needed").await.is_err());
            }
        }
        assert_eq!(rented, 2);
        assert_eq!(vb.lock().unwrap().rentals.len(), 2);
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("rentals open"), "{e}");
        assert!(f.held().unwrap().is_empty());
    }

    #[tokio::test]
    async fn one_rent_on_a_dear_market_leaves_one_release_pending_at_most() {
        let dir = tempfile::tempdir().unwrap();
        let offers = (0..8).map(|i| offer(&i.to_string(), 0.2)).collect();
        let (vast, vb) = market("vast", true, offers);
        {
            let mut b = vb.lock().unwrap();
            b.dearer = Some(0.9);
            b.release_fails = 50;
        }
        let f = fleet(dir.path(), vec![vast], policy(1));
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("more than allowed"), "{e}");
        assert_eq!(vb.lock().unwrap().rentals.len(), 1);
        assert_eq!(vb.lock().unwrap().asked, 1);
        assert_eq!(entries(&f).len(), 1);

        vb.lock().unwrap().release_fails = 0;
        f.reconcile().await.unwrap();
        assert!(entries(&f).is_empty());
        assert!(vb.lock().unwrap().rentals.is_empty());
        vb.lock().unwrap().dearer = None;
        assert!(f.rent(&[]).await.is_ok(), "the slot is free");
    }

    #[tokio::test]
    async fn a_release_accepted_yet_listed_is_a_problem_after_a_quarter_hour() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        let f = fleet(dir.path(), vec![vast], policy(1));
        let m = f.rent(&[]).await.unwrap();
        let mut listed = vb.lock().unwrap().rentals[0].clone();
        f.release(&m.tag, "done").await.unwrap();
        assert!(entries(&f).is_empty());
        listed.tag = Some(m.tag.clone());
        vb.lock().unwrap().rentals.push(listed.clone());
        f.reconcile().await.unwrap();
        assert!(f.problems().is_empty(), "not yet a quarter hour");
        assert_eq!(vb.lock().unwrap().rentals.len(), 0, "released again");

        vb.lock().unwrap().rentals.push(listed);
        let c = rusqlite::Connection::open(dir.path().join("rentals.sqlite")).unwrap();
        c.execute("UPDATE rentals SET ended_at = ended_at - 7200", [])
            .unwrap();
        drop(c);
        f.reconcile().await.unwrap();
        let told = f.problems();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].what.contains("still listed"), "{told:?}");
    }

    #[tokio::test]
    async fn one_dearer_than_offered_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.2), offer("2", 0.3)]);
        cb.lock().unwrap().dearer = Some(0.9);
        let f = fleet(dir.path(), vec![clore], policy(3));
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("more than allowed"), "{e}");
        assert_eq!(cb.lock().unwrap().released, ["clore1", "clore2"]);
        assert!(entries(&f).is_empty());
    }

    /// A market telling the rental's id at once (Vast) bills it at its
    /// price then, which a host may have raised: checked as listed, or
    /// as it comes up, and released when more than allowed.
    #[tokio::test]
    async fn one_told_by_id_dearer_than_offered_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("1", 0.2)]);
        vb.lock().unwrap().dearer = Some(0.9);
        let f = fleet(dir.path(), vec![vast], policy(3));
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("more than allowed"), "{e}");
        assert_eq!(vb.lock().unwrap().released, ["vast1"]);
        assert!(f.held().unwrap().is_empty());

        // Listed only later: refused as it comes up.
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("2", 0.2)]);
        let f = fleet(dir.path(), vec![vast], policy(3));
        let m = f.rent(&[]).await.unwrap();
        vb.lock().unwrap().rentals[0].usd_hour = 0.9;
        let e = f.wait_up(&m).await.unwrap_err().to_string();
        assert!(e.contains("more than allowed"), "{e}");
        assert_eq!(vb.lock().unwrap().released, ["vast1"]);
    }

    #[test]
    fn an_image_written_shorter_or_longer() {
        assert!(same_image("docker.io/library/ubuntu:latest", "ubuntu"));
        assert!(same_image(
            "linuxserver/openssh-server",
            "linuxserver/openssh-server:latest"
        ));
        assert!(!same_image("ghcr.io/x/prover:1", "ghcr.io/x/prover:2"));
    }

    #[tokio::test]
    async fn rents_and_reconciles_at_once_keep_count_and_release_nothing_held() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1), offer("2", 0.2)]);
        let f = fleet(dir.path(), vec![clore], policy(1));
        let (a, b, r) = tokio::join!(f.rent(&[]), f.rent(&[]), f.reconcile());
        r.unwrap();
        assert_eq!(
            usize::from(a.is_ok()) + usize::from(b.is_ok()),
            1,
            "{a:?} {b:?}"
        );
        let e = a.err().or(b.err()).unwrap().to_string();
        assert!(e.contains("the most configured"), "{e}");
        f.reconcile().await.unwrap();
        assert_eq!(cb.lock().unwrap().asked, 1);
        assert!(cb.lock().unwrap().released.is_empty());
        assert_eq!(f.held().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_rent_dropped_mid_ask_holds_nothing_and_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        vb.lock().unwrap().answers = [Answer::Hangs].into();
        let f = fleet(dir.path(), vec![vast], policy(2));
        let dropped = tokio::time::timeout(Duration::from_millis(200), f.rent(&[])).await;
        assert!(dropped.is_err());
        assert!(f.held().unwrap().is_empty());
        f.reconcile().await.unwrap();
        assert_eq!(vb.lock().unwrap().released, ["vast1"]);
        assert!(entries(&f).is_empty());
    }

    #[tokio::test]
    async fn a_market_not_listed_is_a_problem_while_ours_are_open() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        let f = fleet(dir.path(), vec![vast], policy(2));
        vb.lock().unwrap().list_down = true;
        f.reconcile().await.unwrap();
        assert!(f.problems().is_empty(), "none of ours open");
        f.rent(&[]).await.unwrap();
        f.reconcile().await.unwrap();
        assert!(
            f.problems().is_empty(),
            "down a little while: no problem yet"
        );
        vb.lock().unwrap().list_down = false;
        vb.lock().unwrap().list_auth = true;
        f.reconcile().await.unwrap();
        let p = f.problems();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].key, "market vast");
        assert!(p[0].what.contains("key refused"), "{}", p[0].what);
        vb.lock().unwrap().list_auth = false;
        f.reconcile().await.unwrap();
        assert!(f.problems().is_empty());
        assert!(vb.lock().unwrap().released.is_empty(), "held, and kept");
    }

    #[tokio::test]
    async fn a_newer_order_on_the_machine_is_not_taken_for_a_lost_one() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1)]);
        cb.lock().unwrap().answers = [Answer::Unmade].into();
        let f = fleet(dir.path(), vec![clore], policy(2));
        assert!(f.rent(&[]).await.is_err());
        // Another's order there, the same image, after our ask's window.
        cb.lock().unwrap().rentals.push(Rental {
            id: "another".into(),
            host: "h1".into(),
            image: "ghcr.io/x/prover:1".into(),
            created: now() + SKEW + 60,
            tag: None,
            usd_hour: 0.1,
            state: State::Running,
            ports: vec![],
            ends: None,
        });
        f.reconcile().await.unwrap();
        assert!(cb.lock().unwrap().released.is_empty());
        assert_eq!(entries(&f)[0].id, None);
    }

    #[tokio::test]
    async fn one_said_made_and_never_listed_is_a_problem_till_its_lease_ends() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1)]);
        cb.lock().unwrap().answers = [Answer::Phantom].into();
        let mut p = policy(2);
        p.listed_within = Duration::ZERO;
        let f = fleet(dir.path(), vec![clore], p);
        let e = f.rent(&[]).await.unwrap_err().to_string();
        assert!(e.contains("not listed"), "{e}");
        let tag = entries(&f)[0].tag.clone();
        assert!(entries(&f)[0].said_made);
        f.ledger().backdate(&tag, SKEW + 1).unwrap();
        f.reconcile().await.unwrap();
        assert!(entries(&f).is_empty());
        let keys: Vec<_> = f.problems().into_iter().map(|p| p.key).collect();
        assert_eq!(keys, ["rent".to_string(), format!("unlisted {tag}")]);
        // Past its lease, it ends by itself.
        let mut problems = f.problems.lock().unwrap();
        problems.get_mut(&format!("unlisted {tag}")).unwrap().1 = Some(now() - 1);
        drop(problems);
        assert_eq!(f.problems().len(), 1, "the rent's own left");
    }

    #[tokio::test]
    async fn a_lease_not_extended_near_its_end_is_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.1)]);
        let f = fleet(dir.path(), vec![clore], policy(2));
        let m = f.rent(&[]).await.unwrap();
        cb.lock().unwrap().extend_fails = true;
        cb.lock().unwrap().rentals[0].ends = Some(now() + 30 * 60);
        f.reconcile().await.unwrap();
        assert!(f.problems().is_empty(), "time yet to try again");
        cb.lock().unwrap().rentals[0].ends = Some(now() + 60);
        f.reconcile().await.unwrap();
        assert_eq!(f.problems()[0].key, format!("extend {}", m.tag));
        // Over once its lease is, whether extended or not.
        f.problems
            .lock()
            .unwrap()
            .get_mut(&format!("extend {}", m.tag))
            .unwrap()
            .1 = Some(now() - 1);
        assert!(f.problems().is_empty());
        cb.lock().unwrap().rentals[0].ends = Some(now() + 60);
        f.reconcile().await.unwrap();
        assert_eq!(f.problems().len(), 1);
        cb.lock().unwrap().extend_fails = false;
        f.reconcile().await.unwrap();
        assert!(f.problems().is_empty());
    }

    /// A port that says `greeting` to whoever connects.
    #[tokio::test]
    async fn after_a_failure_machines_that_did_their_work_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, _) = market(
            "vast",
            true,
            vec![offer("1", 0.2), offer("2", 0.3), offer("3", 0.4)],
        );
        let f = fleet(dir.path(), vec![vast], policy(3));
        let cheapest = f.rent(&[]).await.unwrap();
        assert_eq!(cheapest.host, "h1");
        let second = f.rent(&[]).await.unwrap();
        assert_eq!(second.host, "h2");
        // h3 did its work once; h2 failed.
        f.ledger().proven("vast", "h3", now()).unwrap();
        f.release(&cheapest.tag, "idle").await.unwrap();
        f.fail(&second, "stalled").await;
        // h1 is cheaper, h3 proven: h3 first.
        let next = f.rent(&[]).await.unwrap();
        assert_eq!(next.host, "h3");
        // Not wary without a failure: the cheapest.
        let dir = tempfile::tempdir().unwrap();
        let (vast, _) = market("vast", true, vec![offer("1", 0.2), offer("3", 0.4)]);
        let f = fleet(dir.path(), vec![vast], policy(3));
        f.ledger().proven("vast", "h3", now()).unwrap();
        assert_eq!(f.rent(&[]).await.unwrap().host, "h1");
    }

    #[tokio::test]
    async fn preflight_is_a_problem_only_while_no_market_could_rent() {
        let dir = tempfile::tempdir().unwrap();
        let (clore, cb) = market("clore", false, vec![offer("1", 0.3)]);
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        let f = fleet(dir.path(), vec![clore, vast], policy(2));
        f.preflight().await;
        assert!(f.problems().is_empty());
        // One down, the other funded: no problem.
        cb.lock().unwrap().offers_down = true;
        f.preflight().await;
        assert!(f.problems().is_empty());
        // The other broke too: a problem, naming both.
        vb.lock().unwrap().balance = 0.1;
        f.preflight().await;
        let problems = f.problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].key, "preflight");
        assert!(
            problems[0].what.contains("clore: ") && problems[0].what.contains("vast: a balance")
        );
        vb.lock().unwrap().balance = 10.0;
        f.preflight().await;
        assert!(f.problems().is_empty());
    }

    #[tokio::test]
    async fn an_old_labelled_rental_unknown_to_the_ledger_is_told_of_never_released() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![]);
        let listed = |id: &str, tag: &str, age: i64| Rental {
            id: id.into(),
            host: "h".into(),
            image: "ghcr.io/x/prover:1".into(),
            created: now() - age,
            tag: Some(tag.into()),
            usd_hour: 0.2,
            state: State::Running,
            ports: vec![],
            ends: None,
        };
        vb.lock().unwrap().rentals = vec![
            listed("old", "licash-00", STRAY_AFTER + 60),
            listed("young", "licash-01", 3600),
            listed("theirs", "other-02", STRAY_AFTER + 60),
        ];
        let f = fleet(dir.path(), vec![vast], policy(2));
        f.reconcile().await.unwrap();
        let problems = f.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].key, "stray vast old");
        assert!(problems[0].what.contains("destroy it by hand"));
        assert!(vb.lock().unwrap().released.is_empty(), "never released");
        // Over once it is no longer listed.
        vb.lock().unwrap().rentals.clear();
        f.reconcile().await.unwrap();
        assert!(f.problems().is_empty());
    }

    async fn port_saying(greeting: &'static [u8]) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = listener.accept().await {
                let _ = c.write_all(greeting).await;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        port
    }

    #[tokio::test]
    async fn up_once_its_port_answers_or_let_go_of_and_avoided() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2), offer("6", 0.3)]);
        vb.lock().unwrap().port = port_saying(b"SSH-2.0-OpenSSH_10.0\r\n").await;
        let mut p = policy(3);
        p.up_within = Duration::from_secs(1);
        let f = fleet(dir.path(), vec![vast], p);
        let m = f.rent(&[]).await.unwrap();
        let at = f.wait_up(&m).await.unwrap();
        assert_eq!(at, (PUBLIC.into(), vb.lock().unwrap().port));

        // A port that says something else is not up.
        vb.lock().unwrap().port = port_saying(b"HTTP/1.1 400").await;
        let m = f.rent(&[]).await.unwrap();
        let e = f.wait_up(&m).await.unwrap_err().to_string();
        assert!(e.contains("not up within") && e.contains("HTTP"), "{e}");
        assert_eq!(vb.lock().unwrap().released, ["vast2"]);
        assert!(f.ledger().avoided("vast", now()).unwrap().contains("h6"));

        // One down is let go of at once.
        let (vast, vb) = market("vast", true, vec![offer("7", 0.2)]);
        let dir = tempfile::tempdir().unwrap();
        let f = fleet(dir.path(), vec![vast], policy(3));
        let m = f.rent(&[]).await.unwrap();
        vb.lock().unwrap().rentals[0].state = State::Down("exited".into());
        let e = f.wait_up(&m).await.unwrap_err().to_string();
        assert!(e.contains("went down"), "{e}");
        assert_eq!(vb.lock().unwrap().released, ["vast1"]);
    }

    fn addr(ip: &str, port: u16) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), port)
    }

    #[test]
    fn only_a_public_address_is_chosen_among_all_resolved() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.0.9",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
        ] {
            let e = public_address("h", vec![addr(ip, 22)]).unwrap_err();
            assert!(e.to_string().contains("no public address"), "{ip}: {e}");
        }
        assert_eq!(
            public_address(
                "h",
                vec![addr("10.0.0.1", 22), addr("::1", 22), addr("8.8.4.4", 22)]
            )
            .unwrap(),
            addr("8.8.4.4", 22)
        );
        assert_eq!(
            public_address("h", vec![addr("2606:4700::1111", 22)]).unwrap(),
            addr("2606:4700::1111", 22)
        );
        assert!(public_address("h", vec![]).is_err());
    }

    /// A market's rental told by name (clore's) or by address (vast's):
    /// both are resolved, filtered, and reached at the one address
    /// returned.
    #[tokio::test]
    async fn a_machine_is_reached_only_at_the_public_address_returned() {
        for (name, host) in [("clore", "n1.de.clorecloud.net"), ("vast", "47.224.206.51")] {
            let dir = tempfile::tempdir().unwrap();
            let (market, book) = market(name, name == "vast", vec![offer("5", 0.2)]);
            let port = port_saying(b"SSH-2.0-OpenSSH_10.0\r\n").await;
            book.lock().unwrap().port = port;
            let mut f = fleet(dir.path(), vec![market], policy(3));
            let m = f.rent(&[]).await.unwrap();
            book.lock().unwrap().rentals[0].ports = vec![(22, host.into(), port)];
            let fake = f.wire.fake.as_mut().unwrap();
            fake.names.insert(
                host.into(),
                vec!["10.0.0.5".parse().unwrap(), "9.9.9.9".parse().unwrap()],
            );
            let at = f.wait_up(&m).await.unwrap();
            assert_eq!(at, ("9.9.9.9".to_string(), port), "{name}");
            let dialed = f.wire.fake.as_ref().unwrap().dialed.lock().unwrap().clone();
            assert_eq!(dialed, [addr("9.9.9.9", port)], "{name}");
        }
    }

    /// A host resolving to nothing public is never connected to, and the
    /// machine is let go of and avoided as any that is not up.
    #[tokio::test]
    async fn a_machine_at_no_public_address_is_never_connected_to() {
        for (name, host, ips) in [
            ("clore", "n1.de.clorecloud.net", vec!["10.0.0.5", "::1"]),
            ("vast", "127.0.0.1", vec!["127.0.0.1"]),
            ("vast", "localhost", vec!["127.0.0.1", "::1"]),
            ("clore", "n2.example", vec![]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (market, book) = market(name, name == "vast", vec![offer("5", 0.2)]);
            let port = port_saying(b"SSH-2.0-OpenSSH_10.0\r\n").await;
            book.lock().unwrap().port = port;
            let mut p = policy(3);
            p.up_within = Duration::from_secs(1);
            let mut f = fleet(dir.path(), vec![market], p);
            let m = f.rent(&[]).await.unwrap();
            book.lock().unwrap().rentals[0].ports = vec![(22, host.into(), port)];
            let fake = f.wire.fake.as_mut().unwrap();
            fake.names.insert(
                host.into(),
                ips.iter().map(|ip| ip.parse().unwrap()).collect(),
            );
            let e = f.wait_up(&m).await.unwrap_err().to_string();
            assert!(e.contains("no public address"), "{host}: {e}");
            assert!(f
                .wire
                .fake
                .as_ref()
                .unwrap()
                .dialed
                .lock()
                .unwrap()
                .is_empty());
            assert_eq!(book.lock().unwrap().released, [format!("{name}1")]);
        }
    }

    /// With the real resolver, a literal or local host is refused before
    /// any connection: a listener on this machine is never reached.
    #[tokio::test]
    async fn a_literal_local_host_is_refused_by_the_real_resolver() {
        let dir = tempfile::tempdir().unwrap();
        let (vast, vb) = market("vast", true, vec![offer("5", 0.2)]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        vb.lock().unwrap().port = port;
        let mut p = policy(3);
        p.up_within = Duration::from_secs(1);
        let mut f = fleet(dir.path(), vec![vast], p);
        f.wire.fake = None;
        let m = f.rent(&[]).await.unwrap();
        let e = f.wait_up(&m).await.unwrap_err().to_string();
        assert!(e.contains("127.0.0.1 is at no public address"), "{e}");
        let accepted = timeout(Duration::from_millis(100), listener.accept()).await;
        assert!(accepted.is_err(), "connected to");
    }
}
