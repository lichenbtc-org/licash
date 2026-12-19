//! A payment to the hub for a service, as a holder pays for her setup: a
//! spend of her notes to herself whose public fee is the price, the release
//! of which the wallet keeps.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use licash::spend::ChainProfile;
use licash_api::SpendFee;
use licash_wallet::{Error, State, Wallet};
use net::{Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};

async fn funded(net: &std::sync::Arc<Net>, sats: u64) -> (tempfile::TempDir, Wallet<Link>) {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(&format!("{HUB}/")).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), sats))
        .unwrap();
    (dir, wallet)
}

fn held(wallet: &Wallet<Link>) -> Msat {
    wallet.balance().unwrap().iter().map(|b| b.available).sum()
}

/// A price paid to the hub is the fee of a spend beyond what it owes, which
/// the hub counts: the rest comes back as change, the spend is found again
/// by its key, and its release is the same on every call.
#[tokio::test]
async fn a_price_paid_to_the_hub_is_the_fee_beyond_what_the_spend_owes() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (_dir, wallet) = funded(&net, 100).await;
    let hub = net.hub(HUB);
    let key = [9; 32];
    let price = Msat::sats(20);
    let paid = wallet.pay_hub(HUB, price, key).await.unwrap();
    assert_eq!(held(&wallet), Msat::sats(100 - 20 - 2));
    let sent = wallet.sent_by_key(&key).unwrap().unwrap();
    assert_eq!(
        (sent.id.as_str(), sent.state.clone()),
        (paid.id.as_str(), State::Done)
    );
    assert_eq!(sent.fee, Msat::sats(22));
    assert!(sent.maintenance && sent.paid_hub);
    assert_eq!(sent.payee, wallet.address());
    // Kept with the send: the release of a payment made is found again, as
    // the hub is asked to release it.
    let release = wallet.payment_release(&sent.id).unwrap();
    assert!(!release.witness.0.is_empty());
    assert_eq!(
        wallet.payment_release(&sent.id).unwrap().witness.0,
        release.witness.0
    );
    let (signed, _) = release.decode(|id| hub.keyset(id)).unwrap();
    assert_eq!(signed.proposal().outputs().len(), 1);
    assert_eq!(signed.proposal().fee(), Msat::sats(22));
    assert_eq!(hub.paid_beyond_fee(signed.proposal()).unwrap(), price);
    assert_eq!(wallet.payment(&sent.id).unwrap().signed.0, release.signed.0);
    assert!(matches!(
        wallet.payment_release(&"00".repeat(32)),
        Err(Error::UnknownPayment(_))
    ));
}

/// One payment under a key, ever; and none of nothing.
#[tokio::test]
async fn a_price_is_paid_once_under_a_key_and_never_nothing() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (_dir, wallet) = funded(&net, 100).await;
    let key = [9; 32];
    assert!(matches!(
        wallet.pay_hub(HUB, Msat::ZERO, key).await,
        Err(Error::Invalid(_))
    ));
    assert!(wallet.sent_by_key(&key).unwrap().is_none());
    let paid = wallet.pay_hub(HUB, Msat::sats(5), key).await.unwrap();
    let again = wallet.pay_hub(HUB, Msat::sats(5), key).await;
    assert!(
        matches!(&again, Err(Error::Invalid(why)) if why.contains(&paid.id)),
        "{again:?}"
    );
    assert_eq!(wallet.sends().unwrap().len(), 1);
    assert_eq!(held(&wallet), Msat::sats(100 - 5 - 2));
}

/// Notes that do not cover the price, the hub's due and a note of change
/// pay nothing, not even to leave no change.
#[tokio::test]
async fn notes_short_of_the_price_and_a_change_are_not_spent() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (_dir, wallet) = funded(&net, 100).await;
    for price in [100, 98] {
        let key = [price as u8; 32];
        let refused = wallet.pay_hub(HUB, Msat::sats(price), key).await;
        assert!(
            matches!(refused, Err(Error::Insufficient { .. })),
            "{refused:?}"
        );
        assert!(wallet.sent_by_key(&key).unwrap().is_none());
    }
    assert_eq!(held(&wallet), Msat::sats(100));
    assert!(wallet.sends().unwrap().is_empty());
    wallet.pay_hub(HUB, Msat::sats(97), [1; 32]).await.unwrap();
    assert_eq!(held(&wallet), Msat::sats(1));
}
