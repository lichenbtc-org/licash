//! Lightning invoices paid through a provider in process, for its clients'
//! locks at hub A, from an in-memory Lightning node.

use licash::amount::Msat;
mod hashed;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::sync::{Arc, Mutex};

use hashed::point_under_a_hash;
use licash::spend::{lock_hash, ChainProfile, ProposalId};
use licash_api::{
    swaps::{self, LightningRequest, Part, State},
    Code, Fee, SpendFee,
};
use licash_hub::Timing;
use licash_lightning::{
    fake::{Fake, Outcome},
    Node,
};
use licash_swaps::{Config, Notice, Provider, Stage, MIN_SLACK};
use licash_wallet::{Error, Lock, LockState, Response, Transport, Wallet, ROUTE_BLOCKS};
use net::{Fault, Link, Net, TIMING};

const A: &str = "http://a.test";
const B: &str = "http://b.test";
const PROVIDER: &str = "http://swaps.test";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
/// Locks of up to 141 blocks: room for an invoice's routes and the slack.
const TIMED: Timing = Timing {
    window: 144,
    ..TIMING
};
const CONFIG: Config = Config {
    fee: Fee {
        base: Msat::sats(1),
        ppm: 0,
    },
    min: Msat::sats(5),
    max: Msat::sats(150),
    margin: 6,
    confirm: 4,
};
/// The invoices' final CLTV delta.
const DELTA: u64 = 18;
/// What the client holds at A to start with.
const HELD: u64 = 3_000;

fn terms(node: &Fake) -> swaps::Lightning {
    swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 10_000,
        },
        max: Msat::sats(2_000),
        slack: 24,
        notes: Vec::new(),
    }
}

struct Eco {
    net: Arc<Net>,
    dir: tempfile::TempDir,
    node: Arc<Fake>,
    provider: Option<Provider<Link>>,
    client: Wallet<Link>,
}

impl Eco {
    /// Hub A, a provider paying invoices through its node, and a client
    /// holding 3,000 at A.
    async fn new() -> Self {
        let net = Net::new();
        net.start_timed(A, FEE, TIMED);
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[0x50; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        let node = Arc::new(Fake::new());
        let provider = Provider::create(wallet, CONFIG)
            .unwrap()
            .pay_lightning(node.clone(), terms(&node))
            .unwrap();
        let client = Wallet::create(
            &dir.path().join("client.sqlite"),
            &[0xc1; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        client.add_hub(A).await.unwrap();
        // In twenty notes: a lock leaves its change pending until it is
        // settled, and tests lock more than once.
        for _ in 0..20 {
            client
                .receive(&net.pay(A, &client.address(), HELD / 20))
                .unwrap();
        }
        let eco = Self {
            net,
            dir,
            node,
            provider: Some(provider),
            client,
        };
        eco.sync_node();
        eco
    }

    fn provider(&self) -> &Provider<Link> {
        self.provider.as_ref().unwrap()
    }

    /// The provider, stopped and opened again over the same node.
    fn restart(&mut self) {
        drop(self.provider.take());
        let wallet = Wallet::open(
            &self.dir.path().join("wallet.sqlite"),
            Link(self.net.clone()),
        )
        .unwrap();
        let provider = Provider::open(wallet, CONFIG)
            .unwrap()
            .pay_lightning(self.node.clone(), terms(&self.node))
            .unwrap();
        self.provider = Some(provider);
    }

    fn height(&self) -> u32 {
        self.net.view(A).height()
    }

    /// The node follows the hub's chain.
    fn sync_node(&self) {
        self.node.tip(self.height(), [0; 32]);
    }

    fn mine(&self, blocks: u32) {
        self.net.mine(A, blocks, None);
        self.sync_node();
    }

    /// An invoice of another node for `sat` under the hash of `preimage`,
    /// paid as `outcome` says, and a lock of the client paying it and the
    /// provider's fee to the provider, expiring at `expiry`.
    async fn lock(
        &self,
        sat: u64,
        preimage: [u8; 32],
        outcome: Outcome,
        expiry: u32,
    ) -> (String, Lock) {
        let hash = lock_hash(&preimage);
        let request = self.node.invoice(sat * 1000, hash, DELTA, outcome);
        let pays = terms(&self.node).pays(Msat::sats(sat));
        let address = self.provider().wallet().address();
        let lock = self
            .client
            .lock(A, &address, pays, hash, Some(expiry))
            .await
            .unwrap();
        (request, lock)
    }

    fn request(&self, lock: &Lock, request: &str) -> LightningRequest {
        let address = self.net.hub(A).info().address;
        LightningRequest::new(&address, &lock_id(lock), request)
    }

    /// The provider follows its payments and swaps: none pending.
    async fn follow(&self) {
        let pending = self.provider().follow_invoices().await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
        self.provider().step().await.unwrap();
    }

    fn stage(&self) -> Stage {
        self.provider().records(1).unwrap()[0].stage
    }

    /// What the provider holds at A.
    fn provider_held(&self) -> Msat {
        let balance = self.provider().wallet().balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == A)
            .map_or(Msat::ZERO, |b| b.available)
    }

    fn alerts(&self) -> Vec<String> {
        let events = self.provider().events(0, 100).unwrap();
        events
            .iter()
            .filter_map(|e| match e.notice() {
                Some(Notice::Alert { message }) => Some(message),
                _ => None,
            })
            .collect()
    }
}

fn lock_id(lock: &Lock) -> ProposalId {
    ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap())
}

/// The latest expiry the routes of an invoice of [`DELTA`] leave the
/// provider's slack before, at the hub's height `tip`: one block more is
/// enough.
fn soonest(tip: u32) -> u32 {
    tip + 24 + DELTA as u32 + 3
}

#[tokio::test]
async fn an_invoice_paid_pays_the_provider_the_clients_lock() {
    let eco = Eco::new().await;
    let info = eco.provider().info().unwrap();
    assert_eq!(info.lightning, Some(terms(&eco.node)));
    let preimage = [7; 32];
    let expiry = eco.height() + 100;
    let (request, lock) = eco
        .lock(1_000, preimage, Outcome::Pay(preimage), expiry)
        .await;
    let asked = eco.request(&lock, &request);
    let answer = eco.provider().take_invoice(&asked).await.unwrap();
    assert_eq!(
        (answer.state, answer.amount),
        (State::Accepted, Msat::sats(1_000))
    );
    assert_eq!(answer.preimage, None);
    // Along routes ending the slack before the lock expires, for at most
    // the provider's fee.
    let sent = eco.node.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].cltv_limit, expiry - eco.height() - 24);
    assert_eq!(sent[0].fee_limit, 2 + 10);
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.to, "lightning:regtest");
    assert_eq!(
        (record.amount, record.fee, record.paid),
        (Msat::sats(1_000), Msat::sats(12), Msat::sats(1_012))
    );
    assert_eq!(record.expiry, expiry - 24);
    assert_eq!(eco.provider().open_invoices().unwrap(), 1);

    // Paid: the preimage claims the client's lock.
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.provider_held(), Msat::sats(1_012));
    let id = lock_id(&lock);
    let answer = eco.provider().invoice(&id).unwrap().unwrap();
    assert_eq!(answer.state, State::Done);
    assert_eq!(answer.preimage().unwrap(), Some(preimage));
    assert!(eco.provider().swap(&id).unwrap().is_none());
    assert!(eco.provider().payout(&id).unwrap().is_none());
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Paid(preimage));
    let stats = eco.provider().stats().unwrap();
    assert_eq!((stats.done, stats.earned), (1, Msat::sats(12)));
    assert_eq!(eco.provider().open_invoices().unwrap(), 0);

    // The same request again, its invoice written otherwise, answers where
    // it stands; another invoice for the lock is declined.
    let again = LightningRequest {
        request: format!(" {}\n", request.to_uppercase()),
        ..asked
    };
    let answer = eco.provider().take_invoice(&again).await.unwrap();
    assert_eq!(answer.state, State::Done);
    let other = eco.node.invoice(1_000_000, [9; 32], DELTA, Outcome::Hang);
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&lock, &other))
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Declined);
}

