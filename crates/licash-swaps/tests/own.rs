//! Invoices of a provider's own node paid in notes: a client asks the
//! provider to pay the invoice of a receipt it took, at a hub its operator
//! trusts, and the provider takes the client's lock in the HTLCs' stead,
//! no Lightning payment made.

mod hashed;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::sync::Arc;

use hashed::point_under_a_hash;
use licash::spend::{lock_hash, ChainProfile, ProposalId};
use licash::Msat;
use licash_api::{
    swaps::{self, LightningRequest, Part, ReceiveRequest, State},
    Code, Fee, Hex, ReceiveState, SpendFee,
};
use licash_hub::Timing;
use licash_lightning::{fake::Fake, HeldState, Node};
use licash_swaps::{Config, Provider, ReceiptState, ReceiveTerms, Stage};
use licash_wallet::{Lock, LockState, Response, Transport, Wallet};
use net::{Link, Net, TIMING};

const A: &str = "http://a.test";
const B: &str = "http://b.test";
const PROVIDER: &str = "http://swaps.test";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
/// Locks of up to 141 blocks: room for an invoice's routes and the slack.
/// Synced an hour after the last block, however slow the tests run: none
/// of these is about a hub lagging.
const TIMED: Timing = Timing {
    window: 144,
    max_lag: 3600,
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
const RECEIVES: ReceiveTerms = ReceiveTerms {
    fee: Fee {
        base: Msat::sats(2),
        ppm: 0,
    },
    min: Msat::sats(10),
    max: Msat::sats(500),
    max_open: 3,
};
/// What the provider and the client hold at A to start with.
const HELD: u64 = 3_000;
/// The provider's lead at A, trusted: detection, confirmation, margin and
/// one.
const OWN_LEAD: u32 = 1 + 4 + 6 + 1;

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

/// A client's way to the hub and the provider.
#[derive(Clone)]
struct Via(Arc<Net>, Arc<Provider<Link>>);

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
                    let mut info = provider.info().unwrap();
                    info.lightning = provider.lightning_now().await;
                    Ok(serde_json::to_vec(&info).unwrap())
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

struct Eco {
    net: Arc<Net>,
    dir: tempfile::TempDir,
    /// The node it pays invoices through.
    node: Arc<Fake>,
    /// The node it takes receipts through: `node`, unless told otherwise.
    receiver: Arc<Fake>,
    provider: Option<Arc<Provider<Link>>>,
    payee: Wallet<Link>,
    client: Wallet<Link>,
}

impl Eco {
    /// Hub A; a provider holding 3,000 there, paying invoices and taking
    /// receipts through one node, trusting A; a payee at A, and a client
    /// holding 3,000 there.
    async fn new() -> Self {
        let node = Arc::new(Fake::new());
        Self::with(node.clone(), node, &[(A, 0)]).await
    }

    /// [`Eco::new`], taking receipts through `receiver`, trusting `trust`.
    async fn with(node: Arc<Fake>, receiver: Arc<Fake>, trust: &[(&str, u64)]) -> Self {
        let net = Net::new();
        net.start_timed(A, FEE, TIMED);
        let dir = tempfile::tempdir().unwrap();
        let wallet = |name: &str, seed: u8| {
            Wallet::create(
                &dir.path().join(name),
                &[seed; 32],
                ChainProfile::Core30DefaultRegtest,
                Link(net.clone()),
            )
            .unwrap()
        };
        let (provider, payee, client) = (
            wallet("wallet.sqlite", 0x50),
            wallet("payee.sqlite", 0xd0),
            wallet("client.sqlite", 0xc1),
        );
        for w in [&provider, &payee, &client] {
            w.add_hub(A).await.unwrap();
        }
        for w in [&provider, &client] {
            w.receive(&net.pay(A, &w.address(), HELD)).unwrap();
        }
        let mut eco = Self {
            net,
            dir,
            node,
            receiver,
            provider: None,
            payee,
            client,
        };
        eco.open(Some(provider), trust);
        eco.sync_nodes();
        eco
    }

    /// The provider opened on its wallet, or its file, trusting `trust`.
    fn open(&mut self, wallet: Option<Wallet<Link>>, trust: &[(&str, u64)]) {
        drop(self.provider.take());
        let provider = match wallet {
            Some(wallet) => Provider::create(wallet, CONFIG),
            None => Provider::open(
                Wallet::open(
                    &self.dir.path().join("wallet.sqlite"),
                    Link(self.net.clone()),
                )
                .unwrap(),
                CONFIG,
            ),
        };
        let mut provider = provider
            .unwrap()
            .pay_lightning(self.node.clone(), terms(&self.node))
            .unwrap()
            .take_receives(self.receiver.clone(), RECEIVES)
            .unwrap();
        for (url, cap) in trust {
            provider = provider.trust_hub(*url, *cap);
        }
        self.provider = Some(Arc::new(provider));
    }

    /// The provider stopped and opened again, trusting A.
    fn restart(&mut self) {
        self.open(None, &[(A, 0)]);
    }

    fn provider(&self) -> &Provider<Link> {
        self.provider.as_deref().unwrap()
    }

    /// The client, reaching the provider in process.
    fn via(&self) -> Wallet<Via> {
        Wallet::open(
            &self.dir.path().join("client.sqlite"),
            Via(self.net.clone(), self.provider.clone().unwrap()),
        )
        .unwrap()
    }

    fn height(&self) -> u32 {
        self.net.view(A).height()
    }

    fn sync_nodes(&self) {
        self.node.tip(self.height(), [0; 32]);
        self.receiver.tip(self.height(), [0; 32]);
    }

    async fn mine(&self, blocks: u32) {
        self.net.mine(A, blocks, None);
        self.sync_nodes();
        self.provider().wallet().add_hub(A).await.unwrap();
    }

    /// The payee's receipt of `amount` under the preimage `[seed; 32]`:
    /// its invoice and hash.
    async fn receive(&self, amount: u64, seed: u8) -> (String, [u8; 32]) {
        let hash = lock_hash(&[seed; 32]);
        (self.receive_under(amount, hash).await, hash)
    }

    /// The payee's receipt of `amount` under `hash`: its invoice.
    async fn receive_under(&self, amount: u64, hash: [u8; 32]) -> String {
        let request = ReceiveRequest {
            hub: self.net.hub(A).info().address,
            address: self.payee.address(),
            amount: Msat::sats(amount),
            hash: Hex(hash.to_vec()),
            memo: None,
            asks: None,
            description_hash: None,
        };
        let receiving = self.provider().receive(&request, None).await.unwrap();
        receiving.request
    }

    /// A lock of the client paying `invoice` of `sat` and the provider's
    /// fee to the provider, expiring at `expiry`, and the request to pay.
    async fn lock(&self, invoice: &str, sat: u64, expiry: u32) -> (Lock, LightningRequest) {
        self.lock_at(A, invoice, sat, expiry).await
    }

    /// [`Eco::lock`], at hub `url`.
    async fn lock_at(
        &self,
        url: &str,
        invoice: &str,
        sat: u64,
        expiry: u32,
    ) -> (Lock, LightningRequest) {
        let hash: lightning_invoice::Bolt11Invoice = invoice.parse().unwrap();
        let hash = *hash.payment_hash().as_ref();
        let pays = terms(&self.node).pays(Msat::sats(sat));
        let address = self.provider().wallet().address();
        let lock = (self.client)
            .lock(url, &address, pays, hash, Some(expiry))
            .await
            .unwrap();
        let id = ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
        let address = self.net.hub(url).info().address;
        (lock, LightningRequest::new(&address, &id, invoice))
    }

    /// The provider follows its receipts and payments: none pending.
    async fn follow(&self) {
        let pending = self.provider().follow_receives().await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
        let pending = self.provider().follow_invoices().await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
    }

    fn receipt(&self, hash: &[u8; 32]) -> ReceiptState {
        self.provider().receipt(hash).unwrap().unwrap().state
    }

    fn stage(&self) -> Stage {
        self.provider().records(1).unwrap()[0].stage
    }

    /// The lock the provider tells the payee to claim.
    fn payee_lock(&self, hash: &[u8; 32]) -> String {
        let status = self.provider().receive_status(hash).unwrap().unwrap();
        assert_eq!(status.state, ReceiveState::Locked);
        hex::encode(status.lock().unwrap().unwrap().as_bytes())
    }

    fn provider_held(&self) -> Msat {
        let balance = self.provider().wallet().balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == A)
            .map_or(Msat::ZERO, |b| b.available)
    }
}

