//! Receipts over Lightning for wallets: a held invoice of the provider's
//! node under the wallet's hash, paid on as a lock of the provider's notes
//! to the wallet, settled with the preimage its claim shows; canceled
//! while nothing was locked, or once the lock is refunded.

use licash::amount::Msat;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use bitcoin::hashes::Hash;
use licash::spend::{lock_hash, ChainProfile};
use licash_api::{swaps, Problem, Receiving};
use licash_api::{swaps::ReceiveRequest, Code, Fee, Hex, ReceiveState, SpendFee};
use licash_lightning::{fake::Fake, HeldState};
use licash_swaps::{
    Config, DonationTerms, Notice, Provider, ReceiptState, ReceiveTerms, RECEIVE_BLOCKS,
    SETTLE_MARGIN,
};
use licash_wallet::{InvoiceState, Response, Transport, Wallet};
use lightning_invoice::Bolt11Invoice;
use net::{one_time_address, Fault, Link, Net};

const A: &str = "http://a.test";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
const TERMS: ReceiveTerms = ReceiveTerms {
    fee: Fee {
        base: Msat::sats(2),
        ppm: 0,
    },
    min: Msat::sats(10),
    max: Msat::sats(500),
    max_open: 3,
};
/// What the provider holds at A to start with.
const HELD: u64 = 1_000;
/// Blocks the payer's HTLCs outlive the provider's lock by, at least: the
/// lock's expiry at depth and A's reaction (1 and 2), the refund request's
/// confirmation (33), A's window (20), reading the preimage, the provider's
/// margin (12), one and the alert's grace (2).
const LEAD: u32 = 1 + 2 + 33 + 20 + 1 + 12 + 1 + 2;

struct Eco {
    net: Arc<Net>,
    dir: tempfile::TempDir,
    node: Arc<Fake>,
    provider: Option<Arc<Provider<Link>>>,
    payee: Wallet<Link>,
}

impl Eco {
    /// Hub A, a provider holding 1,000 there taking receipts through its
    /// node, and a payee at A.
    async fn new() -> Self {
        let net = Net::new();
        net.start(A, FEE);
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[0x50; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        // In notes: a lock leaves its change pending until it is settled,
        // and receipts are locked one after another.
        for _ in 0..HELD / 50 {
            wallet.receive(&net.pay(A, &wallet.address(), 50)).unwrap();
        }
        let node = Arc::new(Fake::new());
        let provider = Provider::create(wallet, Config::default())
            .unwrap()
            .take_receives(node.clone(), TERMS)
            .unwrap();
        let payee = Wallet::create(
            &dir.path().join("payee.sqlite"),
            &[0xd0; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        payee.add_hub(A).await.unwrap();
        let eco = Self {
            net,
            dir,
            node,
            provider: Some(Arc::new(provider)),
            payee,
        };
        eco.mine(0).await;
        eco
    }

    fn provider(&self) -> &Provider<Link> {
        self.provider.as_deref().unwrap()
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("wallet.sqlite")
    }

    /// The provider, stopped and opened again over the same node.
    fn restart(&mut self) {
        self.restart_with(TERMS);
    }

    /// [`Self::restart`], taking receipts on `terms`.
    fn restart_with(&mut self, terms: ReceiveTerms) {
        drop(self.provider.take());
        let wallet = Wallet::open(&self.path(), Link(self.net.clone())).unwrap();
        let provider = Provider::open(wallet, Config::default())
            .unwrap()
            .take_receives(self.node.clone(), terms)
            .unwrap();
        self.provider = Some(Arc::new(provider));
    }

    /// Hub A's address, as the provider knows it.
    fn hub_address(&self) -> licash::address::Address {
        self.payee.hubs().unwrap()[0].1.address
    }

    fn height(&self) -> u32 {
        self.net.view(A).height()
    }

    /// `blocks` mined, the node and the provider's view of A following.
    async fn mine(&self, blocks: u32) {
        if blocks > 0 {
            self.net.mine(A, blocks, None);
        }
        self.node.tip(self.height(), [0; 32]);
        if let Some(provider) = &self.provider {
            provider.wallet().add_hub(A).await.unwrap();
        }
    }

    /// The payee's request of a receipt of `amount` under the preimage
    /// `[seed; 32]`.
    fn request(&self, amount: u64, seed: u8) -> ReceiveRequest {
        ReceiveRequest {
            hub: self.hub_address(),
            address: self.payee.address(),
            amount: Msat::sats(amount),
            hash: Hex(lock_hash(&[seed; 32]).to_vec()),
            memo: None,
            asks: None,
            description_hash: None,
        }
    }

    /// A receipt of `amount` asked for: its invoice and hash.
    async fn receive(&self, amount: u64, seed: u8) -> (Bolt11Invoice, [u8; 32]) {
        let receiving = self
            .provider()
            .receive(&self.request(amount, seed), None)
            .await
            .unwrap();
        (receiving.request.parse().unwrap(), lock_hash(&[seed; 32]))
    }

    /// The receipt's invoice paid, its HTLCs expiring `blocks` from now.
    fn pay(&self, hash: [u8; 32], blocks: u32) {
        self.node.pay_held(hash, self.height() + blocks);
    }

    async fn follow(&self) {
        let pending = self.provider().follow_receives().await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
    }

    fn state(&self, hash: &[u8; 32]) -> ReceiptState {
        self.provider().receipt(hash).unwrap().unwrap().state
    }

    fn held(&self) -> Msat {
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

    /// The lock the provider tells the payee to claim.
    fn lock(&self, hash: &[u8; 32]) -> String {
        let status = self.provider().receive_status(hash).unwrap().unwrap();
        assert_eq!(status.state, ReceiveState::Locked);
        hex::encode(status.lock().unwrap().unwrap().as_bytes())
    }
}

/// The final CLTV delta of a receipt's invoice at A.
const CLTV: u32 = SETTLE_MARGIN + LEAD + RECEIVE_BLOCKS + 3;

#[tokio::test]
async fn a_receipt_paid_is_locked_to_the_wallet_and_settled_once_it_claims() {
    let eco = Eco::new().await;
    // Its info tells wallets its terms.
    let receive = eco.provider().info().unwrap().receive.unwrap();
    assert_eq!(
        (receive.fee, receive.min, receive.max),
        (TERMS.fee, Msat::sats(10), Msat::sats(500))
    );
    let (invoice, hash) = eco.receive(100, 5).await;
    // The amount and the provider's fee, under the payee's hash, held long
    // enough to force the preimage out on Bitcoin should A keep it.
    assert_eq!(invoice.amount_milli_satoshis(), Some(102_000));
    assert_eq!(invoice.payment_hash().as_ref() as &[u8], &hash[..]);
    assert_eq!(eco.node.held_cltv(hash), Some(CLTV.into()));
    assert!(licash_swaps::holds_hash(&eco.path(), &hash).unwrap());
    // Unpaid, it sets nothing aside from what the provider swaps: anyone
    // may ask for one.
    let max = |eco: &Eco| eco.provider().info().unwrap().hubs[0].max;
    let before = max(&eco);
    eco.provider()
        .receive(&eco.request(10, 9), None)
        .await
        .unwrap();
    assert_eq!(max(&eco), before);
    // Nothing is locked until its invoice is paid.
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Open);
    assert_eq!(eco.held(), Msat::sats(HELD));
    let status = eco.provider().receive_status(&hash).unwrap().unwrap();
    assert_eq!((status.state, status.lock), (ReceiveState::Open, None));
    let paid_at = eco.height();
    eco.pay(hash, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Accepted);
    // Locked to expire RECEIVE_BLOCKS and the slack past the payment.
    let receipt = eco.provider().receipt(&hash).unwrap().unwrap();
    assert_eq!(receipt.expiry, Some(paid_at + RECEIVE_BLOCKS + 3));
    // The amount locked, and the hub's fee on it.
    assert!(eco.held() < Msat::sats(HELD - 100), "{}", eco.held());
    // The payee claims, showing the provider the preimage, which settles.
    let lock = eco.lock(&hash);
    let received = eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    assert_eq!(received.amount, Msat::sats(100));
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Settled);
    assert_eq!(eco.node.held(hash), Some((HeldState::Settled, 102_000)));
    let status = eco.provider().receive_status(&hash).unwrap().unwrap();
    assert_eq!(status.state, ReceiveState::Settled);
    // Only the other, unpaid, is under way.
    assert_eq!(eco.provider().open_receives().unwrap(), 1);
    assert!(eco.alerts().is_empty());
}

/// Receipts asked for more than the provider holds at once are each
/// taken, as none sets anything aside unpaid: paid, one is locked, and the
/// other, for which too little is left, failed back with nothing locked.
#[tokio::test]
async fn a_receipt_paid_once_too_little_is_left_is_failed_back_unlocked() {
    let eco = Eco::new().await;
    let (_, first) = eco.receive(500, 5).await;
    let (_, second) = eco.receive(500, 6).await;
    eco.pay(first, CLTV);
    eco.pay(second, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&first), ReceiptState::Locked);
    assert_eq!(eco.state(&second), ReceiptState::Canceled);
    assert_eq!(eco.node.held(second).unwrap().0, HeldState::Canceled);
    let locks = eco.provider().wallet().locks().unwrap();
    assert_eq!(locks.len(), 1);
    assert!(eco.alerts().is_empty());
    // Canceled never locked to: forgotten a month later, as never asked.
    let provider = eco.provider();
    assert_eq!(provider.forget_canceled(licash_store::now()).unwrap(), 0);
    let later = licash_store::now() + licash_swaps::FORGET_AFTER + 60;
    assert_eq!(provider.forget_canceled(later).unwrap(), 1);
    assert!(provider.receive_status(&second).unwrap().is_none());
    assert!(!licash_swaps::holds_hash(&eco.path(), &second).unwrap());
    assert_eq!(eco.state(&first), ReceiptState::Locked);
}

#[tokio::test]
async fn a_receipt_never_claimed_is_refunded_then_canceled() {
    let eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    // Expired, the lock is refunded, and only then the payment failed back.
    eco.mine(RECEIVE_BLOCKS + 3).await;
    eco.follow().await;
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Accepted);
    for _ in 0..3 {
        eco.mine(1).await;
        eco.follow().await;
    }
    assert_eq!(eco.state(&hash), ReceiptState::Canceled);
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Canceled);
    let status = eco.provider().receive_status(&hash).unwrap().unwrap();
    assert_eq!(status.state, ReceiveState::Canceled);
    // The provider holds what it held, but the hub's fees.
    assert!(eco.held() >= Msat::sats(HELD - 2), "{}", eco.held());
    // Locked once: never forgotten.
    let later = licash_store::now() + licash_swaps::FORGET_AFTER + 60;
    assert_eq!(eco.provider().forget_canceled(later).unwrap(), 0);
    assert_eq!(eco.state(&hash), ReceiptState::Canceled);
}

