#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::sync::Arc;

use licash::claim::{Branch, Item, Source};
use licash::spend::{lock_hash, ChainProfile};
use licash_api::{Code, SpendFee};
use licash_wallet::{ClaimSlot, Error, LockState, PartTo, Uncertified, Wallet};
use net::{Fault, Link, LockLie, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const PREIMAGE: [u8; 32] = [7; 32];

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
    Party { _dir: dir, wallet }
}

/// Alice, holding one note of 64, and Bob, holding nothing.
async fn parties() -> (Arc<Net>, Party, Party) {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    (net, alice, bob)
}

/// Alice, holding the one note of 12 that a lock of 10 spends exactly (no
/// split first), and Bob, holding nothing.
async fn exact_parties() -> (Arc<Net>, Party, Party) {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 12)).unwrap();
    (net, alice, bob)
}

fn available(wallet: &Wallet<Link>) -> (Msat, Msat) {
    let balance = wallet.balance().unwrap();
    (balance[0].available, balance[0].pending)
}

fn hash() -> [u8; 32] {
    lock_hash(&PREIMAGE)
}

#[tokio::test]
async fn a_lock_pays_its_payee_on_the_preimage_and_returns_the_change() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    // The latest expiry the hub admits at height 3: its window of 20, less
    // the depth of 1 and its reaction of 2.
    assert_eq!(
        (lock.amount, lock.fee, lock.expiry, &lock.state),
        (Msat::sats(10), Msat::sats(2), 20, &LockState::Locked)
    );
    // Split first, for 10 and its fee of 2 are one note and the change
    // of 50 (64 less 12 and the split's fee of 2) is hers at once.
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );

    let received = bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap();
    assert_eq!(
        (received.id.as_str(), received.amount),
        (lock.id.as_str(), Msat::sats(10))
    );
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    assert!(matches!(
        bob.claim(HUB, &lock.id, &PREIMAGE).await,
        Err(Error::AlreadyReceived)
    ));
    let paid = alice.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid(PREIMAGE));
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
    assert_eq!(alice.locks().unwrap()[0].state, LockState::Paid(PREIMAGE));

    // Paid, it stays so past its expiry.
    net.mine(HUB, 20, None);
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    let payment = bob
        .send(HUB, &alice.address(), Msat::sats(8))
        .await
        .unwrap()
        .payment;
    assert_eq!(alice.receive(&payment).unwrap().amount, Msat::sats(8));
}

#[tokio::test]
async fn a_lock_unpaid_is_refunded_once_expired_at_depth() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    net.mine(HUB, 5, None);
    // At its expiry, but not at its depth.
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );
    assert!(matches!(
        bob.claim(HUB, &lock.id, &PREIMAGE).await,
        Err(Error::Invalid(why)) if why.contains("too late")
    ));
    net.mine(HUB, 1, None);
    let refunded = alice.resume().await.unwrap();
    assert_eq!(refunded.locks[0].state, LockState::Refunded);
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    assert!(matches!(
        bob.claim(HUB, &lock.id, &PREIMAGE).await,
        Err(Error::Invalid(why)) if why.contains("refunded")
    ));
}

/// A lock its hub certified and never settled is refunded on Bitcoin, by
/// a contract's recovery, once expired at depth: its refund outputs paying
/// the payer, claimed by one recovery only, and no longer asked of its
/// hub until that recovery is given up.
#[tokio::test]
async fn a_recovery_claims_an_unsettled_locks_refund_once_expired_at_depth() {
    let (net, alice, bob) = exact_parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = |id: [u8; 32]| ClaimSlot {
        id,
        keyset,
        cap: 1_000,
        max: 32,
    };
    let (first, second) = ([7; 32], [8; 32]);
    // At its expiry, short of its depth: owed nothing on Bitcoin yet.
    let (notes, refunds) = alice
        .claim_with_locks(&first, &[slot(first)], 8, None, Uncertified::No)
        .unwrap();
    assert!(notes.is_empty() && refunds.is_empty());
    let (_, refunds) = alice
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::No)
        .unwrap();
    assert_eq!(refunds.len(), 1);
    let refund = &refunds[0];
    assert_eq!(
        refund.id.as_bytes().as_slice(),
        &hex::decode(&lock.id).unwrap()[..]
    );
    // All but the hub's refund fee, its output not hers.
    assert_eq!(refund.value, Msat::sats(10));
    assert_eq!(refund.keys.len(), refund.items.len());
    assert!(refund.items.iter().all(|i| matches!(
        i,
        Item::Pending { branch: Branch::Refund, preimage: None, source, .. } if *source == refund.id
    )));
    let again = alice.claimed_locks(&first, &keyset).unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, refund.id);
    // Taken: no other recovery claims it.
    let (_, none) = alice
        .claim_with_locks(&second, &[slot(second)], 100, None, Uncertified::No)
        .unwrap();
    assert!(none.is_empty());
    // Settled on Bitcoin, not asked of its hub.
    net.mine(HUB, 6, None);
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );
    // Given up: its hub refunds it.
    alice.unclaim_notes(&first).unwrap();
    assert!(alice.claimed_locks(&first, &keyset).unwrap().is_empty());
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Refunded
    );
    assert_eq!(available(&alice), (Msat::sats(10), Msat::sats(0)));
}

/// What a recovery would recover of the notes leaves out what the refunds
/// it claims first take of its cap, as it would claim them, once owed:
/// those left to the contracts after it.
#[tokio::test]
async fn a_refund_owed_takes_its_part_of_a_recoverys_cap_before_notes() {
    // Her notes are the 32 she receives after the lock, and its refund of 10.
    let (net, alice, bob) = exact_parties().await;
    alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    alice.receive(&net.pay(HUB, &alice.address(), 32)).unwrap();
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = |id: [u8; 32], cap: u64| ClaimSlot {
        id,
        keyset,
        cap,
        max: 32,
    };
    let (first, second) = ([7; 32], [8; 32]);
    let alone = [slot(first, 40)];
    let recoverable = |slots: &[ClaimSlot], tip| alice.recoverable(slots, tip, None).unwrap();
    // Not owed yet: its notes alone.
    assert_eq!(recoverable(&alone, 8)[&first], 32);
    // Owed, its refund of 10 takes all but 30 of the cap.
    assert_eq!(recoverable(&alone, 100)[&first], 30);
    // Another contract after it there recovers the note in full, the
    // refund claimed once.
    let both = [slot(first, 40), slot(second, 100)];
    let each = recoverable(&both, 100);
    assert_eq!((each[&first], each[&second]), (0, 32));
    // As the recovery takes them.
    let (notes, refunds) = alice
        .claim_with_locks(&first, &alone, 100, None, Uncertified::No)
        .unwrap();
    let face: Msat = notes.iter().map(|n| n.note.amount()).sum();
    assert_eq!((refunds.len(), refunds[0].value), (1, Msat::sats(10)));
    assert_eq!(face.min(Msat::sats(40 - 10)), Msat::sats(30));
    // Taken: none left to the others, nor the first anymore.
    let each = recoverable(&both, 100);
    assert_eq!((each[&first], each[&second]), (0, 0));
}

