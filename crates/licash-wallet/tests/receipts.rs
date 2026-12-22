//! Signed receipts: a payee's signature is the proof that a payment was
//! accepted. A payee asks it of an invoice, a payment to a point whose scalar
//! completes the payee's signature, or a payer asks it of a payee's address,
//! a payment a signature of the payee's alone releases.

#[allow(dead_code)]
mod net;

use std::sync::Arc;

use licash::{receipt::Invoice, spend::ChainProfile};
use licash_api::{LockKind, LockState as HubLockState, SpendFee};
use licash_wallet::{Error, LicashCode, LockState, Msat, Protection, Wallet};
use net::{Link, Net, HUB, TIMING};
use serde_json::{json, Value};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const GOODS: [u8; 32] = [5; 32];

struct Party {
    dir: tempfile::TempDir,
    wallet: Wallet<Link>,
}

impl std::ops::Deref for Party {
    type Target = Wallet<Link>;
    fn deref(&self) -> &Wallet<Link> {
        &self.wallet
    }
}

async fn party(net: &Arc<Net>, seed: u8) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    Party { dir, wallet }
}

/// The wallet closed and opened again from its file, its contracts told to
/// it as they are of every opening.
fn reload(net: &Arc<Net>, party: Party) -> Party {
    let Party { dir, wallet } = party;
    drop(wallet);
    let wallet = Wallet::open(&dir.path().join("w.sqlite"), Link(net.clone())).unwrap();
    protect(&wallet, net);
    Party { dir, wallet }
}

/// What a wallet of contracts that claim every lock says, and the chain it
/// sees.
fn protect(wallet: &Wallet<Link>, net: &Net) {
    wallet.guard_point_locks(Arc::new(|_| Ok(Protection::Claimable)));
    wallet.guard_signature_locks(Arc::new(|_| Ok(Protection::Claimable)));
    let view = net.view(HUB);
    wallet.saw_tip(view.height());
    wallet.see_checkpoints(Arc::new(move |height| {
        let checkpoint = view.checkpoint(height);
        Box::pin(async move { Ok(checkpoint) })
    }));
}

/// Alice, holding one note of 64, and Bob, holding nothing, at a hub that
/// reads point and signature locks, Bob's contracts claiming them.
async fn parties() -> (Arc<Net>, Party, Party) {
    let net = Net::new();
    net.start(HUB, FEE);
    net.open_signature_locks(HUB);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    protect(&bob, &net);
    (net, alice, bob)
}

fn available(wallet: &Wallet<Link>) -> (Msat, Msat) {
    let balance = wallet.balance().unwrap();
    (balance[0].available, balance[0].pending)
}

fn hub_state(net: &Net, id: &str) -> HubLockState {
    let response = net
        .serve(&format!("{HUB}/v1/lock/{id}"), None)
        .expect("served");
    assert_eq!(response.status, 200);
    serde_json::from_slice(&response.body).unwrap()
}

fn settled(net: &Net, id: &str) -> bool {
    hub_state(net, id).settled.is_some()
}

async fn invoice(bob: &Party, amount: u64, expiry: Option<u32>) -> Invoice {
    bob.receipt_invoice(HUB, Msat::sats(amount), GOODS, expiry)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_payee_invoice_is_paid_and_its_receipt_is_the_payees_signature() {
    let (net, alice, bob) = parties().await;
    let invoice = invoice(&bob, 10, None).await;
    let lock = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    assert!(!lock.signature_lock);
    assert_eq!(
        (lock.amount, &lock.state, lock.point.is_some()),
        (Msat::sats(10), &LockState::Locked, true)
    );
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), None);
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));

    let alice = reload(&net, alice);
    let bob = reload(&net, bob);
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), None);
    let received = bob
        .accept_receipt_invoice(HUB, &lock.id, &invoice)
        .await
        .unwrap();
    assert_eq!(
        (received.id.as_str(), received.amount),
        (lock.id.as_str(), Msat::sats(10))
    );
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    assert!(settled(&net, &lock.id));

    let paid = alice.follow_lock(&lock.id).await.unwrap();
    assert!(matches!(paid.state, LockState::Paid(_)), "{:?}", paid.state);
    let receipt = alice.signed_receipt(&lock.id).unwrap().expect("a receipt");
    invoice.verify_receipt(&receipt).unwrap();
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));

    let alice = reload(&net, alice);
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), Some(receipt));
    let bob = reload(&net, bob);
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    assert!(matches!(
        bob.accept_receipt_invoice(HUB, &lock.id, &invoice).await,
        Err(Error::AlreadyReceived)
    ));
}

#[tokio::test]
async fn a_payer_requires_a_signature_and_its_receipt_is_the_payees_acceptance() {
    let (net, alice, bob) = parties().await;
    let (lock, order) = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, None)
        .await
        .unwrap();
    assert!(lock.signature_lock);
    assert_eq!(
        (lock.amount, &lock.state, lock.point),
        (Msat::sats(10), &LockState::Locked, None)
    );
    let state = hub_state(&net, &lock.id);
    assert_eq!(
        (state.kind, state.acceptance),
        (Some(LockKind::Signature), None)
    );
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), None);
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));

    let alice = reload(&net, alice);
    let bob = reload(&net, bob);
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), None);
    let received = bob
        .accept_receipt_order(HUB, &lock.id, &order)
        .await
        .unwrap();
    assert_eq!(
        (received.id.as_str(), received.amount),
        (lock.id.as_str(), Msat::sats(10))
    );
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    let state = hub_state(&net, &lock.id);
    assert_eq!(state.kind, Some(LockKind::Signature));
    let accepted = state.acceptance.expect("kept with the settlement");

    let paid = alice.follow_lock(&lock.id).await.unwrap();
    assert!(matches!(paid.state, LockState::Paid(_)), "{:?}", paid.state);
    let receipt = alice.signed_receipt(&lock.id).unwrap().expect("a receipt");
    assert_eq!(receipt, accepted);
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));

    let alice = reload(&net, alice);
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), Some(receipt));
    let bob = reload(&net, bob);
    assert!(matches!(
        bob.accept_receipt_order(HUB, &lock.id, &order).await,
        Err(Error::AlreadyReceived)
    ));
}

#[tokio::test]
async fn an_acceptance_disclosed_is_kept_and_retried_after_a_reload() {
    let (net, alice, bob) = parties().await;
    let (lock, order) = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, None)
        .await
        .unwrap();
    net.fail(licash_api::ACCEPT, net::Fault::Lost);
    assert!(bob
        .accept_receipt_order(HUB, &lock.id, &order)
        .await
        .is_err());
    assert!(!settled(&net, &lock.id));

    let bob = reload(&net, bob);
    let received = bob
        .accept_receipt_order(HUB, &lock.id, &order)
        .await
        .unwrap();
    assert_eq!(received.amount, Msat::sats(10));
    let accepted = hub_state(&net, &lock.id).acceptance.expect("kept");
    alice.follow_lock(&lock.id).await.unwrap();
    assert_eq!(alice.signed_receipt(&lock.id).unwrap(), Some(accepted));
}

#[tokio::test]
async fn an_invoice_is_paid_once_and_its_second_payment_is_refused() {
    let (net, alice, bob) = parties().await;
    let invoice = invoice(&bob, 10, None).await;
    let lock = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    let again = alice.pay_receipt_invoice(HUB, &invoice).await;
    assert!(
        matches!(&again, Err(Error::Invalid(why)) if why.contains("already attempted")),
        "{again:?}"
    );
    assert_eq!(alice.locks().unwrap().len(), 1);
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));

    let alice = reload(&net, alice);
    let again = alice.pay_receipt_invoice(HUB, &invoice).await;
    assert!(
        matches!(&again, Err(Error::Invalid(why)) if why.contains("already attempted")),
        "{again:?}"
    );
    assert_eq!(alice.locks().unwrap()[0].id, lock.id);
    assert_eq!(alice.locks().unwrap().len(), 1);
}

async fn funded_payers(net: &Arc<Net>, alice: &Party) -> Party {
    let carol = party(net, 3).await;
    carol.receive(&net.pay(HUB, &carol.address(), 64)).unwrap();
    assert_eq!(available(alice), (Msat::sats(64), Msat::sats(0)));
    assert_eq!(available(&carol), (Msat::sats(64), Msat::sats(0)));
    carol
}

#[tokio::test]
async fn two_payers_of_one_invoice_lock_twice_and_only_the_selected_lock_is_accepted() {
    let (net, alice, bob) = parties().await;
    let carol = funded_payers(&net, &alice).await;
    let invoice = invoice(&bob, 10, Some(20)).await;

    let first = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    let second = carol.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(
        (&first.state, &second.state),
        (&LockState::Locked, &LockState::Locked)
    );
    for (payer, lock) in [(&alice, &first), (&carol, &second)] {
        let again = payer.pay_receipt_invoice(HUB, &invoice).await;
        assert!(
            matches!(&again, Err(Error::Invalid(why)) if why.contains("already attempted")),
            "{again:?}"
        );
        assert_eq!(payer.locks().unwrap().len(), 1);
        assert_eq!(available(payer), (Msat::sats(50), Msat::sats(12)));
        assert!(!settled(&net, &lock.id));
    }

    let received = bob
        .accept_receipt_invoice(HUB, &first.id, &invoice)
        .await
        .unwrap();
    assert_eq!(
        (received.id.as_str(), received.amount),
        (first.id.as_str(), Msat::sats(10))
    );
    assert!(settled(&net, &first.id));
    assert!(!settled(&net, &second.id));

    let late = bob.accept_receipt_invoice(HUB, &second.id, &invoice).await;
    assert!(
        matches!(&late, Err(Error::Invalid(why)) if why.contains("different lock")),
        "{late:?}"
    );
    assert!(!settled(&net, &second.id));
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));

    let paid = alice.follow_lock(&first.id).await.unwrap();
    assert!(matches!(paid.state, LockState::Paid(_)), "{:?}", paid.state);
    invoice
        .verify_receipt(&alice.signed_receipt(&first.id).unwrap().expect("a receipt"))
        .unwrap();
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
    assert_eq!(
        carol.follow_lock(&second.id).await.unwrap().state,
        LockState::Locked
    );
    assert_eq!(available(&carol), (Msat::sats(50), Msat::sats(12)));

    net.mine(HUB, 18, None);
    let carol = reload(&net, carol);
    let resumed = carol.resume().await.unwrap();
    assert!(resumed
        .locks
        .iter()
        .all(|lock| lock.state == LockState::Refunded));
    assert_eq!(
        carol.follow_lock(&second.id).await.unwrap().state,
        LockState::Refunded
    );
    assert_eq!(carol.signed_receipt(&second.id).unwrap(), None);
    assert_eq!(available(&carol), (Msat::sats(60), Msat::sats(0)));
    assert_eq!(
        hub_state(&net, &second.id).settled,
        Some(licash_api::Settled::Refund)
    );
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
}

