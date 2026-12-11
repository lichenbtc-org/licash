//! Swaps between two hubs in process, through a provider whose clients
//! reach it as they reach the hubs.

use licash::amount::Msat;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use licash::claim::Branch;
use licash::crypto::{generator_mul, Point, ScalarBytes};
use licash::spend::{lock_hash, ChainProfile, FundedOutput, ProposalId};
use licash::value::{own_lock_context, public_prove};
use licash_api::{
    swaps::{self, Part, Request},
    Code, Fee, Hex, Problem, SpendFee,
};
use licash_swaps::{Config, Issuer, Notice, Provider, Stage};
use licash_wallet::{Error, Protection, Response, SwapLimits, SwapState, Transport, Wallet};
use net::{one_time_address, Fault, Link, Net};

const A: &str = "http://a.test";
const B: &str = "http://b.test";
const C: &str = "http://c.test";
const PROVIDER: &str = "http://swaps.test";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
const CONFIG: Config = Config {
    fee: Fee {
        base: Msat::sats(1),
        ppm: 10_000,
    },
    min: Msat::sats(5),
    max: Msat::sats(150),
    margin: 6,
    confirm: 4,
};
/// Hub A's response window, longer than B's ([`net::TIMING`]): a provider
/// paying at B needs the client's lock at A to outlive its own by B's
/// window and more.
const WINDOW_A: u32 = 100;
/// Where a swap's lock at A expires: the provider's margin and the wallet's
/// window past the height of 3.
const EXPIRY_A: u32 = 3 + LEAD_B + licash_wallet::SWAP_WINDOW;
/// Where the provider's lock at B expires: at B's latest, which the client
/// then claims with [`licash_wallet::PROTECTED_MARGIN`] blocks to spare.
const EXPIRY_B: u32 = 20;
/// Blocks the client's lock outlives the provider's at B at least: the
/// hub's depth and reaction ([`net::TIMING`]), the refund request's
/// confirmation, B's window, reading the preimage, the provider's margin
/// one and the alert's grace (2).
const LEAD_B: u32 = 1 + 2 + 4 + 20 + 1 + 6 + 1 + 2;
/// And at A.
const LEAD_A: u32 = 1 + 2 + 4 + WINDOW_A + 1 + 6 + 1 + 2;
/// Blocks the client's lock outlives B's own lock, B the provider: the
/// confirmation of an activation on Bitcoin, reading it, the provider's
/// margin and one.
const OWN_LEAD: u32 = 4 + 1 + 6 + 1;

/// Both hubs' window when B is the provider: too short at A for a third
/// party to outlast B's window, long enough for B itself.
const WINDOW: u32 = 30;

/// Whether hub B holds a hash for another of its services.
type Guard = Box<dyn Fn(&[u8; 32]) -> Result<bool, String> + Send + Sync>;

#[test]
fn a_hash_reservation_is_not_proof_of_lock_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    let hash = [1; 32];
    let id = ProposalId::from_bytes([2; 32]);
    assert!(!licash_swaps::holds_hash(&path, &hash).unwrap());
    assert!(!licash_swaps::owns_hash_lock(&path, &hash, &id).unwrap());
    assert!(!path.exists());
    // A wallet's file that holds no provider's tables reserves nothing.
    let net = Net::new();
    let wallet = Wallet::create(
        &path,
        &[0x50; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net),
    )
    .unwrap();
    assert!(!licash_swaps::holds_hash(&path, &hash).unwrap());
    let _provider = Provider::create(wallet, Config::default()).unwrap();
    assert!(!licash_swaps::holds_hash(&path, &hash).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO provider_swaps (id, hash, from_url, to_url, address, amount, fee, paid,
            expiry_from_height, expiry_height, state, created_at, updated_at)
         VALUES (?1, ?2, 'a', 'b', x'00', 1, 0, 1, 1, 1, 'accepted', 0, 0)",
        rusqlite::params![[9u8; 32], hash],
    )
    .unwrap();
    assert!(licash_swaps::holds_hash(&path, &hash).unwrap());
    assert!(!licash_swaps::owns_hash_lock(&path, &hash, &id).unwrap());
    db.execute("UPDATE provider_swaps SET lock = ?1", [[3; 32]])
        .unwrap();
    assert!(!licash_swaps::owns_hash_lock(&path, &hash, &id).unwrap());
    db.execute("UPDATE provider_swaps SET lock = ?1", [id.as_bytes()])
        .unwrap();
    assert!(licash_swaps::owns_hash_lock(&path, &hash, &id).unwrap());
}

/// A provider on a new wallet at `path`.
fn bare_provider(path: &std::path::Path) -> Provider<Link> {
    let wallet = Wallet::create(
        path,
        &[0x50; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(Net::new()),
    )
    .unwrap();
    Provider::create(wallet, Config::default()).unwrap()
}

#[test]
fn the_provider_keeps_its_tables_in_its_wallets_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    let wallet = Wallet::create(
        &path,
        &[0x50; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(Net::new()),
    )
    .unwrap();
    // A wallet alone has no provider to open.
    let refused = Provider::open(wallet, Config::default()).err().unwrap();
    assert!(
        refused.to_string().contains("no swap provider"),
        "{refused}"
    );
    let wallet = Wallet::open(&path, Link(Net::new())).unwrap();
    let provider = Provider::create(wallet, Config::default()).unwrap();
    drop(provider);
    let db = rusqlite::Connection::open(&path).unwrap();
    let versions: Vec<(String, i64)> = db
        .prepare("SELECT component, version FROM schema_versions ORDER BY component")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        versions,
        [("provider".to_owned(), 4), ("wallet".to_owned(), 11)]
    );
    let wallet = Wallet::open(&path, Link(Net::new())).unwrap();
    let again = Provider::create(wallet, Config::default()).err().unwrap();
    assert!(again.to_string().contains("already"), "{again}");
    // Opened again, it is the same provider: its Nostr key stays.
    let wallet = Wallet::open(&path, Link(Net::new())).unwrap();
    assert!(Provider::open(wallet, Config::default()).is_ok());
}

#[test]
fn a_provider_counting_whole_satoshis_is_refused_and_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    drop(bare_provider(&path));
    // Its amounts in whole satoshis, as version 2 kept them.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE schema_versions SET version = 2 WHERE component = 'provider'",
        [],
    )
    .unwrap();
    let wallet = Wallet::open(&path, Link(Net::new())).unwrap();
    let refused = Provider::open(wallet, Config::default()).err().unwrap();
    assert!(refused.to_string().contains("swaps schema 2"), "{refused}");
    let held = licash_swaps::holds_hash(&path, &[1; 32]).unwrap_err();
    assert!(held.to_string().contains("swaps schema 2"), "{held}");
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'provider'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 2);
}

#[test]
fn the_providers_rows_hold_to_their_kinds_and_states() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    let _provider = bare_provider(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let swap = |state: &str, kind: &str, amount: i64| {
        db.execute(
            "INSERT INTO provider_swaps (id, hash, from_url, to_url, address, amount, fee, paid,
                expiry_from_height, expiry_height, state, kind, created_at, updated_at)
             VALUES (randomblob(32), randomblob(32), 'a', 'b', x'00', ?3, 0, 1, 1, 1, ?1, ?2, 0, 0)",
            rusqlite::params![state, kind, amount],
        )
    };
    assert!(swap("accepted", "notes", 1).is_ok());
    assert!(swap("accepted", "lightning", 1).is_ok());
    assert!(swap("begun", "notes", 1).is_err());
    assert!(swap("accepted", "barter", 1).is_err());
    assert!(swap("accepted", "notes", -1).is_err());
    let event = |kind: &str| {
        db.execute(
            "INSERT INTO provider_events (at, kind, json) VALUES (0, ?1, '{}')",
            [kind],
        )
    };
    // A notice of a kind this version does not know is kept as it is.
    assert!(event("alert").is_ok());
    assert!(event("gossip").is_ok());
    // A payout's coin is recorded for a payout only, and a scan keeps a
    // hash of a block's length or none.
    let orphan = db.execute(
        "INSERT INTO provider_payout_fundings (id, tx, vout) VALUES (randomblob(32), x'00', 0)",
        [],
    );
    assert!(orphan.is_err());
}

#[test]
fn one_snapshot_of_a_providers_wallet_file_is_the_provider_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    let wallet = Wallet::create(
        &path,
        &[0x50; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(Net::new()),
    )
    .unwrap();
    let to = dir.path().join("snapshot.sqlite");
    let provider = Provider::create(wallet, Config::default()).unwrap();
    let nostr = provider.nostr_secret().unwrap();
    provider.wallet().backup_to(&to).unwrap();
    drop(provider);
    let wallet = Wallet::open(&to, Link(Net::new())).unwrap();
    let restored = Provider::open(wallet, Config::default()).unwrap();
    assert_eq!(restored.nostr_secret().unwrap(), nostr);
}

/// The provider, as its clients reach it.
#[derive(Default)]
struct Desk {
    provider: Mutex<Option<Arc<Provider<Link>>>>,
    /// The next request to each path fails so.
    faults: Mutex<Vec<(&'static str, Fault)>>,
    /// Every request fails: the provider is gone.
    gone: AtomicBool,
    /// Answered to the next swap request instead of the provider's answer.
    lie: Mutex<Option<swaps::Swap>>,
    /// Features the provider leaves out of what it says of itself.
    without: Mutex<Vec<&'static str>>,
    /// Requests to URLs that start so are lost.
    cut: Mutex<Option<String>>,
}

impl Desk {
    fn provider(&self) -> Arc<Provider<Link>> {
        self.provider.lock().unwrap().clone().unwrap()
    }

    fn fail(&self, path: &'static str, fault: Fault) {
        self.faults.lock().unwrap().push((path, fault));
    }

    async fn serve(&self, path: &str, body: Option<Vec<u8>>) -> Result<Response, String> {
        let fault = {
            let mut faults = self.faults.lock().unwrap();
            let found = faults.iter().position(|(p, _)| *p == path);
            found.map(|i| faults.remove(i).1)
        };
        if self.gone.load(Ordering::Relaxed) || matches!(fault, Some(Fault::Lost)) {
            return Err("connection refused".into());
        }
        let lie = body.as_ref().and(self.lie.lock().unwrap().take());
        let provider = self.provider();
        let answer = match (path, body) {
            (swaps::SWAPS_INFO, None) => {
                let mut info = provider.info().unwrap();
                let without = self.without.lock().unwrap().clone();
                info.features.retain(|f| !without.contains(&f.as_str()));
                Ok(serde_json::to_vec(&info).unwrap())
            }
            (swaps::RELEASE, Some(body)) => {
                let request: swaps::ReleaseRequest = serde_json::from_slice(&body).unwrap();
                (provider.release(&request).await).map(|r| serde_json::to_vec(&r).unwrap())
            }
            (swaps::SWAPS, Some(body)) => {
                let request: Request = serde_json::from_slice(&body).unwrap();
                match lie {
                    Some(lie) => Ok(serde_json::to_vec(&lie).unwrap()),
                    None => provider
                        .take(&request)
                        .await
                        .map(|swap| serde_json::to_vec(&swap).unwrap()),
                }
            }
            (path, None) => {
                let id = licash_api::lock_id(&path[swaps::SWAPS.len() + 1..]).unwrap();
                match provider.swap(&id).unwrap() {
                    Some(swap) => Ok(serde_json::to_vec(&swap).unwrap()),
                    None => Err(Problem::new(Code::UnknownLock, "no such swap")),
                }
            }
            _ => Err(Problem::invalid("no such route")),
        };
        if let Some(Fault::Dropped) = fault {
            return Err("connection reset".into());
        }
        Ok(match answer {
            Ok(body) => Response { status: 200, body },
            Err(problem) => Response {
                status: problem.code.status(),
                body: serde_json::to_vec(&problem).unwrap(),
            },
        })
    }
}

/// A client's way to the hubs and the provider.
#[derive(Clone)]
struct Client(Arc<Net>, Arc<Desk>);

impl Transport for Client {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (net, desk, url) = (self.0.clone(), self.1.clone(), url.to_owned());
        async move {
            let cut = desk.cut.lock().unwrap().clone();
            if cut.is_some_and(|cut| url.starts_with(&cut)) {
                return Err("connection refused".into());
            }
            match url.strip_prefix(PROVIDER) {
                Some(path) => desk.serve(path, body).await,
                None => net.serve(&url, body),
            }
        }
    }
}