/// A preimage is revealed to a hub only once what proves its lock on
/// Bitcoin is recorded: its payer's signatures and the checkpoint it
/// names. A hub leaving either out, or saying the lock was paid without
/// showing the preimage, learns nothing, and the lock stays its payer's
/// to refund.
#[tokio::test]
async fn a_preimage_is_revealed_only_against_what_proves_its_lock_on_bitcoin() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(20))
        .await
        .unwrap();
    let lies = [
        vec![LockLie::Unsigned],
        vec![LockLie::Unanchored],
        vec![LockLie::Unsigned, LockLie::PaidUnshown],
        vec![LockLie::Unanchored, LockLie::PaidUnshown],
    ];
    for lie in lies {
        *net.lock_lies.lock().unwrap() = lie.clone();
        let refused = bob.claim(HUB, &lock.id, &PREIMAGE).await;
        assert!(
            matches!(&refused, Err(Error::Unavailable { reason, .. }) if reason.contains("proof")),
            "{lie:?}: {refused:?}"
        );
        assert!(bob.owed_locks().unwrap().is_empty(), "{lie:?}");
        net.lock_lies.lock().unwrap().clear();
        let state = alice.follow_lock(&lock.id).await.unwrap().state;
        assert_eq!(state, LockState::Locked, "{lie:?}");
    }
    // Proven, revealed and paid.
    let received = bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap();
    assert_eq!(received.amount, Msat::sats(10));
}

/// A lock paying the wallet that its hub never issued, its preimage
/// revealed, is recorded as owed before the hub learns it, and its pay
/// branch claimed on Bitcoin once activated at depth, by one recovery
/// only; issued since, it is owed no more.
#[tokio::test]
async fn a_recovery_claims_an_owed_locks_pay_once_activated_at_depth() {
    use licash::chain::{Activation, ActivationRef, Inclusion};
    use licash::recovery::SourceWitness;

    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(20))
        .await
        .unwrap();
    // Her settle never reaches the hub.
    net.fail(licash_api::SETTLE, Fault::Lost);
    assert!(bob.claim(HUB, &lock.id, &PREIMAGE).await.is_err());
    let owed = bob.owed_locks().unwrap();
    assert_eq!(owed.len(), 1);
    let o = &owed[0];
    assert_eq!(hex::encode(o.id.as_bytes()), lock.id);
    assert_eq!((o.preimage, o.hash, o.expiry), (PREIMAGE, hash(), 20));
    let anchor = o.anchor.clone().expect("its hub's checkpoint");
    assert_eq!(anchor.commitment(), o.checkpoint);
    assert!(o.activated_at.is_none() && !o.claimed);

    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = |id: [u8; 32]| ClaimSlot {
        id,
        keyset,
        cap: 1_000,
        max: 32,
    };
    let (first, second) = ([7; 32], [8; 32]);
    let any = |_: &licash_wallet::LockClaim| true;
    // Not activated: nothing to claim.
    let (_, none) = bob
        .claim_with_locks(&first, &[slot(first)], 100, Some(&any), Uncertified::No)
        .unwrap();
    assert!(none.is_empty());
    bob.unclaim_notes(&first).unwrap();
    let activation = Activation {
        reference: ActivationRef {
            height: 10,
            block_hash: [3; 32],
            txid: [4; 32],
            output: 1,
        },
        inclusion: Inclusion {
            transaction: vec![1],
            index: 1,
            siblings: vec![],
            coinbase: vec![2],
            coinbase_siblings: vec![],
        },
    };
    bob.record_activation(&o.id, Some((&activation, &anchor)))
        .unwrap();
    let depth = o.depth;
    // Short of its depth, or refused by the caller: not claimed.
    let (_, none) = bob
        .claim_with_locks(
            &first,
            &[slot(first)],
            10 + depth - 2,
            Some(&any),
            Uncertified::No,
        )
        .unwrap();
    assert!(none.is_empty());
    bob.unclaim_notes(&first).unwrap();
    let (_, none) = bob
        .claim_with_locks(
            &first,
            &[slot(first)],
            100,
            Some(&|_: &licash_wallet::LockClaim| false),
            Uncertified::No,
        )
        .unwrap();
    assert!(none.is_empty());
    bob.unclaim_notes(&first).unwrap();
    let (_, none) = bob
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::No)
        .unwrap();
    assert!(none.is_empty());
    bob.unclaim_notes(&first).unwrap();
    let (_, pays) = bob
        .claim_with_locks(
            &first,
            &[slot(first)],
            10 + depth - 1,
            Some(&any),
            Uncertified::No,
        )
        .unwrap();
    assert_eq!(pays.len(), 1);
    let pay = &pays[0];
    assert_eq!(
        (pay.id, pay.branch, pay.value),
        (o.id, Branch::Pay, Msat::sats(10))
    );
    assert_eq!(pay.keys.len(), pay.items.len());
    assert!(pay.items.iter().all(|i| matches!(
        i,
        Item::Pending { branch: Branch::Pay, preimage: Some(p), source, .. }
            if *p == PREIMAGE && *source == pay.id
    )));
    assert!(matches!(pay.witness, SourceWitness::Certified { .. }));
    let (record, _) = pay.activation.as_ref().expect("its activation");
    assert_eq!(
        (record.source, record.reference),
        (o.id, activation.reference)
    );
    assert_eq!(bob.claimed_locks(&first, &keyset).unwrap().len(), 1);
    assert!(bob.owed_locks().unwrap()[0].claimed);
    // Claimed: by no other recovery, its activation kept as filed.
    let (_, none) = bob
        .claim_with_locks(&second, &[slot(second)], 100, Some(&any), Uncertified::No)
        .unwrap();
    assert!(none.is_empty());
    assert!(bob.record_activation(&o.id, None).is_err());
    // Given up, then issued by its hub: owed no more.
    bob.unclaim_notes(&first).unwrap();
    bob.unclaim_notes(&second).unwrap();
    bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap();
    assert!(bob.owed_locks().unwrap().is_empty());
    let (_, none) = bob
        .claim_with_locks(&first, &[slot(first)], 100, Some(&any), Uncertified::No)
        .unwrap();
    assert!(none.is_empty());
}

