mod net;
use licash_wallet::Msat;

use std::{path::Path, sync::Arc};

use licash::spend::ChainProfile;
use licash_api::{Code, Hex, Payment, SpendFee};
use licash_wallet::{Balance, Checked, Error, HubId, PartTo, State, Uncertified, Wallet};
use net::{Fault, Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const OFFER: &str = licash_api::OFFER;
const RELEASE: &str = licash_api::RELEASE;

struct Party {
    _dir: tempfile::TempDir,
    wallet: Wallet<Link>,
}

impl std::ops::Deref for Party {
    type Target = Wallet<Link>;
    fn deref(&self) -> &Wallet<Link> {
        &self.wallet
    }
}

/// A wallet of the owner of `[seed; 32]` that added the hub at [`HUB`].
async fn party(net: &Arc<Net>, seed: u8) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(&format!("{HUB}/")).await.unwrap();
    Party { _dir: dir, wallet }
}

fn available(wallet: &Wallet<Link>) -> (Msat, Msat) {
    let balance = wallet.balance().unwrap();
    balance.iter().fold((Msat::ZERO, Msat::ZERO), |(a, p), b| {
        (a + b.available, p + b.pending)
    })
}

fn same(a: &Payment, b: &Payment) -> bool {
    serde_json::to_value(a).unwrap() == serde_json::to_value(b).unwrap()
}

/// A network of one hub at [`HUB`] charging `fee`.
fn charging(fee: SpendFee) -> Arc<Net> {
    let net = Net::new();
    net.start(HUB, fee);
    net
}

fn network() -> Arc<Net> {
    let net = Net::new();
    net.start(HUB, FEE);
    net
}

#[tokio::test]
async fn a_payment_pays_its_payee_and_the_hub_its_fee() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    let received = alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    assert_eq!(
        (received.amount, received.hub.as_str()),
        (Msat::sats(100), HUB)
    );
    assert_eq!(
        alice.balance().unwrap(),
        [Balance {
            hub: HUB.into(),
            available: Msat::sats(100),
            pending: Msat::sats(0)
        }]
    );

    let paid = alice
        .send(HUB, &bob.address(), Msat::sats(30))
        .await
        .unwrap();
    let payment = paid.payment;
    assert_eq!(payment.hub, HUB);
    let received = bob.receive(&payment).unwrap();
    assert_eq!(
        (received.id.as_str(), received.amount),
        (paid.id.as_str(), Msat::sats(30))
    );
    assert_eq!(bob.receipts().unwrap(), [received]);
    assert_eq!(available(&alice), (Msat::sats(68), Msat::sats(0)));
    assert_eq!(available(&bob), (Msat::sats(30), Msat::sats(0)));

    let sends = alice.sends().unwrap();
    assert_eq!(sends.len(), 1);
    let sent = &sends[0];
    assert_eq!(sent.id, paid.id);
    assert_eq!(
        (sent.amount, sent.fee, &sent.state),
        (Msat::sats(30), Msat::sats(2), &State::Done)
    );
    assert_eq!(sent.payee, bob.address());
    assert!(same(&alice.payment(&sent.id).unwrap(), &payment));

    // Received once only, and by its payee only.
    assert!(matches!(bob.receive(&payment), Err(Error::AlreadyReceived)));
    let carol = party(&net, 3).await;
    assert!(matches!(carol.receive(&payment), Err(Error::PaysNothing)));
    let mut forged = payment.clone();
    forged.unlock = Hex(vec![7; 32]);
    assert!(matches!(carol.receive(&forged), Err(Error::Invalid(_))));

    // Bob pays on what he received, Alice on her change.
    let back = bob
        .send(HUB, &alice.address(), Msat::sats(28))
        .await
        .unwrap();
    assert_eq!(alice.receive(&back.payment).unwrap().amount, Msat::sats(28));
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));
    let all = alice
        .send(HUB, &bob.address(), Msat::sats(94))
        .await
        .unwrap();
    assert_eq!(bob.receive(&all.payment).unwrap().amount, Msat::sats(94));
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(0)));
    assert_eq!(alice.receipts().unwrap().len(), 2);
}

#[tokio::test]
async fn a_payment_cut_off_at_any_step_finishes_on_resume() {
    for (path, fault) in [
        (OFFER, Fault::Lost),
        (OFFER, Fault::Dropped),
        (RELEASE, Fault::Lost),
        (RELEASE, Fault::Dropped),
    ] {
        let net = network();
        let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
        alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
        net.fail(path, fault);
        let id = match alice.send(HUB, &bob.address(), Msat::sats(10)).await {
            Err(Error::Pending { id, .. }) => id,
            other => panic!("{path} {fault:?}: {other:?}"),
        };
        assert_eq!(
            available(&alice),
            (Msat::sats(0), Msat::sats(64)),
            "{path} {fault:?}"
        );
        let state = if path == OFFER {
            State::Offered
        } else {
            State::Signed
        };
        assert_eq!(alice.sends().unwrap()[0].state, state);

        let resumed = alice.resume().await.unwrap();
        assert_eq!(resumed.paid.len(), 1, "{path} {fault:?}: {resumed:?}");
        assert_eq!(resumed.paid[0].id, id);
        assert_eq!(
            bob.receive(&resumed.paid[0].payment).unwrap().amount,
            Msat::sats(10)
        );
        assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
        assert!(alice.resume().await.unwrap().paid.is_empty());
    }
}

/// As [`a_payment_cut_off_at_any_step_finishes_on_resume`], the hub
/// stopped and started again on its files between the step cut off and
/// her resumption: what it committed before it stopped holds, and the
/// payment is made once.
#[tokio::test]
async fn a_payment_cut_off_at_any_step_finishes_after_the_hub_restarts() {
    for (path, fault) in [
        (OFFER, Fault::Lost),
        (OFFER, Fault::Dropped),
        (RELEASE, Fault::Lost),
        (RELEASE, Fault::Dropped),
    ] {
        let net = network();
        let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
        alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
        net.fail(path, fault);
        let id = match alice.send(HUB, &bob.address(), Msat::sats(10)).await {
            Err(Error::Pending { id, .. }) => id,
            other => panic!("{path} {fault:?}: {other:?}"),
        };
        net.restart(HUB);

        let resumed = alice.resume().await.unwrap();
        assert_eq!(resumed.paid.len(), 1, "{path} {fault:?}: {resumed:?}");
        assert_eq!(resumed.paid[0].id, id);
        assert_eq!(
            bob.receive(&resumed.paid[0].payment).unwrap().amount,
            Msat::sats(10)
        );
        assert_eq!(
            available(&alice),
            (Msat::sats(52), Msat::sats(0)),
            "{path} {fault:?}"
        );
        assert!(alice.resume().await.unwrap().paid.is_empty());
        // Bob's notes spend at the hub restarted, as any.
        let carol = party(&net, 3).await;
        let paid = bob
            .send(HUB, &carol.address(), Msat::sats(4))
            .await
            .unwrap();
        assert_eq!(carol.receive(&paid.payment).unwrap().amount, Msat::sats(4));
    }
}

