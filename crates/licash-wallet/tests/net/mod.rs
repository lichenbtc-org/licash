//! Hubs in process, behind URLs, with requests that fail on demand, each
//! following a regtest chain of its own.

use licash_wallet::Msat;
mod backups;
mod chain;
mod inbox;

#[allow(unused_imports)]
pub use backups::Lost;
#[allow(unused_imports)]
pub use inbox::Conduct;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use licash::{
    address::{Address, Ephemeral, OwnerKeys},
    authorization::{Authorization, SignedProposal},
    claim::Branch,
    crypto::tagged_hash,
    note::{IssuerKeys, Keyset, Note},
    spend::{Output, Proposal, SpendWitness},
};
use licash_api::{
    Code, Evidenced, Hex, Inquire, Issued, Lock, LockState, Locked, Offer, Offered, Payment,
    Problem, Refund, RefundReleased, Released, Settle, SpendFee,
};
use licash_hub::{Error, Hub, Policy, Settled, Timing};
use licash_wallet::{Response, Transport};

pub const HUB: &str = "http://hub.test";

#[derive(Clone, Copy, Debug)]
pub enum Fault {
    /// The request never reaches the hub.
    Lost,
    /// The hub serves it, but its answer is lost.
    Dropped,
    /// The hub does not serve it, and answers with this problem.
    Refused(Code),
    /// The hub serves it, and answers with this problem all the same, as
    /// a hub lying to its payer would.
    #[allow(dead_code)]
    Belied(Code),
    /// An inquiry the hub answers with no evidence of any note, as a hub
    /// that says nothing and shows nothing would.
    Hushed,
    /// The hub serves it, and its answer reaches the wallet changed so, as
    /// a hub that shows evidence missing or false would.
    #[allow(dead_code)]
    Tampered(Tamper),
}

/// How [`Fault::Tampered`] changes an answer.
pub type Tamper = fn(&[u8]) -> Vec<u8>;

/// An answer of an offer (its grant) or of issuances (each of them, as
/// the outputs of a branch are in no order) with its evidence changed by
/// `change`.
fn evidence_changed(body: &[u8], change: fn(&mut Vec<u8>)) -> Vec<u8> {
    let mut answer: serde_json::Value = serde_json::from_slice(body).unwrap();
    let changed = |field: &mut serde_json::Value| {
        let mut bytes = hex::decode(field.as_str().unwrap()).unwrap();
        change(&mut bytes);
        *field = hex::encode(bytes).into();
    };
    match answer.get_mut("grant") {
        Some(grant) => changed(grant),
        None => answer["issuances"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .for_each(changed),
    }
    serde_json::to_vec(&answer).unwrap()
}

/// An answer whose evidence is cut short by a byte ([`Fault::Tampered`]).
#[allow(dead_code)]
pub fn evidence_missing(body: &[u8]) -> Vec<u8> {
    evidence_changed(body, |bytes| {
        bytes.pop();
    })
}

/// An answer whose last proof is false: a bit flipped in its last
/// response scalar, which both a grant's seal and an issuance's DLEQ end
/// with, before the nonce commitment's two points ([`Fault::Tampered`]).
#[allow(dead_code)]
pub fn evidence_false(body: &[u8]) -> Vec<u8> {
    evidence_changed(body, |bytes| {
        let at = bytes.len() - 40;
        bytes[at] ^= 1;
    })
}

/// What a hub serving a lock's state leaves out of it, or lies about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockLie {
    /// Its payer's signatures.
    Unsigned,
    /// The checkpoint its terms name.
    Unanchored,
    /// It says it was paid, showing no preimage.
    PaidUnshown,
}

struct Site {
    hub: Option<Arc<Hub>>,
    seed: PathBuf,
    db: PathBuf,
    policy: Policy,
    chain: Arc<Mutex<chain::Chain>>,
    inbox: Arc<Mutex<inbox::Inbox>>,
    backups: Arc<Mutex<backups::Backups>>,
}

/// The timing of the hubs' locks: short, to expire them in a test.
pub const TIMING: Timing = Timing {
    window: 20,
    reaction: 2,
    min_depth: 1,
    tx_min_depth: 1,
    max_headers: 4032,
    bury: 6,
    max_lag: 120,
};