#[tokio::test]
async fn a_payment_expiring_too_soon_to_lock_is_failed_back_unlocked() {
    let eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    // HTLCs held by an older invoice's delta, too short for the lead.
    eco.pay(hash, SETTLE_MARGIN + LEAD);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Canceled);
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Canceled);
    assert!(eco.provider().wallet().locks().unwrap().is_empty());
    assert_eq!(eco.held(), Msat::sats(HELD));
}

#[tokio::test]
async fn a_provider_trusting_the_hub_asks_and_locks_by_the_short_lead() {
    let mut eco = Eco::new().await;
    drop(eco.provider.take());
    let wallet = Wallet::open(&eco.path(), Link(eco.net.clone())).unwrap();
    let provider = Provider::open(wallet, Config::default())
        .unwrap()
        .take_receives(eco.node.clone(), TERMS)
        .unwrap()
        .trust_hub(A, 0);
    eco.provider = Some(Arc::new(provider));
    // The margin, the confirmation budget, a block to read the preimage
    // and one: no window of A's.
    let own = 33 + 1 + 12 + 1;
    let cltv = SETTLE_MARGIN + own + RECEIVE_BLOCKS + 3;
    let (_, hash) = eco.receive(100, 5).await;
    assert_eq!(eco.node.held_cltv(hash), Some(cltv.into()));
    let paid_at = eco.height();
    eco.pay(hash, cltv);
    eco.follow().await;
    let receipt = eco.provider().receipt(&hash).unwrap().unwrap();
    assert_eq!(receipt.expiry, Some(paid_at + RECEIVE_BLOCKS + 3));
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Settled);

    // Trusted no more, the same delta is too short to lock by.
    eco.restart();
    let (_, hash) = eco.receive(100, 6).await;
    assert_eq!(eco.node.held_cltv(hash), Some(CLTV.into()));
    eco.pay(hash, cltv);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Canceled);
}

#[tokio::test]
async fn a_provider_stopped_while_locking_adopts_its_lock_never_locking_again() {
    let mut eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    // As if it stopped once its wallet recorded the lock, before it did.
    let db = rusqlite::Connection::open(eco.path()).unwrap();
    db.execute(
        "UPDATE provider_receives SET lock = NULL, state = 'open' WHERE hash = ?1",
        [hash],
    )
    .unwrap();
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    assert_eq!(eco.provider().wallet().locks().unwrap().len(), 1);
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Settled);

    // Stopped once it timed its lock, before its wallet recorded one:
    // locked then, once.
    let (_, other) = eco.receive(50, 6).await;
    eco.pay(other, CLTV);
    let expiry = eco.height() + RECEIVE_BLOCKS;
    db.execute(
        "UPDATE provider_receives SET expiry = ?2 WHERE hash = ?1",
        rusqlite::params![other, expiry],
    )
    .unwrap();
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.state(&other), ReceiptState::Locked);
    let locks = eco.provider().wallet().locks().unwrap();
    assert_eq!(locks.len(), 2);
    assert_eq!(locks[0].expiry, expiry);
}

#[tokio::test]
async fn a_hub_neither_paying_nor_refunding_a_receipts_lock_is_alerted_never_canceled() {
    let eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, CLTV);
    eco.follow().await;
    let withhold = |fault| eco.net.fail(licash_api::REFUND, fault);
    // Expired at depth and A's reaction: A owes the refund, and withholds
    // it. Not told on that block, A refunds on its tick after it: two
    // blocks later.
    eco.mine(RECEIVE_BLOCKS + 3 + 1 + 2 + 1).await;
    withhold(Fault::Lost);
    assert_eq!(eco.provider().follow_receives().await.unwrap().len(), 1);
    assert!(eco.alerts().is_empty());
    eco.mine(1).await;
    withhold(Fault::Lost);
    let pending = eco.provider().follow_receives().await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("may keep the preimage"), "{alerts:?}");
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Accepted);
    // Told once.
    withhold(Fault::Refused(Code::Unexpired));
    eco.follow().await;
    assert_eq!(eco.alerts().len(), 1);
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    // Refunded at last: failed back.
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Canceled);
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Canceled);
}

/// A trusted hub's lock leaves no time to force the preimage out on
/// Bitcoin: its own refund, on its tick after the block, is not raced by an
/// alert, and one keeping the preimage is told of with no request asked.
#[tokio::test]
async fn a_trusted_hub_is_given_the_grace_to_refund_and_no_refund_request_is_asked() {
    let mut eco = Eco::new().await;
    eco.net.retime(
        A,
        licash_hub::Timing {
            window: 60,
            ..net::TIMING
        },
    );
    drop(eco.provider.take());
    let wallet = Wallet::open(&eco.path(), Link(eco.net.clone())).unwrap();
    let provider = Provider::open(wallet, Config::default())
        .unwrap()
        .take_receives(eco.node.clone(), TERMS)
        .unwrap()
        .trust_hub(A, 0);
    eco.provider = Some(Arc::new(provider));
    eco.mine(0).await;
    let cltv = SETTLE_MARGIN + 33 + 1 + 12 + 1 + RECEIVE_BLOCKS + 3;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, cltv);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    let expiry = eco.provider().receipt(&hash).unwrap().unwrap().expiry;
    let at_depth = expiry.unwrap() + 1;
    eco.mine(at_depth - eco.height()).await;
    for _ in 0..2 {
        eco.net.fail(licash_api::REFUND, Fault::Lost);
        assert_eq!(eco.provider().follow_receives().await.unwrap().len(), 1);
        assert!(eco.alerts().is_empty(), "{:?}", eco.alerts());
        eco.mine(1).await;
    }
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(eco.provider().follow_receives().await.unwrap().len(), 1);
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    for says in [
        "may keep the preimage",
        "cannot force",
        "settle the invoice",
    ] {
        assert!(alerts[0].contains(says), "{alerts:?}");
    }
    assert!(!alerts[0].contains("Request the lock's"), "{alerts:?}");
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Canceled);
}

