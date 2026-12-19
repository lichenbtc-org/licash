//! The bridge over a hub in process, paying and paid through a swap
//! provider's fake node: accounts paired and topped up, NWC requests
//! answered within their connections' limits, and payments decided once
//! their locks are.

#[path = "../../hub/tests/chain/mod.rs"]
mod chain;
#[path = "../../hub/tests/mint/mod.rs"]
mod mint;

use std::{sync::Arc, time::Duration};

use axum::{
    body::Body,
    http::{header, Method, Request},
    Router,
};
use http_body_util::BodyExt;
use licash::amount::Msat;
use licash::spend::{lock_hash, ChainProfile};
use licash_api::{
    bridge::{self, Budget, Connect, Period, Permission, Signed, State},
    Fee,
};
use licash_bridge::{nwc, Bridge, Config, Error};
use licash_hub::{Hub, Policy, Timing};
use licash_lightning::fake::{Fake, Outcome};
use licash_swaps::{Provider, ReceiveTerms};
use licash_wallet::{Response, Transport, Wallet};
use nostr::nips::nip47::{
    self, ErrorCode, ListTransactionsRequest, LookupInvoiceRequest, MakeInvoiceRequest,
    Nip47Ciphers, NostrWalletConnectUri, PayInvoiceRequest, ResponseResult, TransactionState,
};
use tower::ServiceExt;

const HUB: &str = "http://hub.test";
const PROVIDER: &str = "http://provider.test";

const TIMING: Timing = Timing {
    window: 144,
    reaction: 2,
    min_depth: 1,
    tx_min_depth: 1,
    max_headers: 4032,
    bury: 6,
    max_lag: 120,
};

/// The hub's router, reached at [`HUB`], and a swap provider's at
/// [`PROVIDER`], if any.
#[derive(Clone)]
struct Local(Router, Option<Router>);

impl Transport for Local {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (app, path) = match (url.strip_prefix(PROVIDER), &self.1) {
            (Some(path), Some(provider)) => (provider.clone(), path.to_owned()),
            _ => (
                self.0.clone(),
                url.strip_prefix(HUB).unwrap_or(url).to_owned(),
            ),
        };
        async move { Ok(call(&app, &path, body).await) }
    }
}

async fn call(app: &Router, path: &str, body: Option<Vec<u8>>) -> Response {
    let request = match body {
        Some(body) => Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body)),
        None => Request::builder().uri(path).body(Body::empty()),
    };
    let response = app.clone().oneshot(request.unwrap()).await.unwrap();
    let status = response.status().as_u16();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Response {
        status,
        body: body.to_vec(),
    }
}

/// Where wallets reach the bridge of [`Net`], its public URL if it is given
/// none: what they sign their requests for.
const BRIDGE: &str = "http://bridge.test";

struct Net {
    /// The hub's API, no Lightning in it.
    app: Router,
    hub: Arc<Hub>,
    seed: std::path::PathBuf,
    /// The node of the bridge's provider, paying and paid for the bridge.
    node: Arc<Fake>,
    /// The provider the bridge pays and is paid through.
    provider: Arc<Provider<Local>>,
    bridge: Arc<Bridge<Local>>,
    pairing: String,
    chain: chain::Chain,
    rounds: tokio::task::JoinHandle<()>,
    dir: tempfile::TempDir,
}

impl Drop for Net {
    fn drop(&mut self) {
        self.rounds.abort();
    }
}

/// The hub's API and `provider`'s, as the bridge reaches them.
fn reaching(app: &Router, provider: &Arc<Provider<Local>>) -> Local {
    let provider = licash_swaps_service::router(provider.clone(), Default::default());
    Local(app.clone(), Some(provider))
}

/// A provider over `node`, its wallet of seed `seed` at the hub holding
/// `stock` sat, charging 2 sat to pay and 1 to receive.
async fn provider_over(
    net: (&Hub, &std::path::Path, &Router),
    (seed, stock): (u8, u64),
    node: &Arc<Fake>,
) -> Provider<Local> {
    let (hub, dir, app) = net;
    let path = dir.join(format!("provider-{seed}.sqlite"));
    let regtest = ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create(&path, &[seed; 32], regtest, Local(app.clone(), None)).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    if stock > 0 {
        let stock = mint::pay(
            hub,
            &dir.join("seed"),
            HUB,
            &wallet.address(),
            Msat::sats(stock),
        );
        wallet.receive(&stock).unwrap();
    }
    let swaps = licash_swaps::Config {
        margin: 6,
        confirm: 4,
        ..licash_swaps::Config::default()
    };
    let receives = ReceiveTerms {
        fee: fee(1),
        min: Msat::sats(1),
        max: Msat::sats(50_000),
        max_open: 100,
    };
    let pays = licash_api::swaps::Lightning {
        node: node.pubkey(),
        fee: fee(2),
        max: Msat::sats(50_000),
        slack: 24,
        notes: Vec::new(),
    };
    Provider::create(wallet, swaps)
        .unwrap()
        .take_receives(node.clone(), receives)
        .unwrap()
        .pay_lightning(node.clone(), pays)
        .unwrap()
}

impl Net {
    /// A hub, and a bridge over a wallet of it, open if `open`.
    async fn new(open: bool) -> Self {
        Self::with(Config {
            open,
            ..Config::default()
        })
        .await
    }

    /// A bridge at a hub, paying and paid through a provider at
    /// [`PROVIDER`] charging 2 sat to pay and 1 to receive, over its own
    /// node.
    async fn with(config: Config) -> Self {
        Self::stocked(config, 500).await
    }

    /// As [`Net::with`], the provider holding `stock` sat at the hub.
    async fn stocked(config: Config, stock: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        Hub::init(&seed, &db).unwrap();
        // 1 sat on a payment in notes.
        let policy = Policy {
            timing: TIMING,
            spend: licash_api::SpendFee {
                base: Msat::sats(1),
            },
            ..Policy::default()
        };
        let hub = Arc::new(Hub::open(&seed, &db, policy).unwrap());
        let mut chain = chain::Chain::new();
        hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
        let app = licash_hub_service::router(hub.clone(), Default::default());
        for _ in 0..3 {
            let block = chain.mine(None).clone();
            hub.observe(chain.height(), &block).unwrap();
        }
        assert!(hub.synced(chain.height(), &chain.tip()).unwrap());

        let node = Arc::new(Fake::new());
        node.tip(chain.height(), chain.tip());
        let at = (hub.as_ref(), dir.path(), &app);
        let provider = Arc::new(provider_over(at, (0x50, stock), &node).await);

        let path = dir.path().join("bridge.sqlite");
        let reaches = reaching(&app, &provider);
        let regtest = ChainProfile::Core30DefaultRegtest;
        let wallet = Wallet::create(&path, &[7; 32], regtest, reaches).unwrap();
        wallet.add_hub(HUB).await.unwrap();
        let pairing = Bridge::init(&wallet).unwrap();
        let config = Config {
            hub: HUB.into(),
            via: Some(PROVIDER.into()),
            relays: vec!["wss://relay.test".into()],
            public_urls: match config.public_urls.is_empty() {
                true => vec![BRIDGE.into()],
                false => config.public_urls,
            },
            ..config
        };
        let bridge = Arc::new(Bridge::open(wallet, config).unwrap());
        // Its provider's offer known.
        bridge.round().await.unwrap();
        // The provider pays and settles as a running one does.
        let rounds = {
            let provider = provider.clone();
            tokio::spawn(async move {
                loop {
                    let _ = provider.follow_invoices().await;
                    let _ = provider.follow_receives().await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
        };
        Self {
            app,
            hub,
            seed,
            node,
            provider,
            bridge,
            pairing,
            chain,
            rounds,
            dir,
        }
    }

    /// Another node pays the bridge's invoice of `hash`, which it claims.
    async fn pay_in(&self, hash: &str) {
        let mut bytes = [0; 32];
        hex::decode_to_slice(hash, &mut bytes).unwrap();
        let cltv = self.node.held_cltv(bytes).unwrap() as u32;
        self.node.pay_held(bytes, self.chain.height() + cltv);
        // Locked to the bridge, claimed, then settled.
        self.provider.follow_receives().await.unwrap();
        self.bridge.round().await.unwrap();
        self.provider.follow_receives().await.unwrap();
        self.bridge.round().await.unwrap();
    }

    /// The owner of [`key`] registered, holding `msat` topped up.
    async fn owner(&self, msat: u64) -> [u8; 32] {
        let owner = key(3);
        self.bridge.register(&owner, Some(&self.pairing)).unwrap();
        if msat > 0 {
            let invoice = self.bridge.top_up(&owner, msat).await.unwrap();
            self.pay_in(&invoice.hash).await;
        }
        owner
    }
}

/// The hub's router and the bridge's, each at its own host.
#[derive(Clone)]
struct Both {
    hub: Router,
    bridge: Router,
    /// Whether the bridge's answers to deposits paid are lost: as a bridge
    /// down once paid would be.
    deaf: Arc<std::sync::atomic::AtomicBool>,
    /// Whether deposits paid never reach the bridge: as one down at once.
    unheard: Arc<std::sync::atomic::AtomicBool>,
}

impl Transport for Both {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let paid = |body: &Option<Vec<u8>>| {
            body.as_ref()
                .is_some_and(|b| String::from_utf8_lossy(b).contains("unlock"))
        };
        let deaf = self.deaf.load(std::sync::atomic::Ordering::SeqCst);
        let lost = deaf && url.ends_with(bridge::DEPOSIT) && paid(&body);
        let unheard = self.unheard.load(std::sync::atomic::Ordering::SeqCst)
            && url.ends_with(bridge::DEPOSIT)
            && paid(&body);
        let (app, path) = match url.strip_prefix(BRIDGE) {
            Some(path) => (self.bridge.clone(), path.to_owned()),
            None => (
                self.hub.clone(),
                url.strip_prefix(HUB).unwrap_or(url).to_owned(),
            ),
        };
        async move {
            if unheard {
                return Err("the bridge is down".into());
            }
            let answered = call(&app, &path, body).await;
            match lost {
                true => Err("the bridge did not answer".into()),
                false => Ok(answered),
            }
        }
    }
}

impl Net {
    /// A wallet of `seed` at the hub, reaching the bridge too, holding
    /// `amount` sat if any.
    async fn user(&self, seed: u8, amount: u64) -> Wallet<Both> {
        let path = self
            .dir
            .path()
            .join(format!("user-{seed}-{}.sqlite", rand_name()));
        let both = Both {
            hub: self.app.clone(),
            bridge: licash_bridge::router(self.bridge.clone()),
            deaf: Arc::default(),
            unheard: Arc::default(),
        };
        let regtest = ChainProfile::Core30DefaultRegtest;
        let wallet = Wallet::create(&path, &[seed; 32], regtest, both).unwrap();
        wallet.add_hub(HUB).await.unwrap();
        if amount > 0 {
            let paid = mint::pay(
                &self.hub,
                &self.seed,
                HUB,
                &wallet.address(),
                Msat::sats(amount),
            );
            wallet.receive(&paid).unwrap();
        }
        wallet
    }
}

/// A fee of `base` sat on each.
fn fee(base: u64) -> Fee {
    Fee {
        base: Msat::sats(base),
        ppm: 0,
    }
}

fn rand_name() -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    N.fetch_add(1, Ordering::SeqCst).to_string()
}

fn secret(n: u8) -> [u8; 32] {
    [n; 32]
}

/// The x-only key of [`secret`] `n`.
fn key(n: u8) -> [u8; 32] {
    let signed = Signed::sign(&secret(n), BRIDGE, "/", 0, String::new()).unwrap();
    signed.key.0.try_into().unwrap()
}

fn connect(permissions: &[Permission], budget: Option<Budget>) -> Connect {
    Connect {
        name: "An app".into(),
        permissions: permissions.to_vec(),
        max_payment: None,
        budget,
        expires_at: None,
    }
}

/// What the bridge answers `request` over `uri`, in `cipher`.
async fn ask(
    net: &Net,
    uri: &NostrWalletConnectUri,
    request: nip47::Request,
    cipher: Nip47Ciphers,
) -> nip47::Response {
    let event = request.to_event(uri, cipher).unwrap();
    let answer = nwc::answer(&net.bridge, &event).await.expect("an answer");
    assert!(answer.tags.event_ids().any(|id| id == event.id));
    nip47::Response::from_event(uri, &answer, cipher).unwrap()
}

fn balance(net: &Net, owner: &[u8; 32]) -> u64 {
    net.bridge.account(owner).unwrap().balance
}

#[tokio::test]
async fn only_the_pairing_code_registers_the_owner_and_hands_the_account_on() {
    let net = Net::new(false).await;
    let (owner, other) = (key(3), key(4));
    let refused = net.bridge.register(&owner, None);
    assert!(
        matches!(refused, Err(Error::Unauthorized(_))),
        "{refused:?}"
    );
    let wrong = net.bridge.register(&owner, Some("0000000000000000"));
    assert!(matches!(wrong, Err(Error::Unauthorized(_))));
    let account = net.bridge.register(&owner, Some(&net.pairing)).unwrap();
    assert_eq!((account.balance, account.connections.len()), (0, 0));
    // Used: none other registers with it, and the owner again is the same.
    assert!(net.bridge.register(&other, Some(&net.pairing)).is_err());
    assert_eq!(net.bridge.pairing(false).unwrap(), None);
    net.bridge.register(&owner, None).unwrap();

    // Topped up, then handed to a new wallet's key with a new code.
    let invoice = net.bridge.top_up(&owner, 10_000).await.unwrap();
    // 10 sat, the hub's 1 sat fee out of it.
    assert_eq!((invoice.amount, invoice.credits), (10_000, 9_000));
    net.pay_in(&invoice.hash).await;
    assert_eq!(balance(&net, &owner), 9_000);
    let code = net.bridge.pairing(true).unwrap().unwrap();
    net.bridge.register(&other, Some(&code)).unwrap();
    assert_eq!(balance(&net, &other), 9_000);
    assert!(matches!(
        net.bridge.account(&owner),
        Err(Error::Unauthorized(_))
    ));
    let status = net.bridge.status().unwrap();
    assert_eq!(
        (status.accounts, status.owed, status.held),
        (1, 9_000, 9_000)
    );
}

#[tokio::test]
async fn an_open_bridge_registers_anyone_within_its_limit() {
    let net = Net::with(Config {
        open: true,
        max_balance: Some(20_000),
        ..Config::default()
    })
    .await;
    let (alice, bob) = (key(3), key(4));
    net.bridge.register(&alice, None).unwrap();
    net.bridge.register(&bob, None).unwrap();
    let invoice = net.bridge.top_up(&alice, 15_000).await.unwrap();
    // Beyond the most an account holds, the invoice still open counted.
    // 14 sat it credits, and 7 sat less the hub's 1.
    let refused = net.bridge.top_up(&alice, 7_000).await;
    assert!(matches!(refused, Err(Error::Quota(_))), "{refused:?}");
    net.pay_in(&invoice.hash).await;
    assert_eq!((balance(&net, &alice), balance(&net, &bob)), (14_000, 0));
}

/// The hub's router, each request with a body held until a second one
/// comes, or a while: requests made at once reach it at once.
#[derive(Clone)]
struct Gated(Local, Arc<(std::sync::Mutex<usize>, tokio::sync::Notify)>);

impl Transport for Gated {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (this, url) = (self.clone(), url.to_owned());
        async move {
            if body.is_some() {
                let (count, both) = &*this.1;
                let notified = both.notified();
                let arrived = {
                    let mut count = count.lock().unwrap();
                    *count += 1;
                    *count
                };
                if arrived >= 2 {
                    both.notify_waiters();
                } else {
                    let _ = tokio::time::timeout(Duration::from_millis(500), notified).await;
                }
            }
            this.0.request(&url, body).await
        }
    }
}

/// What runs as the next request is made, once armed.
type Hook = Arc<std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// The hub's router, running a hook, once armed, as the next request is
/// made: something else happening while the bridge waits on its hub.
#[derive(Clone)]
struct Hooked(Local, Hook);

impl Transport for Hooked {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let hook = self.1.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        self.0.request(url, body)
    }
}

/// The hub's router and its provider's, the provider unavailable to make
/// invoices: as one down would be.
#[derive(Clone)]
struct ReceivesDown(Local);

impl Transport for ReceivesDown {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let receives = format!("{PROVIDER}{}", licash_api::swaps::RECEIVES);
        let down = (url == receives && body.is_some()).then(|| {
            let problem = licash_api::Problem::new(licash_api::Code::Unavailable, "down");
            Response {
                status: 503,
                body: serde_json::to_vec(&problem).unwrap(),
            }
        });
        let asked = self.0.request(url, body);
        async move {
            match down {
                Some(down) => Ok(down),
                None => asked.await,
            }
        }
    }
}