#[derive(Default)]
pub struct Net {
    sites: Mutex<HashMap<String, Site>>,
    faults: Mutex<Vec<(&'static str, Fault)>>,
    /// Fees the hubs advertise instead of their own.
    pub stale: Mutex<Option<SpendFee>>,
    /// The depth the hubs ask of locks instead of their own.
    pub depth: Mutex<Option<u32>>,
    /// What the hubs advertise of keeping payments, if they do.
    pub keeping: Mutex<Option<licash_api::inbox::Terms>>,
    /// The mailbox relays the hubs name.
    pub relays: Mutex<Vec<String>>,
    /// The proof of identity the hubs advertise instead of their own: none
    /// as from an older hub, or another.
    pub proof: Mutex<Option<Option<Hex>>>,
    /// What the hubs leave out of the locks' states they serve.
    pub lock_lies: Mutex<Vec<LockLie>>,
    /// Whether the hubs leave the early refund of released locks out of
    /// their features, as a hub of before it.
    pub without_early_refund: std::sync::atomic::AtomicBool,
    /// Whether the hubs leave voiding a refused lock request out of their
    /// features, as a hub of before it, which answers no such route.
    pub without_lock_void: std::sync::atomic::AtomicBool,
    /// The URLs asked, each with the lane it was asked in
    /// ([`licash_wallet::current_lane`]).
    pub asked: Mutex<Vec<(String, Option<u64>)>>,
    /// The takes of kept payments being answered now, and the most ever
    /// at once: each yields once before it is served.
    taking: std::sync::atomic::AtomicUsize,
    pub most_taking: std::sync::atomic::AtomicUsize,
    dirs: Mutex<Vec<tempfile::TempDir>>,
    /// The next request to this path waits until let on ([`Net::hold_next`]).
    held: Mutex<Option<(&'static str, Arc<tokio::sync::Notify>)>>,
}

impl Net {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// A new hub at `url`, charging `fee` on spends and in each branch of
    /// a lock, at height 3 of its chain.
    pub fn start(&self, url: &str, fee: SpendFee) {
        self.start_timed(url, fee, TIMING);
    }

    /// [`Net::start`], its locks timed by `timing`.
    pub fn start_timed(&self, url: &str, fee: SpendFee, timing: Timing) {
        self.start_with(url, fee, 0, timing);
    }

    /// [`Net::start`], charging besides `output_msat` thousandths of a sat
    /// for each note a spend makes.
    pub fn start_per_note(&self, url: &str, fee: SpendFee, output_msat: u64) {
        self.start_with(url, fee, output_msat, TIMING);
    }

    fn start_with(&self, url: &str, fee: SpendFee, output_msat: u64, timing: Timing) {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        Hub::init(&seed, &db).unwrap();
        let policy = Policy {
            spend: fee,
            lock: fee,
            refund: fee,
            output_msat: Msat::from_msat(output_msat),
            timing,
        };
        let hub = Arc::new(Hub::open(&seed, &db, policy).unwrap());
        let chain = chain::Chain::new();
        hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
        self.dirs.lock().unwrap().push(dir);
        let site = Site {
            hub: Some(hub),
            seed,
            db,
            policy,
            chain: Arc::new(Mutex::new(chain)),
            inbox: Arc::default(),
            backups: Arc::default(),
        };
        self.sites.lock().unwrap().insert(url.into(), site);
        self.mine(url, 3, None);
    }

    /// Mine `blocks` on the chain of the hub at `url`, the first with an
    /// activation of `secret` if given, which its hub scans.
    pub fn mine(&self, url: &str, blocks: u32, mut secret: Option<[u8; 32]>) {
        let (hub, chain) = {
            let sites = self.sites.lock().unwrap();
            (sites[url].hub.clone().unwrap(), sites[url].chain.clone())
        };
        let mut chain = chain.lock().unwrap();
        for _ in 0..blocks {
            let block = chain.mine(secret.take()).clone();
            hub.observe(chain.height(), &block).unwrap();
        }
        assert!(hub.synced(chain.height(), &chain.tip()).unwrap());
    }

    /// Mine a block holding `txs` on the chain of the hub at `url`, which
    /// its hub scans.
    #[allow(dead_code)]
    pub fn confirm(&self, url: &str, txs: Vec<bitcoin::Transaction>) {
        let (hub, chain) = {
            let sites = self.sites.lock().unwrap();
            (sites[url].hub.clone().unwrap(), sites[url].chain.clone())
        };
        let mut chain = chain.lock().unwrap();
        let block = chain.mine_with(None, txs).clone();
        hub.observe(chain.height(), &block).unwrap();
        assert!(hub.synced(chain.height(), &chain.tip()).unwrap());
    }

    /// Bitcoin reorganizes the chain of the hub at `url` above `height`:
    /// its blocks past it are gone, which its hub forgets, and those mined
    /// next differ from them.
    #[allow(dead_code)]
    pub fn reorg(&self, url: &str, height: u32) {
        let (hub, chain) = {
            let sites = self.sites.lock().unwrap();
            (sites[url].hub.clone().unwrap(), sites[url].chain.clone())
        };
        let mut chain = chain.lock().unwrap();
        chain.blocks.truncate(height as usize + 1);
        hub.rewind(height + 1).unwrap();
    }

    /// Every contract of the hub at `url` reads transaction locks and
    /// branches of 64 outputs: the hub takes them and says so.
    #[allow(dead_code)]
    pub fn open_gate(&self, url: &str) {
        let hub = self.hub(url);
        hub.read_with(Arc::new(|| licash_hub::Reads::wide(100_000)));
    }

    /// [`Net::open_gate`], and every contract of the hub at `url` reads
    /// point locks too: the hub takes them and names `point-locks`.
    #[allow(dead_code)]
    pub fn open_point_locks(&self, url: &str) {
        let hub = self.hub(url);
        hub.read_with(Arc::new(|| {
            licash_hub::Reads::wide(100_000).with_point_locks()
        }));
    }

    /// [`Net::open_point_locks`], and every contract of the hub at `url`
    /// reads signature locks too: the hub takes them and names
    /// `signature-locks`.
    #[allow(dead_code)]
    pub fn open_signature_locks(&self, url: &str) {
        let hub = self.hub(url);
        hub.read_with(Arc::new(|| {
            licash_hub::Reads::wide(100_000)
                .with_point_locks()
                .with_signature_locks()
        }));
    }

    /// The chain of the hub at `url`, as a wallet reads it.
    #[allow(dead_code)]
    pub fn view(&self, url: &str) -> View {
        View(self.sites.lock().unwrap()[url].chain.clone())
    }

    /// The backups of the hub at `url`, as the test reads and changes them.
    #[allow(dead_code)]
    pub fn backups(&self, url: &str) -> Arc<Mutex<backups::Backups>> {
        self.sites.lock().unwrap()[url].backups.clone()
    }

    /// The hub at `url` keeps backups on `terms`, its clock at `now`.
    #[allow(dead_code)]
    pub fn keep_backups(&self, url: &str, terms: licash_api::backups::Terms, now: i64) {
        let stored = self.backups(url);
        let mut stored = stored.lock().unwrap();
        stored.terms = Some(terms);
        stored.now = now;
    }

    /// `url` serves the hub at `at` too.
    pub fn alias(&self, url: &str, at: &str) {
        let mut sites = self.sites.lock().unwrap();
        let site = &sites[at];
        let alias = Site {
            hub: site.hub.clone(),
            seed: site.seed.clone(),
            db: site.db.clone(),
            policy: site.policy,
            chain: site.chain.clone(),
            inbox: site.inbox.clone(),
            backups: site.backups.clone(),
        };
        sites.insert(url.into(), alias);
    }

    /// Stop the hub at `url` and start it again on its files.
    pub fn restart(&self, url: &str) {
        let mut sites = self.sites.lock().unwrap();
        let site = sites.get_mut(url).unwrap();
        drop(site.hub.take());
        let hub = Hub::open(&site.seed, &site.db, site.policy).unwrap();
        let chain = site.chain.lock().unwrap();
        assert!(hub.synced(chain.height(), &chain.tip()).unwrap());
        site.hub = Some(Arc::new(hub));
    }

    /// The ledger's file of the hub at `url`.
    #[allow(dead_code)]
    pub fn ledger(&self, url: &str) -> std::path::PathBuf {
        self.sites.lock().unwrap()[url].db.clone()
    }

    /// Stop the hub at `url`, its files kept: requests to it fail until
    /// [`Net::restart`] starts it again.
    #[allow(dead_code)]
    pub fn stop(&self, url: &str) {
        let mut sites = self.sites.lock().unwrap();
        drop(sites.get_mut(url).unwrap().hub.take());
    }

    /// Restart the hub at `url` with a second keyset of its seed beside
    /// its first, which it then proves its own with it: as a hub showing
    /// those who ask it later another list than it showed before.
    #[allow(dead_code)]
    pub fn add_keyset(&self, url: &str) {
        {
            let mut sites = self.sites.lock().unwrap();
            let site = sites.get_mut(url).unwrap();
            drop(site.hub.take());
            let text = std::fs::read_to_string(&site.seed).unwrap();
            let mut seed = [0; 32];
            hex::decode_to_slice(text.trim(), &mut seed).unwrap();
            let keys = IssuerKeys::from_seed(&seed, 1);
            rusqlite::Connection::open(&site.db)
                .unwrap()
                .execute(
                    "INSERT INTO keysets (id, idx, created_at) VALUES (?1, 1, 0)",
                    rusqlite::params![keys.id()],
                )
                .unwrap();
        }
        self.restart(url);
    }

    /// Restart the hub at `url`, charging `fee` on spends and in each
    /// branch of a lock from now on.
    #[allow(dead_code)]
    pub fn refee(&self, url: &str, fee: SpendFee) {
        {
            let mut sites = self.sites.lock().unwrap();
            let policy = &mut sites.get_mut(url).unwrap().policy;
            (policy.spend, policy.lock, policy.refund) = (fee, fee, fee);
        }
        self.restart(url);
    }

    /// Restart the hub at `url`, timing its locks by `timing` from now on:
    /// as a hub raising its depth or reaction after others locked.
    #[allow(dead_code)]
    pub fn retime(&self, url: &str, timing: Timing) {
        {
            let mut sites = self.sites.lock().unwrap();
            sites.get_mut(url).unwrap().policy.timing = timing;
        }
        self.restart(url);
    }

    /// The next request to `path` fails so.
    pub fn fail(&self, path: &'static str, fault: Fault) {
        self.faults.lock().unwrap().push((path, fault));
    }

    /// The next request to `path` waits, unanswered, until the returned
    /// gate lets it on (`notify_one`), whatever runs meanwhile.
    #[allow(dead_code)]
    pub fn hold_next(&self, path: &'static str) -> Arc<tokio::sync::Notify> {
        let gate = Arc::new(tokio::sync::Notify::new());
        *self.held.lock().unwrap() = Some((path, gate.clone()));
        gate
    }

    pub fn hub(&self, url: &str) -> Arc<Hub> {
        self.sites.lock().unwrap()[url].hub.clone().unwrap()
    }

    /// The fees the hub at `url` has counted as its income.
    #[allow(dead_code)]
    pub fn income(&self, url: &str) -> Msat {
        let db = self.sites.lock().unwrap()[url].db.clone();
        licash_hub::Ledger::open(&db)
            .unwrap()
            .stats()
            .unwrap()
            .income
    }

    /// The issuer keys of the hub at `url`, from its seed file.
    fn issuer(&self, url: &str) -> (IssuerKeys, Keyset) {
        let text = std::fs::read_to_string(&self.sites.lock().unwrap()[url].seed).unwrap();
        let mut seed = [0; 32];
        hex::decode_to_slice(text.trim(), &mut seed).unwrap();
        let keys = IssuerKeys::from_seed(&seed, 0);
        let keyset = keys.keyset().clone();
        (keys, keyset)
    }

    pub fn serve(&self, url: &str, body: Option<Vec<u8>>) -> Result<Response, String> {
        let at = url.find("/v1/").ok_or("no such path")?;
        let (site, path) = url.split_at(at);
        let fault = {
            let mut faults = self.faults.lock().unwrap();
            let found = faults.iter().position(|(p, _)| *p == path);
            found.map(|i| faults.remove(i).1)
        };
        match fault {
            Some(Fault::Lost) => return Err("connection refused".into()),
            Some(Fault::Refused(code)) => {
                let problem = Problem::new(code, "refused as asked");
                return Ok(Response {
                    status: code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                });
            }
            Some(Fault::Hushed) => {
                let asked: Inquire = serde_json::from_slice(&body.unwrap()).unwrap();
                let none = vec![Vec::new(); asked.notes.len()];
                return Ok(Response {
                    status: 200,
                    body: serde_json::to_vec(&Evidenced::new(&none)).unwrap(),
                });
            }
            _ => {}
        }
        let (hub, kept, stored) = {
            let sites = self.sites.lock().unwrap();
            let site = sites.get(site).ok_or("no such host")?;
            let hub = site.hub.clone().ok_or("no such host")?;
            (hub, site.inbox.clone(), site.backups.clone())
        };
        if path.starts_with(licash_api::inbox::INBOX) {
            let answer = kept.lock().unwrap().serve(path, body.as_deref());
            if let Some(Fault::Dropped) = fault {
                return Err("connection reset".into());
            }
            return Ok(match answer {
                // As the service answers a route it does not serve.
                None => Response {
                    status: 404,
                    body: Vec::new(),
                },
                Some(Ok(body)) => Response { status: 200, body },
                Some(Err(problem)) => Response {
                    status: problem.code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                },
            });
        }
        let lost = match (path.starts_with("/v1/backups/"), &body) {
            (true, Some(_)) => stored.lock().unwrap().lose.take(),
            _ => None,
        };
        if lost == Some(backups::Lost::Request) {
            return Err("connection reset".into());
        }
        let answer = match (path, body) {
            (licash_api::INFO, None) => {
                let info = self.info(&hub, kept.lock().unwrap().conduct);
                match stored.lock().unwrap().terms {
                    None => info,
                    Some(terms) => info.map(|info| {
                        let mut info: licash_api::Info = serde_json::from_slice(&info).unwrap();
                        info.backups = Some(terms);
                        serde_json::to_vec(&info).unwrap()
                    }),
                }
            }
            (path, None) if path.starts_with("/v1/backups/") => {
                backups::id_of(path).and_then(|id| stored.lock().unwrap().read(&id))
            }
            (path, Some(body)) if path.starts_with("/v1/backups/") => {
                backups::id_of(path).and_then(|id| stored.lock().unwrap().write(&hub, &id, &body))
            }
            (licash_api::RELEASE, Some(body)) => release(&hub, &kept, &body),
            (path, None) if path.starts_with(licash_api::notices::PATH) => notice_feed(&hub, path),
            (path, None) if path.starts_with("/v1/lock/") => {
                let lies = self.lock_lies.lock().unwrap().clone();
                lock_state(&hub, &path[9..], &lies)
            }
            (path, Some(body)) => post(&hub, path, &body),
            _ => Err(Problem::invalid("no such route")),
        };
        if lost == Some(backups::Lost::Answer) {
            return Err("connection reset".into());
        }
        match fault {
            Some(Fault::Dropped) => return Err("connection reset".into()),
            Some(Fault::Belied(code)) => {
                let problem = Problem::new(code, "refused, served all the same");
                return Ok(Response {
                    status: code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                });
            }
            _ => {}
        }
        Ok(match answer {
            Ok(body) => match fault {
                Some(Fault::Tampered(change)) => Response {
                    status: 200,
                    body: change(&body),
                },
                _ => Response { status: 200, body },
            },
            Err(problem) => Response {
                status: problem.code.status(),
                body: serde_json::to_vec(&problem).unwrap(),
            },
        })
    }

    fn info(&self, hub: &Hub, conduct: Conduct) -> Result<Vec<u8>, Problem> {
        let mut info = hub.advertise().map_err(problem)?;
        if !matches!(conduct, Conduct::None | Conduct::Noteless) {
            info.features.push(licash_api::inbox::FEATURE_NOTE.into());
        }
        if let Some(stale) = *self.stale.lock().unwrap() {
            info.fees.spend = stale;
        }
        if !self
            .without_early_refund
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            info.features
                .push(licash_api::FEATURE_REFUND_RELEASED.into());
        }
        if !self
            .without_lock_void
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            info.features.push(licash_api::FEATURE_LOCK_VOID.into());
        }
        if let (Some(depth), Some(locks)) = (*self.depth.lock().unwrap(), info.locks.as_mut()) {
            locks.min_depth = depth;
        }
        info.keeping = *self.keeping.lock().unwrap();
        info.relays = self.relays.lock().unwrap().clone();
        if let Some(proof) = self.proof.lock().unwrap().clone() {
            info.proof = proof;
        }
        Ok(serde_json::to_vec(&info).unwrap())
    }
}