#[tokio::test]
async fn a_second_payer_locks_after_acceptance_but_the_payee_refuses_and_the_lock_is_refunded() {
    let (net, alice, bob) = parties().await;
    let carol = funded_payers(&net, &alice).await;
    let invoice = invoice(&bob, 10, Some(20)).await;

    let first = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    bob.accept_receipt_invoice(HUB, &first.id, &invoice)
        .await
        .unwrap();
    assert!(settled(&net, &first.id));

    let second = carol.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    assert_eq!(second.state, LockState::Locked);
    let state = hub_state(&net, &second.id);
    assert_eq!((state.settled, state.kind), (None, Some(LockKind::Point)));
    assert_eq!(available(&carol), (Msat::sats(50), Msat::sats(12)));

    let late = bob.accept_receipt_invoice(HUB, &second.id, &invoice).await;
    assert!(
        matches!(&late, Err(Error::Invalid(why)) if why.contains("different lock")),
        "{late:?}"
    );
    assert!(!settled(&net, &second.id));
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));

    net.mine(HUB, 18, None);
    let carol = reload(&net, carol);
    let resumed = carol.resume().await.unwrap();
    assert!(resumed
        .locks
        .iter()
        .all(|lock| lock.state == LockState::Refunded));
    assert_eq!(
        hub_state(&net, &second.id).settled,
        Some(licash_api::Settled::Refund)
    );
    assert_eq!(carol.signed_receipt(&second.id).unwrap(), None);
    assert_eq!(available(&carol), (Msat::sats(60), Msat::sats(0)));
    let paid = alice.follow_lock(&first.id).await.unwrap();
    assert!(matches!(paid.state, LockState::Paid(_)), "{:?}", paid.state);
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
}

#[tokio::test]
async fn an_invoice_of_another_order_or_amount_or_payee_is_not_accepted() {
    let (net, alice, bob) = parties().await;
    let carol = party(&net, 3).await;
    protect(&carol, &net);
    let invoice = invoice(&bob, 10, None).await;
    let other = self::invoice(&bob, 10, None).await;
    let lock = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();

    let refused = bob.accept_receipt_invoice(HUB, &lock.id, &other).await;
    assert!(matches!(&refused, Err(Error::Invalid(_))), "{refused:?}");
    let foreign = self::invoice(&carol, 10, None).await;
    assert!(bob
        .accept_receipt_invoice(HUB, &lock.id, &foreign)
        .await
        .is_err());
    assert!(carol
        .accept_receipt_invoice(HUB, &lock.id, &invoice)
        .await
        .is_err());
    assert!(!settled(&net, &lock.id));

    // A payment of another amount to the invoice's point is not its payment.
    let short = self::invoice(&bob, 10, None).await;
    let paid = alice
        .lock_point(
            HUB,
            &bob.address(),
            Msat::sats(8),
            &short.point().unwrap(),
            Some(short.order().expiry),
        )
        .await
        .unwrap();
    let refused = bob.accept_receipt_invoice(HUB, &paid.id, &short).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("pays")),
        "{refused:?}"
    );
    assert!(!settled(&net, &paid.id));
    assert_eq!(alice.signed_receipt(&paid.id).unwrap(), None);

    assert_eq!(
        bob.accept_receipt_invoice(HUB, &lock.id, &invoice)
            .await
            .unwrap()
            .amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn an_order_of_other_terms_or_payee_or_lock_is_not_accepted() {
    let (net, alice, bob) = parties().await;
    let carol = party(&net, 3).await;
    protect(&carol, &net);
    let (lock, order) = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, None)
        .await
        .unwrap();
    let (second, other) = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, None)
        .await
        .unwrap();

    let mut amount = order.clone();
    amount.amount = Msat::sats(9);
    let mut description = order.clone();
    description.description = [6; 32];
    let mut reference = order.clone();
    reference.reference = [7; 32];
    for wrong in [&amount, &description, &reference, &other] {
        assert!(
            bob.accept_receipt_order(HUB, &lock.id, wrong)
                .await
                .is_err(),
            "{wrong:?}"
        );
    }
    assert!(carol
        .accept_receipt_order(HUB, &lock.id, &order)
        .await
        .is_err());
    assert!(bob
        .accept_receipt_order(HUB, &second.id, &order)
        .await
        .is_err());
    assert!(!settled(&net, &lock.id) && !settled(&net, &second.id));
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));

    assert_eq!(
        bob.accept_receipt_order(HUB, &lock.id, &order)
            .await
            .unwrap()
            .amount,
        Msat::sats(10)
    );
    assert_eq!(
        bob.accept_receipt_order(HUB, &second.id, &other)
            .await
            .unwrap()
            .amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn a_hub_without_signature_locks_makes_no_signature_lock() {
    let net = Net::new();
    net.start(HUB, FEE);
    net.open_point_locks(HUB);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    let refused = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("signature-locks")),
        "{refused:?}"
    );
    assert!(alice.locks().unwrap().is_empty());
    assert_eq!(available(&alice), (Msat::sats(64), Msat::sats(0)));
}

#[tokio::test]
async fn no_receipt_is_given_for_a_lock_refunded() {
    let (net, alice, bob) = parties().await;
    let invoice = invoice(&bob, 10, Some(8)).await;
    let by_invoice = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    let (by_order, order) = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, Some(8))
        .await
        .unwrap();
    for id in [&by_invoice.id, &by_order.id] {
        assert_eq!(alice.signed_receipt(id).unwrap(), None);
    }
    net.mine(HUB, 6, None);
    let alice = reload(&net, alice);
    let resumed = alice.resume().await.unwrap();
    assert!(resumed
        .locks
        .iter()
        .all(|lock| lock.state == LockState::Refunded));
    for id in [&by_invoice.id, &by_order.id] {
        assert_eq!(
            alice.follow_lock(id).await.unwrap().state,
            LockState::Refunded
        );
        assert_eq!(alice.signed_receipt(id).unwrap(), None);
    }
    assert_eq!(available(&alice), (Msat::sats(56), Msat::sats(0)));

    assert!(bob
        .accept_receipt_invoice(HUB, &by_invoice.id, &invoice)
        .await
        .is_err());
    assert!(bob
        .accept_receipt_order(HUB, &by_order.id, &order)
        .await
        .is_err());
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));
}

async fn act(wallet: &Wallet<Link>, request: Value) -> Value {
    let answer = wallet.receipt_action(&request.to_string()).await.unwrap();
    serde_json::from_str(&answer).unwrap()
}

async fn refused(wallet: &Wallet<Link>, request: Value) -> bool {
    wallet.receipt_action(&request.to_string()).await.is_err()
}

fn text(item: &Value) -> &str {
    item["text"].as_str().unwrap()
}

fn code(party: &Party) -> String {
    let code = LicashCode {
        network: ChainProfile::Core30DefaultRegtest,
        address: party.address(),
        mailbox: None,
        hubs: Vec::new(),
        locations: Vec::new(),
    };
    format!("licash:{code}")
}

#[tokio::test]
async fn reviewing_a_receipt_does_not_spend_and_confirming_respects_both_limits() {
    let (_, alice, bob) = parties().await;
    let mut request = json!({"action":"preview","url":HUB,"code":code(&bob),
        "amount_msat":10_001,"description":"café"});
    let quote = act(&alice, request.clone()).await;
    assert_eq!(quote["fee_msat"], 4000);
    assert_eq!(quote["locked_msat"], 12001);
    assert_eq!(quote["amount_msat"], 10001);
    request["action"] = json!("send");
    request["expiry"] = quote["expiry"].clone();
    request["max_fee_msat"] = json!(3999);
    request["max_locked_msat"] = json!(12001);
    assert!(refused(&alice, request.clone()).await);
    request["max_fee_msat"] = quote["fee_msat"].clone();
    request["max_locked_msat"] = json!(12000);
    assert!(refused(&alice, request.clone()).await);
    assert!(alice.locks().unwrap().is_empty());
    assert!(alice.sends().unwrap().is_empty());
    assert_eq!(available(&alice), (Msat::sats(64), Msat::ZERO));
    request["max_locked_msat"] = quote["locked_msat"].clone();
    let sent = act(&alice, request).await;
    assert_eq!(sent["expiry"], quote["expiry"]);
    assert_eq!(
        available(&alice),
        (Msat::from_msat(49999), Msat::from_msat(12001))
    );
}

#[tokio::test]
async fn competing_offers_are_distinguished_from_the_accepted_invoice_after_restart() {
    let (net, alice, bob) = parties().await;
    let carol = funded_payers(&net, &alice).await;
    let invoice = act(
        &bob,
        json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"tea"}),
    )
    .await;
    let preview = json!({"action":"preview","text":text(&invoice)});
    let price = act(&alice, preview.clone()).await;
    let request = json!({"action":"pay","text":text(&invoice),"max_fee_msat":price["fee_msat"],
        "max_locked_msat":price["locked_msat"],"expiry":price["expiry"]});
    let first = act(&alice, request.clone()).await;
    assert!(refused(&alice, preview).await);
    let other = act(&carol, request).await;
    assert_eq!(act(&bob, json!({"action":"local"})).await, json!([]));
    let offers = act(&bob, json!({"action":"sync"})).await;
    assert_eq!(offers.as_array().unwrap().len(), 2);
    assert!(offers
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["state"] == "pending"));
    act(&bob, json!({"action":"accept","text":text(&first)})).await;
    let bob = reload(&net, bob);
    let history = act(&bob, json!({"action":"sync"})).await;
    let state = |payment: &Value| {
        history
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == payment["id"])
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(state(&first), "paid");
    assert_eq!(state(&other), "duplicate");
    assert!(refused(&bob, json!({"action":"accept","text":text(&other)})).await);
    assert_eq!(available(&bob), (Msat::sats(10), Msat::ZERO));
}