#[tokio::test]
async fn a_wallet_reopened_resumes_where_it_stopped() {
    let net = network();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.sqlite");
    let bob = party(&net, 2).await;
    {
        let alice = Wallet::create(
            &path,
            &[1; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        alice.add_hub(HUB).await.unwrap();
        alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
        net.fail(RELEASE, Fault::Dropped);
        assert!(matches!(
            alice.send(HUB, &bob.address(), Msat::sats(10)).await,
            Err(Error::Pending { .. })
        ));
    }
    assert!(matches!(
        Wallet::create(
            &path,
            &[1; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone())
        ),
        Err(Error::Setup(_))
    ));
    let alice = Wallet::open(&path, Link(net.clone())).unwrap();
    let owner = licash::address::OwnerKeys::from_seed(&[1; 32]).unwrap();
    assert_eq!(alice.address(), owner.address());
    let resumed = alice.resume().await.unwrap();
    assert_eq!(
        bob.receive(&resumed.paid[0].payment).unwrap().amount,
        Msat::sats(10)
    );
    assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
    assert!(matches!(
        Wallet::open(Path::new("/nonexistent/w.sqlite"), Link(net)),
        Err(Error::Setup(_))
    ));
}

#[tokio::test]
async fn fees_changed_since_the_hub_was_added_are_learned_and_paid_once() {
    let net = network();
    *net.stale.lock().unwrap() = Some(SpendFee {
        base: Msat::sats(0),
    });
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    *net.stale.lock().unwrap() = None;
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();

    let payment = alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap()
        .payment;
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(10));
    assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
    let sends = alice.sends().unwrap();
    assert_eq!(
        (sends[0].fee, &sends[0].state),
        (Msat::sats(2), &State::Done)
    );
    assert!(matches!(&sends[1].state, State::Abandoned(why) if why.contains("Fee")));
    assert_eq!(alice.hubs().unwrap()[0].1.fees.spend, FEE);
}

/// A payment refused by a hub that last said it speaks another protocol
/// than the wallet says both, as the likely cause; it was tried all the
/// same, and a refusal by a hub of the wallet's own says nothing of it.
#[tokio::test]
async fn a_refusal_by_a_hub_of_another_protocol_names_both() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 50)).unwrap();
    let to = bob.address();
    let refused = |protocol: Option<u32>| {
        let db = rusqlite::Connection::open(alice._dir.path().join("w.sqlite")).unwrap();
        let set = match protocol {
            Some(p) => format!("json_set(info, '$.protocol', {p})"),
            None => "json_remove(info, '$.protocol')".into(),
        };
        db.execute_batch(&format!("UPDATE hubs SET info = {set}"))
            .unwrap();
        net.fail(OFFER, Fault::Refused(Code::Invalid));
        alice.send(HUB, &to, Msat::sats(10))
    };
    for (protocol, named) in [
        (Some(licash_api::PROTOCOL + 1), true),
        (Some(licash_api::PROTOCOL), false),
        (None, false),
    ] {
        let said = match refused(protocol).await {
            Err(e @ Error::Refused { .. }) => e.to_string(),
            other => panic!("{other:?}"),
        };
        let both = format!(
            "(the hub last said it speaks Licash protocol {}, this wallet {})",
            licash_api::PROTOCOL + 1,
            licash_api::PROTOCOL
        );
        assert_eq!(said.contains(&both), named, "{said}");
    }
}

#[tokio::test]
async fn a_send_refused_as_spent_is_given_up_and_drops_the_spent_notes() {
    // Two copies of one wallet, as after restoring an old backup: what one
    // spends, the other learns from the hub. Each copy holds 64 they share
    // and the copy 32 of its own.
    let net = network();
    let bob = party(&net, 2).await;
    for signed in [false, true] {
        let seed = if signed { 4 } else { 1 };
        let (alice, copy) = (party(&net, seed).await, party(&net, seed).await);
        let funds = net.pay(HUB, &alice.address(), 64);
        alice.receive(&funds).unwrap();
        copy.receive(&funds).unwrap();
        copy.receive(&net.pay(HUB, &copy.address(), 32)).unwrap();

        if signed {
            // The hub spent an input otherwise, so it never releases this.
            net.fail(RELEASE, Fault::Lost);
            let Err(Error::Pending { id, .. }) =
                copy.send(HUB, &bob.address(), Msat::sats(10)).await
            else {
                panic!("not pending");
            };
            assert!(matches!(copy.abandon(&id), Err(Error::Invalid(_))));
            alice
                .send(HUB, &bob.address(), Msat::sats(10))
                .await
                .unwrap();
            let resumed = copy.resume().await.unwrap();
            assert_eq!((resumed.paid.len(), resumed.pending.len()), (0, 0));
            assert!(resumed.abandoned[0].1.contains("Spent"), "{resumed:?}");
            assert!(matches!(copy.payment(&id), Err(Error::Abandoned { .. })));
        } else {
            alice
                .send(HUB, &bob.address(), Msat::sats(10))
                .await
                .unwrap();
            let refused = copy.send(HUB, &bob.address(), Msat::sats(10)).await;
            assert!(
                matches!(&refused, Err(Error::Refused { problem, .. }) if problem.code == Code::Spent),
                "{refused:?}"
            );
        }
        assert!(matches!(
            copy.sends().unwrap()[0].state,
            State::Abandoned(_)
        ));
        // The shared note is dropped, not chosen again.
        assert_eq!(available(&copy), (Msat::sats(32), Msat::sats(0)));
        let paid = copy
            .send(HUB, &bob.address(), Msat::sats(10))
            .await
            .unwrap();
        assert_eq!(bob.receive(&paid.payment).unwrap().amount, Msat::sats(10));
        assert_eq!(available(&copy), (Msat::sats(20), Msat::sats(0)));
        assert_eq!(copy.check().await.unwrap(), Checked::default());
    }
}

