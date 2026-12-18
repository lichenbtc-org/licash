//! Invoices paid in notes through a peer provider: a client at hub A asks
//! provider T to pay the invoice of a receipt provider R took at hub B,
//! where the client holds nothing and R takes no lock from A. T pays it as
//! R's client, from its notes at B, a hub it trusts; R pays its receipt in
//! notes; the payee's claim pays both locks back. No Lightning payment.

mod hashed;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use hashed::point_under_a_hash;
use licash::spend::{lock_hash, ChainProfile};
use licash::Msat;
use licash_api::{
    swaps::{self, LightningRequest, Part, ReceiveRequest},
    Code, Fee, Hex, ReceiveState, SpendFee,
};
use licash_hub::Timing;
use licash_lightning::fake::Fake;
use licash_swaps::{Config, Provider, ReceiveTerms, Stage};
use licash_wallet::{LockState, Response, Transport, Wallet, TERMS_FRESH};
use net::{Net, TIMING};

const A: &str = "http://a.test";
const B: &str = "http://b.test";
/// The provider the client pays through, at A and B.
const T: &str = "http://t.test";
/// The provider whose node made the invoice, at B.
const R: &str = "http://r.test";
/// The Nostr key R answers as.
/// A provider at a URL whose answer about itself is far too large.
const BIG: &str = "http://big.test";
const R_KEY: &str = "7272727272727272727272727272727272727272727272727272727272727272";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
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

/// T, of `provider`: paying invoices through `node`, trusting B and A's
/// notes up to 1,000, and paying through the peer at `peer`, if any.
fn t_provider(
    provider: Provider<Routes>,
    node: &Arc<Fake>,
    peer: Option<&str>,
) -> Provider<Routes> {
    let t = (provider.pay_lightning(node.clone(), terms(node)))
        .unwrap()
        .trust_hub(B, 0)
        .trust_hub(A, 1_000);
    match peer {
        Some(peer) => t.chain_via(peer),
        None => t,
    }
}

type Served = Arc<Mutex<HashMap<&'static str, Arc<Provider<Routes>>>>>;

/// Everyone's way to the hubs, and to the providers in process.
#[derive(Clone)]
struct Routes(Arc<Net>, Served, Hung);

/// Whether the providers' quotes are never answered.
type Hung = Arc<std::sync::atomic::AtomicBool>;

impl Transport for Routes {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (net, served, hung, url) = (
            self.0.clone(),
            self.1.clone(),
            self.2.clone(),
            url.to_owned(),
        );
        // Boxed: a provider asked pays through its wallet, which asks
        // another through this.
        let answered: std::pin::Pin<Box<dyn std::future::Future<Output = _> + Send>> =
            Box::pin(async move {
                let found = (served.lock().unwrap().iter()).find_map(|(at, p)| {
                    url.strip_prefix(at)
                        .map(|path| (path.to_owned(), p.clone()))
                });
                let Some((path, provider)) = found else {
                    return net.serve(&url, body);
                };
                let answer = match (path.as_str(), body) {
                    (swaps::SWAPS_INFO, None) => {
                        let mut info = provider.info().unwrap();
                        if url.starts_with(R) {
                            info.nostr = Some(R_KEY.to_owned());
                        }
                        info.lightning = provider.lightning_now().await;
                        if url.starts_with(BIG) {
                            info.nostr = Some(R_KEY.to_owned());
                            info.features
                                .push("x".repeat(licash_wallet::TERMS_MAX_BYTES));
                        }
                        Ok(serde_json::to_vec(&info).unwrap())
                    }
                    (swaps::LIGHTNING_QUOTE, Some(_))
                        if hung.load(std::sync::atomic::Ordering::SeqCst) =>
                    {
                        std::future::pending().await
                    }
                    (swaps::LIGHTNING_QUOTE, Some(body)) => {
                        let quote: swaps::LightningQuote = serde_json::from_slice(&body).unwrap();
                        (provider.quote_invoice(&quote, None).await)
                            .map(|answer| serde_json::to_vec(&answer).unwrap())
                    }
                    (swaps::LIGHTNING_SWAPS, Some(body)) => {
                        let request: LightningRequest = serde_json::from_slice(&body).unwrap();
                        (provider.take_invoice(&request).await)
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
            });
        answered
    }
}

struct Eco {
    net: Arc<Net>,
    served: Served,
    hung: Hung,
    dir: tempfile::TempDir,
    t_node: Arc<Fake>,
    r_node: Arc<Fake>,
    payee: Wallet<Routes>,
    client: Wallet<Routes>,
}

impl Eco {
    /// Hubs A and B; R at B, holding 3,000 there, taking receipts and
    /// paying invoices through its node, trusting B; T at A and B, holding
    /// 3,000 at B, paying invoices through its own node, trusting B and A's
    /// notes up to 1,000, paying through R at `peer` if any; a client holding
    /// 3,000 at A, a payee at B.
    async fn new(peer: Option<&str>) -> Self {
        Self::charging(peer, FEE).await
    }