#[tokio::test]
async fn a_client_paying_a_receipt_of_its_provider_pays_it_in_notes() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 5).await;
    let tip = eco.height();
    let lock = eco
        .via()
        .pay_invoice_via(PROVIDER, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    // Taken over: no Lightning payment, the invoice canceled.
    assert!(eco.node.sent().is_empty());
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Canceled);
    let record = eco.provider().records(1).unwrap().remove(0);
    // 2 sat and 10,000 ppm of 102 sat, to the msat.
    assert_eq!(
        (record.amount, record.fee),
        (Msat::sats(102), Msat::from_msat(3_020))
    );
    assert_eq!(record.expiry, lock.expiry - OWN_LEAD);
    assert!(record.expiry > tip + licash_swaps::RECEIVE_BLOCKS);
    assert_eq!(eco.provider().open_own_invoices().unwrap(), 1);

    // The receipt locked to the payee by the expiry recorded, never shown
    // canceled to it.
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Locked);
    let paying = eco.payee_lock(&hash);
    let payee = eco.payee.incoming(A, &paying).await.unwrap();
    assert_eq!(
        (payee.amount, payee.expiry),
        (Msat::sats(100), record.expiry)
    );
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Accepted);

    // Claimed, its preimage claims the client's lock.
    eco.payee.claim(A, &paying, &[5; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Settled);
    assert_eq!(eco.stage(), Stage::Done);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([5; 32]));
    // Its lock to the payee paid A's fee.
    assert_eq!(
        eco.provider_held(),
        Msat::sats(HELD - 100) - FEE.base - FEE.base + lock.amount
    );
    assert_eq!(eco.provider().open_own_invoices().unwrap(), 0);
    let id = ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let answer = eco.provider().invoice(&id).unwrap().unwrap();
    assert_eq!(answer.state, State::Done);
    assert_eq!(answer.preimage().unwrap(), Some([5; 32]));
    assert!(eco.node.sent().is_empty());
    let stats = eco.provider().stats().unwrap();
    assert_eq!((stats.done, stats.earned), (1, Msat::from_msat(3_020)));

    // Asked again, the same lock, nothing more locked or paid.
    let again = eco
        .via()
        .pay_invoice_via(PROVIDER, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!((again.id, again.state), (lock.id, LockState::Paid([5; 32])));
    assert_eq!(eco.client.locks().unwrap().len(), 1);
}