#[tokio::test]
async fn a_restored_copy_drops_the_notes_spent_since() {
    let net = network();
    let (alice, copy, bob) = (
        party(&net, 1).await,
        party(&net, 1).await,
        party(&net, 2).await,
    );
    let funds = net.pay(HUB, &alice.address(), 100);
    alice.receive(&funds).unwrap();
    copy.receive(&funds).unwrap();
    alice
        .send(HUB, &bob.address(), Msat::sats(60))
        .await
        .unwrap();
    assert_eq!(available(&copy), (Msat::sats(100), Msat::sats(0)));
    // The hub proves the spend of the 100 note, and the change it paid
    // Alice comes back with it (the 60 paid to Bob no scan key of the copy
    // opens): the copy is what Alice is.
    let checked = copy.check().await.unwrap();
    assert_eq!(
        checked,
        Checked {
            dropped: Msat::sats(100),
            recovered: Msat::sats(38)
        }
    );
    assert_eq!(available(&copy), (Msat::sats(38), Msat::sats(0)));
    assert_eq!(copy.check().await.unwrap(), Checked::default());
    assert_eq!(alice.check().await.unwrap(), Checked::default());
    assert_eq!(available(&alice), (Msat::sats(38), Msat::sats(0)));
}

#[tokio::test]
async fn a_hub_that_shows_no_proof_of_a_spend_drops_nothing() {
    let net = network();
    let (alice, copy, bob) = (
        party(&net, 1).await,
        party(&net, 1).await,
        party(&net, 2).await,
    );
    let funds = net.pay(HUB, &alice.address(), 100);
    alice.receive(&funds).unwrap();
    copy.receive(&funds).unwrap();
    alice
        .send(HUB, &bob.address(), Msat::sats(60))
        .await
        .unwrap();
    // The hub knows the spend, and says nothing of it: the copy takes no
    // one's word, and keeps the notes it was asked to drop.
    net.fail(licash_api::INQUIRE, Fault::Hushed);
    assert_eq!(copy.check().await.unwrap(), Checked::default());
    assert_eq!(available(&copy), (Msat::sats(100), Msat::sats(0)));
    // Shown the spend, it drops what it proves.
    assert_eq!(copy.check().await.unwrap().dropped, Msat::sats(100));
}

/// An offer whose issuance evidence is cut short, or whose proof that the
/// hub sealed an output is false, is never signed: the send
/// stays offered, its notes held and none spent, and resumed against the
/// hub's true offer it finishes as one never tampered with.
#[tokio::test]
async fn an_offer_with_missing_or_false_issuance_evidence_is_never_signed() {
    // Each refused for its own reason: undecodable, or a proof that fails.
    let changes: [Option<(net::Tamper, &str)>; 3] = [
        None,
        Some((net::evidence_missing, "exceeds its bytes")),
        Some((net::evidence_false, "its offer")),
    ];
    for change in changes {
        let net = network();
        let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
        alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
        let Some((change, why)) = change else {
            let paid = alice
                .send(HUB, &bob.address(), Msat::sats(10))
                .await
                .unwrap();
            assert_eq!(bob.receive(&paid.payment).unwrap().amount, Msat::sats(10));
            assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
            continue;
        };
        net.fail(OFFER, Fault::Tampered(change));
        let sent = alice.send(HUB, &bob.address(), Msat::sats(10)).await;
        let Err(Error::Pending { id, reason }) = sent else {
            panic!("signed for a tampered offer: {sent:?}");
        };
        assert!(reason.contains(why), "{reason}");
        assert_eq!(alice.sends().unwrap()[0].state, State::Offered);
        assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(64)));
        assert!(matches!(alice.payment(&id), Err(Error::Pending { .. })));
        let resumed = alice.resume().await.unwrap();
        assert_eq!(resumed.paid[0].id, id);
        assert_eq!(
            bob.receive(&resumed.paid[0].payment).unwrap().amount,
            Msat::sats(10)
        );
        assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
    }
}

/// A payment whose unlock or signed release is cut short, or whose unlock
/// is not its grant's, is received as nothing: no receipt and no note,
/// and the payment as made is received in full after.
#[tokio::test]
async fn a_payment_with_missing_or_false_evidence_is_received_as_nothing() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    let payment = alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap()
        .payment;
    let mut unlock_cut = payment.clone();
    unlock_cut.unlock.0.pop();
    let mut unlock_false = payment.clone();
    unlock_false.unlock.0[31] ^= 1;
    let mut signed_cut = payment.clone();
    signed_cut.signed.0.pop();
    for changed in [unlock_cut, unlock_false, signed_cut] {
        assert!(
            matches!(bob.receive(&changed), Err(Error::Invalid(_))),
            "{changed:?}"
        );
        assert_eq!(bob.receipts().unwrap(), []);
        assert_eq!(bob.notes().unwrap(), []);
    }
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(10));
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
}

#[tokio::test]
async fn a_signed_send_refused_otherwise_stays_pending_and_finishes() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(RELEASE, Fault::Refused(Code::Invalid));
    let Err(Error::Pending { id, reason }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    assert!(reason.contains("Invalid"), "{reason}");
    assert_eq!(alice.sends().unwrap()[0].state, State::Signed);
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(64)));
    assert!(matches!(alice.payment(&id), Err(Error::Pending { .. })));
    let resumed = alice.resume().await.unwrap();
    assert_eq!(resumed.paid[0].id, id);
    assert_eq!(
        bob.receive(&resumed.paid[0].payment).unwrap().amount,
        Msat::sats(10)
    );
    assert!(same(&alice.payment(&id).unwrap(), &resumed.paid[0].payment));
}