/// A wallet whose contracts at a hub are closed by some block keeps its
/// locks there claimable on Bitcoin: one of no expiry asked expires, at
/// depth, by then; one asked to expire later is refused, as is any once no
/// lock fits, or while its protection is unknown.
#[tokio::test]
async fn a_lock_expires_at_depth_before_her_contracts_at_its_hub_close() {
    let (net, alice, bob) = parties().await;
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    let horizon = |h: Result<Option<u32>, String>| {
        Arc::new(move |urls: &[String], _tip: u32| {
            assert!(urls.iter().any(|u| u.trim_end_matches('/') == HUB));
            h.clone()
        })
    };
    let refused = |r: Result<licash_wallet::Lock, Error>, what: &str| {
        assert!(
            matches!(&r, Err(Error::Invalid(why)) if why.contains(what)),
            "{r:?}"
        );
    };
    // Depth 1 here: a lock of expiry 9 is owed its refund from block 10.
    alice.guard_locks(horizon(Ok(Some(10))));
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(1), hash(), None)
        .await
        .unwrap();
    assert_eq!(lock.expiry, 9);
    refused(
        alice
            .lock(HUB, &bob.address(), Msat::sats(1), hash(), Some(10))
            .await,
        "unprotected",
    );
    alice.guard_locks(horizon(Ok(Some(0))));
    refused(
        alice
            .lock(HUB, &bob.address(), Msat::sats(1), hash(), None)
            .await,
        "unprotected",
    );
    alice.guard_locks(horizon(Err("no store".into())));
    refused(
        alice
            .lock(HUB, &bob.address(), Msat::sats(1), hash(), None)
            .await,
        "protection is unknown",
    );
    // No contract there: as ever.
    alice.guard_locks(horizon(Ok(None)));
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(1), hash(), Some(20))
        .await
        .unwrap();
    assert_eq!(lock.expiry, 20);
}

#[tokio::test]
async fn a_lock_is_not_made_at_a_hub_charging_more_than_agreed() {
    let (_net, alice, bob) = parties().await;
    let charged = alice.hubs().unwrap()[0].1.fees;
    // Either branch's fee raised refuses it.
    for agreed in [
        licash_api::Fees {
            lock: SpendFee::default(),
            ..charged
        },
        licash_api::Fees {
            refund: SpendFee::default(),
            ..charged
        },
    ] {
        alice.set_fee_ceilings(HUB, Some(agreed)).unwrap();
        assert!(matches!(
            alice
                .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
                .await,
            Err(Error::FeesRaised { .. })
        ));
        assert!(alice.locks().unwrap().is_empty());
    }
    alice.set_fee_ceilings(HUB, Some(charged)).unwrap();
    alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
}

fn proposal(lock: &licash_wallet::Lock) -> licash::spend::ProposalId {
    let id: [u8; 32] = hex::decode(&lock.id).unwrap().try_into().unwrap();
    licash::spend::ProposalId::from_bytes(id)
}

#[tokio::test]
async fn a_lock_within_a_depth_is_refused_when_its_hub_now_asks_deeper() {
    let (net, alice, bob) = parties().await;
    let before = (available(&alice), alice.hubs().unwrap().len());
    *net.depth.lock().unwrap() = Some(5);
    let asked = net.asked.lock().unwrap().len();
    let refused = alice
        .lock_within(HUB, &bob.address(), Msat::sats(10), hash(), Some(8), 3)
        .await;
    let Err(Error::Invalid(why)) = refused else {
        panic!("{refused:?}");
    };
    assert!(
        why.contains(HUB) && why.contains('5') && why.contains('3'),
        "{why}"
    );
    assert!(alice.locks().unwrap().is_empty());
    assert_eq!((available(&alice), alice.hubs().unwrap().len()), before);
    let after = net.asked.lock().unwrap()[asked..].to_vec();
    assert!(
        after
            .iter()
            .all(|(url, _)| !url.ends_with(licash_api::LOCK)),
        "{after:?}"
    );
    // At the depth it asks, or more, it is made, and signs that depth.
    let lock = alice
        .lock_within(HUB, &bob.address(), Msat::sats(10), hash(), Some(8), 5)
        .await
        .unwrap();
    assert_eq!(alice.lock_depth(&proposal(&lock)).unwrap(), 5);
    let sent = net.asked.lock().unwrap()[asked..].to_vec();
    assert!(
        sent.iter().any(|(url, _)| url.ends_with(licash_api::LOCK)),
        "{sent:?}"
    );
    // The hub asks another since: the lock's depth is the one signed.
    for now in [1, 50] {
        *net.depth.lock().unwrap() = Some(now);
        alice.hubs().unwrap();
        assert_eq!(alice.lock_depth(&proposal(&lock)).unwrap(), 5);
    }
    assert!(matches!(
        alice.lock_depth(&licash::spend::ProposalId::from_bytes([9; 32])),
        Err(Error::UnknownPayment(_))
    ));
}

#[tokio::test]
async fn a_point_lock_within_a_depth_is_refused_as_a_hash_lock_is() {
    let (net, alice, bob) = parties().await;
    net.open_point_locks(HUB);
    alice.add_hub(HUB).await.unwrap();
    let point = licash::crypto::Point::from_projective(&licash::crypto::generator_mul(
        &licash::crypto::scalar_from_hash(&[3; 32]),
    ));
    *net.depth.lock().unwrap() = Some(4);
    let refused = alice
        .lock_point_within(HUB, &bob.address(), Msat::sats(10), &point, Some(8), 2)
        .await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    assert!(alice.locks().unwrap().is_empty());
    let lock = alice
        .lock_point_within(HUB, &bob.address(), Msat::sats(10), &point, Some(8), 4)
        .await
        .unwrap();
    assert_eq!(alice.lock_depth(&proposal(&lock)).unwrap(), 4);
}