#[tokio::test]
async fn activity_keeps_offline_offers_and_rechecks_before_acceptance() {
    let (net, alice, bob) = parties().await;
    let sent=act(&alice,json!({"action":"send","url":HUB,"code":code(&bob),"amount_msat":10000,"description":"tea"})).await;
    let synced = act(&bob, json!({"action":"sync"})).await;
    assert_eq!(synced[0]["state"], "pending");
    assert_eq!(synced[0]["stale"], false);
    let bob = reload(&net, bob);
    net.fail(licash_api::INFO, net::Fault::Lost);
    for action in ["local", "sync"] {
        let cached = act(&bob, json!({"action":action})).await;
        assert_eq!(cached[0]["state"], "unknown");
        assert_eq!(cached[0]["stale"], true);
        assert_eq!(cached[0]["id"], sent["id"]);
    }
    assert_eq!(available(&bob), (Msat::ZERO, Msat::ZERO));
    act(&bob, json!({"action":"accept","text":text(&sent)})).await;
    let received = act(&bob, json!({"action":"local"})).await;
    assert_eq!(received[0]["state"], "paid");
    assert_eq!(received[0]["at"], bob.receipts().unwrap()[0].received_at);
    let paid = act(&alice, json!({"action":"sync"})).await;
    let proof = paid[0]["receipt"].as_str().unwrap();
    assert_eq!(
        licash_wallet::verify_receipt_proof(proof).unwrap()["id"],
        sent["id"]
    );
}

#[tokio::test]
async fn a_lost_lock_reply_keeps_the_offer_and_retries_the_same_encrypted_notice() {
    let (net, alice, bob) = parties().await;
    let made = act(
        &bob,
        json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"coffee"}),
    )
    .await;
    net.fail(licash_api::LOCK, net::Fault::Dropped);
    assert!(refused(&alice, json!({"action":"pay","text":text(&made)})).await);
    let alice = reload(&net, alice);
    net.fail(licash_api::notices::PATH, net::Fault::Dropped);
    let sent = act(&alice, json!({"action":"list"})).await;
    assert_eq!(sent[0]["description"], "coffee");
    let alice = reload(&net, alice);
    assert_eq!(act(&alice, json!({"action":"list"})).await, sent);
    let incoming = act(&bob, json!({"action":"list"})).await;
    assert_eq!(incoming.as_array().unwrap().len(), 1);
    assert_eq!(text(&incoming[0]), text(&sent[0]));
    assert_eq!(alice.locks().unwrap().len(), 1);
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
}

#[tokio::test]
async fn a_notice_refused_for_a_dead_lock_is_not_retried() {
    for code in [licash_api::Code::LockExpired, licash_api::Code::Settled] {
        let (net, alice, bob) = parties().await;
        let made = act(
            &bob,
            json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"coffee"}),
        )
        .await;
        net.fail(licash_api::notices::PATH, net::Fault::Refused(code));
        let sent = act(&alice, json!({"action":"pay","text":text(&made)})).await;
        assert_eq!(sent["delivered"], json!(true), "{code:?}");
        let listed = act(&alice, json!({"action":"local"})).await;
        assert_eq!(listed[0]["delivered"], json!(true), "{code:?}");
        assert!(net.hub(HUB).lock_notices(0).unwrap().is_empty());
        net.fail(licash_api::notices::PATH, net::Fault::Lost);
        let synced = act(&alice, json!({"action":"sync"})).await;
        assert_eq!(synced[0]["delivered"], json!(true), "{code:?}");
    }
}

#[tokio::test]
async fn an_invoice_paid_through_the_ui_contract_shows_to_an_offline_payee_and_its_payer() {
    let (net, alice, bob) = parties().await;
    let made = act(
        &bob,
        json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"coffee"}),
    )
    .await;
    let offer = made["text"].as_str().unwrap().to_owned();
    assert_eq!(act(&alice, json!({"action":"list"})).await, json!([]));

    let shown = act(&alice, json!({"action":"inspect","text":offer})).await;
    assert_eq!(
        (&shown["kind"], &shown["state"], &shown["amount_msat"]),
        (&json!("invoice"), &json!("pending"), &json!(10_000))
    );
    let bob = reload(&net, bob);
    let sent = act(&alice, json!({"action":"pay","text":offer})).await;
    assert_eq!(sent["delivered"], json!(true));
    let paid = sent["text"].as_str().unwrap().to_owned();
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));

    let bob = reload(&net, bob);
    let incoming = act(&bob, json!({"action":"list"})).await;
    let [item] = incoming.as_array().unwrap().as_slice() else {
        panic!("{incoming}");
    };
    assert_eq!(text(item), paid);
    assert_eq!(
        (
            &item["incoming"],
            &item["kind"],
            &item["state"],
            &item["amount_msat"],
            &item["description"]
        ),
        (
            &json!(true),
            &json!("offer"),
            &json!("pending"),
            &json!(10_000),
            &json!("coffee")
        )
    );
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));

    let mine = act(&alice, json!({"action":"list"})).await;
    assert_eq!(mine[0]["incoming"], json!(false));
    assert_eq!(
        (&mine[0]["state"], &mine[0]["receipt"]),
        (&json!("pending"), &Value::Null)
    );

    let accepted = act(&bob, json!({"action":"accept","text":paid})).await;
    assert_eq!(accepted["id"], item["id"]);
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    let after = act(&reload(&net, bob), json!({"action":"list"})).await;
    assert_eq!(after[0]["state"], json!("paid"));

    let mine = act(&alice, json!({"action":"list"})).await;
    assert_eq!(mine[0]["state"], json!("paid"));
    let proof = mine[0]["receipt"].as_str().expect("a receipt");
    assert!(
        proof.starts_with("licash-proof:") && proof.ends_with(&paid),
        "{proof}"
    );
    let id = item["id"].as_str().unwrap();
    let signature = alice.signed_receipt(id).unwrap().unwrap();
    assert!(proof.starts_with(&format!("licash-proof:{}:", hex::encode(signature.0))));
    let verified = act(&alice, json!({"action":"inspect","text":proof})).await;
    assert_eq!(verified["attribution"], "invoice");
    assert_ne!(verified["id"], id);
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