/// A hub that forgot a signed send's offer (it deletes those left
/// unreleased long) is offered it again and released it under the new
/// offer, once per attempt: forgotten twice, the send stays pending and
/// finishes later.
#[tokio::test]
async fn a_signed_send_whose_offer_its_hub_forgot_is_offered_again() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(RELEASE, Fault::Refused(Code::UnknownOffer));
    let paid = alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap();
    assert_eq!(bob.receive(&paid.payment).unwrap().amount, Msat::sats(10));
    net.fail(RELEASE, Fault::Refused(Code::UnknownOffer));
    net.fail(RELEASE, Fault::Refused(Code::UnknownOffer));
    let Err(Error::Pending { id, reason }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    assert!(reason.contains("UnknownOffer"), "{reason}");
    let sends = alice.sends().unwrap();
    let send = sends.iter().find(|s| s.id == id).unwrap();
    assert_eq!(send.state, State::Signed);
    let resumed = alice.resume().await.unwrap();
    assert_eq!(resumed.paid[0].id, id);
    assert_eq!(
        bob.receive(&resumed.paid[0].payment).unwrap().amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn an_unsigned_send_refused_is_given_up() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(OFFER, Fault::Refused(Code::Invalid));
    let refused = alice.send(HUB, &bob.address(), Msat::sats(10)).await;
    assert!(
        matches!(&refused, Err(Error::Refused { problem, .. }) if problem.code == Code::Invalid),
        "{refused:?}"
    );
    assert_eq!(available(&alice), (Msat::sats(64), Msat::sats(0)));
    let id = alice.sends().unwrap()[0].id.clone();
    assert!(matches!(alice.payment(&id), Err(Error::Abandoned { .. })));
    let resumed = alice.resume().await.unwrap();
    assert!(resumed.paid.is_empty() && resumed.abandoned.is_empty());
    assert!(matches!(
        alice.payment(&"00".repeat(32)),
        Err(Error::UnknownPayment(_))
    ));
}

#[tokio::test]
async fn an_owner_gives_up_an_unsigned_send_only() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(OFFER, Fault::Lost);
    let Err(Error::Pending { id, .. }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    alice.abandon(&id).unwrap();
    assert_eq!(available(&alice), (Msat::sats(64), Msat::sats(0)));
    assert!(alice.abandon(&id).is_err());
    assert!(alice.resume().await.unwrap().paid.is_empty());
    assert!(matches!(alice.payment(&id), Err(Error::Abandoned { .. })));
    alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_payment_naming_a_hub_added_under_a_keyset_it_never_showed_is_foreign() {
    const OTHER: &str = "http://other.test";
    let net = network();
    net.start(OTHER, FEE);
    let bob = party(&net, 2).await;
    let mut payment = net.pay(OTHER, &bob.address(), 8);
    payment.hub = format!("{HUB}/");
    assert!(matches!(bob.receive(&payment), Err(Error::ForeignKeyset(hub)) if hub == payment.hub));
    assert!(matches!(
        bob.receive_once(&payment),
        Err(Error::ForeignKeyset(_))
    ));
    // Not trusting it, the hub the payer names is still to add.
    payment.hub = "http://elsewhere.test".into();
    assert!(matches!(bob.receive(&payment), Err(Error::UnknownHub(_))));
    payment.hub = OTHER.into();
    assert!(matches!(bob.receive(&payment), Err(Error::UnknownHub(_))));
    bob.add_hub(OTHER).await.unwrap();
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(8));
}

#[tokio::test]
async fn only_hubs_added_are_trusted() {
    const OTHER: &str = "http://other.test";
    let net = network();
    net.start(OTHER, FEE);
    let bob = party(&net, 2).await;
    let payment = net.pay(OTHER, &bob.address(), 8);
    assert!(matches!(bob.receive(&payment), Err(Error::UnknownHub(hub)) if hub == OTHER));
    bob.add_hub(OTHER).await.unwrap();
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(8));
    assert_eq!(bob.hubs().unwrap().len(), 2);

    // Another URL claiming a hub's keysets is not that hub.
    net.alias("http://mirror.test", HUB);
    assert!(matches!(
        bob.add_hub("http://mirror.test").await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(bob.hubs().unwrap().len(), 2);
    assert!(matches!(
        bob.send("http://mirror.test", &bob.address(), Msat::sats(1))
            .await,
        Err(Error::UnknownHub(_))
    ));
    assert!(matches!(
        bob.add_hub("ftp://hub.test").await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        bob.add_hub("http://down.test").await,
        Err(Error::Unavailable { .. })
    ));
}

#[tokio::test]
async fn a_hub_url_with_a_query_fragment_or_user_is_refused_unasked() {
    const PREFIXED: &str = "http://prefix.test/hub";
    let net = network();
    net.start(PREFIXED, FEE);
    let bob = party(&net, 2).await;
    let before = net.asked.lock().unwrap().len();
    for url in [
        "http://127.0.0.1:1/admin?a=b#",
        "https://hub.test/#x",
        "https://hub.test/x?y",
        "https://user@hub.test",
        "https://hub.test\\@evil.test",
        "https://hub.test/\u{7f}",
    ] {
        assert!(
            matches!(bob.add_hub(url).await, Err(Error::Invalid(_))),
            "{url}"
        );
        assert!(
            matches!(bob.hub_info(url).await, Err(Error::Invalid(_))),
            "{url}"
        );
        let id = HubId([0; 16]);
        assert!(
            matches!(bob.visit(url, id).await, Err(Error::Invalid(_))),
            "{url}"
        );
    }
    assert_eq!(net.asked.lock().unwrap().len(), before, "no request made");
    // A path prefix is a hub's own.
    bob.add_hub(&format!("{PREFIXED}/")).await.unwrap();
    assert!(bob.hubs().unwrap().iter().any(|(url, _)| url == PREFIXED));
}

#[tokio::test]
async fn a_hub_proving_another_identity_or_none_is_refused() {
    const OTHER: &str = "http://other.test";
    let net = network();
    net.start(OTHER, FEE);
    let bob = party(&net, 2).await;
    let regtest = ChainProfile::Core30DefaultRegtest;
    assert_eq!(bob.hubs().unwrap()[0].1.proved(regtest), Ok(true));
    let proof = |url: &str| net.hub(url).advertise().unwrap().proof;
    let refused = |result: Result<_, Error>| {
        assert!(
            matches!(&result, Err(Error::Invalid(m)) if m.contains("proof")),
            "{result:?}"
        );
    };

    // A proof of another identity, whoever made it: not the hub's info,
    // neither added nor refreshing what is kept.
    let mut forged = proof(OTHER).unwrap();
    forged.0[0] ^= 1;
    *net.proof.lock().unwrap() = Some(Some(forged));
    refused(bob.add_hub(OTHER).await);
    refused(bob.add_hub(HUB).await);
    *net.proof.lock().unwrap() = Some(proof(OTHER));
    refused(bob.add_hub(HUB).await);
    assert_eq!(bob.hubs().unwrap().len(), 1);
    assert_eq!(bob.hubs().unwrap()[0].1.proof, proof(HUB));

    // None: its keysets are no one's, and it is not added. One added is
    // unavailable while it proves none, what it said before kept.
    *net.proof.lock().unwrap() = Some(None);
    let none = bob.add_hub(OTHER).await;
    assert!(
        matches!(&none, Err(Error::Invalid(m)) if m.contains("proves no identity")),
        "{none:?}"
    );
    let again = bob.add_hub(HUB).await;
    assert!(
        matches!(&again, Err(Error::Unavailable { reason, .. }) if reason.contains("no longer proves")),
        "{again:?}"
    );
    assert_eq!(bob.hubs().unwrap().len(), 1);
    assert_eq!(bob.hubs().unwrap()[0].1.proof, proof(HUB));
    *net.proof.lock().unwrap() = None;
    bob.add_hub(OTHER).await.unwrap();
    assert_eq!(bob.hubs().unwrap().len(), 2);
}

#[tokio::test]
async fn a_hub_added_stays_the_one_it_proved_it_is() {
    const OTHER: &str = "http://other.test";
    let net = network();
    net.start(OTHER, FEE);
    let bob = party(&net, 2).await;
    let added = HubId::of(&bob.hubs().unwrap()[0].1.address);
    let keysets = bob.hubs().unwrap()[0].1.keysets.clone();

    // Another hub answers at its URL, proving an identity of its own, with
    // keysets new to the wallet: not learned as the hub added, whether
    // what is under way asks or the owner adds it again.
    net.alias(HUB, OTHER);
    assert_ne!(HubId::of(&net.hub(HUB).advertise().unwrap().address), added);
    let unavailable = |result: Result<(), Error>| {
        assert!(
            matches!(&result, Err(Error::Unavailable { reason, .. }) if reason.contains("no longer proves")),
            "{result:?}"
        );
    };
    unavailable(
        bob.lock(HUB, &bob.address(), Msat::sats(1), [0; 32], None)
            .await
            .map(drop),
    );
    unavailable(bob.add_hub(HUB).await.map(drop));
    let kept = bob.hubs().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(HubId::of(&kept[0].1.address), added);
    assert_eq!(kept[0].1.keysets, keysets);

    // Nor are the notes it issues taken as that hub's.
    let payment = net.pay(HUB, &bob.address(), 8);
    assert!(bob.receive(&payment).is_err());
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));
}