/// The entries of the notice feed after the `after` the path asks.
fn notice_feed(hub: &Hub, path: &str) -> Result<Vec<u8>, Problem> {
    let after = path
        .split_once("?after=")
        .and_then(|(_, after)| after.parse().ok())
        .ok_or_else(|| Problem::invalid("after must be a number"))?;
    let entries = hub.lock_notices(after).map_err(problem)?;
    Ok(serde_json::to_vec(&licash_api::notices::Page { entries }).unwrap())
}

fn post(hub: &Hub, path: &str, body: &[u8]) -> Result<Vec<u8>, Problem> {
    let json = |e: serde_json::Error| Problem::invalid(e.to_string());
    let lookup = |id: &[u8; 32]| hub.keyset(id);
    let answer = match path {
        licash_api::notices::PATH => {
            let notice: licash_api::notices::Notice = serde_json::from_slice(body).map_err(json)?;
            hub.post_notice(&notice).map_err(problem)?;
            serde_json::to_vec(&licash_api::notices::Posted {})
        }
        licash_api::OFFER => {
            let offer: Offer = serde_json::from_slice(body).map_err(json)?;
            let (proposal, witness) = offer.decode(lookup)?;
            let holds = offer.holds()?;
            let grant = (hub.offer_held(&proposal, &witness, holds.as_deref())).map_err(problem)?;
            serde_json::to_vec(&Offered::new(&grant)?)
        }
        licash_api::INQUIRE => {
            let inquire: Inquire = serde_json::from_slice(body).map_err(json)?;
            let (keyset, at, notes) = inquire.decode()?;
            let evidence = hub.inquire(&keyset, at, &notes).map_err(problem)?;
            serde_json::to_vec(&Evidenced::new(&evidence))
        }
        licash_api::LOCK => {
            let lock: Lock = serde_json::from_slice(body).map_err(json)?;
            let (signed, witness) = lock.decode(lookup)?;
            let certificate = match lock.transaction() {
                Some(transaction) => hub.lock_tx(&signed, &witness, transaction),
                None => hub.lock(&signed, &witness),
            }
            .map_err(problem)?;
            serde_json::to_vec(&Locked::new(&certificate))
        }
        licash_api::LOCK_VOID => {
            let lock: Lock = serde_json::from_slice(body).map_err(json)?;
            let (signed, witness) = lock.decode(lookup)?;
            let issued = hub.void_lock(&signed, &witness).map_err(problem)?;
            serde_json::to_vec(&Issued::new(&issued))
        }
        decide if decide.starts_with("/v1/lock/") && decide.ends_with("/decide") => {
            let id =
                licash_api::lock_id(&decide["/v1/lock/".len()..decide.len() - "/decide".len()])?;
            let decision = hub.decide(&id).map_err(problem)?;
            let settled = match decision.branch {
                Settled::Pay => licash_api::Settled::Pay,
                Settled::Refund => licash_api::Settled::Refund,
            };
            serde_json::to_vec(&licash_api::Decided {
                branch: settled,
                issuances: Issued::new(&decision.issued).issuances,
            })
        }
        licash_api::SETTLE => {
            let settle: Settle = serde_json::from_slice(body).map_err(json)?;
            let (id, preimage) = settle.decode()?;
            let issued = hub.settle(&id, &preimage).map_err(problem)?;
            serde_json::to_vec(&Issued::new(&issued))
        }
        licash_api::ACCEPT => {
            let accept: licash_api::Accept = serde_json::from_slice(body).map_err(json)?;
            let issued = hub
                .settle_signature(&accept.id()?, &accept.signature)
                .map_err(problem)?;
            serde_json::to_vec(&Issued::new(&issued))
        }
        licash_api::REFUND => {
            let refund: Refund = serde_json::from_slice(body).map_err(json)?;
            let issued = hub.refund(&refund.decode()?).map_err(problem)?;
            serde_json::to_vec(&Issued::new(&issued))
        }
        licash_api::REFUND_RELEASED => {
            let refund: RefundReleased = serde_json::from_slice(body).map_err(json)?;
            let (id, releases) = refund.decode()?;
            let issued = hub.refund_released(&id, &releases).map_err(problem)?;
            serde_json::to_vec(&Issued::new(&issued))
        }
        _ => return Err(Problem::invalid("no such route")),
    };
    Ok(answer.unwrap())
}