#[tokio::test]
async fn a_signature_request_sent_through_the_ui_contract_is_accepted_into_a_receipt() {
    let (net, alice, bob) = parties().await;
    let request = json!({"action":"send","url":HUB,"code":code(&bob),
        "amount_msat":10_000,"description":"parcel"});
    assert!(
        refused(
            &alice,
            json!({"action":"send","url":HUB,"code":code(&bob),"amount_msat":10_000,
            "description":"bad\ntext"})
        )
        .await
    );
    assert!(alice.locks().unwrap().is_empty());
    let sent = act(&alice, request).await;
    assert_eq!(sent["delivered"], json!(true));
    let offer = sent["text"].as_str().unwrap().to_owned();
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
    assert_eq!(
        hub_state(&net, sent["id"].as_str().unwrap()).kind,
        Some(LockKind::Signature)
    );

    let bob = reload(&net, bob);
    let incoming = act(&bob, json!({"action":"list"})).await;
    assert_eq!(incoming.as_array().unwrap().len(), 1);
    assert_eq!(text(&incoming[0]), offer);
    assert_eq!(incoming[0]["state"], json!("pending"));
    assert_eq!(incoming[0]["description"], json!("parcel"));

    let mine = act(&alice, json!({"action":"list"})).await;
    assert_eq!(mine[0]["receipt"], Value::Null);
    act(&bob, json!({"action":"accept","text":offer})).await;
    assert!(refused(&bob, json!({"action":"accept","text":offer})).await);
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));

    let mine = act(&alice, json!({"action":"list"})).await;
    assert_eq!(mine[0]["state"], json!("paid"));
    let accepted = hub_state(&net, sent["id"].as_str().unwrap())
        .acceptance
        .expect("kept");
    assert_eq!(
        mine[0]["receipt"],
        json!(format!("licash-proof:{}:{offer}", hex::encode(accepted.0)))
    );
    let verified = act(
        &alice,
        json!({"action":"inspect","text":mine[0]["receipt"]}),
    )
    .await;
    assert_eq!(verified["attribution"], "offer");
    assert_eq!(verified["id"], sent["id"]);
    assert!(
        refused(
            &alice,
            json!({"action":"inspect","text":format!("licash-proof:{}:{offer}","00".repeat(64))})
        )
        .await
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

#[tokio::test]
async fn both_receipts_can_be_recovered_from_public_disclosure_before_contacting_the_hub() {
    let (net, alice, bob) = parties().await;
    let inv = invoice(&bob, 10, None).await;
    let a = alice.pay_receipt_invoice(HUB, &inv).await.unwrap();
    let (b, order) = alice
        .send_for_receipt(HUB, bob.address(), Msat::sats(10), GOODS, None)
        .await
        .unwrap();
    bob.accept_receipt_invoice(HUB, &a.id, &inv).await.unwrap();
    bob.accept_receipt_order(HUB, &b.id, &order).await.unwrap();
    let sig = hub_state(&net, &b.id).acceptance.unwrap();
    let z = hub_state(&net, &a.id).preimage.unwrap().0;
    let disclosure = [z.as_slice(), &sig.0].concat();
    for lock in [&a, &b] {
        let id = licash_api::lock_id(&lock.id).unwrap();
        alice.recover_receipt(&id, &[0; 96]).unwrap();
        alice.recover_receipt(&id, &disclosure[..95]).unwrap();
        assert!(alice.signed_receipt(&lock.id).unwrap().is_none());
        alice.recover_receipt(&id, &disclosure).unwrap();
    }
    let alice = reload(&net, alice);
    inv.verify_receipt(&alice.signed_receipt(&a.id).unwrap().unwrap())
        .unwrap();
    assert_eq!(alice.signed_receipt(&b.id).unwrap(), Some(sig));
}

#[tokio::test]
async fn a_receipt_offer_is_private_to_its_payee() {
    let (net, alice, bob) = parties().await;
    let carol = party(&net, 3).await;
    protect(&carol, &net);
    for request in [
        json!({"action":"send","url":HUB,"code":code(&bob),"amount_msat":10_000,"description":"a"}),
        json!({"action":"pay","text":act(&bob, json!({"action":"invoice","url":HUB,
            "amount_msat":10_000,"description":"b"})).await["text"]}),
    ] {
        act(&alice, request).await;
    }
    assert_eq!(act(&carol, json!({"action":"list"})).await, json!([]));
    assert_eq!(
        act(&alice, json!({"action":"list"}))
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let bobs = act(&bob, json!({"action":"list"})).await;
    assert_eq!(bobs.as_array().unwrap().len(), 2);
    for item in bobs.as_array().unwrap() {
        assert!(refused(&carol, json!({"action":"inspect","text":text(item)})).await);
        assert!(refused(&carol, json!({"action":"accept","text":text(item)})).await);
    }
    assert_eq!(available(&carol), (Msat::sats(0), Msat::sats(0)));
    assert_eq!(
        act(&reload(&net, carol), json!({"action":"list"})).await,
        json!([])
    );
}

fn invoice_of(offer: &str) -> Invoice {
    let body: Value =
        serde_json::from_str(offer.strip_prefix("licash-receipt:").expect("a receipt")).unwrap();
    Invoice::from_bytes(&hex::decode(body["data"].as_str().unwrap()).unwrap()).unwrap()
}

async fn invoice_text(wallet: &Wallet<Link>, description: &str, one_time: bool) -> Value {
    act(
        wallet,
        json!({"action":"invoice","url":HUB,"amount_msat":10_000,
            "description":description,"one_time":one_time}),
    )
    .await
}

#[tokio::test]
async fn issued_invoices_are_listed_newest_first_with_their_state_and_show_again() {
    let (net, alice, bob) = parties().await;
    assert_eq!(act(&bob, json!({"action":"invoices"})).await, json!([]));
    let old = bob
        .receipt_invoice(HUB, Msat::sats(7), GOODS, Some(8))
        .await
        .unwrap();
    let paid = invoice_text(&bob, "tea", false).await;
    let open = invoice_text(&bob, "cake", true).await;
    let sent = act(&alice, json!({"action":"pay","text":text(&paid)})).await;
    act(&bob, json!({"action":"sync"})).await;
    act(&bob, json!({"action":"accept","text":text(&sent)})).await;

    net.mine(HUB, 10, None);
    bob.saw_tip(net.view(HUB).height());
    let bob = reload(&net, bob);
    let listed = act(&bob, json!({"action":"invoices"})).await;
    let [cake, tea, legacy] = listed.as_array().unwrap().as_slice() else {
        panic!("{listed}");
    };
    assert_eq!(
        (&cake["state"], &cake["paid"], &cake["one_time"]),
        (&json!("open"), &Value::Null, &json!(true))
    );
    assert_eq!(
        (&tea["state"], &tea["paid"], &tea["one_time"]),
        (&json!("paid"), &sent["id"], &json!(false))
    );
    assert_eq!(
        (&legacy["state"], &legacy["text"], &legacy["amount_msat"]),
        (&json!("expired"), &Value::Null, &json!(7_000))
    );
    assert_eq!(legacy["id"], hex::encode(old.order().reference));
    for (item, offer, description) in [(cake, &open, "cake"), (tea, &paid, "tea")] {
        assert_eq!(text(item), text(offer));
        assert_eq!(
            (&item["description"], &item["url"], &item["amount_msat"]),
            (&json!(description), &json!(HUB), &json!(10_000))
        );
        let shown = act(&alice, json!({"action":"inspect","text":text(item)})).await;
        assert_eq!(
            (&shown["kind"], &shown["description"], &shown["expiry"]),
            (&json!("invoice"), &json!(description), &item["expiry"])
        );
    }
}

#[tokio::test]
async fn a_one_time_invoice_is_paid_to_its_own_owner_and_found_by_a_sync_after_the_cursor_moved() {
    let (net, alice, bob) = parties().await;
    let main = invoice_text(&bob, "main", false).await;
    let by_main = act(&alice, json!({"action":"pay","text":text(&main)})).await;
    assert_eq!(
        act(&bob, json!({"action":"sync"}))
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let once = invoice_text(&bob, "once", true).await;
    let order = invoice_of(text(&once)).order().clone();
    assert_eq!(invoice_of(text(&main)).order().recipient, bob.address());
    assert_ne!(order.recipient, bob.address());
    let by_once = act(&alice, json!({"action":"pay","text":text(&once)})).await;

    let bob = reload(&net, bob);
    let found = act(&bob, json!({"action":"sync"})).await;
    assert_eq!(found.as_array().unwrap().len(), 2);
    assert!(found
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["state"] == "pending"));
    act(&bob, json!({"action":"accept","text":text(&by_once)})).await;
    act(&bob, json!({"action":"accept","text":text(&by_main)})).await;
    assert_eq!(available(&bob), (Msat::sats(20), Msat::ZERO));

    let bob = reload(&net, bob);
    let local = act(&bob, json!({"action":"local"})).await;
    assert!(local
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["state"] == "paid"));
    assert_eq!(available(&bob), (Msat::sats(20), Msat::ZERO));
    assert!(matches!(
        bob.accept_receipt_invoice(
            HUB,
            by_once["id"].as_str().unwrap(),
            &invoice_of(text(&once))
        )
        .await,
        Err(Error::AlreadyReceived)
    ));

    let mine = act(&alice, json!({"action":"sync"})).await;
    let item = mine
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == by_once["id"])
        .unwrap();
    let proof = item["receipt"].as_str().expect("a receipt");
    let verified = licash_wallet::verify_receipt_proof(proof).unwrap();
    assert_eq!(
        verified["recipient"],
        hex::encode(order.recipient.to_bytes())
    );
    assert_ne!(verified["recipient"], hex::encode(bob.address().to_bytes()));

    let listed = act(&bob, json!({"action":"invoices"})).await;
    assert_eq!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .map(|i| (i["state"].clone(), i["one_time"].clone()))
            .collect::<Vec<_>>(),
        vec![(json!("paid"), json!(true)), (json!("paid"), json!(false))]
    );
}

#[tokio::test]
async fn a_second_payer_of_a_paid_one_time_invoice_is_still_found_and_marked_duplicate() {
    let (net, alice, bob) = parties().await;
    let carol = funded_payers(&net, &alice).await;
    let once = invoice_text(&bob, "once", true).await;
    let first = act(&alice, json!({"action":"pay","text":text(&once)})).await;
    act(&bob, json!({"action":"sync"})).await;
    act(&bob, json!({"action":"accept","text":text(&first)})).await;
    let other = act(&carol, json!({"action":"pay","text":text(&once)})).await;

    let bob = reload(&net, bob);
    let history = act(&bob, json!({"action":"sync"})).await;
    let state = |payment: &Value| {
        history
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == payment["id"])
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(state(&first), "paid");
    assert_eq!(state(&other), "duplicate");
    assert!(refused(&bob, json!({"action":"accept","text":text(&other)})).await);
    assert_eq!(available(&bob), (Msat::sats(10), Msat::ZERO));
}

#[tokio::test]
async fn at_most_eight_one_time_invoices_are_open_at_a_hub() {
    let (net, alice, bob) = parties().await;
    for n in 0..8 {
        invoice_text(&bob, &format!("n{n}"), true).await;
    }
    let ninth = bob
        .receipt_action(
            &json!({"action":"invoice","url":HUB,"amount_msat":10_000,
                "description":"n8","one_time":true})
            .to_string(),
        )
        .await;
    assert!(ninth
        .unwrap_err()
        .to_string()
        .contains("too many open one-time invoices at this hub"),);
    let listed = act(&bob, json!({"action":"invoices"})).await;
    assert_eq!(listed.as_array().unwrap().len(), 8);

    let main = invoice_text(&bob, "main", false).await;
    assert_eq!(invoice_of(text(&main)).order().recipient, bob.address());

    let first = listed[7].clone();
    let sent = act(&alice, json!({"action":"pay","text":text(&first)})).await;
    let bob = reload(&net, bob);
    act(&bob, json!({"action":"sync"})).await;
    act(&bob, json!({"action":"accept","text":text(&sent)})).await;
    let again = invoice_text(&bob, "n8", true).await;
    assert_ne!(invoice_of(text(&again)).order().recipient, bob.address());
}

#[tokio::test]
async fn every_answer_that_shows_an_expiry_says_the_height_it_is_read_at() {
    let (net, alice, bob) = parties().await;
    let known = net.view(HUB).height();
    net.mine(HUB, 3, None);
    let tip = net.view(HUB).height();
    let height = |answer: &Value| answer["height"].as_u64().expect("a height") as u32;

    let hubs = act(&alice, json!({"action":"hubs"})).await;
    assert!(height(&hubs[0]) >= known);

    let made = invoice_text(&bob, "tea", false).await;
    assert!(height(&made) >= known && made["expiry"].as_u64().unwrap() > u64::from(height(&made)));

    let shown = act(&alice, json!({"action":"inspect","text":text(&made)})).await;
    assert!(height(&shown) >= known);
    let quote = act(&alice, json!({"action":"preview","text":text(&made)})).await;
    assert!(height(&quote) >= tip);

    let sent = act(&alice, json!({"action":"pay","text":text(&made)})).await;
    let offer = act(&bob, json!({"action":"inspect","text":text(&sent)})).await;
    assert_eq!(offer["kind"], "offer");
    assert!(height(&offer) >= known);

    act(&bob, json!({"action":"sync"})).await;
    act(&bob, json!({"action":"accept","text":text(&sent)})).await;
    let paid = act(&alice, json!({"action":"sync"})).await;
    let proof = paid[0]["receipt"].as_str().expect("a receipt");
    let proved = act(&alice, json!({"action":"inspect","text":proof})).await;
    assert_eq!(proved["kind"], "proof");
    assert!(height(&proved) >= known);
}