/// A hub that stops reporting a rising height is alerted on all the same,
/// by the node's tip (as the reporter of F-301, Argus, found it was not).
#[tokio::test]
async fn a_hub_whose_reported_height_froze_is_alerted_on_by_the_nodes_tip() {
    let eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, CLTV);
    eco.follow().await;
    // The chain and the node move on, the provider's view of A does not.
    let quietly = |blocks: u32| {
        eco.net.mine(A, blocks, None);
        eco.node.tip(eco.height(), [0; 32]);
        for _ in 0..10 {
            eco.net.fail(licash_api::INFO, Fault::Lost);
        }
    };
    let alert_at = RECEIVE_BLOCKS + 3 + 1 + 2 + 2;
    quietly(alert_at - 1);
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(eco.provider().follow_receives().await.unwrap().len(), 1);
    assert!(eco.alerts().is_empty());
    quietly(1);
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(eco.provider().follow_receives().await.unwrap().len(), 1);
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("may keep the preimage"), "{alerts:?}");
}

#[tokio::test]
async fn receipts_are_asked_within_the_terms_once_under_each_hash() {
    let eco = Eco::new().await;
    let provider = eco.provider();
    let (invoice, hash) = eco.receive(100, 5).await;
    // The same request again: the same invoice.
    let again = provider.receive(&eco.request(100, 5), None).await.unwrap();
    assert_eq!(again.request, invoice.to_string());
    let refused = |r: Result<licash_api::Receiving, licash_api::Problem>| r.unwrap_err().code;
    // Another under its hash.
    assert_eq!(
        refused(provider.receive(&eco.request(101, 5), None).await),
        Code::Declined
    );
    // Beyond the terms.
    assert_eq!(
        refused(provider.receive(&eco.request(9, 6), None).await),
        Code::Invalid
    );
    assert_eq!(
        refused(provider.receive(&eco.request(501, 6), None).await),
        Code::Invalid
    );
    // To a hub's address, or at a hub the provider does not swap at.
    let to_hub = ReceiveRequest {
        address: eco.hub_address(),
        ..eco.request(100, 6)
    };
    assert_eq!(
        refused(provider.receive(&to_hub, None).await),
        Code::Invalid
    );
    let elsewhere = ReceiveRequest {
        hub: eco.payee.address(),
        ..eco.request(100, 6)
    };
    assert_eq!(
        refused(provider.receive(&elsewhere, None).await),
        Code::Declined
    );
    // A memo not as made.
    let memo = ReceiveRequest {
        memo: Some(" Lunch".into()),
        ..eco.request(100, 6)
    };
    assert_eq!(refused(provider.receive(&memo, None).await), Code::Invalid);
    // More than the provider holds beside what it locked for a receipt
    // paid: an unpaid one sets nothing aside.
    let (_, paid) = eco.receive(500, 6).await;
    eco.pay(paid, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&paid), ReceiptState::Locked);
    assert_eq!(
        refused(provider.receive(&eco.request(500, 7), None).await),
        Code::Declined
    );
    // At most three under way.
    eco.receive(10, 7).await;
    assert_eq!(
        refused(provider.receive(&eco.request(10, 8), None).await),
        Code::Unavailable
    );
    assert_eq!(provider.open_receives().unwrap(), 3);
    assert!(licash_swaps::holds_hash(&eco.path(), &hash).unwrap());
}

/// From one source only so many receipts are asked and not paid, the
/// rest of those under way left to others: from another source, or none
/// known, more, and once one is paid, its place is free.
#[tokio::test]
async fn receipts_asked_and_not_paid_from_one_source_are_bounded() {
    let mut eco = Eco::new().await;
    eco.restart_with(ReceiveTerms {
        max_open: 100,
        ..TERMS
    });
    let eco = &eco;
    let (one, other) = (b"ip 192.0.2.1".as_slice(), b"ip 192.0.2.2".as_slice());
    let ask = |seed: u8, source: Option<&'static [u8]>| {
        let request = eco.request(10, seed);
        async move { eco.provider().receive(&request, source).await }
    };
    // A receipt's invoice is payable for a day: 24 a source, donations' 8.
    assert_eq!(licash_swaps::RECEIVES_PER_SOURCE, 24);
    assert_eq!(licash_swaps::PER_SOURCE, 8);
    for seed in 0..licash_swaps::RECEIVES_PER_SOURCE as u8 {
        ask(10 + seed, Some(one)).await.unwrap();
    }
    let refused = ask(50, Some(one)).await.unwrap_err();
    assert_eq!(refused.code, Code::Unavailable, "{refused:?}");
    assert!(refused.message.contains("source"), "{refused:?}");
    // One asked, asked again: the same.
    ask(10, Some(one)).await.unwrap();
    ask(50, Some(other)).await.unwrap();
    ask(51, None).await.unwrap();
    // Paid, one is no longer counted.
    let hash = lock_hash(&[10; 32]);
    eco.pay(hash, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    ask(52, Some(one)).await.unwrap();
    assert_eq!(
        ask(53, Some(one)).await.unwrap_err().code,
        Code::Unavailable
    );
}

#[tokio::test]
async fn a_hash_of_a_donation_is_no_receipts() {
    let mut eco = Eco::new().await;
    drop(eco.provider.take());
    let wallet =
        Wallet::open(&eco.dir.path().join("wallet.sqlite"), Link(eco.net.clone())).unwrap();
    let provider = Provider::open(wallet, Config::default())
        .unwrap()
        .take_donations(
            eco.node.clone(),
            DonationTerms::default(),
            "https://swaps.test",
        )
        .unwrap()
        .take_receives(eco.node.clone(), TERMS)
        .unwrap();
    let code = eco
        .payee
        .payment_code(&[A.into()])
        .unwrap()
        .licash
        .unwrap()
        .to_string();
    let donation: Bolt11Invoice = provider
        .donate(&code, Msat::from_msat(100_000), None)
        .await
        .unwrap()
        .parse()
        .unwrap();
    let hash = donation.payment_hash().to_byte_array();
    let request = ReceiveRequest {
        hub: eco.hub_address(),
        address: eco.payee.address(),
        amount: Msat::sats(100),
        hash: Hex(hash.to_vec()),
        memo: None,
        asks: None,
        description_hash: None,
    };
    let refused = provider.receive(&request, None).await.unwrap_err();
    assert_eq!(refused.code, Code::Declined, "{refused:?}");
    assert!(provider.receipt(&hash).unwrap().is_none());
}