/// Released, then kept for its payee if asked, as the hub service does.
fn release(hub: &Hub, kept: &Mutex<inbox::Inbox>, body: &[u8]) -> Result<Vec<u8>, Problem> {
    let release: licash_api::inbox::Release =
        serde_json::from_slice(body).map_err(|e| Problem::invalid(e.to_string()))?;
    let (signed, witness) = release.release.decode(|id| hub.keyset(id))?;
    if let Some(keep) = &release.keep {
        keep.decode()?;
    }
    let unlock = hub.release(&signed, &witness).map_err(problem)?;
    let kept = match &release.keep {
        Some(keep) => {
            let proposal = signed.proposal();
            let receipt = licash_api::inbox::Receipt {
                keyset: release.release.keyset.clone(),
                signed: release.release.signed.clone(),
                unlock: Hex(unlock.to_vec()),
                note: keep.note.clone(),
            };
            let ephemeral = proposal.ephemeral().0.to_vec();
            let id = *proposal.id().as_bytes();
            kept.lock().unwrap().keep(id, ephemeral, keep, receipt)?
        }
        None => false,
    };
    let released = licash_api::inbox::Released {
        released: Released::new(&unlock),
        kept,
    };
    Ok(serde_json::to_vec(&released).unwrap())
}

fn lock_state(hub: &Hub, id: &str, lies: &[LockLie]) -> Result<Vec<u8>, Problem> {
    let id = licash_api::lock_id(id)?;
    if let Some(lock) = hub.tx_locked(&id).map_err(problem)? {
        let branch = |settled: Settled| match settled {
            Settled::Pay => licash_api::Settled::Pay,
            Settled::Refund => licash_api::Settled::Refund,
        };
        let mut state = LockState::new(
            &lock.proposal,
            &lock.certificate,
            lock.settled.map(branch),
            None,
        )
        .with_signatures(&hub.lock_signatures(&id).map_err(problem)?)
        .of_transaction(lock.decision.map(branch));
        if let Some(checkpoint) = hub
            .checkpoint_named(lock.terms.checkpoint())
            .map_err(problem)?
        {
            state = state.with_checkpoint(&checkpoint);
        }
        return Ok(serde_json::to_vec(&state).unwrap());
    }
    let lock = hub.locked(&id).map_err(problem)?;
    let signatures = hub.lock_signatures(&id).map_err(problem)?;
    let mut settled = lock.settled.map(|branch| match branch {
        Settled::Pay => licash_api::Settled::Pay,
        Settled::Refund => licash_api::Settled::Refund,
    });
    if lies.contains(&LockLie::PaidUnshown) {
        settled = Some(licash_api::Settled::Pay);
    }
    let mut state = LockState::new(&lock.proposal, &lock.certificate, settled, lock.preimage)
        .with_signatures(&signatures);
    let terms = lock.proposal.lock().unwrap().terms();
    let named = match terms {
        licash::spend::LockTerms::Point(terms) => {
            state = state.of_point();
            *terms.checkpoint()
        }
        licash::spend::LockTerms::Signature(terms) => {
            state.kind = Some(licash_api::LockKind::Signature);
            state.acceptance = lock.signature;
            *terms.checkpoint()
        }
        terms => *terms.hash().unwrap().checkpoint(),
    };
    if let Some(checkpoint) = hub.checkpoint_named(&named).map_err(problem)? {
        state = state.with_checkpoint(&checkpoint);
    }
    if lies.contains(&LockLie::Unsigned) {
        state.signatures.clear();
    }
    if lies.contains(&LockLie::Unanchored) {
        state.checkpoint = None;
    }
    Ok(serde_json::to_vec(&state).unwrap())
}