async fn offer_of_invoice(alice: &Wallet<Link>, bob: &Wallet<Link>) -> String {
    let made = act(
        bob,
        json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"coffee"}),
    )
    .await;
    let sent = act(alice, json!({"action":"pay","text":text(&made)})).await;
    text(&sent).to_owned()
}

#[tokio::test]
async fn a_sync_accepts_the_payments_of_her_invoices_only_when_asked_to() {
    let (net, alice, bob) = parties().await;
    let paid = offer_of_invoice(&alice, &bob).await;

    let plain = act(&bob, json!({"action":"sync"})).await;
    assert_eq!(plain[0]["state"], json!("pending"));
    let explicit = act(&bob, json!({"action":"sync","accept":false})).await;
    assert_eq!(explicit[0]["state"], json!("pending"));
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));

    let accepted = act(&bob, json!({"action":"sync","accept":true})).await;
    assert_eq!(text(&accepted[0]), paid);
    assert_eq!(accepted[0]["state"], json!("paid"));
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    assert!(settled(&net, accepted[0]["id"].as_str().unwrap()));
    let again = act(&bob, json!({"action":"sync","accept":true})).await;
    assert_eq!(again[0]["state"], json!("paid"));
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
}

#[tokio::test]
async fn a_sync_never_accepts_a_signature_request_and_leaves_what_cannot_be_accepted() {
    let (net, alice, bob) = parties().await;
    let sent = act(
        &alice,
        json!({"action":"send","url":HUB,"code":code(&bob),
            "amount_msat":10_000,"description":"parcel"}),
    )
    .await;
    let listed = act(&bob, json!({"action":"sync","accept":true})).await;
    assert_eq!(text(&listed[0]), text(&sent));
    assert_eq!(listed[0]["state"], json!("pending"));
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));

    let unprotected = Wallet::open(&bob.dir.path().join("w.sqlite"), Link(net.clone())).unwrap();
    unprotected.guard_point_locks(Arc::new(|_| Ok(Protection::Claimable)));
    let listed = act(&unprotected, json!({"action":"sync","accept":true})).await;
    assert_eq!(listed[0]["state"], json!("pending"));
}

#[tokio::test]
async fn an_unknown_payment_says_why_in_a_plain_sentence() {
    let (net, alice, bob) = parties().await;
    let paid = offer_of_invoice(&alice, &bob).await;
    let reopen = |guard: Option<Protection>| {
        let wallet = Wallet::open(&bob.dir.path().join("w.sqlite"), Link(net.clone())).unwrap();
        if let Some(answer) = guard {
            wallet.guard_point_locks(Arc::new(move |_| Ok(answer.clone())));
        }
        wallet
    };
    let review = |wallet: Wallet<Link>| {
        let paid = paid.clone();
        async move { act(&wallet, json!({"action":"inspect","text":paid})).await }
    };

    let tipless = reopen(Some(Protection::Claimable));
    tipless.saw_tip(net.view(HUB).height());
    let waiting = review(tipless).await;
    assert_eq!(waiting["state"], json!("unknown"));
    assert_eq!(
        waiting["protection"],
        json!("Waiting for your wallet to check the chain.")
    );

    let unclaimable = reopen(Some(Protection::Unclaimable("no contract".into())));
    let no = review(unclaimable).await;
    assert_eq!(no["state"], json!("unknown"));
    assert_eq!(
        no["protection"],
        json!("Your contracts can't protect this payment.")
    );

    let unreadable = reopen(None);
    unreadable.guard_point_locks(Arc::new(|_| Err("store locked".into())));
    let unknown = review(unreadable).await;
    assert_eq!(
        (&unknown["state"], &unknown["protection"]),
        (
            &json!("unknown"),
            &json!("Couldn't check this payment. Try again.")
        )
    );

    let told = reopen(Some(Protection::Claimable));
    told.saw_tip(net.view(HUB).height());
    let view = net.view(HUB);
    told.see_checkpoints(Arc::new(move |height| {
        let checkpoint = view.checkpoint(height);
        Box::pin(async move { Ok(checkpoint) })
    }));
    let pending = review(told).await;
    assert_eq!(pending["state"], json!("pending"));
}

#[tokio::test]
async fn a_receipt_expires_in_a_day_by_default_unless_the_hub_or_she_says_otherwise() {
    let (net, alice, bob) = parties().await;
    let day = ChainProfile::Core30DefaultRegtest.blocks_a_day();
    let wide = licash_hub::Timing {
        window: 1_000,
        ..TIMING
    };
    net.retime(HUB, wide);
    net.open_signature_locks(HUB);
    let height = net.view(HUB).height();

    let kept = invoice(&bob, 10, None).await;
    assert_eq!(kept.order().expiry, height + day);
    let asked = invoice(&bob, 10, Some(height + 500)).await;
    assert_eq!(asked.order().expiry, height + 500);

    let sent = act(
        &alice,
        json!({"action":"send","url":HUB,"code":code(&bob),
            "amount_msat":10_000,"description":"parcel"}),
    )
    .await;
    assert_eq!(sent["expiry"], json!(height + day));

    net.retime(HUB, TIMING);
    net.open_signature_locks(HUB);
    let latest = net.view(HUB).height() + TIMING.window - TIMING.reaction - TIMING.min_depth;
    let capped = invoice(&bob, 10, None).await;
    assert_eq!(capped.order().expiry, latest);
}

#[tokio::test]
async fn an_invoice_or_a_preview_takes_an_absolute_expiry_within_what_the_hub_admits() {
    let (net, alice, bob) = parties().await;
    let height = net.view(HUB).height();
    let latest = height + TIMING.window - TIMING.reaction - TIMING.min_depth;
    let invoice_for = |expiry: Option<u32>| {
        let mut request = json!({"action":"invoice","url":HUB,"amount_msat":10_000,
            "description":"parcel"});
        if let Some(expiry) = expiry {
            request["expiry"] = json!(expiry);
        }
        request
    };

    assert_eq!(act(&bob, invoice_for(None)).await["expiry"], latest);
    for edge in [height + 1, height + 7, latest] {
        let made = act(&bob, invoice_for(Some(edge))).await;
        assert_eq!(made["expiry"], edge);
        assert_eq!(invoice_of(text(&made)).order().expiry, edge);
    }
    for outside in [0, height, latest + 1, u32::MAX] {
        assert!(refused(&bob, invoice_for(Some(outside))).await);
    }

    let preview = |expiry: Option<u32>| {
        let mut request = json!({"action":"preview","url":HUB,"code":code(&bob),
            "amount_msat":10_000,"description":"parcel"});
        if let Some(expiry) = expiry {
            request["expiry"] = json!(expiry);
        }
        request
    };
    assert_eq!(act(&alice, preview(None)).await["expiry"], latest);
    for edge in [height + 1, height + 7, latest] {
        assert_eq!(act(&alice, preview(Some(edge))).await["expiry"], edge);
    }
    for outside in [0, height, latest + 1, u32::MAX] {
        assert!(refused(&alice, preview(Some(outside))).await);
    }
    let horizon = height + 10;
    let last = horizon - TIMING.min_depth;
    alice.guard_locks(Arc::new(move |_, _| Ok(Some(horizon))));
    bob.guard_locks(Arc::new(move |_, _| Ok(Some(horizon))));
    assert_eq!(act(&alice, preview(None)).await["expiry"], last);
    assert_eq!(act(&bob, invoice_for(None)).await["expiry"], last);
    assert!(refused(&alice, preview(Some(last + 1))).await);
    assert!(refused(&bob, invoice_for(Some(last + 1))).await);
    assert!(alice.locks().unwrap().is_empty());
}

#[tokio::test]
async fn a_given_invoice_keeps_its_expiry_and_a_send_locks_to_the_reviewed_one() {
    let (net, alice, bob) = parties().await;
    let height = net.view(HUB).height();
    let made = act(
        &bob,
        json!({"action":"invoice","url":HUB,"amount_msat":10_000,
            "description":"parcel","expiry":height + 9}),
    )
    .await;
    let given = text(&made).to_owned();
    assert!(
        refused(
            &alice,
            json!({"action":"preview","text":given,"expiry":height + 5})
        )
        .await
    );
    let quote = act(&alice, json!({"action":"preview","text":given})).await;
    assert_eq!(quote["expiry"], height + 9);
    let pay = |expiry: u32| {
        json!({"action":"pay","text":given,"max_fee_msat":quote["fee_msat"],
            "max_locked_msat":quote["locked_msat"],"expiry":expiry})
    };
    assert!(refused(&alice, pay(height + 5)).await);
    assert!(alice.locks().unwrap().is_empty());

    let quote = act(
        &alice,
        json!({"action":"preview","url":HUB,"code":code(&bob),
            "amount_msat":10_000,"description":"parcel","expiry":height + 5}),
    )
    .await;
    assert_eq!(quote["expiry"], height + 5);
    let send = |expiry: Option<u32>| {
        let mut request = json!({"action":"send","url":HUB,"code":code(&bob),
            "amount_msat":10_000,"description":"parcel",
            "max_fee_msat":quote["fee_msat"],"max_locked_msat":quote["locked_msat"]});
        if let Some(expiry) = expiry {
            request["expiry"] = json!(expiry);
        }
        request
    };
    assert!(refused(&alice, send(None)).await);
    assert!(refused(&alice, send(Some(0))).await);
    assert!(refused(&alice, send(Some(u32::MAX))).await);
    assert!(alice.locks().unwrap().is_empty());
    let sent = act(&alice, send(Some(height + 5))).await;
    assert_eq!(sent["expiry"], height + 5);
    let locks = alice.locks().unwrap();
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].expiry, height + 5);
}

