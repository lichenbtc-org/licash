//! Point locks: timed locks paid by the scalar of a point, which a payer
//! makes only at a hub naming `point-locks` and a payee claims on trust
//! where no contract of its is at the hub, only as a contract of graph 21
//! or later claims them on Bitcoin where one is.

#[path = "experiments/coinswap.rs"]
mod coinswap;
#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::sync::Arc;

use licash::{
    claim::{Item, OwnTerms, Source},
    crypto::{generator_mul, Point, ScalarBytes},
    spend::{lock_hash, ChainProfile},
};
use licash_api::{Code, SpendFee};
use licash_wallet::{ClaimSlot, Error, LockState, Protection, Uncertified, Wallet};
use net::{Fault, Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const SCALAR: [u8; 32] = [11; 32];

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

fn path(party: &Party) -> std::path::PathBuf {
    party.dir.path().join("w.sqlite")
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

fn point(scalar: &[u8; 32]) -> Point {
    let t = ScalarBytes(*scalar).to_nonzero().unwrap();
    Point::from_projective(&generator_mul(&t))
}

/// What a wallet of contracts of graph 21 says of a point lock, and the
/// chain it sees.
fn protect(wallet: &Wallet<Link>, net: &Net, protection: Protection) {
    wallet.guard_point_locks(Arc::new(move |_| Ok(protection.clone())));
    let view = net.view(HUB);
    wallet.saw_tip(view.height());
    wallet.see_checkpoints(Arc::new(move |height| {
        let checkpoint = view.checkpoint(height);
        Box::pin(async move { Ok(checkpoint) })
    }));
}

/// Alice, holding one note of 64, and Bob, holding nothing, at a hub that
/// reads point locks, Bob's contracts claiming them.
async fn parties() -> (Arc<Net>, Party, Party) {
    let net = Net::new();
    net.start(HUB, FEE);
    net.open_point_locks(HUB);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    protect(&bob, &net, Protection::Claimable);
    (net, alice, bob)
}

fn available(wallet: &Wallet<Link>) -> (Msat, Msat) {
    let balance = wallet.balance().unwrap();
    (balance[0].available, balance[0].pending)
}

fn revealed(net: &Net, id: &str) -> Option<[u8; 32]> {
    let id = licash_api::lock_id(id).unwrap();
    net.hub(HUB).locked(&id).unwrap().preimage
}

#[tokio::test]
async fn a_point_lock_pays_its_payee_on_the_scalar_of_its_point() {
    let (net, alice, bob) = parties().await;
    let t = point(&SCALAR);
    let lock = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &t, None)
        .await
        .unwrap();
    assert_eq!(
        (lock.amount, lock.expiry, &lock.state, lock.point, lock.tx),
        (Msat::sats(10), 20, &LockState::Locked, Some(t.0), false)
    );
    assert_eq!(lock.hash, t.x_only());
    assert_eq!(alice.locks().unwrap()[0].point, Some(t.0));

    let incoming = bob.incoming(HUB, &lock.id).await.unwrap();
    assert_eq!(
        (
            incoming.amount,
            incoming.point,
            incoming.hash,
            incoming.expiry
        ),
        (Msat::sats(10), Some(t.0), t.x_only(), 20)
    );

    let received = bob.claim(HUB, &lock.id, &SCALAR).await.unwrap();
    assert_eq!(
        (received.id.as_str(), received.amount),
        (lock.id.as_str(), Msat::sats(10))
    );
    assert_eq!(available(&bob), (Msat::sats(10), Msat::sats(0)));
    assert!(matches!(
        bob.claim(HUB, &lock.id, &SCALAR).await,
        Err(Error::AlreadyReceived)
    ));
    assert_eq!(revealed(&net, &lock.id), Some(SCALAR));
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(SCALAR)
    );
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(0)));
}

#[tokio::test]
async fn a_scalar_not_of_the_point_and_a_preimage_are_refused_before_revealing() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &point(&SCALAR), None)
        .await
        .unwrap();
    for secret in [[8; 32], lock_hash(&SCALAR), [0; 32]] {
        let refused = bob.claim(HUB, &lock.id, &secret).await;
        assert!(
            matches!(&refused, Err(Error::Invalid(why)) if why.contains("scalar")),
            "{refused:?}"
        );
    }
    assert_eq!(revealed(&net, &lock.id), None);
    assert!(bob.owed_locks().unwrap().is_empty());
    assert_eq!(
        bob.claim(HUB, &lock.id, &SCALAR).await.unwrap().amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn a_scalar_pays_no_hash_lock_and_a_preimage_no_point_lock() {
    let (net, alice, bob) = parties().await;
    alice.receive(&net.pay(HUB, &alice.address(), 20)).unwrap();
    let hashed = alice
        .lock(HUB, &bob.address(), Msat::sats(4), lock_hash(&SCALAR), None)
        .await
        .unwrap();
    assert_eq!(hashed.point, None);
    let refused = bob.claim(HUB, &hashed.id, &[8; 32]).await;
    assert!(matches!(&refused, Err(Error::Invalid(why)) if why.contains("preimage")));
    assert_eq!(
        bob.claim(HUB, &hashed.id, &SCALAR).await.unwrap().amount,
        Msat::sats(4)
    );
}

#[tokio::test]
async fn a_hub_without_point_locks_is_made_none() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice.receive(&net.pay(HUB, &alice.address(), 64)).unwrap();
    let refused = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &point(&SCALAR), None)
        .await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("point-locks")),
        "{refused:?}"
    );
    assert!(alice.locks().unwrap().is_empty());
    assert_eq!(available(&alice), (Msat::sats(64), Msat::sats(0)));
}