#[tokio::test]
async fn a_failed_payment_leaves_the_lock_to_be_refunded_once_expired() {
    let eco = Eco::new().await;
    let expiry = eco.height() + 60;
    let failed = Outcome::Fail("FAILURE_REASON_NO_ROUTE".into());
    let (request, lock) = eco.lock(500, [3; 32], failed, expiry).await;
    let answer = eco
        .provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    assert_eq!(answer.state, State::Accepted);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    let answer = eco.provider().invoice(&lock_id(&lock)).unwrap().unwrap();
    assert_eq!(answer.state, State::Failed);
    assert!(answer.reason.unwrap().contains("NO_ROUTE"));
    assert_eq!(eco.provider().stats().unwrap().failed, 1);

    // The client's notes wait for the lock to expire at depth.
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Locked);
    eco.mine(expiry - eco.height() + 1);
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Refunded);
    assert_eq!(eco.provider_held(), Msat::sats(0));
}

#[tokio::test]
async fn a_preimage_the_node_bought_before_the_payment_claims_no_lock() {
    let eco = Eco::new().await;
    let preimage = [8; 32];
    // An hour ago the node paid another invoice under the hash, by hand:
    // it pays this one no more, and shows that payment as made.
    eco.node.paid_before(lock_hash(&preimage), preimage, 3_600);
    let expiry = eco.height() + 100;
    let (request, lock) = eco.lock(1_000, preimage, Outcome::Hang, expiry).await;
    eco.provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    let answer = eco.provider().invoice(&lock_id(&lock)).unwrap().unwrap();
    assert_eq!((answer.state, answer.preimage), (State::Failed, None));
    let reason = answer.reason.unwrap();
    assert!(reason.contains("paid its hash before"), "{reason}");
    // The client's lock is left to be refunded.
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(eco.provider_held(), Msat::ZERO);
}

#[tokio::test]
async fn a_failed_payment_is_released_and_its_client_refunded_at_once_but_one_under_way_is_not() {
    let eco = Eco::new().await;
    let expiry = eco.height() + 60;
    let hub = eco.net.hub(A).info().address;
    let failed = Outcome::Fail("FAILURE_REASON_NO_ROUTE".into());
    let (request, lock) = eco.lock(500, [3; 32], failed, expiry).await;
    let release = swaps::ReleaseRequest::new(&hub, &lock_id(&lock));
    eco.provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    // Under way: the node may yet pay it.
    let declined = eco.provider().release(&release).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(!eco.provider().wallet().gave_up(&lock.id).unwrap());

    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    let released = eco.provider().release(&release).await.unwrap();
    let refunded = eco
        .client
        .refund_released(&lock.id, vec![released.decode().unwrap()])
        .await
        .unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
    assert_eq!(eco.stage(), Stage::Failed);
    assert!(eco.provider().follow_invoices().await.unwrap().is_empty());
    assert_eq!(eco.provider_held(), Msat::sats(0));

    // A payment started and hanging is never released.
    let (request, hanging) = eco.lock(500, [4; 32], Outcome::Hang, expiry).await;
    eco.provider()
        .take_invoice(&eco.request(&hanging, &request))
        .await
        .unwrap();
    let release = swaps::ReleaseRequest::new(&hub, &lock_id(&hanging));
    let declined = eco.provider().release(&release).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);

    // A lock released before it was asked for is never paid for.
    let (request, unasked) = eco.lock(500, [5; 32], Outcome::Hang, expiry).await;
    let release = swaps::ReleaseRequest::new(&hub, &lock_id(&unasked));
    eco.provider().release(&release).await.unwrap();
    let declined = eco
        .provider()
        .take_invoice(&eco.request(&unasked, &request))
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("released"), "{declined:?}");
    assert_eq!(eco.node.sent().len(), 2);
}

#[tokio::test]
async fn a_payment_the_node_lost_is_started_again_after_a_restart() {
    let mut eco = Eco::new().await;
    let preimage = [5; 32];
    let hash = lock_hash(&preimage);
    let expiry = eco.height() + 100;
    let (request, lock) = eco.lock(800, preimage, Outcome::Hang, expiry).await;
    eco.provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Accepted);

    // Stopped, its node restored from a backup that never heard of the
    // payment: the provider asks it again, in time still.
    eco.restart();
    eco.node.resolve(hash, Outcome::Pay(preimage));
    eco.node.forget(hash);
    eco.mine(10);
    eco.follow().await;
    let sent = eco.node.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].cltv_limit, expiry - 24 - eco.height());
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Paid(preimage));
}

#[tokio::test]
async fn a_payment_unresolved_past_its_routes_alerts_the_operator_once() {
    let eco = Eco::new().await;
    let preimage = [6; 32];
    let expiry = soonest(eco.height()) + 2;
    let (request, lock) = eco.lock(300, preimage, Outcome::Hang, expiry).await;
    eco.provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    let deadline = eco.provider().records(1).unwrap()[0].expiry;
    eco.mine(deadline - eco.height());
    eco.follow().await;
    eco.follow().await;
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("unresolved"), "{alerts:?}");
    // Still in flight: the node's word alone resolves it.
    assert_eq!(eco.stage(), Stage::Accepted);
    eco.node
        .resolve(lock_hash(&preimage), Outcome::Pay(preimage));
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
}

#[tokio::test]
async fn an_invoice_of_the_providers_own_node_is_paid_like_any_other() {
    let eco = Eco::new().await;
    let tip = eco.height();
    let hash = lock_hash(&[8; 32]);
    // Another user of the same node asks for it: a held invoice of the node.
    let own = eco.node.hold(hash, 100_000, 40, 3600, None).await.unwrap();
    let address = eco.provider().wallet().address();
    let pays = terms(&eco.node).pays(Msat::from_msat(100_000));
    let lock = eco
        .client
        .lock(A, &address, pays, hash, Some(tip + 100))
        .await
        .unwrap();
    let answer = eco
        .provider()
        .take_invoice(&eco.request(&lock, &own))
        .await
        .unwrap();
    assert_eq!(
        (answer.state, answer.amount),
        (State::Accepted, Msat::sats(100))
    );
    // The node was asked to pay it, itself included as the payee.
    let sent = eco.node.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].request, own);
}

#[tokio::test]
async fn invoices_the_provider_does_not_pay_for_a_lock_are_declined() {
    let eco = Eco::new().await;
    let declined = |problem: licash_api::Problem, why: &str| {
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains(why), "{why}: {problem:?}");
    };
    let tip = eco.height();

    // A lock under another hash than the invoice's.
    let (_, lock) = eco.lock(100, [1; 32], Outcome::Hang, tip + 100).await;
    let other = eco.node.invoice(100_000, [0xee; 32], DELTA, Outcome::Hang);
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&lock, &other))
        .await
        .unwrap_err();
    declined(problem, "hash");

    // One paying less than the invoice and the fee.
    let hash = lock_hash(&[2; 32]);
    let request = eco.node.invoice(200_000, hash, DELTA, Outcome::Hang);
    let address = eco.provider().wallet().address();
    let short = eco
        .client
        .lock(A, &address, Msat::sats(200), hash, Some(tip + 100))
        .await
        .unwrap();
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&short, &request))
        .await
        .unwrap_err();
    declined(problem, "pays");

    // One expiring too soon for routes ending the slack before.
    let (request, early) = eco
        .lock(100, [3; 32], Outcome::Hang, soonest(tip) - 1)
        .await;
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&early, &request))
        .await
        .unwrap_err();
    declined(problem, "too soon");

    // An invoice above the most it pays.
    let (request, big) = eco.lock(2_001, [4; 32], Outcome::Hang, tip + 100).await;
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&big, &request))
        .await
        .unwrap_err();
    declined(problem, "most");
    let hash = lock_hash(&[8; 32]);
    let pays = terms(&eco.node).pays(Msat::from_msat(100_000));
    let lock = eco
        .client
        .lock(A, &address, pays, hash, Some(tip + 100))
        .await
        .unwrap();

    // Nothing was recorded, nor paid.
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.node.sent().is_empty());
    // Not an invoice at all.
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&lock, "lnbcrt1nothing"))
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Invalid, "{problem:?}");
}