/// An invoice its provider failed to make is forgotten by the bridge's
/// wallet, never handed out: failures, counted by no cap of the bridge,
/// leave it nothing to keep or follow. One made is kept.
#[tokio::test]
async fn an_invoice_its_provider_failed_to_make_is_forgotten() {
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let path = net.dir.path().join("bridge.sqlite");
    let reaches = ReceivesDown(reaching(&net.app, &net.provider));
    let down = Bridge::open(
        Wallet::open(&path, reaches).unwrap(),
        net.bridge.config().clone(),
    )
    .unwrap();
    down.round().await.unwrap();
    let before = net.bridge.wallet().invoices().unwrap().len();
    for _ in 0..3 {
        let failed = down.top_up(&owner, 10_000).await;
        assert!(matches!(failed, Err(Error::Pending(_))), "{failed:?}");
    }
    assert_eq!(down.wallet().invoices().unwrap().len(), before);
    let made = net.bridge.top_up(&owner, 10_000).await.unwrap();
    let invoices = net.bridge.wallet().invoices().unwrap();
    assert_eq!(invoices.len(), before + 1);
    assert_eq!(invoices[0].hash, made.hash);
    // One made is never forgotten so.
    let wallet = net.bridge.wallet();
    assert!(!wallet.forget_unmade_invoice(&made.hash).await.unwrap());
    assert_eq!(wallet.invoices().unwrap().len(), before + 1);
}

/// An account handed over while a withdrawal of its key before is being
/// quoted pays nothing for that key: the key is checked again as the
/// payment takes its amount. Its connections still pay for it.
#[tokio::test]
async fn a_withdrawal_under_way_as_the_account_is_handed_over_pays_nothing() {
    let net = Net::new(false).await;
    let (owner, other) = (key(3), key(4));
    net.owner(50_000).await;
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Pay], None))
        .unwrap();
    let code = net.bridge.pairing(true).unwrap().unwrap();
    let path = net.dir.path().join("bridge.sqlite");
    let hook = Arc::new(std::sync::Mutex::new(None));
    let reaches = Hooked(reaching(&net.app, &net.provider), hook.clone());
    let hooked = Bridge::open(
        Wallet::open(&path, reaches).unwrap(),
        net.bridge.config().clone(),
    )
    .unwrap();
    // Its provider's offer known, then handed over as the fee is quoted.
    hooked.round().await.unwrap();
    let bridge = net.bridge.clone();
    *hook.lock().unwrap() = Some(Box::new(move || {
        bridge.register(&other, Some(&code)).unwrap();
    }));
    let invoice = net.node.invoice(10_000, [21; 32], 18, Outcome::Hang);
    let withdraw = bridge::Withdraw {
        invoice,
        max_fee: None,
    };
    let refused = hooked.withdraw(&owner, &withdraw).await;
    assert!(
        matches!(refused, Err(Error::Unauthorized(_))),
        "{refused:?}"
    );
    assert!(hook.lock().unwrap().is_none(), "handed over meanwhile");
    assert_eq!(balance(&net, &other), 49_000);
    assert_eq!(net.bridge.account(&other).unwrap().activity.len(), 1);
    assert!(net.node.sent().is_empty());
    // The connection made before pays for the account still.
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let preimage = [22; 32];
    let request = net
        .node
        .invoice(20_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: request,
        amount: None,
    });
    let paid = ask(&net, &uri, pay, Nip47Ciphers::NIP44V2).await;
    assert!(
        matches!(paid.result, Some(ResponseResult::PayInvoice(_))),
        "{paid:?}"
    );
    assert_eq!(balance(&net, &other), 49_000 - 22_000);
}

/// Invoices asked at once are admitted within the most an account holds,
/// as one after the other: the second waits for none of the first's round
/// trips to its hub to be counted.
#[tokio::test]
async fn invoices_asked_at_once_are_admitted_within_the_most_an_account_holds() {
    let net = Net::with(Config {
        max_balance: Some(50_000),
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    let path = net.dir.path().join("bridge.sqlite");
    let gate = Arc::new((std::sync::Mutex::new(0), tokio::sync::Notify::new()));
    let reaches = reaching(&net.app, &net.provider);
    let wallet = Wallet::open(&path, Gated(reaches, gate.clone())).unwrap();
    let gated = Bridge::open(wallet, net.bridge.config().clone()).unwrap();
    // Its provider's offer known, then the two asked at once.
    gated.round().await.unwrap();
    *gate.0.lock().unwrap() = 0;
    let (one, two) = tokio::join!(gated.top_up(&owner, 30_000), gated.top_up(&owner, 30_000));
    let refused = [&one, &two]
        .into_iter()
        .filter(|r| matches!(r, Err(Error::Quota(_))))
        .count();
    assert_eq!(
        (refused, one.is_ok() || two.is_ok()),
        (1, true),
        "{one:?} {two:?}"
    );
    // Refused, it no longer counts; recorded, the other counts what it
    // credits, 29 sat, the hub's 1 sat less: 19 more fit, 3 then do not.
    gated.top_up(&owner, 20_000).await.unwrap();
    let over = gated.top_up(&owner, 3_000).await;
    assert!(matches!(over, Err(Error::Quota(_))), "{over:?}");
}

/// What a payment under way took from an account may come back to it,
/// should it fail: counted toward the most it holds, as an open invoice.
#[tokio::test]
async fn a_payment_under_way_counts_toward_the_most_an_account_holds() {
    let net = Net::with(Config {
        max_balance: Some(50_000),
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    let request = net.node.invoice(30_000, [12; 32], 18, Outcome::Hang);
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    db.execute(
        "INSERT INTO bridge_payments (hash, account, connection, invoice, amount, reserved,
            state, started_at, created_at)
         VALUES (?1, 1, NULL, ?2, 30000, 30000, 'pending', ?3, ?3)",
        rusqlite::params![[12u8; 32], request, licash_store::now()],
    )
    .unwrap();
    let refused = net.bridge.top_up(&owner, 30_000).await;
    assert!(matches!(refused, Err(Error::Quota(_))), "{refused:?}");
    net.bridge.top_up(&owner, 20_000).await.unwrap();
}

/// A connection that may pay is never unlimited unless its owner says so:
/// without a budget it gets 10,000 sat a week; one that only receives has
/// none to spend; a budget asked for is kept, `Never` included.
#[tokio::test]
async fn a_paying_connection_without_a_budget_gets_ten_thousand_sat_a_week() {
    let net = Net::new(false).await;
    let owner = net.owner(50_000).await;
    let budget_of = |permissions: &[Permission], budget| {
        net.bridge
            .connect(&owner, &connect(permissions, budget))
            .unwrap()
            .connection
            .budget
    };
    let default = Budget {
        amount: 10_000_000,
        period: Period::Weekly,
    };
    assert_eq!(bridge::DEFAULT_BUDGET, default);
    assert_eq!(budget_of(&[Permission::Pay], None), Some(default));
    assert_eq!(
        budget_of(&[Permission::Pay, Permission::Receive], None),
        Some(default)
    );
    assert_eq!(budget_of(&[Permission::Receive], None), None);
    let own = Budget {
        amount: 5_000,
        period: Period::Monthly,
    };
    assert_eq!(budget_of(&[Permission::Pay], Some(own)), Some(own));
    let unlimited = Budget {
        amount: 1,
        period: Period::Never,
    };
    assert_eq!(
        budget_of(&[Permission::Pay], Some(unlimited)),
        Some(unlimited)
    );
    // Kept as made.
    let listed = &net.bridge.account(&owner).unwrap().connections;
    assert_eq!(
        listed.iter().filter(|c| c.budget == Some(default)).count(),
        2
    );
}

#[tokio::test]
async fn nwc_pays_within_its_connections_budget_in_either_cipher() {
    let net = Net::new(false).await;
    let owner = net.owner(50_000).await;
    assert_eq!(balance(&net, &owner), 49_000);
    let budget = Budget {
        amount: 30_000,
        period: Period::Daily,
    };
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Pay], Some(budget)))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    assert_eq!(uri.public_key, net.bridge.keys().public_key());
    let client = nostr::prelude::Keys::new(uri.secret.clone()).public_key();
    assert_eq!(client.to_hex(), connected.connection.key);

    // What it serves, in either cipher.
    for cipher in [Nip47Ciphers::NIP44V2, Nip47Ciphers::NIP04] {
        let info = ask(&net, &uri, nip47::Request::get_info(), cipher).await;
        let Some(ResponseResult::GetInfo(info)) = info.result else {
            panic!("{info:?}");
        };
        assert!(info.methods.contains(&nip47::Method::PayInvoice));
        assert!(!info.methods.contains(&nip47::Method::MakeInvoice));
        assert_eq!(info.network.as_deref(), Some("regtest"));
    }

    let preimage = [5; 32];
    let request = net
        .node
        .invoice(20_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: request.clone(),
        amount: None,
    });
    let paid = ask(&net, &uri, pay.clone(), Nip47Ciphers::NIP44V2).await;
    let Some(ResponseResult::PayInvoice(paid)) = paid.result else {
        panic!("{paid:?}");
    };
    assert_eq!(paid.preimage, hex::encode(preimage));
    assert_eq!(paid.fees_paid, Some(2_000));
    assert_eq!(balance(&net, &owner), 49_000 - 22_000);
    // Asked again: the same payment, paid once.
    let again = ask(&net, &uri, pay, Nip47Ciphers::NIP04).await;
    assert!(matches!(again.result, Some(ResponseResult::PayInvoice(_))));
    assert_eq!(net.node.sent().len(), 1);
    assert_eq!(balance(&net, &owner), 27_000);

    // Beyond the budget: 22 of 30 spent.
    let other = net.node.invoice(7_000, [8; 32], 18, Outcome::Hang);
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: other,
        amount: None,
    });
    let refused = ask(&net, &uri, pay, Nip47Ciphers::NIP44V2).await;
    assert_eq!(refused.error.unwrap().code, ErrorCode::QuotaExceeded);
    assert_eq!(net.node.sent().len(), 1);
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(account.connections[0].spent, 22_000);
    assert_eq!(account.activity.len(), 2);

    let balance_ = ask(
        &net,
        &uri,
        nip47::Request::get_balance(),
        Nip47Ciphers::NIP04,
    )
    .await;
    let Some(ResponseResult::GetBalance(b)) = balance_.result else {
        panic!("{balance_:?}");
    };
    assert_eq!(b.balance, 8_000);

    // Revoked: refused.
    net.bridge
        .revoke(&owner, &connected.connection.key)
        .unwrap();
    let refused = ask(
        &net,
        &uri,
        nip47::Request::get_balance(),
        Nip47Ciphers::NIP44V2,
    )
    .await;
    assert_eq!(refused.error.unwrap().code, ErrorCode::Unauthorized);
}

/// A `pay_invoice` of an invoice still being paid after the minute a
/// withdrawal waits is answered with the proof once it settles, not with
/// an error its client takes for a failure.
#[tokio::test]
async fn nwc_pay_invoice_waits_past_a_minute_and_answers_with_the_proof() {
    let net = Net::new(false).await;
    let owner = net.owner(50_000).await;
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Pay], None))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let preimage = [9; 32];
    let hash = lock_hash(&preimage);
    let request = net.node.invoice(20_000, hash, 18, Outcome::Hang);
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: request,
        amount: None,
    });
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let settles = async {
        tokio::time::sleep(Duration::from_secs(150)).await;
        net.node.resolve(hash, Outcome::Pay(preimage));
    };
    let (paid, ()) = tokio::join!(ask(&net, &uri, pay, Nip47Ciphers::NIP44V2), settles);
    let Some(ResponseResult::PayInvoice(paid)) = paid.result else {
        panic!("{paid:?}");
    };
    assert_eq!(paid.preimage, hex::encode(preimage));
    assert_eq!(paid.fees_paid, Some(2_000));
    assert!(started.elapsed() >= Duration::from_secs(150));
    assert_eq!(balance(&net, &owner), 49_000 - 22_000);
}

/// A payment still under way after the longest an NWC `pay_invoice` waits
/// is answered with an error that is not a failure, saying to look it up
/// later, where it is found once it settles.
#[tokio::test]
async fn nwc_pay_invoice_still_under_way_after_ten_minutes_says_to_look_it_up() {
    let net = Net::new(false).await;
    let owner = net.owner(50_000).await;
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Pay], None))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let preimage = [10; 32];
    let hash = lock_hash(&preimage);
    let request = net.node.invoice(20_000, hash, 18, Outcome::Hang);
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: request.clone(),
        amount: None,
    });
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let answered = ask(&net, &uri, pay, Nip47Ciphers::NIP44V2).await;
    assert!(started.elapsed() >= licash_bridge::NWC_PAY_WAIT);
    let error = answered.error.expect("an error");
    assert_eq!(error.code, ErrorCode::Other);
    assert!(
        error.message.contains("lookup_invoice"),
        "{}",
        error.message
    );

    let lookup = |hash: [u8; 32]| {
        nip47::Request::lookup_invoice(LookupInvoiceRequest {
            payment_hash: Some(hex::encode(hash)),
            invoice: None,
        })
    };
    let state = |answer: nip47::Response| match answer.result {
        Some(ResponseResult::LookupInvoice(found)) => found,
        other => panic!("{other:?}"),
    };
    let found = state(ask(&net, &uri, lookup(hash), Nip47Ciphers::NIP44V2).await);
    assert_eq!(found.state, Some(TransactionState::Pending));
    net.node.resolve(hash, Outcome::Pay(preimage));
    net.provider.follow_invoices().await.unwrap();
    net.bridge.round().await.unwrap();
    let found = state(ask(&net, &uri, lookup(hash), Nip47Ciphers::NIP44V2).await);
    assert_eq!(found.state, Some(TransactionState::Settled));
    assert_eq!(found.preimage, Some(hex::encode(preimage)));
}

/// A payment started again once it failed: its connection's budget still
/// counts what the failed attempt cost, as its account paid it.
#[tokio::test]
async fn a_failed_attempt_still_counts_toward_its_connections_budget() {
    let net = Net::new(false).await;
    let owner = net.owner(50_000).await;
    let budget = Budget {
        amount: 30_000,
        period: Period::Daily,
    };
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Pay], Some(budget)))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let mut client = [0u8; 32];
    hex::decode_to_slice(&connected.connection.key, &mut client).unwrap();
    let preimage = [5; 32];
    let request = net
        .node
        .invoice(20_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    // An attempt of it by this connection, failed at a cost of 5 sat.
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    db.execute(
        "INSERT INTO bridge_payments (hash, account, connection, invoice, amount, reserved,
            state, failure, started_at, created_at, settled_at)
         VALUES (?1, 1, ?2, ?3, 20000, 5000, 'failed', 'no route', ?4, ?4, ?4)",
        rusqlite::params![lock_hash(&preimage), client, request, licash_store::now()],
    )
    .unwrap();
    let spent = |net: &Net| net.bridge.account(&owner).unwrap().connections[0].spent;
    assert_eq!(spent(&net), 5_000);
    let pay = |invoice: String| {
        nip47::Request::pay_invoice(PayInvoiceRequest {
            id: None,
            invoice,
            amount: None,
        })
    };
    let paid = ask(&net, &uri, pay(request), Nip47Ciphers::NIP44V2).await;
    assert!(
        matches!(paid.result, Some(ResponseResult::PayInvoice(_))),
        "{paid:?}"
    );
    // The failed attempt's 5 sat, and this one's 22.
    assert_eq!(spent(&net), 27_000);
    // 6 sat with fees: beyond the 3 left.
    let other = net.node.invoice(4_000, [8; 32], 18, Outcome::Hang);
    let refused = ask(&net, &uri, pay(other), Nip47Ciphers::NIP44V2).await;
    assert_eq!(refused.error.unwrap().code, ErrorCode::QuotaExceeded);
}

#[tokio::test]
async fn a_receiving_connection_makes_invoices_and_pays_none() {
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Receive], None))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let make = nip47::Request::make_invoice(MakeInvoiceRequest {
        amount: 21_000,
        description: Some("A zap".into()),
        description_hash: None,
        expiry: None,
    });
    let made = ask(&net, &uri, make, Nip47Ciphers::NIP04).await;
    let Some(ResponseResult::MakeInvoice(made)) = made.result else {
        panic!("{made:?}");
    };
    let invoice: lightning_invoice::Bolt11Invoice = made.invoice.parse().unwrap();
    assert_eq!(invoice.amount_milli_satoshis(), Some(21_000));
    let hash = made.payment_hash.unwrap();
    let lookup = nip47::Request::lookup_invoice(LookupInvoiceRequest {
        payment_hash: Some(hash.clone()),
        invoice: None,
    });
    let open = ask(&net, &uri, lookup.clone(), Nip47Ciphers::NIP44V2).await;
    let Some(ResponseResult::LookupInvoice(open)) = open.result else {
        panic!("{open:?}");
    };
    assert_eq!(open.state, Some(TransactionState::Pending));

    net.pay_in(&hash).await;
    let settled = ask(&net, &uri, lookup, Nip47Ciphers::NIP44V2).await;
    let Some(ResponseResult::LookupInvoice(settled)) = settled.result else {
        panic!("{settled:?}");
    };
    assert_eq!(settled.state, Some(TransactionState::Settled));
    assert_eq!(settled.description.as_deref(), Some("A zap"));
    assert_eq!(balance(&net, &owner), 20_000);

    // Paying: refused before anything is held.
    let preimage = [6; 32];
    let request = net
        .node
        .invoice(1_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: request,
        amount: None,
    });
    let refused = ask(&net, &uri, pay, Nip47Ciphers::NIP44V2).await;
    assert_eq!(refused.error.unwrap().code, ErrorCode::Restricted);
    assert!(net.node.sent().is_empty());
    assert_eq!(balance(&net, &owner), 20_000);
}

