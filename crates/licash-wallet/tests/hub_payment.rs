//! A payment to the hub's own address, as a holder pays for her setup: the
//! hub counts what it pays beyond its fee for the spend.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use licash::spend::ChainProfile;
use licash_api::Fee;
use licash_wallet::Wallet;
use net::{Link, Net, HUB};

const FEE: Fee = Fee {
    base: Msat::sats(2),
    ppm: 0,
};

/// A send to the hub's address of `amount` is a spend paying the hub that
/// much beyond its fee, in the release the wallet keeps: what the hub's
/// payment route counts. Posted again after a stop, the same release.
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
    let keysets = info.keysets.clone();
    let (signed, _) = paid
        .payment
        .release
        .decode(|id| keysets.iter().find(|k| k.id() == id))
        .unwrap();
    let beyond = hub.paid_beyond_fee(signed.proposal()).unwrap();
    assert_eq!(beyond, amount);
    // Kept with the send: the release of a payment made is found again.
    let sent = wallet.sends().unwrap().into_iter().next().unwrap();
    assert_eq!(sent.payee, info.address);
    let again = wallet.payment(&sent.id).unwrap().release;
    assert_eq!(again.signed.0, paid.payment.release.signed.0);
}
