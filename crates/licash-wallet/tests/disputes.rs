//! A wallet keeps the keysets a hub first proved its own, and tells when
//! the hub proves others, to it or to a swap provider: a hub that may be
//! telling its users apart by keyset.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::sync::Arc;

use licash::spend::ChainProfile;
use licash_api::{swaps, Fee, Hex, Info, Pinned, SpendFee};
use licash_wallet::{Error, HubId, Wallet, Witness};
use net::{Link, Net, HUB};

const FLAT: SpendFee = SpendFee {
    base: Msat::sats(2),
};
/// What a provider charges.
const FEE: Fee = Fee {
    base: Msat::sats(2),
    ppm: 0,
};
const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
const PROVIDER: &str = "http://provider.test";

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

/// A wallet of the owner of `[seed; 32]`, of no hub yet.
fn bare(net: &Arc<Net>, seed: u8) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        REGTEST,
        Link(net.clone()),
    )
    .unwrap();
    Party { _dir: dir, wallet }
}

/// A wallet of the owner of `[seed; 32]` that added the hub at [`HUB`].
async fn party(net: &Arc<Net>, seed: u8) -> Party {
    let party = bare(net, seed);
    party.add_hub(HUB).await.unwrap();
    party
}

fn network() -> Arc<Net> {
    let net = Net::new();
    net.start(HUB, FLAT);
    net
}

/// What the hub at [`HUB`] says of itself now.
fn said(net: &Net) -> Info {
    net.hub(HUB).advertise().unwrap()
}

/// A provider's info naming the hub at `address` with `pinned`.
fn provider(address: licash::address::Address, pinned: Option<Pinned>) -> swaps::Info {
    swaps::Info {
        address,
        fee: FEE,
        min: Msat::sats(1),
        max: Msat::sats(1_000),
        margin: 6,
        hubs: vec![swaps::Hub {
            address,
            max: Msat::sats(1_000),
            margin: None,
            takes: None,
            pinned,
        }],
        nostr: None,
        chain: None,
        lightning: None,
        donations: None,
        receive: None,
        deposits: None,
        features: Vec::new(),
    }
}

fn ids(pinned: &Pinned) -> usize {
    pinned.ids().unwrap().len()
}

/// A provider keeping the hub's keysets as the wallet does confirms them;
/// one naming none states nothing; one naming others without the hub's
/// proof is its own word, kept as nothing.
#[tokio::test]
async fn a_provider_confirms_states_nothing_or_speaks_for_itself() {
    let net = network();
    let alice = party(&net, 1).await;
    let info = said(&net);
    let pinned = Pinned::of(&info).unwrap().unwrap();
    let witness = |p: Option<Pinned>| alice.witness(&info, &provider(info.address, p), PROVIDER);

    assert_eq!(witness(Some(pinned.clone())).unwrap(), Witness::Confirmed);
    assert_eq!(witness(None).unwrap(), Witness::NotStated);
    // The same keysets in another order: the same.
    let mut reordered = pinned.clone();
    reordered.keysets.reverse();
    assert_eq!(witness(Some(reordered)).unwrap(), Witness::Confirmed);

    let mut forged = pinned.clone();
    forged.keysets.push(Hex(vec![7; 32]));
    assert_eq!(witness(Some(forged)).unwrap(), Witness::Unproven);
    let mut garbled = pinned.clone();
    garbled.keysets[0].0.pop();
    assert_eq!(witness(Some(garbled)).unwrap(), Witness::Unproven);
    // A provider at another hub only says nothing of this one.
    let other = licash::address::OwnerKeys::from_seed(&[9; 32]).unwrap();
    let elsewhere = provider(other.address(), Some(pinned));
    assert_eq!(
        alice.witness(&info, &elsewhere, PROVIDER).unwrap(),
        Witness::NotStated
    );
    assert!(!alice.disputed(&info.address).unwrap());
    assert!(alice.disputes().unwrap().is_empty());
    alice.payment_code(&[HUB.to_owned()]).unwrap();
}