/// As the hub service answers.
fn problem(e: Error) -> Problem {
    let code = match &e {
        Error::Refused(refusal) => refusal.code(),
        Error::Invalid(_) => Code::Invalid,
        _ => Code::Unavailable,
    };
    Problem::new(code, e.to_string())
}

/// A wallet's way onto the network.
#[derive(Clone)]
pub struct Link(pub Arc<Net>);

impl Transport for Link {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        // Its lane as it is first polled, as a transport reads it.
        let (net, url) = (self.0.clone(), url.to_owned());
        async move {
            let lane = licash_wallet::current_lane();
            net.asked.lock().unwrap().push((url.clone(), lane));
            let gate = {
                let mut held = net.held.lock().unwrap();
                match &*held {
                    Some((path, _)) if url.ends_with(path) => held.take().map(|(_, gate)| gate),
                    _ => None,
                }
            };
            if let Some(gate) = gate {
                gate.notified().await;
            }
            if url.ends_with(licash_api::inbox::TAKE) {
                use std::sync::atomic::Ordering::SeqCst;
                let now = net.taking.fetch_add(1, SeqCst) + 1;
                net.most_taking.fetch_max(now, SeqCst);
                tokio::task::yield_now().await;
                net.taking.fetch_sub(1, SeqCst);
            }
            net.serve(&url, body)
        }
    }
}