struct Eco {
    net: Arc<Net>,
    desk: Arc<Desk>,
    dir: tempfile::TempDir,
    client: Wallet<Client>,
    config: Config,
    /// Hub B is the provider, taking at most this of A's notes.
    cap: Option<u64>,
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Eco {
    /// Hubs A and B at height 3, A's window the longer, a provider holding
    /// `stock` at B, and a client holding 100 at A.
    async fn new(stock: u64) -> Self {
        Self::with(stock, WINDOW_A, CONFIG).await
    }

    /// As [`Eco::new`], A's window `window_a`, the provider's terms
    /// `config`.
    async fn with(stock: u64, window_a: u32, config: Config) -> Self {
        Self::build(stock, window_a, config, None, true).await
    }

    /// Hubs A and B of window [`WINDOW`] at height 3, B the provider of the
    /// swaps into it, taking at most `cap` of A's notes and no hash
    /// `guard` says it holds, and a client holding 100 at A.
    async fn issuing(cap: u64, guard: Guard) -> Self {
        Self::build(0, WINDOW, CONFIG, Some((cap, guard)), true).await
    }

    async fn build(
        stock: u64,
        window_a: u32,
        config: Config,
        issuing: Option<(u64, Guard)>,
        points: bool,
    ) -> Self {
        let net = Net::new();
        let timing = licash_hub::Timing {
            window: window_a,
            ..net::TIMING
        };
        net.start_timed(A, FEE, timing);
        match issuing {
            Some(_) => net.start_timed(B, FEE, timing),
            None => net.start(B, FEE),
        }
        // Swaps of notes are of point locks only: a hub issuing its own
        // notes is swapped into by hash locks, as it was.
        if issuing.is_none() && points {
            net.open_point_locks(A);
            net.open_point_locks(B);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provider.sqlite");
        let wallet = Wallet::create(
            &path,
            &[0x50; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        for hub in [A, B] {
            wallet.add_hub(hub).await.unwrap();
        }
        let cap = issuing.as_ref().map(|&(cap, _)| cap);
        let turn = Arc::new(tokio::sync::Mutex::new(()));
        let provider = match issuing {
            Some((cap, guard)) => {
                let issuer = Issuer::new(net.hub(B), B)
                    .cap(A, cap)
                    .guard(turn.clone(), guard);
                Provider::create_issuing(wallet, config, issuer).unwrap()
            }
            None => {
                // In ten notes: a lock leaves its change pending until it
                // is settled.
                for _ in 0..10 {
                    wallet
                        .receive(&net.pay(B, &wallet.address(), stock / 10))
                        .unwrap();
                }
                Provider::create(wallet, config).unwrap()
            }
        };
        let desk = Arc::new(Desk::default());
        *desk.provider.lock().unwrap() = Some(Arc::new(provider));
        let client = Client(net.clone(), desk.clone());
        let client = Wallet::create(
            &dir.path().join("client.sqlite"),
            &[0xc1; 32],
            ChainProfile::Core30DefaultRegtest,
            client,
        )
        .unwrap();
        for hub in [A, B] {
            client.add_hub(hub).await.unwrap();
        }
        // In notes: a lock leaves its change pending until it is settled.
        for _ in 0..20 {
            client.receive(&net.pay(A, &client.address(), 5)).unwrap();
        }
        Self {
            net,
            desk,
            dir,
            client,
            config,
            cap,
            turn,
        }
    }

    fn provider(&self) -> Arc<Provider<Link>> {
        self.desk.provider()
    }

    /// Stop the provider and start it again on its files.
    fn restart(&self) {
        self.stop();
        let provider = self.reopen(self.cap).unwrap();
        *self.desk.provider.lock().unwrap() = Some(Arc::new(provider));
    }

    fn stop(&self) {
        let old = self.desk.provider.lock().unwrap().take().unwrap();
        assert_eq!(Arc::strong_count(&old), 1, "the provider is in use");
        drop(old);
    }

    /// The provider on its files, as hub B taking at most `cap` of A's
    /// notes if given.
    fn reopen(&self, cap: Option<u64>) -> Result<Provider<Link>, licash_swaps::Error> {
        let path = self.dir.path().join("provider.sqlite");
        let wallet = Wallet::open(&path, Link(self.net.clone())).unwrap();
        match cap {
            Some(cap) => {
                let issuer = Issuer::new(self.net.hub(B), B).cap(A, cap);
                Provider::open_issuing(wallet, self.config, issuer)
            }
            None => Provider::open(wallet, self.config),
        }
    }

    /// Mine `blocks` on both hubs' chains, as if they followed one.
    fn mine(&self, blocks: u32) {
        self.net.mine(A, blocks, None);
        self.net.mine(B, blocks, None);
    }

    fn kinds(&self) -> Vec<String> {
        let events = self.provider().events(0, 100).unwrap();
        events.into_iter().map(|e| e.kind).collect()
    }
}

/// What `wallet` holds available at the hub at `url`.
fn held<T: Transport>(wallet: &Wallet<T>, url: &str) -> Msat {
    let balance = wallet.balance().unwrap();
    balance
        .iter()
        .find(|b| b.hub == url)
        .map_or(Msat::ZERO, |b| b.available)
}

/// The swap's own fee, and the hubs' fee for a lock.
fn costs(amount: u64) -> (Msat, Msat) {
    (CONFIG.fee.due(Msat::sats(amount)), FEE.base)
}

impl Eco {
    fn address(&self, url: &str) -> licash::address::Address {
        self.net.hub(url).info().address
    }

    /// A swap of `amount` from A to B whose request never reached the
    /// provider: the client's lock is made.
    async fn pending(&self, amount: u64) -> licash_wallet::Swap {
        self.desk.fail(swaps::SWAPS, Fault::Lost);
        let e = self
            .client
            .swap(
                PROVIDER,
                A,
                B,
                Msat::sats(amount),
                SwapLimits::usual(Msat::sats(amount)),
            )
            .await
            .unwrap_err();
        assert!(matches!(e, Error::Pending { .. }), "{e}");
        let swap = self.client.swaps().unwrap().remove(0);
        assert_eq!(
            (&swap.state, swap.theirs.as_ref()),
            (&SwapState::Open, None)
        );
        swap
    }

    /// The scalar of the point the client locked `swap` under at A, and the
    /// tweak it asked the provider with.
    fn secrets(&self, swap: &licash_wallet::Swap) -> (ScalarBytes, ScalarBytes) {
        let file = rusqlite::Connection::open(self.dir.path().join("client.sqlite")).unwrap();
        let (t, d): (Vec<u8>, Vec<u8>) = file
            .query_row(
                "SELECT preimage, tweak FROM swaps WHERE hash = ?1",
                [hex::decode(&swap.hash).unwrap()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let bytes = |v: Vec<u8>| ScalarBytes(v.try_into().unwrap());
        (bytes(t), bytes(d))
    }

    /// The point the provider is to lock `swap` under at B: the client's
    /// scalar and its tweak, added.
    fn theirs_point(&self, swap: &licash_wallet::Swap) -> Point {
        let (t, d) = self.secrets(swap);
        let sum = t.to_scalar().unwrap() + d.to_scalar().unwrap();
        Point::from_projective(&generator_mul(&sum))
    }

    /// The provider answers `swap` locked by `lock`, whatever it is.
    async fn lie(&self, swap: &licash_wallet::Swap, lock: &str) -> licash_wallet::Swap {
        *self.desk.lie.lock().unwrap() = Some(swaps::Swap {
            id: Hex(hex::decode(swap.lock.as_ref().unwrap()).unwrap()),
            state: swaps::State::Locked,
            amount: swap.amount,
            lock: Some(Hex(hex::decode(lock).unwrap())),
            expiry: 14,
            reason: None,
        });
        self.client.follow_swap(&swap.hash).await.unwrap()
    }
}

fn lock_id(text: &str) -> ProposalId {
    licash_api::lock_id(text).unwrap()
}

#[tokio::test]
async fn a_swap_moves_notes_from_one_hub_to_another_for_the_providers_fee() {
    let eco = Eco::new(200).await;
    let (fee, lock_fee) = costs(20);
    let provider = eco.provider();
    let info = provider.info().unwrap();
    // What it holds at B less the lock fee on it, up to its most; nothing
    // at A.
    assert_eq!(info.hub(&eco.address(B)).unwrap().max, Msat::sats(150));
    assert_eq!(info.hub(&eco.address(A)).unwrap().max, Msat::sats(0));
    assert_eq!(info.address, provider.wallet().address());
    // By how much the client's lock outlives the provider's at each hub,
    // and at every hub, for a client that reads only that.
    let margin = |url| info.hub(&eco.address(url)).unwrap().margin;
    assert_eq!((margin(B), margin(A)), (Some(LEAD_B), Some(LEAD_A)));
    assert_eq!(info.margin, LEAD_A);
    // At each, the hub's keysets as its wallet keeps them, with the hub's
    // proof: those a client keeps of the hub too.
    for url in [A, B] {
        let address = eco.address(url);
        let pinned = info.hub(&address).unwrap().pinned.as_ref().unwrap();
        pinned
            .verify(&address, ChainProfile::Core30DefaultRegtest)
            .unwrap();
        let hubs = eco.client.hubs().unwrap();
        let (_, kept) = hubs.iter().find(|(_, i)| i.address == address).unwrap();
        let witness = eco.client.witness(kept, &info, PROVIDER).unwrap();
        assert_eq!(witness, licash_wallet::Witness::Confirmed);
    }

    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(
        (swap.amount, swap.fee, swap.from.as_str()),
        (Msat::sats(20), fee, A)
    );
    assert!(swap.lock.is_some() && swap.theirs.is_some());
    assert_eq!(held(&eco.client, B), Msat::sats(20));
    assert_eq!(provider.records(10).unwrap()[0].stage, Stage::Locked);

    // The provider follows its lock to the preimage, and claims with it.
    assert!(provider.step().await.unwrap().is_empty());
    let record = &provider.records(10).unwrap()[0];
    assert_eq!(
        (record.stage, record.amount, record.fee, record.paid),
        (Stage::Done, Msat::sats(20), fee, Msat::sats(20) + fee)
    );
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + fee);
    assert_eq!(
        held(provider.wallet(), B),
        Msat::sats(200) - Msat::sats(20) - lock_fee - FEE.base
    );
    // Its record, and what its lock paid hub B.
    let outcome = provider.outcome(&record.id).unwrap().unwrap();
    assert_eq!((&outcome.record, outcome.hub_fee), (record, Some(lock_fee)));
    assert_eq!(provider.outcome(&"00".repeat(32)).unwrap(), None);
    assert_eq!(provider.outcome("not hex").unwrap(), None);
    eco.client.resume().await.unwrap();
    assert_eq!(
        held(&eco.client, A),
        Msat::sats(100) - Msat::sats(20) - fee - lock_fee - FEE.base
    );

    assert_eq!(eco.kinds(), ["accepted", "done"]);
    let events = provider.events(0, 10).unwrap();
    assert!(matches!(
        events[1].notice(),
        Some(Notice::Done { amount, fee: f, .. }) if amount == Msat::sats(20) && f == fee
    ));
    let stats = provider.stats().unwrap();
    assert_eq!((stats.done, stats.earned, stats.open), (1, fee, 0));
    assert_eq!((stats.events, provider.last_event().unwrap()), (2, 2));
    assert_eq!(
        eco.client.follow_swap(&swap.hash).await.unwrap().state,
        SwapState::Done
    );
    let theirs = provider.swap(&lock_id(swap.lock.as_ref().unwrap()));
    assert_eq!(theirs.unwrap().unwrap().state, swaps::State::Done);
}

/// The one-time address the client asks its provider to pay for its swap
/// number `n`: the main address is not what a swap request carries.
fn one_time(n: u32) -> licash::address::Address {
    licash::address::Address::from_bytes(&one_time_address(0xc1, n)).unwrap()
}

/// What the provider is asked to pay is a one-time address, derived from
/// the seed, not the one the client reuses; the notes it pays are spent as
/// any.
#[tokio::test]
async fn a_swap_asks_its_provider_to_pay_a_one_time_address_whose_notes_are_spendable() {
    let eco = Eco::new(200).await;
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let file = rusqlite::Connection::open(eco.dir.path().join("provider.sqlite")).unwrap();
    let address: Vec<u8> = file
        .query_row("SELECT address FROM provider_swaps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(address, one_time_address(0xc1, 0));
    assert_ne!(address, eco.client.address().to_bytes().to_vec());
    assert_eq!(held(&eco.client, B), Msat::sats(20));
    let to = eco.provider().wallet().address();
    eco.client.send(B, &to, Msat::sats(15)).await.unwrap();
    assert!(held(&eco.client, B) <= Msat::sats(5));
}

#[tokio::test]
async fn a_swap_below_a_satoshi_moves_to_the_millisatoshi() {
    let eco = Eco::new(200).await;
    let amount = Msat::from_msat(20_500);
    // 1 sat and 1% of 20.5 sat.
    let fee = CONFIG.fee.due(amount);
    assert_eq!(fee, Msat::from_msat(1_205));
    let swap = eco
        .client
        .swap(PROVIDER, A, B, amount, SwapLimits::usual(amount))
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!((swap.amount, swap.fee), (amount, fee));
    assert_eq!(held(&eco.client, B), amount);
    let provider = eco.provider();
    assert!(provider.step().await.unwrap().is_empty());
    let record = &provider.records(10).unwrap()[0];
    assert_eq!(
        (record.stage, record.amount, record.fee, record.paid),
        (Stage::Done, amount, fee, amount + fee)
    );
    assert_eq!(held(provider.wallet(), A), amount + fee);
    assert_eq!(provider.stats().unwrap().earned, fee);
}

/// A client's way, counting the times it asks each hub what it says of
/// itself.
struct Counting(Client, Arc<Mutex<HashMap<String, u32>>>);

impl Transport for Counting {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        if let Some(hub) = url.strip_suffix(licash_api::INFO) {
            *self.1.lock().unwrap().entry(hub.to_owned()).or_default() += 1;
        }
        self.0.request(url, body)
    }
}

/// Each round trip of a swap is one more over Tor, a second or more: a hub
/// is asked what it says of itself where the swap needs its height, as the
/// swap is made and for each lock looked at there, not again for who it
/// is.
#[tokio::test]
async fn a_swap_asks_its_hubs_what_they_say_of_themselves_only_where_it_needs_their_height() {
    let eco = Eco::new(200).await;
    let path = eco.dir.path().join("client.sqlite");
    let asked = Arc::new(Mutex::new(HashMap::new()));
    let client = Client(eco.net.clone(), eco.desk.clone());
    let counting = Wallet::open(&path, Counting(client, asked.clone())).unwrap();
    let swap = counting
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let asked = asked.lock().unwrap().clone();
    // Each as the swap is made; A again for the wallet's lock looked at,
    // B for the provider's lock looked at and claimed.
    assert_eq!((asked.get(A), asked.get(B)), (Some(&2), Some(&3)));
}

/// A follower elsewhere (a second handle on the client's wallet, on
/// another thread) never sees a swap without its lock, which it would fail
/// as one whose lock was never made: the swap, its lock and its notes are
/// recorded at once.
#[tokio::test]
async fn a_concurrent_follower_never_fails_a_swap_being_made() {
    let eco = Eco::new(200).await;
    let path = eco.dir.path().join("client.sqlite");
    let follower = Wallet::open(&path, Client(eco.net.clone(), eco.desk.clone())).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopping = stop.clone();
    let following = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let mut rounds = 0;
            while !stopping.load(std::sync::atomic::Ordering::Relaxed) {
                follower.resume().await.unwrap();
                rounds += 1;
            }
            rounds
        })
    });
    // As many as its 50 sat at A pay.
    for _ in 0..2 {
        // Taken on by the follower at the same time, it may be pending.
        match eco
            .client
            .swap(
                PROVIDER,
                A,
                B,
                Msat::sats(20),
                SwapLimits::usual(Msat::sats(20)),
            )
            .await
        {
            Ok(swap) => assert!(!matches!(swap.state, SwapState::Failed(_)), "{swap:?}"),
            Err(Error::Pending { .. }) => {}
            Err(e) => panic!("{e}"),
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(following.join().unwrap() > 0);
    for swap in eco.client.swaps().unwrap() {
        assert!(!matches!(swap.state, SwapState::Failed(_)), "{swap:?}");
    }
}

#[tokio::test]
async fn a_client_locks_nothing_for_a_swap_the_provider_would_decline() {
    let eco = Eco::new(60).await;
    // Below its least, beyond what it holds at B, the other way, at one hub.
    for (from, to, amount) in [(A, B, 4), (A, B, 60), (B, A, 10), (A, A, 10)] {
        let e = eco
            .client
            .swap(
                PROVIDER,
                from,
                to,
                Msat::sats(amount),
                SwapLimits::usual(Msat::sats(amount)),
            )
            .await
            .unwrap_err();
        assert!(matches!(e, Error::Invalid(_)), "{e}");
    }
    assert!(matches!(
        eco.client
            .swap(
                PROVIDER,
                A,
                "http://c.test",
                Msat::sats(10),
                SwapLimits::usual(Msat::sats(10))
            )
            .await,
        Err(Error::UnknownHub(_))
    ));
    assert!(eco.client.swaps().unwrap().is_empty());
    assert_eq!(held(&eco.client, A), Msat::sats(100));
}

/// A swap whose lock, as the hub's fee on it signs it, costs more than was
/// quoted in all locks nothing: a hub raising its fee after the quote is
/// not paid it. Within the quote, it is swapped.
#[tokio::test]
async fn a_client_locks_nothing_for_a_swap_whose_lock_fee_passes_what_was_quoted_in_all() {
    let eco = Eco::new(60).await;
    let limits = SwapLimits::usual(Msat::sats(20));
    let (fee, _) = costs(20);
    // Quoted with the split of the client's change before the lock.
    let lock_fee = eco.client.lock_fee(A, Msat::sats(20) + fee).unwrap();
    assert_eq!(lock_fee, costs(20).1 + FEE.base);
    let all = fee + lock_fee;
    // Below the lock's fee alone: refused, the split not made either.
    let refused = (eco.client).swap_within(
        PROVIDER,
        A,
        B,
        Msat::sats(20),
        limits,
        Some(all - Msat::sats(2)),
    );
    match refused.await {
        Err(Error::FeeRose { agreed, asked, .. }) => {
            assert_eq!((agreed, asked), (all - Msat::sats(2), all - FEE.base))
        }
        other => panic!("{other:?}"),
    }
    assert!(eco.client.sends().unwrap().is_empty());
    let swaps = eco.client.swaps().unwrap();
    assert!(
        matches!(&swaps[..], [s] if matches!(s.state, SwapState::Failed(_))),
        "{swaps:?}"
    );
    assert!(eco.client.locks().unwrap().is_empty());
    assert_eq!(held(&eco.client, A), Msat::sats(100));
    assert!(eco.provider().records(10).unwrap().is_empty());

    // Between the lock's fee alone and the quote: locked, its change in the
    // lock, the split skipped as it would pass the ceiling.
    let swap =
        (eco.client).swap_within(PROVIDER, A, B, Msat::sats(20), limits, Some(all - FEE.base));
    let swap = swap.await.unwrap();
    assert_eq!(swap.fee, fee);
    assert!(eco.client.sends().unwrap().is_empty());
    let locked = |swap: &licash_wallet::Swap| {
        let locks = eco.client.locks().unwrap();
        locks
            .into_iter()
            .find(|l| Some(&l.id) == swap.lock.as_ref())
    };
    assert_eq!(locked(&swap).unwrap().fee, costs(20).1);

    // Within the quote: the change split off first.
    let swap = (eco.client).swap_within(PROVIDER, A, B, Msat::sats(20), limits, Some(all));
    let swap = swap.await.unwrap();
    assert_eq!(swap.fee, fee);
    assert_eq!(eco.client.sends().unwrap().len(), 1);
    assert_eq!(locked(&swap).unwrap().fee, costs(20).1);
}

#[tokio::test]
async fn a_client_locks_nothing_for_a_swap_costing_more_than_it_allows() {
    let eco = Eco::new(60).await;
    let (fee, _) = costs(20);
    let cheaper = SwapLimits {
        fee: fee - Msat::sats(1),
        margin: LEAD_B,
        spare: None,
    };
    let sooner = SwapLimits {
        fee,
        margin: LEAD_B - 1,
        spare: None,
    };
    for (limits, says) in [(cheaper, "more than"), (sooner, "locked")] {
        let e = eco
            .client
            .swap(PROVIDER, A, B, Msat::sats(20), limits)
            .await;
        match e {
            Err(Error::Invalid(why) | Error::FeeRose { reason: why, .. }) => {
                assert!(why.contains(says), "{why}")
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(eco.client.swaps().unwrap().is_empty());
    assert_eq!(held(&eco.client, A), Msat::sats(100));
    assert!(eco.provider().records(10).unwrap().is_empty());

    // At its limits exactly: swapped.
    let exact = SwapLimits {
        fee,
        margin: LEAD_B,
        spare: None,
    };
    let swap = eco
        .client
        .swap(PROVIDER, A, B, Msat::sats(20), exact)
        .await
        .unwrap();
    assert_eq!((swap.state, swap.fee), (SwapState::Done, fee));
}

#[tokio::test]
async fn a_client_asks_what_a_swap_costs_and_what_it_would_refuse() {
    let eco = Eco::new(60).await;
    let quote =
        |from, to, amount, limits| eco.client.swap_quote(PROVIDER, from, to, amount, limits);
    let (fee, lock_fee) = costs(20);
    let quoted = quote(A, B, Msat::sats(20), SwapLimits::usual(Msat::sats(20)))
        .await
        .unwrap();
    assert_eq!((quoted.amount, quoted.fee), (Msat::sats(20), fee));
    // A's fee on the lock that swap makes, of what the client holds now,
    // and on the split of its change before it.
    assert_eq!(
        eco.client.lock_fee(A, Msat::sats(20) + fee).unwrap(),
        lock_fee + FEE.base
    );
    // Its margin at B, the hub swapped to.
    assert_eq!(
        (quoted.info.min, quoted.margin, quoted.info.margin),
        (CONFIG.min, LEAD_B, LEAD_A)
    );
    assert!(quoted.info.hub(&eco.address(B)).is_some());
    // Below its least: its least.
    let least = quote(A, B, Msat::sats(1), SwapLimits::usual(Msat::sats(1)))
        .await
        .unwrap();
    assert_eq!(
        (least.amount, least.fee),
        (CONFIG.min, CONFIG.fee.due(CONFIG.min))
    );

    // What a swap refuses: beyond what it holds at B, the other way, at
    // one hub, nothing, and more than allowed.
    let cheaper = SwapLimits {
        fee: fee - Msat::sats(1),
        margin: LEAD_B,
        spare: None,
    };
    let sooner = SwapLimits {
        fee,
        margin: LEAD_B - 1,
        spare: None,
    };
    let usual = SwapLimits::usual(Msat::sats(10));
    for (from, to, amount, limits) in [
        (A, B, 60, usual),
        (B, A, 10, usual),
        (A, A, 10, usual),
        (A, B, 0, usual),
        (A, B, 20, cheaper),
        (A, B, 20, sooner),
    ] {
        let e = quote(from, to, Msat::sats(amount), limits)
            .await
            .unwrap_err();
        assert!(
            matches!(e, Error::Invalid(_) | Error::FeeRose { .. }),
            "{e}"
        );
    }
    let unknown = quote(A, "http://c.test", Msat::sats(10), usual).await;
    assert!(matches!(unknown, Err(Error::UnknownHub(_))), "{unknown:?}");
    // Asking locked and recorded nothing.
    assert!(eco.client.swaps().unwrap().is_empty());
    assert_eq!(held(&eco.client, A), Msat::sats(100));
    assert!(eco.provider().records(10).unwrap().is_empty());
}

#[tokio::test]
async fn the_provider_declines_locks_that_do_not_pay_it_or_leave_it_no_room() {
    let eco = Eco::new(30).await;
    let provider = eco.provider();
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    for _ in 0..2 {
        eco.client.receive(&eco.net.pay(A, &me, 64)).unwrap();
    }
    let to = provider.wallet().address();
    let (fee, _) = costs(20);

    let point = point_of(1);
    let short = eco
        .client
        .lock_point(A, &to, Msat::sats(20), &point, Some(20));
    let short = lock_id(&short.await.unwrap().id);
    let declined = provider
        .take(&Request::new(&a, &short, &b, &me, Msat::sats(20)).tweaked(&scalar(2)))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("pays 20"), "{declined:?}");
    for (from, to, payee, amount, code) in [
        (a, b, me, 4, Code::Declined),
        (a, b, me, 151, Code::Declined),
        (a, me, me, 20, Code::Declined),
        (a, a, me, 20, Code::Declined),
        (a, b, b, 20, Code::Invalid),
    ] {
        let request =
            Request::new(&from, &short, &to, &payee, Msat::sats(amount)).tweaked(&scalar(2));
        assert_eq!(provider.take(&request).await.unwrap_err().code, code);
    }

    // Expiring at 38: the provider's lock would expire at 6, within 6 blocks.
    let point = point_of(2);
    let soon = eco
        .client
        .lock_point(A, &to, Msat::sats(20) + fee, &point, Some(LEAD_B + 6));
    let soon = lock_id(&soon.await.unwrap().id);
    let request = Request::new(&a, &soon, &b, &me, Msat::sats(20)).tweaked(&scalar(2));
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("too soon"), "{declined:?}");
    // Refunded once expired at depth.
    eco.mine(LEAD_B + 4);
    eco.client.resume().await.unwrap();
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("settled"), "{declined:?}");

    // More than it holds at B.
    let point = point_of(3);
    let big = eco
        .client
        .lock_point(A, &to, Msat::sats(40) + costs(40).0, &point, None);
    let big = lock_id(&big.await.unwrap().id);
    let declined = provider
        .take(&Request::new(&a, &big, &b, &me, Msat::sats(40)).tweaked(&scalar(2)))
        .await
        .unwrap_err();
    assert!(declined.message.contains("too little"), "{declined:?}");

    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.kinds().is_empty());
    assert_eq!(held(provider.wallet(), B), Msat::sats(30));
}

#[tokio::test]
async fn a_swap_asked_again_answers_where_it_stands_and_a_hash_serves_once() {
    let eco = Eco::new(200).await;
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    let provider = eco.provider();
    let (a, b, me) = (eco.address(A), eco.address(B), one_time(0));
    let id = lock_id(swap.lock.as_ref().unwrap());
    let (t, d) = eco.secrets(&swap);
    let request = Request::new(&a, &id, &b, &me, Msat::sats(20)).tweaked(&d);
    let again = provider.take(&request).await.unwrap();
    assert_eq!(
        (again.state, again.amount),
        (swaps::State::Locked, Msat::sats(20))
    );
    assert_eq!(
        hex::encode(&again.lock.unwrap().0),
        swap.theirs.clone().unwrap()
    );
    let other = Request {
        amount: Msat::sats(21),
        ..request.clone()
    };
    let declined = provider.take(&other).await.unwrap_err();
    assert!(declined.message.contains("another swap"), "{declined:?}");

    // Another lock under the point the client revealed.
    let to = provider.wallet().address();
    let point = Point::from_projective(&generator_mul(&t.to_scalar().unwrap()));
    let reuse = eco.client.lock_point(A, &to, Msat::sats(30), &point, None);
    let reuse = lock_id(&reuse.await.unwrap().id);
    let declined = provider
        .take(&Request::new(&a, &reuse, &b, &me, Msat::sats(20)).tweaked(&d))
        .await
        .unwrap_err();
    assert!(declined.message.contains("hash"), "{declined:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_client_whose_provider_never_locks_is_refunded_once_its_lock_expired() {
    let eco = Eco::new(200).await;
    let swap = eco.pending(20).await;
    eco.desk.gone.store(true, Ordering::Relaxed);
    let resumed = eco.client.resume().await.unwrap();
    assert_eq!(resumed.pending.len(), 1, "{resumed:?}");
    eco.mine(EXPIRY_A - 2);
    let resumed = eco.client.resume().await.unwrap();
    assert!(
        matches!(&resumed.swaps[0].state, SwapState::Failed(why) if why.contains("never locked")),
        "{resumed:?}"
    );
    assert_eq!(resumed.swaps[0].hash, swap.hash);
    assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
    assert!(eco.provider().records(10).unwrap().is_empty());
}

#[tokio::test]
async fn a_swap_its_provider_could_not_lock_fails_and_the_client_is_refunded() {
    let eco = Eco::new(200).await;
    let swap = eco.pending(20).await;
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let failed = eco.client.follow_swap(&swap.hash).await.unwrap();
    assert!(
        matches!(&failed.state, SwapState::Failed(why) if why.contains("not locked")),
        "{failed:?}"
    );
    let provider = eco.provider();
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Failed);
    assert_eq!(eco.kinds(), ["accepted", "failed"]);
    assert_eq!(held(provider.wallet(), B), Msat::sats(200) - FEE.base);
    assert!(provider.step().await.unwrap().is_empty());
    eco.mine(EXPIRY_A - 2);
    eco.client.resume().await.unwrap();
    assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
    assert_eq!(provider.stats().unwrap().failed, 1);
}

#[tokio::test]
async fn a_lock_its_client_never_claims_returns_to_the_provider() {
    let eco = Eco::new(200).await;
    // The client's claim is lost, and the client gone.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let e = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Pending { .. }), "{e}");
    let swap = eco.client.swaps().unwrap().remove(0);
    assert!(swap.theirs.is_some());
    let provider = eco.provider();
    // Its lock expires at B's latest, 20, before the client's.
    assert_eq!(provider.records(1).unwrap()[0].expiry, EXPIRY_B);
    eco.mine(EXPIRY_B - 3);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);
    eco.mine(1);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Refunded);
    assert_eq!(
        held(provider.wallet(), B),
        Msat::sats(200) - FEE.base - FEE.base
    );
    assert_eq!(eco.kinds(), ["accepted", "refunded"]);
    // Its lock's refund fee at B, all it cost.
    let id = &provider.records(1).unwrap()[0].id;
    let outcome = provider.outcome(id).unwrap().unwrap();
    assert_eq!(outcome.hub_fee, Some(FEE.base));