mod independent_signer {
    use super::*;
    use k256::Scalar;
    use licash::crypto::{schnorr_sign, x_only_pub};

    const PRICE: Msat = Msat::sats(10);

    #[tokio::test]
    async fn any_two_can_approve_only_the_pay_branch_of_a_two_of_three_lock() {
        use frost_secp256k1_tr as frost;
        use licash::crypto::Signature;
        use rand_core::OsRng;
        use std::collections::BTreeMap;

        let (_, alice, bob) = parties().await;
        let (shares, group) =
            frost::keys::generate_with_dealer(3, 2, frost::keys::IdentifierList::Default, OsRng)
                .unwrap();
        let members: Vec<_> = shares
            .into_values()
            .map(|share| frost::keys::KeyPackage::try_from(share).unwrap())
            .collect();
        let key = group.verifying_key().serialize().unwrap()[1..]
            .try_into()
            .unwrap();
        let lock = alice
            .lock_signature(HUB, &bob.address(), PRICE, key, GOODS, None)
            .await
            .unwrap();
        let (id, terms) = bob.signature_terms(HUB, &lock.id).await.unwrap();
        assert_eq!((*terms.key(), *terms.commitment()), (key, GOODS));
        assert_eq!(bob.incoming(HUB, &lock.id).await.unwrap().amount, PRICE);
        let approve = |pair: &[usize]| -> Result<Signature, frost::Error> {
            let mut secrets = BTreeMap::new();
            let mut commitments = BTreeMap::new();
            for &i in pair {
                let member = &members[i];
                let (nonce, commitment) = frost::round1::commit(member.signing_share(), &mut OsRng);
                secrets.insert(*member.identifier(), (nonce, member));
                commitments.insert(*member.identifier(), commitment);
            }
            let request = frost::SigningPackage::new(commitments, &terms.digest(&id));
            let mut parts = BTreeMap::new();
            for (who, (nonce, member)) in secrets {
                parts.insert(who, frost::round2::sign(&request, &nonce, member)?);
            }
            let sig = frost::aggregate(&request, &parts, &group)?;
            Ok(Signature(sig.serialize()?.try_into().unwrap()))
        };
        assert!(approve(&[2]).is_err());
        for pair in [[0, 2], [1, 2]] {
            assert!(terms.pays(&id, &approve(&pair).unwrap()));
        }
        let without_carol = approve(&[0, 1]).unwrap();
        bob.claim_signature(HUB, &lock.id, PRICE, &without_carol)
            .await
            .unwrap();
        assert_eq!(available(&bob), (PRICE, Msat::ZERO));
        assert!(matches!(
            alice.follow_lock(&lock.id).await.unwrap().state,
            LockState::Paid(_)
        ));
        assert_eq!(
            alice.signature_for_lock(&lock.id).unwrap(),
            Some(without_carol)
        );
        assert!(alice.refund_released(&lock.id, vec![]).await.is_err());
    }

    #[tokio::test]
    async fn carol_approves_a_payment_to_bob_without_signing_as_bob() {
        let (net, alice, bob) = parties().await;
        let carol = party(&net, 3).await;
        let secret = Scalar::from(19u64);
        let key = x_only_pub(&secret);
        let expiry = net.view(HUB).height() + 16;
        let lock = alice
            .lock_signature(HUB, &bob.address(), PRICE, key, GOODS, Some(expiry))
            .await
            .unwrap();
        assert!(lock.signature_lock);
        assert!(matches!(
            carol.incoming(HUB, &lock.id).await,
            Err(Error::PaysNothing)
        ));
        let incoming = bob.incoming(HUB, &lock.id).await.unwrap();
        assert_eq!(
            (incoming.amount, incoming.hash, incoming.expiry),
            (PRICE, GOODS, expiry)
        );
        let (id, terms) = carol.signature_terms(HUB, &lock.id).await.unwrap();
        assert_eq!(
            (*terms.key(), *terms.commitment(), terms.expiry()),
            (key, GOODS, expiry)
        );
        let digest = terms.digest(&id);
        let approval = schnorr_sign(&secret, &digest).unwrap();
        let wrong = schnorr_sign(&Scalar::from(20u64), &digest).unwrap();
        assert!(bob
            .claim_signature(HUB, &lock.id, PRICE, &wrong)
            .await
            .is_err());
        assert!(bob
            .claim_signature(HUB, &lock.id, Msat::sats(9), &approval)
            .await
            .is_err());
        assert!(!settled(&net, &lock.id));
        net.fail(licash_api::ACCEPT, net::Fault::Lost);
        assert!(bob
            .claim_signature(HUB, &lock.id, PRICE, &approval)
            .await
            .is_err());
        let bob = reload(&net, bob);
        assert_eq!(
            bob.claim_signature_revealed(HUB, &lock.id, &approval)
                .await
                .unwrap()
                .amount,
            PRICE
        );
        assert_eq!(available(&bob), (PRICE, Msat::ZERO));
        let alice = reload(&net, alice);
        assert!(alice.locks().unwrap()[0].signature_lock);
        assert!(matches!(
            alice.follow_lock(&lock.id).await.unwrap().state,
            LockState::Paid(_)
        ));
        assert_eq!(alice.signature_for_lock(&lock.id).unwrap(), Some(approval));
        assert_eq!(alice.signed_receipt(&lock.id).unwrap(), None);
        assert!(bob.release_incoming(HUB, &lock.id).await.is_err());
    }

    #[tokio::test]
    async fn a_disclosure_recovers_only_the_approval_of_the_stored_proposal() {
        let (net, alice, bob) = parties().await;
        let secret = Scalar::from(19u64);
        let key = x_only_pub(&secret);
        let mut locks = vec![];
        for _ in 0..2 {
            let lock = alice
                .lock_signature(HUB, &bob.address(), PRICE, key, GOODS, None)
                .await
                .unwrap();
            let (id, terms) = bob.signature_terms(HUB, &lock.id).await.unwrap();
            let signature = schnorr_sign(&secret, &terms.digest(&id)).unwrap();
            locks.push((lock, id, signature));
        }
        let alice = reload(&net, alice);
        let (lock, id, signature) = &locks[0];
        let mut disclosure = vec![0; 32];
        disclosure.extend(locks[1].2 .0);
        alice.recover_receipt(id, &disclosure).unwrap();
        assert_eq!(alice.signature_for_lock(&lock.id).unwrap(), None);
        disclosure.extend(signature.0);
        alice.recover_receipt(id, &disclosure).unwrap();
        let alice = reload(&net, alice);
        assert_eq!(
            alice.signature_for_lock(&lock.id).unwrap(),
            Some(*signature)
        );
        assert_eq!(alice.signed_receipt(&lock.id).unwrap(), None);
    }

    #[tokio::test]
    async fn bob_and_alice_release_payment_and_change_for_an_early_refund_without_carol() {
        let net = Net::new();
        net.start_per_note(HUB, FEE, 1_000);
        net.open_signature_locks(HUB);
        let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
        alice.receive(&net.pay(HUB, &alice.address(), 17)).unwrap();
        let key = x_only_pub(&Scalar::from(19u64));
        let lock = alice
            .lock_signature(HUB, &bob.address(), PRICE, key, GOODS, None)
            .await
            .unwrap();
        assert_eq!(available(&alice), (Msat::ZERO, Msat::sats(17)));
        assert!(alice.refund_released(&lock.id, vec![]).await.is_err());
        let release = bob.release_incoming(HUB, &lock.id).await.unwrap();
        assert_eq!(release.positions().count(), 1);
        let refunded = alice
            .refund_released(&lock.id, vec![release])
            .await
            .unwrap();
        assert!(net.view(HUB).height() < lock.expiry);
        assert_eq!(refunded.state, LockState::Refunded);
        assert_eq!(available(&alice), (Msat::sats(14), Msat::ZERO));
        assert_eq!(hub_state(&net, &lock.id).acceptance, None);
    }

    #[tokio::test]
    async fn an_unsigned_lock_refunds_at_depth_and_invalid_terms_cost_nothing() {
        let (net, alice, bob) = parties().await;
        let key = x_only_pub(&Scalar::from(19u64));
        let height = net.view(HUB).height();
        let expiry = height + 8;
        for (k, e) in [
            ([0xff; 32], expiry),
            (key, height),
            (key, height + TIMING.window),
        ] {
            assert!(alice
                .lock_signature(HUB, &bob.address(), PRICE, k, GOODS, Some(e))
                .await
                .is_err());
        }
        assert_eq!(available(&alice), (Msat::sats(64), Msat::ZERO));
        let lock = alice
            .lock_signature(HUB, &bob.address(), PRICE, key, GOODS, Some(expiry))
            .await
            .unwrap();
        let (id, terms) = bob.signature_terms(HUB, &lock.id).await.unwrap();
        let approval = schnorr_sign(&Scalar::from(19u64), &terms.digest(&id)).unwrap();
        let result = bob.claim_signature(HUB, &lock.id, PRICE, &approval).await;
        assert!(matches!(result, Err(Error::Invalid(reason)) if reason.contains("too late")));
        assert!(bob
            .claim_signature_revealed(HUB, &lock.id, &approval)
            .await
            .is_err());
        assert_eq!(hub_state(&net, &lock.id).acceptance, None);
        net.mine(HUB, 8, None);
        assert_eq!(
            alice.follow_lock(&lock.id).await.unwrap().state,
            LockState::Locked
        );
        net.mine(HUB, TIMING.min_depth, None);
        assert_eq!(
            alice.follow_lock(&lock.id).await.unwrap().state,
            LockState::Refunded
        );
        assert_eq!(alice.signature_for_lock(&lock.id).unwrap(), None);
    }
}

mod compact {
    use super::*;
    use bitcoin::bech32::{self, primitives::iter::Fe32IterExt, Bech32m, Fe32, Hrp};

    const RECEIPT: &str = "licash:tlicashreceipt1";
    const PROOF: &str = "licash:tlicashproof1";
    const CHARSET: &str = "qpzry9x8gf2tvdw0s3jn54khce6mua7l";