#[tokio::test]
async fn a_file_of_an_older_provider_opens_and_takes_receipts_once_asked() {
    let eco = Eco::new().await;
    let net = eco.net.clone();
    let path = eco.dir.path().join("older.sqlite");
    let wallet = Wallet::create(
        &path,
        &[0x51; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    let older = Provider::create(wallet, Config::default()).unwrap();
    // As an older provider's file: no receipts' tables.
    let tables = |path: &std::path::Path| {
        let db = rusqlite::Connection::open(path).unwrap();
        db.query_row(
            "SELECT count(*) FROM schema_versions WHERE component = 'provider_receives'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(tables(&path), 0);
    assert_eq!(older.open_receives().unwrap(), 0);
    assert!(older.receipt(&[1; 32]).unwrap().is_none());
    assert!(!licash_swaps::holds_hash(&path, &[1; 32]).unwrap());
    assert!(older.info().unwrap().receive.is_none());
    assert!(older.follow_receives().await.unwrap().is_empty());
    let declined = older.receive(&eco.request(100, 5), None).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    drop(older);
    // Opened by this version, taking receipts: made then, once.
    for _ in 0..2 {
        let wallet = Wallet::open(&path, Link(net.clone())).unwrap();
        let provider = Provider::open(wallet, Config::default())
            .unwrap()
            .take_receives(eco.node.clone(), TERMS)
            .unwrap();
        assert_eq!(provider.open_receives().unwrap(), 0);
        assert!(provider.info().unwrap().receive.is_some());
    }
    assert_eq!(tables(&path), 1);
}

/// Where a wallet reaches the provider.
const PROVIDER: &str = "http://provider.test";

/// A wallet's way to the hubs and the provider, which answers `lie`, once
/// set, to the next request for an invoice, and loses the next one while
/// `lose`.
#[derive(Clone)]
struct Client {
    net: Arc<Net>,
    provider: Arc<Provider<Link>>,
    lie: Arc<Mutex<Option<Receiving>>>,
    lose: Arc<AtomicBool>,
    /// A code, once set, that the next request for a name is raced for: as
    /// a hub knowing the payment would, with the payment it can rebuild.
    thief: Arc<Mutex<Option<String>>>,
    /// What the provider answered the race.
    raced: Arc<Mutex<Option<Result<String, Code>>>>,
}

impl Client {
    async fn serve(&self, path: &str, body: Option<Vec<u8>>) -> Result<Vec<u8>, Problem> {
        let provider = &self.provider;
        match (path, body) {
            (swaps::SWAPS_INFO, None) => Ok(json(&provider.info().unwrap())),
            (swaps::NAMES, Some(body)) => {
                let request: swaps::NameRequest = serde_json::from_slice(&body).unwrap();
                if let Some(thief) = self.thief.lock().unwrap().take() {
                    let bare = request
                        .payment
                        .clone()
                        .map(|p| licash_api::Payment { note: None, ..p });
                    let got = provider.register_name(&thief, bare.as_ref(), None);
                    *self.raced.lock().unwrap() = Some(got.map_err(|p| p.code));
                }
                let name = provider.register_name(&request.code, request.payment.as_ref(), None)?;
                Ok(json(&swaps::Named { name }))
            }
            (swaps::RECEIVES, Some(body)) => {
                let request: ReceiveRequest = serde_json::from_slice(&body).unwrap();
                let receiving = provider.receive(&request, None).await?;
                Ok(json(&self.lie.lock().unwrap().take().unwrap_or(receiving)))
            }
            (path, None) => {
                let hash = licash_api::hash_of(&path[swaps::RECEIVES.len() + 1..])?;
                match provider.receive_status(&hash).unwrap() {
                    Some(status) => Ok(json(&status)),
                    None => Err(Problem::new(Code::UnknownLock, "no receipt")),
                }
            }
            _ => Err(Problem::invalid("no such route")),
        }
    }
}

fn json(value: &impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

impl Transport for Client {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (client, url) = (self.clone(), url.to_owned());
        async move {
            let Some(path) = url.strip_prefix(PROVIDER) else {
                return client.net.serve(&url, body);
            };
            if path == swaps::RECEIVES && client.lose.swap(false, Ordering::Relaxed) {
                return Err("connection refused".into());
            }
            Ok(match client.serve(path, body).await {
                Ok(body) => Response { status: 200, body },
                Err(problem) => Response {
                    status: problem.code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                },
            })
        }
    }
}

impl Eco {
    /// A wallet at A reaching the provider at [`PROVIDER`].
    async fn client(&self, seed: u8) -> (Wallet<Client>, Client) {
        let client = Client {
            net: self.net.clone(),
            provider: self.provider.clone().unwrap(),
            lie: Arc::default(),
            lose: Arc::default(),
            thief: Arc::default(),
            raced: Arc::default(),
        };
        let wallet = Wallet::create(
            &self.dir.path().join(format!("client-{seed}.sqlite")),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            client.clone(),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        (wallet, client)
    }
}

/// A wallet buys the Lightning Address of its code where a new one costs
/// something: never past what it was told, paid once under its key
/// however often asked, and registered unpaid since.
#[tokio::test]
async fn a_wallet_buys_its_lightning_address_once() {
    let mut eco = Eco::new().await;
    drop(eco.provider.take());
    let wallet =
        Wallet::open(&eco.dir.path().join("wallet.sqlite"), Link(eco.net.clone())).unwrap();
    let provider = Provider::open(wallet, Config::default())
        .unwrap()
        .take_donations(
            eco.node.clone(),
            DonationTerms {
                name_fee: Msat::sats(50),
                ..DonationTerms::default()
            },
            "https://swaps.test",
        )
        .unwrap();
    eco.provider = Some(Arc::new(provider));
    let (wallet, _) = eco.client(0x65).await;
    wallet
        .receive(&eco.net.pay(A, &wallet.address(), 500))
        .unwrap();
    let code = wallet.payment_code(&[A.into()]).unwrap().licash.unwrap();
    let name = licash_wallet::donation_name(&code);
    let address = format!("{name}@swaps.test");
    let held = || -> Msat { wallet.balance().unwrap().iter().map(|b| b.available).sum() };
    let provider_held = || -> Msat {
        let balance = eco.provider().wallet().balance().unwrap();
        balance.iter().map(|b| b.available).sum()
    };
    let (before, theirs) = (held(), provider_held());
    // Unpaid: declined.
    let unpaid = wallet
        .register_donation_name(PROVIDER, &code, "swaps.test")
        .await;
    assert!(format!("{unpaid:?}").contains("costs"), "{unpaid:?}");
    // Costing more than told: nothing paid.
    let key = [0x42; 32];
    let dear = wallet
        .buy_donation_name(PROVIDER, &code, "swaps.test", key, Msat::sats(49))
        .await;
    assert!(
        matches!(dear, Err(licash_wallet::Error::FeeRose { .. })),
        "{dear:?}"
    );
    assert_eq!(held(), before);
    // Bought: paid once, the hub's fee on top.
    let bought = wallet
        .buy_donation_name(PROVIDER, &code, "swaps.test", key, Msat::sats(50))
        .await
        .unwrap();
    assert_eq!(bought, address);
    let spent = before - held();
    assert!(spent > Msat::sats(50) && spent < Msat::sats(55), "{spent}");
    assert_eq!(provider_held(), theirs + Msat::sats(50));
    // Again under its key, as after a lost answer: handed over, not paid.
    let again = wallet
        .buy_donation_name(PROVIDER, &code, "swaps.test", key, Msat::sats(50))
        .await
        .unwrap();
    assert_eq!(again, address);
    assert_eq!(before - held(), spent);
    // Registered: answered unpaid.
    let registered = wallet
        .register_donation_name(PROVIDER, &code, "swaps.test")
        .await
        .unwrap();
    assert_eq!(registered, address);
    assert_eq!(provider_held(), theirs + Msat::sats(50));
}

/// A hub that released the payment for a Lightning Address knows enough to
/// ask the provider for the name of a code of its own first: declined, as
/// it cannot prove its code the payer's, so that the wallet's own request
/// registers its name, its fee spent on it.
#[tokio::test]
async fn a_hub_cannot_race_a_wallet_for_the_name_it_paid_for() {
    let mut eco = Eco::new().await;
    drop(eco.provider.take());
    let wallet =
        Wallet::open(&eco.dir.path().join("wallet.sqlite"), Link(eco.net.clone())).unwrap();
    let provider = Provider::open(wallet, Config::default())
        .unwrap()
        .take_donations(
            eco.node.clone(),
            DonationTerms {
                name_fee: Msat::sats(50),
                ..DonationTerms::default()
            },
            "https://swaps.test",
        )
        .unwrap();
    eco.provider = Some(Arc::new(provider));
    let (wallet, client) = eco.client(0x66).await;
    wallet
        .receive(&eco.net.pay(A, &wallet.address(), 500))
        .unwrap();
    let code = wallet.payment_code(&[A.into()]).unwrap().licash.unwrap();
    let thief = licash_wallet::LicashCode {
        address: licash::address::OwnerKeys::from_seed(&[0x77; 32])
            .unwrap()
            .address(),
        ..code.clone()
    };
    // A code of another wallet cannot be proved, so is not paid for.
    let held = || -> Msat { wallet.balance().unwrap().iter().map(|b| b.available).sum() };
    let before = held();
    let foreign = wallet
        .buy_donation_name(PROVIDER, &thief, "swaps.test", [0x44; 32], Msat::sats(50))
        .await;
    assert!(
        matches!(foreign, Err(licash_wallet::Error::Invalid(_))),
        "{foreign:?}"
    );
    assert_eq!(held(), before);
    *client.thief.lock().unwrap() = Some(thief.to_string());
    let bought = wallet
        .buy_donation_name(PROVIDER, &code, "swaps.test", [0x43; 32], Msat::sats(50))
        .await
        .unwrap();
    let name = licash_wallet::donation_name(&code);
    assert_eq!(bought, format!("{name}@swaps.test"));
    let raced = client.raced.lock().unwrap().take();
    assert_eq!(raced, Some(Err(Code::Declined)));
    let theirs = licash_wallet::donation_name(&thief);
    assert!(eco.provider().named(&theirs).is_err());
}

#[tokio::test]
async fn a_wallet_at_a_hub_without_a_gateway_is_paid_through_a_provider() {
    let eco = Eco::new().await;
    let (wallet, _) = eco.client(0x61).await;
    let offer = wallet.receive_offer(PROVIDER, A).await.unwrap();
    assert_eq!(
        (offer.terms.min, offer.max),
        (Msat::sats(10), Msat::sats(500))
    );
    assert_eq!(wallet.payable_until().unwrap(), None);
    let invoice = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), Some("Lunch"))
        .await
        .unwrap();
    assert_eq!(invoice.state, InvoiceState::Open);
    assert_eq!(invoice.memo.as_deref(), Some("Lunch"));
    // What the provider asks exactly: the amount and its fee.
    let request: Bolt11Invoice = invoice.request.unwrap().parse().unwrap();
    assert_eq!(request.amount_milli_satoshis(), Some(102_000));
    let hash: [u8; 32] = request.payment_hash().to_byte_array();
    // Payable until its invoice expires.
    let expires = i64::try_from(request.expires_at().unwrap().as_secs()).unwrap();
    assert_eq!(wallet.payable_until().unwrap(), Some(expires));
    // Unpaid, nothing to claim yet.
    let open = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!((open.state, open.lock), (InvoiceState::Open, None));
    eco.pay(hash, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    // The wallet claims the provider's lock, which settles the invoice.
    let paid = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
    assert!(paid.lock.is_some());
    assert_eq!(wallet.payable_until().unwrap(), None);
    let balance = wallet.balance().unwrap();
    assert_eq!(balance[0].available, Msat::sats(100));
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Settled);
    assert_eq!(eco.node.held(hash), Some((HeldState::Settled, 102_000)));
}

#[tokio::test]
async fn an_invoice_this_wallet_received_is_not_paid_again() {
    let eco = Eco::new().await;
    let (wallet, _) = eco.client(0x66).await;
    let invoice = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), None)
        .await
        .unwrap();
    let request = invoice.request.clone().unwrap();
    // Its own, unpaid: read as any invoice, to pay from another hub.
    assert!(wallet.read_invoice(&request).is_ok());
    let hash: [u8; 32] = request
        .parse::<Bolt11Invoice>()
        .unwrap()
        .payment_hash()
        .to_byte_array();
    eco.pay(hash, CLTV);
    eco.follow().await;
    let paid = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
    // Received: refused before any provider is asked, nothing locked.
    let read = wallet.read_invoice(&request);
    assert!(
        matches!(&read, Err(licash_wallet::Error::Invalid(why)) if why.contains("received")),
        "{read:?}"
    );
    let paying = wallet
        .pay_invoice_via(PROVIDER, A, &request, Msat::sats(100))
        .await;
    assert!(
        matches!(paying, Err(licash_wallet::Error::Invalid(_))),
        "{paying:?}"
    );
    assert!(wallet.locks().unwrap().is_empty());
}

#[tokio::test]
async fn an_invoice_at_an_extra_code_shows_the_provider_that_codes_address_only() {
    let eco = Eco::new().await;
    let (wallet, _) = eco.client(0x63).await;
    let code = wallet.add_code("Shop").await.unwrap();
    let sat = Msat::sats;
    let missing = wallet.invoice_at_code(9, PROVIDER, A, sat(100), None).await;
    assert!(missing.is_err(), "{missing:?}");
    let invoice = wallet
        .invoice_at_code(code.index, PROVIDER, A, sat(100), Some("Lunch"))
        .await
        .unwrap();
    assert_eq!(invoice.state, InvoiceState::Open);
    // Not this wallet's: its code's, whose wallet follows it.
    assert!(wallet.invoices().unwrap().is_empty());
    let request: Bolt11Invoice = invoice.request.clone().unwrap().parse().unwrap();
    let hash: [u8; 32] = request.payment_hash().to_byte_array();
    let receipt = eco.provider().receipt(&hash).unwrap().unwrap();
    assert_eq!(receipt.address, code.address.to_bytes().to_vec());
    assert_ne!(receipt.address, wallet.address().to_bytes().to_vec());
    eco.pay(hash, CLTV);
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Locked);
    let paid = wallet
        .follow_code_invoice(code.index, &invoice.hash)
        .await
        .unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
    assert!(wallet
        .balance()
        .unwrap()
        .iter()
        .all(|b| b.available.is_zero()));
    // Paid on to this wallet as what the code collects, less the hub's fee.
    let inboxed = wallet.collect_inbox().await.unwrap();
    assert!(
        inboxed.codes.failed.is_empty(),
        "{:?}",
        inboxed.codes.failed
    );
    assert_eq!(inboxed.codes.swept.len(), 1);
    let activity = wallet.code_activity().unwrap();
    // Shown as the code's, as any payment to it.
    assert_eq!(activity[0].received.len(), 1);
    assert_eq!(activity[0].received[0].amount, sat(100));
    let held: Msat = wallet.balance().unwrap().iter().map(|b| b.available).sum();
    assert!(held > sat(90) && held < sat(100), "{held}");
    eco.follow().await;
    assert_eq!(eco.state(&hash), ReceiptState::Settled);
}