    // Back, the client cannot claim the provider's lock any more, and is
    // refunded its own once expired.
    eco.mine(EXPIRY_A);
    let resumed = eco.client.resume().await.unwrap();
    assert!(
        matches!(&resumed.swaps[0].state, SwapState::Failed(why) if why.contains("refunded")),
        "{resumed:?}"
    );
    assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
    assert_eq!(held(&eco.client, B), Msat::sats(0));
}

/// What the client's lock `id` at A stands as, for the client.
fn lock_state(eco: &Eco, id: &str) -> licash_wallet::LockState {
    eco.client.lock_record(&lock_id(id)).unwrap().state
}

#[tokio::test]
async fn a_lock_the_provider_never_took_is_released_and_its_client_refunded_at_once() {
    let eco = Eco::new(200).await;
    let provider = eco.provider();
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let features = provider.info().unwrap().features;
    assert!(features.iter().any(|f| f == swaps::FEATURE_RELEASE));
    let before = held(&eco.client, A);
    let lock = eco
        .client
        .lock(
            A,
            &to,
            Msat::sats(20) + costs(20).0,
            lock_hash(&[7; 32]),
            None,
        )
        .await
        .unwrap();
    assert_eq!(lock_state(&eco, &lock.id), licash_wallet::LockState::Locked);
    let id = lock_id(&lock.id);

    let released = provider.release(&swaps::ReleaseRequest::new(&a, &id)).await;
    let released = released.unwrap();
    let again = provider.release(&swaps::ReleaseRequest::new(&a, &id)).await;
    assert_eq!(again.unwrap(), released);
    let refunded = eco
        .client
        .refund_released(&lock.id, vec![released.decode().unwrap()])
        .await
        .unwrap();
    assert_eq!(refunded.state, licash_wallet::LockState::Refunded);
    assert_eq!(held(&eco.client, A), before - FEE.base - FEE.base);

    // A released lock is never taken afterward, nor any payment of it.
    let request = Request::new(&a, &id, &b, &me, Msat::sats(20));
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("released"), "{declined:?}");
    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.kinds().is_empty());
    assert_eq!(held(provider.wallet(), B), Msat::sats(200));
}

#[tokio::test]
async fn a_lock_at_a_hub_the_provider_does_not_swap_at_or_does_not_know_is_not_released() {
    let eco = Eco::new(200).await;
    let provider = eco.provider();
    let id = ProposalId::from_bytes([9; 32]);
    let other = one_time(1);
    let declined = provider
        .release(&swaps::ReleaseRequest::new(&other, &id))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    let unknown = provider
        .release(&swaps::ReleaseRequest::new(&eco.address(A), &id))
        .await
        .unwrap_err();
    assert_ne!(unknown.code, Code::Invalid);
    assert!(provider
        .wallet()
        .gave_up(&hex::encode(id.as_bytes()))
        .is_ok_and(|g| !g));
}

#[tokio::test]
async fn a_swap_its_provider_gave_up_before_locking_is_released() {
    let eco = Eco::new(200).await;
    let swap = eco.pending(20).await;
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let failed = eco.client.follow_swap(&swap.hash).await.unwrap();
    assert!(matches!(&failed.state, SwapState::Failed(_)), "{failed:?}");
    let provider = eco.provider();
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Failed);
    let lock = swap.lock.clone().unwrap();
    let a = eco.address(A);
    let request = swaps::ReleaseRequest::new(&a, &lock_id(&lock));
    let released = provider.release(&request).await.unwrap();
    eco.client
        .refund_released(&lock, vec![released.decode().unwrap()])
        .await
        .unwrap();
    assert_eq!(lock_state(&eco, &lock), licash_wallet::LockState::Refunded);
    assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
    // Taken again, it answers where it stands: failed, as before.
    assert_eq!(provider.records(10).unwrap()[0].stage, Stage::Failed);
}

#[tokio::test]
async fn a_swap_the_provider_locked_or_paid_is_not_released() {
    let eco = Eco::new(200).await;
    let provider = eco.provider();
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    let request =
        swaps::ReleaseRequest::new(&eco.address(A), &lock_id(swap.lock.as_ref().unwrap()));
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);
    let declined = provider.release(&request).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    let declined = provider.release(&request).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    let gave_up = provider
        .wallet()
        .gave_up(swap.lock.as_ref().unwrap())
        .unwrap();
    assert!(!gave_up);
}

#[tokio::test]
async fn a_release_and_a_take_of_one_lock_at_once_leave_one_of_them_refused() {
    let eco = Eco::new(200).await;
    let provider = eco.provider();
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let lock = eco
        .client
        .lock(
            A,
            &to,
            Msat::sats(20) + costs(20).0,
            lock_hash(&[8; 32]),
            None,
        )
        .await
        .unwrap();
    let id = lock_id(&lock.id);
    let request = Request::new(&a, &id, &b, &me, Msat::sats(20));
    let release = swaps::ReleaseRequest::new(&a, &id);
    let (taken, released) = tokio::join!(provider.take(&request), provider.release(&release));
    assert!(
        !(taken.is_ok() && released.is_ok()),
        "{taken:?} {released:?}"
    );
    let rows = provider.records(10).unwrap();
    match (taken, released) {
        (Ok(_), Err(problem)) => {
            assert!(matches!(problem.code, Code::Declined | Code::Unavailable));
            assert_eq!(rows.len(), 1);
        }
        (Err(problem), Ok(_)) => {
            assert!(matches!(problem.code, Code::Declined | Code::Unavailable));
            assert!(rows.is_empty());
            assert!(provider.wallet().gave_up(&lock.id).unwrap());
        }
        (taken, released) => panic!("{taken:?} {released:?}"),
    }
}

#[tokio::test]
async fn a_lock_its_hub_holds_is_followed_on_though_a_later_step_is_refused() {
    let eco = Eco::new(200).await;
    // The client's claim is lost: the provider's lock stands at B.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let e = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Pending { .. }), "{e}");
    let provider = eco.provider();
    let record = provider.records(1).unwrap().remove(0);
    assert_eq!(record.stage, Stage::Locked);
    // B refuses to say where the lock stands, to the wallet resuming its
    // payments then to the swap followed: no reason to give the swap up,
    // whose lock its client may still claim.
    let lock = lock_id(&record.lock.unwrap());
    let path: &'static str = licash_api::lock_state(&lock).leak();
    for _ in 0..2 {
        eco.net.fail(path, Fault::Refused(Code::UnknownLock));
    }
    let pending = provider.step().await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);
    assert_eq!(eco.kinds(), ["accepted"]);
    // The client claims after all, and the provider claims its lock.
    let resumed = eco.client.resume().await.unwrap();
    assert_eq!(resumed.swaps[0].state, SwapState::Done, "{resumed:?}");
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + costs(20).0);
}

#[tokio::test]
async fn a_provider_restarted_takes_its_swaps_on() {
    let eco = Eco::new(200).await;
    let swap = eco.pending(20).await;
    // The provider's lock is recorded, but never reaches its hub.
    eco.net.fail(licash_api::LOCK, Fault::Lost);
    let e = eco.client.follow_swap(&swap.hash).await.unwrap_err();
    assert!(
        matches!(&e, Error::Pending { reason, .. } if reason.contains("locking")),
        "{e}"
    );
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Accepted);
    assert!(eco.provider().records(1).unwrap()[0].lock.is_some());

    eco.restart();
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Locked);
    let done = eco.client.follow_swap(&swap.hash).await.unwrap();
    assert_eq!(done.state, SwapState::Done);
    assert_eq!(held(&eco.client, B), Msat::sats(20));

    // Stopped before it saw the preimage: it claims once started again.
    eco.restart();
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(
        held(eco.provider().wallet(), A),
        Msat::sats(20) + costs(20).0
    );
    assert_eq!(eco.kinds(), ["accepted", "done"]);
}

#[tokio::test]
async fn a_provider_that_claims_too_late_loses_the_swap() {
    let eco = Eco::new(200).await;
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    // Asleep until the client's lock expired.
    eco.mine(EXPIRY_A - 2);
    let provider = eco.provider();
    assert!(provider.step().await.unwrap().is_empty());
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(record.stage, Stage::Lost);
    assert!(
        record.reason.as_ref().unwrap().contains("expired"),
        "{record:?}"
    );
    assert_eq!(eco.kinds(), ["accepted", "lost"]);
    let stats = provider.stats().unwrap();
    assert_eq!(
        (stats.lost, stats.lost_amount, stats.earned),
        (1, Msat::sats(20), Msat::sats(0))
    );
    // Its lock at B paid, and its fee with it.
    let outcome = provider.outcome(&record.id).unwrap().unwrap();
    assert_eq!(outcome.hub_fee, Some(costs(20).1));
    // The client keeps both.
    eco.client.resume().await.unwrap();
    assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
    assert_eq!(held(&eco.client, B), Msat::sats(20));
}

#[tokio::test]
async fn a_provider_claims_the_clients_lock_in_its_last_blocks_the_preimage_out_already() {
    let eco = Eco::new(200).await;
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    // Asleep until the client's lock is within 3 blocks of its expiry:
    // B published the preimage paying the provider's lock, so claiming
    // reveals it to no one new.
    eco.mine(EXPIRY_A - 6);
    let provider = eco.provider();
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + costs(20).0);
    assert_eq!(eco.kinds(), ["accepted", "done"]);
}