#[tokio::test]
async fn each_branch_of_a_lock_pays_for_the_notes_it_makes() {
    // 2 in each branch, and a sat for each note the branch makes; a split
    // costs 4, so a change of 3 rides in the lock.
    let net = Net::new();
    net.start_per_note(HUB, FEE, 1_000);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 17)).unwrap();

    // Paid: 10 in one note and a change of 3 in another, 4 to the hub.
    assert_eq!(alice.lock_fee(HUB, Msat::sats(10)).unwrap(), Msat::sats(4));
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    assert_eq!(lock.fee, Msat::sats(4));
    assert!(alice.sends().unwrap().is_empty());
    let received = bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap();
    assert_eq!(received.amount, Msat::sats(10));
    let paid = alice.follow_lock(&lock.id).await.unwrap();
    assert_eq!(paid.state, LockState::Paid(PREIMAGE));
    assert_eq!(available(&alice), (Msat::sats(3), Msat::sats(0)));

    // Refunded: 17 back as 14 in one note, 3 to the hub: its 2 and a sat for
    // the note.
    alice.receive(&net.pay(HUB, &alice.address(), 17)).unwrap();
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    net.mine(HUB, 6, None);
    let refunded = alice.resume().await.unwrap();
    let state = |id: &str| {
        refunded
            .locks
            .iter()
            .find(|l| l.id == id)
            .unwrap()
            .state
            .clone()
    };
    assert_eq!(state(&lock.id), LockState::Refunded);
    assert_eq!(available(&alice), (Msat::sats(17), Msat::sats(0)));
    assert_eq!(lock.amount, Msat::sats(10));
}

/// A lock spends one note of its amount and its fee exactly, split off
/// the notes it would otherwise spend when its change is worth more than
/// the split costs: its change is then free at once, not frozen in the
/// lock until it settles.
#[tokio::test]
async fn a_change_worth_more_than_the_split_is_split_off_before_the_lock() {
    // The split costs 2 sat at a flat fee, and a lock of 10 spends 12.
    for (held, splits) in [(14, false), (15, true)] {
        let net = Net::new();
        net.start(HUB, FEE);
        let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
        alice
            .receive(&net.pay(HUB, &alice.address(), held))
            .unwrap();
        let lock = alice
            .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
            .await
            .unwrap();
        assert_eq!(lock.fee, Msat::sats(2));
        assert_eq!(alice.sends().unwrap().len(), usize::from(splits), "{held}");
        match splits {
            true => {
                // 15 less the 12 locked and the split's 2: 1 free.
                assert_eq!(available(&alice), (Msat::sats(1), Msat::sats(12)));
                assert!(matches!(
                    alice.incoming(HUB, &lock.id).await,
                    Err(Error::PaysNothing)
                ));
            }
            false => {
                // The change of 2 is not worth a split: it rides in the lock.
                assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(14)));
                assert_eq!(
                    alice.incoming(HUB, &lock.id).await.unwrap().amount,
                    Msat::sats(2)
                );
            }
        }
        bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap();
        let paid = alice.follow_lock(&lock.id).await.unwrap();
        assert_eq!(paid.state, LockState::Paid(PREIMAGE));
        let kept = if splits { 1 } else { 2 };
        assert_eq!(available(&alice), (Msat::sats(kept), Msat::sats(0)));
    }
}

/// A split is a payment to herself, recorded before the lock: a lock its
/// hub refuses after it is voided, its refund kept, so her notes are whole
/// less the split's fee and the refund's; the retried lock splits again
/// for its exact note, and is certified.
#[tokio::test]
async fn a_lock_refused_after_its_split_is_voided_and_its_retry_splits_again() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    assert!(alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .is_err());
    assert!(matches!(
        alice.locks().unwrap()[0].state,
        LockState::Voided(_)
    ));
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    // A split for each attempt: the refund is a note of 10, not the 12 the
    // retry spends exactly.
    assert_eq!(alice.sends().unwrap().len(), 2);
    assert_eq!(available(&alice), (Msat::sats(46), Msat::sats(12)));
}

#[tokio::test]
async fn a_locks_parts_are_what_it_pays_until_refunded_then_the_refund() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    let parts = |alice: &Party| {
        let parts = alice.operation_parts(&lock.id).unwrap();
        parts
            .into_iter()
            .map(|p| (p.to, p.amount))
            .collect::<Vec<_>>()
    };
    // Its one note of 12, split off the 64: 10 to Bob if paid and its fee
    // of 2, no change in it.
    let pays = vec![
        (PartTo::Payee(bob.address()), Msat::sats(10)),
        (PartTo::Hub, Msat::sats(2)),
    ];
    assert_eq!(parts(&alice), pays);
    net.mine(HUB, 6, None);
    assert_eq!(
        alice.resume().await.unwrap().locks[0].state,
        LockState::Refunded
    );
    // Refunded: the hub's refund fee, and the rest back.
    assert_eq!(
        parts(&alice),
        [(PartTo::Hub, Msat::sats(2)), (PartTo::Kept, Msat::sats(10))]
    );
}

/// A hub behind the blocks the wallet looked in itself, or saying it is,
/// is not believed on how many blocks a lock has left: the preimage is
/// kept from it.
#[tokio::test]
async fn a_claim_counts_the_blocks_left_at_the_wallets_own_height_too() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(12))
        .await
        .unwrap();
    // Bob looked in every block up to the lock's margin; his hub says it
    // stands twelve blocks before its expiry.
    bob.watch_silent(None, lock.expiry - licash_wallet::CLAIM_MARGIN + 1)
        .unwrap();
    let refused = bob.claim(HUB, &lock.id, &PREIMAGE).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("too late")),
        "{refused:?}"
    );
    let id = licash_api::lock_id(&lock.id).unwrap();
    assert_eq!(net.hub(HUB).locked(&id).unwrap().preimage, None);
}

#[tokio::test]
async fn a_claim_reveals_the_preimage_only_well_before_expiry() {
    let (net, alice, bob) = parties().await;
    let late = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(6))
        .await
        .unwrap();
    let refused = bob.claim(HUB, &late.id, &PREIMAGE).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("too late")),
        "{refused:?}"
    );
    let id = licash_api::lock_id(&late.id).unwrap();
    assert_eq!(net.hub(HUB).locked(&id).unwrap().preimage, None);

    alice.receive(&net.pay(HUB, &alice.address(), 8)).unwrap();
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(4), hash(), None)
        .await
        .unwrap();
    assert!(matches!(
        bob.claim(HUB, &lock.id, &[8; 32]).await,
        Err(Error::Invalid(_))
    ));
    let carol = party(&net, 3).await;
    assert!(matches!(
        carol.claim(HUB, &lock.id, &PREIMAGE).await,
        Err(Error::PaysNothing)
    ));
    assert_eq!(
        bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap().amount,
        Msat::sats(4)
    );
}