#[tokio::test]
async fn a_point_lock_is_refused_where_a_contract_of_an_older_graph_is() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &point(&SCALAR), None)
        .await
        .unwrap();
    let carol = party(&net, 3).await;
    let wallet = party(&net, 2).await;
    protect(
        &wallet,
        &net,
        Protection::Unclaimable("contracts of an older graph".into()),
    );
    let refused = wallet.claim(HUB, &lock.id, &SCALAR).await;
    assert!(
        matches!(&refused, Err(Error::Unavailable { reason, .. }) if reason.contains("older graph")),
        "{refused:?}"
    );
    // A guard of hash locks alone is not the point guard.
    carol.guard_reveals(Arc::new(|_| Ok(Protection::Claimable)));
    assert!(matches!(
        carol.claim(HUB, &lock.id, &SCALAR).await,
        Err(Error::PaysNothing)
    ));
    assert_eq!(revealed(&net, &lock.id), None);
    assert!(bob.owed_locks().unwrap().is_empty());

    protect(&bob, &net, Protection::Claimable);
    assert_eq!(
        bob.claim(HUB, &lock.id, &SCALAR).await.unwrap().amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn a_point_lock_is_claimed_on_trust_where_no_contract_is_at_its_hub() {
    let (net, alice, bob) = parties().await;
    for contracts in [None, Some(Protection::NoContract)] {
        let lock = alice
            .lock_point(HUB, &bob.address(), Msat::sats(10), &point(&SCALAR), None)
            .await
            .unwrap();
        let wallet = party(&net, 2).await;
        if let Some(protection) = contracts {
            wallet.guard_point_locks(Arc::new(move |_| Ok(protection.clone())));
        }
        assert_eq!(
            wallet.claim(HUB, &lock.id, &SCALAR).await.unwrap().amount,
            Msat::sats(10)
        );
        assert_eq!(revealed(&net, &lock.id), Some(SCALAR));
    }
}

#[tokio::test]
async fn a_point_lock_of_a_contract_is_claimed_protected() {
    let (net, alice, _) = parties().await;
    let lock = alice
        .lock_point(
            HUB,
            &party(&net, 2).await.address(),
            Msat::sats(10),
            &point(&SCALAR),
            None,
        )
        .await
        .unwrap();
    let wallet = party(&net, 2).await;
    wallet.guard_point_locks(Arc::new(|_| Ok(Protection::Claimable)));
    let refused = wallet.claim(HUB, &lock.id, &SCALAR).await;
    assert!(matches!(&refused, Err(Error::Chain(_))), "{refused:?}");
    assert_eq!(revealed(&net, &lock.id), None);
    protect(&wallet, &net, Protection::Claimable);
    assert_eq!(
        wallet.claim(HUB, &lock.id, &SCALAR).await.unwrap().amount,
        Msat::sats(10)
    );
}

#[tokio::test]
async fn a_point_scalar_is_revealed_only_well_before_expiry() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock_point(
            HUB,
            &bob.address(),
            Msat::sats(10),
            &point(&SCALAR),
            Some(12),
        )
        .await
        .unwrap();
    let refused = bob.claim(HUB, &lock.id, &SCALAR).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("too late")),
        "{refused:?}"
    );
    assert_eq!(revealed(&net, &lock.id), None);
    assert!(bob.owed_locks().unwrap().is_empty());
}

#[tokio::test]
async fn a_point_lock_unpaid_is_refunded_once_expired_at_depth() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock_point(
            HUB,
            &bob.address(),
            Msat::sats(10),
            &point(&SCALAR),
            Some(8),
        )
        .await
        .unwrap();
    net.mine(HUB, 5, None);
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );
    net.mine(HUB, 1, None);
    let refunded = alice.resume().await.unwrap();
    assert_eq!(refunded.locks[0].state, LockState::Refunded);
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    let claim = bob.claim(HUB, &lock.id, &SCALAR).await;
    assert!(
        matches!(&claim, Err(Error::Invalid(why)) if why.contains("too late") || why.contains("refunded"))
    );
    assert_eq!(revealed(&net, &lock.id), None);
}