#[tokio::test]
async fn a_hub_visited_proves_it_is_the_one_a_code_names_and_is_not_trusted() {
    const OTHER: &str = "http://other.test";
    let net = network();
    net.start(OTHER, FEE);
    let bob = party(&net, 2).await;
    let other = HubId::of(&net.hub(OTHER).advertise().unwrap().address);
    let added = HubId::of(&bob.hubs().unwrap()[0].1.address);
    fn refused<T: std::fmt::Debug>(result: Result<T, Error>, why: &str) {
        assert!(
            matches!(&result, Err(Error::Invalid(m)) if m.contains(why)),
            "{result:?}"
        );
    }

    // Not the hub the code names, or proving none: refused, nothing kept.
    refused(bob.visit(OTHER, added).await, "not the hub the code names");
    *net.proof.lock().unwrap() = Some(None);
    refused(bob.visit(OTHER, other).await, "proves no identity");
    *net.proof.lock().unwrap() = None;
    assert!(bob.visited().unwrap().is_empty());

    // Visited: known apart, its payments not taken, and in no code.
    let info = bob.visit(&format!("{OTHER}/"), other).await.unwrap();
    assert_eq!(HubId::of(&info.address), other);
    assert_eq!(bob.hubs().unwrap().len(), 1);
    assert_eq!(bob.visited().unwrap()[0].0, OTHER);
    let payment = net.pay(OTHER, &bob.address(), 8);
    assert!(matches!(bob.receive(&payment), Err(Error::UnknownHub(hub)) if hub == OTHER));
    assert_eq!(bob.balance().unwrap().len(), 1);
    let apart = Balance {
        hub: OTHER.into(),
        available: Msat::sats(0),
        pending: Msat::sats(0),
    };
    assert_eq!(bob.visited_balance().unwrap(), [apart]);
    let code = bob.payment_code(&[OTHER.into()]);
    assert!(matches!(code, Err(Error::UnknownHub(_))), "{code:?}");
    // Nor asked for what its proof does not cover.
    refused(
        bob.invoice_through("https://swaps.example", OTHER, Msat::sats(1_000), None)
            .await,
        "only visited",
    );

    // Learned again only as the hub it proved it is: else unavailable,
    // what is under way there waiting for it to prove it again.
    *net.proof.lock().unwrap() = Some(None);
    let lock = bob
        .lock(OTHER, &bob.address(), Msat::sats(1), [0; 32], None)
        .await;
    assert!(
        matches!(&lock, Err(Error::Unavailable { reason, .. }) if reason.contains("no longer proves")),
        "{lock:?}"
    );
    *net.proof.lock().unwrap() = None;
    assert_eq!(bob.visited().unwrap()[0].1.proof, info.proof);

    // A hub added stays trusted when visited; one visited, once added, is.
    bob.visit(HUB, added).await.unwrap();
    assert_eq!(bob.hubs().unwrap().len(), 1);
    bob.add_hub(OTHER).await.unwrap();
    assert!(bob.visited().unwrap().is_empty());
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(8));
    assert_eq!(bob.balance().unwrap().len(), 2);
}

#[tokio::test]
async fn a_hub_asked_again_is_one_trusted_already_never_one_visited_or_unknown() {
    const OTHER: &str = "http://other.test";
    const STRANGER: &str = "http://stranger.test";
    let net = network();
    net.start(OTHER, FEE);
    net.start(STRANGER, FEE);
    net.alias("https://other.test", OTHER);
    let bob = party(&net, 2).await;
    let urls = |w: &Wallet<Link>| -> Vec<String> {
        w.hubs().unwrap().into_iter().map(|(url, _)| url).collect()
    };
    let before = urls(&bob);
    let other = HubId::of(&net.hub(OTHER).advertise().unwrap().address);

    // Unknown: refused, nothing kept.
    let unknown = bob.relearn_hub(STRANGER).await;
    assert!(matches!(&unknown, Err(Error::Invalid(_))), "{unknown:?}");
    assert!(bob.hub_urls(STRANGER).unwrap().is_empty());
    assert!(bob.visited().unwrap().is_empty());

    // Visited: refused, still only visited, at either of its URLs.
    bob.visit(OTHER, other).await.unwrap();
    for url in [OTHER, "https://other.test"] {
        let visited = bob.relearn_hub(url).await;
        assert!(matches!(&visited, Err(Error::Invalid(_))), "{visited:?}");
    }
    assert_eq!(urls(&bob), before);
    assert_eq!(bob.visited().unwrap()[0].0, OTHER);
    assert_eq!(bob.visited_balance().unwrap().len(), 1);

    // Trusted: learned again as ever, and asked over HTTPS once opened.
    let info = bob.relearn_hub(HUB).await.unwrap();
    assert_eq!(info.address, bob.hubs().unwrap()[0].1.address);
    assert_eq!(urls(&bob), before);

    // Added explicitly still works for what was visited.
    bob.add_hub(OTHER).await.unwrap();
    assert!(bob.visited().unwrap().is_empty());
    bob.relearn_hub(OTHER).await.unwrap();
    assert_eq!(bob.hubs().unwrap().len(), 2);
}