#[tokio::test]
async fn an_outside_payer_first_keeps_the_receipt_and_the_lock_is_refunded() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 6).await;
    // Paid over Lightning before the client asks.
    eco.receiver.pay_held(hash, eco.height() + 140);
    let expiry = eco.height() + 100;
    let (lock, request) = eco.lock(&invoice, 102, expiry).await;
    let answer = eco.provider().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, State::Failed);
    assert!(eco.node.sent().is_empty());

    // The receipt paid on as ever; the client's lock refunded once expired.
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Locked);
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(A, &paying, &[6; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Settled);
    assert_eq!(eco.receiver.held(hash).unwrap().0, HeldState::Settled);
    assert_eq!(eco.stage(), Stage::Failed);
    eco.mine(expiry - eco.height() + 1).await;
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Refunded);
}

#[tokio::test]
async fn an_outside_payer_after_the_takeover_is_failed_back() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 7).await;
    let (_, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    let answer = eco.provider().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, State::Accepted);
    assert!(!eco.receiver.try_pay_held(hash, eco.height() + 140));
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Locked);
}

#[tokio::test]
async fn a_provider_stopped_before_canceling_takes_its_invoice_over_after_a_restart() {
    let receiver = Arc::new(Fake::with_key(3));
    let mut eco = Eco::with(Arc::new(Fake::new()), receiver, &[(A, 0)]).await;
    let (invoice, hash) = eco.receive(100, 8).await;
    let (lock, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    // Its receipts' node unreachable: recorded, the invoice not canceled.
    eco.receiver.down(true);
    let answer = eco.provider().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, State::Accepted);
    eco.restart();
    let status = eco.provider().receive_status(&hash).unwrap().unwrap();
    assert_eq!(status.state, ReceiveState::Open);
    assert!(eco.provider().follow_receives().await.unwrap().len() == 1);
    // Back: canceled, then locked to the payee, once.
    eco.receiver.down(false);
    eco.follow().await;
    assert_eq!(eco.receiver.held(hash).unwrap().0, HeldState::Canceled);
    assert_eq!(eco.receipt(&hash), ReceiptState::Locked);
    let paying = eco.payee_lock(&hash);
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.payee_lock(&hash), paying);
    eco.payee.claim(A, &paying, &[8; 32]).await.unwrap();
    eco.restart();
    eco.follow().await;
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([8; 32]));
    assert!(eco.node.sent().is_empty());
}