/// The notes a settled lock issues, shown with their evidence cut short
/// or with a false issuance proof, are taken by
/// neither payee nor payer: nothing is kept, the lock stands as it was,
/// and asked again for the hub's true issuances each takes its own, as
/// on a lock never tampered with.
#[tokio::test]
async fn a_locks_issuances_with_missing_or_false_evidence_are_never_taken() {
    let changes: [Option<net::Tamper>; 3] =
        [None, Some(net::evidence_missing), Some(net::evidence_false)];
    for change in changes {
        let (net, alice, bob) = parties().await;
        let tamper = |path| {
            if let Some(change) = change {
                net.fail(path, Fault::Tampered(change));
            }
        };
        let paid = alice
            .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
            .await
            .unwrap();
        tamper(licash_api::SETTLE);
        let claimed = bob.claim(HUB, &paid.id, &PREIMAGE).await;
        if change.is_some() {
            assert!(
                matches!(claimed, Err(Error::Unavailable { .. })),
                "{claimed:?}"
            );
            assert_eq!(bob.receipts().unwrap(), []);
            assert_eq!(bob.notes().unwrap(), []);
            assert_eq!(
                bob.claim(HUB, &paid.id, &PREIMAGE).await.unwrap().amount,
                Msat::sats(10)
            );
        } else {
            assert_eq!(claimed.unwrap().amount, Msat::sats(10));
        }
        assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
        // Hers is no change in the pay branch, split off before the lock:
        // nothing of the issuances is for her to take.
        assert_eq!(alice.locks().unwrap()[0].state, LockState::Locked);
        assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
        let followed = alice.follow_lock(&paid.id).await.unwrap();
        assert_eq!(followed.state, LockState::Paid(PREIMAGE));
        assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));

        // A refund, of a lock never paid.
        let refunded = alice
            .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
            .await
            .unwrap();
        net.mine(HUB, 6, None);
        tamper(licash_api::REFUND);
        let followed = alice.follow_lock(&refunded.id).await;
        if change.is_some() {
            assert!(
                matches!(&followed, Err(Error::Pending { reason, .. }) if reason.contains("unavailable")),
                "{followed:?}"
            );
            let lock = alice.locks().unwrap();
            let lock = lock.iter().find(|l| l.id == refunded.id).unwrap();
            assert_eq!(lock.state, LockState::Locked);
            assert_eq!(available(&alice), (Msat::sats(36), Msat::sats(12)));
        }
        let followed = alice.follow_lock(&refunded.id).await.unwrap();
        assert_eq!(followed.state, LockState::Refunded);
        assert_eq!(available(&alice), (Msat::sats(46), Msat::sats(0)));
    }
}

/// A hub that refuses a lock request may hold it, signed: its notes stay
/// the lock's, and the hub voids the request, issuing its refund at once.
#[tokio::test]
async fn a_lock_its_hub_refuses_is_voided_and_its_refund_kept() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let refused = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { problem, .. }) if problem.code == Code::Timing),
        "{refused:?}"
    );
    // The split's fee of 2 and the refund's of 2 are spent: the note of 12
    // is the request's, its refund of 10 hers.
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    let lock = &alice.locks().unwrap()[0];
    assert!(
        matches!(&lock.state, LockState::Voided(reason) if reason.contains("Timing")),
        "{:?}",
        lock.state
    );
    let spent = alice.operation_notes(&lock.id).unwrap().spent;
    assert_eq!(spent.len(), 1);
    assert!(!spent[0].gone, "{:?}", spent[0]);
    // Later steps answer its record, and ask its hub nothing more.
    let asked = net.asked.lock().unwrap().len();
    let followed = alice.follow_lock(&lock.id).await.unwrap();
    assert_eq!(followed.state, lock.state);
    assert_eq!(net.asked.lock().unwrap().len(), asked);
    // Out of the hub's window.
    let refused = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(40))
        .await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
}

#[tokio::test]
async fn a_lock_whose_answer_is_lost_is_taken_on_by_resume() {
    let (net, alice, bob) = parties().await;
    for fault in [Fault::Lost, Fault::Dropped] {
        net.fail(licash_api::LOCK, fault);
        let Err(Error::Pending { id, .. }) = alice
            .lock(HUB, &bob.address(), Msat::sats(4), hash(), None)
            .await
        else {
            panic!("not pending");
        };
        assert_eq!(alice.locks().unwrap()[0].state, LockState::Requested);
        assert!(matches!(alice.abandon(&id), Err(Error::Invalid(_))));
        let resumed = alice.resume().await.unwrap();
        assert_eq!(resumed.locks.len(), 1);
        assert_eq!(
            (resumed.locks[0].id.as_str(), &resumed.locks[0].state),
            (id.as_str(), &LockState::Locked)
        );
        assert_eq!(
            bob.claim(HUB, &id, &PREIMAGE).await.unwrap().amount,
            Msat::sats(4)
        );
        assert_eq!(
            alice.follow_lock(&id).await.unwrap().state,
            LockState::Paid(PREIMAGE)
        );
    }
    assert_eq!(
        available(&alice),
        (Msat::sats(64 - 2 * (4 + 2 + 2)), Msat::sats(0))
    );
}

#[tokio::test]
async fn a_lock_to_its_hub_spends_an_exact_note_and_pays_the_hub_only() {
    let (net, alice, _) = parties().await;
    let hub = alice.hubs().unwrap()[0].1.address;
    let lock = alice
        .lock(HUB, &hub, Msat::sats(10), hash(), None)
        .await
        .unwrap();
    assert_eq!((lock.amount, lock.fee), (Msat::sats(10), Msat::sats(2)));
    // A payment to itself made the note: 10 and its fee of 2, the hub's
    // fee of 2 for it, and the change.
    let sends = alice.sends().unwrap();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].payee, alice.address());
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
    // The hub settles a lock paying it only whenever it learns the
    // preimage, past the lock's expiry too.
    net.mine(HUB, 30, None);
    let id = licash_api::lock_id(&lock.id).unwrap();
    net.hub(HUB).settle(&id, &PREIMAGE).unwrap();
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

#[tokio::test]
async fn an_activation_on_bitcoin_pays_the_lock() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    net.mine(HUB, 1, Some(PREIMAGE));
    net.mine(HUB, 10, None);
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
    // Paid, the lock is claimed past its expiry too.
    assert_eq!(
        bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap().amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn a_preimage_revealed_past_expiry_does_not_pay_the_lock() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    net.mine(HUB, 6, None);
    net.mine(HUB, 1, Some(PREIMAGE));
    let id = licash_api::lock_id(&lock.id).unwrap();
    assert_eq!(net.hub(HUB).locked(&id).unwrap().preimage, Some(PREIMAGE));
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Refunded
    );
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
}