#[tokio::test]
async fn a_hub_trusted_asked_again_is_reached_over_https_once_it_answers_the_same_there() {
    const SECURE: &str = "https://hub.test";
    let net = network();
    let bob = party(&net, 2).await;
    net.alias(SECURE, HUB);
    let path = bob._dir.path().join("w.sqlite");
    let again = Wallet::open_with_seed(&path, &[2; 32], Link(net.clone())).unwrap();
    again.relearn_hub(HUB).await.unwrap();
    let hubs = again.hubs().unwrap();
    assert_eq!((hubs.len(), hubs[0].0.as_str()), (1, SECURE));
    assert_eq!(again.hub_urls(HUB).unwrap(), [SECURE, HUB]);
}

#[tokio::test]
async fn a_hub_visited_is_added_at_the_url_the_owner_gives() {
    const OTHER: &str = "http://other.test";
    const MIRROR: &str = "http://mirror.test";
    let net = network();
    net.start(OTHER, FEE);
    net.alias(MIRROR, OTHER);
    let bob = party(&net, 2).await;
    let other = HubId::of(&net.hub(OTHER).advertise().unwrap().address);
    bob.visit(OTHER, other).await.unwrap();

    // The same hub, proving it is, at another URL: reached there, trusted.
    bob.add_hub(MIRROR).await.unwrap();
    assert!(bob.visited().unwrap().is_empty());
    let hubs = bob.hubs().unwrap();
    assert_eq!(hubs.len(), 2);
    assert!(hubs
        .iter()
        .any(|(url, i)| url == MIRROR && HubId::of(&i.address) == other));
    let payment = net.pay(OTHER, &bob.address(), 8);
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(8));
    let held = bob.balance().unwrap();
    assert!(
        held.iter()
            .any(|b| b.hub == MIRROR && b.available == Msat::sats(8)),
        "{held:?}"
    );
}

#[tokio::test]
async fn a_hub_over_plain_http_is_reached_over_https_once_it_answers_the_same_there() {
    const SECURE: &str = "https://hub.test";
    let net = network();
    let bob = party(&net, 2).await;
    bob.receive(&net.pay(HUB, &bob.address(), 8)).unwrap();
    net.alias(SECURE, HUB);
    // Asked over HTTPS once since opened: not again.
    bob.add_hub(HUB).await.unwrap();
    assert_eq!(bob.hubs().unwrap()[0].0, HUB);

    // Added over HTTPS: the same hub, its notes with it, reached there from
    // now on, and still known at the other URL.
    bob.add_hub(SECURE).await.unwrap();
    let hubs = bob.hubs().unwrap();
    assert_eq!((hubs.len(), hubs[0].0.as_str()), (1, SECURE));
    let balance = bob.balance().unwrap();
    assert_eq!(
        (balance[0].hub.as_str(), balance[0].available),
        (SECURE, Msat::sats(8))
    );
    bob.add_hub(HUB).await.unwrap();
    assert_eq!(bob.hubs().unwrap().len(), 1);

    // A wallet adding it over plain HTTP: reached over HTTPS at once.
    let alice = party(&net, 1).await;
    assert_eq!(alice.hubs().unwrap()[0].0, SECURE);
    let paid = bob
        .send(HUB, &alice.address(), Msat::sats(4))
        .await
        .unwrap();
    assert_eq!(paid.payment.hub, SECURE);
    assert_eq!(alice.receive(&paid.payment).unwrap().amount, Msat::sats(4));
    // Never back to plain HTTP from HTTPS.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.sqlite");
    let network = ChainProfile::Core30DefaultRegtest;
    let carol = Wallet::create(&path, &[3; 32], network, Link(net.clone())).unwrap();
    carol.add_hub(SECURE).await.unwrap();
    assert!(matches!(carol.add_hub(HUB).await, Err(Error::Invalid(_))));
    // Another host's URL over HTTPS is not the hub.
    net.alias("https://mirror.test", HUB);
    let mirror = carol.add_hub("https://mirror.test").await;
    assert!(matches!(mirror, Err(Error::Invalid(_))), "{mirror:?}");
    assert_eq!(carol.hubs().unwrap().len(), 1);

    // Asked over HTTPS only, even at the other URL: another hub answering
    // over plain HTTP there is not taken for it.
    let keysets = bob.hubs().unwrap()[0].1.keysets.clone();
    net.start(HUB, FEE);
    bob.add_hub(HUB).await.unwrap();
    let hubs = bob.hubs().unwrap();
    assert_eq!(hubs.len(), 1);
    assert!(hubs[0].1.keysets == keysets);
}

#[tokio::test]
async fn a_hub_is_known_at_each_of_its_urls_the_one_reached_first() {
    const SECURE: &str = "https://hub.test";
    let net = network();
    let bob = party(&net, 2).await;
    assert_eq!(bob.hub_urls(HUB).unwrap(), [HUB]);
    net.alias(SECURE, HUB);
    bob.add_hub(SECURE).await.unwrap();
    for url in [HUB, SECURE, "https://hub.test/"] {
        assert_eq!(bob.hub_urls(url).unwrap(), [SECURE, HUB]);
    }
    assert!(bob.hub_urls("https://other.test").unwrap().is_empty());
    assert!(matches!(bob.hub_urls("hub.test"), Err(Error::Invalid(_))));
}