    /// [`Eco::new`], both hubs charging `fee`.
    async fn charging(peer: Option<&str>, fee: SpendFee) -> Self {
        let net = Net::new();
        net.start_timed(A, fee, TIMED);
        net.start_timed(B, fee, TIMED);
        let served: Served = Arc::default();
        let hung = Hung::default();
        let routes = Routes(net.clone(), served.clone(), hung.clone());
        let dir = tempfile::tempdir().unwrap();
        let wallet = |name: &str, seed: u8| {
            Wallet::create(
                &dir.path().join(name),
                &[seed; 32],
                ChainProfile::Core30DefaultRegtest,
                routes.clone(),
            )
            .unwrap()
        };
        let (t, r, payee, client) = (
            wallet("t.sqlite", 0x71),
            wallet("r.sqlite", 0x72),
            wallet("payee.sqlite", 0xd0),
            wallet("client.sqlite", 0xc1),
        );
        for (w, hubs) in [
            (&t, &[A, B][..]),
            (&r, &[B]),
            (&payee, &[B]),
            (&client, &[A]),
        ] {
            for hub in hubs {
                w.add_hub(hub).await.unwrap();
            }
        }
        t.receive(&net.pay(B, &t.address(), HELD)).unwrap();
        r.receive(&net.pay(B, &r.address(), HELD)).unwrap();
        client
            .receive(&net.pay(A, &client.address(), HELD))
            .unwrap();
        let (t_node, r_node) = (Arc::new(Fake::with_key(3)), Arc::new(Fake::with_key(4)));
        let r = Provider::create(r, CONFIG)
            .unwrap()
            .pay_lightning(r_node.clone(), terms(&r_node))
            .unwrap()
            .take_receives(r_node.clone(), RECEIVES)
            .unwrap()
            .trust_hub(B, 0);
        let t = t_provider(Provider::create(t, CONFIG).unwrap(), &t_node, peer);
        served.lock().unwrap().insert(R, Arc::new(r));
        served.lock().unwrap().insert(T, Arc::new(t));
        let eco = Self {
            net,
            served,
            hung,
            dir,
            t_node,
            r_node,
            payee,
            client,
        };
        eco.sync_nodes();
        eco
    }

    fn t(&self) -> Arc<Provider<Routes>> {
        self.served.lock().unwrap()[T].clone()
    }

    fn r(&self) -> Arc<Provider<Routes>> {
        self.served.lock().unwrap()[R].clone()
    }

    /// T stopped and opened again on its file, paying through `peer`.
    fn reopen_t(&self, peer: Option<&str>) {
        drop(self.served.lock().unwrap().remove(T));
        let routes = Routes(self.net.clone(), self.served.clone(), self.hung.clone());
        let wallet = Wallet::open(&self.dir.path().join("t.sqlite"), routes).unwrap();
        let t = t_provider(Provider::open(wallet, CONFIG).unwrap(), &self.t_node, peer);
        self.served.lock().unwrap().insert(T, Arc::new(t));
    }