#[tokio::test]
async fn a_client_reveals_nothing_for_a_lock_that_does_not_pay_it_the_swap() {
    for lie in 0..5 {
        let eco = Eco::new(200).await;
        let provider = eco.provider();
        let payer = provider.wallet();
        let me = one_time(0);
        let swap = eco.pending(20).await;
        let to = eco.theirs_point(&swap);
        let (lock, why) = match lie {
            0 => (
                payer
                    .lock_point(B, &me, Msat::sats(19), &to, Some(EXPIRY_B))
                    .await,
                "pays 19 sat of 20 sat",
            ),
            1 => (
                payer
                    .lock_point(B, &me, Msat::sats(20), &point_of(9), Some(EXPIRY_B))
                    .await,
                "another point",
            ),
            2 => (
                payer
                    .lock_point(B, &payer.address(), Msat::sats(20), &to, Some(EXPIRY_B))
                    .await,
                "nothing",
            ),
            // The swap, but expiring too soon to claim: a provider's lock is
            // claimed only with the blocks left that protection needs.
            3 => {
                let height = eco.net.view(B).height();
                let lock = payer
                    .lock_point(B, &me, Msat::sats(20), &to, Some(height + 2))
                    .await;
                (lock, "too soon to claim")
            }
            _ => (Err(Error::PaysNothing), "does not hold"),
        };
        let lock = lock.map_or("00".repeat(32), |l| l.id);
        let lied = eco.lie(&swap, &lock).await;
        assert!(
            matches!(&lied.state, SwapState::Failed(reason) if reason.contains(why)),
            "{lied:?}"
        );
        // Only a lock that pays the swap is taken as the provider's, once
        // it is claimed.
        assert_eq!(lied.theirs, None);

        // No preimage was revealed: every lock is refunded once expired.
        assert!(payer
            .locks()
            .unwrap()
            .iter()
            .all(|l| l.state == licash_wallet::LockState::Locked));
        eco.mine(EXPIRY_A - 2);
        eco.client.resume().await.unwrap();
        assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
    }
}

/// A provider's lock its hub says is far from expiry, while the hub of the
/// client's lock is past it: its preimage is not revealed, the chain being
/// where the higher of the two says. Every lock is refunded once expired.
#[tokio::test]
async fn a_client_reveals_nothing_for_a_lock_its_hub_says_is_not_expired_yet() {
    let eco = Eco::new(200).await;
    let provider = eco.provider();
    let payer = provider.wallet();
    let swap = eco.pending(20).await;
    let height = eco.net.view(B).height();
    let me = one_time(0);
    let to = eco.theirs_point(&swap);
    let lock = payer.lock_point(B, &me, Msat::sats(20), &to, Some(height + 17));
    let lock = lock.await.unwrap();
    // A is 17 blocks on, B behind it: 3 blocks are left as A sees it.
    eco.net.mine(A, 17, None);
    let lied = eco.lie(&swap, &lock.id).await;
    assert!(
        matches!(&lied.state, SwapState::Failed(why) if why.contains("too late to claim")),
        "{lied:?}"
    );
    assert!(payer
        .locks()
        .unwrap()
        .iter()
        .all(|l| l.state == licash_wallet::LockState::Locked));
    eco.mine(EXPIRY_A - 2);
    eco.client.resume().await.unwrap();
    assert_eq!(held(&eco.client, A), Msat::sats(100) - FEE.base - FEE.base);
}

#[tokio::test]
async fn the_operator_is_alerted_once_of_each_hub_the_provider_cannot_swap_to() {
    let eco = Eco::new(30).await;
    let provider = eco.provider();
    // Nothing at A, 30 at B: swaps to A stop.
    assert_eq!(provider.check_stock().unwrap(), [A]);
    assert_eq!(provider.check_stock().unwrap(), Vec::<String>::new());
    let events = provider.events(0, 10).unwrap();
    assert!(matches!(
        events[0].notice(),
        Some(Notice::Alert { message }) if message.contains(A) && message.contains("least")
    ));

    // Paid at A, it swaps to A again; it holds too little at B now.
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(25),
            SwapLimits::usual(Msat::sats(25)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.check_stock().unwrap(), [B]);
    assert_eq!(provider.check_stock().unwrap(), Vec::<String>::new());
    assert_eq!(eco.kinds(), ["alert", "accepted", "done", "alert"]);

    // Told again once started again.
    drop(provider);
    eco.restart();
    assert_eq!(eco.provider().check_stock().unwrap(), [B]);
}

/// A provider whose own settings take more than a usual wallet spares it
/// beyond a hub's terms is refused by such wallets: its operator is told,
/// once per hub, until it fits again.
#[tokio::test]
async fn the_operator_is_alerted_once_of_each_hub_usual_wallets_refuse_its_lead_at() {
    // Its own part of the lead, 4 + 1 + 6 + 1, fits.
    let eco = Eco::new(60).await;
    assert!(eco.provider().check_leads().unwrap().is_empty());
    eco.stop();

    // 61 more blocks to confirm a refund request: 73 of its own, one more
    // than a usual wallet spares at any hub.
    let slow = Config {
        confirm: CONFIG.confirm + 61,
        ..CONFIG
    };
    let eco = Eco::with(60, WINDOW_A, slow).await;
    let provider = eco.provider();
    let mut alerted = provider.check_leads().unwrap();
    alerted.sort();
    assert_eq!(alerted, [A, B]);
    assert!(provider.check_leads().unwrap().is_empty());
    let alerts = provider.events(0, 10).unwrap();
    assert!(alerts.iter().any(|e| matches!(
        e.notice(),
        Some(Notice::Alert { message }) if message.contains(B) && message.contains("refuse")
    )));
    let quoted = (eco.client).swap_quote(
        PROVIDER,
        A,
        B,
        Msat::sats(20),
        SwapLimits::usual(Msat::sats(20)),
    );
    assert!(matches!(quoted.await, Err(Error::Invalid(why)) if why.contains("locked")));
}

#[tokio::test]
async fn no_swap_is_made_to_a_hub_whose_window_the_lock_paying_the_provider_cannot_outlast() {
    // A's window no longer than B's: no lock at A outlives the provider's
    // at B by B's window and more.
    let eco = Eco::with(200, net::TIMING.window, CONFIG).await;
    let provider = eco.provider();
    let info = provider.info().unwrap();
    let at_b = info.hub(&eco.address(B)).unwrap();
    assert_eq!((at_b.max, at_b.margin), (Msat::sats(150), Some(LEAD_B)));
    let quoted = eco
        .client
        .swap_quote(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await;
    let swapped = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await;
    for e in [quoted.unwrap_err(), swapped.unwrap_err()] {
        assert!(
            matches!(&e, Error::Invalid(why) if why.contains("admits none expiring after 20")),
            "{e}"
        );
    }
    assert!(eco.client.swaps().unwrap().is_empty());
    assert_eq!(held(&eco.client, A), Msat::sats(100));

    // A client that locks anyway, as late as A admits, is declined.
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let point = point_of(4);
    let lock = eco
        .client
        .lock_point(A, &to, Msat::sats(20) + costs(20).0, &point, None);
    let lock = lock_id(&lock.await.unwrap().id);
    let declined = provider
        .take(&Request::new(&a, &lock, &b, &me, Msat::sats(20)).tweaked(&scalar(2)))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("too soon"), "{declined:?}");
    assert!(provider.records(10).unwrap().is_empty());
}

#[tokio::test]
async fn a_provider_trusting_a_hub_swaps_into_it_from_a_hub_too_short_for_the_forced_lead() {
    // A's window the longer, but too short for the lead B's window takes.
    let eco = Eco::with(200, WINDOW, CONFIG).await;
    let quoted = (eco.client).swap_quote(
        PROVIDER,
        A,
        B,
        Msat::sats(20),
        SwapLimits::usual(Msat::sats(20)),
    );
    assert!(matches!(quoted.await, Err(Error::Invalid(why)) if why.contains("admits none")));
    eco.stop();
    let trusting = eco.reopen(None).unwrap().trust_hub(B, 0);
    *eco.desk.provider.lock().unwrap() = Some(Arc::new(trusting));
    let provider = eco.provider();
    // At B its lock expires as early as an issuer's: B keeps no preimage
    // from it, its operator says. A, not trusted, keeps the forced lead.
    assert_eq!(provider.trust(B).unwrap(), Some(0));
    assert_eq!(provider.trust(A).unwrap(), None);
    let info = provider.info().unwrap();
    let margin = |url| info.hub(&eco.address(url)).unwrap().margin;
    let lead_a = 1 + 2 + CONFIG.confirm + WINDOW + 1 + CONFIG.margin + 1 + 2;
    assert_eq!((margin(B), margin(A)), (Some(OWN_LEAD), Some(lead_a)));

    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(held(&eco.client, B), Msat::sats(20));
    let record = provider.records(1).unwrap().remove(0);
    assert_eq!(
        record.expiry,
        eco.expiry(A, swap.lock.as_ref().unwrap()) - OWN_LEAD
    );
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);

    // Trusted no more: the swap recorded keeps its expiry, and no new one
    // fits between these hubs.
    drop(provider);
    eco.restart();
    let info = eco.provider().info().unwrap();
    assert_eq!(info.hub(&eco.address(B)).unwrap().margin, Some(LEAD_B));
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
    let quoted = (eco.client).swap_quote(
        PROVIDER,
        A,
        B,
        Msat::sats(20),
        SwapLimits::usual(Msat::sats(20)),
    );
    assert!(matches!(quoted.await, Err(Error::Invalid(why)) if why.contains("admits none")));
}

#[tokio::test]
async fn a_short_confirm_still_gets_the_operator_its_blocks_after_the_alert() {
    // A refund request that confirms within 1 block of the alert: the hub's
    // depth and reaction (1 and 2) come before that, so they lengthen the
    // lead and the operator keeps its block, not the swap refused.
    let config = Config {
        confirm: 1,
        ..CONFIG
    };
    let eco = Eco::with(200, WINDOW_A, config).await;
    let provider = eco.provider();
    let info = provider.info().unwrap();
    let lead_b = 1 + 2 + 1 + 20 + 1 + CONFIG.margin + 1 + 2;
    let at_b = info.hub(&eco.address(B)).unwrap();
    assert_eq!(at_b.margin, Some(lead_b));
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let record = provider.records(1).unwrap().remove(0);
    assert!(record.expiry <= eco.expiry(A, swap.lock.as_ref().unwrap()) - lead_b);
}

#[tokio::test]
async fn the_operator_is_alerted_once_of_a_hub_that_neither_pays_nor_refunds_its_lock() {
    let eco = Eco::new(200).await;
    // The client's claim is lost, and the client gone.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let e = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Pending { .. }), "{e}");
    let provider = eco.provider();
    // The refund of the provider's lock, which its wallet and the swap ask
    // for at each step, is not given.
    let withhold = |fault| {
        for _ in 0..2 {
            eco.net.fail(licash_api::REFUND, fault);
        }
    };
    // Its lock expires at 20, owed back at 21, refunded at 23 if B answers,
    // which B is given 2 blocks to do before the alert at 25.
    eco.mine(EXPIRY_B);
    withhold(Fault::Refused(Code::Unexpired));
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(eco.kinds(), ["accepted"]);
    eco.mine(1);
    withhold(Fault::Lost);
    provider.step().await.unwrap();
    assert_eq!(eco.kinds(), ["accepted"]);
    eco.mine(1);
    withhold(Fault::Lost);
    assert_eq!(provider.step().await.unwrap().len(), 1);
    assert_eq!(eco.kinds(), ["accepted", "alert"]);
    withhold(Fault::Refused(Code::Unexpired));
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(eco.kinds(), ["accepted", "alert"]);
    let events = provider.events(0, 10).unwrap();
    let Some(Notice::Alert { message }) = events[1].notice() else {
        panic!("{events:?}");
    };
    // The refund request is owed after 20 + 1 and due 4 blocks after the
    // alert at 20 + 1 + 2 + 2, by 29; the client's lock expires at 64.
    for says in [
        B,
        "expired at 20",
        "after height 21",
        "by height 29",
        A,
        "expires at 64",
    ] {
        assert!(message.contains(says), "{message}");
    }
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);

    // Told again once started again, until B refunds.
    drop(provider);
    eco.restart();
    withhold(Fault::Refused(Code::Unexpired));
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Refunded);
    assert_eq!(eco.kinds(), ["accepted", "alert", "alert", "refunded"]);
}

impl Eco {
    /// Hub B's own lock under the hash of the swap `id`, made as the
    /// provider makes it from the ephemeral secret it recorded, or from
    /// another: as if B stopped once it locked, before the provider
    /// recorded the lock.
    fn lock_own(&self, id: &str, recorded: bool) {
        use licash::{address::Ephemeral, crypto::ScalarBytes, spend::TimedTerms};
        let c = rusqlite::Connection::open(self.dir.path().join("provider.sqlite")).unwrap();
        let (address, amount, hash, expiry, secret) = c
            .query_row(
                "SELECT s.address, s.amount, s.hash, s.expiry_height, i.ephemeral
                 FROM provider_swaps s JOIN provider_issues i ON i.id = s.id WHERE s.id = ?1",
                [hex::decode(id).unwrap()],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, [u8; 32]>(2)?,
                        r.get::<_, u32>(3)?,
                        r.get::<_, [u8; 32]>(4)?,
                    ))
                },
            )
            .unwrap();
        let secret = if recorded { secret } else { [7; 32] };
        let ephemeral = Ephemeral::from_scalar(ScalarBytes(secret).to_scalar().unwrap()).unwrap();
        let address = licash::address::Address::from_bytes(&address).unwrap();
        let hub = self.net.hub(B);
        let keyset = hub.info().keysets.remove(0);
        let derivation = ephemeral
            .derive(&address, Msat::from_msat(amount), Branch::Pay, 0)
            .unwrap();
        let output = FundedOutput::from_opening(&keyset, derivation.opening()).unwrap();
        let proof = public_prove(
            keyset.value(),
            &own_lock_context(&hash),
            0,
            derivation.opening(),
        );
        let pay = vec![(output, derivation.masked_amount(), proof)];
        let checkpoint = hub.checkpoint().unwrap();
        let terms = TimedTerms::new(
            checkpoint.profile(),
            checkpoint.commitment(),
            expiry,
            1,
            hash,
        )
        .unwrap();
        hub.lock_own(keyset.id(), ephemeral.public(), pay, terms)
            .unwrap();
    }

    /// The expiry of the lock `id` at the hub at `url`.
    fn expiry(&self, url: &str, id: &str) -> u32 {
        let lock = self.net.hub(url).locked(&lock_id(id)).unwrap();
        let proposal = lock.proposal.lock().unwrap();
        let terms = proposal.terms();
        match (terms.hash(), terms.point()) {
            (Some(hash), _) => hash.expiry(),
            (_, Some(point)) => point.expiry(),
            _ => panic!("a lock under neither"),
        }
    }
}

impl Eco {
    /// A swap of `amount` from A into the notes hub B issues, as a wallet
    /// made it under a hash before swaps of notes were of point locks only:
    /// the client's lock under a hash, the swap asked of the provider, and
    /// the provider's lock claimed. The wallet makes no such swap any more,
    /// the provider still takes it for a hub's own notes.
    async fn own_swap(&self, amount: u64) -> Result<licash_wallet::Swap, Error> {
        let amount = Msat::sats(amount);
        let fee = CONFIG.fee.due(amount);
        let preimage = [self.client.locks().unwrap().len() as u8 + 100; 32];
        let hash = hex::encode(lock_hash(&preimage));
        let to = self.provider().wallet().address();
        let lock = self
            .client
            .lock(A, &to, amount + fee, lock_hash(&preimage), None);
        let lock = lock.await?.id;
        let mut swap = licash_wallet::Swap {
            hash: hash.clone(),
            provider: PROVIDER.into(),
            from: A.into(),
            to: B.into(),
            amount,
            fee,
            lock: Some(lock.clone()),
            theirs: None,
            state: SwapState::Open,
            created_at: 0,
        };
        let request = Request::new(
            &self.address(A),
            &lock_id(&lock),
            &self.address(B),
            &self.client.address(),
            amount,
        );
        let pending = |reason: &str| Error::Pending {
            id: hash.clone(),
            reason: reason.into(),
        };
        let taken = match self.provider().take(&request).await {
            Ok(taken) => taken,
            Err(problem) => {
                let why = format!("the provider declined: {}", problem.message);
                return Ok(licash_wallet::Swap {
                    state: SwapState::Failed(why),
                    ..swap
                });
            }
        };
        match taken.state {
            swaps::State::Accepted => return Err(pending("the provider is locking")),
            swaps::State::Failed | swaps::State::Refunded => {
                let why = taken.reason.unwrap_or_default();
                let state = SwapState::Failed(format!("the provider gave the swap up: {why}"));
                return Ok(licash_wallet::Swap { state, ..swap });
            }
            _ => {}
        }
        let theirs = hex::encode(&taken.lock.expect("locked").0);
        swap.theirs = Some(theirs.clone());
        match self.client.claim(B, &theirs, &preimage).await {
            Ok(_) | Err(Error::AlreadyReceived) => swap.state = SwapState::Done,
            Err(e @ (Error::Invalid(_) | Error::PaysNothing)) => {
                swap.state = SwapState::Failed(format!("the provider's lock was not claimed: {e}"));
            }
            Err(e) => return Err(pending(&e.to_string())),
        }
        Ok(swap)
    }
}

fn no_guard() -> Guard {
    Box::new(|_| Ok(false))
}