#[tokio::test]
async fn a_payee_releases_a_point_lock_and_its_payer_is_refunded_at_once() {
    let (net, alice, bob) = parties().await;
    let lock = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &point(&SCALAR), None)
        .await
        .unwrap();
    assert_eq!(available(&alice), (Msat::sats(50), Msat::sats(12)));
    let release = bob.release_incoming(HUB, &lock.id).await.unwrap();
    assert_eq!(
        bob.release_incoming(HUB, &lock.id).await.unwrap(),
        release,
        "asked again, the same release"
    );
    let refunded = alice
        .refund_released(&lock.id, vec![release])
        .await
        .unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
    assert_eq!(refunded.cost, Some(Msat::sats(2)));
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
    let claim = bob.claim(HUB, &lock.id, &SCALAR).await;
    assert!(matches!(&claim, Err(Error::Invalid(why)) if why.contains("released")));
    assert_eq!(revealed(&net, &lock.id), None);
}

/// A claim whose settle never reached the hub records the scalar as owed
/// before it is revealed, as it does a preimage; the wallet, opened again
/// with no contracts told to it, finishes the claim, and a recovery claims
/// the owed lock with the scalar.
#[tokio::test]
async fn a_point_claim_whose_settle_was_lost_is_owed_and_finished_after_a_restart() {
    let (net, alice, bob) = parties().await;
    let t = point(&SCALAR);
    let lock = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &t, Some(20))
        .await
        .unwrap();
    net.fail(licash_api::SETTLE, Fault::Lost);
    assert!(bob.claim(HUB, &lock.id, &SCALAR).await.is_err());
    let owed = bob.owed_locks().unwrap();
    assert_eq!(owed.len(), 1);
    let o = &owed[0];
    assert_eq!(hex::encode(o.id.as_bytes()), lock.id);
    assert_eq!(
        (o.preimage, o.point, o.hash, o.expiry),
        (SCALAR, Some(t.0), t.x_only(), 20)
    );
    assert!(o.anchor.is_some() && o.activated_at.is_none() && !o.claimed);
    assert_eq!(revealed(&net, &lock.id), None);

    let keyset = *net.hub(HUB).info().keysets[0].id();
    let claim = bob.owed_claim(&o.id, &keyset).unwrap().unwrap();
    assert!(!claim.items.is_empty());
    for item in &claim.items {
        assert!(matches!(item, Item::Pending { preimage: Some(p), .. } if *p == SCALAR));
    }

    let bob = {
        let file = path(&bob);
        drop(bob.wallet);
        Wallet::open(&file, Link(net.clone())).unwrap()
    };
    let received = bob.claim(HUB, &lock.id, &SCALAR).await.unwrap();
    assert_eq!(received.amount, Msat::sats(10));
    assert_eq!(revealed(&net, &lock.id), Some(SCALAR));
    assert!(matches!(
        bob.claim(HUB, &lock.id, &SCALAR).await,
        Err(Error::AlreadyReceived)
    ));
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(SCALAR)
    );
}

#[tokio::test]
async fn a_point_lock_its_hub_refused_is_voided_and_its_refund_kept() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::LOCK, Fault::Refused(Code::Invalid));
    let refused = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &point(&SCALAR), None)
        .await;
    assert!(refused.is_err());
    assert!(matches!(
        alice.locks().unwrap()[0].state,
        LockState::Voided(_)
    ));
    // Its refund kept, less the split's fee of 2 and the refund's of 2.
    assert_eq!(available(&alice), (Msat::sats(60), Msat::sats(0)));
}

/// A point lock its hub never answered for: once expired at depth, a recovery
/// claims its refund on its own inputs, of its point terms, as it does a hash
/// lock's.
#[tokio::test]
async fn a_recovery_claims_the_refund_of_a_point_lock_its_hub_never_certified() {
    let (net, alice, bob) = parties().await;
    net.fail(licash_api::LOCK, Fault::Lost);
    let t = point(&SCALAR);
    let Err(Error::Pending { id, .. }) = alice
        .lock_point(HUB, &bob.address(), Msat::sats(10), &t, Some(8))
        .await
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
    let (_, refunds) = alice
        .claim_with_locks(&[7; 32], &[slot], 100, None, Uncertified::Whole)
        .unwrap();
    assert_eq!(refunds.len(), 1);
    let refund = &refunds[0];
    assert_eq!(hex::encode(refund.id.as_bytes()), id);
    assert!(matches!(
        &refund.source,
        Source::OwnInputs { inputs, terms: OwnTerms::Point(terms), .. }
            if inputs.len() == 1 && *terms.point() == t && terms.expiry() == 8
    ));
    assert!(refund.source.terms().is_none() && refund.source.point_terms().is_some());
    assert_eq!(refund.value, Msat::sats(10));
    assert_eq!(refund.keys.len(), refund.items.len() + 1);
    let input = &refund.source.inputs()[0];
    assert!(refund.keys.iter().any(|(m, _)| m == input));
    assert!(refund
        .items
        .iter()
        .all(|item| matches!(item, Item::Pending { .. })));
    assert_eq!(alice.claimed_locks(&[7; 32], &keyset).unwrap().len(), 1);
    alice.unclaim_notes(&[7; 32]).unwrap();
    assert_eq!(alice.locks().unwrap()[0].state, LockState::Requested);
}
