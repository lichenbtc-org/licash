//! Dust donations to a hub: what a wallet holds that paying to a code could
//! not deliver, given to the hub as a spend that pays it all as the fee.

#[allow(dead_code)]
mod net;

use licash::spend::ChainProfile;
use licash_api::{Fees, SpendFee, DUST_DONATION_MOST};
use licash_wallet::{Error, HubDust, Msat, State, Wallet};
use net::{Link, Net, HUB};
use std::sync::Arc;

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};

async fn wallet_at(net: &Arc<Net>, seed: u8) -> (Wallet<Link>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(&format!("{HUB}/")).await.unwrap();
    (wallet, dir)
}

fn held(wallet: &Wallet<Link>) -> Msat {
    wallet.balance().unwrap()[0].available
}

fn dust(wallet: &Wallet<Link>) -> Vec<Msat> {
    wallet
        .hub_dust()
        .unwrap()
        .into_iter()
        .map(|d| d.amount)
        .collect()
}

#[tokio::test]
async fn a_remainder_paying_a_code_would_not_deliver_is_donated_to_the_hub_as_its_fee() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, _a) = wallet_at(&net, 1).await;
    let (bob, _b) = wallet_at(&net, 2).await;
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    assert!(alice.hub_dust().unwrap().is_empty());

    alice
        .send(HUB, &bob.address(), Msat::sats(97))
        .await
        .unwrap();
    assert_eq!(held(&alice), Msat::sats(1));
    let url = alice.hubs().unwrap()[0].0.clone();
    assert_eq!(
        alice.hub_dust().unwrap(),
        [HubDust {
            hub: url,
            amount: Msat::sats(1)
        }]
    );
    let income = net.income(HUB);

    let sends = alice.sends().unwrap().len();
    let stale = alice.donate_dust(HUB, Msat::sats(2)).await;
    assert!(matches!(stale, Err(Error::Invalid(_))), "{stale:?}");
    assert_eq!(held(&alice), Msat::sats(1));
    assert_eq!(alice.sends().unwrap().len(), sends);
    assert_eq!(net.income(HUB), income);

    let ids = alice.donate_dust(HUB, Msat::sats(1)).await.unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(held(&alice), Msat::ZERO);
    let sent = alice.sends().unwrap().into_iter().next().unwrap();
    assert_eq!(sent.id, ids[0]);
    assert_eq!(sent.state, State::Done);
    assert!(sent.dust_donation);
    assert!(!sent.maintenance);
    assert_eq!(sent.amount, Msat::ZERO);
    assert_eq!(sent.fee, Msat::sats(1));
    assert_eq!(sent.payee, net.hub(HUB).info().address);
    assert_eq!(net.income(HUB), income + Msat::sats(1));
    assert!(alice.hub_dust().unwrap().is_empty());
    let earlier = alice.sends().unwrap().pop().unwrap();
    assert!(!earlier.dust_donation);
    let again = alice.donate_dust(HUB, Msat::sats(1)).await;
    assert!(matches!(again, Err(Error::Invalid(_))), "{again:?}");
}

#[tokio::test]
async fn several_notes_of_dust_are_donated_together() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, _a) = wallet_at(&net, 1).await;
    for _ in 0..3 {
        alice
            .receive(&net.pay_msat(HUB, &alice.address(), Msat::from_msat(500)))
            .unwrap();
    }
    assert_eq!(dust(&alice), [Msat::from_msat(1500)]);
    let income = net.income(HUB);
    let ids = alice.donate_dust(HUB, Msat::from_msat(1500)).await.unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(held(&alice), Msat::ZERO);
    assert_eq!(net.income(HUB), income + Msat::from_msat(1500));
}

#[tokio::test]
async fn a_balance_paying_a_code_could_deliver_from_is_not_dust() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, _a) = wallet_at(&net, 1).await;
    alice
        .receive(&net.pay_msat(HUB, &alice.address(), Msat::sats(2)))
        .unwrap();
    assert_eq!(dust(&alice), [Msat::sats(2)]);
    alice
        .receive(&net.pay_msat(HUB, &alice.address(), Msat::from_msat(1)))
        .unwrap();
    assert!(alice.hub_dust().unwrap().is_empty());
    let refused = alice
        .donate_dust(HUB, Msat::sats(2) + Msat::from_msat(1))
        .await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    assert_eq!(held(&alice), Msat::sats(2) + Msat::from_msat(1));
    assert!(alice.sends().unwrap().is_empty());
}

#[tokio::test]
async fn no_more_than_the_most_dust_is_offered_whatever_the_fee() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(20),
        },
    );
    let (alice, _a) = wallet_at(&net, 1).await;
    alice
        .receive(&net.pay_msat(HUB, &alice.address(), DUST_DONATION_MOST))
        .unwrap();
    assert_eq!(dust(&alice), [DUST_DONATION_MOST]);
    alice
        .receive(&net.pay_msat(HUB, &alice.address(), Msat::from_msat(1)))
        .unwrap();
    assert!(alice.hub_dust().unwrap().is_empty());
}

#[tokio::test]
async fn a_hub_charging_more_than_agreed_is_offered_no_dust() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, _a) = wallet_at(&net, 1).await;
    alice
        .receive(&net.pay_msat(HUB, &alice.address(), Msat::from_msat(500)))
        .unwrap();
    let charged = alice.hubs().unwrap()[0].1.fees;
    let agreed = Fees {
        spend: SpendFee {
            base: Msat::sats(1),
        },
        ..charged
    };
    alice.set_fee_ceilings(HUB, Some(agreed)).unwrap();
    assert!(alice.hub_dust().unwrap().is_empty());
    let refused = alice.donate_dust(HUB, Msat::from_msat(500)).await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    alice.set_fee_ceilings(HUB, Some(charged)).unwrap();
    assert_eq!(dust(&alice), [Msat::from_msat(500)]);
}