    /// R stopped and opened again on its file, trusting B if `trusting`.
    fn reopen_r(&self, trusting: bool) {
        drop(self.served.lock().unwrap().remove(R));
        let routes = Routes(self.net.clone(), self.served.clone(), self.hung.clone());
        let wallet = Wallet::open(&self.dir.path().join("r.sqlite"), routes).unwrap();
        let mut r = Provider::open(wallet, CONFIG)
            .unwrap()
            .pay_lightning(self.r_node.clone(), terms(&self.r_node))
            .unwrap()
            .take_receives(self.r_node.clone(), RECEIVES)
            .unwrap();
        if trusting {
            r = r.trust_hub(B, 0);
        }
        self.served.lock().unwrap().insert(R, Arc::new(r));
    }

    fn sync_nodes(&self) {
        let height = self.net.view(B).height();
        self.t_node.tip(height, [0; 32]);
        self.r_node.tip(height, [0; 32]);
    }

    /// Mine `blocks` on both hubs' chains, which the providers learn.
    async fn mine(&self, blocks: u32) {
        self.net.mine(A, blocks, None);
        self.net.mine(B, blocks, None);
        self.sync_nodes();
        for p in [self.t(), self.r()] {
            for hub in [A, B] {
                let _ = p.wallet().add_hub(hub).await;
            }
        }
    }

    /// The payee's receipt at B of `amount` through R, under the preimage
    /// `[seed; 32]`: its invoice and hash.
    async fn receive(&self, amount: u64, seed: u8) -> (String, [u8; 32]) {
        let hash = lock_hash(&[seed; 32]);
        (self.receive_under(amount, hash).await, hash)
    }

    /// The payee's receipt at B of `amount` through R, under `hash`: its
    /// invoice.
    async fn receive_under(&self, amount: u64, hash: [u8; 32]) -> String {
        let request = ReceiveRequest {
            hub: self.net.hub(B).info().address,
            address: self.payee.address(),
            amount: Msat::sats(amount),
            hash: Hex(hash.to_vec()),
            memo: None,
            asks: None,
            description_hash: None,
        };
        let receiving = self.r().receive(&request, None).await.unwrap();
        receiving.request
    }

    /// Both providers follow their receipts and payments: none pending.
    async fn follow(&self) {
        for p in [self.r(), self.t()] {
            let pending = p.follow_receives().await.unwrap();
            assert!(pending.is_empty(), "{pending:?}");
            let pending = p.follow_invoices().await.unwrap();
            assert!(pending.is_empty(), "{pending:?}");
        }
    }