impl Net {
    /// A payment of `amount` to `to` at the hub at `url`, its fee paid, from
    /// notes its keys made for someone outside any wallet.
    pub fn pay(&self, url: &str, to: &Address, amount: u64) -> Payment {
        self.pay_msat(url, to, Msat::sats(amount))
    }

    /// [`Net::pay`] to the millisatoshi.
    pub fn pay_msat(&self, url: &str, to: &Address, amount: Msat) -> Payment {
        self.pay_with(url, to, amount).0
    }

    /// How the hub at `url` keeps payments asked kept.
    #[allow(dead_code)]
    pub fn conduct(&self, url: &str, conduct: Conduct) {
        self.sites.lock().unwrap()[url]
            .inbox
            .lock()
            .unwrap()
            .conduct = conduct;
    }

    /// How many payments the hub at `url` keeps, and how many of them
    /// their payees acknowledged.
    #[allow(dead_code)]
    pub fn kept(&self, url: &str) -> (usize, usize) {
        self.sites.lock().unwrap()[url]
            .inbox
            .lock()
            .unwrap()
            .counts()
    }

    /// [`Net::pay`], kept at the hub under the tag and key `tagged` finds
    /// it by: the payee's, or another's.
    #[allow(dead_code)]
    pub fn pay_kept(&self, url: &str, to: &Address, amount: u64, tagged: &Address) -> Payment {
        let (payment, ephemeral) = self.pay_with(url, to, Msat::sats(amount));
        let hub = self.hub(url);
        let (signed, _) = payment.decode(|id| hub.keyset(id)).unwrap();
        let id = signed.proposal().id();
        let keep = licash_api::inbox::Keep::new(&ephemeral.shared(tagged).unwrap(), &id).0;
        let receipt = licash_api::inbox::Receipt {
            keyset: payment.keyset.clone(),
            signed: payment.signed.clone(),
            unlock: payment.unlock.clone(),
            note: None,
        };
        let eph = ephemeral.public().0.to_vec();
        let inbox = self.sites.lock().unwrap()[url].inbox.clone();
        assert!(inbox
            .lock()
            .unwrap()
            .keep(*id.as_bytes(), eph, &keep, receipt)
            .unwrap());
        payment
    }