#[tokio::test]
async fn a_payee_sees_what_a_lock_pays_it_before_revealing_anything() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(12))
        .await
        .unwrap();
    let incoming = bob.incoming(HUB, &lock.id).await.unwrap();
    assert_eq!(
        (
            incoming.amount,
            incoming.hash,
            incoming.expiry,
            incoming.height
        ),
        (Msat::sats(10), hash(), 12, 3)
    );
    assert_eq!((incoming.settled, incoming.preimage), (None, None));
    // It pays Alice and Carol nothing: her change was split off.
    let carol = party(&net, 3).await;
    for other in [&alice, &carol] {
        assert!(matches!(
            other.incoming(HUB, &lock.id).await,
            Err(Error::PaysNothing)
        ));
    }
    assert!(matches!(
        bob.incoming(HUB, &"00".repeat(32)).await,
        Err(Error::Refused { problem, .. }) if problem.code == Code::UnknownLock
    ));

    bob.claim(HUB, &lock.id, &PREIMAGE).await.unwrap();
    net.mine(HUB, 1, None);
    let paid = bob.incoming(HUB, &lock.id).await.unwrap();
    assert_eq!(
        (paid.settled, paid.preimage, paid.height),
        (Some(licash_api::Settled::Pay), Some(PREIMAGE), 4)
    );
}

/// A lock its hub never answered for, its signed request kept: once
/// expired at depth, a recovery claims its refund on its own inputs, which
/// her claim's keys authorize, whether or not the hub ever admitted it.
/// Left out where the caller leaves such locks out.
#[tokio::test]
async fn a_recovery_claims_the_refund_of_a_lock_its_hub_never_certified() {
    let (net, alice, bob) = exact_parties().await;
    net.fail(licash_api::LOCK, Fault::Lost);
    let Err(Error::Pending { id, .. }) = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
    else {
        panic!("not pending");
    };
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = |id: [u8; 32]| ClaimSlot {
        id,
        keyset,
        cap: 1_000,
        max: 32,
    };
    let (first, second) = ([7; 32], [8; 32]);
    // Short of its expiry at depth, or such locks left out: none.
    let (notes, refunds) = alice
        .claim_with_locks(&first, &[slot(first)], 8, None, Uncertified::Whole)
        .unwrap();
    assert!(notes.is_empty() && refunds.is_empty());
    let (notes, refunds) = alice
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::No)
        .unwrap();
    assert!(notes.is_empty() && refunds.is_empty());
    let (notes, refunds) = alice
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::Whole)
        .unwrap();
    assert!(notes.is_empty());
    assert_eq!(refunds.len(), 1);
    let refund = &refunds[0];
    assert_eq!(hex::encode(refund.id.as_bytes()), id);
    assert!(matches!(&refund.source, Source::OwnInputs { inputs, .. } if inputs.len() == 1));
    assert_eq!(refund.value, Msat::sats(10));
    // Its items' keys, and its input's.
    assert_eq!(refund.keys.len(), refund.items.len() + 1);
    let input = &refund.source.inputs()[0];
    assert!(refund.keys.iter().any(|(m, _)| m == input));
    let again = alice.claimed_locks(&first, &keyset).unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, refund.id);
    // Taken: no other recovery claims it, nor its input as a note.
    let (notes, none) = alice
        .claim_with_locks(&second, &[slot(second)], 100, None, Uncertified::Whole)
        .unwrap();
    assert!(notes.is_empty() && none.is_empty());
    // Given back: the lock is the wallet's to follow again.
    alice.unclaim_notes(&first).unwrap();
    assert!(alice.claimed_locks(&first, &keyset).unwrap().is_empty());
    assert_eq!(alice.locks().unwrap()[0].state, LockState::Requested);
}

/// A recovery's claim gives up the payments its hub was never asked to
/// sign, to claim their notes: a payment its hub could release is kept.
#[tokio::test]
async fn a_recovery_takes_the_notes_of_a_payment_its_hub_never_signed() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::OFFER, Fault::Lost);
    let Err(Error::Pending { id, .. }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = ClaimSlot {
        id: [7; 32],
        keyset,
        cap: 1_000,
        max: 32,
    };
    let offered = alice.sends().unwrap();
    assert_eq!(offered[0].state, licash_wallet::State::Offered);
    let (notes, locks) = alice
        .claim_with_locks(&slot.id, &[slot], 100, None, Uncertified::Whole)
        .unwrap();
    assert!(locks.is_empty());
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].note.amount(), Msat::sats(64));
    let send = alice.sends().unwrap();
    let send = send.iter().find(|s| s.id == id).unwrap();
    assert!(
        matches!(&send.state, licash_wallet::State::Abandoned(_)),
        "{:?}",
        send.state
    );
}