    /// The lock R tells the payee to claim.
    fn payee_lock(&self, hash: &[u8; 32]) -> String {
        let status = self.r().receive_status(hash).unwrap().unwrap();
        assert_eq!(status.state, ReceiveState::Locked);
        hex::encode(status.lock().unwrap().unwrap().as_bytes())
    }
}

#[tokio::test]
async fn a_client_pays_another_providers_receipt_in_notes_through_its_own() {
    let eco = Eco::new(Some(R)).await;
    assert!(eco.t().refresh_peers().await.is_empty());
    let (invoice, hash) = eco.receive(100, 5).await;
    // T names R's receipts' node, for R's blocks, the wallet's margin, its
    // lead at B and the heights' slack.
    let r_notes = eco.r().lightning_now().await.unwrap().notes;
    let t_notes = eco.t().lightning_now().await.unwrap().notes;
    assert_eq!(r_notes.len(), 1);
    assert_eq!(t_notes.len(), 1);
    let lead = r_notes[0].blocks - licash_swaps::RECEIVE_BLOCKS - 3;
    assert_eq!(t_notes[0].node, eco.r_node.pubkey());
    assert_eq!(t_notes[0].blocks, r_notes[0].blocks + 3 + lead + 3);
    assert!(t_notes[0].hubs.is_empty());
    // R takes no lock from A: the client pays through T.
    let tip = eco.net.view(A).height();
    let paid = eco
        .client
        .pay_invoice_via(R, A, &invoice, Msat::sats(100))
        .await;
    assert!(paid.is_err(), "{paid:?}");
    let lock = eco
        .client
        .pay_invoice_via(T, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(lock.expiry, tip + t_notes[0].blocks + 3);
    assert_eq!(lock.amount, t_notes[0].pays(Msat::sats(102)));
    // T locked to R at B, which took it over: no Lightning payment.
    let t_locks = eco.t().wallet().locks().unwrap();
    assert_eq!(t_locks.len(), 1);
    assert_eq!((t_locks[0].hub.as_str(), t_locks[0].hash), (B, hash));
    assert!(t_locks[0].expiry + lead + 3 <= lock.expiry);
    assert!(eco.t_node.sent().is_empty() && eco.r_node.sent().is_empty());
    assert_eq!(eco.t().open_chained().unwrap(), 1);

    // The payee's claim pays R, then T, then the client's lock is paid.
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(B, &paying, &[5; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    let t_record = eco.t().records(1).unwrap().remove(0);
    assert_eq!(t_record.stage, Stage::Done);
    assert_eq!(eco.t().open_chained().unwrap(), 0);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([5; 32]));
    assert!(eco.t_node.sent().is_empty() && eco.r_node.sent().is_empty());
}

#[tokio::test]
async fn a_provider_charges_the_hubs_fee_on_a_lock_through_a_peer() {
    // The hubs charge 2 sat on a lock, whatever its amount: T locking a
    // dozen sat to R pays B that, which its fee covers.
    let fee = SpendFee {
        base: Msat::sats(2),
    };
    let eco = Eco::charging(Some(R), fee).await;
    assert!(eco.t().refresh_peers().await.is_empty());
    let (invoice, hash) = eco.receive(10, 11).await;
    let r_notes = eco.r().lightning_now().await.unwrap().notes;
    let t_notes = eco.t().lightning_now().await.unwrap().notes;
    let (r_fee, t_fee) = (r_notes[0].fee, t_notes[0].fee);
    let own = terms(&eco.t_node).fee;
    assert_eq!(t_fee.ppm, r_fee.ppm + own.ppm + 1);
    let charged = fee.base + Msat::sats(1);
    assert_eq!(t_fee.base, r_fee.base + own.base + charged);
    let lock = eco
        .client
        .pay_invoice_via(T, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    let t_locks = eco.t().wallet().locks().unwrap();
    assert_eq!(t_locks.len(), 1);
    assert_eq!((t_locks[0].hub.as_str(), t_locks[0].hash), (B, hash));
    eco.follow().await;
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(B, &paying, &[11; 32]).await.unwrap();
    eco.follow().await;
    eco.follow().await;
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([11; 32]));
}

#[tokio::test]
async fn a_point_lock_under_the_invoices_hash_is_not_paid_through_a_peer() {
    let eco = Eco::new(Some(R)).await;
    eco.net.open_point_locks(A);
    eco.t().refresh_peers().await;
    let (_, hash, point) = point_under_a_hash();
    let invoice = eco.receive_under(100, hash).await;
    let notes = eco.t().lightning_now().await.unwrap().notes;
    assert_eq!(notes.len(), 1);
    let tip = eco.net.view(A).height();
    let lock = eco
        .client
        .lock_point(
            A,
            &eco.t().wallet().address(),
            notes[0].pays(Msat::sats(102)),
            &point,
            Some(tip + notes[0].blocks + 3),
        )
        .await
        .unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let request = LightningRequest::new(&eco.net.hub(A).info().address, &id, &invoice);
    let problem = eco.t().take_invoice(&request).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined, "{problem:?}");
    assert!(problem.message.contains("point lock"), "{problem:?}");
    assert!(eco.t().records(1).unwrap().is_empty());
    assert!(eco.t().wallet().locks().unwrap().is_empty());
    assert_eq!(eco.t().open_chained().unwrap(), 0);
    assert!(eco.t_node.sent().is_empty() && eco.r_node.sent().is_empty());
    let status = eco.r().receive_status(&hash).unwrap().unwrap();
    assert_eq!(status.state, ReceiveState::Open);
}

#[tokio::test]
async fn a_provider_not_chaining_names_no_peers_node() {
    let eco = Eco::new(None).await;
    assert!(eco.t().refresh_peers().await.is_empty());
    let (invoice, _) = eco.receive(100, 6).await;
    assert!(eco.t().lightning_now().await.unwrap().notes.is_empty());
    // Paid over Lightning by T, as any other invoice.
    let quote = swaps::LightningQuote {
        from: eco.net.hub(A).info().address,
        request: invoice,
    };
    let quoted = eco.t().quote_invoice(&quote, None).await.unwrap();
    assert!(!quoted.notes);
}

#[tokio::test]
async fn a_peer_declining_the_invoice_has_nothing_locked_by_the_client() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    let (invoice, _) = eco.receive(100, 7).await;
    // R no longer trusts B, which T has not heard yet: it still names R's
    // node, and R declines when asked.
    eco.reopen_r(false);
    assert!(eco.r().lightning_now().await.unwrap().notes.is_empty());
    assert_eq!(eco.t().lightning_now().await.unwrap().notes.len(), 1);
    let paid = eco
        .client
        .pay_invoice_via(T, A, &invoice, Msat::sats(100))
        .await;
    let Err(licash_wallet::Error::Refused { problem, .. }) = paid else {
        panic!("{paid:?}");
    };
    assert!(problem.message.contains("would not pay"), "{problem:?}");
    assert!(eco.client.locks().unwrap().is_empty());
    assert!(eco.t().wallet().locks().unwrap().is_empty());
    // Once T asks R again, it names its node no more.
    eco.t().refresh_peers().await;
    assert!(eco.t().lightning_now().await.unwrap().notes.is_empty());
}

#[tokio::test]
async fn an_invoice_a_peer_pays_in_notes_is_not_paid_through_it_by_locks_at_several_hubs() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    let (invoice, _) = eco.receive(100, 12).await;
    let t_notes = eco.t().lightning_now().await.unwrap().notes;
    assert_eq!(t_notes.len(), 1);
    let tip = eco.net.view(A).height();
    let parsed: lightning_invoice::Bolt11Invoice = invoice.parse().unwrap();
    let hash = *parsed.payment_hash().as_ref();
    let lock = eco
        .client
        .lock(
            A,
            &eco.t().wallet().address(),
            t_notes[0].pays(Msat::sats(102)),
            hash,
            Some(tip + t_notes[0].blocks + 3),
        )
        .await
        .unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let a = eco.net.hub(A).info().address;
    let other = licash::spend::ProposalId::from_bytes([9; 32]);
    let split = LightningRequest::new(&a, &id, &invoice).with_part(Part::new(&a, &other));
    let problem = eco.t().take_invoice(&split).await.unwrap_err();
    assert_eq!(problem.code, licash_api::Code::Declined);
    assert!(
        problem
            .message
            .contains("no invoices paid in notes from several hubs"),
        "{problem:?}"
    );
    assert!(eco.t().records(1).unwrap().is_empty());
    assert!(eco.t().wallet().locks().unwrap().is_empty());
    assert!(eco.t_node.sent().is_empty() && eco.r_node.sent().is_empty());
}