/// A connection reads what it made and no more: not what the owner or
/// another connection paid or invoiced, nor their proofs.
#[tokio::test]
async fn a_connection_lists_and_looks_up_only_its_own_payments_and_invoices() {
    let net = Net::new(false).await;
    let owner = net.owner(80_000).await;
    let both = [Permission::Pay, Permission::Receive];
    let mut uris = Vec::new();
    for _ in 0..2 {
        let connected = net.bridge.connect(&owner, &connect(&both, None)).unwrap();
        uris.push(NostrWalletConnectUri::parse(&connected.uri).unwrap());
    }
    let (a, b) = (&uris[0], &uris[1]);
    let pay = |invoice: String| {
        nip47::Request::pay_invoice(PayInvoiceRequest {
            id: None,
            invoice,
            amount: None,
        })
    };
    let owners_topup = net.bridge.account(&owner).unwrap().activity[0].hash.clone();

    let owners = [7; 32];
    let request = net
        .node
        .invoice(10_000, lock_hash(&owners), 18, Outcome::Pay(owners));
    let withdraw = bridge::Withdraw {
        invoice: request,
        max_fee: None,
    };
    let withdrawn = net.bridge.withdraw(&owner, &withdraw).await.unwrap();
    assert_eq!(withdrawn.state, State::Settled);
    let owners_payment = hex::encode(lock_hash(&owners));

    let preimage = [5; 32];
    let request = net
        .node
        .invoice(10_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    let paid = ask(&net, a, pay(request), Nip47Ciphers::NIP44V2).await;
    assert!(matches!(paid.result, Some(ResponseResult::PayInvoice(_))));
    let a_payment = hex::encode(lock_hash(&preimage));
    let make = |amount| {
        nip47::Request::make_invoice(MakeInvoiceRequest {
            amount,
            description: None,
            description_hash: None,
            expiry: None,
        })
    };
    let hash_of = |answer: nip47::Response| match answer.result {
        Some(ResponseResult::MakeInvoice(made)) => made.payment_hash.unwrap(),
        other => panic!("{other:?}"),
    };
    let a_invoice = hash_of(ask(&net, a, make(3_000), Nip47Ciphers::NIP44V2).await);
    let b_invoice = hash_of(ask(&net, b, make(4_000), Nip47Ciphers::NIP44V2).await);

    let listed = |answer: nip47::Response| match answer.result {
        Some(ResponseResult::ListTransactions(listed)) => listed,
        other => panic!("{other:?}"),
    };
    let list = || {
        nip47::Request::list_transactions(ListTransactionsRequest {
            unpaid: Some(true),
            ..Default::default()
        })
    };
    let mut seen: Vec<_> = listed(ask(&net, a, list(), Nip47Ciphers::NIP44V2).await)
        .into_iter()
        .map(|t| t.payment_hash)
        .collect();
    seen.sort();
    let mut expected = vec![a_payment.clone(), a_invoice.clone()];
    expected.sort();
    assert_eq!(seen, expected);
    let proofs: Vec<_> = listed(ask(&net, a, list(), Nip47Ciphers::NIP04).await)
        .into_iter()
        .filter_map(|t| t.preimage)
        .collect();
    assert_eq!(proofs, [hex::encode(preimage)]);
    let seen: Vec<_> = listed(ask(&net, b, list(), Nip47Ciphers::NIP44V2).await)
        .into_iter()
        .map(|t| t.payment_hash)
        .collect();
    assert_eq!(seen, std::slice::from_ref(&b_invoice));

    let lookup = |hash: &str| {
        nip47::Request::lookup_invoice(LookupInvoiceRequest {
            payment_hash: Some(hash.to_owned()),
            invoice: None,
        })
    };
    for own in [&a_payment, &a_invoice] {
        let found = ask(&net, a, lookup(own), Nip47Ciphers::NIP44V2).await;
        assert!(matches!(
            found.result,
            Some(ResponseResult::LookupInvoice(_))
        ));
    }
    for (asker, hash) in [
        (b, &a_payment),
        (b, &a_invoice),
        (a, &b_invoice),
        (a, &owners_payment),
        (a, &owners_topup),
        (b, &owners_payment),
    ] {
        let refused = ask(&net, asker, lookup(hash), Nip47Ciphers::NIP44V2).await;
        assert!(refused.result.is_none(), "{refused:?}");
        assert_eq!(refused.error.unwrap().code, ErrorCode::NotFound);
    }
}

/// An invoice paid already, or being paid, is answered as its payment
/// stands to the connection that pays it alone, and to the owner: another
/// connection, or one asking what the owner paid, is refused at once,
/// shown no proof and charged nothing.
#[tokio::test]
async fn a_connection_paying_an_invoice_paid_otherwise_is_refused_its_proof() {
    let net = Net::new(false).await;
    let owner = net.owner(80_000).await;
    let mut uris = Vec::new();
    for _ in 0..2 {
        let connected = net
            .bridge
            .connect(&owner, &connect(&[Permission::Pay], None))
            .unwrap();
        uris.push(NostrWalletConnectUri::parse(&connected.uri).unwrap());
    }
    let (a, b) = (&uris[0], &uris[1]);
    let pay = |invoice: &String| {
        nip47::Request::pay_invoice(PayInvoiceRequest {
            id: None,
            invoice: invoice.clone(),
            amount: None,
        })
    };
    let refused = |answer: nip47::Response| {
        assert!(answer.result.is_none(), "{answer:?}");
        let error = answer.error.unwrap();
        assert_eq!(error.code, ErrorCode::Restricted, "{}", error.message);
        assert!(
            error.message.contains("another connection"),
            "{}",
            error.message
        );
    };
    let withdraw = |invoice: &String| bridge::Withdraw {
        invoice: invoice.clone(),
        max_fee: None,
    };

    let owners = [7; 32];
    let owners_request = net
        .node
        .invoice(10_000, lock_hash(&owners), 18, Outcome::Pay(owners));
    let withdrawn = net
        .bridge
        .withdraw(&owner, &withdraw(&owners_request))
        .await;
    assert_eq!(withdrawn.unwrap().state, State::Settled);
    let preimage = [5; 32];
    let a_request = net
        .node
        .invoice(10_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    let paid = ask(&net, a, pay(&a_request), Nip47Ciphers::NIP44V2).await;
    let Some(ResponseResult::PayInvoice(paid)) = paid.result else {
        panic!("{paid:?}");
    };
    assert_eq!(paid.preimage, hex::encode(preimage));

    let before = (balance(&net, &owner), net.node.sent().len());
    for (asker, request) in [(b, &a_request), (b, &owners_request), (a, &owners_request)] {
        refused(ask(&net, asker, pay(request), Nip47Ciphers::NIP44V2).await);
    }
    // Its own again, and the owner: the same payment, paid once.
    let again = ask(&net, a, pay(&a_request), Nip47Ciphers::NIP04).await;
    let Some(ResponseResult::PayInvoice(again)) = again.result else {
        panic!("{again:?}");
    };
    assert_eq!(again.preimage, hex::encode(preimage));
    let owners_view = net.bridge.withdraw(&owner, &withdraw(&a_request)).await;
    assert_eq!(owners_view.unwrap().preimage, Some(hex::encode(preimage)));
    assert_eq!((balance(&net, &owner), net.node.sent().len()), before);

    // Being paid by one: the other is refused at once, not kept waiting.
    let request = net.node.invoice(10_000, [11; 32], 18, Outcome::Hang);
    tokio::time::pause();
    let under_way = ask(&net, a, pay(&request), Nip47Ciphers::NIP44V2).await;
    assert_eq!(under_way.error.unwrap().code, ErrorCode::Other);
    let started = tokio::time::Instant::now();
    refused(ask(&net, b, pay(&request), Nip47Ciphers::NIP44V2).await);
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// What a connection asks the balance of is what it may still spend: the
/// lower of its account's and its budget's left. One that only receives
/// is not told, nor offered it.
#[tokio::test]
async fn a_connections_balance_is_what_it_may_still_spend() {
    let net = Net::new(false).await;
    let owner = net.owner(50_000).await;
    let ask_balance = |uri: NostrWalletConnectUri| {
        let net = &net;
        async move {
            let answer = ask(
                net,
                &uri,
                nip47::Request::get_balance(),
                Nip47Ciphers::NIP44V2,
            )
            .await;
            match answer.result {
                Some(ResponseResult::GetBalance(b)) => Ok(b.balance),
                _ => Err(answer.error.unwrap().code),
            }
        }
    };
    let uri_of = |permissions: &[Permission], budget| {
        let connected = net
            .bridge
            .connect(&owner, &connect(permissions, budget))
            .unwrap();
        NostrWalletConnectUri::parse(&connected.uri).unwrap()
    };
    let budget = |amount| Budget {
        amount,
        period: Period::Daily,
    };
    assert_eq!(
        ask_balance(uri_of(&[Permission::Pay], Some(budget(30_000)))).await,
        Ok(30_000)
    );
    assert_eq!(
        ask_balance(uri_of(&[Permission::Pay], Some(budget(90_000)))).await,
        Ok(49_000)
    );
    assert_eq!(
        ask_balance(uri_of(&[Permission::Pay], None)).await,
        Ok(49_000)
    );

    let receiving = uri_of(&[Permission::Receive], None);
    assert_eq!(
        ask_balance(receiving.clone()).await,
        Err(ErrorCode::Restricted)
    );
    let info = ask(
        &net,
        &receiving,
        nip47::Request::get_info(),
        Nip47Ciphers::NIP44V2,
    )
    .await;
    let Some(ResponseResult::GetInfo(info)) = info.result else {
        panic!("{info:?}");
    };
    assert!(!info.methods.contains(&nip47::Method::GetBalance));
    assert!(info.methods.contains(&nip47::Method::LookupInvoice));
    assert!(info.methods.contains(&nip47::Method::ListTransactions));
    let paying = uri_of(&[Permission::Pay], None);
    let info = ask(
        &net,
        &paying,
        nip47::Request::get_info(),
        Nip47Ciphers::NIP44V2,
    )
    .await;
    let Some(ResponseResult::GetInfo(info)) = info.result else {
        panic!("{info:?}");
    };
    assert!(info.methods.contains(&nip47::Method::GetBalance));
}

/// An invoice asked over NWC says at most [`nwc::MAX_DESCRIPTION`] bytes:
/// one saying more is refused before anything is asked of the provider.
#[tokio::test]
async fn an_invoice_describing_too_much_is_refused_unmade() {
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Receive], None))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let make = |description: String| {
        nip47::Request::make_invoice(MakeInvoiceRequest {
            amount: 21_000,
            description: Some(description),
            description_hash: None,
            expiry: None,
        })
    };
    let long = "a".repeat(nwc::MAX_DESCRIPTION + 1);
    let refused = ask(&net, &uri, make(long), Nip47Ciphers::NIP44V2).await;
    assert_eq!(refused.error.unwrap().code, ErrorCode::Other);
    assert!(net.bridge.account(&owner).unwrap().activity.is_empty());
    let most = "a".repeat(nwc::MAX_DESCRIPTION);
    let made = ask(&net, &uri, make(most), Nip47Ciphers::NIP44V2).await;
    assert!(
        matches!(made.result, Some(ResponseResult::MakeInvoice(_))),
        "{made:?}"
    );
}

/// A round forgets the invoices that expired unpaid more than
/// [`licash_bridge::FORGET_EXPIRED`] ago, and keeps the rest: those paid,
/// pending, or expired since.
#[tokio::test]
async fn a_round_forgets_invoices_expired_unpaid_long_ago() {
    let net = Net::new(false).await;
    // Account 1.
    net.owner(0).await;
    let now = licash_store::now();
    let long_ago = now - licash_bridge::FORGET_EXPIRED.as_secs() as i64 - 60;
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    let invoices = [
        ([1u8; 32], "expired", long_ago),
        ([2; 32], "expired", now - 60),
        ([3; 32], "settled", long_ago),
        ([4; 32], "pending", now + 3_600),
    ];
    for (hash, state, expires_at) in invoices {
        db.execute(
            "INSERT INTO bridge_invoices (hash, account, invoice, amount, credits, state,
                created_at, expires_at)
             VALUES (?1, 1, 'lnbc', 1000, 0, ?2, ?3, ?3)",
            rusqlite::params![hash, state, expires_at],
        )
        .unwrap();
    }
    net.bridge.round().await.unwrap();
    let mut kept = db
        .prepare("SELECT hash FROM bridge_invoices ORDER BY hash")
        .unwrap();
    let kept: Vec<[u8; 32]> = kept
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(kept, [[2; 32], [3; 32], [4; 32]]);
}

#[tokio::test]
async fn a_failed_payment_gives_its_hold_back() {
    let net = Net::new(false).await;
    let owner = net.owner(30_000).await;
    let failing = net
        .node
        .invoice(10_000, [9; 32], 18, Outcome::Fail("no route".into()));
    let withdraw = bridge::Withdraw {
        invoice: failing,
        max_fee: None,
    };
    // Through a provider, its lock is released and refunded at once.
    let failing = net.bridge.withdraw(&owner, &withdraw).await.unwrap();
    assert_eq!(failing.state, State::Failed, "{failing:?}");
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(account.activity[0].state, State::Failed);
    assert_eq!(balance(&net, &owner), 29_000);
    // More than it holds: refused, nothing held.
    let big = net.node.invoice(40_000, [10; 32], 18, Outcome::Hang);
    let refused = net
        .bridge
        .withdraw(
            &owner,
            &bridge::Withdraw {
                invoice: big,
                max_fee: None,
            },
        )
        .await;
    assert!(
        matches!(refused, Err(Error::Insufficient(_))),
        "{refused:?}"
    );
    assert_eq!(balance(&net, &owner), 29_000);
}

/// A payment that failed holds nothing: another account may pay its invoice
/// at once, while one under way or paid stays with its account.
#[tokio::test]
async fn a_failed_payment_leaves_its_invoice_to_any_account() {
    let net = Net::with(Config {
        open: true,
        ..Config::default()
    })
    .await;
    let (alice, bob) = (key(3), key(4));
    for who in [&alice, &bob] {
        net.bridge.register(who, None).unwrap();
        let invoice = net.bridge.top_up(who, 30_000).await.unwrap();
        net.pay_in(&invoice.hash).await;
    }
    let preimage = [31; 32];
    let hash = lock_hash(&preimage);
    let request = net
        .node
        .invoice(10_000, hash, 18, Outcome::Fail("no route".into()));
    let withdraw = bridge::Withdraw {
        invoice: request,
        max_fee: None,
    };
    let failing = net.bridge.withdraw(&alice, &withdraw).await.unwrap();
    assert_eq!(failing.state, State::Failed, "{failing:?}");
    assert_eq!(
        net.bridge.account(&alice).unwrap().activity[0].state,
        State::Failed
    );
    assert_eq!(balance(&net, &alice), 29_000);

    // Bob may try it: the provider declines a hash it swapped before, so it
    // fails again, now as his payment, holding nothing of his.
    let tried = net.bridge.withdraw(&bob, &withdraw).await.unwrap();
    assert_eq!(tried.state, State::Failed, "{tried:?}");
    assert_eq!(balance(&net, &bob), 29_000);
    // Alice's balance is as her failure left it. The payment is Bob's now:
    // it is gone from her activity, and shows in his.
    assert_eq!(balance(&net, &alice), 29_000);
    let shown = |who: &[u8; 32]| {
        let account = net.bridge.account(who).unwrap();
        account.activity.iter().any(|a| a.hash == hex::encode(hash))
    };
    assert!(!shown(&alice));
    assert!(shown(&bob));
    // Failed again, it is free to whoever asks next.
    let again = net.bridge.withdraw(&alice, &withdraw).await;
    assert!(!matches!(again, Err(Error::Restricted(_))), "{again:?}");
    assert!(shown(&alice));
    assert!(!shown(&bob));
}

#[tokio::test]
async fn a_payment_under_way_stays_with_its_account() {
    let net = Net::with(Config {
        open: true,
        ..Config::default()
    })
    .await;
    let (alice, bob) = (key(3), key(4));
    for who in [&alice, &bob] {
        net.bridge.register(who, None).unwrap();
        let invoice = net.bridge.top_up(who, 30_000).await.unwrap();
        net.pay_in(&invoice.hash).await;
    }
    let request = net.node.invoice(10_000, [32; 32], 18, Outcome::Hang);
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    let alices: i64 = db
        .query_row(
            "SELECT id FROM bridge_accounts WHERE key = ?1",
            [alice],
            |r| r.get(0),
        )
        .unwrap();
    db.execute(
        "INSERT INTO bridge_payments (hash, account, connection, invoice, amount, reserved,
            state, started_at, created_at)
         VALUES (?1, ?2, NULL, ?3, 10000, 0, 'pending', ?4, ?4)",
        rusqlite::params![[32u8; 32], alices, request, licash_store::now()],
    )
    .unwrap();
    let refused = net
        .bridge
        .withdraw(
            &bob,
            &bridge::Withdraw {
                invoice: request,
                max_fee: None,
            },
        )
        .await;
    assert!(matches!(refused, Err(Error::Restricted(_))), "{refused:?}");
    assert_eq!(balance(&net, &bob), 29_000);
}