    async fn app(wallet: &Wallet<Link>, request: Value) -> Value {
        let answer = wallet.receipt_app_action(&request.to_string()).await;
        serde_json::from_str(&answer.unwrap()).unwrap()
    }

    fn is_compact(code: &str, prefix: &str) -> bool {
        code.starts_with(prefix)
            && code == code.to_ascii_lowercase()
            && code[7..].chars().all(|c| c.is_ascii_alphanumeric())
    }

    fn rebuilt(code: &str, hrp: Option<&str>, edit: impl FnOnce(&mut Vec<u8>)) -> String {
        let (was, mut bytes) = bech32::decode(code.strip_prefix("licash:").unwrap()).unwrap();
        edit(&mut bytes);
        let hrp = hrp.map_or(was, |hrp| Hrp::parse(hrp).unwrap());
        format!("licash:{}", bech32::encode::<Bech32m>(hrp, &bytes).unwrap())
    }

    fn with_zero_digit(code: &str) -> String {
        let body = code.strip_prefix("licash:").unwrap();
        let (hrp, _) = bech32::decode(body).unwrap();
        let at = body.rfind('1').unwrap();
        let mut digits: Vec<Fe32> = body[at + 1..body.len() - 6]
            .chars()
            .map(|c| Fe32::try_from(CHARSET.find(c).unwrap() as u8).unwrap())
            .collect();
        digits.push(Fe32::try_from(0u8).unwrap());
        let text: String = digits
            .into_iter()
            .with_checksum::<Bech32m>(&hrp)
            .chars()
            .collect();
        format!("licash:{text}")
    }

    fn flip_case(code: &str) -> String {
        let at = code.rfind('1').unwrap() + 3;
        let (head, tail) = code.split_at(at);
        let letter = tail.find(|c: char| c.is_ascii_lowercase()).unwrap();
        let mut tail = tail.to_owned();
        tail[letter..=letter].make_ascii_uppercase();
        format!("{head}{tail}")
    }

    fn typo(code: &str) -> String {
        let at = code.len() - 10;
        let swapped = if &code[at..=at] == "q" { "p" } else { "q" };
        format!("{}{swapped}{}", &code[..at], &code[at + 1..])
    }