#[tokio::test]
async fn an_invoice_at_an_extra_code_is_claimed_as_its_code_is_collected() {
    let eco = Eco::new().await;
    let (wallet, _) = eco.client(0x64).await;
    let code = wallet.add_code("Tips").await.unwrap();
    let invoice = wallet
        .invoice_at_code(code.index, PROVIDER, A, Msat::sats(100), None)
        .await
        .unwrap();
    let request: Bolt11Invoice = invoice.request.unwrap().parse().unwrap();
    let hash: [u8; 32] = request.payment_hash().to_byte_array();
    eco.pay(hash, CLTV);
    eco.follow().await;
    // Never followed by hand: claimed and paid on as the code is collected.
    wallet.collect_inbox().await.unwrap();
    let followed = wallet
        .follow_code_invoice(code.index, &invoice.hash)
        .await
        .unwrap();
    assert_eq!(followed.state, InvoiceState::Received, "{followed:?}");
    let held: Msat = wallet.balance().unwrap().iter().map(|b| b.available).sum();
    assert!(held > Msat::sats(90) && held < Msat::sats(100), "{held}");
}

#[tokio::test]
async fn an_invoice_asked_of_a_provider_is_resumed_and_checked_as_offered() {
    let eco = Eco::new().await;
    let (wallet, client) = eco.client(0x62).await;
    // Beyond what it takes: refused, nothing asked.
    let refused = wallet
        .invoice_through(PROVIDER, A, Msat::sats(501), None)
        .await;
    assert!(refused.is_err());
    assert_eq!(eco.provider().open_receives().unwrap(), 0);
    // The provider answering an invoice of another payment: dropped,
    // never handed out.
    let other = eco
        .provider()
        .receive(&eco.request(100, 9), None)
        .await
        .unwrap();
    *client.lie.lock().unwrap() = Some(other);
    let lied = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), None)
        .await
        .unwrap();
    assert!(
        matches!(&lied.state, InvoiceState::Canceled(why) if why.contains("another payment")),
        "{lied:?}"
    );
    assert!(lied.request.is_none());
    // Its request lost: pending, made on resuming.
    let before = eco.provider().open_receives().unwrap();
    client.lose.store(true, Ordering::Relaxed);
    let pending = wallet
        .invoice_through(PROVIDER, A, Msat::sats(50), None)
        .await;
    assert!(
        matches!(pending, Err(licash_wallet::Error::Pending { .. })),
        "{pending:?}"
    );
    assert_eq!(eco.provider().open_receives().unwrap(), before);
    wallet.resume().await.unwrap();
    let invoices = wallet.invoices().unwrap();
    let resumed = invoices
        .iter()
        .find(|i| i.amount == Msat::sats(50))
        .unwrap();
    assert!(resumed.request.is_some(), "{resumed:?}");
    assert_eq!(resumed.state, InvoiceState::Open);
    assert_eq!(eco.provider().open_receives().unwrap(), before + 1);
}

