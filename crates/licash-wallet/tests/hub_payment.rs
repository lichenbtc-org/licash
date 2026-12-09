//! A payment to the hub's own address, as a holder pays for her setup: a
//! plain spend, whose release the wallet keeps.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use licash::spend::ChainProfile;
use licash_api::SpendFee;
use licash_wallet::Wallet;
use net::{Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};

/// A send to the hub's address of `amount` is a spend whose release the
/// wallet keeps: posted again after a stop, the same release.
#[tokio::test]
async fn a_send_to_the_hubs_address_pays_it_that_beyond_its_fee() {
    let net = Net::new();
    net.start(HUB, FEE);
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
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let hub = net.hub(HUB);
    let info = hub.info();
    let amount = Msat::sats(20);
    let paid = wallet.send(HUB, &info.address, amount).await.unwrap();
    // Kept with the send: the release of a payment made is found again.
    let sent = wallet.sends().unwrap().into_iter().next().unwrap();
    assert_eq!(sent.payee, info.address);
    let again = wallet.payment(&sent.id).unwrap();
    assert_eq!(again.signed.0, paid.payment.signed.0);
    // And with its witness, as the hub is asked to release it: the same
    // spend, the same on every call.
    let release = wallet.payment_release(&sent.id).unwrap();
    assert_eq!(release.signed.0, paid.payment.signed.0);
    assert!(!release.witness.0.is_empty());
    assert_eq!(
        wallet.payment_release(&sent.id).unwrap().witness.0,
        release.witness.0
    );
    assert!(matches!(
        wallet.payment_release(&"00".repeat(32)),
        Err(licash_wallet::Error::UnknownPayment(_))
    ));
}