#[tokio::test]
async fn a_hub_over_plain_http_is_asked_over_https_again_once_its_wallet_is_opened_again() {
    let net = network();
    let bob = party(&net, 2).await;
    net.alias("https://hub.test", HUB);
    let path = bob._dir.path().join("w.sqlite");
    let again = Wallet::open_with_seed(&path, &[2; 32], Link(net.clone())).unwrap();
    assert_eq!(again.hubs().unwrap()[0].0, HUB);
    // Even unavailable over plain HTTP, as through Tor to a server only
    // redirecting to HTTPS.
    net.fail(licash_api::INFO, Fault::Lost);
    again.add_hub(HUB).await.unwrap();
    assert_eq!(again.hubs().unwrap()[0].0, "https://hub.test");
}

#[tokio::test]
async fn another_hub_over_https_is_neither_reached_nor_trusted_unasked() {
    let net = network();
    net.start("https://hub.test", FEE);
    let bob = party(&net, 2).await;
    let hubs = bob.hubs().unwrap();
    assert_eq!((hubs.len(), hubs[0].0.as_str()), (1, HUB));
}

#[tokio::test]
async fn a_payment_beyond_the_balance_is_refused_before_the_hub_hears_of_it() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 20)).unwrap();
    let short = alice.send(HUB, &bob.address(), Msat::sats(19)).await;
    assert!(
        matches!(
            short,
            Err(Error::Insufficient { needed, available })
                if (needed, available) == (Msat::sats(21), Msat::sats(20))
        ),
        "{short:?}"
    );
    assert!(matches!(
        alice.send(HUB, &bob.address(), Msat::sats(0)).await,
        Err(Error::Invalid(_))
    ));
    assert!(alice.sends().unwrap().is_empty());
    assert_eq!(
        bob.send(HUB, &alice.address(), Msat::sats(1))
            .await
            .unwrap_err()
            .to_string(),
        "3 sat needed, 0 sat available in one payment"
    );
}

#[tokio::test]
async fn a_hub_charging_more_than_agreed_is_not_paid_until_its_fees_are_approved() {
    let fee = SpendFee {
        base: Msat::sats(1),
    };
    let net = charging(fee);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    assert_eq!(alice.fee_ceilings(HUB).unwrap(), None);
    assert!(matches!(
        alice.set_fee_ceilings("http://other.test", None),
        Err(Error::UnknownHub(_))
    ));

    // Agreed to less than it charges, in one fee of them: nothing is paid
    // there, though what it would cost is still told.
    let charged = alice.hubs().unwrap()[0].1.fees;
    let agreed = licash_api::Fees {
        spend: SpendFee::default(),
        ..charged
    };
    alice.set_fee_ceilings(HUB, Some(agreed)).unwrap();
    assert_eq!(alice.fee_ceilings(HUB).unwrap(), Some(agreed));
    assert!(matches!(
        alice.send(HUB, &bob.address(), Msat::sats(10)).await,
        Err(Error::FeesRaised { hub }) if hub == HUB
    ));
    assert_eq!(alice.send_fee(HUB, Msat::sats(10)).unwrap(), Msat::sats(1));
    assert_eq!(available(&alice), (Msat::sats(100), Msat::sats(0)));
    assert!(alice.sends().unwrap().is_empty());

    // Approved, it is paid.
    alice.set_fee_ceilings(HUB, Some(charged)).unwrap();
    let payment = alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap()
        .payment;
    assert_eq!(bob.receive(&payment).unwrap().amount, Msat::sats(10));

    // Lifted, the limit is back.
    alice.set_fee_ceilings(HUB, None).unwrap();
    assert_eq!(alice.fee_ceilings(HUB).unwrap(), None);
}

