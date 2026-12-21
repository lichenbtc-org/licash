//! The ingress lock of a confidential split: one exact note, payments the
//! wallet cannot open, signed only against proofs that verify.

#[allow(dead_code)]
mod net;

use std::sync::Arc;

use licash::{
    address::OwnerKeys,
    crypto::{generator_mul, schnorr_sign, Point, ScalarBytes, Signature},
    spend::ChainProfile,
};
use licash_api::{
    swaps::{
        private::{Client, Deposit},
        SplitPayment,
    },
    Hex, SpendFee,
};
use licash_wallet::{Error, LockState, Msat, PrivateDraft, Wallet};
use net::{Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const SATS: [u64; 3] = [10, 17, 23];

fn client(net: &Net, point: Point) -> Client {
    let info = net.hub(HUB).info();
    let payments: Vec<_> = SATS
        .iter()
        .enumerate()
        .map(|(i, amount)| SplitPayment {
            address: OwnerKeys::from_seed(&[0x50 + i as u8; 32])
                .unwrap()
                .address(),
            amount: *amount,
        })
        .collect();
    Client::new(
        &info.keysets[0],
        info.address,
        point,
        [9; 32],
        10,
        &payments,
    )
    .unwrap()
}

struct Ingress {
    _dir: tempfile::TempDir,
    wallet: Wallet<Link>,
    net: Arc<Net>,
}

async fn ingress(funds: impl FnOnce(Msat) -> Msat) -> Ingress {
    let net = Net::new();
    net.start_per_note(HUB, FEE, 100);
    net.open_point_locks(HUB);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    let fee = net.hub(HUB).info().policy.fees().locking().due(SATS.len());
    let total = Msat::sats(SATS.iter().sum()).saturating_add(fee);
    wallet
        .receive(&net.pay_msat(HUB, &wallet.address(), funds(total)))
        .unwrap();
    Ingress {
        _dir: dir,
        wallet,
        net,
    }
}

fn point(scalar: u8) -> Point {
    let t = ScalarBytes([scalar; 32]).to_nonzero().unwrap();
    Point::from_projective(&generator_mul(&t))
}

fn expiry(net: &Net) -> u32 {
    net.view(HUB).height() + 10
}

async fn draft(i: &Ingress, client: &Client) -> (Deposit, PrivateDraft) {
    let plan = client.plan().clone();
    let draft = i
        .wallet
        .private_draft(HUB, &plan, expiry(&i.net), u32::MAX)
        .await
        .unwrap();
    (plan, draft)
}

#[tokio::test]
async fn a_private_lock_is_recorded_and_certified_by_its_hub() {
    let i = ingress(|total| total).await;
    let client = client(&i.net, point(11));
    let (plan, draft) = draft(&i, &client).await;
    let proof = client.prove(&draft.challenge).unwrap();
    let id = i
        .wallet
        .record_private_lock(HUB, &plan, expiry(&i.net), &draft, &proof)
        .unwrap();
    assert_eq!(id, draft.challenge.proposal().unwrap().id());
    assert_eq!(
        i.wallet
            .record_private_lock(HUB, &plan, expiry(&i.net), &draft, &proof)
            .unwrap(),
        id
    );
    assert!(i.wallet.balance().unwrap()[0].available.is_zero());
    let lock = i
        .wallet
        .follow_lock(&hex::encode(id.as_bytes()))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(lock.amount, Msat::sats(50));
    assert!(i.net.hub(HUB).locked(&id).is_ok());
}

#[tokio::test]
async fn a_private_lock_is_not_signed_against_misplaced_or_foreign_proofs() {
    let i = ingress(|total| total).await;
    let client = client(&i.net, point(11));
    let (plan, draft) = draft(&i, &client).await;
    let proof = client.prove(&draft.challenge).unwrap();
    let at = expiry(&i.net);

    let mut swapped = proof.clone();
    swapped.ranges.swap(0, 1);
    let mut short = proof.clone();
    short.ranges.pop();
    let mut foreign = proof.clone();
    foreign.lock = Hex(vec![1; 32]);
    for bad in [swapped, short, foreign] {
        assert!(i
            .wallet
            .record_private_lock(HUB, &plan, at, &draft, &bad)
            .is_err());
    }
    assert!(i
        .wallet
        .record_private_lock(HUB, &plan, at + 1, &draft, &proof)
        .is_err());
    let other = self::client(&i.net, point(12));
    assert!(i
        .wallet
        .record_private_lock(HUB, other.plan(), at, &draft, &proof)
        .is_err());
    assert!(i.wallet.locks().unwrap().is_empty());
    assert!(!i.wallet.balance().unwrap()[0].available.is_zero());
}

#[tokio::test]
async fn a_private_lock_refuses_a_note_spent_after_its_draft() {
    let i = ingress(|total| total).await;
    let client = client(&i.net, point(11));
    let (plan, draft) = draft(&i, &client).await;
    let proof = client.prove(&draft.challenge).unwrap();
    i.wallet.reshape(HUB, &[Msat::sats(5)]).await.unwrap();
    let kept = i.wallet.balance().unwrap()[0].available;
    let recorded = i
        .wallet
        .record_private_lock(HUB, &plan, expiry(&i.net), &draft, &proof);
    assert!(matches!(recorded, Err(Error::NoteTaken)), "{recorded:?}");
    assert!(i.wallet.locks().unwrap().is_empty());
    assert_eq!(i.wallet.balance().unwrap()[0].available, kept);
}

#[tokio::test]
async fn a_private_lock_refuses_an_extra_millisatoshi_in_its_note() {
    let i = ingress(|total| total.saturating_add(Msat::from_msat(1))).await;
    let client = client(&i.net, point(11));
    let sent = i
        .wallet
        .private_draft(HUB, client.plan(), expiry(&i.net), u32::MAX)
        .await;
    assert!(matches!(sent, Err(Error::Insufficient { .. })), "{sent:?}");
}

#[tokio::test]
async fn a_private_draft_refuses_a_plan_of_another_hub_or_keyset() {
    let i = ingress(|total| total).await;
    let client = client(&i.net, point(11));
    let mut plan = client.plan().clone();
    plan.keyset = Hex(vec![3; 32]);
    plan.signature =
        schnorr_sign(&client.secret().to_scalar().unwrap(), &plan.id().unwrap()).unwrap();
    assert!(matches!(
        i.wallet
            .private_draft(HUB, &plan, expiry(&i.net), u32::MAX)
            .await,
        Err(Error::Invalid(_))
    ));
    let mut plan = client.plan().clone();
    plan.signature = Signature([1; 64]);
    assert!(matches!(
        i.wallet
            .private_draft(HUB, &plan, expiry(&i.net), u32::MAX)
            .await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn a_private_lock_keeps_the_depth_signed_when_it_was_drafted() {
    let i = ingress(|total| total).await;
    *i.net.depth.lock().unwrap() = Some(3);
    let client = client(&i.net, point(11));
    let plan = client.plan().clone();
    let at = expiry(&i.net);
    let draft = i.wallet.private_draft(HUB, &plan, at, 3).await.unwrap();
    let proof = client.prove(&draft.challenge).unwrap();
    let id = i
        .wallet
        .record_private_lock(HUB, &plan, at, &draft, &proof)
        .unwrap();
    assert_eq!(i.wallet.lock_depth(&id).unwrap(), 3);
    for now in [1, 50] {
        *i.net.depth.lock().unwrap() = Some(now);
        i.wallet.add_hub(HUB).await.unwrap();
        assert_eq!(i.wallet.lock_depth(&id).unwrap(), 3);
    }
    let lock = i
        .wallet
        .follow_lock(&hex::encode(id.as_bytes()))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
}

#[tokio::test]
async fn a_private_draft_is_refused_before_anything_is_spent_when_its_hub_asks_deeper() {
    let i = ingress(|total| total.saturating_add(Msat::sats(7))).await;
    let client = client(&i.net, point(11));
    let plan = client.plan().clone();
    let at = expiry(&i.net);
    let before = i.wallet.balance().unwrap()[0].available;
    *i.net.depth.lock().unwrap() = Some(5);
    let asked = i.net.asked.lock().unwrap().len();
    let refused = i.wallet.private_draft(HUB, &plan, at, 2).await;
    let Err(Error::Invalid(why)) = refused else {
        panic!("{refused:?}");
    };
    assert!(
        why.contains(HUB) && why.contains('5') && why.contains('2'),
        "{why}"
    );
    assert_eq!(i.wallet.balance().unwrap()[0].available, before);
    assert!(i.wallet.locks().unwrap().is_empty());
    assert!(i.wallet.sends().unwrap().is_empty());
    let sent = i.net.asked.lock().unwrap()[asked..].to_vec();
    assert!(
        sent.iter().all(|(url, _)| url.ends_with(licash_api::INFO)),
        "{sent:?}"
    );
    let draft = i.wallet.private_draft(HUB, &plan, at, 5).await;
    assert!(draft.is_ok(), "{draft:?}");
}