#[tokio::test]
async fn an_unclaimed_receipt_paid_in_notes_is_canceled_and_both_locks_refunded() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 9).await;
    let expiry = eco.height() + 100;
    let (lock, request) = eco.lock(&invoice, 102, expiry).await;
    eco.provider().take_invoice(&request).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Locked);
    let record = eco.provider().records(1).unwrap().remove(0);
    eco.mine(record.expiry - eco.height() + 1).await;
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Canceled);
    assert_eq!(eco.stage(), Stage::Failed);
    // Refunded, but for A's fee on its lock.
    assert_eq!(eco.provider_held(), Msat::sats(HELD) - FEE.base - FEE.base);
    eco.mine(expiry - eco.height() + 1).await;
    let lock = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(lock.state, LockState::Refunded);
}

#[tokio::test]
async fn a_lock_too_short_for_the_lead_takes_nothing_over() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 10).await;
    let soon = eco.height() + OWN_LEAD + licash_swaps::RECEIVE_BLOCKS;
    let (_, request) = eco.lock(&invoice, 102, soon).await;
    let problem = eco.provider().take_invoice(&request).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(problem.message.contains("too soon"), "{}", problem.message);
    assert!(eco.provider().records(1).unwrap().is_empty());
    assert_eq!(eco.receiver.held(hash).unwrap().0, HeldState::Open);
}

#[tokio::test]
async fn a_receipt_is_not_paid_in_notes_by_locks_at_several_hubs() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 14).await;
    let (_, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    let other = ProposalId::from_bytes([9; 32]);
    let split = request
        .clone()
        .with_part(Part::new(&eco.net.hub(A).info().address, &other));
    let problem = eco.provider().take_invoice(&split).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(
        problem
            .message
            .contains("no invoices paid in notes from several hubs"),
        "{}",
        problem.message
    );
    assert!(eco.provider().records(1).unwrap().is_empty());
    assert!(eco.node.sent().is_empty());
    assert_eq!(eco.receiver.held(hash).unwrap().0, HeldState::Open);
    let answer = eco.provider().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, State::Accepted);
}