    /// An entry `tagged` finds in the inbox of the hub at `url`, under a
    /// key it cannot take it with.
    #[allow(dead_code)]
    pub fn keep_junk(&self, url: &str, tagged: &Address) {
        let (payment, ephemeral) = self.pay_with(
            url,
            &OwnerKeys::from_seed(&[0xfb; 32]).unwrap().address(),
            Msat::sats(2),
        );
        let shared = ephemeral.shared(tagged).unwrap();
        let keep = licash_api::inbox::Keep {
            tag: Hex(licash_api::inbox::tag(&shared).to_vec()),
            key: Hex(vec![0x55; 32]),
            commitment: Hex(vec![0x66; 32]),
            note: None,
        };
        let receipt = licash_api::inbox::Receipt {
            keyset: payment.keyset.clone(),
            signed: payment.signed.clone(),
            unlock: payment.unlock.clone(),
            note: None,
        };
        let eph = ephemeral.public().0.to_vec();
        let inbox = self.sites.lock().unwrap()[url].inbox.clone();
        let mut proposal = [0; 32];
        proposal.copy_from_slice(&licash::crypto::tagged_hash("junk", &[&eph])[..32]);
        inbox
            .lock()
            .unwrap()
            .keep(proposal, eph, &keep, receipt)
            .unwrap();
    }