#[tokio::test]
async fn an_operations_parts_show_whom_its_notes_paid_and_what_it_kept() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    let got = alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    // A receipt spends none of the wallet's notes: it pays nothing.
    assert!(alice.operation_parts(&got.id).unwrap().is_empty());

    let sent = alice
        .send(HUB, &bob.address(), Msat::sats(50))
        .await
        .unwrap();
    let parts = alice.operation_parts(&sent.id).unwrap();
    let to: Vec<_> = parts.iter().map(|p| (&p.to, p.amount)).collect();
    let notes = alice.operation_notes(&sent.id).unwrap();
    let spent: Msat = notes.spent.iter().map(|n| n.amount).sum();
    assert_eq!(
        to,
        [
            (&PartTo::Payee(bob.address()), Msat::sats(50)),
            (&PartTo::Hub, Msat::sats(2)),
            (&PartTo::Kept, spent - Msat::sats(52))
        ],
        "{parts:?}"
    );
    // What it kept is the change made the wallet's: one note.
    let made: Vec<Msat> = notes.made.iter().map(|n| n.amount).collect();
    assert_eq!(made, [parts[2].amount]);
    // Bob was paid in one note.
    let received = bob.receive(&sent.payment).unwrap();
    let his: Vec<Msat> = bob
        .operation_notes(&received.id)
        .unwrap()
        .made
        .iter()
        .map(|n| n.amount)
        .collect();
    assert_eq!(his, [parts[0].amount]);

    // None of the wallet's: nothing.
    assert!(alice.operation_parts(&"00".repeat(32)).unwrap().is_empty());
    assert!(matches!(
        alice.operation_parts("zz"),
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn a_wallet_whose_seed_is_kept_elsewhere_opens_with_it_only() {
    let net = network();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.sqlite");
    let link = || Link(net.clone());
    let address =
        Wallet::create_without_seed(&path, &[5; 32], ChainProfile::Core30DefaultRegtest, link())
            .unwrap()
            .address();
    let seed: Option<Vec<u8>> = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("SELECT seed FROM meta", [], |r| r.get(0))
        .unwrap();
    assert_eq!(seed, None);
    assert!(matches!(Wallet::open(&path, link()), Err(Error::Setup(_))));
    assert!(matches!(
        Wallet::open_with_seed(&path, &[6; 32], link()),
        Err(Error::Setup(_))
    ));
    let wallet = Wallet::open_with_seed(&path, &[5; 32], link()).unwrap();
    assert_eq!(wallet.address(), address);

    // A wallet holding its seed opens with it too.
    let path = dir.path().join("held.sqlite");
    drop(Wallet::create(&path, &[5; 32], ChainProfile::Core30DefaultRegtest, link()).unwrap());
    Wallet::open_with_seed(&path, &[5; 32], link()).unwrap();
    assert!(matches!(
        Wallet::open_with_seed(&path, &[6; 32], link()),
        Err(Error::Setup(_))
    ));
}

#[tokio::test]
async fn a_wallet_trusts_hubs_of_its_network_only() {
    let net = network();
    let dir = tempfile::tempdir().unwrap();
    let link = || Link(net.clone());
    let others = [
        ChainProfile::Core30Mainnet,
        ChainProfile::Core30Signet,
        ChainProfile::Mutinynet,
    ];
    // The regtest hub over HTTPS too, which other networks' wallets reach
    // it at: plain HTTP is regtest's alone.
    let secure = "https://hub.test";
    net.alias(secure, HUB);
    for profile in others {
        let path = dir.path().join(profile.name());
        let wallet = Wallet::create(&path, &[1; 32], profile, link()).unwrap();
        assert_eq!(wallet.network(), profile);
        match wallet.add_hub(HUB).await {
            Err(Error::Invalid(reason)) => assert!(reason.contains("in clear"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert!(wallet.hub_info(HUB).await.is_err());
        match wallet.add_hub(secure).await {
            Err(Error::Invalid(reason)) => assert!(reason.contains("follows regtest"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert!(wallet.hubs().unwrap().is_empty());
        drop(wallet);
        assert_eq!(Wallet::open(&path, link()).unwrap().network(), profile);
    }
    let path = dir.path().join("regtest");
    let regtest = ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create_without_seed(&path, &[1; 32], regtest, link()).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    drop(wallet);
    let wallet = Wallet::open_with_seed(&path, &[1; 32], link()).unwrap();
    assert_eq!(wallet.network(), regtest);
    assert_eq!(wallet.hubs().unwrap().len(), 1);
}

#[test]
fn its_futures_run_on_any_runtime_thread() {
    fn send<F: std::future::Future + Send>(_: F) {}
    let net = network();
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w"),
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net),
    )
    .unwrap();
    let to = wallet.address();
    send(wallet.add_hub(HUB));
    send(wallet.send(HUB, &to, Msat::sats(1)));
    send(wallet.resume());
    send(wallet.refresh());
    send(wallet.reshape(HUB, &[Msat::sats(1)]));
    send(wallet.check());
}

/// A hub that says an input of a signed send is spent, and proves no
/// spend of it, has her give nothing up: it holds her signature and may
/// release the send whenever it likes, so her notes stay with the send,
/// which finishes once its hub releases it.
#[tokio::test]
async fn a_signed_send_refused_as_spent_without_proof_stays_pending() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(RELEASE, Fault::Refused(Code::Spent));
    let Err(Error::Pending { id, reason }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    assert!(reason.contains("Spent"), "{reason}");
    assert_eq!(alice.sends().unwrap()[0].state, State::Signed);
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(64)));
    let resumed = alice.resume().await.unwrap();
    assert_eq!(resumed.paid[0].id, id);
    assert_eq!(
        bob.receive(&resumed.paid[0].payment).unwrap().amount,
        Msat::sats(10)
    );
    assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
}

/// A hub that released a signed send, its answer lost, and refuses it as
/// spent from then on shows the release it made: the send finishes with
/// the unlock shown, its change kept, and nothing is given up.
#[tokio::test]
async fn a_signed_send_refused_as_spent_that_its_hub_shows_released_finishes() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(RELEASE, Fault::Dropped);
    let Err(Error::Pending { id, .. }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    net.fail(RELEASE, Fault::Refused(Code::Spent));
    let resumed = alice.resume().await.unwrap();
    assert_eq!(resumed.paid.len(), 1, "{resumed:?}");
    assert_eq!(resumed.paid[0].id, id);
    assert_eq!(
        bob.receive(&resumed.paid[0].payment).unwrap().amount,
        Msat::sats(10)
    );
    assert_eq!(alice.sends().unwrap()[0].state, State::Done);
    assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
    assert!(same(&alice.payment(&id).unwrap(), &resumed.paid[0].payment));
}

/// A signed send whose hub forgot its offer, and refuses the offer made
/// again, stays pending with its notes: the hub may hold its signature.
#[tokio::test]
async fn a_signed_send_whose_forgotten_offer_is_refused_again_stays_pending() {
    let net = network();
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    net.fail(RELEASE, Fault::Lost);
    let Err(Error::Pending { id, .. }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    assert_eq!(alice.sends().unwrap()[0].state, State::Signed);
    net.fail(RELEASE, Fault::Refused(Code::UnknownOffer));
    net.fail(OFFER, Fault::Refused(Code::Fee));
    let resumed = alice.resume().await.unwrap();
    assert_eq!((resumed.paid.len(), resumed.abandoned.len()), (0, 0));
    assert_eq!(resumed.pending[0].0, id);
    assert!(resumed.pending[0].1.contains("Fee"), "{resumed:?}");
    assert_eq!(alice.sends().unwrap()[0].state, State::Signed);
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(64)));
    use licash::claim::Source;
    use licash_wallet::ClaimSlot;
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = ClaimSlot {
        id: [7; 32],
        keyset,
        cap: 1_000,
        max: 32,
    };
    let (notes, locks) = alice
        .claim_with_locks(&[7; 32], &[slot], 100, None, Uncertified::Whole)
        .unwrap();
    assert_eq!((notes.len(), locks.len()), (1, 1));
    assert!(matches!(&locks[0].source, Source::Plain { .. }));
}

#[tokio::test]
async fn a_payment_below_a_satoshi_is_paid_to_the_millisatoshi_in_one_note() {
    // A hub of 100 msat a spend and 100 msat a note made.
    let net = Net::new();
    net.start_per_note(
        HUB,
        SpendFee {
            base: Msat::from_msat(100),
        },
        100,
    );
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    let amount = Msat::from_msat(250);
    let quote = alice.send_fee(HUB, amount).unwrap();
    let paid = alice.send(HUB, &bob.address(), amount).await.unwrap();
    assert_eq!(bob.receive(&paid.payment).unwrap().amount, amount);
    assert_eq!(available(&bob), (amount, Msat::ZERO));
    let his: Vec<_> = bob.notes().unwrap().iter().map(|n| n.amount).collect();
    assert_eq!(his, [amount]);
    // The fee is flat: 100 msat, and 100 for each of the two notes made.
    assert_eq!(quote, Msat::from_msat(300));
    assert_eq!(alice.sends().unwrap()[0].fee, quote);
    assert_eq!(available(&alice).0 + amount + quote, Msat::sats(64));
}