#[tokio::test]
async fn a_hub_swaps_into_itself_notes_it_issues_from_a_hub_of_the_same_window() {
    let eco = Eco::issuing(100, no_guard()).await;
    let (fee, lock_fee) = costs(20);
    let provider = eco.provider();
    // At B as much as it may still take of A's notes, up to its most, the
    // client's lock outliving its own by little: B keeps no preimage from
    // itself. Nothing at A.
    let info = provider.info().unwrap();
    let at = |url| {
        let hub = info.hub(&eco.address(url)).unwrap();
        (hub.max, hub.margin)
    };
    assert_eq!(
        (at(B), at(A)),
        ((Msat::sats(100), Some(OWN_LEAD)), (Msat::ZERO, None))
    );
    assert_eq!(info.margin, OWN_LEAD);
    assert_ne!(info.address, eco.address(B));

    let swap = eco.own_swap(20).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(held(&eco.client, B), Msat::sats(20));
    let record = provider.records(1).unwrap().remove(0);
    assert_eq!(record.stage, Stage::Locked);
    let lock = record.lock.unwrap();
    assert_eq!(
        record.expiry,
        eco.expiry(A, swap.lock.as_ref().unwrap()) - OWN_LEAD
    );
    // Of notes B issued: the provider's wallet locked nothing there.
    assert!(eco.net.hub(B).locked(&lock_id(&lock)).unwrap().own);
    assert!(provider.wallet().locks().unwrap().is_empty());
    // What the client's lock pays at A counts against the cap, owed or
    // held.
    let left = || provider.info().unwrap().hub(&eco.address(B)).unwrap().max;
    assert_eq!(left(), Msat::sats(100) - Msat::sats(20) - fee);

    assert!(provider.step().await.unwrap().is_empty());
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(
        (record.stage, record.paid),
        (Stage::Done, Msat::sats(20) + fee)
    );
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + fee);
    assert_eq!(left(), Msat::sats(100) - Msat::sats(20) - fee);
    assert_eq!(eco.kinds(), ["accepted", "done"]);
    eco.client.resume().await.unwrap();
    assert_eq!(
        held(&eco.client, A),
        Msat::sats(100) - Msat::sats(20) - fee - lock_fee - FEE.base
    );
}

#[tokio::test]
async fn a_hub_takes_swaps_into_itself_only_from_the_hubs_it_caps() {
    let eco = Eco::issuing(30, no_guard()).await;
    let provider = eco.provider();
    let fee = costs(20).0;
    let swap = eco.own_swap(20).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    // Owed 21 of A's notes, 9 under its cap.
    let left = provider.info().unwrap().hub(&eco.address(B)).unwrap().max;
    assert_eq!(left, Msat::sats(30) - Msat::sats(20) - fee);
    // One that locks anyway is declined.
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let lock = eco
        .client
        .lock(A, &to, Msat::sats(20) + fee, lock_hash(&[6; 32]), None);
    let lock = lock_id(&lock.await.unwrap().id);
    let take = |request: Request| {
        let provider = provider.clone();
        async move { provider.take(&request).await.unwrap_err() }
    };
    let declined = take(Request::new(&a, &lock, &b, &me, Msat::sats(20))).await;
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("no more"), "{declined:?}");
    // Nor does B swap out of itself, or into another hub.
    let declined = take(Request::new(&b, &lock, &a, &me, Msat::sats(20))).await;
    assert!(
        declined.message.contains("between these hubs"),
        "{declined:?}"
    );
    let invalid = take(Request::new(&a, &lock, &b, &b, Msat::sats(20))).await;
    assert_eq!(invalid.code, Code::Invalid);

    // Nor from a hub it holds no cap for.
    const C: &str = "http://c.test";
    eco.net.start(C, FEE);
    provider.wallet().add_hub(C).await.unwrap();
    eco.client.add_hub(C).await.unwrap();
    eco.client
        .receive(&eco.net.pay(C, &eco.client.address(), 100))
        .unwrap();
    let lock = eco
        .client
        .lock(C, &to, Msat::sats(20) + fee, lock_hash(&[7; 32]), None);
    let lock = lock_id(&lock.await.unwrap().id);
    let declined = take(Request::new(
        &eco.address(C),
        &lock,
        &b,
        &me,
        Msat::sats(20),
    ))
    .await;
    assert!(
        declined.message.contains("no swaps from hub"),
        "{declined:?}"
    );
    assert_eq!(provider.records(10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_hub_takes_no_swap_into_its_own_notes_paid_by_parts() {
    let eco = Eco::issuing(100, no_guard()).await;
    eco.third_hub(WINDOW_A).await;
    let provider = eco.provider();
    let fee = costs(20).0;
    let hash = lock_hash(&[8; 32]);
    let first = eco.pay_hash(A, Msat::sats(20) + fee, hash, None).await;
    let second = eco.pay_hash(C, Msat::sats(1), hash, None).await;
    let request = Request::new(
        &eco.address(A),
        &lock_id(&first),
        &eco.address(B),
        &eco.client.address(),
        Msat::sats(20),
    );
    let split = request
        .clone()
        .with_part(Part::new(&eco.address(C), &lock_id(&second)));

    let declined = provider.take(&split).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(
        declined
            .message
            .contains("no swaps from several hubs into a hub's own notes"),
        "{declined:?}"
    );
    assert!(provider.records(10).unwrap().is_empty());
    assert!(provider.wallet().locks().unwrap().is_empty());
    assert!(eco.part_states().is_empty());

    let swap = provider.take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Locked);
}

#[tokio::test]
async fn a_hub_caps_a_hub_it_swaps_from_at_every_url_its_wallet_knows_it_by() {
    const SECURE_A: &str = "https://a.test";
    let eco = Eco::issuing(30, no_guard()).await;
    let fee = costs(20).0;
    let swap = eco.own_swap(20).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    // A answers over HTTPS too: the provider reaches it there from now on,
    // owed 21 of its notes by a swap recorded at the old URL.
    eco.net.alias(SECURE_A, A);
    eco.restart();
    eco.provider().wallet().add_hub(A).await.unwrap();
    assert_eq!(eco.provider().wallet().hub_urls(A).unwrap(), [SECURE_A, A]);
    let left = |eco: &Eco| {
        let info = eco.provider().info().unwrap();
        info.hub(&eco.address(B)).unwrap().max
    };
    // Its cap, naming the old URL or the new, counts what is owed.
    assert_eq!(left(&eco), Msat::sats(30) - Msat::sats(20) - fee);
    eco.stop();
    let path = eco.dir.path().join("provider.sqlite");
    let wallet = Wallet::open(&path, Link(eco.net.clone())).unwrap();
    let issuer = Issuer::new(eco.net.hub(B), B).cap(SECURE_A, 30);
    let provider = Provider::open_issuing(wallet, CONFIG, issuer).unwrap();
    let provider = Arc::new(provider);
    *eco.desk.provider.lock().unwrap() = Some(provider.clone());
    assert_eq!(left(&eco), Msat::sats(30) - Msat::sats(20) - fee);
    // One that locks for more anyway is declined.
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let lock = eco
        .client
        .lock(A, &to, Msat::sats(20) + fee, lock_hash(&[6; 32]), None);
    let lock = lock_id(&lock.await.unwrap().id);
    let declined = provider
        .take(&Request::new(&a, &lock, &b, &me, Msat::sats(20)))
        .await
        .unwrap_err();
    assert!(declined.message.contains("no more"), "{declined:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);
}

/// Intake limits of these hubs' notes, by URL.
fn limits(of: &[(&str, u64)]) -> Option<HashMap<String, u64>> {
    Some(
        of.iter()
            .map(|&(url, most)| (url.to_owned(), most))
            .collect(),
    )
}

/// Its contracts at a hub time its locks there: the client's lock
/// outlives the provider's by the span their disclosure counts within,
/// not the window the hub says they have, and by nothing at a hub where
/// none sets it, where it locks nothing. Unset, as a provider no contract
/// protects, the hub's word.
#[tokio::test]
async fn a_provider_times_its_locks_at_a_hub_by_its_contracts_there() {
    let eco = Eco::new(200).await;
    let provider = eco.provider();
    let margin = |url| {
        let info = provider.info().unwrap();
        info.hub(&eco.address(url)).unwrap().margin
    };
    assert_eq!((margin(B), margin(A)), (Some(LEAD_B), Some(LEAD_A)));

    // Response window 6 and publication window 3, say.
    let span = 9;
    let lead_b = 1 + 2 + CONFIG.confirm + span + 1 + CONFIG.margin + 1 + 2;
    provider.time_forced(Some(HashMap::from([(B.to_owned(), span)])));
    assert_eq!((margin(B), margin(A)), (Some(lead_b), None));
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let record = provider.records(1).unwrap().remove(0);
    assert!(record.expiry <= eco.expiry(A, swap.lock.as_ref().unwrap()) - lead_b);

    // No contract at B: no lock there, so no swap into it.
    provider.time_forced(Some(HashMap::new()));
    assert_eq!(margin(B), None);
    let quoted = (eco.client).swap_quote(
        PROVIDER,
        A,
        B,
        Msat::sats(20),
        SwapLimits::usual(Msat::sats(20)),
    );
    assert!(quoted.await.is_err());

    provider.time_forced(None);
    assert_eq!(margin(B), Some(LEAD_B));
}

#[tokio::test]
async fn a_provider_takes_notes_at_each_hub_only_within_its_limit_there() {
    const SECURE_A: &str = "https://a.test";
    let eco = Eco::new(200).await;
    let fee = costs(20).0;
    let provider = eco.provider();
    // Not limited until limited.
    assert_eq!(provider.intake(), None);
    provider.limit_intake(limits(&[(A, 30)]));
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    // Owed 21 of A's notes, then holding them: counted once.
    assert_eq!(provider.exposure(A).unwrap(), Msat::sats(20) + fee);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(provider.exposure(A).unwrap(), Msat::sats(20) + fee);
    assert_eq!(provider.exposure(B).unwrap(), held(provider.wallet(), B));

    // A swap bringing it 21 more, 9 under its limit, is declined.
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let point = point_of(6);
    let lock = eco
        .client
        .lock_point(A, &to, Msat::sats(20) + fee, &point, None);
    let lock = lock_id(&lock.await.unwrap().id);
    let request = Request::new(&a, &lock, &b, &me, Msat::sats(20)).tweaked(&scalar(2));
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    let no_more = "the provider takes no more of hub http://a.test's notes now";
    assert_eq!(declined.message, no_more);
    // As at a hub its limits do not name.
    provider.limit_intake(limits(&[(B, 1_000)]));
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(declined.message, no_more);
    drop(provider);

    // A answers over HTTPS too: a limit naming it there counts what it
    // took at the old URL. Restarted, it is not limited until limited.
    eco.net.alias(SECURE_A, A);
    eco.restart();
    let provider = eco.provider();
    assert_eq!(provider.intake(), None);
    provider.wallet().add_hub(A).await.unwrap();
    assert_eq!(provider.wallet().hub_urls(A).unwrap(), [SECURE_A, A]);
    provider.limit_intake(limits(&[(SECURE_A, 30)]));
    assert_eq!(provider.intake(), limits(&[(SECURE_A, 30)]));
    assert_eq!(provider.exposure(A).unwrap(), Msat::sats(20) + fee);
    assert_eq!(provider.exposure(SECURE_A).unwrap(), Msat::sats(20) + fee);
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("takes no more"), "{declined:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);

    // Within it, or the limit lifted: taken.
    provider.limit_intake(limits(&[(
        SECURE_A,
        30 + (Msat::sats(20) + fee).sat_ceil(),
    )]));
    provider.take(&request).await.unwrap();
    assert_eq!(provider.records(10).unwrap().len(), 2);
    assert_eq!(
        provider.exposure(A).unwrap(),
        (Msat::sats(20) + fee).saturating_mul(2)
    );
    provider.limit_intake(None);
    assert_eq!(provider.intake(), None);
}

#[tokio::test]
async fn a_provider_tells_how_much_more_it_takes_of_each_hubs_notes() {
    let eco = Eco::new(200).await;
    let fee = costs(20).0;
    let provider = eco.provider();
    let takes = |url| {
        provider
            .info()
            .unwrap()
            .hub(&eco.address(url))
            .unwrap()
            .takes
    };
    // Not limited: it does not say, which is not zero.
    assert_eq!((takes(A), takes(B)), (None, None));

    provider.limit_intake(limits(&[(A, 30)]));
    assert_eq!(
        (takes(A), takes(B)),
        (Some(Msat::sats(30)), Some(Msat::ZERO))
    );
    let swap = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let held = Msat::sats(20) + fee;
    assert_eq!(takes(A), Some(Msat::sats(30) - held));

    provider.limit_intake(None);
    assert_eq!((takes(A), takes(B)), (None, None));
}

#[tokio::test]
async fn a_hub_tells_how_much_more_it_takes_of_other_hubs_notes_and_none_of_its_own() {
    let eco = Eco::issuing(30, no_guard()).await;
    let provider = eco.provider();
    let takes = |url| {
        provider
            .info()
            .unwrap()
            .hub(&eco.address(url))
            .unwrap()
            .takes
    };
    // Within its cap there; none of its own notes.
    assert_eq!((takes(A), takes(B)), (Some(Msat::sats(30)), None));
    provider.limit_intake(limits(&[(A, 10)]));
    assert_eq!(takes(A), Some(Msat::sats(10)));
    assert_eq!(takes(B), None);
}

#[tokio::test]
async fn a_hub_takes_another_hubs_notes_within_its_cap_and_its_limit_both() {
    let eco = Eco::issuing(30, no_guard()).await;
    let provider = eco.provider();
    let left = || provider.info().unwrap().hub(&eco.address(B)).unwrap().max;
    assert_eq!(left(), Msat::sats(30));
    // The lesser of its cap and its limit, none at a hub not named.
    provider.limit_intake(limits(&[(A, 10)]));
    assert_eq!(left(), Msat::sats(10));
    provider.limit_intake(limits(&[(A, 1_000)]));
    assert_eq!(left(), Msat::sats(30));
    provider.limit_intake(limits(&[]));
    assert_eq!(left(), Msat::sats(0));
    // A client locks nothing for more.
    let e = eco
        .client
        .swap(
            PROVIDER,
            A,
            B,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Invalid(_)), "{e}");
    assert!(eco.client.swaps().unwrap().is_empty());

    // One that locks anyway, under its cap and over its limit, is declined.
    provider.limit_intake(limits(&[(A, 15)]));
    let fee = costs(20).0;
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    let lock = eco
        .client
        .lock(A, &to, Msat::sats(20) + fee, lock_hash(&[6; 32]), None);
    let lock = lock_id(&lock.await.unwrap().id);
    let declined = provider
        .take(&Request::new(&a, &lock, &b, &me, Msat::sats(20)))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert_eq!(
        declined.message,
        "the hub takes no more of hub http://a.test's notes now"
    );
    assert!(provider.records(10).unwrap().is_empty());
}

#[tokio::test]
async fn a_hub_restarted_adopts_the_lock_it_made_and_never_locks_again() {
    // B's other services' hashes cannot be read: the provider records the
    // swaps, but does not lock.
    let eco = Eco::issuing(100, Box::new(|_| Err("receipts unreadable".into()))).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        // A note for each lock: the change of the last is not back yet.
        let note = eco.net.pay(A, &eco.client.address(), 16);
        eco.client.receive(&note).unwrap();
        let e = eco.own_swap(10).await.unwrap_err();
        assert!(
            matches!(&e, Error::Pending { reason, .. } if reason.contains("locking")),
            "{e}"
        );
        let record = eco.provider().records(1).unwrap().remove(0);
        assert_eq!((record.stage, record.lock), (Stage::Accepted, None));
        ids.push(record.id);
    }
    // B locked the second swap's notes before it stopped, and other notes
    // under the third's hash.
    eco.lock_own(&ids[1], true);
    eco.lock_own(&ids[2], false);

    // Only B takes its swaps on.
    eco.stop();
    // Counted read only, beside it or without it: none of a file never made.
    let file = eco.dir.path().join("provider.sqlite");
    assert_eq!(licash_swaps::own_under_way(&file).unwrap(), 3);
    let none = eco.dir.path().join("none.sqlite");
    assert_eq!(licash_swaps::own_under_way(&none).unwrap(), 0);
    assert!(!none.exists());
    match eco.reopen(None) {
        Err(licash_swaps::Error::Setup(why)) => assert!(why.contains("3 swaps"), "{why}"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("opened"),
    }
    *eco.desk.provider.lock().unwrap() = Some(Arc::new(eco.reopen(eco.cap).unwrap()));
    let provider = eco.provider();
    assert!(provider.step().await.unwrap().is_empty());
    let record = |id: &str| {
        let records = provider.records(10).unwrap();
        records.into_iter().find(|r| r.id == id).unwrap()
    };
    let (first, second, third) = (record(&ids[0]), record(&ids[1]), record(&ids[2]));
    assert_eq!(first.stage, Stage::Failed);
    assert!(first.reason.unwrap().contains("stopped before locking"));
    assert_eq!(second.stage, Stage::Locked);
    assert!(second.lock.is_some());
    assert_eq!(third.stage, Stage::Failed);
    assert!(third.reason.unwrap().contains("other notes"));
    assert_eq!(
        eco.kinds(),
        ["accepted", "accepted", "accepted", "failed", "alert", "failed"]
    );
    // Read beside the provider: only the second swap backs a lock of B's.
    let swaps = eco.dir.path().join("provider.sqlite");
    let hashes: Vec<[u8; 32]> = {
        let c = rusqlite::Connection::open(&swaps).unwrap();
        let hash = |id: &String| {
            let id = hex::decode(id).unwrap();
            c.query_row("SELECT hash FROM provider_swaps WHERE id = ?1", [id], |r| {
                r.get(0)
            })
        };
        ids.iter().map(hash).collect::<Result<_, _>>().unwrap()
    };
    let backing = licash_swaps::backing_own(&swaps, &hashes).unwrap();
    assert_eq!(backing.into_iter().collect::<Vec<_>>(), [hashes[1]]);
    assert_eq!(licash_swaps::own_under_way(&swaps).unwrap(), 1);
    let none = eco.dir.path().join("none.sqlite");
    assert!(licash_swaps::backing_own(&none, &hashes)
        .unwrap()
        .is_empty());
    assert!(!none.exists());

    // The second swap's client claims B's lock, and the provider the
    // client's.
    let lock = provider.records(10).unwrap();
    let lock = lock.iter().find(|r| r.id == ids[1]).unwrap().lock.clone();
    eco.client
        .claim(B, &lock.unwrap(), &[101; 32])
        .await
        .unwrap();
    assert_eq!(held(&eco.client, B), Msat::sats(10));
    // Reached at another URL once started again, B still takes it on.
    drop(provider);
    eco.stop();
    let wallet = Wallet::open(
        &eco.dir.path().join("provider.sqlite"),
        Link(eco.net.clone()),
    );
    let issuer = Issuer::new(eco.net.hub(B), "http://b.renamed.test").cap(A, 100);
    let provider = Provider::open_issuing(wallet.unwrap(), CONFIG, issuer).unwrap();
    assert!(provider.step().await.unwrap().is_empty());
    let records = provider.records(10).unwrap();
    let second = records.iter().find(|r| r.id == ids[1]).unwrap();
    assert_eq!(second.stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(10) + costs(10).0);
}

#[tokio::test]
async fn a_hub_locks_no_hash_another_of_its_services_holds() {
    let eco = Eco::issuing(100, Box::new(|_| Ok(true))).await;
    let swap = eco.own_swap(20).await;
    let failed = match swap {
        Ok(swap) => swap.state,
        Err(e) => panic!("{e}"),
    };
    assert!(
        matches!(&failed, SwapState::Failed(why) if why.contains("another payment")),
        "{failed:?}"
    );
    let record = &eco.provider().records(1).unwrap()[0];
    assert_eq!((record.stage, &record.lock), (Stage::Failed, &None));
    assert_eq!(eco.kinds(), ["accepted", "failed"]);
}

#[tokio::test]
async fn a_canceled_take_keeps_its_turn_until_the_blocking_lock_is_recorded() {
    let (entered, entering) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let released = Mutex::new(released);
    let guard: Guard = Box::new(move |_| {
        entered.send(()).unwrap();
        released
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        Ok(false)
    });
    let eco = Arc::new(Eco::issuing(100, guard).await);
    let taking = {
        let eco = eco.clone();
        tokio::spawn(async move { eco.own_swap(20).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while entering.try_recv().is_err() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    taking.abort();
    assert!(taking.await.unwrap_err().is_cancelled());
    assert!(eco.turn.try_lock().is_err());
    let provider = eco.provider();
    let mut following = tokio::spawn(async move { provider.step().await });
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut following)
            .await
            .is_err()
    );
    release.send(()).unwrap();
    assert!(following.await.unwrap().unwrap().is_empty());
    let row = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(row.stage, Stage::Locked);
    let id = lock_id(&row.lock.unwrap());
    assert!(eco.net.hub(B).locked(&id).unwrap().own);
    assert!(eco.turn.try_lock().is_ok());
    assert_eq!(eco.kinds(), ["accepted"]);
}

#[tokio::test]
async fn canceling_while_waiting_for_the_turn_creates_no_own_lock() {
    let eco = Arc::new(Eco::issuing(100, no_guard()).await);
    let held = eco.turn.clone().lock_owned().await;
    let taking = {
        let eco = eco.clone();
        tokio::spawn(async move { eco.own_swap(20).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while eco.provider().records(1).unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    taking.abort();
    assert!(taking.await.unwrap_err().is_cancelled());
    drop(held);
    assert!(eco.provider().step().await.unwrap().is_empty());
    let row = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(row.stage, Stage::Failed);
    assert!(row.lock.is_none());
    let hash: [u8; 32] = hex::decode(&row.hash).unwrap().try_into().unwrap();
    assert!(eco.net.hub(B).own_lock_of(&hash).unwrap().is_none());
    assert!(eco.turn.try_lock().is_ok());
}

/// What the hub's ledger waits on, such as a block scan, waits off the
/// async runtime: the runtime's one thread runs other tasks meanwhile.
#[tokio::test]
async fn a_hub_locks_its_own_off_the_async_runtime() {
    let (entered, entering) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    let guard: Guard = Box::new(move |_| {
        entered.send(()).map_err(|e| e.to_string())?;
        let waited = released
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5));
        waited
            .map(|()| false)
            .map_err(|_| "the runtime stood still".into())
    });
    let eco = Eco::issuing(100, guard).await;
    let releasing = tokio::spawn(async move {
        while entering.try_recv().is_err() {
            tokio::task::yield_now().await;
        }
        release.send(()).unwrap();
    });
    let swap = eco.own_swap(20).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    releasing.await.unwrap();
}

#[tokio::test]
async fn a_hubs_own_lock_its_client_never_claims_is_refunded() {
    let eco = Eco::issuing(100, no_guard()).await;
    // The client's claim is lost, and the client gone.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let e = eco.own_swap(20).await.unwrap_err();
    assert!(matches!(e, Error::Pending { .. }), "{e}");
    let provider = eco.provider();
    let expiry = provider.records(1).unwrap()[0].expiry;
    let left = || provider.info().unwrap().hub(&eco.address(B)).unwrap().max;
    assert_eq!(left(), Msat::sats(100) - Msat::sats(20) - costs(20).0);
    // Refunded once expired at depth 1.
    eco.mine(expiry - 3);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);
    eco.mine(1);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Refunded);
    assert_eq!(eco.kinds(), ["accepted", "refunded"]);
    // Owed nothing at A any more.
    assert_eq!(left(), Msat::sats(100));
}

#[tokio::test]
async fn the_operator_is_alerted_once_of_a_claim_late_at_the_hub_swapped_from() {
    let eco = Eco::issuing(100, no_guard()).await;
    let swap = eco.own_swap(20).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let provider = eco.provider();
    // The provider claims the client's lock within its margin, 6, and the
    // time a claim on Bitcoin takes, 4, of its expiry.
    let expiry = eco.expiry(A, swap.lock.as_ref().unwrap());
    let due = expiry - 6 - 4;
    eco.mine(due - 1 - 3);
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    assert_eq!(provider.step().await.unwrap().len(), 1);
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Paid);
    assert_eq!(eco.kinds(), ["accepted"]);
    eco.mine(1);
    for _ in 0..2 {
        eco.net.fail(licash_api::SETTLE, Fault::Lost);
        assert_eq!(provider.step().await.unwrap().len(), 1);
    }
    assert_eq!(eco.kinds(), ["accepted", "alert"]);
    let events = provider.events(0, 10).unwrap();
    let Some(Notice::Alert { message }) = events[1].notice() else {
        panic!("{events:?}");
    };
    for says in [A, &format!("expires at {expiry}")] {
        assert!(message.contains(says), "{message}");
    }
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(eco.kinds(), ["accepted", "alert", "done"]);
}