    /// [`Net::pay`], and the ephemeral key it was made with: of one note
    /// minted for a payer outside any wallet, worth the payment and its
    /// hub's fee on it.
    fn pay_with(&self, url: &str, to: &Address, amount: Msat) -> (Payment, Ephemeral) {
        let hub = self.hub(url);
        let (keys, keyset) = self.issuer(url);
        let fee = hub.info().policy.fees().spending().due(1);
        let payer = OwnerKeys::from_seed(&[0xfa; 32]).unwrap();
        let (note, minted) = mint(&keys, &payer, amount + fee);
        let ephemeral = Ephemeral::random();
        let output = ephemeral.derive(to, amount, Branch::Pay, 0).unwrap();
        let proposal = Proposal::new(
            &keyset,
            vec![note.message().clone()],
            ephemeral.public(),
            vec![Output::from_derivation(&keyset, &output).unwrap()],
            fee,
            None,
        )
        .unwrap();
        let witness = SpendWitness::prove(
            &keyset,
            &proposal,
            &[note.to_value().unwrap()],
            &[output.opening().clone()],
        )
        .unwrap();
        let grant = hub.offer(&proposal, &witness).unwrap();
        let owner = minted
            .ownership()
            .owner_secret(payer.spend_secret())
            .unwrap();
        let signed = SignedProposal::sign(
            &keyset,
            proposal,
            Authorization::Granted(Box::new(grant)),
            &[owner],
        )
        .unwrap();
        let unlock = hub.release(&signed, &witness).unwrap();
        (Payment::new(url, &signed, &unlock), ephemeral)
    }
}

/// A note of `amount` to `to`, as issued before the hub's ledger began, and
/// what derives its keys.
fn mint(keys: &IssuerKeys, to: &OwnerKeys, amount: Msat) -> (Note, licash::note::Derivation) {
    let d = Ephemeral::random()
        .derive(&to.address(), amount, Branch::Pay, 0)
        .unwrap();
    let c = d.commitment(keys.keyset());
    let ctx = tagged_hash("test/mint", &[&c.0]);
    let issued = keys.value().issue(&ctx, 0, &c).unwrap();
    let note = Note::new(keys.keyset(), d.opening(), ctx, 0, issued).unwrap();
    (note, d)
}

/// A hub's chain, as a wallet reads it: without filters.
#[derive(Clone)]
#[allow(dead_code)]
pub struct View(Arc<Mutex<chain::Chain>>);

#[allow(dead_code)]
impl View {
    /// The checkpoint at `height` of the chain.
    pub fn checkpoint(&self, height: u32) -> licash::chain::Checkpoint {
        self.0.lock().unwrap().checkpoint(height)
    }

    pub fn height(&self) -> u32 {
        self.0.lock().unwrap().height()
    }
}

impl licash_wallet::Blocks for View {
    fn height(&self) -> impl std::future::Future<Output = Result<u32, String>> + Send {
        std::future::ready(Ok(self.0.lock().unwrap().height()))
    }

    fn hash(
        &self,
        height: u32,
    ) -> impl std::future::Future<Output = Result<bitcoin::BlockHash, String>> + Send {
        let chain = self.0.lock().unwrap();
        let hash = chain.blocks.get(height as usize).map(|b| b.block_hash());
        std::future::ready(hash.ok_or_else(|| format!("no block {height}")))
    }

    fn filter(
        &self,
        _: &bitcoin::BlockHash,
    ) -> impl std::future::Future<Output = Result<Option<Vec<u8>>, String>> + Send {
        std::future::ready(Ok(None))
    }

    fn block(
        &self,
        hash: &bitcoin::BlockHash,
    ) -> impl std::future::Future<Output = Result<bitcoin::Block, String>> + Send {
        let chain = self.0.lock().unwrap();
        let block = chain
            .blocks
            .iter()
            .find(|b| b.block_hash() == *hash)
            .cloned();
        std::future::ready(block.ok_or_else(|| format!("no block {hash}")))
    }
}

/// The address of the one-time owner `n` of the wallet of `seed`, as its
/// seed derives it: what a restored wallet derives again, and what a swap
/// provider is asked to pay.
#[allow(dead_code)]
pub fn one_time_address(seed: u8, n: u32) -> Vec<u8> {
    use licash::crypto::tagged_hash;
    let receive = tagged_hash("licash/receive/seed", &[&[seed; 32]]);
    let owner = tagged_hash("licash/receive/owner", &[&receive, &n.to_be_bytes()]);
    licash::address::OwnerKeys::from_seed(&owner)
        .unwrap()
        .address()
        .to_bytes()
        .to_vec()
}