    /// An invoice of Bob's paid by Alice and accepted: its offer and the
    /// proof Alice holds, both compact.
    async fn settled(net: &Arc<Net>, alice: &Party, bob: Party) -> (String, String, Party) {
        let made = app(
            &bob,
            json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"café"}),
        )
        .await;
        let offer = text(&made).to_owned();
        let bob = reload(net, bob);
        let sent = app(alice, json!({"action":"pay","text":offer})).await;
        let bob = reload(net, bob);
        app(&bob, json!({"action":"list"})).await;
        app(&bob, json!({"action":"accept","text":text(&sent)})).await;
        let mine = app(alice, json!({"action":"list"})).await;
        let proof = mine[0]["receipt"].as_str().expect("a proof").to_owned();
        (offer, proof, bob)
    }

    #[tokio::test]
    async fn an_invoice_is_paid_and_proved_with_compact_codes_and_kept_as_legacy_texts() {
        let (net, alice, bob) = parties().await;
        let made = act(
            &bob,
            json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"coffee"}),
        )
        .await;
        let legacy = text(&made).to_owned();
        assert!(legacy.starts_with("licash-receipt:"));
        let rows = app(&bob, json!({"action":"invoices"})).await;
        let offer = text(&rows[0]).to_owned();
        assert!(is_compact(&offer, RECEIPT), "{offer}");
        assert_eq!(
            act(&bob, json!({"action":"invoices"})).await[0]["text"],
            json!(legacy)
        );

        let by_legacy = act(&alice, json!({"action":"inspect","text":legacy})).await;
        assert_eq!(
            act(&alice, json!({"action":"inspect","text":offer})).await,
            by_legacy
        );
        let bob = reload(&net, bob);
        let sent = app(&alice, json!({"action":"pay","text":offer})).await;
        assert_eq!(sent["delivered"], json!(true));
        let paid = text(&sent).to_owned();
        assert!(is_compact(&paid, RECEIPT), "{paid}");
        let old = act(&alice, json!({"action":"list"})).await;
        let paid_legacy = text(&old[0]).to_owned();
        assert!(paid_legacy.starts_with("licash-receipt:"));
        assert_eq!(
            app(&alice, json!({"action":"list"})).await[0]["text"],
            json!(paid)
        );

        let bob = reload(&net, bob);
        let incoming = app(&bob, json!({"action":"list"})).await;
        assert_eq!(text(&incoming[0]), paid);
        let accepted = app(&bob, json!({"action":"accept","text":paid})).await;
        assert_eq!(accepted["id"], sent["id"]);
        assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
        let kept = act(&reload(&net, bob), json!({"action":"list"})).await;
        assert_eq!(text(&kept[0]), paid_legacy);

        let proof = app(&alice, json!({"action":"list"})).await[0]["receipt"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(is_compact(&proof, PROOF), "{proof}");
        let old = act(&alice, json!({"action":"list"})).await[0]["receipt"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(old.starts_with("licash-proof:"));
        let verified = licash_wallet::verify_receipt_proof(&proof).unwrap();
        assert_eq!(verified, licash_wallet::verify_receipt_proof(&old).unwrap());
        assert_eq!(verified["attribution"], "invoice");
        assert_eq!(verified["description"], "coffee");
        assert_eq!(verified["amount_msat"], 10_000);
        let inspected = act(&alice, json!({"action":"inspect","text":proof})).await;
        assert_eq!(inspected["id"], verified["id"]);
        assert_eq!(
            act(&alice, json!({"action":"inspect","text":old})).await,
            inspected
        );
    }

    #[tokio::test]
    async fn a_signature_request_is_accepted_and_proved_with_compact_codes() {
        let (net, alice, bob) = parties().await;
        let sent = app(
            &alice,
            json!({"action":"send","url":HUB,"code":code(&bob),"amount_msat":10_000,
                "description":"parcel"}),
        )
        .await;
        let offer = text(&sent).to_owned();
        assert!(is_compact(&offer, RECEIPT), "{offer}");
        let bob = reload(&net, bob);
        let shown = act(&bob, json!({"action":"inspect","text":offer})).await;
        assert_eq!(
            (&shown["kind"], &shown["state"], &shown["id"]),
            (&json!("offer"), &json!("pending"), &sent["id"])
        );
        let incoming = app(&bob, json!({"action":"list"})).await;
        assert_eq!(text(&incoming[0]), offer);
        act(&bob, json!({"action":"accept","text":offer})).await;
        assert!(refused(&bob, json!({"action":"accept","text":offer})).await);
        let kept = act(&bob, json!({"action":"list"})).await;
        assert!(text(&kept[0]).starts_with("licash-receipt:"));

        let proof = app(&alice, json!({"action":"list"})).await[0]["receipt"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(is_compact(&proof, PROOF), "{proof}");
        let verified = licash_wallet::verify_receipt_proof(&proof).unwrap();
        assert_eq!(verified["attribution"], "offer");
        assert_eq!(verified["id"], sent["id"]);
        assert_eq!(verified["description"], "parcel");
        let old = act(&alice, json!({"action":"list"})).await[0]["receipt"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(verified, licash_wallet::verify_receipt_proof(&old).unwrap());

        let wrong = rebuilt(&proof, None, |bytes| *bytes.last_mut().unwrap() ^= 1);
        assert!(licash_wallet::verify_receipt_proof(&wrong).is_err());
        assert!(licash_wallet::verify_receipt_proof(&offer).is_err());
    }

    #[tokio::test]
    async fn a_code_is_read_in_one_case_with_or_without_its_scheme_and_nothing_else() {
        let (net, alice, bob) = parties().await;
        let (offer, proof, _bob) = settled(&net, &alice, bob).await;
        let fresh = party(&net, 3).await;
        protect(&fresh, &net);
        let made = app(
            &fresh,
            json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":"tea"}),
        )
        .await;
        let open = text(&made).to_owned();
        let reads = |code: String| {
            let alice = &alice;
            async move { !refused(alice, json!({"action":"inspect","text":code})).await }
        };
        let body = open.strip_prefix("licash:").unwrap();
        for ok in [
            open.clone(),
            body.to_owned(),
            open.to_ascii_uppercase(),
            body.to_ascii_uppercase(),
            format!("LICASH:{}", body.to_ascii_uppercase()),
            format!("  {open}\n"),
        ] {
            assert!(reads(ok.clone()).await, "{ok}");
        }
        let proof_body = proof.strip_prefix("licash:").unwrap();
        for ok in [
            proof.clone(),
            proof_body.to_owned(),
            proof.to_ascii_uppercase(),
            format!(" {proof}\n"),
        ] {
            licash_wallet::verify_receipt_proof(&ok).expect(&ok);
        }

        let bad_offers = [
            flip_case(&open),
            typo(&open),
            open[..open.len() - 1].to_owned(),
            format!("{open}q"),
            with_zero_digit(&open),
            rebuilt(&open, Some("licashreceipt"), |_| {}),
            rebuilt(&open, Some("tlicashproof"), |_| {}),
            rebuilt(&open, None, |b| b[0] = 0x20 | (b[0] & 0x0f)),
            rebuilt(&open, None, |b| b[0] |= 0x04),
            rebuilt(&open, None, |b| b[0] |= 0x01),
            rebuilt(&open, None, |b| b[0] |= 0x02),
            rebuilt(&open, None, |b| b.push(0)),
            rebuilt(&open, None, |b| {
                b.pop();
            }),
            rebuilt(&open, None, |b| {
                let at = b.len() - 1 - "tea".len();
                b[at] = 200;
            }),
            rebuilt(&open, None, |b| {
                let at = b.len() - 2;
                b[at] = 0xff;
            }),
            rebuilt(&open, None, |b| {
                let at = b.iter().position(|b| *b == b'h').unwrap();
                b[at] = 0xff;
            }),
            format!("licash:licashreceipt1{}", "q".repeat(9000)),
            format!("{open}{}", "q".repeat(3000)),
            "licash:tlicashreceipt1ééééé".to_owned(),
            "licash:".to_owned(),
            String::new(),
        ];
        for bad in bad_offers {
            assert!(!reads(bad.clone()).await, "{bad}");
        }
        assert!(refused(&alice, json!({"action":"pay","text":proof})).await);
        assert!(offer.starts_with(RECEIPT));

        let bad_proofs = [
            flip_case(&proof),
            typo(&proof),
            proof[..proof.len() - 1].to_owned(),
            with_zero_digit(&proof),
            rebuilt(&proof, Some("licashproof"), |_| {}),
            rebuilt(&proof, Some("tlicashreceipt"), |_| {}),
            rebuilt(&proof, None, |b| b.push(0)),
            rebuilt(&proof, None, |b| {
                b.pop();
            }),
            rebuilt(&proof, None, |b| b[40] ^= 1),
            rebuilt(&proof, None, |b| *b.last_mut().unwrap() ^= 1),
            format!("licash:tlicashproof1{}", "q".repeat(9000)),
            offer.clone(),
        ];
        for (n, bad) in bad_proofs.into_iter().enumerate() {
            assert!(
                licash_wallet::verify_receipt_proof(&bad).is_err(),
                "{n} {bad}"
            );
        }
    }

    #[tokio::test]
    async fn the_longest_description_fits_a_compact_code_and_a_longer_one_is_refused() {
        let (net, alice, bob) = parties().await;
        let bob = reload(&net, bob);
        let long = "é".repeat(80);
        let made = app(
            &bob,
            json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":long}),
        )
        .await;
        let offer = text(&made);
        assert!(is_compact(offer, RECEIPT), "{offer}");
        let shown = act(&alice, json!({"action":"inspect","text":offer})).await;
        assert_eq!(shown["description"], json!(long));
        assert!(
            refused(
                &bob,
                json!({"action":"invoice","url":HUB,"amount_msat":10_000,
                    "description":"é".repeat(81)})
            )
            .await
        );
    }
}

/// A payee that read the feed of a hub restored since from a copy older than
/// those notices finds the payments made to it after.
#[tokio::test]
async fn a_payee_finds_a_payment_noticed_after_its_hub_was_restored_from_an_older_copy() {
    let (net, alice, bob) = parties().await;
    let carol = funded_payers(&net, &alice).await;
    let send = json!({"action":"send","url":HUB,"code":code(&bob),"amount_msat":10_000,
        "description":"tea"});
    act(&alice, send.clone()).await;
    assert_eq!(
        act(&bob, json!({"action":"sync"})).await[0]["state"],
        "pending"
    );
    rusqlite::Connection::open(net.ledger(HUB))
        .unwrap()
        .execute_batch("DELETE FROM notices; DELETE FROM sqlite_sequence WHERE name = 'notices';")
        .unwrap();
    net.restart(HUB);
    net.open_signature_locks(HUB);
    let sent = act(&carol, send).await;
    assert_eq!(sent["delivered"], true);
    let found = act(&bob, json!({"action":"sync"})).await;
    assert!(found
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["id"] == sent["id"]));
}

const OTHER: &str = "http://other.test";
const SECURE: &str = "https://hub.test";

/// Bob, who knows the hub of `parties` only at `OTHER`.
async fn known_elsewhere(net: &Arc<Net>) -> Party {
    net.alias(OTHER, HUB);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[9; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(OTHER).await.unwrap();
    protect(&wallet, net);
    Party { dir, wallet }
}

/// The payer names the hub by a URL the payee does not know: the payment is
/// the payee's hub's all the same, by the keyset it is under.
#[tokio::test]
async fn a_receipt_payment_is_found_by_a_payee_who_knows_its_hub_by_another_url() {
    let (net, alice, _) = parties().await;
    let bob = known_elsewhere(&net).await;
    let sent = act(
        &alice,
        json!({"action":"send","url":HUB,"code":code(&bob),"amount_msat":10_000,"description":"tea"}),
    )
    .await;
    assert_eq!(sent["delivered"], true);
    let shown = act(&bob, json!({"action":"inspect","text":text(&sent)})).await;
    assert_eq!(
        (&shown["url"], &shown["state"]),
        (&json!(OTHER), &json!("pending"))
    );
    let list = act(&bob, json!({"action":"sync"})).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(
        (&list[0]["url"], &list[0]["state"]),
        (&json!(OTHER), &json!("pending"))
    );
    act(&bob, json!({"action":"accept","text":text(&sent)})).await;
    assert_eq!(available(&bob).0, Msat::sats(10));
}

/// An invoice issued over HTTP is paid after its wallet moved to HTTPS.
#[tokio::test]
async fn an_invoice_paid_after_its_wallet_moved_to_https_is_accepted() {
    let (net, alice, bob) = parties().await;
    let made = invoice_text(&bob, "tea", false).await;
    net.alias(SECURE, HUB);
    let bob = reload(&net, bob);
    bob.add_hub(HUB).await.unwrap();
    assert_eq!(bob.hubs().unwrap()[0].0, SECURE);
    act(&alice, json!({"action":"pay","text":text(&made)})).await;
    let list = act(&bob, json!({"action":"sync","accept":true})).await;
    assert_eq!(
        (&list[0]["url"], &list[0]["state"]),
        (&json!(SECURE), &json!("paid"))
    );
    assert_eq!(available(&bob).0, Msat::sats(10));
}

/// A URL alike is not the hub's: an offer under no keyset of a hub trusted
/// is refused.
#[tokio::test]
async fn an_offer_of_a_hub_not_trusted_is_refused_whatever_its_url_looks_like() {
    let (_net, alice, bob) = parties().await;
    let text = offer_of_invoice(&alice, &bob).await;
    let stranger = Net::new();
    let near = format!("{HUB}.example");
    stranger.start(&near, FEE);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[9; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(stranger),
    )
    .unwrap();
    wallet.add_hub(&near).await.unwrap();
    let request = json!({"action":"inspect","text":text}).to_string();
    assert!(wallet.receipt_action(&request).await.is_err());
}

/// A payer that writes the lock's id in capitals: the line of the payment
/// has the id of the payment received, whether stored now or by an earlier
/// version, which kept the text as it came.
#[tokio::test]
async fn a_lock_id_in_capitals_is_kept_and_listed_in_lowercase() {
    let (_net, alice, bob) = parties().await;
    let made = invoice_text(&bob, "tea", false).await;
    let sent = act(&alice, json!({"action":"pay","text":text(&made)})).await;
    let id = sent["id"].as_str().unwrap();
    let capitals = text(&sent).replace(id, &id.to_uppercase());
    assert_ne!(capitals, text(&sent));
    let shown = act(&bob, json!({"action":"inspect","text":capitals})).await;
    assert_eq!(shown["id"], id);
    let accepted = act(&bob, json!({"action":"accept","text":capitals})).await;
    assert_eq!(accepted["id"], id);
    assert_eq!(bob.receipts().unwrap()[0].id, id);

    let db = rusqlite::Connection::open(bob.dir.path().join("w.sqlite")).unwrap();
    let stored: String = db
        .query_row("SELECT text FROM receipt_offers", [], |r| r.get(0))
        .unwrap();
    assert!(stored.contains(id) && !stored.contains(&id.to_uppercase()));
    db.execute("UPDATE receipt_offers SET text = ?1", [&capitals])
        .unwrap();
    let list = act(&bob, json!({"action":"list"})).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(
        (list[0]["id"].as_str(), list[0]["text"].as_str()),
        (Some(id), Some(text(&sent)))
    );
}

async fn refused_as_reordering(wallet: &Wallet<Link>, request: Value) -> bool {
    let answer = wallet.receipt_action(&request.to_string()).await;
    matches!(answer, Err(Error::Invalid(why)) if why.contains("reordering"))
}

/// A description signed cannot reorder the text around it, no more than a
/// payment note can: none is made or taken with such a character, while one
/// an earlier version stored is still listed.
#[tokio::test]
async fn a_description_reordering_text_is_refused_but_read_where_stored() {
    use bitcoin::hashes::{sha256, Hash};
    let (_net, alice, bob) = parties().await;
    let trick = "Order \u{202e}0001\u{202c} paid";
    let make = |c: char| json!({"action":"invoice","url":HUB,"amount_msat":10_000,"description":format!("a{c}b")});
    for c in ['\u{061c}', '\u{200e}', '\u{202e}', '\u{2066}'] {
        assert!(refused_as_reordering(&bob, make(c)).await, "{c:?}");
    }
    for action in ["send", "preview"] {
        let request = json!({"action":action,"url":HUB,"code":code(&bob),
            "amount_msat":10_000,"description":trick});
        assert!(refused_as_reordering(&alice, request).await, "{action}");
    }

    let digest = sha256::Hash::hash(trick.as_bytes()).to_byte_array();
    let invoice = bob
        .receipt_invoice(HUB, Msat::sats(10), digest, None)
        .await
        .unwrap();
    let offer = |id: Option<&str>| {
        let body = json!({"url":HUB,"id":id,"data":hex::encode(invoice.to_bytes()),
            "description":trick});
        format!("licash-receipt:{body}")
    };
    for action in ["inspect", "preview", "pay"] {
        let request = json!({"action":action,"text":offer(None)});
        assert!(refused_as_reordering(&alice, request).await, "{action}");
    }
    let lock = alice.pay_receipt_invoice(HUB, &invoice).await.unwrap();
    let request = json!({"action":"accept","text":offer(Some(&lock.id))});
    assert!(refused_as_reordering(&bob, request).await);

    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    db.execute(
        "INSERT INTO receipt_offers (id, text, incoming) VALUES (?1, ?2, 0)",
        rusqlite::params![hex::decode(&lock.id).unwrap(), offer(Some(&lock.id))],
    )
    .unwrap();
    let list = act(&alice, json!({"action":"list"})).await;
    assert_eq!(list[0]["description"], trick);
}