#[tokio::test]
async fn a_payment_recorded_but_never_sent_is_given_back_by_a_round() {
    let net = Net::new(false).await;
    let owner = net.owner(30_000).await;
    // As a bridge stopped between holding and asking its hub leaves it.
    let request = net.node.invoice(10_000, [11; 32], 18, Outcome::Hang);
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    db.execute("UPDATE bridge_accounts SET balance = balance - 12000", [])
        .unwrap();
    db.execute(
        "INSERT INTO bridge_payments (hash, account, connection, invoice, amount, reserved,
            state, started_at, created_at)
         VALUES (?1, 1, NULL, ?2, 10000, 12000, 'pending', ?3, ?3)",
        rusqlite::params![[11u8; 32], request, licash_store::now()],
    )
    .unwrap();
    assert_eq!(net.bridge.account(&owner).unwrap().reserved, 12_000);
    assert_eq!(net.bridge.round().await.unwrap(), 1);
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!((account.balance, account.reserved), (29_000, 0));
    assert_eq!(account.activity[0].state, State::Failed);
    assert!(net.node.sent().is_empty());
}

/// The management API: signed requests, each answered once.
#[tokio::test]
async fn the_management_api_answers_signed_requests_once() {
    let net = Net::new(false).await;
    let app = licash_bridge::router(net.bridge.clone());
    let info: bridge::Info = {
        let r = call(&app, bridge::INFO, None).await;
        assert_eq!(r.status, 200);
        serde_json::from_slice(&r.body).unwrap()
    };
    assert_eq!(info.nostr, net.bridge.keys().public_key().to_hex());
    assert_eq!(info.receive_fee, fee(1));
    assert!(!info.open);
    let signed = |path: &str, request: &str| {
        let at = licash_store::now();
        let body = Signed::sign(&secret(3), BRIDGE, path, at, request.into()).unwrap();
        serde_json::to_vec(&body).unwrap()
    };
    let register = serde_json::to_string(&bridge::Register {
        pairing: Some(net.pairing.clone()),
    })
    .unwrap();
    let body = signed(bridge::REGISTER, &register);
    let r = call(&app, bridge::REGISTER, Some(body.clone())).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    // The same again: refused.
    let r = call(&app, bridge::REGISTER, Some(body)).await;
    assert_eq!(r.status, 400);
    // Signed for another path: refused.
    let body = signed(bridge::REGISTER, "{}");
    assert_eq!(call(&app, bridge::ACCOUNT, Some(body)).await.status, 400);

    let request = serde_json::to_string(&connect(&[Permission::Receive], None)).unwrap();
    let r = call(
        &app,
        bridge::CONNECT,
        Some(signed(bridge::CONNECT, &request)),
    )
    .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let connected: bridge::Connected = serde_json::from_slice(&r.body).unwrap();
    assert!(connected.uri.starts_with("nostr+walletconnect://"));
    let r = call(&app, bridge::ACCOUNT, Some(signed(bridge::ACCOUNT, "{}"))).await;
    let account: bridge::Account = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(account.connections, vec![connected.connection]);
    // Another key: no account. What it signed is not kept, so strangers
    // fill none of the places of the signatures kept: the same again is
    // refused as it was, not as answered already.
    let at = licash_store::now();
    let stranger = Signed::sign(&secret(4), BRIDGE, bridge::ACCOUNT, at, "{}".into()).unwrap();
    let stranger = serde_json::to_vec(&stranger).unwrap();
    for _ in 0..2 {
        let r = call(&app, bridge::ACCOUNT, Some(stranger.clone())).await;
        assert_eq!(r.status, 409, "{}", String::from_utf8_lossy(&r.body));
    }
    // Nor a registration refused, which may be asked again.
    let wrong = serde_json::to_string(&bridge::Register {
        pairing: Some("not the code".into()),
    })
    .unwrap();
    let wrong = Signed::sign(&secret(4), BRIDGE, bridge::REGISTER, at, wrong).unwrap();
    let wrong = serde_json::to_vec(&wrong).unwrap();
    let refused = call(&app, bridge::REGISTER, Some(wrong.clone())).await;
    assert_ne!(refused.status, 200);
    let again = call(&app, bridge::REGISTER, Some(wrong)).await;
    assert_eq!((again.status, again.body), (refused.status, refused.body));
}

/// A request is answered by a bridge at the BRIDGE it was signed for alone:
/// one signed for another bridge, replayed here by whoever got it, is
/// refused before it changes anything, however recent and valid its
/// signature.
#[tokio::test]
async fn a_request_signed_for_another_bridge_is_refused() {
    let register = |net: &Net, audience: &str| {
        let request = serde_json::to_string(&bridge::Register {
            pairing: Some(net.pairing.clone()),
        })
        .unwrap();
        let at = licash_store::now();
        let body = Signed::sign(&secret(3), audience, bridge::REGISTER, at, request).unwrap();
        serde_json::to_vec(&body).unwrap()
    };
    let honest = Net::with(Config {
        public_urls: vec!["https://honest.test/".into(), "http://honest.onion".into()],
        ..Config::default()
    })
    .await;
    let elsewhere = Net::with(Config {
        public_urls: vec!["https://elsewhere.test".into()],
        ..Config::default()
    })
    .await;
    let (honest_app, other_app) = (
        licash_bridge::router(honest.bridge.clone()),
        licash_bridge::router(elsewhere.bridge.clone()),
    );
    // What a wallet signed for the other bridge: refused here, and no
    // account made.
    let theirs = register(&honest, "https://elsewhere.test");
    let r = call(&honest_app, bridge::REGISTER, Some(theirs.clone())).await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    assert!(String::from_utf8_lossy(&r.body).contains("another bridge"));
    assert!(honest.bridge.account(&key(3)).is_err());
    // Nor does it pass for a BRIDGE it is a prefix, a subdomain or a path of.
    for url in [
        "https://honest.test.evil.test",
        "https://evil.honest.test",
        "https://honest.test/bridge",
        "http://honest.test",
    ] {
        let r = call(&honest_app, bridge::REGISTER, Some(register(&honest, url))).await;
        assert_eq!(r.status, 400, "{url}");
    }
    // The same request at the bridge it was signed for, whose pairing
    // code it carries: answered, once.
    let r = call(
        &other_app,
        bridge::REGISTER,
        Some(register(&elsewhere, "https://elsewhere.test")),
    )
    .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    // Signed for one of its URLs, as written or normalized: answered.
    let body = register(&honest, "http://HONEST.onion/");
    let r = call(&honest_app, bridge::REGISTER, Some(body)).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert!(honest.bridge.account(&key(3)).is_ok());
    // Changing only the audience of a signed request, to one the bridge is
    // at, breaks its signature: it is not just compared.
    let signed: Signed = serde_json::from_slice(&theirs).unwrap();
    let readdressed = Signed {
        audience: "https://honest.test".into(),
        ..signed
    };
    let body = serde_json::to_vec(&readdressed).unwrap();
    let r = call(&honest_app, bridge::REGISTER, Some(body)).await;
    assert_eq!(r.status, 400);
    assert!(String::from_utf8_lossy(&r.body).contains("not signed by its key"));
}

/// A transport telling which URLs were POSTed to, the signed requests.
#[derive(Clone)]
struct Spy(Both, Arc<std::sync::Mutex<Vec<String>>>);

impl Transport for Spy {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        if body.is_some() {
            self.1.lock().unwrap().push(url.to_owned());
        }
        self.0.request(url, body)
    }
}

/// A URL kept under another Nostr key is refused before a request is signed
/// for it: whoever answers there is not the bridge added, and gets none of
/// the wallet's signatures, a registration's with its pairing code least of
/// all.
#[tokio::test]
async fn a_bridge_url_kept_under_another_key_is_given_no_signed_request() {
    let net = Net::new(false).await;
    let posted = Arc::new(std::sync::Mutex::new(Vec::new()));
    let both = Both {
        hub: net.app.clone(),
        bridge: licash_bridge::router(net.bridge.clone()),
        deaf: Arc::default(),
        unheard: Arc::default(),
    };
    let path = net.dir.path().join("spied.sqlite");
    let regtest = ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create(&path, &[8; 32], regtest, Spy(both, posted.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .add_bridge(BRIDGE, Some(&net.pairing), true)
        .await
        .unwrap();
    assert_eq!(
        *posted.lock().unwrap(),
        [format!("{BRIDGE}{}", bridge::REGISTER)]
    );
    // Added again as it is, signed for again.
    wallet.add_bridge(BRIDGE, None, true).await.unwrap();
    assert_eq!(posted.lock().unwrap().len(), 2);
    // The URL now kept as another bridge's: nothing is signed for it.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE bridges SET nostr = ?1", [[9u8; 32]])
        .unwrap();
    posted.lock().unwrap().clear();
    let refused = wallet.add_bridge(BRIDGE, Some(&net.pairing), true).await;
    assert!(
        matches!(&refused, Err(licash_wallet::Error::Invalid(m))
            if m.contains("answers as another bridge than the one added")),
        "{refused:?}"
    );
    assert_eq!(*posted.lock().unwrap(), Vec::<String>::new());
}

/// A deposit's body is read up to [`licash_bridge::DEPOSIT_BODY`]: a payment
/// in notes of many inputs and outputs is larger than any other request,
/// which is refused unread at a megabyte, as a deposit past its own limit.
/// A wallet or a connected app in a web page of another origin is told it
/// may post its JSON and read the answers, a refusal's too, of the
/// management API, of deposits and of Lightning Addresses alike.
#[tokio::test]
async fn a_wallet_in_a_web_page_may_ask_and_read() {
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let app = licash_bridge::router(net.bridge.clone());
    let origin = "https://wallet.example";
    let ask = |request: axum::http::request::Builder, body: Body| {
        let app = app.clone();
        let request = request.header(header::ORIGIN, origin).body(body).unwrap();
        async move { app.oneshot(request).await.unwrap() }
    };
    let allowed = |response: &axum::response::Response| {
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    };
    for path in [bridge::REGISTER, bridge::DEPOSIT] {
        let preflight = ask(
            Request::options(path)
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type"),
            Body::empty(),
        )
        .await;
        assert!(
            preflight.status().is_success(),
            "{path}: {}",
            preflight.status()
        );
        allowed(&preflight);
        let refused = ask(
            Request::post(path).header(header::CONTENT_TYPE, "application/json"),
            Body::from("not json"),
        )
        .await;
        assert!(refused.status().is_client_error(), "{path}");
        allowed(&refused);
    }
    let info = ask(Request::get(bridge::INFO), Body::empty()).await;
    assert_eq!(info.status().as_u16(), 200);
    allowed(&info);
    // A Lightning Address's routes, whose payer's wallet may be a page too.
    let pay = ask(Request::get("/.well-known/lnurlp/alice"), Body::empty()).await;
    assert_eq!(pay.status().as_u16(), 200);
    allowed(&pay);
    let callback = ask(
        Request::get("/lnurlp/alice/callback?amount=1000"),
        Body::empty(),
    )
    .await;
    allowed(&callback);
    // Nothing is allowed with credentials, nor a header beyond JSON's.
    let preflight = ask(
        Request::options(bridge::REGISTER)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "authorization"),
        Body::empty(),
    )
    .await;
    let headers = &preflight.headers();
    assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS));
    assert!(headers
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .is_none_or(|allowed| !allowed.to_str().unwrap().contains("authorization")));
}

#[tokio::test]
async fn a_deposit_is_read_larger_than_other_requests() {
    let net = Net::new(false).await;
    let app = licash_bridge::router(net.bridge.clone());
    let padded = |path: &str, size: usize| {
        let request = serde_json::json!({"amount_msat": 1000, "padding": "0".repeat(size)});
        let at = licash_store::now();
        let body = Signed::sign(&secret(4), BRIDGE, path, at, request.to_string()).unwrap();
        serde_json::to_vec(&body).unwrap()
    };
    let unread = |r: &Response| String::from_utf8_lossy(&r.body).contains("length limit");
    // Read, and answered as of a key with no account.
    let r = call(
        &app,
        bridge::DEPOSIT,
        Some(padded(bridge::DEPOSIT, 1 << 20)),
    )
    .await;
    assert_eq!(r.status, 409, "{}", String::from_utf8_lossy(&r.body));
    let r = call(&app, bridge::TOP_UP, Some(padded(bridge::TOP_UP, 1 << 20))).await;
    assert!(
        r.status == 400 && unread(&r),
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    let size = licash_bridge::DEPOSIT_BODY;
    let r = call(&app, bridge::DEPOSIT, Some(padded(bridge::DEPOSIT, size))).await;
    assert!(
        r.status == 400 && unread(&r),
        "{}",
        String::from_utf8_lossy(&r.body)
    );
}

#[tokio::test]
async fn a_wallet_pairs_tops_up_by_its_rules_and_withdraws() {
    let net = Net::new(false).await;
    let wallet = net.user(9, 200).await;
    // Over plain HTTP across a network: not unless allowed.
    let plain = wallet.add_bridge(BRIDGE, Some(&net.pairing), false).await;
    assert!(
        matches!(&plain, Err(licash_wallet::Error::Invalid(m)) if m.contains("plain HTTP")),
        "{plain:?}"
    );
    let refused = wallet.add_bridge(BRIDGE, None, true).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(wallet.bridges().unwrap().is_empty());
    let (added, account) = wallet
        .add_bridge(BRIDGE, Some(&net.pairing), true)
        .await
        .unwrap();
    // Added, learned again without asking.
    wallet.add_bridge(BRIDGE, None, false).await.unwrap();
    assert_eq!((added.url.as_str(), account.balance), (BRIDGE, 0));
    assert_eq!(added.rules, None);

    // In notes at the bridge's hub: credited whole, the hub's fee on top.
    let before = held(&wallet);
    let topped = wallet
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    let credited = Some(Msat::sats(30));
    assert_eq!((topped.amount, topped.credited), (Msat::sats(30), credited));
    assert_eq!(held(&wallet), before - Msat::sats(30) - topped.fee);
    let account = wallet.bridge_account(BRIDGE).await.unwrap();
    assert_eq!(account.balance, 30_000);
    assert_eq!(
        (account.activity[0].hash.as_str(), account.activity[0].state),
        (topped.id.as_str(), State::Settled)
    );

    // Below 40: up to 60, but 50 a day, 30 of it topped up already.
    let rules = licash_wallet::BridgeRules {
        below: Msat::sats(40),
        up_to: Msat::sats(60),
        daily: Msat::sats(50),
        max_fee: Some(Msat::sats(5)),
    };
    let wrong = licash_wallet::BridgeRules {
        below: Msat::sats(70),
        ..rules
    };
    assert!(wallet.set_bridge_rules(BRIDGE, Some(wrong)).is_err());
    wallet.set_bridge_rules(BRIDGE, Some(rules)).unwrap();
    assert_eq!(wallet.bridge(BRIDGE).unwrap().rules, Some(rules));
    let done = wallet.top_up_bridges().await.unwrap();
    assert_eq!(done.len(), 1);
    let topped = done[0].1.as_ref().unwrap();
    let credited = Some(Msat::sats(20));
    assert_eq!((topped.amount, topped.credited), (Msat::sats(20), credited));
    assert_eq!(wallet.bridge_account(BRIDGE).await.unwrap().balance, 50_000);
    // Above the rules: none; below them, the day's limit reached: none.
    assert!(wallet.top_up_bridges().await.unwrap().is_empty());
    let higher = licash_wallet::BridgeRules {
        below: Msat::sats(100),
        up_to: Msat::sats(200),
        ..rules
    };
    wallet.set_bridge_rules(BRIDGE, Some(higher)).unwrap();
    assert!(wallet.top_up_bridges().await.unwrap().is_empty());

    // The same seed, restored: the same account, no pairing needed.
    let restored = net.user(9, 0).await;
    let (_, again) = restored.add_bridge(BRIDGE, None, true).await.unwrap();
    assert_eq!(again.balance, 50_000);

    // Back to the wallet in notes, the bridge's hub's fee out of the
    // account too.
    let before = held(&wallet);
    let paid = wallet
        .withdraw_bridge(BRIDGE, Msat::sats(10))
        .await
        .unwrap();
    let settled = (State::Settled, Msat::sats(10));
    assert_eq!((paid.state, paid.amount), settled);
    assert!(paid.payment.is_some() && !paid.fee.is_zero(), "{paid:?}");
    assert_eq!(held(&wallet), before + Msat::sats(10));
    let account = wallet.bridge_account(BRIDGE).await.unwrap();
    assert_eq!(account.balance, 50_000 - 10_000 - paid.fee.msat());
    // Asked again under its id: the same payout, not another.
    let key = wallet.bridge_key(&net.bridge.info().unwrap()).unwrap();
    let mut key_ = [0u8; 32];
    hex::decode_to_slice(&key, &mut key_).unwrap();
    let reached = wallet.hub_urls(HUB).unwrap();
    let code = wallet.payment_code(&reached[..1]).unwrap().licash.unwrap();
    let payout = bridge::Payout {
        id: paid.id.clone(),
        amount: Msat::sats(10),
        code: code.to_string(),
    };
    let same = net.bridge.payout(&key_, &payout).await.unwrap();
    assert_eq!((same.state, same.fee), (State::Settled, paid.fee));
    assert_eq!(
        wallet.bridge_account(BRIDGE).await.unwrap().balance,
        account.balance
    );
    // To a code not naming its hub: refused, nothing taken.
    let elsewhere = licash_wallet::LicashCode {
        hubs: Vec::new(),
        locations: Vec::new(),
        ..code
    };
    let elsewhere = bridge::Payout {
        id: hex::encode([7; 32]),
        amount: Msat::sats(10),
        code: elsewhere.to_string(),
    };
    let refused = net.bridge.payout(&key_, &elsewhere).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(m)) if m.contains("hub")),
        "{refused:?}"
    );
    // More than it holds: refused, nothing taken.
    let more = wallet.withdraw_bridge(BRIDGE, Msat::sats(1_000)).await;
    assert!(more.is_err(), "{more:?}");
    assert_eq!(
        wallet.bridge_account(BRIDGE).await.unwrap().balance,
        account.balance
    );

    let connected = wallet
        .bridge_connect(BRIDGE, &connect(&[Permission::Pay], None))
        .await
        .unwrap();
    let revoked = wallet
        .bridge_revoke(BRIDGE, &connected.connection.key)
        .await
        .unwrap();
    assert!(revoked.revoked);
    wallet.remove_bridge(BRIDGE).unwrap();
    assert!(wallet.bridges().unwrap().is_empty());
}