#[tokio::test]
async fn a_point_lock_under_a_receipts_hash_takes_nothing_over() {
    let eco = Eco::new().await;
    eco.net.open_point_locks(A);
    let (_, hash, point) = point_under_a_hash();
    let invoice = eco.receive_under(100, hash).await;
    let pays = terms(&eco.node).pays(Msat::sats(102));
    let address = eco.provider().wallet().address();
    let lock = eco
        .client
        .lock_point(A, &address, pays, &point, Some(eco.height() + 100))
        .await
        .unwrap();
    let id = ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let request = LightningRequest::new(&eco.net.hub(A).info().address, &id, &invoice);
    let problem = eco.provider().take_invoice(&request).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined, "{problem:?}");
    assert!(problem.message.contains("point lock"), "{problem:?}");
    assert!(eco.node.sent().is_empty());
    assert!(eco.provider().records(1).unwrap().is_empty());
    assert!(eco.provider().invoice(&id).unwrap().is_none());
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Open);
    assert_eq!(eco.receipt(&hash), ReceiptState::Open);
}

#[tokio::test]
async fn an_own_invoice_is_paid_in_notes_whatever_the_channels_pay() {
    let eco = Eco::new().await;
    eco.node.channels(0, 0);
    let (invoice, hash) = eco.receive(100, 11).await;
    let (_, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    let answer = eco.provider().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, State::Accepted);
    assert_eq!(eco.receiver.held(hash).unwrap().0, HeldState::Canceled);
}

#[tokio::test]
async fn a_receipt_at_a_hub_not_trusted_is_not_paid_in_notes() {
    let node = Arc::new(Fake::new());
    let eco = Eco::with(node.clone(), node, &[]).await;
    let (invoice, hash) = eco.receive(100, 12).await;
    let (_, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    let problem = eco.provider().take_invoice(&request).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(eco.node.sent().is_empty());
    assert!(eco.provider().records(1).unwrap().is_empty());
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Open);
}

#[tokio::test]
async fn a_receipt_paid_in_notes_is_followed_to_its_preimage_with_the_node_down() {
    let receiver = Arc::new(Fake::with_key(3));
    let eco = Eco::with(Arc::new(Fake::new()), receiver, &[(A, 0)]).await;
    let (invoice, hash) = eco.receive(100, 13).await;
    let (lock, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    eco.provider().take_invoice(&request).await.unwrap();
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    // Its receipts' node gone for good: the claim still claims.
    eco.receiver.down(true);
    eco.payee.claim(A, &paying, &[13; 32]).await.unwrap();
    let pending = eco.provider().follow_receives().await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].0, "node");
    let pending = eco.provider().follow_invoices().await.unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    assert_eq!(eco.receipt(&hash), ReceiptState::Settled);
    assert_eq!(eco.stage(), Stage::Done);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([13; 32]));
}

