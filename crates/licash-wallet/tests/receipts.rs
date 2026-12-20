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