/// An invoice whose receipt its provider canceled and forgot, never paid,
/// is canceled once older than a provider keeps one; pending until then.
#[tokio::test]
async fn an_invoice_forgotten_by_its_provider_is_canceled_once_that_old() {
    let eco = Eco::new().await;
    let (wallet, _) = eco.client(0x64).await;
    let invoice = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), None)
        .await
        .unwrap();
    let hash: [u8; 32] = hex::decode(&invoice.hash).unwrap().try_into().unwrap();
    let provider = rusqlite::Connection::open(eco.path()).unwrap();
    provider
        .execute(
            "UPDATE provider_receives SET state = 'canceled' WHERE hash = ?1",
            [hash],
        )
        .unwrap();
    let later = licash_store::now() + licash_swaps::FORGET_AFTER + 60;
    assert_eq!(eco.provider().forget_canceled(later).unwrap(), 1);
    let unknown = wallet.follow_invoice(&invoice.hash).await;
    assert!(
        format!("{unknown:?}").contains("UnknownLock"),
        "{unknown:?}"
    );
    let client = eco.dir.path().join("client-100.sqlite");
    let aged = licash_store::now() - licash_api::swaps::FORGOTTEN_AFTER - 60;
    let client = rusqlite::Connection::open(client).unwrap();
    client
        .execute("UPDATE invoices SET created_at = ?1", [aged])
        .unwrap();
    let followed = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert!(
        matches!(&followed.state, InvoiceState::Canceled(why) if why.contains("forgotten")),
        "{followed:?}"
    );
    assert_eq!(wallet.payable_until().unwrap(), None);
}

#[tokio::test]
async fn an_invoice_of_an_exact_amount_is_asked_of_a_provider_naming_it() {
    let eco = Eco::new().await;
    let (wallet, _) = eco.client(0x63).await;
    let offer = wallet.receive_offer(PROVIDER, A).await.unwrap();
    assert!(offer
        .info
        .features
        .iter()
        .any(|f| f == swaps::FEATURE_RECEIVE_EXACT));
    // A memo or a description hash, not both.
    let both = wallet
        .invoice_exact_through(PROVIDER, A, 105_000, Some("Lunch"), Some([5; 32]))
        .await;
    assert!(both.is_err(), "{both:?}");
    assert_eq!(eco.provider().open_receives().unwrap(), 0);
    // To the millisatoshi: 105.5 sat asked, 103.5 sat paid.
    let sub_sat = wallet
        .invoice_exact_through(PROVIDER, A, 105_500, None, None)
        .await
        .unwrap();
    assert_eq!(sub_sat.amount, Msat::from_msat(103_500));
    let request: Bolt11Invoice = sub_sat.request.unwrap().parse().unwrap();
    assert_eq!(request.amount_milli_satoshis(), Some(105_500));
    assert_eq!(eco.provider().open_receives().unwrap(), 1);
    // Asking exactly 105 sat, committing to the hash: 103 sat paid, the
    // provider's fee of 2 the rest.
    let invoice = wallet
        .invoice_exact_through(PROVIDER, A, 105_000, None, Some([5; 32]))
        .await
        .unwrap();
    assert_eq!(
        (invoice.state.clone(), invoice.amount),
        (InvoiceState::Open, Msat::sats(103))
    );
    let request: Bolt11Invoice = invoice.request.clone().unwrap().parse().unwrap();
    assert_eq!(request.amount_milli_satoshis(), Some(105_000));
    match request.description() {
        lightning_invoice::Bolt11InvoiceDescriptionRef::Hash(h) => {
            assert_eq!(h.0.to_byte_array(), [5; 32])
        }
        other => panic!("{other:?}"),
    }
    let hash: [u8; 32] = request.payment_hash().to_byte_array();
    eco.pay(hash, CLTV);
    eco.follow().await;
    let paid = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
    assert_eq!(wallet.balance().unwrap()[0].available, Msat::sats(103));
    eco.follow().await;
    assert_eq!(eco.node.held(hash), Some((HeldState::Settled, 105_000)));
}

#[tokio::test]
async fn a_provider_makes_an_invoice_asking_what_the_wallet_names_once() {
    let eco = Eco::new().await;
    let provider = eco.provider();
    let refused = |r: Result<Receiving, Problem>| r.unwrap_err().code;
    // Less than the amount and its fee, or a hash with a memo: refused.
    let short = ReceiveRequest {
        asks: Some(Msat::sats(101)),
        ..eco.request(100, 7)
    };
    assert_eq!(refused(provider.receive(&short, None).await), Code::Invalid);
    let both = ReceiveRequest {
        memo: Some("Lunch".into()),
        description_hash: Some(Hex(vec![5; 32])),
        ..eco.request(100, 7)
    };
    assert_eq!(refused(provider.receive(&both, None).await), Code::Invalid);
    let exact = ReceiveRequest {
        asks: Some(Msat::sats(104)),
        description_hash: Some(Hex(vec![5; 32])),
        ..eco.request(100, 7)
    };
    let made = provider.receive(&exact, None).await.unwrap();
    let invoice: Bolt11Invoice = made.request.parse().unwrap();
    assert_eq!(invoice.amount_milli_satoshis(), Some(104_000));
    // The same again, the same invoice; asking otherwise under its hash,
    // declined.
    assert_eq!(
        provider.receive(&exact, None).await.unwrap().request,
        made.request
    );
    let other = ReceiveRequest {
        asks: Some(Msat::sats(105)),
        ..exact.clone()
    };
    assert_eq!(
        refused(provider.receive(&other, None).await),
        Code::Declined
    );
    let uncommitted = ReceiveRequest {
        description_hash: None,
        ..exact.clone()
    };
    assert_eq!(
        refused(provider.receive(&uncommitted, None).await),
        Code::Declined
    );
}

fn hash_of(invoice: &licash_wallet::Invoice) -> [u8; 32] {
    let request: Bolt11Invoice = invoice.request.clone().unwrap().parse().unwrap();
    request.payment_hash().to_byte_array()
}

/// `wallet` paid `amount` sat through the provider: the invoice, asked,
/// paid and claimed.
async fn paid_through(eco: &Eco, wallet: &Wallet<Client>, amount: u64) -> licash_wallet::Invoice {
    let invoice = wallet
        .invoice_through(PROVIDER, A, Msat::sats(amount), None)
        .await
        .unwrap();
    eco.pay(hash_of(&invoice), CLTV);
    eco.follow().await;
    let paid = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
    paid
}