/// A deposit's payment credits the account its payer's note names, once,
/// whoever hands it in: not another account, its hub's say, nor twice.
#[tokio::test]
async fn a_deposit_credits_the_account_its_note_names_once_whoever_hands_it_in() {
    let net = Net::new(true).await;
    let (alice, mallory) = (net.user(9, 200).await, net.user(10, 0).await);
    alice.add_bridge(BRIDGE, None, true).await.unwrap();
    mallory.add_bridge(BRIDGE, None, true).await.unwrap();
    let topped = alice
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    let payment = alice.payment(&topped.id).unwrap();
    let info = net.bridge.info().unwrap();
    let key = |wallet: &Wallet<Both>| {
        let mut key = [0u8; 32];
        hex::decode_to_slice(wallet.bridge_key(&info).unwrap(), &mut key).unwrap();
        key
    };
    let deposit = bridge::Deposit {
        amount: Msat::sats(30),
        payment: Some(payment.clone()),
    };
    // Handed in by another account, as its hub could: credited to none.
    let stolen = net.bridge.deposit(&key(&mallory), &deposit).await;
    assert!(matches!(&stolen, Err(Error::Unauthorized(_))), "{stolen:?}");
    // Its note stripped: the same.
    let stripped = bridge::Deposit {
        amount: Msat::sats(30),
        payment: Some(licash_api::Payment {
            note: None,
            ..payment
        }),
    };
    let none = net.bridge.deposit(&key(&mallory), &stripped).await;
    assert!(matches!(&none, Err(Error::Unauthorized(_))), "{none:?}");
    assert_eq!(mallory.bridge_account(BRIDGE).await.unwrap().balance, 0);
    // Again by its payer: the same deposit, credited once.
    let again = net.bridge.deposit(&key(&alice), &deposit).await.unwrap();
    let credited = again.credited.unwrap();
    assert_eq!((credited.id, credited.amount), (topped.id, Msat::sats(30)));
    assert_eq!(alice.bridge_account(BRIDGE).await.unwrap().balance, 30_000);
}

/// A deposit is admitted within the most an account holds by what its
/// payment pays, as it stands when handed over: past it, refused untaken,
/// and credited once handed over again with room left.
#[tokio::test]
async fn a_deposit_paying_past_the_most_an_account_holds_is_refused_untaken() {
    let net = Net::with(Config {
        open: true,
        max_balance: Some(40_000),
        ..Config::default()
    })
    .await;
    let alice = net.user(9, 200).await;
    alice.add_bridge(BRIDGE, None, true).await.unwrap();
    let info = net.bridge.info().unwrap();
    let mut key = [0u8; 32];
    hex::decode_to_slice(alice.bridge_key(&info).unwrap(), &mut key).unwrap();
    // 30 sat, asked for within it, paid, never handed over.
    let unheard = &alice.transport().unheard;
    unheard.store(true, std::sync::atomic::Ordering::SeqCst);
    let topped = alice
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    assert_eq!(topped.credited, None);
    unheard.store(false, std::sync::atomic::Ordering::SeqCst);
    // Meanwhile 19 sat topped up by invoice: 30 more pass the 40.
    let invoice = net.bridge.top_up(&key, 20_000).await.unwrap();
    net.pay_in(&invoice.hash).await;
    assert_eq!(balance(&net, &key), 19_000);
    let deposit = bridge::Deposit {
        amount: Msat::sats(30),
        payment: Some(alice.payment(&topped.id).unwrap()),
    };
    let refused = net.bridge.deposit(&key, &deposit).await;
    assert!(matches!(&refused, Err(Error::Quota(_))), "{refused:?}");
    assert_eq!(balance(&net, &key), 19_000);
    // Run again with room for it: the same payment, taken and credited.
    let path = net.dir.path().join("bridge.sqlite");
    let wallet = Wallet::open(&path, reaching(&net.app, &net.provider)).unwrap();
    let config = Config {
        max_balance: Some(60_000),
        ..net.bridge.config().clone()
    };
    let roomy = Bridge::open(wallet, config).unwrap();
    let credited = roomy.deposit(&key, &deposit).await.unwrap();
    assert_eq!(credited.credited.unwrap().amount, Msat::sats(30));
    assert_eq!(roomy.account(&key).unwrap().balance, 49_000);
}

#[tokio::test]
async fn top_ups_count_against_the_daily_limit_whatever_the_bridge_answers() {
    let net = Net::new(false).await;
    let wallet = net.user(9, 60).await;
    wallet
        .add_bridge(BRIDGE, Some(&net.pairing), true)
        .await
        .unwrap();
    // Refused before anything was paid: never counted.
    let short = wallet.top_up_bridge(BRIDGE, Msat::sats(90), None).await;
    assert!(short.is_err(), "{short:?}");

    // Paid, the bridge's answer lost: not credited yet, still counted.
    wallet
        .transport()
        .deaf
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let topped = wallet
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    assert_eq!(topped.credited, None);
    wallet
        .transport()
        .deaf
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let rules = licash_wallet::BridgeRules {
        below: Msat::sats(40),
        up_to: Msat::sats(50),
        daily: Msat::sats(40),
        max_fee: None,
    };
    wallet.set_bridge_rules(BRIDGE, Some(rules)).unwrap();
    // Told the bridge first, credited; then 20 short of 50, but 40 a day,
    // 30 of it topped up.
    let done = wallet.top_up_bridges().await.unwrap();
    assert_eq!(done[0].1.as_ref().unwrap().amount, Msat::sats(10));
    assert_eq!(wallet.bridge_account(BRIDGE).await.unwrap().balance, 40_000);
}

/// What `wallet` holds in notes, available.
fn held<T: Transport>(wallet: &Wallet<T>) -> Msat {
    wallet.balance().unwrap().iter().map(|b| b.available).sum()
}

async fn get_json(app: &Router, path: &str) -> serde_json::Value {
    let r = call(app, path, None).await;
    assert_eq!(
        r.status,
        200,
        "{path}: {}",
        String::from_utf8_lossy(&r.body)
    );
    serde_json::from_slice(&r.body).unwrap()
}

/// `text` percent-encoded, as a query's value.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

fn sha256(bytes: &[u8]) -> String {
    use bitcoin::hashes::{sha256, Hash};
    sha256::Hash::hash(bytes).to_string()
}

fn committed(invoice: &lightning_invoice::Bolt11Invoice) -> String {
    match invoice.description() {
        lightning_invoice::Bolt11InvoiceDescriptionRef::Hash(h) => h.0.to_string(),
        lightning_invoice::Bolt11InvoiceDescriptionRef::Direct(d) => panic!("says {d}"),
    }
}

#[tokio::test]
async fn a_lightning_address_is_paid_and_zapped() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let net = Net::with(Config {
        public_urls: vec!["https://Pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    let app = licash_bridge::router(net.bridge.clone());
    assert_eq!(
        get_json(&app, "/.well-known/lnurlp/alice").await["status"],
        "ERROR"
    );
    assert!(net.bridge.set_username(&owner, Some("not ok!")).is_err());
    let account = net.bridge.set_username(&owner, Some("Alice")).unwrap();
    assert_eq!(account.lightning_address.as_deref(), Some("alice@pay.test"));

    let pay = get_json(&app, "/.well-known/lnurlp/alice").await;
    assert_eq!(pay["tag"], "payRequest");
    assert_eq!(pay["callback"], "https://Pay.test/lnurlp/alice/callback");
    // 1 sat of notes at least, the hub's 1 on top.
    assert_eq!(pay["minSendable"].as_u64(), Some(2_000));
    // Without a zap key of its owner's, it is not offered for zaps.
    assert!(pay.get("allowsNostr").is_none() && pay.get("nostrPubkey").is_none());
    let (zapper, recipient) = (Keys::generate(), Keys::generate());
    let request = EventBuilder::new(Kind::ZapRequest, "Great post")
        .tags([
            Tag::public_key(recipient.public_key()),
            Tag::custom("relays", ["wss://zaps.test"]),
            Tag::custom("amount", ["5000"]),
        ])
        .finalize(&zapper)
        .unwrap();
    let json = request.as_json();
    let zap = format!(
        "/lnurlp/alice/callback?amount=5000&nostr={}",
        encoded(&json)
    );
    let invoices = |net: &Net| net.bridge.account(&owner).unwrap().activity.len();
    assert_eq!(get_json(&app, &zap).await["status"], "ERROR");
    assert_eq!(invoices(&net), 0);
    let stranger = key(9);
    let refused = net
        .bridge
        .set_zap_key(&stranger, Some(&recipient.public_key().to_hex()));
    assert!(
        matches!(refused, Err(Error::Unauthorized(_))),
        "{refused:?}"
    );
    assert!(net.bridge.set_zap_key(&owner, Some("not a key")).is_err());
    assert!(net
        .bridge
        .set_zap_key(&owner, Some(&"ab".repeat(31)))
        .is_err());
    let account = net
        .bridge
        .set_zap_key(&owner, Some(&recipient.public_key().to_hex()))
        .unwrap();
    assert_eq!(account.zap_key, Some(recipient.public_key().to_hex()));
    let pay = get_json(&app, "/.well-known/lnurlp/alice").await;
    assert_eq!(pay["allowsNostr"], true);
    assert_eq!(pay["nostrPubkey"], net.bridge.keys().public_key().to_hex());
    let metadata = pay["metadata"].as_str().unwrap();
    assert!(metadata.contains("alice@pay.test"));

    let refused = get_json(&app, "/lnurlp/alice/callback?amount=1000").await;
    assert_eq!(refused["status"], "ERROR");
    let paid = get_json(&app, "/lnurlp/alice/callback?amount=21000&comment=Thanks").await;
    let invoice: lightning_invoice::Bolt11Invoice = paid["pr"].as_str().unwrap().parse().unwrap();
    assert_eq!(invoice.amount_milli_satoshis(), Some(21_000));
    assert_eq!(committed(&invoice), sha256(metadata.as_bytes()));
    let hash = hex::encode(invoice.payment_hash().as_ref() as &[u8]);
    let verify = paid["verify"]
        .as_str()
        .unwrap()
        .strip_prefix("https://Pay.test")
        .unwrap()
        .to_owned();
    assert_eq!(get_json(&app, &verify).await["settled"], false);
    net.pay_in(&hash).await;
    assert_eq!(get_json(&app, &verify).await["settled"], true);
    assert_eq!(balance(&net, &owner), 20_000);
    let activity = &net.bridge.account(&owner).unwrap().activity[0];
    assert_eq!(activity.description.as_deref(), Some("Thanks"));

    // Zapped: the invoice commits to the zap request, whose receipt is
    // published once paid, to the relays it names.
    let wrong = format!(
        "/lnurlp/alice/callback?amount=6000&nostr={}",
        encoded(&json)
    );
    assert_eq!(get_json(&app, &wrong).await["status"], "ERROR");
    // Naming another key than the account's: refused, no invoice made.
    let other = EventBuilder::new(Kind::ZapRequest, "Not for it")
        .tags([
            Tag::public_key(Keys::generate().public_key()),
            Tag::custom("relays", ["wss://zaps.test"]),
        ])
        .finalize(&zapper)
        .unwrap()
        .as_json();
    let elsewhere = format!(
        "/lnurlp/alice/callback?amount=5000&nostr={}",
        encoded(&other)
    );
    assert_eq!(get_json(&app, &elsewhere).await["status"], "ERROR");
    assert_eq!(invoices(&net), 1);
    let zapped = get_json(&app, &zap).await;
    let pr = zapped["pr"].as_str().unwrap();
    let invoice: lightning_invoice::Bolt11Invoice = pr.parse().unwrap();
    assert_eq!(committed(&invoice), sha256(json.as_bytes()));
    assert!(net.bridge.zap_receipts().unwrap().is_empty());
    net.pay_in(&hex::encode(invoice.payment_hash().as_ref() as &[u8]))
        .await;
    let receipts = net.bridge.zap_receipts().unwrap();
    assert_eq!(receipts.len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt.event.kind, Kind::ZapReceipt);
    assert_eq!(receipt.event.pubkey, net.bridge.keys().public_key());
    assert!(receipt.event.verify().is_ok());
    let tag = |kind: &str| {
        receipt
            .event
            .tags
            .iter()
            .find(|t| t.as_slice()[0] == kind)
            .map(|t| t.as_slice()[1].clone())
    };
    assert_eq!(tag("description").as_deref(), Some(json.as_str()));
    assert_eq!(tag("bolt11").as_deref(), Some(pr));
    assert_eq!(tag("p"), Some(recipient.public_key().to_hex()));
    assert_eq!(tag("P"), Some(zapper.public_key().to_hex()));
    assert_eq!(
        receipt.relays[0].as_str().trim_end_matches('/'),
        "wss://zaps.test"
    );
    net.bridge.zap_published(&receipt.hash).unwrap();
    assert!(net.bridge.zap_receipts().unwrap().is_empty());
    assert_eq!(balance(&net, &owner), 24_000);
}

/// A zap request is made lately, is of this address if it names an LNURL,
/// and is used once: its invoice again while unpaid, none once paid.
#[tokio::test]
async fn a_zap_request_is_fresh_for_this_address_and_used_once() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let recipient = Keys::generate();
    net.bridge
        .set_zap_key(&owner, Some(&recipient.public_key().to_hex()))
        .unwrap();
    let app = licash_bridge::router(net.bridge.clone());
    let (zapper, recipient) = (Keys::generate(), recipient);
    let lnurl = |url: &str| {
        let hrp = bitcoin::bech32::Hrp::parse("lnurl").unwrap();
        bitcoin::bech32::encode::<bitcoin::bech32::Bech32>(hrp, url.as_bytes()).unwrap()
    };
    let now = licash_store::now() as u64;
    // A request made at `at`, saying `content`, naming `lnurl` if given.
    let request = |content: &str, at: u64, lnurl: Option<String>| {
        let mut tags = vec![
            Tag::public_key(recipient.public_key()),
            Tag::custom("relays", ["wss://zaps.test"]),
        ];
        tags.extend(lnurl.map(|l| Tag::custom("lnurl", [l])));
        EventBuilder::new(Kind::ZapRequest, content)
            .tags(tags)
            .custom_created_at(Timestamp::from_secs(at))
            .finalize(&zapper)
            .unwrap()
            .as_json()
    };
    let ask = |json: &str, amount: u64| {
        let path = format!(
            "/lnurlp/alice/callback?amount={amount}&nostr={}",
            encoded(json)
        );
        let app = app.clone();
        async move { get_json(&app, &path).await }
    };
    let ours = lnurl("https://pay.test/.well-known/lnurlp/alice");

    // Too old, or ahead of the bridge's clock: refused.
    let stale = request("stale", now - 700, None);
    assert_eq!(ask(&stale, 5_000).await["status"], "ERROR");
    let ahead = request("ahead", now + 120, None);
    assert_eq!(ask(&ahead, 5_000).await["status"], "ERROR");
    // Of another address's LNURL: refused. Of this one's, in any case, or
    // of none: taken.
    let other = lnurl("https://pay.test/.well-known/lnurlp/bob");
    let wrong = request("wrong", now, Some(other));
    assert_eq!(ask(&wrong, 5_000).await["status"], "ERROR");
    let unnamed = request("unnamed", now, None);
    let named = request("named", now - 300, Some(ours.to_uppercase()));
    assert!(ask(&unnamed, 5_000).await["pr"].is_string());
    assert!(ask(&named, 5_000).await["pr"].is_string());

    // Asked again before it is paid, it is the same invoice; not for
    // another amount.
    let first = ask(&unnamed, 5_000).await;
    let again = ask(&unnamed, 5_000).await;
    assert!(first["pr"].is_string());
    assert_eq!(first, again);
    assert_eq!(ask(&unnamed, 6_000).await["status"], "ERROR");

    // Paid, a request is spent: replayed, however it is written.
    let invoice: lightning_invoice::Bolt11Invoice = first["pr"].as_str().unwrap().parse().unwrap();
    net.pay_in(&hex::encode(invoice.payment_hash().as_ref() as &[u8]))
        .await;
    assert_eq!(net.bridge.zap_receipts().unwrap().len(), 1);
    assert_eq!(ask(&unnamed, 5_000).await["status"], "ERROR");
    let spaced =
        serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(&unnamed).unwrap())
            .unwrap();
    assert_eq!(ask(&spaced, 5_000).await["status"], "ERROR");
    assert_eq!(net.bridge.zap_receipts().unwrap().len(), 1);
    assert_eq!(balance(&net, &owner), 4_000);
}