/// A hub that refuses a lock it admitted cannot make the wallet lose it:
/// its notes stay the lock's, the void answers `admitted`, and the wallet
/// takes the stored certificate and follows the lock to its end.
#[tokio::test]
async fn a_lock_its_hub_refused_but_admitted_is_certified_by_its_void_answer() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    let refused = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Pending { .. })),
        "{refused:?}"
    );
    let id = alice.locks().unwrap()[0].id.clone();
    // Never freed: the split's change and the lock's note.
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
    let followed = alice.follow_lock(&id).await.unwrap();
    assert_eq!(followed.state, LockState::Locked);
    assert_eq!(
        bob.claim(HUB, &id, &PREIMAGE).await.unwrap().amount,
        Msat::sats(10)
    );
    assert_eq!(
        alice.follow_lock(&id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

/// A lock an earlier version gave up on its hub's refusal, while the hub
/// served it, is given up until its hub shows the wallet's own lock spent
/// its notes: then it is the wallet's lock again, followed to its end, its
/// notes not dropped.
#[tokio::test]
async fn a_lock_given_up_by_an_earlier_version_is_taken_on_again_once_shown() {
    let (net, alice, bob) = parties().await;
    net.without_lock_void
        .store(true, std::sync::atomic::Ordering::SeqCst);
    net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    let refused = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    let id = alice.locks().unwrap()[0].id.clone();
    {
        let db = rusqlite::Connection::open(alice._dir.path().join("w.sqlite")).unwrap();
        db.execute_batch(
            "UPDATE locks SET abandoned = 'Timing: refused', refused = NULL;
             UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_kind = 'lock';",
        )
        .unwrap();
    }
    assert!(matches!(
        &alice.locks().unwrap()[0].state,
        LockState::Abandoned(_)
    ));
    assert_eq!(available(&alice), (Msat::sats(62), Msat::sats(0)));
    // Asked of its hub: spent by her own lock, which she takes on again.
    let checked = alice.check().await.unwrap();
    assert_eq!(checked.dropped, Msat::sats(0));
    assert_eq!(alice.locks().unwrap()[0].state, LockState::Requested);
    assert_eq!(available(&alice).0, Msat::sats(50));
    let resumed = alice.resume().await.unwrap();
    assert_eq!(resumed.locks.len(), 1);
    assert_eq!(resumed.locks[0].state, LockState::Locked);
    assert_eq!(
        bob.claim(HUB, &id, &PREIMAGE).await.unwrap().amount,
        Msat::sats(10)
    );
    assert_eq!(
        alice.follow_lock(&id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

/// A lock its hub refused as spending notes spent, while serving it: the
/// spend its hub shows is the lock itself, which is kept, not given up.
#[tokio::test]
async fn a_lock_its_hub_refused_as_spent_by_itself_is_kept() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::LOCK, Fault::Belied(Code::Spent));
    let refused = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Pending { .. })),
        "{refused:?}"
    );
    let id = alice.locks().unwrap()[0].id.clone();
    assert_eq!(alice.locks().unwrap()[0].state, LockState::Requested);
    assert_eq!(available(&alice).0, Msat::sats(50));
    let resumed = alice.resume().await.unwrap();
    assert_eq!(resumed.locks[0].state, LockState::Locked);
    assert_eq!(
        bob.claim(HUB, &id, &PREIMAGE).await.unwrap().amount,
        Msat::sats(10)
    );
    assert_eq!(
        alice.follow_lock(&id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

/// A lock its hub refused while serving it, at a hub that voids no request:
/// its notes stay the lock's, which no payment can spend, and it is never
/// asked of the hub again.
#[tokio::test]
async fn a_lock_refused_while_served_keeps_its_notes_from_a_payment_and_is_not_asked_again() {
    let (net, alice, bob) = exact_parties().await;
    net.without_lock_void
        .store(true, std::sync::atomic::Ordering::SeqCst);
    net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    let refused = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    let id = alice.locks().unwrap()[0].id.clone();
    assert!(matches!(
        alice.locks().unwrap()[0].state,
        LockState::Refused(_)
    ));
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(12)));
    let sent = alice.send(HUB, &bob.address(), Msat::sats(5)).await;
    assert!(matches!(&sent, Err(Error::Insufficient { .. })), "{sent:?}");
    let inputs = alice.operation_notes(&id).unwrap().spent;
    assert_eq!(inputs.len(), 1);
    assert!(!inputs[0].gone, "{:?}", inputs[0]);
    let locks = net
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, _)| u.ends_with("/v1/lock"))
        .count();
    let resumed = alice.resume().await.unwrap();
    assert!(matches!(resumed.locks[0].state, LockState::Refused(_)));
    let after = net
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, _)| u.ends_with("/v1/lock"))
        .count();
    assert_eq!(locks, after);
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(12)));
}

/// A payment signed whose release its hub never answered: a force close
/// claims its notes, its change named beside them should its hub show it
/// released, and takes no more of either for another recovery. Given
/// back, the payment is the wallet's again; finished while claimed, its
/// change stays the recovery's, its notes the payment's.
#[tokio::test]
async fn a_recovery_claims_a_signed_payment_its_hub_never_released() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::RELEASE, Fault::Lost);
    let Err(Error::Pending { id, .. }) = alice.send(HUB, &bob.address(), Msat::sats(10)).await
    else {
        panic!("not pending");
    };
    let state = |alice: &Wallet<Link>| {
        let sends = alice.sends().unwrap();
        sends.iter().find(|s| s.id == id).unwrap().state.clone()
    };
    assert_eq!(state(&alice), licash_wallet::State::Signed);
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = |id: [u8; 32]| ClaimSlot {
        id,
        keyset,
        cap: 1_000,
        max: 32,
    };
    let (first, second) = ([7; 32], [8; 32]);
    // Left out where the caller leaves such payments out.
    let (notes, locks) = alice
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::No)
        .unwrap();
    assert!(notes.is_empty() && locks.is_empty());
    let (notes, locks) = alice
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::Whole)
        .unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].note.amount(), Msat::sats(64));
    assert_eq!(locks.len(), 1);
    let send = &locks[0];
    assert_eq!(hex::encode(send.id.as_bytes()), id);
    let input = notes[0].note.message().clone();
    assert!(matches!(&send.source, Source::Plain { inputs, .. } if *inputs == vec![input]));
    assert_eq!(send.value, Msat::sats(0));
    assert!(!send.items.is_empty() && send.keys.len() == send.items.len());
    assert!(send.items.iter().all(|i| matches!(
        i,
        Item::Pending { branch: Branch::Pay, preimage: None, source, .. } if *source == send.id
    )));
    // Read back as taken; no other recovery takes it.
    assert_eq!(alice.claimed_notes(&first, &keyset).unwrap().len(), 1);
    assert_eq!(alice.claimed_locks(&first, &keyset).unwrap().len(), 1);
    let (notes, none) = alice
        .claim_with_locks(&second, &[slot(second)], 100, None, Uncertified::Whole)
        .unwrap();
    assert!(notes.is_empty() && none.is_empty());

    // Given back: the payment's again, and finished.
    alice.unclaim_notes(&first).unwrap();
    assert!(alice.claimed_locks(&first, &keyset).unwrap().is_empty());
    assert_eq!(available(&alice).0, Msat::sats(0));
    assert_eq!(state(&alice), licash_wallet::State::Signed);
    let (notes, _) = alice
        .claim_with_locks(&first, &[slot(first)], 100, None, Uncertified::Whole)
        .unwrap();
    assert_eq!(notes.len(), 1);
    // Finished while claimed: its change the recovery's.
    alice.resume().await.unwrap();
    assert_eq!(state(&alice), licash_wallet::State::Done);
    assert_eq!(available(&alice).0, Msat::sats(0));
    let claimed = alice.claimed_notes(&first, &keyset).unwrap();
    assert_eq!(
        claimed.iter().map(|n| n.note.amount()).sum::<Msat>(),
        Msat::sats(52)
    );
    assert!(alice.claimed_locks(&first, &keyset).unwrap().is_empty());
    // Given back: its change free, its notes spent.
    alice.unclaim_notes(&first).unwrap();
    assert_eq!(available(&alice), (Msat::sats(52), Msat::sats(0)));
}

fn at_height(net: &Net) -> u32 {
    net.hub(HUB).advertise().unwrap().locks.unwrap().height
}