#[tokio::test]
async fn the_operator_is_alerted_of_a_late_claim_though_the_hub_swapped_from_lags() {
    let eco = Eco::issuing(100, no_guard()).await;
    let swap = eco.own_swap(20).await.unwrap();
    let provider = eco.provider();
    let expiry = eco.expiry(A, swap.lock.as_ref().unwrap());
    // Hub A says it is still at 3, and loses the claim: the provider's own
    // hub, at the height it is due by, alerts the operator.
    eco.net.mine(B, expiry - 6 - 4 - 3, None);
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    assert_eq!(provider.step().await.unwrap().len(), 1);
    assert_eq!(eco.kinds(), ["accepted", "alert"]);
}

#[tokio::test]
async fn a_hubs_own_lock_activated_too_late_is_refunded_and_the_clients_lock_left_unclaimed() {
    let eco = Eco::issuing(100, no_guard()).await;
    let provider = eco.provider();
    let fee = costs(20).0;
    let (a, b, me) = (eco.address(A), eco.address(B), eco.client.address());
    let to = provider.wallet().address();
    for preimage in [[5; 32], [6; 32]] {
        let note = eco.net.pay(A, &me, 30);
        eco.client.receive(&note).unwrap();
        let lock = eco
            .client
            .lock(A, &to, Msat::sats(20) + fee, lock_hash(&preimage), None);
        let lock = lock_id(&lock.await.unwrap().id);
        let request = Request::new(&a, &lock, &b, &me, Msat::sats(20));
        let taken = provider.take(&request).await.unwrap();
        assert_eq!(taken.state, swaps::State::Locked);
    }
    let record = |preimage: [u8; 32]| {
        let hash = hex::encode(lock_hash(&preimage));
        let records = provider.records(10).unwrap();
        records.into_iter().find(|r| r.hash == hash).unwrap()
    };
    // The first activated on Bitcoin in time, its client gone: the hub
    // pays it, and the provider claims the client's lock.
    eco.net.mine(B, 1, Some([5; 32]));
    assert!(provider.step().await.unwrap().is_empty());
    let first = record([5; 32]);
    assert_eq!(first.stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + fee);
    let lock = first.lock.unwrap();
    eco.client.claim(B, &lock, &[5; 32]).await.unwrap();
    assert_eq!(held(&eco.client, B), Msat::sats(20));

    // The second activated once expired: the hub pays nothing, refunds,
    // and claims nothing at A.
    let second = record([6; 32]);
    let height = eco.net.view(B).height();
    eco.net.mine(B, second.expiry - height, None);
    eco.net.mine(B, 1, Some([6; 32]));
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(record([6; 32]).stage, Stage::Refunded);
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + fee);
    let late = eco.client.claim(B, &second.lock.unwrap(), &[6; 32]).await;
    assert!(late.is_err(), "{late:?}");
    assert_eq!(held(&eco.client, B), Msat::sats(20));
}

#[tokio::test]
async fn a_hub_claims_the_lock_backing_its_own_until_the_hub_swapped_from_refuses() {
    let eco = Eco::issuing(100, no_guard()).await;
    let swap = eco.own_swap(20).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    let provider = eco.provider();
    // Asleep until the client's lock is within 3 blocks of its expiry: the
    // preimage out at B already, the provider claims it still.
    let expiry = eco.expiry(A, swap.lock.as_ref().unwrap());
    eco.mine(expiry - 2 - 3);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + costs(20).0);
}

/// The expiry of a point lock paying the provider: the provider's lock at
/// B, [`LEAD_B`] blocks earlier, expires at B's latest, 20, which leaves a
/// client the blocks it needs to reveal a point lock's scalar
/// ([`licash_wallet::PROTECTED_MARGIN`]).
const POINT_EXPIRY: u32 = LEAD_B + 20;

/// Hubs A and B as [`Eco::new`], A's window long enough for a lock to
/// expire as [`POINT_EXPIRY`] says.
async fn points_eco() -> Eco {
    Eco::with(200, 100, CONFIG).await
}

fn scalar(n: u8) -> ScalarBytes {
    ScalarBytes([n; 32])
}

fn point_of(n: u8) -> Point {
    Point::from_projective(&generator_mul(&scalar(n).to_scalar().unwrap()))
}

fn sum(a: u8, b: u8) -> [u8; 32] {
    let sum = scalar(a).to_scalar().unwrap() + scalar(b).to_scalar().unwrap();
    ScalarBytes::from_scalar(&sum).0
}

/// The hubs at `urls` read point locks, as the client sees them.
async fn open_points(eco: &Eco, urls: &[&str]) {
    for url in urls {
        eco.net.open_point_locks(url);
        eco.client.add_hub(url).await.unwrap();
    }
}

/// The client reveals a point lock's scalar at B, where its contracts
/// claim it.
fn protect_claims_at_b(eco: &Eco) {
    eco.client
        .guard_point_locks(Arc::new(|_| Ok(Protection::Claimable)));
    let view = eco.net.view(B);
    eco.client.saw_tip(view.height());
    eco.client.see_checkpoints(Arc::new(move |height| {
        let checkpoint = view.checkpoint(height);
        Box::pin(async move { Ok(checkpoint) })
    }));
}

impl Eco {
    /// The client's lock of 20 and the provider's fee at A, paid by the
    /// scalar of the point of `t`, and its request of the swap, tweaked by
    /// `d`.
    async fn point_request(&self, t: u8, d: u8) -> (String, Request) {
        let to = self.provider().wallet().address();
        let lock = self
            .client
            .lock_point(A, &to, Msat::sats(20) + costs(20).0, &point_of(t), None)
            .await
            .unwrap();
        let id = lock_id(&lock.id);
        let request = Request::new(
            &self.address(A),
            &id,
            &self.address(B),
            &self.client.address(),
            Msat::sats(20),
        );
        (lock.id, request.tweaked(&scalar(d)))
    }
}

#[tokio::test]
async fn a_swap_of_a_point_lock_moves_notes_between_hubs_that_see_unrelated_points() {
    let eco = points_eco().await;
    open_points(&eco, &[A, B]).await;
    let provider = eco.provider();
    assert!(provider
        .info()
        .unwrap()
        .features
        .iter()
        .any(|f| f == swaps::FEATURE_POINT_SWAPS));
    let (fee, lock_fee) = costs(20);
    let (client_lock, request) = eco.point_request(1, 2).await;

    let swap = provider.take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Locked);
    let theirs = hex::encode(&swap.lock.as_ref().unwrap().0);
    // The provider's lock is paid by the point of t + d, which no hub sees
    // at the other: A holds the client's point, B the tweaked one.
    let at_a = eco.client.lock_record(&lock_id(&client_lock)).unwrap();
    let at_b = provider
        .wallet()
        .locks()
        .unwrap()
        .into_iter()
        .find(|l| l.id == theirs)
        .unwrap();
    assert_eq!(at_a.point, Some(point_of(1).0));
    assert_eq!(at_b.point, Some(point_of(1 + 2).0));
    assert_ne!(at_a.point, at_b.point);
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(
        (record.stage, record.paid),
        (Stage::Locked, Msat::sats(20) + fee)
    );
    assert_ne!(record.hash, hex::encode(point_of(1).x_only()));
    assert!(licash_swaps::holds_hash(
        &eco.dir.path().join("provider.sqlite"),
        &<[u8; 32]>::try_from(hex::decode(&record.hash).unwrap()).unwrap()
    )
    .unwrap());

    // Asked again, the same swap; with another tweak, another swap.
    assert_eq!(provider.take(&request).await.unwrap(), swap);
    let other = request.clone().tweaked(&scalar(3));
    let declined = provider.take(&other).await.unwrap_err();
    assert!(declined.message.contains("another swap"), "{declined:?}");

    // The client claims with t + d, which shows the provider t + d, and
    // d less it t, for the client's lock.
    protect_claims_at_b(&eco);
    let received = eco.client.claim(B, &theirs, &sum(1, 2)).await.unwrap();
    assert_eq!(received.amount, Msat::sats(20));
    assert_eq!(held(&eco.client, B), Msat::sats(20));
    assert!(provider.step().await.unwrap().is_empty());
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(record.stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(20) + fee);
    assert_eq!(
        held(provider.wallet(), B),
        Msat::sats(200) - Msat::sats(20) - lock_fee - FEE.base
    );
    let outcome = provider.outcome(&record.id).unwrap().unwrap();
    assert_eq!(outcome.hub_fee, Some(lock_fee));
    eco.client.resume().await.unwrap();
    assert_eq!(
        held(&eco.client, A),
        Msat::sats(100) - Msat::sats(20) - fee - lock_fee - FEE.base
    );
    assert_eq!(eco.kinds(), ["accepted", "done"]);
    assert_eq!(
        provider
            .swap(&lock_id(&client_lock))
            .unwrap()
            .unwrap()
            .state,
        swaps::State::Done
    );
}

#[tokio::test]
async fn the_provider_declines_a_point_swap_that_does_not_match_its_lock() {
    let eco = points_eco().await;
    open_points(&eco, &[A, B]).await;
    let provider = eco.provider();
    let (_, request) = eco.point_request(1, 2).await;

    // A point lock goes with its tweak.
    let bare = Request {
        tweak: None,
        ..request.clone()
    };
    let declined = provider.take(&bare).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("tweak"), "{declined:?}");
    // A tweak is no scalar: asked of no one.
    for bad in [[0; 32], [0xff; 32]] {
        let request = Request {
            tweak: Some(Hex(bad.to_vec())),
            ..request.clone()
        };
        let problem = provider.take(&request).await.unwrap_err();
        assert_eq!(problem.code, Code::Invalid);
    }
    // A tweak that cancels the point leaves none to lock to.
    let negated = -scalar(1).to_scalar().unwrap();
    let cancel = request.clone().tweaked(&ScalarBytes::from_scalar(&negated));
    let declined = provider.take(&cancel).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("no point"), "{declined:?}");

    // A hash lock goes without one.
    let to = provider.wallet().address();
    let hash = eco
        .client
        .lock(
            A,
            &to,
            Msat::sats(20) + costs(20).0,
            lock_hash(&[4; 32]),
            None,
        )
        .await
        .unwrap();
    let hashed = Request::new(
        &eco.address(A),
        &lock_id(&hash.id),
        &eco.address(B),
        &eco.client.address(),
        Msat::sats(20),
    );
    let declined = provider.take(&hashed.clone().tweaked(&scalar(2))).await;
    assert!(declined.unwrap_err().message.contains("tweak"));
    assert!(provider.records(10).unwrap().is_empty());

    // The same point and tweak under another lock: one swap to a point.
    let (_, first) = eco.point_request(5, 6).await;
    assert_eq!(
        provider.take(&first).await.unwrap().state,
        swaps::State::Locked
    );
    let (_, again) = eco.point_request(5, 6).await;
    let declined = provider.take(&again).await.unwrap_err();
    assert!(declined.message.contains("hash"), "{declined:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);
}