/// Setting the zap key is the owner's, signed, and clearing it ends zaps:
/// an invoice a zap made before is paid but gets no receipt.
#[tokio::test]
async fn the_zap_key_is_set_by_the_owner_signing_and_clearing_it_ends_zaps() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let app = licash_bridge::router(net.bridge.clone());
    let recipient = Keys::generate();
    let set = |zap_key: Option<String>, by: u8| {
        let request = serde_json::to_string(&bridge::ZapKey { zap_key }).unwrap();
        let at = licash_store::now();
        let body = Signed::sign(
            &secret(by),
            "https://pay.test",
            bridge::ZAP_KEY,
            at,
            request,
        )
        .unwrap();
        serde_json::to_vec(&body).unwrap()
    };
    let r = call(
        &app,
        bridge::ZAP_KEY,
        Some(set(Some(recipient.public_key().to_hex()), 4)),
    )
    .await;
    assert_eq!(r.status, 409, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(net.bridge.account(&owner).unwrap().zap_key, None);
    let r = call(
        &app,
        bridge::ZAP_KEY,
        Some(set(Some(recipient.public_key().to_hex()), 3)),
    )
    .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let account: bridge::Account = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(account.zap_key, Some(recipient.public_key().to_hex()));

    let request = EventBuilder::new(Kind::ZapRequest, "")
        .tags([
            Tag::public_key(recipient.public_key()),
            Tag::custom("relays", ["wss://zaps.test"]),
        ])
        .finalize(&Keys::generate())
        .unwrap()
        .as_json();
    let zapped = get_json(
        &app,
        &format!(
            "/lnurlp/alice/callback?amount=5000&nostr={}",
            encoded(&request)
        ),
    )
    .await;
    let invoice: lightning_invoice::Bolt11Invoice = zapped["pr"].as_str().unwrap().parse().unwrap();
    let r = call(&app, bridge::ZAP_KEY, Some(set(None, 3))).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let pay = get_json(&app, "/.well-known/lnurlp/alice").await;
    assert!(pay.get("allowsNostr").is_none());
    net.pay_in(&hex::encode(invoice.payment_hash().as_ref() as &[u8]))
        .await;
    assert_eq!(balance(&net, &owner), 4_000);
    assert!(net.bridge.zap_receipts().unwrap().is_empty());
    net.bridge
        .set_zap_key(&owner, Some(&recipient.public_key().to_hex()))
        .unwrap();
    assert!(net.bridge.zap_receipts().unwrap().is_empty());
}

/// The records of a bridge of version 2, whose accounts keep no
/// zap key, open at the next with none: they take no zaps until it is set.
#[tokio::test]
async fn records_without_zap_keys_open_and_take_no_zaps() {
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    net.bridge
        .set_zap_key(&owner, Some(&"ab".repeat(32)))
        .unwrap();
    let path = net.dir.path().join("bridge.sqlite");
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "DROP TABLE bridge_requests;
             ALTER TABLE bridge_meta DROP COLUMN replay_floor;",
        )
        .unwrap();
        db.execute("ALTER TABLE bridge_accounts DROP COLUMN zap_key", [])
            .unwrap();
        db.execute(
            "UPDATE schema_versions SET version = 2 WHERE component = 'bridge'",
            [],
        )
        .unwrap();
    }
    let reaches = reaching(&net.app, &net.provider);
    let wallet = Wallet::open(&path, reaches).unwrap();
    let reopened = Arc::new(Bridge::open(wallet, net.bridge.config().clone()).unwrap());
    reopened.round().await.unwrap();
    assert_eq!(reopened.account(&owner).unwrap().zap_key, None);
    let pay = reopened.pay_request("alice").unwrap();
    assert!(pay.get("allowsNostr").is_none());
    let version: i64 = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'bridge'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 4);
}

#[tokio::test]
async fn upgrading_keeps_the_cutoff_for_old_requests_across_a_second_open() {
    let net = Net::new(false).await;
    net.owner(0).await;
    let path = net.dir.path().join("bridge.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP TABLE bridge_requests;
         ALTER TABLE bridge_meta DROP COLUMN replay_floor;
         UPDATE schema_versions SET version = 3 WHERE component = 'bridge';",
    )
    .unwrap();
    let open = || {
        let wallet = Wallet::open(&path, reaching(&net.app, &net.provider)).unwrap();
        Arc::new(Bridge::open(wallet, net.bridge.config().clone()).unwrap())
    };
    let floor = || -> i64 {
        db.query_row("SELECT replay_floor FROM bridge_meta", [], |r| r.get(0))
            .unwrap()
    };
    let before = licash_store::now();
    drop(open());
    let cutoff = floor();
    assert!(cutoff > before + bridge::MAX_SKEW);
    let app = licash_bridge::router(open());
    assert_eq!(floor(), cutoff);
    let signed = |at| {
        let request = Signed::sign(&secret(3), BRIDGE, bridge::ACCOUNT, at, "{}".into()).unwrap();
        serde_json::to_vec(&request).unwrap()
    };
    let at = licash_store::now();
    assert_eq!(
        call(&app, bridge::ACCOUNT, Some(signed(at))).await.status,
        503
    );
    db.execute("UPDATE bridge_meta SET replay_floor = ?1", [at])
        .unwrap();
    assert_eq!(
        call(&app, bridge::ACCOUNT, Some(signed(at))).await.status,
        200
    );
}

#[tokio::test]
async fn a_request_already_answered_is_not_served_again_after_reopening() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let at = licash_store::now() + 299;
    let request = serde_json::to_string(&connect(&[Permission::Receive], None)).unwrap();
    let signed = Signed::sign(&secret(3), BRIDGE, bridge::CONNECT, at, request).unwrap();
    let body = serde_json::to_vec(&signed).unwrap();
    let app = licash_bridge::router(net.bridge.clone());
    let first = call(&app, bridge::CONNECT, Some(body.clone())).await;
    assert_eq!(first.status, 200);
    let connected: bridge::Connected = serde_json::from_slice(&first.body).unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let make = nip47::Request::make_invoice(MakeInvoiceRequest {
        amount: 21_000,
        description: None,
        description_hash: None,
        expiry: None,
    });
    let content = Nip47Ciphers::NIP04
        .encrypt(&uri.secret, &uri.public_key, &make.as_json())
        .unwrap();
    let event = EventBuilder::new(Kind::WalletConnectRequest, content)
        .tag(Tag::public_key(uri.public_key))
        .custom_created_at(Timestamp::from_secs(at as u64))
        .finalize(&Keys::new(uri.secret.clone()))
        .unwrap();
    let answer = nwc::answer(&net.bridge, &event).await.unwrap();
    let made = nip47::Response::from_event(&uri, &answer, Nip47Ciphers::NIP04).unwrap();
    assert!(matches!(made.result, Some(ResponseResult::MakeInvoice(_))));
    let path = net.dir.path().join("bridge.sqlite");
    let wallet = Wallet::open(&path, reaching(&net.app, &net.provider)).unwrap();
    let reopened = Arc::new(Bridge::open(wallet, net.bridge.config().clone()).unwrap());
    reopened.round().await.unwrap();
    let app = licash_bridge::router(reopened.clone());
    assert_eq!(call(&app, bridge::CONNECT, Some(body)).await.status, 400);
    assert_eq!(reopened.account(&owner).unwrap().connections.len(), 1);
    assert!(nwc::answer(&reopened, &event).await.is_none());
    let db = rusqlite::Connection::open(&path).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM bridge_requests WHERE expires_at = ?1",
            [at + 300],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
}

/// The records of a bridge of an earlier release, whose invoices keep no
/// zap request's id, open, and take zaps.
#[tokio::test]
async fn records_without_zap_ids_open_and_take_zaps() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let recipient = Keys::generate();
    net.bridge
        .set_zap_key(&owner, Some(&recipient.public_key().to_hex()))
        .unwrap();
    let path = net.dir.path().join("bridge.sqlite");
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("DROP INDEX bridge_invoices_zap", []).unwrap();
        db.execute("ALTER TABLE bridge_invoices DROP COLUMN zap_id", [])
            .unwrap();
    }
    let reaches = reaching(&net.app, &net.provider);
    let wallet = Wallet::open(&path, reaches).unwrap();
    let reopened = Arc::new(Bridge::open(wallet, net.bridge.config().clone()).unwrap());
    reopened.round().await.unwrap();
    let request = EventBuilder::new(Kind::ZapRequest, "")
        .tags([
            Tag::public_key(recipient.public_key()),
            Tag::custom("relays", ["wss://zaps.test"]),
        ])
        .finalize(&Keys::generate())
        .unwrap()
        .as_json();
    let paid = reopened
        .pay_address("alice", 5_000, Some(&request), None)
        .await
        .unwrap();
    assert!(paid["pr"].is_string());
    let again = reopened
        .pay_address("alice", 5_000, Some(&request), None)
        .await
        .unwrap();
    assert_eq!(paid, again);
}

/// Anyone may ask an address for invoices: past 64 unpaid it refuses,
/// so that they fill that address alone.
#[tokio::test]
async fn an_address_refuses_more_invoices_than_so_many_unpaid() {
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let app = licash_bridge::router(net.bridge.clone());
    for n in 0..64 {
        let paid = get_json(
            &app,
            &format!("/lnurlp/alice/callback?amount={}", 2_000 + n * 1_000),
        )
        .await;
        assert!(paid["pr"].is_string(), "{n}: {paid}");
    }
    let refused = get_json(&app, "/lnurlp/alice/callback?amount=2000").await;
    assert_eq!(refused["status"], "ERROR", "{refused}");
    assert!(
        refused["reason"].as_str().unwrap().contains("unpaid"),
        "{refused}"
    );
}

/// Invoices of an address asked at once are admitted within the most
/// unpaid, as one after the other.
#[tokio::test]
async fn invoices_of_an_address_asked_at_once_are_admitted_within_the_most_unpaid() {
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let path = net.dir.path().join("bridge.sqlite");
    // One short of the most unpaid, 64.
    let db = rusqlite::Connection::open(&path).unwrap();
    let at = licash_store::now();
    for n in 0..63u8 {
        db.execute(
            "INSERT INTO bridge_invoices (hash, account, invoice, amount, credits, state,
                created_at, expires_at)
             VALUES (?1, 1, 'lnbc', 1000, 1000, 'pending', ?2, ?3)",
            rusqlite::params![[n; 32], at, at + 3600],
        )
        .unwrap();
    }
    let gate = Arc::new((std::sync::Mutex::new(0), tokio::sync::Notify::new()));
    let reaches = reaching(&net.app, &net.provider);
    let wallet = Wallet::open(&path, Gated(reaches, gate.clone())).unwrap();
    let gated = Bridge::open(wallet, net.bridge.config().clone()).unwrap();
    gated.round().await.unwrap();
    *gate.0.lock().unwrap() = 0;
    let (one, two) = tokio::join!(
        gated.pay_address("alice", 2_000, None, None),
        gated.pay_address("alice", 3_000, None, None)
    );
    let refused = [&one, &two]
        .into_iter()
        .filter(|r| matches!(r, Err(Error::Quota(_))))
        .count();
    assert_eq!(
        (refused, one.is_ok() || two.is_ok()),
        (1, true),
        "{one:?} {two:?}"
    );
}

/// A zap request asked at once makes one invoice: the others are refused
/// to ask later, and asked again, it is that invoice.
#[tokio::test]
async fn a_zap_request_asked_at_once_makes_one_invoice() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let recipient = Keys::generate();
    net.bridge
        .set_zap_key(&owner, Some(&recipient.public_key().to_hex()))
        .unwrap();
    let path = net.dir.path().join("bridge.sqlite");
    let gate = Arc::new((std::sync::Mutex::new(0), tokio::sync::Notify::new()));
    let reaches = reaching(&net.app, &net.provider);
    let wallet = Wallet::open(&path, Gated(reaches, gate.clone())).unwrap();
    let gated = Bridge::open(wallet, net.bridge.config().clone()).unwrap();
    gated.round().await.unwrap();
    let (zapper, recipient) = (Keys::generate(), recipient);
    let now = licash_store::now() as u64;
    let request = |content: &str| {
        EventBuilder::new(Kind::ZapRequest, content)
            .tags([
                Tag::public_key(recipient.public_key()),
                Tag::custom("relays", ["wss://zaps.test"]),
            ])
            .custom_created_at(Timestamp::from_secs(now))
            .finalize(&zapper)
            .unwrap()
            .as_json()
    };
    let invoices = || -> i64 {
        rusqlite::Connection::open(&path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM bridge_invoices", [], |r| r.get(0))
            .unwrap()
    };
    let before = invoices();

    // A request alone: the provider requests it takes.
    let solo = request("solo");
    *gate.0.lock().unwrap() = 0;
    gated
        .pay_address("alice", 5_000, Some(&solo), None)
        .await
        .unwrap();
    let needed = *gate.0.lock().unwrap();

    // The same request, four at once: one of them is made, as if alone.
    let zap = request("together");
    *gate.0.lock().unwrap() = 0;
    let results = futures_util::future::join_all(
        (0..4).map(|_| gated.pay_address("alice", 5_000, Some(&zap), None)),
    )
    .await;
    let made: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let later = results
        .iter()
        .filter(|r| matches!(r, Err(Error::Quota(m)) if m.ends_with("later")))
        .count();
    assert_eq!((made.len(), later), (1, 3), "{results:?}");
    assert_eq!(*gate.0.lock().unwrap(), needed);
    assert_eq!(invoices() - before, 2);

    // Asked again once made, it is the invoice made.
    let again = gated
        .pay_address("alice", 5_000, Some(&zap), None)
        .await
        .unwrap();
    assert_eq!(&again, made[0]);
    assert_eq!(invoices() - before, 2);
}

/// An account has at most so many invoices pending: more once some are
/// paid or expire.
#[tokio::test]
async fn an_account_refuses_more_invoices_than_so_many_pending() {
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    let at = licash_store::now();
    let pending = |n: u32, expires_at: i64| {
        let mut hash = [0xee; 32];
        hash[..4].copy_from_slice(&n.to_be_bytes());
        db.execute(
            "INSERT INTO bridge_invoices (hash, account, invoice, amount, credits, state,
                created_at, expires_at)
             VALUES (?1, 1, 'lnbc', 1000, 1000, 'pending', ?2, ?3)",
            rusqlite::params![hash, at, expires_at],
        )
        .unwrap();
    };
    for n in 0..licash_bridge::MAX_PENDING - 1 {
        pending(n, at + 3600);
    }
    // Expired: not counted.
    pending(u32::MAX, at - 1);
    net.bridge.top_up(&owner, 2_000).await.unwrap();
    let refused = net.bridge.top_up(&owner, 2_000).await;
    assert!(matches!(refused, Err(Error::Quota(_))), "{refused:?}");
}

/// An account makes at most so many connections, revoked ones counted, as
/// each is kept.
#[tokio::test]
async fn an_account_makes_at_most_so_many_connections() {
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    for n in 0..licash_bridge::MAX_CONNECTIONS - 1 {
        let mut key = [0xcc; 32];
        key[..4].copy_from_slice(&n.to_be_bytes());
        db.execute(
            "INSERT INTO bridge_connections (key, account, name, pay, receive, revoked_at,
                created_at)
             VALUES (?1, 1, 'old', 1, 0, 1, 1)",
            [key],
        )
        .unwrap();
    }
    let receive = connect(&[Permission::Receive], None);
    net.bridge.connect(&owner, &receive).unwrap();
    let refused = net.bridge.connect(&owner, &receive);
    assert!(matches!(refused, Err(Error::Quota(_))), "{refused:?}");
}