#[tokio::test]
async fn a_peer_unreachable_once_the_client_locked_fails_the_payment_locking_nothing() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    let (invoice, _) = eco.receive(100, 8).await;
    let t_notes = eco.t().lightning_now().await.unwrap().notes;
    let tip = eco.net.view(A).height();
    let parsed: lightning_invoice::Bolt11Invoice = invoice.parse().unwrap();
    let hash = *parsed.payment_hash().as_ref();
    let lock = eco
        .client
        .lock(
            A,
            &eco.t().wallet().address(),
            t_notes[0].pays(Msat::sats(102)),
            hash,
            Some(tip + t_notes[0].blocks + 3),
        )
        .await
        .unwrap();
    // R gone: T knows it still, but cannot pay it.
    let r = eco.served.lock().unwrap().remove(R).unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let request = LightningRequest::new(&eco.net.hub(A).info().address, &id, &invoice);
    let answer = eco.t().take_invoice(&request).await.unwrap();
    assert_eq!(answer.state, swaps::State::Failed);
    assert!(eco.t().wallet().locks().unwrap().is_empty());
    // Followed, nothing moves: never paid over Lightning either.
    eco.served.lock().unwrap().insert(R, r);
    eco.follow().await;
    assert_eq!(eco.t().records(1).unwrap()[0].stage, Stage::Failed);
    assert!(eco.t_node.sent().is_empty());
}