/// Its payee gives up what a lock pays it, and its payer is refunded at
/// once, less the refund fee, long before the lock expires.
#[tokio::test]
async fn a_payee_releases_a_lock_and_its_payer_is_refunded_at_once() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));

    let release = bob.release_incoming(HUB, &lock.id).await.unwrap();
    assert_eq!(
        release.lock_id().as_bytes(),
        &hex::decode(&lock.id).unwrap()[..]
    );
    assert_eq!(
        bob.release_incoming(HUB, &lock.id).await.unwrap(),
        release,
        "asked again, the same release"
    );

    let refunded = alice
        .refund_released(&lock.id, vec![release.clone()])
        .await
        .unwrap();
    assert!(at_height(&net) < lock.expiry);
    assert_eq!(refunded.state, LockState::Refunded);
    assert_eq!(refunded.cost, Some(Msat::sats(2)));
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    assert_eq!(alice.locks().unwrap()[0].state, LockState::Refunded);

    // Asked again, it is the same refund, kept once.
    let again = alice
        .refund_released(&lock.id, vec![release])
        .await
        .unwrap();
    assert_eq!(again.state, LockState::Refunded);
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Refunded
    );

    // What it gave up it never claims, with the preimage or as owed.
    for claim in [
        bob.claim(HUB, &lock.id, &PREIMAGE).await,
        bob.claim_revealed(HUB, &lock.id, &PREIMAGE).await,
    ] {
        assert!(
            matches!(&claim, Err(Error::Invalid(why)) if why.contains("released")),
            "{claim:?}"
        );
    }
    assert!(bob.owed_locks().unwrap().is_empty());
    assert_eq!(available(&bob), (Msat::sats(0), Msat::sats(0)));
}

/// A release of a lock holds before its refund: the payee that released
/// never claims it, whatever the preimage.
#[tokio::test]
async fn a_lock_released_is_not_claimed_even_before_its_refund() {
    let (_net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    bob.release_incoming(HUB, &lock.id).await.unwrap();
    let claim = bob.claim(HUB, &lock.id, &PREIMAGE).await;
    assert!(matches!(&claim, Err(Error::Invalid(why)) if why.contains("released")));
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );
}

/// The change a lock keeps in its pay branch is its payer's output too: her
/// own release goes with the payee's, which alone do not cover the branch.
#[tokio::test]
async fn a_payers_change_in_a_lock_is_released_by_the_payer_itself() {
    let net = Net::new();
    net.start_per_note(HUB, FEE, 1_000);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 17)).unwrap();
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), Some(8))
        .await
        .unwrap();
    assert_eq!(available(&alice), (Msat::sats(0), Msat::sats(17)));

    let release = bob.release_incoming(HUB, &lock.id).await.unwrap();
    assert_eq!(release.positions().count(), 1);
    // None of the payee's: the branch is not covered, nothing is posted.
    let none = alice.refund_released(&lock.id, vec![]).await;
    assert!(matches!(none, Err(Error::Protocol(_))), "{none:?}");
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );

    let refunded = alice
        .refund_released(&lock.id, vec![release])
        .await
        .unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
    // 17 back less the refund fee of 2 and a sat for its one note.
    assert_eq!(available(&alice), (Msat::sats(14), Msat::sats(0)));
}

/// An output of the lock with the identity of a note the payee held is
/// one a release would void: refused, nothing recorded, the lock claimed
/// as before.
#[tokio::test]
async fn a_lock_whose_output_reuses_a_held_identity_is_not_released() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    // The same owner on another file shows the identity of the output.
    let twin = party(&net, 2).await;
    let release = twin.release_incoming(HUB, &lock.id).await.unwrap();
    let identity = release.identities().next().unwrap().to_bytes();
    let db = rusqlite::Connection::open(bob._dir.path().join("w.sqlite")).unwrap();
    db.execute(
        "INSERT INTO notes (id, keyset, amount, blinding, issuance, proposal, ephemeral,
            branch, position, added_at)
         SELECT ?1, id, 5, zeroblob(32), x'00', x'aa', zeroblob(33), 0, 0, 0 FROM keysets",
        [identity],
    )
    .unwrap();
    let refused = bob.release_incoming(HUB, &lock.id).await;
    assert!(matches!(refused, Err(Error::Reused)), "{refused:?}");
    let recorded: i64 = db
        .query_row("SELECT COUNT(*) FROM lock_releases", [], |r| r.get(0))
        .unwrap();
    assert_eq!(recorded, 0);
}

/// A lock its payee claimed is no longer released, nor refunded on a
/// release; one that pays the wallet nothing is not its to release.
#[tokio::test]
async fn a_lock_paid_or_paying_nothing_is_not_released() {
    let (net, alice, bob) = parties().await;
    let open = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    let paid = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    let carol = party(&net, 3).await;
    assert!(matches!(
        carol.release_incoming(HUB, &open.id).await,
        Err(Error::PaysNothing)
    ));
    let release = bob.release_incoming(HUB, &open.id).await.unwrap();

    bob.claim(HUB, &paid.id, &PREIMAGE).await.unwrap();
    let late = bob.release_incoming(HUB, &paid.id).await;
    assert!(
        matches!(&late, Err(Error::Invalid(why)) if why.contains("settled")),
        "{late:?}"
    );
    assert_eq!(
        alice.follow_lock(&paid.id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
    let refund = alice.refund_released(&paid.id, vec![release]).await;
    assert!(
        matches!(&refund, Err(Error::Invalid(why)) if why.contains("paid")),
        "{refund:?}"
    );
}

/// The hub that answered and was not heard: the payer asks again with the
/// releases, and the hub replays its refund, kept once.
#[tokio::test]
async fn a_refund_on_release_whose_answer_was_lost_is_finished_by_asking_again() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    let release = bob.release_incoming(HUB, &lock.id).await.unwrap();
    net.fail(licash_api::REFUND_RELEASED, Fault::Dropped);
    let lost = alice.refund_released(&lock.id, vec![release.clone()]).await;
    assert!(lost.is_err());
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));

    let refunded = alice
        .refund_released(&lock.id, vec![release])
        .await
        .unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
}

/// A hub that does not name the feature is not asked, and the error says
/// so: its lock waits for the preimage or its expiry as before.
#[tokio::test]
async fn a_hub_without_the_early_refund_is_not_asked_for_it() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock(HUB, &bob.address(), Msat::sats(10), hash(), None)
        .await
        .unwrap();
    let release = bob.release_incoming(HUB, &lock.id).await.unwrap();
    net.without_early_refund
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let refused = alice.refund_released(&lock.id, vec![release]).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("refund-released")),
        "{refused:?}"
    );
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );
}