#[tokio::test]
async fn an_owner_freezes_the_bridge_and_imports_its_notes_to_claim() {
    let net = Net::new(false).await;
    let wallet = net.user(9, 200).await;
    wallet
        .add_bridge(BRIDGE, Some(&net.pairing), true)
        .await
        .unwrap();
    wallet
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    let held = Msat::from_msat(net.bridge.status().unwrap().held);
    assert!(held >= Msat::sats(30), "{held}");

    // Not while a payment is under way, whose notes are its lock's; frozen
    // from the first ask all the same.
    let request = net.node.invoice(1_000, [12; 32], 18, Outcome::Hang);
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    db.execute(
        "INSERT INTO bridge_payments (hash, account, connection, invoice, amount, reserved,
            state, started_at, created_at)
         VALUES (?1, 1, NULL, ?2, 1000, 0, 'pending', ?3, ?3)",
        rusqlite::params![[12u8; 32], request, licash_store::now()],
    )
    .unwrap();
    let early = wallet.export_bridge(BRIDGE).await;
    assert!(
        matches!(&early, Err(licash_wallet::Error::Unavailable { .. })),
        "{early:?}"
    );
    assert!(net.bridge.status().unwrap().frozen);
    net.bridge.round().await.unwrap();

    let (imported, export) = wallet.export_bridge(BRIDGE).await.unwrap();
    assert_eq!(imported.amount, held);
    assert_eq!(imported.source, net.bridge.keys().public_key().to_hex());
    assert_eq!(wallet.imported_notes().unwrap()[0].amount, held);
    // Frozen: nothing paid out, no invoice made; the same export again.
    let paid = wallet.withdraw_bridge(BRIDGE, Msat::sats(5)).await;
    assert!(
        matches!(&paid, Err(licash_wallet::Error::Invalid(m)) if m.contains("exported")),
        "{paid:?}"
    );
    assert!(wallet
        .top_up_bridge(BRIDGE, Msat::sats(5), None)
        .await
        .is_err());
    let again = wallet.export_bridge(BRIDGE).await.unwrap().0;
    assert_eq!((again.added, again.known), (0, imported.added));
    assert!(wallet.import_notes(&export).is_ok());

    // Discarded by its owner, unfrozen by its operator: it pays again.
    wallet.discard_imported(&imported.source).unwrap();
    assert!(net.bridge.unfreeze().unwrap());
    assert!(!net.bridge.unfreeze().unwrap());
    wallet.withdraw_bridge(BRIDGE, Msat::sats(5)).await.unwrap();
}

/// A payment its hub holds, and may never decide should it stop
/// answering: once its lock is made, the bridge exports its refund with its
/// notes, for its owner to claim on Bitcoin.
#[tokio::test]
async fn a_bridge_stuck_on_a_payment_exports_its_lock_with_its_notes() {
    let net = Net::new(false).await;
    let wallet = net.user(9, 200).await;
    wallet
        .add_bridge(BRIDGE, Some(&net.pairing), true)
        .await
        .unwrap();
    wallet
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    let mut key = [0u8; 32];
    let info = net.bridge.info().unwrap();
    hex::decode_to_slice(wallet.bridge_key(&info).unwrap(), &mut key).unwrap();

    let request = net.node.invoice(10_000, [13; 32], 18, Outcome::Hang);
    let bridge_ = net.bridge.clone();
    let paying = tokio::spawn(async move {
        let withdraw = bridge::Withdraw {
            invoice: request,
            max_fee: None,
        };
        bridge_.withdraw(&key, &withdraw).await
    });
    let mut locked = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let locks = net.bridge.wallet().locks().unwrap();
        if locks
            .iter()
            .any(|l| l.state == licash_wallet::LockState::Locked)
        {
            locked = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(locked, "no lock made");

    // Under way, its lock made: exported, the lock's refund with it.
    let (imported, _) = wallet.export_bridge(BRIDGE).await.unwrap();
    assert!(net.bridge.status().unwrap().frozen);
    assert_eq!(imported.locks, 1);
    assert!(imported.locked >= Msat::sats(10), "{imported:?}");
    let listed = &wallet.imported_notes().unwrap()[0];
    assert_eq!((listed.locks, listed.locked), (1, imported.locked));
    assert!(!paying.is_finished());
    paying.abort();
}

#[tokio::test]
async fn an_open_bridge_exports_to_its_operator_only() {
    let net = Net::new(true).await;
    let wallet = net.user(9, 50).await;
    wallet.add_bridge(BRIDGE, None, true).await.unwrap();
    let refused = wallet.export_bridge(BRIDGE).await;
    assert!(
        matches!(&refused, Err(licash_wallet::Error::Invalid(m)) if m.contains("operator")),
        "{refused:?}"
    );
    assert!(!net.bridge.status().unwrap().frozen);
    // Its operator's, on the command line: to a key of its choosing.
    let key = wallet.bridge_key(&net.bridge.info().unwrap()).unwrap();
    let mut to = [0u8; 32];
    hex::decode_to_slice(&key, &mut to).unwrap();
    let exported = net.bridge.export(&to).await.unwrap();
    assert!(net.bridge.status().unwrap().frozen);
    assert_eq!(
        wallet.import_notes(&exported.export.0).unwrap().added as u64,
        exported.notes
    );
}

/// An open bridge run again for its owner alone keeps the accounts anyone
/// registered: none of them exports every account's notes by signing, and
/// the bridge is not frozen. Its operator still exports them.
#[tokio::test]
async fn a_bridge_once_open_exports_to_its_operator_only_run_closed() {
    let net = Net::new(true).await;
    let (one, two) = (net.user(9, 50).await, net.user(10, 50).await);
    one.add_bridge(BRIDGE, None, true).await.unwrap();
    two.add_bridge(BRIDGE, None, true).await.unwrap();
    // Run again over the same file, without --open.
    let path = net.dir.path().join("bridge.sqlite");
    let wallet = Wallet::open(&path, reaching(&net.app, &net.provider)).unwrap();
    let config = Config {
        open: false,
        ..net.bridge.config().clone()
    };
    let closed = Arc::new(Bridge::open(wallet, config).unwrap());
    closed.round().await.unwrap();
    let both = Both {
        hub: net.app.clone(),
        bridge: licash_bridge::router(closed.clone()),
        deaf: Arc::default(),
        unheard: Arc::default(),
    };
    for user in [&one, &two] {
        let user = Wallet::open(user.path(), both.clone()).unwrap();
        let refused = user.export_bridge(BRIDGE).await;
        assert!(
            matches!(&refused, Err(licash_wallet::Error::Invalid(m)) if m.contains("operator")),
            "{refused:?}"
        );
    }
    assert!(!closed.status().unwrap().frozen);
    let key = one.bridge_key(&closed.info().unwrap()).unwrap();
    let mut to = [0u8; 32];
    hex::decode_to_slice(&key, &mut to).unwrap();
    closed.export(&to).await.unwrap();
    assert!(closed.status().unwrap().frozen);
}

/// The only account anyone registered on an open bridge is no owner's:
/// run again for its owner alone, the bridge refuses its signed export, as
/// it would of several, and is not frozen.
#[tokio::test]
async fn the_only_account_of_a_bridge_once_open_is_no_owners() {
    let net = Net::new(true).await;
    let one = net.user(9, 50).await;
    one.add_bridge(BRIDGE, None, true).await.unwrap();
    let path = net.dir.path().join("bridge.sqlite");
    let wallet = Wallet::open(&path, reaching(&net.app, &net.provider)).unwrap();
    let config = Config {
        open: false,
        ..net.bridge.config().clone()
    };
    let closed = Arc::new(Bridge::open(wallet, config).unwrap());
    closed.round().await.unwrap();
    let both = Both {
        hub: net.app.clone(),
        bridge: licash_bridge::router(closed.clone()),
        deaf: Arc::default(),
        unheard: Arc::default(),
    };
    let user = Wallet::open(one.path(), both).unwrap();
    let refused = user.export_bridge(BRIDGE).await;
    assert!(
        matches!(&refused, Err(licash_wallet::Error::Invalid(m)) if m.contains("owner")),
        "{refused:?}"
    );
    assert!(!closed.status().unwrap().frozen);
}

#[tokio::test]
async fn an_open_bridge_registers_so_many_accounts_an_hour_and_in_all() {
    let net = Net::with(Config {
        open: true,
        max_accounts: Some(3),
        registrations_per_hour: Some(2),
        ..Config::default()
    })
    .await;
    net.bridge.register(&key(3), None).unwrap();
    net.bridge.register(&key(4), None).unwrap();
    let hourly = net.bridge.register(&key(5), None);
    assert!(
        matches!(&hourly, Err(Error::Quota(m)) if m.contains("hour")),
        "{hourly:?}"
    );
    // An account registered again is no new one.
    net.bridge.register(&key(3), None).unwrap();
    // An hour on, one more; then no more at all.
    let db = rusqlite::Connection::open(net.dir.path().join("bridge.sqlite")).unwrap();
    db.execute(
        "UPDATE bridge_accounts SET created_at = created_at - 3601",
        [],
    )
    .unwrap();
    net.bridge.register(&key(5), None).unwrap();
    let full = net.bridge.register(&key(6), None);
    assert!(
        matches!(&full, Err(Error::Quota(m)) if m.contains("at most")),
        "{full:?}"
    );
}

#[tokio::test]
async fn a_bridge_is_topped_up_and_pays_through_its_provider() {
    let net = Net::with(Config::default()).await;
    // Its provider's terms, once asked.
    net.bridge.round().await.unwrap();
    assert_eq!(net.bridge.info().unwrap().receive_fee, fee(1));
    // Topped up through the provider: 100 sat asked, 99 credited.
    let owner = net.owner(100_000).await;
    assert_eq!(balance(&net, &owner), 99_000);
    // Of a part of a sat: invoiced to the msat, its notes too, the
    // provider's 1 sat out of it.
    let sub_sat = net.bridge.top_up(&owner, 10_500).await.unwrap();
    assert_eq!((sub_sat.amount, sub_sat.credits), (10_500, 9_500));

    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Pay], None))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let preimage = [5; 32];
    let request = net
        .node
        .invoice(20_000, lock_hash(&preimage), 18, Outcome::Pay(preimage));
    let pay = nip47::Request::pay_invoice(PayInvoiceRequest {
        id: None,
        invoice: request,
        amount: None,
    });
    let paid = ask(&net, &uri, pay, Nip47Ciphers::NIP44V2).await;
    let Some(ResponseResult::PayInvoice(paid)) = paid.result else {
        panic!("{paid:?}");
    };
    assert_eq!(paid.preimage, hex::encode(preimage));
    // The provider's 2 sat, and the hub's on the lock, if any.
    let fees = paid.fees_paid.unwrap();
    assert!(fees >= 2_000, "{fees}");
    assert_eq!(balance(&net, &owner), 99_000 - 20_000 - fees);
    assert_eq!(net.node.sent().len(), 1);
    let locks = net.bridge.wallet().locks().unwrap();
    assert!(locks[0].via.is_some(), "{locks:?}");
}

/// Its provider holding nothing at its hub yet: the bridge still says what
/// it is, its provider's fee on receiving named, and its addresses take
/// nothing at once.
#[tokio::test]
async fn a_bridge_whose_provider_holds_nothing_at_its_hub_still_answers() {
    let net = Net::stocked(
        Config {
            public_urls: vec!["https://pay.test".into()],
            ..Config::default()
        },
        0,
    )
    .await;
    let owner = net.owner(0).await;
    net.bridge.round().await.unwrap();
    assert_eq!(net.bridge.info().unwrap().receive_fee, fee(1));
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let app = licash_bridge::router(net.bridge.clone());
    let pay = get_json(&app, "/.well-known/lnurlp/alice").await;
    assert_eq!(pay["tag"], "payRequest", "{pay}");
    assert_eq!(pay["maxSendable"], pay["minSendable"], "{pay}");
    let refused = net.bridge.top_up(&owner, 10_000).await;
    assert!(refused.is_err(), "{refused:?}");
}

#[tokio::test]
async fn a_lightning_address_is_paid_through_the_provider() {
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test".into()],
        ..Config::default()
    })
    .await;
    let owner = net.owner(0).await;
    net.bridge.round().await.unwrap();
    net.bridge.set_username(&owner, Some("alice")).unwrap();
    let app = licash_bridge::router(net.bridge.clone());
    let pay = get_json(&app, "/.well-known/lnurlp/alice").await;
    // 1 sat of notes at least, the provider's 1 on top.
    assert_eq!(pay["minSendable"].as_u64(), Some(2_000));
    let metadata = pay["metadata"].as_str().unwrap();
    // Of a part of a sat: invoiced to the msat.
    let sub_sat = get_json(&app, "/lnurlp/alice/callback?amount=21500").await;
    let sub_sat: lightning_invoice::Bolt11Invoice =
        sub_sat["pr"].as_str().unwrap().parse().unwrap();
    assert_eq!(sub_sat.amount_milli_satoshis(), Some(21_500));
    let paid = get_json(&app, "/lnurlp/alice/callback?amount=21000").await;
    let invoice: lightning_invoice::Bolt11Invoice = paid["pr"].as_str().unwrap().parse().unwrap();
    assert_eq!(invoice.amount_milli_satoshis(), Some(21_000));
    assert_eq!(committed(&invoice), sha256(metadata.as_bytes()));
    let hash = hex::encode(invoice.payment_hash().as_ref() as &[u8]);
    net.pay_in(&hash).await;
    assert_eq!(balance(&net, &owner), 20_000);
}

/// Its Lightning Addresses are served within the most requests at once,
/// as its management API is: requests whose bodies stall take every place
/// of those arriving, an address's pay request is then unavailable, its
/// health still told, and served again once they are gone.
#[tokio::test]
async fn stalled_requests_hold_no_more_places_than_the_most_arriving_at_once() {
    use axum::body::Bytes;
    let net = Net::with(Config {
        public_urls: vec!["https://pay.test/".into()],
        ..Config::default()
    })
    .await;
    let app = licash_bridge::router(net.bridge.clone());
    let arriving = licash_bridge::MAX_SERVING * licash_serve::ARRIVING_PER_SERVED;
    let stalled: Vec<_> = (0..arriving)
        .map(|_| {
            let body =
                Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
            let request = Request::post(licash_api::bridge::REGISTER)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body)
                .unwrap();
            tokio::spawn(app.clone().oneshot(request))
        })
        .collect();
    let pay_request = "/.well-known/lnurlp/alice";
    let busy = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let busy = call(&app, pay_request, None).await;
            if busy.status == 503 {
                break busy;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("its pay request shed once every place is held");
    let problem: licash_api::Problem = serde_json::from_slice(&busy.body).unwrap();
    assert_eq!(problem.message, "the bridge is too busy now");
    assert_eq!(call(&app, licash_serve::HEALTH, None).await.status, 200);
    for stalled in &stalled {
        stalled.abort();
    }
    for stalled in stalled {
        let _ = stalled.await;
    }
    assert_eq!(call(&app, pay_request, None).await.status, 200);
}

/// A request older than five minutes is not answered: what the bridge
/// answered is remembered only so long, so one replayed later is refused
/// by its age. One not quite so old is answered.
#[tokio::test]
async fn an_nwc_request_older_than_five_minutes_is_not_answered() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    let net = Net::new(false).await;
    let owner = net.owner(0).await;
    let connected = net
        .bridge
        .connect(&owner, &connect(&[Permission::Receive], None))
        .unwrap();
    let uri = NostrWalletConnectUri::parse(&connected.uri).unwrap();
    let sent = |ago: u64| {
        let request = nip47::Request::get_balance();
        let content = Nip47Ciphers::NIP04
            .encrypt(&uri.secret, &uri.public_key, &request.as_json())
            .unwrap();
        EventBuilder::new(Kind::WalletConnectRequest, content)
            .tag(Tag::public_key(uri.public_key))
            .custom_created_at(Timestamp::from_secs(Timestamp::now().as_secs() - ago))
            .finalize(&Keys::new(uri.secret.clone()))
            .unwrap()
    };
    assert!(nwc::answer(&net.bridge, &sent(310)).await.is_none());
    let answered = nwc::answer(&net.bridge, &sent(290)).await;
    assert!(answered.is_some());
}

/// Two bridges, each at its own host.
#[derive(Clone)]
struct Pair {
    a: Router,
    b: Router,
}

const BRIDGE_A: &str = "https://a.test";
const BRIDGE_B: &str = "https://b.test";

impl Transport for Pair {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (app, path) = match url.strip_prefix(BRIDGE_A) {
            Some(path) => (self.a.clone(), path.to_owned()),
            None => (
                self.b.clone(),
                url.strip_prefix(BRIDGE_B).unwrap().to_owned(),
            ),
        };
        async move { Ok(call(&app, &path, body).await) }
    }
}

/// Open bridges at [`BRIDGE_A`] and [`BRIDGE_B`], and a wallet of `seed`
/// reaching both.
async fn two_bridges(seed: u8) -> (Net, Net, Wallet<Pair>, tempfile::TempDir) {
    let open = |url: &str| Config {
        open: true,
        public_urls: vec![url.into()],
        ..Config::default()
    };
    let (a, b) = (
        Net::with(open(BRIDGE_A)).await,
        Net::with(open(BRIDGE_B)).await,
    );
    let (wallet, dir) = reaching_both(&a, &b, seed);
    (a, b, wallet, dir)
}

fn reaching_both(a: &Net, b: &Net, seed: u8) -> (Wallet<Pair>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let pair = Pair {
        a: licash_bridge::router(a.bridge.clone()),
        b: licash_bridge::router(b.bridge.clone()),
    };
    let regtest = ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create(&dir.path().join("w.sqlite"), &[seed; 32], regtest, pair).unwrap();
    (wallet, dir)
}

fn found(url: &str, at_trusted_hub: bool) -> licash_wallet::BridgeCandidate {
    licash_wallet::BridgeCandidate {
        url: url.into(),
        at_trusted_hub,
    }
}