#[tokio::test]
async fn a_receipt_never_claimed_refunds_the_peer_and_fails_the_payment() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    let (invoice, hash) = eco.receive(100, 9).await;
    let lock = eco
        .client
        .pay_invoice_via(T, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    eco.follow().await;
    eco.payee_lock(&hash);
    // The payee never claims: R's lock to it, then T's to R, expire.
    let t_lock = eco.t().wallet().locks().unwrap().remove(0);
    let blocks = t_lock.expiry - eco.net.view(B).height();
    eco.mine(blocks + 6).await;
    for _ in 0..4 {
        let _ = eco.r().follow_receives().await;
        let _ = eco.r().follow_invoices().await;
        let _ = eco.t().follow_invoices().await;
    }
    assert_eq!(eco.t().records(1).unwrap()[0].stage, Stage::Failed);
    let t_lock = eco.t().wallet().locks().unwrap().remove(0);
    assert_eq!(t_lock.state, LockState::Refunded);
    assert!(eco.t_node.sent().is_empty());
    // The client's lock is refunded once expired, later.
    let left = lock.expiry - eco.net.view(A).height();
    eco.mine(left + 6).await;
    let refunded = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
}

#[tokio::test]
async fn a_peer_named_with_a_slash_paid_through_across_a_restart() {
    // Named as the operator may write it: the wallet keeps it without.
    let peer = "http://r.test/";
    let eco = Eco::new(Some(peer)).await;
    assert!(eco.t().refresh_peers().await.is_empty());
    let (invoice, hash) = eco.receive(100, 10).await;
    let lock = eco
        .client
        .pay_invoice_via(T, A, &invoice, Msat::sats(100))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(eco.t().wallet().locks().unwrap().len(), 1);
    // T stops before the payee claims, and follows on once opened again.
    eco.reopen_t(Some(peer));
    eco.t().refresh_peers().await;
    eco.follow().await;
    assert_eq!(eco.t().records(1).unwrap()[0].stage, Stage::Accepted);
    let paying = eco.payee_lock(&hash);
    eco.payee.claim(B, &paying, &[10; 32]).await.unwrap();
    eco.reopen_t(None);
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.t().records(1).unwrap()[0].stage, Stage::Done);
    let paid = eco.client.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid([10; 32]));
    assert!(eco.t_node.sent().is_empty() && eco.r_node.sent().is_empty());
}

/// The quote the client's lock at A asks of T for `invoice`.
fn quote_of(eco: &Eco, invoice: &str) -> swaps::LightningQuote {
    swaps::LightningQuote {
        from: eco.net.hub(A).info().address,
        request: invoice.to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_peer_never_answering_a_quote_declines_it_after_the_timeout() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    let (invoice, _) = eco.receive(100, 8).await;
    let quote = quote_of(&eco, &invoice);
    assert!(eco.t().quote_invoice(&quote, None).await.unwrap().notes);
    eco.hung.store(true, std::sync::atomic::Ordering::SeqCst);
    let started = tokio::time::Instant::now();
    let asked = tokio::time::timeout(
        licash_swaps::QUOTE_TIMEOUT + std::time::Duration::from_secs(1),
        eco.t().quote_invoice(&quote, None),
    )
    .await
    .expect("the quote waited for the peer past the timeout");
    let problem = asked.unwrap_err();
    assert!(problem.message.contains("did not answer"), "{problem:?}");
    assert_eq!(started.elapsed(), licash_swaps::QUOTE_TIMEOUT);
    // The place is free again.
    eco.hung.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(eco.t().quote_invoice(&quote, None).await.unwrap().notes);
}

#[tokio::test(start_paused = true)]
async fn a_quote_with_all_places_for_peers_held_is_made_as_with_no_peer() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    let (invoice, _) = eco.receive(100, 9).await;
    let quote = quote_of(&eco, &invoice);
    eco.hung.store(true, std::sync::atomic::Ordering::SeqCst);
    let waiting: Vec<_> = (0..licash_swaps::CHAIN_QUOTES)
        .map(|_| {
            let (t, quote) = (eco.t(), quote.clone());
            tokio::spawn(async move { t.quote_invoice(&quote, None).await })
        })
        .collect();
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(waiting.iter().all(|w| !w.is_finished()));
    // Not waiting: no time passed, and T's own node quotes it.
    let started = tokio::time::Instant::now();
    let quoted = eco.t().quote_invoice(&quote, None).await.unwrap();
    assert!(!quoted.notes);
    assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    for w in waiting {
        let problem = w.await.unwrap().unwrap_err();
        assert!(problem.message.contains("did not answer"), "{problem:?}");
    }
}