#[tokio::test]
async fn a_point_lock_under_the_invoices_hash_is_declined_before_the_invoice_is_paid() {
    let eco = Eco::new().await;
    eco.net.open_point_locks(A);
    let (preimage, hash, point) = point_under_a_hash();
    let request = eco
        .node
        .invoice(100_000, hash, DELTA, Outcome::Pay(preimage));
    let pays = terms(&eco.node).pays(Msat::sats(100));
    let address = eco.provider().wallet().address();
    let lock = eco
        .client
        .lock_point(A, &address, pays, &point, Some(eco.height() + 100))
        .await
        .unwrap();
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Declined, "{problem:?}");
    assert!(problem.message.contains("point lock"), "{problem:?}");
    assert!(eco.node.sent().is_empty());
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.provider().invoice(&lock_id(&lock)).unwrap().is_none());
}

#[tokio::test]
async fn a_provider_without_lightning_terms_pays_no_invoice() {
    let net = Net::new();
    net.start_timed(A, FEE, TIMED);
    let dir = tempfile::tempdir().unwrap();
    let wallet = |name: &str| {
        Wallet::create(
            &dir.path().join(name),
            &[0x50; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap()
    };
    let provider = Provider::create(wallet("w.sqlite"), CONFIG).unwrap();
    assert_eq!(provider.info().unwrap().lightning, None);
    let node = Arc::new(Fake::new());
    let request = node.invoice(1_000, [1; 32], DELTA, Outcome::Hang);
    let asked = LightningRequest::new(
        &net.hub(A).info().address,
        &ProposalId::from_bytes([1; 32]),
        &request,
    );
    let problem = provider.take_invoice(&asked).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    // Nor with too little slack to claim in.
    let slack = MIN_SLACK - 1;
    let too_little = swaps::Lightning {
        slack,
        ..terms(&node)
    };
    let other = Provider::create(wallet("o.sqlite"), CONFIG).unwrap();
    assert!(matches!(
        other.pay_lightning(node, too_little),
        Err(licash_swaps::Error::Setup(_))
    ));
}

/// A client's way to the hub and the provider.
#[derive(Clone)]
struct Via(Arc<Net>, Arc<Provider<Link>>);

/// [`Via`], but the provider never hears what it is asked to pay.
#[derive(Clone)]
struct Unheard(Via);

impl Transport for Unheard {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let asked = url == format!("{PROVIDER}{}", swaps::LIGHTNING_SWAPS);
        let answer = self.0.request(url, body);
        async move {
            match asked {
                true => Err("connection reset".into()),
                false => answer.await,
            }
        }
    }
}

impl Transport for Via {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (net, provider, url) = (self.0.clone(), self.1.clone(), url.to_owned());
        async move {
            let Some(path) = url.strip_prefix(PROVIDER) else {
                return net.serve(&url, body);
            };
            let answer = match (path, body) {
                (swaps::SWAPS_INFO, None) => {
                    Ok(serde_json::to_vec(&provider.info().unwrap()).unwrap())
                }
                (swaps::LIGHTNING_QUOTE, Some(body)) => {
                    let quote: swaps::LightningQuote = serde_json::from_slice(&body).unwrap();
                    provider
                        .quote_invoice(&quote, None)
                        .await
                        .map(|answer| serde_json::to_vec(&answer).unwrap())
                }
                (swaps::LIGHTNING_SWAPS, Some(body)) => {
                    let request: LightningRequest = serde_json::from_slice(&body).unwrap();
                    provider
                        .take_invoice(&request)
                        .await
                        .map(|answer| serde_json::to_vec(&answer).unwrap())
                }
                _ => Err(licash_api::Problem::invalid("no such route")),
            };
            Ok(match answer {
                Ok(body) => Response { status: 200, body },
                Err(problem) => Response {
                    status: problem.code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                },
            })
        }
    }
}

/// Hub A, a provider paying invoices through its node, and a client
/// holding 3,000 at A reaching both.
async fn via() -> (
    Arc<Net>,
    tempfile::TempDir,
    Arc<Fake>,
    Arc<Provider<Link>>,
    Wallet<Via>,
) {
    let net = Net::new();
    net.start_timed(A, FEE, TIMED);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("wallet.sqlite"),
        &[0x50; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(A).await.unwrap();
    let node = Arc::new(Fake::new());
    node.tip(net.view(A).height(), [0; 32]);
    let provider = Provider::create(wallet, CONFIG)
        .unwrap()
        .pay_lightning(node.clone(), terms(&node))
        .unwrap();
    let provider = Arc::new(provider);
    let client = Wallet::create(
        &dir.path().join("client.sqlite"),
        &[0xc1; 32],
        ChainProfile::Core30DefaultRegtest,
        Via(net.clone(), provider.clone()),
    )
    .unwrap();
    client.add_hub(A).await.unwrap();
    client
        .receive(&net.pay(A, &client.address(), HELD))
        .unwrap();
    (net, dir, node, provider, client)
}

#[tokio::test]
async fn an_invoice_of_the_providers_own_node_is_locked_for_a_circular_route() {
    let (net, _dir, node, provider, client) = via().await;
    let hash = lock_hash(&[9; 32]);
    let own = node
        .hold(hash, 1_000_000, DELTA as u32, 3600, None)
        .await
        .unwrap();
    let tip = net.view(A).height();
    let lock = client
        .pay_invoice_via(PROVIDER, A, &own, Msat::sats(100))
        .await
        .unwrap();
    // Later than any other route's, up to the latest the hub admits.
    assert_eq!(lock.state, LockState::Locked);
    assert!(lock.expiry > tip + 24 + DELTA as u32 + 3 + ROUTE_BLOCKS);
    assert_eq!(node.sent().len(), 1);
    assert_eq!(node.sent()[0].request, own);
    drop(provider);
}

#[tokio::test]
async fn a_wallet_pays_an_invoice_through_a_provider_once() {
    let (net, _dir, node, provider, client) = via().await;
    let preimage = [7; 32];
    let request = node.invoice(
        1_000_000,
        lock_hash(&preimage),
        DELTA,
        Outcome::Pay(preimage),
    );
    let tip = net.view(A).height();
    let lock = client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    // To the provider, the invoice and its fee, expiring once its routes
    // and its slack end, and a hop more.
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(lock.payee, provider.wallet().address());
    assert_eq!(lock.amount, terms(&node).pays(Msat::from_msat(1_000_000)));
    assert_eq!(lock.expiry, tip + 24 + DELTA as u32 + 3 + ROUTE_BLOCKS);
    assert_eq!(node.sent().len(), 1);

    provider.follow_invoices().await.unwrap();
    let paid = client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid(preimage));
    // Asked again: the same lock, paid, and nothing more locked or paid.
    let again = client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(
        (again.id, again.state),
        (lock.id, LockState::Paid(preimage))
    );
    assert_eq!(client.locks().unwrap().len(), 1);
    assert_eq!(node.sent().len(), 1);
}

/// A payment whose record cannot be read is told pending; the others
/// are followed all the same.
#[tokio::test]
async fn a_payment_unread_holds_back_none_of_the_others() {
    let (_net, dir, node, provider, client) = via().await;
    let preimage = [7; 32];
    let request = node.invoice(
        1_000_000,
        lock_hash(&preimage),
        DELTA,
        Outcome::Pay(preimage),
    );
    let lock = client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    // A paid one, followed first, its lock unreadable.
    let db = rusqlite::Connection::open(dir.path().join("wallet.sqlite")).unwrap();
    db.execute(
        "INSERT INTO provider_swaps (id, hash, from_url, to_url, address, amount, fee, paid,
             expiry_from_height, expiry_height, lock, preimage, state, created_at, updated_at,
             kind)
         VALUES (?1, ?1, 'a', 'b', X'00', 0, 0, 0, 0, 0, X'00', ?1, 'paid', 0, 0, 'lightning')",
        [[9u8; 32]],
    )
    .unwrap();
    let pending = provider.follow_invoices().await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].0, hex::encode([9; 32]));
    let paid = client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid(preimage));
}