/// A provider relaying another list the hub proved is the hub's own
/// evidence against it: kept, and the hub used no more to receive or be
/// added, while the notes held there stay spendable.
#[tokio::test]
async fn a_list_the_hub_proved_to_a_provider_disputes_it() {
    let net = network();
    let alice = party(&net, 1).await;
    let bob = party(&net, 2).await;
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    let before = said(&net);
    net.add_keyset(HUB);
    let after = said(&net);
    let relayed = Pinned::of(&after).unwrap().unwrap();
    assert_eq!(ids(&relayed), 2);

    let seen = provider(after.address, Some(relayed.clone()));
    assert_eq!(
        alice.witness(&before, &seen, PROVIDER).unwrap(),
        Witness::Proven
    );
    // Asked again, the same dispute, kept once.
    assert_eq!(
        alice.witness(&before, &seen, PROVIDER).unwrap(),
        Witness::Proven
    );
    assert!(alice.disputed(&before.address).unwrap());
    let disputes = alice.disputes().unwrap();
    assert_eq!(disputes.len(), 1);
    let dispute = &disputes[0];
    assert_eq!(
        (dispute.address, dispute.by.as_str()),
        (before.address, PROVIDER)
    );
    assert_eq!((ids(&dispute.kept), ids(&dispute.other)), (1, 2));
    // Both lists are the hub's, whoever checks them.
    dispute.kept.verify(&before.address, REGTEST).unwrap();
    dispute.other.verify(&before.address, REGTEST).unwrap();

    assert!(matches!(
        alice.payment_code(&[HUB.to_owned()]),
        Err(Error::Disputed { hub }) if hub == HUB
    ));
    assert!(matches!(
        alice.add_hub(HUB).await,
        Err(Error::Disputed { .. })
    ));
    // Spending there goes on, under the keysets the wallet kept.
    alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap();
    let kept = &alice.hubs().unwrap()[0].1;
    assert_eq!(kept.keysets.len(), 1);
    // Another wallet, never told, is not disputing it.
    assert!(!bob.disputed(&before.address).unwrap());
}

/// A hub showing the wallet itself other keysets than it first proved is
/// kept as a dispute when the wallet next hears it: its notes there stay
/// spendable, and the hub is added again no more.
#[tokio::test]
async fn a_hub_showing_the_wallet_other_keysets_is_disputed() {
    let net = network();
    let alice = party(&net, 1).await;
    let bob = party(&net, 2).await;
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    net.add_keyset(HUB);
    let address = said(&net).address;

    // Heard again, as to pay a payee there: what it says kept but for
    // what it signed, its keysets those it first proved, with their proof.
    let raised = SpendFee {
        base: Msat::sats(3),
    };
    *net.stale.lock().unwrap() = Some(raised);
    let heard = alice.visit(HUB, HubId::of(&address)).await.unwrap();
    assert_eq!((heard.keysets.len(), heard.fees.spend), (1, raised));
    let disputes = alice.disputes().unwrap();
    assert_eq!(disputes.len(), 1);
    assert_eq!(disputes[0].by, "hub");
    assert_eq!((ids(&disputes[0].kept), ids(&disputes[0].other)), (1, 2));
    let kept = &alice.hubs().unwrap()[0].1;
    assert_eq!(kept.keysets.len(), 1);
    assert!(kept.proved(REGTEST).unwrap());
    assert_eq!(Pinned::of(kept).unwrap().unwrap(), disputes[0].kept);
    assert!(matches!(
        alice.add_hub(HUB).await,
        Err(Error::Disputed { .. })
    ));
    assert!(alice.payment_code(&[HUB.to_owned()]).is_err());
    // Its fees as it charges them again, refreshed as a payment finds.
    *net.stale.lock().unwrap() = None;
    alice
        .send(HUB, &bob.address(), Msat::sats(10))
        .await
        .unwrap();
}