/// A wallet restored from its seed finds the account it has at a bridge
/// before a trusted one, and asking makes no account anywhere.
#[tokio::test]
async fn a_restored_wallet_adopts_the_bridge_it_has_an_account_at() {
    let (a, b, old, _old) = two_bridges(9).await;
    old.add_bridge(BRIDGE_B, None, false).await.unwrap();
    assert_eq!(
        (
            a.bridge.status().unwrap().accounts,
            b.bridge.status().unwrap().accounts
        ),
        (0, 1)
    );

    let (restored, _dir) = reaching_both(&a, &b, 9);
    let candidates = [found(BRIDGE_A, true), found(BRIDGE_B, false)];
    let (added, account) = restored.adopt_bridge(&candidates).await.unwrap();
    assert_eq!(added.url, BRIDGE_B);
    assert!(account.is_some());
    // Registered again, the same account; none made at A by asking there.
    assert_eq!(b.bridge.status().unwrap().accounts, 1);
    assert_eq!(a.bridge.status().unwrap().accounts, 0);

    // Kept: asked nothing, whatever is found.
    let (kept, none) = restored
        .adopt_bridge(&[found(BRIDGE_A, true)])
        .await
        .unwrap();
    assert_eq!((kept.url.as_str(), none), (BRIDGE_B, None));
}

/// Without an account anywhere, the one chosen is registered at alone: the
/// others were asked read-only, which made none.
#[tokio::test]
async fn adopting_registers_at_one_bridge_only() {
    let (a, b, wallet, _dir) = two_bridges(9).await;
    let candidates = [found(BRIDGE_B, false), found(BRIDGE_A, true)];
    let (added, account) = wallet.adopt_bridge(&candidates).await.unwrap();
    assert_eq!(added.url, BRIDGE_A);
    assert_eq!(account.unwrap().balance, 0);
    assert_eq!(a.bridge.status().unwrap().accounts, 1);
    assert_eq!(b.bridge.status().unwrap().accounts, 0);
}

/// What `ACCOUNT` answers a key without an account: a refusal, and no
/// account, which a wallet's restore probe relies on.
#[tokio::test]
async fn an_account_request_of_an_unknown_key_makes_none() {
    let net = Net::new(true).await;
    let app = licash_bridge::router(net.bridge.clone());
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let signed = Signed::sign(
        &secret(5),
        BRIDGE,
        bridge::ACCOUNT,
        i64::try_from(at).unwrap(),
        "{}".into(),
    )
    .unwrap();
    let body = serde_json::to_vec(&signed).unwrap();
    let refused = call(&app, bridge::ACCOUNT, Some(body)).await;
    assert_eq!(refused.status, 409);
    let problem: licash_api::Problem = serde_json::from_slice(&refused.body).unwrap();
    assert_eq!(problem.code, licash_api::Code::Declined);
    assert_eq!(net.bridge.status().unwrap().accounts, 0);
}

/// Pays `amount` of `owner`'s account out to a wallet's code, once.
async fn pay_out(net: &Net, owner: &[u8; 32], to: &Wallet<Both>, id: u8, amount: Msat) {
    let reached = to.hub_urls(HUB).unwrap();
    let code = to.payment_code(&reached[..1]).unwrap().licash.unwrap();
    let payout = bridge::Payout {
        id: hex::encode([id; 32]),
        amount,
        code: code.to_string(),
    };
    let paid = net.bridge.payout(owner, &payout).await.unwrap();
    assert_eq!(paid.state, State::Settled, "{paid:?}");
}

fn donation(id: u8, msat: u64) -> bridge::DustDonation {
    bridge::DustDonation {
        id: hex::encode([id; 32]),
        amount: Msat::from_msat(msat),
    }
}

/// What the account says it may withdraw is paid out exactly: nothing is
/// left, and no dust is offered for what a payout can pay.
#[tokio::test]
async fn an_account_withdraws_all_it_holds_by_the_amount_it_says() {
    let net = Net::new(false).await;
    let owner = net.owner(20_000).await;
    let to = net.user(11, 0).await;
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(account.balance, 19_000);
    // The hub takes 1 sat on a payment in notes.
    assert_eq!((account.withdrawable, account.dust), (Some(18_000), None));
    pay_out(&net, &owner, &to, 1, Msat::from_msat(18_000)).await;
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(
        (account.balance, account.withdrawable, account.dust),
        (0, None, None)
    );
}

/// A payout above the account's balance is refused as the account holding
/// too little, whatever the bridge's own wallet holds: never as the bridge
/// being unavailable.
#[tokio::test]
async fn a_payout_above_the_balance_is_insufficient_not_unavailable() {
    let net = Net::new(false).await;
    let owner = net.owner(20_000).await;
    let to = net.user(11, 0).await;
    let reached = to.hub_urls(HUB).unwrap();
    let code = to.payment_code(&reached[..1]).unwrap().licash.unwrap();
    for (id, amount) in [(1, 19_001), (2, 1_000_000_000_000)] {
        let payout = bridge::Payout {
            id: hex::encode([id; 32]),
            amount: Msat::from_msat(amount),
            code: code.to_string(),
        };
        let refused = net.bridge.payout(&owner, &payout).await;
        assert!(
            matches!(&refused, Err(Error::Insufficient(_))),
            "{refused:?}"
        );
    }
    assert_eq!(balance(&net, &owner), 19_000);
}

/// A balance below what a payout costs is offered to donate to the
/// operator: given once whole, at once and with no fee, and listed in its
/// activity.
#[tokio::test]
async fn a_dust_balance_is_donated_whole_once_with_no_fee() {
    let net = Net::new(false).await;
    let owner = net.owner(20_000).await;
    let to = net.user(11, 0).await;
    pay_out(&net, &owner, &to, 1, Msat::from_msat(17_500)).await;
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(account.balance, 500);
    assert_eq!((account.withdrawable, account.dust), (None, Some(500)));

    // Not what it holds now: refused, nothing taken.
    for stale in [400, 1_000] {
        let refused = net.bridge.donate_dust(&owner, &donation(5, stale));
        assert!(matches!(&refused, Err(Error::Invalid(_))), "{refused:?}");
    }
    assert_eq!(balance(&net, &owner), 500);

    let before = net.bridge.status().unwrap();
    let donated = net.bridge.donate_dust(&owner, &donation(5, 500)).unwrap();
    assert_eq!(donated.amount, Msat::from_msat(500));
    assert_eq!(donated.id, hex::encode([5; 32]));
    let after = net.bridge.status().unwrap();
    assert_eq!((after.held, after.owed), (before.held, before.owed - 500));
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(
        (account.balance, account.withdrawable, account.dust),
        (0, None, None)
    );
    let line = account.activity.iter().find(|a| a.dust_donation).unwrap();
    assert!(line.dust_donation, "{line:?}");
    assert_eq!(
        (line.direction, line.state, line.amount, line.fee),
        (bridge::Direction::Outgoing, State::Settled, 500, 0)
    );
    assert_eq!(line.hash, donated.id);
    assert_eq!(line.created_at, donated.created_at);

    // Asked again under its id: the same donation, nothing debited twice.
    let same = net.bridge.donate_dust(&owner, &donation(5, 500)).unwrap();
    assert_eq!(same, donated);
    let other = net.bridge.donate_dust(&owner, &donation(5, 400));
    assert!(matches!(&other, Err(Error::Invalid(_))), "{other:?}");
    let empty = net.bridge.donate_dust(&owner, &donation(6, 500));
    assert!(matches!(&empty, Err(Error::Invalid(_))), "{empty:?}");
    assert_eq!(
        net.bridge
            .account(&owner)
            .unwrap()
            .activity
            .iter()
            .filter(|a| a.dust_donation)
            .count(),
        1
    );
}

/// What a payout's fee leaves: a balance up to the fee is dust, and one
/// msat more is not.
#[tokio::test]
async fn a_balance_up_to_the_least_fee_is_dust_and_one_msat_more_is_not() {
    for (paid, left, withdrawable, dust) in [
        (17_000, 1_000, None, Some(1_000)),
        (16_999, 1_001, Some(1), None),
    ] {
        let net = Net::new(false).await;
        let owner = net.owner(20_000).await;
        let to = net.user(11, 0).await;
        pay_out(&net, &owner, &to, 1, Msat::from_msat(paid)).await;
        let account = net.bridge.account(&owner).unwrap();
        assert_eq!(
            (account.balance, account.withdrawable, account.dust),
            (left, withdrawable, dust)
        );
        let donated = net.bridge.donate_dust(&owner, &donation(5, left));
        assert_eq!(donated.is_ok(), dust.is_some(), "{donated:?}");
    }
}

/// A balance that a payout can pay, or more than the most offered as
/// dust, is not donated.
#[tokio::test]
async fn a_balance_a_payout_can_pay_or_above_the_dust_cap_is_not_donated() {
    let net = Net::new(false).await;
    let owner = net.owner(6_000).await;
    // 5 sat: 4 pay out with the hub's 1 on top.
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!(
        (account.balance, account.withdrawable, account.dust),
        (5_000, Some(4_000), None)
    );
    let refused = net.bridge.donate_dust(&owner, &donation(5, 5_000));
    assert!(matches!(&refused, Err(Error::Invalid(_))), "{refused:?}");
    assert_eq!(balance(&net, &owner), 5_000);

    let top = net.bridge.top_up(&owner, 20_000).await.unwrap();
    net.pay_in(&top.hash).await;
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!((account.balance, account.dust), (24_000, None));
    let refused = net.bridge.donate_dust(&owner, &donation(6, 24_000));
    assert!(matches!(&refused, Err(Error::Invalid(_))), "{refused:?}");
    assert_eq!(balance(&net, &owner), 24_000);
}

/// A frozen bridge offers and takes no donation.
#[tokio::test]
async fn a_frozen_bridge_takes_no_dust_donation() {
    let net = Net::new(false).await;
    let owner = net.owner(20_000).await;
    let to = net.user(11, 0).await;
    pay_out(&net, &owner, &to, 1, Msat::from_msat(17_500)).await;
    assert_eq!(net.bridge.account(&owner).unwrap().dust, Some(500));
    net.bridge.export(&owner).await.unwrap();
    let account = net.bridge.account(&owner).unwrap();
    assert_eq!((account.withdrawable, account.dust), (None, None));
    let refused = net.bridge.donate_dust(&owner, &donation(5, 500));
    assert!(matches!(&refused, Err(Error::Frozen)), "{refused:?}");
    assert_eq!(balance(&net, &owner), 500);
}

/// A transport losing what the bridge is asked to take as a dust donation:
/// not heard at all (1), or heard and made but not answered (2).
#[derive(Clone)]
struct Mute(Both, Arc<std::sync::atomic::AtomicU8>);

impl Transport for Mute {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let mode = self.1.load(std::sync::atomic::Ordering::SeqCst);
        let asked = url.ends_with(bridge::DUST_DONATION);
        let heard = (asked && mode == 1).then_some(());
        let reached = self.0.request(url, body);
        async move {
            match (asked, mode) {
                _ if heard.is_some() => Err("the bridge is down".into()),
                (true, 2) => {
                    reached.await?;
                    Err("the bridge did not answer".into())
                }
                _ => reached.await,
            }
        }
    }
}

/// A wallet of `seed` holding 200 sat, reaching the bridge through a
/// [`Mute`] set by the second, and an account at the bridge of 500 msat:
/// dust, as a payout costs 1 sat.
async fn dusty_wallet(net: &Net, seed: u8) -> (Wallet<Mute>, Arc<std::sync::atomic::AtomicU8>) {
    let both = Both {
        hub: net.app.clone(),
        bridge: licash_bridge::router(net.bridge.clone()),
        deaf: Arc::default(),
        unheard: Arc::default(),
    };
    let mode = Arc::<std::sync::atomic::AtomicU8>::default();
    let path = net.dir.path().join(format!("dusty-{seed}.sqlite"));
    let regtest = ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create(&path, &[seed; 32], regtest, Mute(both, mode.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    let paid = mint::pay(&net.hub, &net.seed, HUB, &wallet.address(), Msat::sats(200));
    wallet.receive(&paid).unwrap();
    wallet.add_bridge(BRIDGE, None, true).await.unwrap();
    wallet
        .top_up_bridge(BRIDGE, Msat::sats(30), None)
        .await
        .unwrap();
    wallet
        .withdraw_bridge(BRIDGE, Msat::from_msat(28_500))
        .await
        .unwrap();
    let account = wallet.bridge_account(BRIDGE).await.unwrap();
    assert_eq!((account.balance, account.dust), (500, Some(500)));
    (wallet, mode)
}

fn donations(account: &bridge::Account) -> usize {
    account.activity.iter().filter(|a| a.dust_donation).count()
}

/// A wallet donates the dust its account offers, exactly: refused unless
/// it is what the account offers, and made once, shown in the account's
/// activity and the wallet's list.
#[tokio::test]
async fn a_wallet_donates_the_dust_its_account_offers_and_nothing_else() {
    let net = Net::new(true).await;
    let (wallet, _) = dusty_wallet(&net, 9).await;
    assert!(wallet.bridge_dust().unwrap().is_empty());

    for stale in [400, 1_000] {
        let refused = wallet
            .donate_bridge_dust(BRIDGE, Msat::from_msat(stale))
            .await;
        assert!(
            matches!(&refused, Err(licash_wallet::Error::Invalid(_))),
            "{refused:?}"
        );
    }
    assert!(wallet.bridge_dust().unwrap().is_empty());
    assert_eq!(wallet.bridge_account(BRIDGE).await.unwrap().balance, 500);

    let donated = wallet
        .donate_bridge_dust(BRIDGE, Msat::from_msat(500))
        .await
        .unwrap();
    assert_eq!(donated.amount, Msat::from_msat(500));
    assert_eq!(donated.url, BRIDGE);
    assert_eq!(donated.state, licash_wallet::DustState::Done);
    assert_eq!(
        wallet.bridge_dust().unwrap(),
        std::slice::from_ref(&donated)
    );
    let account = wallet.bridge_account(BRIDGE).await.unwrap();
    assert_eq!((account.balance, account.dust), (0, None));
    let line = account.activity.iter().find(|a| a.dust_donation).unwrap();
    assert_eq!(
        (line.hash.as_str(), line.amount),
        (donated.id.as_str(), 500)
    );

    let again = wallet
        .donate_bridge_dust(BRIDGE, Msat::from_msat(500))
        .await;
    assert!(
        matches!(&again, Err(licash_wallet::Error::Invalid(_))),
        "{again:?}"
    );
    assert_eq!(wallet.bridge_dust().unwrap().len(), 1);
}

/// A donation whose answer was lost stays pending, and is settled by
/// asking the bridge again under its id: the bridge made it once.
#[tokio::test]
async fn a_donation_made_but_not_answered_is_settled_without_a_second_one() {
    let net = Net::new(true).await;
    let (wallet, mode) = dusty_wallet(&net, 9).await;
    mode.store(2, std::sync::atomic::Ordering::SeqCst);
    let lost = wallet
        .donate_bridge_dust(BRIDGE, Msat::from_msat(500))
        .await;
    assert!(
        matches!(&lost, Err(licash_wallet::Error::Unavailable { .. })),
        "{lost:?}"
    );
    let kept = wallet.bridge_dust().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, licash_wallet::DustState::Pending);
    wallet.settle_bridge_dust(None).await.unwrap();
    assert_eq!(
        wallet.bridge_dust().unwrap()[0].state,
        licash_wallet::DustState::Pending
    );

    mode.store(0, std::sync::atomic::Ordering::SeqCst);
    wallet.settle_bridge_dust(Some(BRIDGE)).await.unwrap();
    let kept = wallet.bridge_dust().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, licash_wallet::DustState::Done);
    let account = wallet.bridge_account(BRIDGE).await.unwrap();
    assert_eq!((account.balance, donations(&account)), (0, 1));
}

/// A donation the bridge never heard is made when asked again, if the
/// account is still exactly that dust; refused and failed if not.
#[tokio::test]
async fn a_donation_never_heard_is_made_later_only_while_the_account_is_still_that_dust() {
    let net = Net::new(true).await;
    let (wallet, mode) = dusty_wallet(&net, 9).await;
    mode.store(1, std::sync::atomic::Ordering::SeqCst);
    let lost = wallet
        .donate_bridge_dust(BRIDGE, Msat::from_msat(500))
        .await;
    assert!(
        matches!(&lost, Err(licash_wallet::Error::Unavailable { .. })),
        "{lost:?}"
    );
    assert_eq!(wallet.bridge_account(BRIDGE).await.unwrap().balance, 500);
    mode.store(0, std::sync::atomic::Ordering::SeqCst);
    wallet.settle_bridge_dust(None).await.unwrap();
    assert_eq!(
        wallet.bridge_dust().unwrap()[0].state,
        licash_wallet::DustState::Done
    );
    let account = wallet.bridge_account(BRIDGE).await.unwrap();
    assert_eq!((account.balance, donations(&account)), (0, 1));

    let (other, mode) = dusty_wallet(&net, 10).await;
    mode.store(1, std::sync::atomic::Ordering::SeqCst);
    other
        .donate_bridge_dust(BRIDGE, Msat::from_msat(500))
        .await
        .unwrap_err();
    mode.store(0, std::sync::atomic::Ordering::SeqCst);
    other
        .top_up_bridge(BRIDGE, Msat::sats(5), None)
        .await
        .unwrap();
    other.settle_bridge_dust(None).await.unwrap();
    assert_eq!(
        other.bridge_dust().unwrap()[0].state,
        licash_wallet::DustState::Failed
    );
    let account = other.bridge_account(BRIDGE).await.unwrap();
    assert_eq!((account.balance, donations(&account)), (5_500, 0));
}