#[tokio::test]
async fn a_payment_a_provider_gave_up_leaves_one_lock_to_expire() {
    let (_net, _dir, node, provider, client) = via().await;
    let failed = Outcome::Fail("FAILURE_REASON_NO_ROUTE".into());
    let request = node.invoice(500_000, lock_hash(&[3; 32]), DELTA, failed);
    let lock = client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!((lock.state, lock.failure), (LockState::Locked, None));
    provider.follow_invoices().await.unwrap();
    // Asked again: the provider says it failed, which the lock records.
    let again = client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!((&again.id, &again.state), (&lock.id, &LockState::Locked));
    assert!(again.failure.unwrap().contains("NO_ROUTE"));
    assert_eq!(client.locks().unwrap().len(), 1);
}

#[tokio::test]
async fn a_wallet_locks_nothing_for_a_provider_asking_too_much() {
    let (_net, _dir, node, _provider, client) = via().await;
    let request = node.invoice(1_000_000, lock_hash(&[4; 32]), DELTA, Outcome::Hang);
    // Its fee is 2 sat and 1%: 12.
    match client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(11))
        .await
    {
        Err(Error::FeeRose {
            agreed,
            asked,
            reason,
            ..
        }) if agreed == Msat::sats(11) && asked == Msat::sats(12) => {
            assert!(reason.contains("fee of 12 sat"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    // Nor for an invoice whose final delta outlasts the hub's locks.
    let long = node.invoice(1_000_000, lock_hash(&[5; 32]), 200, Outcome::Hang);
    match client
        .pay_invoice_via(PROVIDER, A, &long, Msat::sats(100))
        .await
    {
        Err(Error::Invalid(why)) => assert!(why.contains("outlast"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(client.locks().unwrap().is_empty());
    assert!(node.sent().is_empty());
}

/// A payment through a provider whose lock, as its hub's fee on it signs
/// it, costs more than was quoted in all locks nothing: its hub raising its
/// fee after the quote is not paid it. Within the quote, it is paid.
#[tokio::test]
async fn a_wallet_locks_nothing_for_a_lock_fee_past_what_was_quoted_in_all() {
    let (_net, _dir, node, _provider, client) = via().await;
    let request = node.invoice(1_000_000, lock_hash(&[6; 32]), DELTA, Outcome::Hang);
    let quote = client
        .invoice_quote_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    // The lock's fee, and the split of the change before it.
    assert_eq!(quote.lock_fee, FEE.base + FEE.base, "{quote:?}");
    let all = quote.costs();
    // Below the lock's fee alone: refused, nothing paid, not the split.
    let refused = client
        .pay_invoice_via_within(
            PROVIDER,
            A,
            &request,
            Msat::sats(100),
            Some(all - Msat::sats(2)),
        )
        .await;
    match refused {
        Err(Error::FeeRose { agreed, asked, .. }) => {
            assert_eq!((agreed, asked), (all - Msat::sats(2), all - FEE.base))
        }
        other => panic!("{other:?}"),
    }
    assert!(client.locks().unwrap().is_empty());
    assert!(client.sends().unwrap().is_empty());
    assert!(node.sent().is_empty());
    assert_eq!(client.balance().unwrap()[0].available, Msat::sats(HELD));

    // Between the lock's fee alone and the quote: locked, its change in the
    // lock, the split skipped as it would pass the ceiling.
    let lock = client
        .pay_invoice_via_within(PROVIDER, A, &request, Msat::sats(100), Some(all - FEE.base))
        .await
        .unwrap();
    assert_eq!(lock.fee, FEE.base);
    assert!(client.sends().unwrap().is_empty());
    assert_eq!(client.balance().unwrap()[0].available, Msat::sats(0));
}

/// Within the quote in all, a payment's change is split off before its
/// lock, which then pays the hub its fee alone.
#[tokio::test]
async fn a_wallet_splits_its_change_off_a_lock_within_what_was_quoted_in_all() {
    let (_net, _dir, node, _provider, client) = via().await;
    let request = node.invoice(1_000_000, lock_hash(&[6; 32]), DELTA, Outcome::Hang);
    let quote = client
        .invoice_quote_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    let lock = client
        .pay_invoice_via_within(PROVIDER, A, &request, Msat::sats(100), Some(quote.costs()))
        .await
        .unwrap();
    assert_eq!(lock.fee + FEE.base, quote.lock_fee);
    assert_eq!(client.sends().unwrap().len(), 1);
    let kept = Msat::sats(HELD) - lock.amount - lock.fee - FEE.base;
    assert_eq!(client.balance().unwrap()[0].available, kept);
}

#[tokio::test]
async fn a_payment_the_provider_never_heard_of_is_asked_for_again() {
    let (net, dir, node, provider, client) = via().await;
    let path = dir.path().join("client.sqlite");
    drop(client);
    let unheard = Unheard(Via(net.clone(), provider.clone()));
    let client = Wallet::open(&path, unheard).unwrap();
    let preimage = [8; 32];
    let request = node.invoice(
        1_000_000,
        lock_hash(&preimage),
        DELTA,
        Outcome::Pay(preimage),
    );
    let tip = net.view(A).height();
    let quote = client
        .invoice_quote_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    let lock = client
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await
        .unwrap();
    // As quoted: the invoice and the provider's fee locked, expiring then,
    // its notes back that many blocks from now should it fail.
    assert_eq!(lock.amount, quote.amount + quote.fee);
    assert_eq!(lock.expiry, quote.expiry);
    assert_eq!(quote.refund_blocks, quote.expiry - tip + TIMED.min_depth);
    // Locked, but the provider never heard of it: recorded with the lock.
    assert_eq!((&lock.state, &lock.failure), (&LockState::Locked, &None));
    let recorded = lock.via.clone().unwrap();
    assert_eq!(recorded.provider, PROVIDER);
    assert_eq!(recorded.invoice, request);
    assert!(node.sent().is_empty());

    // Opened again, as once the app is back: resuming asks the provider.
    drop(client);
    let client = Wallet::open(&path, Via(net, provider.clone())).unwrap();
    client.resume().await.unwrap();
    assert_eq!(node.sent().len(), 1);
    provider.follow_invoices().await.unwrap();
    let paid = client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid(preimage));
    assert_eq!(paid.via, Some(recorded));
}

#[tokio::test]
async fn the_provider_pays_no_more_than_its_channels_do() {
    let eco = Eco::new().await;
    // As the operator set it, while the channels pay more.
    assert_eq!(eco.provider().lightning_now().await, Some(terms(&eco.node)));
    // 988.118 and the fee of 2 and 1% on it pay 1,000, all the channels
    // hold, to the millisatoshi.
    eco.node.channels(1_000, 0);
    let now = eco.provider().lightning_now().await.unwrap();
    assert_eq!(now.max, Msat::from_msat(988_118));
    assert_eq!(now.pays(Msat::from_msat(988_118)), Msat::sats(1_000));
    assert!(now.pays(Msat::from_msat(988_119)) > Msat::sats(1_000));
    assert_eq!(
        eco.provider().info().unwrap().lightning,
        Some(terms(&eco.node))
    );

    // One more is declined before the node is asked, nothing recorded.
    let expiry = eco.height() + 100;
    let (request, lock) = eco.lock(989, [4; 32], Outcome::Hang, expiry).await;
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(problem.message.contains("channels"), "{}", problem.message);
    assert!(eco.node.sent().is_empty());
    assert!(eco.provider().records(1).unwrap().is_empty());
    // As much is paid.
    let (request, lock) = eco.lock(988, [5; 32], Outcome::Hang, expiry).await;
    let answer = eco
        .provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    assert_eq!(answer.state, State::Accepted);
    assert_eq!(eco.node.sent().len(), 1);

    // A node not answering pays nothing, as far as clients are told.
    eco.node.down(true);
    assert_eq!(
        eco.provider().lightning_now().await.unwrap().max,
        Msat::sats(0)
    );
}

#[tokio::test]
async fn an_invoice_under_way_for_one_lock_is_not_paid_for_another() {
    let eco = Eco::new().await;
    let preimage = [6; 32];
    let expiry = eco.height() + 100;
    let (request, first) = eco.lock(500, preimage, Outcome::Hang, expiry).await;
    let answer = eco
        .provider()
        .take_invoice(&eco.request(&first, &request))
        .await
        .unwrap();
    assert_eq!(answer.state, State::Accepted);
    // Another lock of the client's, under the same hash, for the same
    // invoice: declined before the node is asked to pay it again.
    let address = eco.provider().wallet().address();
    let pays = terms(&eco.node).pays(Msat::from_msat(500_000));
    let second = eco
        .client
        .lock(A, &address, pays, lock_hash(&preimage), Some(expiry))
        .await
        .unwrap();
    assert_ne!(second.id, first.id);
    let problem = eco
        .provider()
        .take_invoice(&eco.request(&second, &request))
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert_eq!(eco.node.sent().len(), 1);
    assert_eq!(eco.provider().records(2).unwrap().len(), 1);
}

impl Eco {
    /// Hub B, timed as A is, known to the provider and to the client, which
    /// holds as much there as at A.
    async fn second_hub(&self) {
        self.net.start_timed(B, FEE, TIMED);
        self.provider().wallet().add_hub(B).await.unwrap();
        self.client.add_hub(B).await.unwrap();
        for _ in 0..20 {
            let note = self.net.pay(B, &self.client.address(), HELD / 20);
            self.client.receive(&note).unwrap();
        }
    }

    fn address(&self, url: &str) -> licash::address::Address {
        self.net.hub(url).info().address
    }

    /// The client's lock of `msat` to the provider at `url`, under `hash`,
    /// expiring at `expiry`.
    async fn part(&self, url: &str, msat: Msat, hash: [u8; 32], expiry: u32) -> Lock {
        let address = self.provider().wallet().address();
        let lock = self.client.lock(url, &address, msat, hash, Some(expiry));
        lock.await.unwrap()
    }

    /// An invoice of `sat` under the hash of `preimage`, and the client's
    /// locks paying it and the provider's fee, 600 of the sum at A, expiring
    /// at `expiry`, and the rest at B, expiring at `expiry_b`.
    async fn split(
        &self,
        sat: u64,
        preimage: [u8; 32],
        outcome: Outcome,
        expiry: u32,
        expiry_b: u32,
    ) -> (String, Lock, Lock) {
        let hash = lock_hash(&preimage);
        let request = self.node.invoice(sat * 1000, hash, DELTA, outcome);
        let pays = terms(&self.node).pays(Msat::sats(sat));
        let first = Msat::sats(600);
        let a = self.part(A, first, hash, expiry).await;
        let b = self.part(B, pays - first, hash, expiry_b).await;
        (request, a, b)
    }

    /// The request for the invoice, paid by the lock `a` at A and `b` at B.
    fn request_of(&self, a: &Lock, b: &Lock, request: &str) -> LightningRequest {
        self.request(a, request)
            .with_part(Part::new(&self.address(B), &lock_id(b)))
    }

    /// What the provider holds at `url`.
    fn held_at(&self, url: &str) -> Msat {
        let balance = self.provider().wallet().balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == url)
            .map_or(Msat::ZERO, |b| b.available)
    }

    /// The states of the parts beside the first lock, by position.
    fn part_states(&self) -> Vec<String> {
        let db = rusqlite::Connection::open(self.dir.path().join("wallet.sqlite")).unwrap();
        let mut stmt = db
            .prepare("SELECT state FROM provider_parts ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

#[tokio::test]
async fn an_invoice_paid_by_locks_at_two_hubs_pays_the_provider_both_parts() {
    let eco = Eco::new().await;
    eco.second_hub().await;
    let features = eco.provider().info().unwrap().features;
    assert!(features.iter().any(|f| f == swaps::FEATURE_PARTS));
    let preimage = [7; 32];
    // The second part expires sooner: the routes end before it.
    let (expiry, sooner) = (eco.height() + 100, eco.height() + 80);
    let (request, a, b) = eco
        .split(1_000, preimage, Outcome::Pay(preimage), expiry, sooner)
        .await;
    let asked = eco.request_of(&a, &b, &request);
    let json = serde_json::to_string(&asked).unwrap();
    assert_eq!(
        serde_json::from_str::<LightningRequest>(&json).unwrap(),
        asked
    );

    let answer = eco.provider().take_invoice(&asked).await.unwrap();
    assert_eq!(
        (answer.state, answer.amount),
        (State::Accepted, Msat::sats(1_000))
    );
    let sent = eco.node.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].cltv_limit, sooner - eco.height() - 24);
    assert_eq!(sent[0].fee_limit, 2 + 10);
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(
        (record.amount, record.fee, record.paid),
        (Msat::sats(1_000), Msat::sats(12), Msat::sats(1_012))
    );
    assert_eq!(record.expiry, sooner - 24);
    assert_eq!(eco.part_states(), ["open"]);
    assert_eq!(eco.provider().exposure(A).unwrap(), Msat::sats(600));
    assert_eq!(eco.provider().exposure(B).unwrap(), Msat::sats(412));
    // Asked again, the same payment; with another part set, another.
    let again = eco.provider().take_invoice(&asked).await.unwrap();
    assert_eq!(again.state, State::Accepted);
    let bare = eco.request(&a, &request);
    let declined = eco.provider().take_invoice(&bare).await.unwrap_err();
    assert!(declined.message.contains("another swap"), "{declined:?}");
    assert_eq!(eco.node.sent().len(), 1);

    // Paid: the preimage claims both locks.
    assert_eq!(eco.held_at(A) + eco.held_at(B), Msat::ZERO);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.held_at(A), Msat::sats(600));
    assert_eq!(eco.held_at(B), Msat::sats(412));
    let answer = eco.provider().invoice(&lock_id(&a)).unwrap().unwrap();
    assert_eq!(answer.state, State::Done);
    assert_eq!(answer.preimage().unwrap(), Some(preimage));
    for lock in [&a, &b] {
        let lock = eco.client.follow_lock(&lock.id).await.unwrap();
        assert_eq!(lock.state, LockState::Paid(preimage));
    }
    assert_eq!(eco.provider().stats().unwrap().earned, Msat::sats(12));
    assert_eq!(eco.provider().open_invoices().unwrap(), 0);
}

#[tokio::test]
async fn a_payment_in_parts_unresolved_past_its_routes_names_the_soonest_lock() {
    let eco = Eco::new().await;
    eco.second_hub().await;
    let preimage = [8; 32];
    let (expiry, sooner) = (eco.height() + 100, eco.height() + 80);
    let (request, a, b) = eco
        .split(1_000, preimage, Outcome::Hang, expiry, sooner)
        .await;
    eco.provider()
        .take_invoice(&eco.request_of(&a, &b, &request))
        .await
        .unwrap();
    let deadline = eco.provider().records(1).unwrap()[0].expiry;
    eco.mine(deadline - eco.height());
    eco.follow().await;
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    let says = format!("client's lock at {B} before it expires at {sooner}");
    assert!(alerts[0].contains(&says), "{alerts:?}");
    assert!(!alerts[0].contains(A), "{alerts:?}");
}

#[tokio::test]
async fn the_provider_declines_an_invoice_whose_parts_do_not_pay_it() {
    let eco = Eco::new().await;
    eco.second_hub().await;
    let preimage = [7; 32];
    let hash = lock_hash(&preimage);
    let expiry = eco.height() + 100;
    let (request, a, b) = eco
        .split(1_000, preimage, Outcome::Pay(preimage), expiry, expiry)
        .await;
    let provider = eco.provider();
    let declined = |problem: licash_api::Problem, what: &str| {
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains(what), "{problem:?}");
    };

    // Parts paying less than the invoice and the fee together.
    let short = eco.part(B, Msat::sats(411), hash, expiry).await;
    let asked = eco.request_of(&a, &short, &request);
    declined(
        provider.take_invoice(&asked).await.unwrap_err(),
        "the locks pay",
    );

    // A part under another hash.
    let other = eco
        .part(B, Msat::sats(412), lock_hash(&[8; 32]), expiry)
        .await;
    let asked = eco.request_of(&a, &other, &request);
    declined(provider.take_invoice(&asked).await.unwrap_err(), "one hash");

    // A hash lock's part names no tweak.
    let mut asked = eco.request_of(&a, &b, &request);
    asked.parts[0] = asked.parts[0]
        .clone()
        .tweaked(&licash::crypto::ScalarBytes([5; 32]));
    declined(provider.take_invoice(&asked).await.unwrap_err(), "no tweak");

    // One lock twice, one hub twice, the first's hub again.
    let asked = eco.request_of(&a, &a, &request);
    declined(provider.take_invoice(&asked).await.unwrap_err(), "once");
    let mut asked = eco.request_of(&a, &b, &request);
    asked.parts[0].from = eco.address(A);
    declined(
        provider.take_invoice(&asked).await.unwrap_err(),
        "hub of its own",
    );

    // Too many parts.
    let mut asked = eco.request_of(&a, &b, &request);
    asked.parts = vec![asked.parts[0].clone(); swaps::MAX_PARTS];
    let problem = provider.take_invoice(&asked).await.unwrap_err();
    assert_eq!(problem.code, Code::Invalid);

    // A part expiring too soon for the routes to end the slack before.
    let tip = eco.height();
    let soon = eco.part(B, Msat::sats(412), hash, soonest(tip) - 1).await;
    let asked = eco.request_of(&a, &soon, &request);
    declined(provider.take_invoice(&asked).await.unwrap_err(), "too soon");

    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.node.sent().is_empty());
    // And the right parts are taken.
    let taken = provider
        .take_invoice(&eco.request_of(&a, &b, &request))
        .await
        .unwrap();
    assert_eq!(taken.state, State::Accepted);
}

#[tokio::test]
async fn a_lock_in_another_swap_is_no_part_of_an_invoice() {
    let eco = Eco::new().await;
    eco.second_hub().await;
    let provider = eco.provider();
    let expiry = eco.height() + 100;
    let (request, a, b) = eco
        .split(1_000, [7; 32], Outcome::Hang, expiry, expiry)
        .await;
    provider
        .take_invoice(&eco.request_of(&a, &b, &request))
        .await
        .unwrap();

    // The part as the first lock of an invoice, or as a part of another;
    // the first lock as a part of another.
    let other = [8; 32];
    let hash = lock_hash(&other);
    let invoice = eco.node.invoice(1_000_000, hash, DELTA, Outcome::Hang);
    let asked = LightningRequest::new(&eco.address(B), &lock_id(&b), &invoice);
    let problem = provider.take_invoice(&asked).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(
        problem.message.contains("part of another swap"),
        "{problem:?}"
    );
    let pays = terms(&eco.node).pays(Msat::sats(1_000));
    let half = Msat::sats(600);
    let fresh = eco.part(A, half, hash, expiry).await;
    let asked = eco
        .request(&fresh, &invoice)
        .with_part(Part::new(&eco.address(B), &lock_id(&b)));
    let problem = provider.take_invoice(&asked).await.unwrap_err();
    assert!(problem.message.contains("in another swap"), "{problem:?}");
    let rest = eco.part(B, pays - half, hash, expiry).await;
    let asked = LightningRequest::new(&eco.address(B), &lock_id(&rest), &invoice)
        .with_part(Part::new(&eco.address(A), &lock_id(&a)));
    let problem = provider.take_invoice(&asked).await.unwrap_err();
    assert!(problem.message.contains("in another swap"), "{problem:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);
    assert_eq!(eco.node.sent().len(), 1);
}

#[tokio::test]
async fn a_failed_payment_by_two_hubs_releases_every_part_but_one_under_way_releases_none() {
    let eco = Eco::new().await;
    eco.second_hub().await;
    let expiry = eco.height() + 60;
    let failed = Outcome::Fail("FAILURE_REASON_NO_ROUTE".into());
    let (request, a, b) = eco.split(1_000, [3; 32], failed, expiry, expiry).await;
    eco.provider()
        .take_invoice(&eco.request_of(&a, &b, &request))
        .await
        .unwrap();
    // Under way: no part is given up.
    for (url, lock) in [(A, &a), (B, &b)] {
        let release = swaps::ReleaseRequest::new(&eco.address(url), &lock_id(lock));
        let declined = eco.provider().release(&release).await.unwrap_err();
        assert_eq!(declined.code, Code::Declined);
        assert!(!eco.provider().wallet().gave_up(&lock.id).unwrap());
    }

    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    for (url, lock) in [(A, &a), (B, &b)] {
        let release = swaps::ReleaseRequest::new(&eco.address(url), &lock_id(lock));
        let released = eco.provider().release(&release).await.unwrap();
        let refunded = eco
            .client
            .refund_released(&lock.id, vec![released.decode().unwrap()])
            .await
            .unwrap();
        assert_eq!(refunded.state, LockState::Refunded);
    }
    assert_eq!(eco.held_at(A) + eco.held_at(B), Msat::ZERO);
    // A released part is taken by no payment afterward.
    let asked = eco.request_of(&a, &b, &request);
    let declined = eco.provider().take_invoice(&asked).await;
    assert_eq!(declined.unwrap().state, State::Failed);
    assert_eq!(eco.node.sent().len(), 1);
}

#[tokio::test]
async fn a_provider_restarted_after_claiming_one_part_claims_the_other() {
    let mut eco = Eco::new().await;
    eco.second_hub().await;
    let preimage = [5; 32];
    // The first part expires before the second, so is claimed first.
    let expiry = eco.height() + 100;
    let (request, a, b) = eco
        .split(1_000, preimage, Outcome::Pay(preimage), expiry - 10, expiry)
        .await;
    eco.provider()
        .take_invoice(&eco.request_of(&a, &b, &request))
        .await
        .unwrap();

    // Its claim of the first is lost on the way: the other is claimed, and
    // the payment is not done.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let pending = eco.provider().follow_invoices().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(eco.stage(), Stage::Paid);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.held_at(A), Msat::ZERO);
    assert_eq!(eco.held_at(B), Msat::sats(412));

    eco.restart();
    assert_eq!(eco.stage(), Stage::Paid);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.held_at(A), Msat::sats(600));
    assert_eq!(eco.held_at(B), Msat::sats(412));

    // The other way round: the second part expires first, and its claim
    // is lost, the first's made: it stays open.
    let preimage = [6; 32];
    let (request, a, b) = eco
        .split(1_000, preimage, Outcome::Pay(preimage), expiry, expiry - 10)
        .await;
    eco.provider()
        .take_invoice(&eco.request_of(&a, &b, &request))
        .await
        .unwrap();
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    assert_eq!(eco.provider().follow_invoices().await.unwrap().len(), 1);
    assert_eq!(eco.part_states(), ["claimed", "open"]);
    assert_eq!(eco.held_at(A), Msat::sats(1_200));
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.part_states(), ["claimed", "claimed"]);
    assert_eq!(eco.held_at(B), Msat::sats(824));
}

/// A client's way to the hubs and the provider, which gives up the locks
/// it will not use ([`swaps::RELEASE`]), leaves out the features it is
/// told to, and loses what is asked at the URLs it is told to.
#[derive(Clone)]
struct Reach {
    via: Via,
    asked: Arc<Mutex<Vec<String>>>,
    base: Arc<Mutex<Option<Msat>>>,
    without: Arc<Mutex<Vec<&'static str>>>,
    cut: Arc<Mutex<Option<String>>>,
}

impl Transport for Reach {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (me, url) = (self.clone(), url.to_owned());
        async move {
            me.asked.lock().unwrap().push(url.clone());
            let cut = me.cut.lock().unwrap().clone();
            if cut.is_some_and(|cut| url.starts_with(&cut)) {
                return Err("connection refused".into());
            }
            let provider = me.via.1.clone();
            let answer = match (url.strip_prefix(PROVIDER), body.as_ref()) {
                (Some(swaps::SWAPS_INFO), None) => {
                    let mut info = provider.info().unwrap();
                    if let Some(base) = *me.base.lock().unwrap() {
                        info.lightning.as_mut().unwrap().fee.base = base;
                    }
                    let without = me.without.lock().unwrap().clone();
                    info.features.retain(|f| !without.contains(&f.as_str()));
                    Some(Ok(serde_json::to_vec(&info).unwrap()))
                }
                (Some(swaps::RELEASE), Some(body)) => {
                    let request: swaps::ReleaseRequest = serde_json::from_slice(body).unwrap();
                    let released = provider.release(&request).await;
                    Some(released.map(|r| serde_json::to_vec(&r).unwrap()))
                }
                _ => None,
            };
            match answer {
                Some(Ok(body)) => Ok(Response { status: 200, body }),
                Some(Err(problem)) => Ok(Response {
                    status: problem.code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                }),
                None => me.via.request(&url, body).await,
            }
        }
    }
}