/// Adding a hub again that shows other keysets than it first proved is
/// refused, the dispute kept.
#[tokio::test]
async fn adding_again_a_hub_of_other_keysets_is_refused() {
    let net = network();
    let alice = party(&net, 1).await;
    net.add_keyset(HUB);
    assert!(matches!(alice.add_hub(HUB).await, Err(Error::Disputed { hub }) if hub == HUB));
    assert_eq!(alice.disputes().unwrap().len(), 1);
    assert_eq!(alice.hubs().unwrap()[0].1.keysets.len(), 1);
}

/// A hub new to the wallet is taken with one keyset only, which all its
/// users share: a list of several could be one for each.
#[tokio::test]
async fn a_new_hub_of_several_keysets_is_not_added() {
    let net = network();
    net.add_keyset(HUB);
    let alice = bare(&net, 1);
    assert!(matches!(
        alice.add_hub(HUB).await,
        Err(Error::Invalid(m)) if m.contains("2 keysets")
    ));
    assert!(alice.hubs().unwrap().is_empty());
    assert!(alice.disputes().unwrap().is_empty());
}

/// Before a hub is added, a provider is compared with what the hub says.
#[tokio::test]
async fn a_hub_not_yet_added_is_compared_with_what_it_says() {
    let net = network();
    let alice = bare(&net, 1);
    let info = alice.hub_info(HUB).await.unwrap();
    let pinned = Pinned::of(&info).unwrap();
    let seen = provider(info.address, pinned);
    assert_eq!(
        alice.witness(&info, &seen, PROVIDER).unwrap(),
        Witness::Confirmed
    );
    let mut unproved = info.clone();
    unproved.proof = None;
    assert!(alice.witness(&unproved, &seen, PROVIDER).is_err());
}

/// Asked of several providers before adding a hub: a stranger naming other
/// keysets on its own word refuses nothing, one relaying another list the
/// hub proved refuses the hub.
#[tokio::test]
async fn providers_asked_before_adding_a_hub_refuse_it_only_with_its_proof() {
    let net = network();
    let alice = bare(&net, 1);
    let before = alice.hub_info(HUB).await.unwrap();
    let pinned = Pinned::of(&before).unwrap().unwrap();
    let mut forged = pinned.clone();
    forged.keysets.push(Hex(vec![7; 32]));
    let naming = |p: Option<Pinned>| provider(before.address, p);
    let asked = [
        ("http://a.test".to_owned(), naming(Some(pinned.clone()))),
        ("http://b.test".to_owned(), naming(None)),
        ("http://c.test".to_owned(), naming(Some(forged))),
    ];
    let witnessed = alice.witnesses(&before, asked).unwrap();
    assert_eq!(witnessed.confirmed, ["http://a.test"]);
    assert_eq!(witnessed.not_stated, ["http://b.test"]);
    assert_eq!(witnessed.unproven, [("http://c.test".to_owned(), false)]);
    assert!(witnessed.refusal(HUB).is_none());
    assert!(licash_wallet::Witnessed::default().refusal(HUB).is_none());

    net.add_keyset(HUB);
    let relayed = Pinned::of(&said(&net)).unwrap();
    let witnessed = alice
        .witnesses(&before, [("http://d.test".to_owned(), naming(relayed))])
        .unwrap();
    assert_eq!(witnessed.proven, ["http://d.test"]);
    assert!(matches!(
        witnessed.refusal(HUB),
        Some(Error::Disputed { hub }) if hub == HUB
    ));
    assert!(alice.disputed(&before.address).unwrap());
    // Not added since, whatever the hub says.
    assert!(matches!(
        alice.add_hub(HUB).await,
        Err(Error::Disputed { .. })
    ));
    assert!(alice.hubs().unwrap().is_empty());
}