#[tokio::test]
async fn a_receipt_taken_over_is_paid_on_once_its_hub_is_trusted_no_more() {
    let mut eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 14).await;
    let (lock, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    eco.provider().take_invoice(&request).await.unwrap();
    eco.open(None, &[]);
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(A, &paying, &[14; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([14; 32]));
    // Another receipt now is not.
    let (invoice, _) = eco.receive(100, 15).await;
    let (_, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    let problem = eco.provider().take_invoice(&request).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
}

#[tokio::test]
async fn a_client_at_another_hub_pays_a_receipt_in_notes() {
    let net_b = |eco: &Eco| eco.net.start_timed(B, FEE, TIMED);
    let mut eco = Eco::new().await;
    net_b(&eco);
    eco.provider().wallet().add_hub(B).await.unwrap();
    eco.client.add_hub(B).await.unwrap();
    eco.client
        .receive(&eco.net.pay(B, &eco.client.address(), HELD))
        .unwrap();
    // Notes of B taken in up to a cap, no contract there.
    eco.open(None, &[(A, 0), (B, 1_000)]);
    let (invoice, hash) = eco.receive(100, 16).await;
    let expiry = eco.net.view(B).height() + 100;
    let (lock, request) = eco.lock_at(B, &invoice, 102, expiry).await;
    let answer = eco.provider().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, State::Accepted);
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(A, &paying, &[16; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([16; 32]));
    assert!(eco.node.sent().is_empty());
}

#[tokio::test]
async fn a_hub_refusing_the_lock_to_the_payee_for_now_is_asked_again() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 17).await;
    let (lock, request) = eco.lock(&invoice, 102, eco.height() + 100).await;
    eco.provider().take_invoice(&request).await.unwrap();
    eco.net
        .fail(licash_api::LOCK, net::Fault::Refused(Code::Unavailable));
    // Not canceled: the client's lock waits on it, unlike HTLCs.
    eco.provider().follow_receives().await.unwrap();
    assert_eq!(eco.receipt(&hash), ReceiptState::Open);
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(A, &paying, &[17; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([17; 32]));
}

#[tokio::test]
async fn a_wallet_locks_for_the_notes_its_provider_names_whatever_its_channels_pay() {
    let eco = Eco::new().await;
    eco.node.channels(0, 0);
    let notes = eco.provider().lightning_now().await.unwrap().notes;
    // Its receipts' node, for the lead at A, the payee's time to claim and
    // the heights' slack.
    let blocks = OWN_LEAD + licash_swaps::RECEIVE_BLOCKS + 3;
    assert_eq!(notes.len(), 1);
    assert_eq!(
        (notes[0].node.clone(), notes[0].blocks),
        (eco.node.pubkey(), blocks)
    );
    let (invoice, hash) = eco.receive(100, 18).await;
    let tip = eco.height();
    let lock = eco
        .via()
        .pay_invoice_via(PROVIDER, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(lock.expiry, tip + blocks + 3);
    assert_eq!(lock.amount, terms(&eco.node).pays(Msat::sats(102)));
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(A, &paying, &[18; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([18; 32]));
}

#[tokio::test]
async fn a_wallet_locks_nothing_for_an_own_invoice_its_provider_would_decline() {
    let node = Arc::new(Fake::new());
    let eco = Eco::with(node.clone(), node, &[]).await;
    assert!(eco
        .provider()
        .lightning_now()
        .await
        .unwrap()
        .notes
        .is_empty());
    let (invoice, _) = eco.receive(100, 19).await;
    // Its own invoices' delta too long for A over Lightning, and declined
    // in notes when asked: nothing locked either way.
    let paid = eco
        .via()
        .pay_invoice_via(PROVIDER, A, &invoice, Msat::sats(100))
        .await;
    assert!(paid.is_err());
    assert!(eco.client.locks().unwrap().is_empty());
    let from = eco.net.hub(A).info().address;
    let quote = swaps::LightningQuote {
        from,
        request: invoice,
    };
    let problem = eco
        .provider()
        .quote_invoice(&quote, None)
        .await
        .unwrap_err();
    assert!(problem.message.contains("does not trust"), "{problem:?}");
    assert!(eco.node.sent().is_empty());
}

#[tokio::test]
async fn a_provider_quotes_what_it_would_pay_locking_nothing() {
    let eco = Eco::new().await;
    let from = eco.net.hub(A).info().address;
    let (invoice, hash) = eco.receive(100, 20).await;
    let quote = |request: &str| swaps::LightningQuote {
        from,
        request: request.to_owned(),
    };
    let quoted = eco
        .provider()
        .quote_invoice(&quote(&invoice), None)
        .await
        .unwrap();
    let pays = terms(&eco.node).pays(Msat::sats(102));
    assert_eq!(
        (quoted.amount, quoted.fee, quoted.notes),
        (pays, pays - Msat::sats(102), true)
    );
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Open);
    assert!(eco.provider().records(1).unwrap().is_empty());
    // Another node's invoice, over Lightning, while its channels pay it.
    let other = eco
        .node
        .invoice(50_000, [21; 32], 18, licash_lightning::fake::Outcome::Hang);
    let quoted = eco
        .provider()
        .quote_invoice(&quote(&other), None)
        .await
        .unwrap();
    assert!(!quoted.notes);
    eco.node.channels(0, 0);
    let problem = eco
        .provider()
        .quote_invoice(&quote(&other), None)
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Declined);
}

#[tokio::test]
async fn a_payee_learns_whether_its_provider_pays_its_invoices_in_notes_at_its_hub() {
    let eco = Eco::new().await;
    let notes = eco.provider().lightning_now().await.unwrap().notes;
    assert_eq!(notes[0].hubs, vec![eco.net.hub(A).info().address]);
    let offer = eco.via().receive_offer(PROVIDER, A).await.unwrap();
    assert!(offer.notes);
    // Trusting no hub, it names none.
    let node = Arc::new(Fake::new());
    let eco = Eco::with(node.clone(), node, &[]).await;
    let offer = eco.via().receive_offer(PROVIDER, A).await.unwrap();
    assert!(!offer.notes);
}

impl Eco {
    /// The receipt `hash` recorded `secs` ago.
    fn age(&self, hash: &[u8; 32], secs: i64) {
        let file = rusqlite::Connection::open(self.dir.path().join("wallet.sqlite")).unwrap();
        file.execute(
            "UPDATE provider_receives SET created_at = ?2 WHERE hash = ?1",
            rusqlite::params![hash, licash_store::now() - secs],
        )
        .unwrap();
    }

    /// The receipt `hash` as if made when invoices were payable for 600
    /// seconds: its invoice, the text of it.
    async fn shorten(&self, hash: [u8; 32]) -> String {
        let cltv = u32::try_from(self.receiver.held_cltv(hash).unwrap()).unwrap();
        let (_, msat) = self.receiver.held(hash).unwrap();
        let old = Fake::with_key(9)
            .hold(hash, msat, cltv, 600, None)
            .await
            .unwrap();
        let file = rusqlite::Connection::open(self.dir.path().join("wallet.sqlite")).unwrap();
        file.execute(
            "UPDATE provider_receives SET request = ?2 WHERE hash = ?1",
            rusqlite::params![hash, old],
        )
        .unwrap();
        old
    }

    /// Whether the provider takes a client's lock paying `invoice` now.
    async fn takes(&self, invoice: &str) -> Result<(), String> {
        let (_, request) = self.lock(invoice, 102, self.height() + 100).await;
        match self.provider().take_invoice(&request).await {
            Ok(_) => Ok(()),
            Err(problem) => Err(problem.message),
        }
    }
}

#[tokio::test]
async fn a_receipt_is_payable_in_notes_past_ten_minutes_and_canceled_after_its_day() {
    let eco = Eco::new().await;
    let (invoice, hash) = eco.receive(100, 20).await;
    eco.age(&hash, 661);
    eco.follow().await;
    assert_eq!(eco.receiver.held(hash).unwrap().0, HeldState::Open);
    assert_eq!(eco.receipt(&hash), ReceiptState::Open);

    let day = i64::try_from(licash_swaps::RECEIVE_EXPIRY).unwrap();
    let (other, other_hash) = eco.receive(100, 21).await;
    eco.age(&other_hash, day + 1);
    let refused = eco.takes(&other).await.unwrap_err();
    assert!(refused.contains("expired"), "{refused}");
    eco.follow().await;
    assert_eq!(eco.receipt(&other_hash), ReceiptState::Open);
    eco.age(&other_hash, day + 61);
    eco.follow().await;
    assert_eq!(eco.receipt(&other_hash), ReceiptState::Canceled);
    assert_eq!(
        eco.receiver.held(other_hash).unwrap().0,
        HeldState::Canceled
    );

    eco.takes(&invoice).await.unwrap();
}

#[tokio::test]
async fn a_receipt_made_with_a_ten_minute_invoice_is_refused_after_ten_and_canceled_after_eleven() {
    let eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 22).await;
    let old = eco.shorten(hash).await;
    eco.age(&hash, 601);
    let refused = eco.takes(&old).await.unwrap_err();
    assert!(refused.contains("expired"), "{refused}");
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Open);

    eco.age(&hash, 661);
    eco.follow().await;
    assert_eq!(eco.receipt(&hash), ReceiptState::Canceled);
}