/// Hubs A and B, a provider paying invoices through its node, and a client
/// holding 600 at each, reaching them all.
async fn reach_two() -> (
    Arc<Net>,
    tempfile::TempDir,
    Arc<Fake>,
    Arc<Provider<Link>>,
    Wallet<Reach>,
    Reach,
) {
    let net = Net::new();
    for hub in [A, B] {
        net.start_timed(hub, FEE, TIMED);
    }
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("wallet.sqlite"),
        &[0x50; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    for hub in [A, B] {
        wallet.add_hub(hub).await.unwrap();
    }
    let node = Arc::new(Fake::new());
    node.tip(net.view(A).height(), [0; 32]);
    let provider = Provider::create(wallet, CONFIG)
        .unwrap()
        .pay_lightning(node.clone(), terms(&node))
        .unwrap();
    let provider = Arc::new(provider);
    let reach = Reach {
        via: Via(net.clone(), provider.clone()),
        asked: Arc::default(),
        base: Arc::default(),
        without: Arc::default(),
        cut: Arc::default(),
    };
    let client = Wallet::create(
        &dir.path().join("client.sqlite"),
        &[0xc1; 32],
        ChainProfile::Core30DefaultRegtest,
        reach.clone(),
    )
    .unwrap();
    for hub in [A, B] {
        client.add_hub(hub).await.unwrap();
        for _ in 0..20 {
            client
                .receive(&net.pay(hub, &client.address(), 30))
                .unwrap();
        }
    }
    (net, dir, node, provider, client, reach)
}

fn lock_parts(dir: &tempfile::TempDir) -> i64 {
    let db = rusqlite::Connection::open(dir.path().join("client.sqlite")).unwrap();
    db.query_row("SELECT COUNT(*) FROM lock_parts", [], |r| r.get(0))
        .unwrap()
}

/// The client's locks paying the provider, by hub.
fn paying(client: &Wallet<Reach>, provider: &Provider<Link>) -> Vec<Lock> {
    let to = provider.wallet().address();
    let mut locks: Vec<_> = (client.locks().unwrap().into_iter())
        .filter(|l| l.payee == to)
        .collect();
    locks.sort_by(|a, b| a.hub.cmp(&b.hub));
    locks
}

#[tokio::test]
async fn an_invoice_no_single_hub_covers_is_paid_from_two_hubs_with_one_payment() {
    let (_net, dir, node, provider, client, _) = reach_two().await;
    let preimage = [7; 32];
    let request = node.invoice(
        1_000_000,
        lock_hash(&preimage),
        DELTA,
        Outcome::Pay(preimage),
    );
    let first = client
        .pay_invoice_via_any(PROVIDER, &request, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(first.state, LockState::Locked);
    let locks = paying(&client, &provider);
    assert_eq!(
        locks.iter().map(|l| l.hub.as_str()).collect::<Vec<_>>(),
        [A, B]
    );
    let paid = locks.iter().fold(Msat::ZERO, |sum, l| sum + l.amount);
    assert_eq!(paid, terms(&node).pays(Msat::sats(1_000)));
    assert_eq!(lock_parts(&dir), 1);
    // The provider was asked once, for both, and paid once.
    assert_eq!(node.sent().len(), 1);
    assert_eq!(provider.records(10).unwrap().len(), 1);

    provider.follow_invoices().await.unwrap();
    provider.step().await.unwrap();
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    for lock in locks {
        let lock = client.follow_lock(&lock.id).await.unwrap();
        assert_eq!(lock.state, LockState::Paid(preimage));
    }
    // Asked again, nothing is locked or paid again.
    let again = client
        .pay_invoice_via_any(PROVIDER, &request, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(paying(&client, &provider).len(), 2);
    assert_eq!(node.sent().len(), 1);
}

#[tokio::test]
async fn an_invoice_paid_from_two_hubs_keeps_the_hubs_fees_within_the_limit() {
    let (_net, _dir, node, provider, client, _) = reach_two().await;
    let preimage = [8; 32];
    let request = node.invoice(
        1_000_000,
        lock_hash(&preimage),
        DELTA,
        Outcome::Pay(preimage),
    );
    let held = |client: &Wallet<Reach>| {
        (client.balance().unwrap().iter()).fold(Msat::ZERO, |sum, b| sum + b.available + b.pending)
    };
    let before = held(&client);
    // The provider's fee alone: with the hubs' it is more, refused, nothing paid.
    let alone = terms(&node).pays(Msat::sats(1_000)) - Msat::sats(1_000);
    let e = client
        .pay_invoice_via_any(PROVIDER, &request, alone)
        .await
        .unwrap_err();
    let Error::FeeRose { agreed, asked, .. } = e else {
        panic!("{e}");
    };
    assert_eq!(agreed, alone);
    assert!(asked > alone, "{asked}");
    assert!(client.locks().unwrap().is_empty());
    assert!(client.sends().unwrap().is_empty());
    assert!(node.sent().is_empty());
    assert_eq!(held(&client), before);

    // Agreed to what it asks, as on a terminal, until it is paid.
    let mut agreed = asked;
    let mut paid = None;
    for _ in 0..3 {
        match client.pay_invoice_via_any(PROVIDER, &request, agreed).await {
            Err(Error::FeeRose { asked, .. }) => {
                assert!(asked > agreed, "{asked}");
                agreed = asked;
            }
            lock => {
                paid = Some(lock.unwrap());
                break;
            }
        }
    }
    assert_eq!(paid.unwrap().state, LockState::Locked);
    assert_eq!(paying(&client, &provider).len(), 2);
    provider.follow_invoices().await.unwrap();
    provider.step().await.unwrap();
    for lock in paying(&client, &provider) {
        let lock = client.follow_lock(&lock.id).await.unwrap();
        assert_eq!(lock.state, LockState::Paid(preimage));
    }
    let fees = before - held(&client) - Msat::sats(1_000);
    assert!(fees > alone, "{fees}");
    assert!(fees <= agreed, "{fees} paid of {agreed} agreed");
}

#[tokio::test]
async fn an_invoice_one_hub_covers_keeps_its_hubs_fee_within_the_limit() {
    let (_net, _dir, node, _provider, client, _) = reach_two().await;
    let request = node.invoice(300_000, lock_hash(&[9; 32]), DELTA, Outcome::Hang);
    let alone = terms(&node).pays(Msat::sats(300)) - Msat::sats(300);
    let e = client
        .pay_invoice_via_any(PROVIDER, &request, alone)
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::FeeRose { agreed, asked, .. } if agreed == alone && asked > alone),
        "{e}"
    );
    assert!(client.locks().unwrap().is_empty());
    assert!(client.sends().unwrap().is_empty());
    assert!(node.sent().is_empty());
}

#[tokio::test]
async fn a_recent_lightning_offer_needs_only_the_live_quote_even_if_the_fee_fell() {
    let (_net, _dir, node, _provider, client, reach) = reach_two().await;
    let invoice = node.invoice(300_000, lock_hash(&[1; 32]), DELTA, Outcome::Hang);
    *reach.base.lock().unwrap() = Some(Msat::sats(3));
    let quote = client
        .invoice_quote_via(PROVIDER, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    *reach.base.lock().unwrap() = None;
    reach.asked.lock().unwrap().clear();
    let lock = client
        .pay_invoice_via_within(PROVIDER, A, &invoice, quote.fee, Some(quote.costs()))
        .await
        .unwrap();
    assert_eq!(lock.amount, quote.amount + quote.fee);
    assert_eq!(node.sent().len(), 1);
    let asked = std::mem::take(&mut *reach.asked.lock().unwrap());
    for (host, path, count) in [
        (A, licash_api::INFO, 1),
        (PROVIDER, swaps::SWAPS_INFO, 0),
        (PROVIDER, swaps::LIGHTNING_QUOTE, 1),
    ] {
        let url = format!("{host}{path}");
        assert_eq!(
            asked.iter().filter(|s| **s == url).count(),
            count,
            "{asked:?}"
        );
    }
    let again = client
        .pay_invoice_via(PROVIDER, A, &invoice, quote.fee)
        .await
        .unwrap();
    assert_eq!(again.id, lock.id);
    assert_eq!(node.sent().len(), 1);
    assert!(!reach
        .asked
        .lock()
        .unwrap()
        .iter()
        .any(|url| url.ends_with(swaps::LIGHTNING_QUOTE)));
}

#[tokio::test]
async fn a_higher_live_quote_refreshes_once_before_spending_anything() {
    let (_net, _dir, node, _provider, client, reach) = reach_two().await;
    let invoice = node.invoice(300_000, lock_hash(&[2; 32]), DELTA, Outcome::Hang);
    *reach.base.lock().unwrap() = Some(Msat::ZERO);
    let quote = client
        .invoice_quote_via(PROVIDER, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    *reach.base.lock().unwrap() = None;
    reach.asked.lock().unwrap().clear();
    let result = client
        .pay_invoice_via(PROVIDER, A, &invoice, quote.fee)
        .await;
    assert!(matches!(result, Err(Error::FeeRose { .. })), "{result:?}");
    assert!(client.sends().unwrap().is_empty());
    assert!(client.locks().unwrap().is_empty());
    assert!(node.sent().is_empty());
    let asked = reach.asked.lock().unwrap();
    for path in [swaps::LIGHTNING_QUOTE, swaps::SWAPS_INFO] {
        assert_eq!(
            asked.iter().filter(|s| s.ends_with(path)).count(),
            1,
            "{asked:?}"
        );
    }
}

#[tokio::test]
async fn choosing_a_single_source_reuses_the_answers_from_planning() {
    let (_net, _dir, node, _provider, client, reach) = reach_two().await;
    let invoice = node.invoice(300_000, lock_hash(&[1; 32]), DELTA, Outcome::Hang);
    reach.asked.lock().unwrap().clear();
    client
        .pay_invoice_via_any(PROVIDER, &invoice, Msat::sats(100))
        .await
        .unwrap();
    let asked = reach.asked.lock().unwrap();
    for (host, path) in [
        (A, licash_api::INFO),
        (B, licash_api::INFO),
        (PROVIDER, swaps::SWAPS_INFO),
        (PROVIDER, swaps::LIGHTNING_QUOTE),
    ] {
        let url = format!("{host}{path}");
        assert_eq!(asked.iter().filter(|s| **s == url).count(), 1, "{asked:?}");
    }
}

#[tokio::test]
async fn an_invoice_one_hub_covers_is_one_lock_and_a_provider_naming_no_parts_is_short() {
    let (_net, dir, node, provider, client, reach) = reach_two().await;
    let small = node.invoice(300_000, lock_hash(&[1; 32]), DELTA, Outcome::Hang);
    client
        .pay_invoice_via_any(PROVIDER, &small, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(paying(&client, &provider).len(), 1);
    assert_eq!(lock_parts(&dir), 0);

    reach.without.lock().unwrap().push(swaps::FEATURE_PARTS);
    let big = node.invoice(1_000_000, lock_hash(&[2; 32]), DELTA, Outcome::Hang);
    let e = client
        .pay_invoice_via_any(PROVIDER, &big, Msat::sats(100))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Insufficient { .. }), "{e}");
    assert_eq!(paying(&client, &provider).len(), 1);
    assert_eq!(lock_parts(&dir), 0);
}

#[tokio::test]
async fn a_failed_payment_from_two_hubs_has_both_locks_refunded_at_once() {
    let (_net, _dir, node, provider, client, _) = reach_two().await;
    let failed = Outcome::Fail("FAILURE_REASON_NO_ROUTE".into());
    let request = node.invoice(1_000_000, lock_hash(&[3; 32]), DELTA, failed);
    let first = client
        .pay_invoice_via_any(PROVIDER, &request, Msat::sats(100))
        .await
        .unwrap();
    provider.follow_invoices().await.unwrap();
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Failed);
    let first = client.follow_lock(&first.id).await.unwrap();
    assert!(first.failure.is_some());
    for lock in paying(&client, &provider) {
        assert_eq!(lock.state, LockState::Refunded, "{lock:?}");
    }
}

#[tokio::test]
async fn an_invoice_with_one_lock_made_is_asked_of_the_provider_once_both_are() {
    let (_net, dir, node, provider, client, reach) = reach_two().await;
    let preimage = [7; 32];
    let request = node.invoice(
        1_000_000,
        lock_hash(&preimage),
        DELTA,
        Outcome::Pay(preimage),
    );
    // The lock at B never reaches its hub: the process stops there.
    *reach.cut.lock().unwrap() = Some(format!("{B}{}", licash_api::LOCK));
    let first = client
        .pay_invoice_via_any(PROVIDER, &request, Msat::sats(100))
        .await
        .unwrap();
    let states: Vec<_> = paying(&client, &provider)
        .into_iter()
        .map(|l| l.state)
        .collect();
    assert_eq!(states, [LockState::Locked, LockState::Requested]);
    assert_eq!(lock_parts(&dir), 1);
    assert!(provider.records(10).unwrap().is_empty());
    assert!(node.sent().is_empty());

    *reach.cut.lock().unwrap() = None;
    let reopened = Wallet::open(&dir.path().join("client.sqlite"), reach.clone()).unwrap();
    let resumed = reopened.resume().await.unwrap();
    assert!(resumed.pending.is_empty(), "{resumed:?}");
    assert_eq!(node.sent().len(), 1);
    provider.follow_invoices().await.unwrap();
    provider.step().await.unwrap();
    assert_eq!(provider.records(1).unwrap()[0].stage, Stage::Done);
    let first = reopened.follow_lock(&first.id).await.unwrap();
    assert_eq!(first.state, LockState::Paid(preimage));
}

#[tokio::test]
async fn an_invoice_whose_second_lock_its_hub_refuses_releases_the_first_and_is_never_asked() {
    let (net, _dir, node, provider, client, _) = reach_two().await;
    let request = node.invoice(1_000_000, lock_hash(&[4; 32]), DELTA, Outcome::Hang);
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let first = client
        .pay_invoice_via_any(PROVIDER, &request, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(first.state, LockState::Refunded);
    let states: Vec<_> = paying(&client, &provider)
        .iter()
        .map(|l| l.state.clone())
        .collect();
    assert!(matches!(
        states.as_slice(),
        [LockState::Refunded, LockState::Voided(_)]
    ));
    let first = client.follow_lock(&first.id).await.unwrap();
    assert!(first.failure.is_some_and(|f| f.contains("a part's")));
    assert!(provider.records(10).unwrap().is_empty());
    assert!(node.sent().is_empty());
}

#[tokio::test]
async fn a_payment_by_a_node_whose_clock_is_behind_claims_the_lock_and_is_alerted() {
    let eco = Eco::new().await;
    let preimage = [8; 32];
    let expiry = eco.height() + 100;
    let (request, lock) = eco.lock(1_000, preimage, Outcome::Hang, expiry).await;
    eco.provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    // The attempt the provider started, as a node an hour behind dates it.
    eco.node.paid_before(lock_hash(&preimage), preimage, 3_600);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert!(eco.provider_held() > Msat::ZERO);
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("clock"), "{alerts:?}");
}

#[tokio::test]
async fn a_payment_taken_before_attempts_were_recorded_is_judged_by_the_clocks_alone() {
    let eco = Eco::new().await;
    let preimage = [8; 32];
    let expiry = eco.height() + 100;
    let (request, lock) = eco.lock(1_000, preimage, Outcome::Hang, expiry).await;
    eco.provider()
        .take_invoice(&eco.request(&lock, &request))
        .await
        .unwrap();
    rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite"))
        .unwrap()
        .execute_batch(
            "DROP TABLE provider_attempts;
             DELETE FROM schema_versions WHERE component = 'provider_attempts';",
        )
        .unwrap();
    eco.node.paid_before(lock_hash(&preimage), preimage, 3_600);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("clock"), "{alerts:?}");
}