/// What a swap provider is asked to pay is never the wallet's reusable
/// address: each invoice has an address of its own, derived from the seed
/// and a number, asked again as it was after an interruption.
#[tokio::test]
async fn a_provider_is_asked_to_pay_a_one_time_address_asked_again_as_it_was() {
    let eco = Eco::new().await;
    let (wallet, client) = eco.client(0x66).await;
    let seen = |invoice: &licash_wallet::Invoice| {
        eco.provider()
            .receipt(&hash_of(invoice))
            .unwrap()
            .unwrap()
            .address
    };
    let first = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), None)
        .await
        .unwrap();
    assert_eq!(seen(&first), one_time_address(0x66, 0));
    assert_ne!(seen(&first), wallet.address().to_bytes().to_vec());
    // Its request lost: stored with its address, and sent as stored once
    // resumed; no number is taken twice for it.
    client.lose.store(true, Ordering::Relaxed);
    let lost = wallet
        .invoice_through(PROVIDER, A, Msat::sats(50), None)
        .await;
    assert!(matches!(lost, Err(licash_wallet::Error::Pending { .. })));
    wallet.resume().await.unwrap();
    let resumed = wallet
        .invoices()
        .unwrap()
        .into_iter()
        .find(|i| i.amount == Msat::sats(50))
        .unwrap();
    assert_eq!(seen(&resumed), one_time_address(0x66, 1));
    wallet.resume().await.unwrap();
    assert_eq!(seen(&resumed), one_time_address(0x66, 1));
    let third = wallet
        .invoice_through(PROVIDER, A, Msat::sats(20), None)
        .await
        .unwrap();
    assert_eq!(seen(&third), one_time_address(0x66, 2));
}

/// Notes paid to a one-time owner are the wallet's as any: spent, refreshed,
/// exported to a wallet of its owner's with the hold keys of their owner,
/// and claimed in a dispute among the notes of its main address.
#[tokio::test]
async fn notes_paid_to_one_time_owners_are_spent_refreshed_exported_and_claimed() {
    use licash::crypto::x_only_pub;
    use licash_wallet::ClaimSlot;
    const ID: [u8; 32] = [7; 32];
    const SOURCE: [u8; 32] = [0x42; 32];
    let eco = Eco::new().await;
    let keyset = *eco.net.hub(A).info().keysets[0].id();
    let hold_of = |keys: &[(licash::note::Message, licash::crypto::ScalarBytes)]| {
        keys.iter()
            .all(|(message, key)| &x_only_pub(&key.to_scalar().unwrap()) == message.hold())
    };
    // A wallet holding notes of its main address and of two one-time owners.
    let funded = |seed: u8, amounts: [u64; 2]| {
        let eco = &eco;
        async move {
            let (wallet, _) = eco.client(seed).await;
            wallet
                .receive(&eco.net.pay(A, &wallet.address(), 20))
                .unwrap();
            for amount in amounts {
                paid_through(eco, &wallet, amount).await;
            }
            wallet
        }
    };
    let available =
        |w: &Wallet<Client>| -> Msat { w.balance().unwrap().iter().map(|b| b.available).sum() };

    // Refreshed, exported and claimed.
    let wallet = funded(0x68, [100, 50]).await;
    assert_eq!(available(&wallet), Msat::sats(170));
    assert!(wallet.refresh().await.unwrap() > 0);
    // A refresh is a payment to itself: it pays its hub's flat fee.
    let refreshed = available(&wallet);
    assert!(refreshed < Msat::sats(170) && refreshed > Msat::sats(160));
    let info: licash_api::bridge::Info = serde_json::from_value(serde_json::json!({
        "network": "regtest", "hub": A, "nostr": hex::encode(SOURCE), "relays": [],
        "open": false, "receive_fee": { "base_msat": 1000, "ppm": 0 },
    }))
    .unwrap();
    let mut to = [0; 32];
    hex::decode_to_slice(eco.payee.bridge_key(&info).unwrap(), &mut to).unwrap();
    let sealed = wallet.export_notes(&SOURCE, &to).unwrap();
    assert_eq!(sealed.amount, refreshed);
    let imported = eco.payee.import_notes(&sealed.sealed).unwrap();
    assert_eq!(imported.amount, refreshed);
    let theirs = eco.payee.claim_imported(&ID, &keyset, 1_000, 32).unwrap();
    assert_eq!(theirs.len() as u64, sealed.notes as u64);
    assert!(hold_of(&eco.payee.hold_keys(&theirs).unwrap()));
    // Claimed in a dispute: every note authorized by its own hold key.
    let slot = ClaimSlot {
        id: ID,
        keyset,
        cap: 1_000,
        max: 32,
    };
    let claimed = wallet.claim_notes(&ID, &[slot]).unwrap();
    assert_eq!(claimed.len() as u64, sealed.notes as u64);
    let keys = wallet.hold_keys(&claimed).unwrap();
    assert_eq!(keys.len(), claimed.len());
    assert!(hold_of(&keys));
    assert_eq!(wallet.ownerships(&claimed).unwrap().len(), claimed.len());

    // Spent: the hub takes a payment of nearly all of them, signed by each
    // note's owner.
    let wallet = funded(0x69, [100, 50]).await;
    let payee = eco.payee.address();
    wallet.send(A, &payee, Msat::sats(160)).await.unwrap();
    assert!(
        available(&wallet) < Msat::sats(10),
        "{}",
        available(&wallet)
    );
}

/// A lock paying a one-time owner that its hub never issued is owed it
/// under the keys of its owner, and claimed as before once retried.
#[tokio::test]
async fn an_owed_lock_paying_a_one_time_owner_is_claimed_with_its_keys() {
    use licash::crypto::x_only_pub;
    let eco = Eco::new().await;
    let keyset = *eco.net.hub(A).info().keysets[0].id();
    let (wallet, _) = eco.client(0x6a).await;
    let invoice = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), None)
        .await
        .unwrap();
    eco.pay(hash_of(&invoice), CLTV);
    eco.follow().await;
    // Its settlement lost: owed, its preimage revealed.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let pending = wallet.follow_invoice(&invoice.hash).await;
    assert!(pending.is_err(), "{pending:?}");
    let owed = wallet.owed_locks().unwrap();
    assert_eq!(owed.len(), 1);
    let claim = wallet.owed_claim(&owed[0].id, &keyset).unwrap().unwrap();
    assert_eq!(claim.value, Msat::sats(100));
    assert!(!claim.keys.is_empty());
    for (message, key) in &claim.keys {
        assert_eq!(&x_only_pub(&key.to_scalar().unwrap()), message.hold());
    }
    let paid = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
}

/// An invoice asked before one-time owners, its row without a record, is
/// sent as it was stored and claimed under the main owner.
#[tokio::test]
async fn an_invoice_stored_before_one_time_owners_is_claimed_under_the_main_owner() {
    let eco = Eco::new().await;
    let (wallet, client) = eco.client(0x6b).await;
    client.lose.store(true, Ordering::Relaxed);
    let lost = wallet
        .invoice_through(PROVIDER, A, Msat::sats(100), None)
        .await;
    assert!(lost.is_err(), "{lost:?}");
    // The file as an earlier version left it: the request carries the main
    // address, and nothing is recorded.
    let file = rusqlite::Connection::open(eco.dir.path().join("client-107.sqlite")).unwrap();
    let body: String = file
        .query_row("SELECT body FROM invoices", [], |r| r.get(0))
        .unwrap();
    let mut body: serde_json::Value = serde_json::from_str(&body).unwrap();
    body["address"] = serde_json::to_value(wallet.address()).unwrap();
    file.execute(
        "UPDATE invoices SET body = ?1",
        [serde_json::to_string(&body).unwrap()],
    )
    .unwrap();
    file.execute_batch(
        "DROP TABLE request_owners; DROP TABLE lock_owners; DROP TABLE note_owners;
         DELETE FROM schema_versions WHERE component = 'receive_owners';",
    )
    .unwrap();
    drop(file);
    wallet.resume().await.unwrap();
    let invoice = wallet.invoices().unwrap().remove(0);
    let receipt = eco.provider().receipt(&hash_of(&invoice)).unwrap().unwrap();
    assert_eq!(receipt.address, wallet.address().to_bytes().to_vec());
    eco.pay(hash_of(&invoice), CLTV);
    eco.follow().await;
    let paid = wallet.follow_invoice(&invoice.hash).await.unwrap();
    assert_eq!(paid.state, InvoiceState::Received, "{paid:?}");
    assert_eq!(wallet.balance().unwrap()[0].available, Msat::sats(100));
}

/// One kind of request a [`Gate`] holds back: its next, once armed, until
/// released.
#[derive(Clone)]
struct Hold {
    armed: Arc<AtomicBool>,
    entered: Arc<tokio::sync::Notify>,
    released: Arc<tokio::sync::Semaphore>,
}