fn announced(urls: impl IntoIterator<Item = String>) -> Vec<(String, String)> {
    urls.into_iter().map(|url| (url, "11".repeat(32))).collect()
}

fn squatters(n: usize) -> Vec<(String, String)> {
    announced((0..n).map(|i| format!("http://squat{i}.test")))
}

fn r_announced() -> (String, String) {
    (R.to_owned(), R_KEY.to_owned())
}

#[tokio::test]
async fn peers_announced_and_expired_do_not_keep_a_new_one_from_being_learned() {
    let eco = Eco::new(None).await;
    eco.t().learn_peers(&squatters(64));
    assert_eq!(eco.t().refresh_peers().await.len(), 64);
    eco.t().learn_peers(&[r_announced()]);
    assert!(eco.t().refresh_peers().await.is_empty());
    assert_eq!(eco.t().lightning_now().await.unwrap().notes.len(), 1);
}

#[tokio::test]
async fn of_more_peers_announced_than_kept_those_that_answered_are_kept() {
    let eco = Eco::new(None).await;
    eco.t().learn_peers(&[r_announced()]);
    assert!(eco.t().refresh_peers().await.is_empty());
    let mut round = squatters(100);
    round.push(r_announced());
    eco.t().learn_peers(&round);
    let failed = eco.t().refresh_peers().await;
    assert_eq!(failed.len(), 63);
    assert!(failed.iter().all(|(url, _)| url != R));
    assert_eq!(eco.t().lightning_now().await.unwrap().notes.len(), 1);
}

#[tokio::test]
async fn a_peer_no_longer_announced_is_not_paid_through() {
    let eco = Eco::new(Some("http://named.test")).await;
    eco.t().learn_peers(&[r_announced()]);
    eco.t().refresh_peers().await;
    assert_eq!(eco.t().lightning_now().await.unwrap().notes.len(), 1);
    eco.t().learn_peers(&[]);
    assert!(eco.t().lightning_now().await.unwrap().notes.is_empty());
    eco.t().refresh_peers().await;
    assert!(eco.t().lightning_now().await.unwrap().notes.is_empty());
}

#[tokio::test]
async fn a_peer_named_stays_through_a_round_that_announces_nothing() {
    let eco = Eco::new(Some(R)).await;
    eco.t().refresh_peers().await;
    eco.t().learn_peers(&[r_announced()]);
    eco.t().learn_peers(&[]);
    assert_eq!(eco.t().lightning_now().await.unwrap().notes.len(), 1);
}

#[tokio::test]
async fn peers_asked_are_not_kept_in_the_wallets_terms() {
    let eco = Eco::new(None).await;
    eco.t().wallet().keep_terms(TERMS_FRESH);
    eco.t().learn_peers(&[r_announced()]);
    assert!(eco.t().refresh_peers().await.is_empty());
    assert!(eco.t().wallet().kept_providers().is_empty());
    assert_eq!(eco.t().lightning_now().await.unwrap().notes.len(), 1);
}

#[tokio::test]
async fn a_peer_answering_with_oversized_terms_is_not_known_or_paid_through() {
    let eco = Eco::new(None).await;
    let r = eco.r();
    eco.served.lock().unwrap().insert(BIG, r);
    eco.t().learn_peers(&[(BIG.to_owned(), R_KEY.to_owned())]);
    let failed = eco.t().refresh_peers().await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, BIG);
    assert!(failed[0].1.contains("bytes"), "{failed:?}");
    assert!(eco.t().lightning_now().await.unwrap().notes.is_empty());
}

#[tokio::test]
async fn a_peer_named_answering_with_oversized_terms_is_not_paid_through() {
    let eco = Eco::new(Some(BIG)).await;
    let r = eco.r();
    eco.served.lock().unwrap().insert(BIG, r);
    assert_eq!(eco.t().refresh_peers().await.len(), 1);
    assert!(eco.t().lightning_now().await.unwrap().notes.is_empty());
}