#[tokio::test]
async fn the_provider_declines_a_swap_of_notes_under_a_hash() {
    let eco = points_eco().await;
    let provider = eco.provider();
    let to = provider.wallet().address();
    let lock = eco.client.lock(
        A,
        &to,
        Msat::sats(20) + costs(20).0,
        lock_hash(&[4; 32]),
        None,
    );
    let lock = lock_id(&lock.await.unwrap().id);
    let request = Request::new(
        &eco.address(A),
        &lock,
        &eco.address(B),
        &eco.client.address(),
        Msat::sats(20),
    );
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(
        declined.message.contains("point locks only"),
        "{declined:?}"
    );
    let tweaked = provider.take(&request.tweaked(&scalar(2))).await;
    assert_eq!(tweaked.unwrap_err().code, Code::Declined);
    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.kinds().is_empty());
    assert_eq!(held(provider.wallet(), B), Msat::sats(200));
}

#[tokio::test]
async fn the_provider_declines_a_point_swap_into_a_hub_that_names_no_point_locks() {
    let eco = Eco::build(200, 100, CONFIG, None, false).await;
    open_points(&eco, &[A]).await;
    let provider = eco.provider();
    let before = held(&eco.client, A);
    let (id, request) = eco.point_request(1, 2).await;
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(
        declined.message.contains("names no point locks"),
        "{declined:?}"
    );
    assert!(declined.message.contains(B), "{declined:?}");
    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.kinds().is_empty());
    assert_eq!(held(provider.wallet(), B), Msat::sats(200));

    // Its lock is given up at once instead of expiring.
    let released = provider
        .release(&swaps::ReleaseRequest::new(&eco.address(A), &lock_id(&id)))
        .await
        .unwrap();
    let refunded = eco
        .client
        .refund_released(&id, vec![released.decode().unwrap()])
        .await
        .unwrap();
    assert_eq!(refunded.state, licash_wallet::LockState::Refunded);
    assert_eq!(held(&eco.client, A), before - FEE.base - FEE.base);
}

#[tokio::test]
async fn a_point_swap_its_provider_could_not_lock_is_released_with_its_client_refunded() {
    let eco = points_eco().await;
    open_points(&eco, &[A, B]).await;
    let provider = eco.provider();
    let before = held(&eco.client, A);
    let (id, request) = eco.point_request(1, 2).await;
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let swap = provider.take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Failed);
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Failed);
    assert_eq!(eco.kinds(), ["accepted", "failed"]);

    let release = swaps::ReleaseRequest::new(&eco.address(A), &lock_id(&id));
    let released = provider.release(&release).await.unwrap();
    eco.client
        .refund_released(&id, vec![released.decode().unwrap()])
        .await
        .unwrap();
    assert_eq!(lock_state(&eco, &id), licash_wallet::LockState::Refunded);
    assert_eq!(held(&eco.client, A), before - FEE.base - FEE.base);
}

#[tokio::test]
async fn a_provider_restarted_takes_its_point_swaps_on_in_each_state() {
    let eco = points_eco().await;
    open_points(&eco, &[A, B]).await;
    let (fee, _) = costs(20);
    let (_, request) = eco.point_request(1, 2).await;

    // The provider's lock is recorded, but never reaches its hub.
    eco.net.fail(licash_api::LOCK, Fault::Lost);
    let swap = eco.provider().take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Accepted);
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Accepted);
    // And stopped before the wallet's lock was named by the swap.
    eco.stop();
    rusqlite::Connection::open(eco.dir.path().join("provider.sqlite"))
        .unwrap()
        .execute("UPDATE provider_swaps SET lock = NULL", [])
        .unwrap();
    *eco.desk.provider.lock().unwrap() = Some(Arc::new(eco.reopen(None).unwrap()));
    assert!(eco.provider().step().await.unwrap().is_empty());
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.stage, Stage::Locked);
    let theirs = record.lock.unwrap();

    // Locked: restarted, it follows on, and the lock is the same.
    eco.restart();
    assert!(eco.provider().step().await.unwrap().is_empty());
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(
        (record.stage, record.lock.as_ref()),
        (Stage::Locked, Some(&theirs))
    );

    // The client claimed, and the provider stopped before it saw the
    // scalar: it claims the client's lock once started again.
    protect_claims_at_b(&eco);
    eco.client.claim(B, &theirs, &sum(1, 2)).await.unwrap();
    eco.restart();
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(eco.provider().wallet(), A), Msat::sats(20) + fee);

    // Paid: it recorded the scalar the client revealed and stopped before
    // it claimed the client's lock with that less the tweak.
    let (_, request) = eco.point_request(3, 4).await;
    let swap = eco.provider().take(&request).await.unwrap();
    let theirs = hex::encode(&swap.lock.unwrap().0);
    eco.client.claim(B, &theirs, &sum(3, 4)).await.unwrap();
    eco.stop();
    rusqlite::Connection::open(eco.dir.path().join("provider.sqlite"))
        .unwrap()
        .execute(
            "UPDATE provider_swaps SET state = 'paid', preimage = ?1 WHERE lock = ?2",
            rusqlite::params![sum(3, 4), hex::decode(&theirs).unwrap()],
        )
        .unwrap();
    *eco.desk.provider.lock().unwrap() = Some(Arc::new(eco.reopen(None).unwrap()));
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Paid);
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(eco.provider().wallet(), A), Msat::sats(40) + fee + fee);
    assert_eq!(eco.kinds(), ["accepted", "done", "accepted", "done"]);
}

#[tokio::test]
async fn a_point_lock_its_client_never_claims_returns_to_the_provider() {
    let eco = points_eco().await;
    open_points(&eco, &[A, B]).await;
    let provider = eco.provider();
    let (_, request) = eco.point_request(1, 2).await;
    provider.take(&request).await.unwrap();
    assert_eq!(
        provider.records(1).unwrap()[0].expiry,
        POINT_EXPIRY - LEAD_B
    );
    eco.mine(POINT_EXPIRY - LEAD_B - 3);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);
    eco.mine(1);
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Refunded);
    assert_eq!(
        held(provider.wallet(), B),
        Msat::sats(200) - FEE.base - FEE.base
    );
    assert_eq!(eco.kinds(), ["accepted", "refunded"]);
}

#[test]
fn a_provider_file_of_version_3_gains_the_tables_of_point_and_part_swaps_and_keeps_its_swaps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    drop(bare_provider(&path));
    let db = rusqlite::Connection::open(&path).unwrap();
    // As the build before wrote it: no table of point swaps or of parts, a
    // swap of a hash in it.
    db.execute_batch(
        "DROP TABLE provider_parts;
         DROP TABLE provider_points;
         UPDATE schema_versions SET version = 3 WHERE component = 'provider';",
    )
    .unwrap();
    db.execute(
        "INSERT INTO provider_swaps (id, hash, from_url, to_url, address, amount, fee, paid,
            expiry_from_height, expiry_height, state, created_at, updated_at)
         VALUES (?1, ?2, 'a', 'b', x'00', 1000, 0, 1000, 1, 1, 'accepted', 0, 0)",
        rusqlite::params![[9u8; 32], [1u8; 32]],
    )
    .unwrap();
    let wallet = Wallet::open(&path, Link(Net::new())).unwrap();
    let provider = Provider::open(wallet, Config::default()).unwrap();
    let records = provider.records(10).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(
        (records[0].stage, records[0].hash.as_str()),
        (Stage::Accepted, "01".repeat(32).as_str())
    );
    drop(provider);
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'provider'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 4);
    let points: i64 = db
        .query_row("SELECT count(*) FROM provider_points", [], |r| r.get(0))
        .unwrap();
    assert_eq!(points, 0);
    let parts: i64 = db
        .query_row("SELECT count(*) FROM provider_parts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(parts, 0);

    // A file of a later version is refused, and left as it is.
    db.execute(
        "UPDATE schema_versions SET version = 5 WHERE component = 'provider'",
        [],
    )
    .unwrap();
    let wallet = Wallet::open(&path, Link(Net::new())).unwrap();
    let refused = Provider::open(wallet, Config::default()).err().unwrap();
    assert!(refused.to_string().contains("swaps schema 5"), "{refused}");
}

impl Eco {
    /// Hub C, timed as A is by `window`, known to the provider and to the
    /// client, which holds 100 there.
    async fn third_hub(&self, window: u32) {
        let timing = licash_hub::Timing {
            window,
            ..net::TIMING
        };
        self.net.start_timed(C, FEE, timing);
        self.net.open_point_locks(C);
        self.provider().wallet().add_hub(C).await.unwrap();
        self.client.add_hub(C).await.unwrap();
        for _ in 0..20 {
            let note = self.net.pay(C, &self.client.address(), 5);
            self.client.receive(&note).unwrap();
        }
    }

    /// The client's lock of `amount` to the provider at `url` under
    /// `hash`, expiring at `expiry` if given.
    async fn pay_hash(
        &self,
        url: &str,
        amount: Msat,
        hash: [u8; 32],
        expiry: Option<u32>,
    ) -> String {
        let to = self.provider().wallet().address();
        let lock = self.client.lock(url, &to, amount, hash, expiry);
        lock.await.unwrap().id
    }

    /// As [`Eco::pay_hash`], paid by the scalar of `point`.
    async fn pay_point(
        &self,
        url: &str,
        amount: Msat,
        point: &Point,
        expiry: Option<u32>,
    ) -> String {
        let to = self.provider().wallet().address();
        let lock = self.client.lock_point(url, &to, amount, point, expiry);
        lock.await.unwrap().id
    }

    /// The request of 20 to the client's address at B, paid at A by `first`
    /// and at C by `second`.
    fn two_parts(&self, first: &str, second: &str) -> Request {
        let request = Request::new(
            &self.address(A),
            &lock_id(first),
            &self.address(B),
            &self.client.address(),
            Msat::sats(20),
        );
        let part = Part::new(&self.address(C), &lock_id(second)).tweaked(&scalar(5));
        request.tweaked(&scalar(2)).with_part(part)
    }

    /// The states of the parts beside the first, by position.
    fn part_states(&self) -> Vec<String> {
        let db = rusqlite::Connection::open(self.dir.path().join("provider.sqlite")).unwrap();
        let mut stmt = db
            .prepare("SELECT state FROM provider_parts ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

/// A lock of 12 at A under the point of `t` and one of the rest at C under
/// the point of `t + 5`, the tweak of [`Eco::two_parts`].
async fn point_parts(eco: &Eco, t: u8) -> (String, String) {
    let rest = Msat::sats(8) + costs(20).0;
    let first = eco.pay_point(A, Msat::sats(12), &point_of(t), None).await;
    let second = eco.pay_point(C, rest, &point_of(t + 5), None).await;
    (first, second)
}

#[tokio::test]
async fn a_swap_paid_by_locks_at_two_hubs_is_claimed_at_both() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let provider = eco.provider();
    let (fee, lock_fee) = costs(20);
    let features = provider.info().unwrap().features;
    assert!(features.iter().any(|f| f == swaps::FEATURE_PARTS));
    let (first, second) = point_parts(&eco, 7).await;
    let request = eco.two_parts(&first, &second);
    let json = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);

    let swap = provider.take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Locked);
    let theirs = hex::encode(&swap.lock.as_ref().unwrap().0);
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(
        (record.stage, record.amount, record.paid),
        (Stage::Locked, Msat::sats(20), Msat::sats(20) + fee)
    );
    assert_eq!(eco.part_states(), ["open"]);
    // Asked again, the same swap; with another part, another swap.
    assert_eq!(provider.take(&request).await.unwrap(), swap);
    let bare = Request {
        parts: Vec::new(),
        ..request.clone()
    };
    let declined = provider.take(&bare).await.unwrap_err();
    assert!(declined.message.contains("another swap"), "{declined:?}");
    let swapped = Request {
        parts: vec![Part::new(&eco.address(C), &lock_id(&first)).tweaked(&scalar(5))],
        ..request.clone()
    };
    let declined = provider.take(&swapped).await.unwrap_err();
    assert!(declined.message.contains("another swap"), "{declined:?}");

    // Both parts are owed until claimed, and the provider's one lock pays
    // the client once it reveals the preimage.
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Locked);
    assert_eq!(held(provider.wallet(), A), Msat::ZERO);
    eco.client.claim(B, &theirs, &sum(7, 2)).await.unwrap();
    assert_eq!(held(&eco.client, B), Msat::sats(20));
    assert!(provider.step().await.unwrap().is_empty());
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(record.stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(12));
    assert_eq!(held(provider.wallet(), C), Msat::sats(8) + fee);
    assert_eq!(
        held(provider.wallet(), B),
        Msat::sats(200) - Msat::sats(20) - lock_fee - FEE.base
    );
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.kinds(), ["accepted", "done"]);
    assert_eq!(provider.stats().unwrap().earned, fee);
    assert_eq!(provider.exposure(C).unwrap(), Msat::sats(8) + fee);
    assert_eq!(
        provider.swap(&lock_id(&first)).unwrap().unwrap().state,
        swaps::State::Done
    );
}

#[tokio::test]
async fn a_swap_paid_by_point_locks_at_three_hubs_sees_three_unrelated_points() {
    let eco = points_eco().await;
    eco.third_hub(100).await;
    open_points(&eco, &[A, B, C]).await;
    let provider = eco.provider();
    let fee = costs(20).0;
    let rest = Msat::sats(8) + fee;
    // The first under t = 1, the other under t + e, and the provider's
    // lock under t + d.
    let first = eco.pay_point(A, Msat::sats(12), &point_of(1), None).await;
    let second = eco.pay_point(C, rest, &point_of(1 + 5), None).await;
    let request = eco.two_parts(&first, &second);
    let part = Part::new(&eco.address(C), &lock_id(&second)).tweaked(&scalar(5));
    let request = Request {
        parts: vec![part],
        ..request.tweaked(&scalar(2))
    };

    let swap = provider.take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Locked);
    let theirs = hex::encode(&swap.lock.as_ref().unwrap().0);
    let at_b = provider
        .wallet()
        .locks()
        .unwrap()
        .into_iter()
        .find(|l| l.id == theirs)
        .unwrap();
    let client = |id: &str| eco.client.lock_record(&lock_id(id)).unwrap().point;
    let seen = [client(&first), client(&second), at_b.point];
    assert_eq!(
        seen,
        [
            Some(point_of(1).0),
            Some(point_of(6).0),
            Some(point_of(3).0)
        ]
    );
    assert!(seen[0] != seen[1] && seen[1] != seen[2] && seen[0] != seen[2]);
    assert_eq!(provider.take(&request).await.unwrap(), swap);

    // The client claims with t + d, which shows the provider t, and t + e.
    protect_claims_at_b(&eco);
    eco.client.claim(B, &theirs, &sum(1, 2)).await.unwrap();
    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(provider.wallet(), A), Msat::sats(12));
    assert_eq!(held(provider.wallet(), C), rest);
    assert_eq!(eco.part_states(), ["claimed"]);
}

#[tokio::test]
async fn the_provider_declines_parts_that_do_not_pay_it_the_swap() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let provider = eco.provider();
    let fee = costs(20).0;
    let (t0, t1) = (point_of(7), point_of(12));
    let rest = Msat::sats(8) + fee;
    let first = eco.pay_point(A, Msat::sats(12), &t0, None).await;

    // Parts paying less than the amount and its fee together.
    let short = eco.pay_point(C, rest - Msat::sats(1), &t1, None).await;
    let declined = provider
        .take(&eco.two_parts(&first, &short))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("locks pay"), "{declined:?}");

    // A part that pays another: not the provider.
    let me = eco.client.address();
    let lock = eco
        .client
        .lock_point(C, &me, rest, &t1, None)
        .await
        .unwrap();
    let declined = provider
        .take(&eco.two_parts(&first, &lock.id))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(
        declined.message.contains("pays the provider nothing"),
        "{declined:?}"
    );

    // A part its hub never certified.
    eco.desk_lost_lock();
    let to = provider.wallet().address();
    let lost = eco
        .client
        .lock_point(C, &to, rest, &t1, None)
        .await
        .unwrap_err();
    let Error::Pending { id: lost, .. } = lost else {
        panic!("{lost:?}");
    };
    let problem = provider
        .take(&eco.two_parts(&first, &lost))
        .await
        .unwrap_err();
    assert_ne!(problem.code, Code::Invalid);

    // A part under another point.
    let other = eco.pay_point(C, rest, &point_of(20), None).await;
    let declined = provider
        .take(&eco.two_parts(&first, &other))
        .await
        .unwrap_err();
    assert!(declined.message.contains("plus its tweak"), "{declined:?}");

    // A point lock's part names its tweak.
    let good = eco.pay_point(C, rest, &t1, None).await;
    let mut request = eco.two_parts(&first, &good);
    request.parts[0].tweak = None;
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("with its tweak"), "{declined:?}");

    // One lock twice, one hub twice, the first's hub again, the lock's
    // own hub as the provider's.
    let declined = provider
        .take(&eco.two_parts(&first, &first))
        .await
        .unwrap_err();
    assert!(declined.message.contains("once"), "{declined:?}");
    let mut request = eco.two_parts(&first, &good);
    request.parts[0].from = eco.address(A);
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("hub of its own"), "{declined:?}");
    let mut request = eco.two_parts(&first, &good);
    request.parts[0].from = eco.address(B);
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("hub of its own"), "{declined:?}");
    let twice = Part::new(&eco.address(C), &lock_id(&other)).tweaked(&scalar(5));
    let mut request = eco.two_parts(&first, &good);
    request.parts.push(twice);
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("hub of its own"), "{declined:?}");
    // A hub the provider does not swap from.
    let mut request = eco.two_parts(&first, &good);
    request.parts[0].from = one_time(2);
    let declined = provider.take(&request).await.unwrap_err();
    assert!(declined.message.contains("no swaps from"), "{declined:?}");
    // Too many parts, or a lock of the wrong length.
    let mut request = eco.two_parts(&first, &good);
    request.parts = vec![request.parts[0].clone(); swaps::MAX_PARTS];
    let problem = provider.take(&request).await.unwrap_err();
    assert_eq!(problem.code, Code::Invalid);
    let mut request = eco.two_parts(&first, &good);
    request.parts[0].lock = Hex(vec![1; 31]);
    assert_eq!(
        provider.take(&request).await.unwrap_err().code,
        Code::Invalid
    );

    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.kinds().is_empty());
    // And the right parts are taken.
    let taken = provider.take(&eco.two_parts(&first, &good)).await.unwrap();
    assert_eq!(taken.state, swaps::State::Locked);
}