impl Hold {
    fn new() -> Self {
        Self {
            armed: Arc::default(),
            entered: Arc::default(),
            released: Arc::new(tokio::sync::Semaphore::new(0)),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    /// Waited for until it holds the request it was armed for.
    async fn holding(&self) {
        tokio::time::timeout(Duration::from_secs(5), self.entered.notified())
            .await
            .unwrap();
    }
}

/// A hub transport that holds back its next hub info, and its next
/// request of any other kind, as each [`Hold`] is armed.
struct Gate {
    net: Arc<Net>,
    info: Hold,
    other: Hold,
}

impl Transport for Gate {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let url = url.to_owned();
        let hold = match url.ends_with(licash_api::INFO) {
            true => self.info.clone(),
            false => self.other.clone(),
        };
        let held = hold.armed.swap(false, Ordering::SeqCst);
        let net = self.net.clone();
        async move {
            if held {
                hold.entered.notify_one();
                hold.released.acquire().await.unwrap().forget();
            }
            net.serve(&url, body)
        }
    }
}

/// A provider holding notes its hub issued in public, which its step
/// refreshes, through a [`Gate`]; paid a receipt of 100 sat, its HTLCs
/// held at its node.
struct Refreshing {
    provider: Arc<Provider<Gate>>,
    info: Hold,
    other: Hold,
    hash: [u8; 32],
    _dir: tempfile::TempDir,
}

impl Refreshing {
    async fn new() -> Self {
        let net = Net::new();
        net.start(A, FEE);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.sqlite");
        let gate = Gate {
            net: net.clone(),
            info: Hold::new(),
            other: Hold::new(),
        };
        let (info, other) = (gate.info.clone(), gate.other.clone());
        let wallet =
            Wallet::create(&path, &[0x50; 32], ChainProfile::Core30DefaultRegtest, gate).unwrap();
        wallet.add_hub(A).await.unwrap();
        for _ in 0..HELD / 50 {
            wallet.receive(&net.pay(A, &wallet.address(), 50)).unwrap();
        }
        // As notes their hub issued in public are.
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("UPDATE notes SET known_to_hub = 1", []).unwrap();
        drop(db);
        let node = Arc::new(Fake::new());
        let provider = Provider::create(
            wallet,
            Config {
                min: Msat::sats(100),
                ..Config::default()
            },
        )
        .unwrap()
        .take_receives(node.clone(), TERMS)
        .unwrap();
        let provider = Arc::new(provider);
        let payee = Wallet::create(
            &dir.path().join("payee.sqlite"),
            &[0xd0; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        payee.add_hub(A).await.unwrap();
        node.tip(net.view(A).height(), [0; 32]);
        provider.wallet().add_hub(A).await.unwrap();
        let hash = lock_hash(&[5; 32]);
        let request = ReceiveRequest {
            hub: payee.hubs().unwrap()[0].1.address,
            address: payee.address(),
            amount: Msat::sats(100),
            hash: Hex(hash.to_vec()),
            memo: None,
            asks: None,
            description_hash: None,
        };
        provider.receive(&request, None).await.unwrap();
        node.pay_held(hash, net.view(A).height() + CLTV);
        Self {
            provider,
            info,
            other,
            hash,
            _dir: dir,
        }
    }

    /// Its step, under way until its refresh's payment, held back at the
    /// hub, is released.
    async fn refreshing(
        &self,
    ) -> tokio::task::JoinHandle<Result<Vec<(String, String)>, licash_swaps::Error>> {
        self.other.arm();
        let provider = self.provider.clone();
        let stepping = tokio::spawn(async move { provider.step().await });
        self.other.holding().await;
        stepping
    }

    /// Its receipts followed.
    fn follow(
        &self,
    ) -> tokio::task::JoinHandle<Result<Vec<(String, String)>, licash_swaps::Error>> {
        let provider = self.provider.clone();
        tokio::spawn(async move { provider.follow_receives().await })
    }

    /// The receipt locked, once, with no alert.
    fn assert_locked(&self) {
        let provider = &self.provider;
        let receipt = provider.receipt(&self.hash).unwrap().unwrap();
        assert_eq!(receipt.state, ReceiptState::Locked, "{receipt:?}");
        assert_eq!(provider.wallet().locks().unwrap().len(), 1);
        let events = provider.events(0, 100).unwrap();
        assert!(
            events
                .iter()
                .all(|e| !matches!(e.notice(), Some(Notice::Alert { .. }))),
            "{events:?}"
        );
    }
}

/// `task` not done within a moment: waiting, as `what` says it must.
async fn assert_waiting<T>(task: &tokio::task::JoinHandle<T>, what: &str) {
    let done = tokio::time::timeout(Duration::from_millis(100), async {
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
    });
    assert!(done.await.is_err(), "{what}");
}

/// The provider's refresh pays its known notes to itself, so that what it
/// holds is not known while that is in flight: a receipt paid then waits
/// for it, and is locked, not failed back for want of what is in flight.
#[tokio::test]
async fn a_receipt_paid_while_the_provider_refreshes_is_locked_once_it_is_done() {
    let eco = Refreshing::new().await;
    let provider = &eco.provider;
    let max_before = provider.info().unwrap().hubs[0].max;
    assert!(max_before > Msat::ZERO);
    let stepping = eco.refreshing().await;
    let held = provider.wallet().balance().unwrap();
    assert!(
        held.iter().all(|b| b.available < Msat::sats(100)),
        "{held:?}"
    );
    let advertised = provider.info().unwrap().hubs[0].max;
    assert_eq!(advertised, max_before, "info advertised less in flight");
    assert!(provider.check_stock().unwrap().is_empty());
    let following = eco.follow();
    assert_waiting(
        &following,
        "the receipt was taken while the refresh was in flight",
    )
    .await;
    eco.other.released.add_permits(1);
    assert!(stepping.await.unwrap().unwrap().is_empty());
    assert!(following.await.unwrap().unwrap().is_empty());
    eco.assert_locked();
}

/// A refresh begun once the receipt was checked against what the provider
/// holds, before its lock chose notes: the lock finds them in flight,
/// waits for the refresh, and is made with the notes it paid, not failed
/// back for want of them.
#[tokio::test]
async fn a_receipt_whose_lock_finds_its_notes_in_a_refresh_is_locked_once_it_is_done() {
    let eco = Refreshing::new().await;
    // Checked and recorded, its lock asking the hub's info first.
    eco.info.arm();
    let following = eco.follow();
    eco.info.holding().await;
    let stepping = eco.refreshing().await;
    eco.info.released.add_permits(1);
    assert_waiting(
        &following,
        "the receipt was given up while the refresh was in flight",
    )
    .await;
    eco.other.released.add_permits(1);
    assert!(stepping.await.unwrap().unwrap().is_empty());
    assert!(following.await.unwrap().unwrap().is_empty());
    eco.assert_locked();
}

/// Hub A admits the provider's lock, answers that it refused it, and
/// refuses to void it: the payment is held on to, and settled once the
/// wallet claims the lock.
#[tokio::test]
async fn a_receipt_whose_lock_was_falsely_refused_is_held_until_it_is_paid() {
    let mut eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, CLTV);
    eco.net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    eco.net
        .fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let _ = eco.provider().follow_receives().await;
    eco.follow().await;
    let lock = eco.provider().wallet().locks().unwrap().remove(0);
    assert!(matches!(lock.state, licash_wallet::LockState::Refused(_)));
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Accepted);
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Accepted);
    eco.payee.claim(A, &lock.id, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Settled);
}

/// The same lock never settled: told to the operator, never failed back.
#[tokio::test]
async fn a_receipt_whose_lock_was_falsely_refused_is_alerted_never_canceled() {
    let eco = Eco::new().await;
    let (_, hash) = eco.receive(100, 5).await;
    eco.pay(hash, CLTV);
    eco.net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    eco.net
        .fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let _ = eco.provider().follow_receives().await;
    eco.mine(RECEIVE_BLOCKS + 3 + 1 + 2 + 2).await;
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.alerts().len(), 1, "{:?}", eco.alerts());
    assert_eq!(eco.node.held(hash).unwrap().0, HeldState::Accepted);
}