impl Eco {
    /// The next lock the client makes never reaches its hub.
    fn desk_lost_lock(&self) {
        self.net.fail(licash_api::LOCK, Fault::Lost);
    }
}

#[tokio::test]
async fn each_part_counts_against_the_intake_limit_of_its_own_hub() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let provider = eco.provider();
    let fee = costs(20).0;
    let (first, second) = point_parts(&eco, 7).await;
    let request = eco.two_parts(&first, &second);

    // A takes 12 and C 8 and the fee: C's limit refuses the part.
    provider.limit_intake(limits(&[(A, 12), (C, 8)]));
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(
        declined.message,
        "the provider takes no more of hub http://c.test's notes now"
    );
    provider.limit_intake(limits(&[(A, 11), (C, 100)]));
    let declined = provider.take(&request).await.unwrap_err();
    assert_eq!(
        declined.message,
        "the provider takes no more of hub http://a.test's notes now"
    );
    assert!(provider.records(10).unwrap().is_empty());
    // Each within its own: taken, and counted at both hubs, not the sum at
    // one.
    provider.limit_intake(limits(&[(A, 12), (C, 8 + fee.sat_ceil())]));
    provider.take(&request).await.unwrap();
    assert_eq!(provider.exposure(A).unwrap(), Msat::sats(12));
    assert_eq!(provider.exposure(C).unwrap(), Msat::sats(8) + fee);
}

#[tokio::test]
async fn the_providers_lock_expires_before_the_soonest_of_the_parts() {
    let eco = points_eco().await;
    eco.third_hub(100).await;
    let provider = eco.provider();
    let rest = Msat::sats(8) + costs(20).0;
    let (t0, t1) = (point_of(7), point_of(12));

    // Too soon at C alone: the whole is declined.
    let first = eco
        .pay_point(A, Msat::sats(12), &t0, Some(LEAD_B + 30))
        .await;
    let soon = eco.pay_point(C, rest, &t1, Some(LEAD_B + 6)).await;
    let declined = provider
        .take(&eco.two_parts(&first, &soon))
        .await
        .unwrap_err();
    assert!(declined.message.contains("too soon"), "{declined:?}");
    assert!(provider.records(10).unwrap().is_empty());

    // Soonest at C, 12: the first alone would leave B's latest, 20.
    let second = eco.pay_point(C, rest, &t1, Some(LEAD_B + 12)).await;
    provider
        .take(&eco.two_parts(&first, &second))
        .await
        .unwrap();
    let record = &provider.records(1).unwrap()[0];
    assert_eq!(record.expiry, 12);
    let at_a = eco.expiry(A, &first);
    assert_eq!(at_a, LEAD_B + 30);
    assert_eq!(eco.expiry(C, &second), LEAD_B + 12);

    // And the first alone, longer, leaves B's latest.
    let other = point_of(9);
    let alone = eco
        .pay_point(A, Msat::sats(20) + costs(20).0, &other, Some(LEAD_B + 30))
        .await;
    let request = Request::new(
        &eco.address(A),
        &lock_id(&alone),
        &eco.address(B),
        &eco.client.address(),
        Msat::sats(20),
    )
    .tweaked(&scalar(2));
    provider.take(&request).await.unwrap();
    assert_eq!(provider.records(1).unwrap()[0].expiry, 20);
}

#[tokio::test]
async fn a_swap_paid_in_parts_that_failed_before_its_lock_has_every_part_released() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let provider = eco.provider();
    let (before_a, before_c) = (held(&eco.client, A), held(&eco.client, C));
    let (first, second) = point_parts(&eco, 7).await;
    let request = eco.two_parts(&first, &second);
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let swap = provider.take(&request).await.unwrap();
    assert_eq!(swap.state, swaps::State::Failed);
    assert_eq!(eco.kinds(), ["accepted", "failed"]);
    assert_eq!(provider.records(1).unwrap()[0].lock, None);

    // Each part, asked as the first lock or as a part, is given up, and
    // its client refunded at once.
    for (url, id) in [(A, &first), (C, &second)] {
        let release = swaps::ReleaseRequest::new(&eco.address(url), &lock_id(id));
        let released = provider.release(&release).await.unwrap();
        assert_eq!(provider.release(&release).await.unwrap(), released);
        eco.client
            .refund_released(id, vec![released.decode().unwrap()])
            .await
            .unwrap();
        assert_eq!(lock_state(&eco, id), licash_wallet::LockState::Refunded);
    }
    assert_eq!(held(&eco.client, A), before_a - FEE.base - FEE.base);
    assert_eq!(held(&eco.client, C), before_c - FEE.base - FEE.base);

    // A released part is taken by no swap afterward.
    let declined = provider.take(&request).await.unwrap();
    assert_eq!(declined.state, swaps::State::Failed);
    let again = eco.pay_point(A, Msat::sats(12), &point_of(7), None).await;
    let fresh = Request::new(
        &eco.address(A),
        &lock_id(&again),
        &eco.address(B),
        &eco.client.address(),
        Msat::sats(20),
    )
    .tweaked(&scalar(2))
    .with_part(Part::new(&eco.address(C), &lock_id(&second)).tweaked(&scalar(5)));
    let declined = provider.take(&fresh).await.unwrap_err();
    assert!(declined.message.contains("another swap"), "{declined:?}");
}

#[tokio::test]
async fn a_part_of_a_swap_the_provider_locked_is_not_released_and_no_other_swap_takes_it() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let provider = eco.provider();
    let (first, second) = point_parts(&eco, 7).await;
    provider
        .take(&eco.two_parts(&first, &second))
        .await
        .unwrap();
    let release = swaps::ReleaseRequest::new(&eco.address(C), &lock_id(&second));
    let declined = provider.release(&release).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(!provider.wallet().gave_up(&second).unwrap());

    // The part's lock as the first of another swap, or a part of another:
    // the lock is in a swap already.
    let me = eco.client.address();
    let (a, b, c) = (eco.address(A), eco.address(B), eco.address(C));
    let first_of_other =
        Request::new(&c, &lock_id(&second), &b, &me, Msat::sats(20)).tweaked(&scalar(2));
    let declined = provider.take(&first_of_other).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(
        declined.message.contains("part of another swap"),
        "{declined:?}"
    );
    let fresh = eco.pay_point(A, Msat::sats(12), &point_of(8), None).await;
    let part_of_other = Request::new(&a, &lock_id(&fresh), &b, &me, Msat::sats(20))
        .tweaked(&scalar(2))
        .with_part(Part::new(&c, &lock_id(&second)).tweaked(&scalar(5)));
    let declined = provider.take(&part_of_other).await.unwrap_err();
    assert!(declined.message.contains("in another swap"), "{declined:?}");
    // Nor is the first lock a part of another.
    let rest = eco.pay_point(C, Msat::sats(30), &point_of(13), None).await;
    let first_as_part = Request::new(&c, &lock_id(&rest), &b, &me, Msat::sats(20))
        .tweaked(&scalar(2))
        .with_part(Part::new(&a, &lock_id(&first)).tweaked(&scalar(5)));
    let declined = provider.take(&first_as_part).await.unwrap_err();
    assert!(declined.message.contains("in another swap"), "{declined:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_provider_restarted_after_claiming_one_part_claims_the_other() {
    let eco = points_eco().await;
    eco.third_hub(100).await;
    let fee = costs(20).0;
    let (t0, t1) = (point_of(7), point_of(12));
    let rest = Msat::sats(8) + fee;
    // The first expires before the other, so is claimed first.
    let first = eco
        .pay_point(A, Msat::sats(12), &t0, Some(LEAD_B + 25))
        .await;
    let second = eco.pay_point(C, rest, &t1, Some(LEAD_B + 30)).await;
    let swap = eco
        .provider()
        .take(&eco.two_parts(&first, &second))
        .await
        .unwrap();
    let theirs = hex::encode(&swap.lock.unwrap().0);
    eco.client.claim(B, &theirs, &sum(7, 2)).await.unwrap();

    // Its claim of the first is lost on the way: the other is claimed.
    eco.provider().wallet().resume().await.unwrap();
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let pending = eco.provider().step().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Paid);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(held(eco.provider().wallet(), A), Msat::ZERO);
    assert_eq!(held(eco.provider().wallet(), C), rest);

    eco.restart();
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Paid);
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(held(eco.provider().wallet(), A), Msat::sats(12));
    assert_eq!(held(eco.provider().wallet(), C), rest);
    assert_eq!(eco.kinds(), ["accepted", "done"]);

    // And the other way round: the part lost on the way, the first
    // claimed, stays open to be claimed once started again.
    let (u0, u1) = (point_of(8), point_of(13));
    let first = eco
        .pay_point(A, Msat::sats(12), &u0, Some(LEAD_B + 30))
        .await;
    let second = eco.pay_point(C, rest, &u1, Some(LEAD_B + 25)).await;
    let swap = eco
        .provider()
        .take(&eco.two_parts(&first, &second))
        .await
        .unwrap();
    let theirs = hex::encode(&swap.lock.unwrap().0);
    eco.client.claim(B, &theirs, &sum(8, 2)).await.unwrap();
    eco.provider().wallet().resume().await.unwrap();
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    assert_eq!(eco.provider().step().await.unwrap().len(), 1);
    assert_eq!(eco.part_states(), ["claimed", "open"]);
    eco.restart();
    assert!(eco.provider().step().await.unwrap().is_empty());
    assert_eq!(eco.part_states(), ["claimed", "claimed"]);
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
}

fn recorded_parts(eco: &Eco) -> i64 {
    let db = rusqlite::Connection::open(eco.dir.path().join("client.sqlite")).unwrap();
    db.query_row("SELECT COUNT(*) FROM lock_parts", [], |r| r.get(0))
        .unwrap()
}

/// The client's locks paying the provider, by the URL of their hubs.
fn paying_locks(eco: &Eco) -> Vec<licash_wallet::Lock> {
    let to = eco.provider().wallet().address();
    let mut locks: Vec<_> = (eco.client.locks().unwrap().into_iter())
        .filter(|l| l.payee == to)
        .collect();
    locks.sort_by(|a, b| a.hub.cmp(&b.hub));
    locks
}

/// A swap of 120 to B, more than the client holds at A or at C.
async fn split_swap(eco: &Eco) -> licash_wallet::Swap {
    let amount = Msat::sats(120);
    let swapped = eco
        .client
        .swap_from_any(PROVIDER, B, amount, SwapLimits::usual(amount))
        .await;
    swapped.unwrap()
}

#[tokio::test]
async fn a_swap_of_point_locks_from_two_hubs_shows_every_hub_another_point() {
    let eco = points_eco().await;
    eco.third_hub(100).await;
    open_points(&eco, &[A, B, C]).await;
    protect_claims_at_b(&eco);
    let provider = eco.provider();
    let swap = split_swap(&eco).await;
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(held(&eco.client, B), Msat::sats(120));

    let locks = paying_locks(&eco);
    assert_eq!(locks.len(), 2);
    let theirs = provider
        .wallet()
        .locks()
        .unwrap()
        .into_iter()
        .find(|l| Some(&l.id) == swap.theirs.as_ref())
        .unwrap();
    let points = [locks[0].point, locks[1].point, theirs.point];
    assert!(points.iter().all(Option::is_some), "{points:?}");
    assert!(points[0] != points[1] && points[0] != points[2] && points[1] != points[2]);
    let db = rusqlite::Connection::open(eco.dir.path().join("client.sqlite")).unwrap();
    let tweaks: Vec<Option<Vec<u8>>> = db
        .prepare("SELECT tweak FROM lock_parts")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(tweaks.len(), 1);
    assert!(tweaks[0].is_some());

    assert!(provider.step().await.unwrap().is_empty());
    assert_eq!(provider.records(10).unwrap()[0].stage, Stage::Done);
    assert_eq!(eco.part_states(), ["claimed"]);
}

#[tokio::test]
async fn a_swap_one_hub_covers_is_one_lock_and_no_split() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let amount = Msat::sats(30);
    let limits = SwapLimits::usual(amount);
    let swap = eco
        .client
        .swap_from_any(PROVIDER, B, amount, limits)
        .await
        .unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(paying_locks(&eco).len(), 1);
    assert_eq!(recorded_parts(&eco), 0);
    assert!(eco.part_states().is_empty());
}

#[tokio::test]
async fn a_provider_naming_no_parts_gets_the_largest_hub_alone_and_the_swap_is_short() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    eco.desk.without.lock().unwrap().push(swaps::FEATURE_PARTS);
    let amount = Msat::sats(120);
    let e = eco
        .client
        .swap_from_any(PROVIDER, B, amount, SwapLimits::usual(amount))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Insufficient { .. }), "{e}");
    assert!(paying_locks(&eco).is_empty());
    assert_eq!(recorded_parts(&eco), 0);
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(matches!(
        &eco.client.swaps().unwrap()[0].state,
        SwapState::Failed(why) if why.contains("lock was not made")
    ));
}

#[tokio::test]
async fn a_declined_split_swap_has_both_locks_refunded_at_once() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let (before_a, before_c) = (held(&eco.client, A), held(&eco.client, C));
    // The request never reaches the provider: both locks are made.
    eco.desk.fail(swaps::SWAPS, Fault::Lost);
    let amount = Msat::sats(120);
    let e = eco
        .client
        .swap_from_any(PROVIDER, B, amount, SwapLimits::usual(amount))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Pending { .. }), "{e}");
    assert_eq!(paying_locks(&eco).len(), 2);
    let hash = eco.client.swaps().unwrap().remove(0).hash;

    // The provider cannot lock its own leg: it gives the swap up, and the
    // client has each lock refunded without waiting for its expiry.
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let failed = eco.client.follow_swap(&hash).await.unwrap();
    assert!(
        matches!(&failed.state, SwapState::Failed(why) if why.contains("gave the swap up")),
        "{failed:?}"
    );
    for lock in paying_locks(&eco) {
        assert_eq!(lock.state, licash_wallet::LockState::Refunded, "{lock:?}");
    }
    // Each hub kept at most its fee for the lock and for the refund.
    let kept = |url, before: Msat| before - held(&eco.client, url);
    assert!(kept(A, before_a) <= FEE.base + FEE.base);
    assert!(kept(C, before_c) <= FEE.base + FEE.base);
    assert_eq!(held(&eco.client, B), Msat::ZERO);
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Failed);
}

#[tokio::test]
async fn a_split_swap_with_one_lock_made_resumes_and_makes_the_other_after_a_restart() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    // The lock at C never reaches its hub: the process stops there.
    *eco.desk.cut.lock().unwrap() = Some(format!("{C}{}", licash_api::LOCK));
    let amount = Msat::sats(120);
    let e = eco
        .client
        .swap_from_any(PROVIDER, B, amount, SwapLimits::usual(amount))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Pending { .. }), "{e}");
    let locks = paying_locks(&eco);
    assert_eq!(
        locks.iter().map(|l| &l.state).collect::<Vec<_>>(),
        [
            &licash_wallet::LockState::Locked,
            &licash_wallet::LockState::Requested
        ]
    );
    assert_eq!(recorded_parts(&eco), 1);
    assert!(eco.provider().records(10).unwrap().is_empty());
    let hash = eco.client.swaps().unwrap().remove(0).hash;

    *eco.desk.cut.lock().unwrap() = None;
    let client = Client(eco.net.clone(), eco.desk.clone());
    let reopened = Wallet::open(&eco.dir.path().join("client.sqlite"), client).unwrap();
    let resumed = reopened.resume().await.unwrap();
    assert!(resumed.pending.is_empty(), "{resumed:?}");
    let swap = reopened.follow_swap(&hash).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(held(&reopened, B), Msat::sats(120));
    assert!((reopened.locks().unwrap().into_iter())
        .filter(|l| l.payee == eco.provider().wallet().address())
        .all(|l| l.state != licash_wallet::LockState::Requested));
}

#[tokio::test]
async fn a_split_swap_whose_second_lock_its_hub_refuses_has_the_first_released() {
    let eco = Eco::new(200).await;
    eco.third_hub(WINDOW_A).await;
    let before_a = held(&eco.client, A);
    let before_c = held(&eco.client, C);
    // The lock beside the first is sent first, and refused.
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let swap = split_swap(&eco).await;
    assert!(
        matches!(&swap.state, SwapState::Failed(why) if why.contains("a part's")),
        "{swap:?}"
    );
    let locks = paying_locks(&eco);
    let states: Vec<_> = locks.iter().map(|l| (l.hub.as_str(), &l.state)).collect();
    assert!(
        matches!(
            states.as_slice(),
            [
                (A, licash_wallet::LockState::Refunded),
                (C, licash_wallet::LockState::Abandoned(_))
            ]
        ),
        "{states:?}"
    );
    assert!(before_a - held(&eco.client, A) <= FEE.base + FEE.base);
    assert_eq!(held(&eco.client, C), before_c);
    assert!(eco.provider().records(10).unwrap().is_empty());
}
