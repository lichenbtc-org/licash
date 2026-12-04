//! A wallet without contracts (a phone) exporting its notes at a hub to
//! another of its owner's, paired (a laptop with contracts), for that
//! wallet's recoveries to claim: the hub frozen on the phone meanwhile.

#[allow(dead_code)]
mod net;

use std::sync::Arc;

use licash::spend::{lock_hash, ChainProfile};
use licash_api::Fee;
use licash_wallet::{ClaimSlot, Error, Msat, Pairing, Wallet};
use net::{Fault, Link, Net, HUB};

const FEE: Fee = Fee {
    base: Msat::sats(2),
    ppm: 0,
};
const OTHER: &str = "http://other.test";
const ID: [u8; 32] = [7; 32];

struct Party {
    _dir: tempfile::TempDir,
    wallet: Wallet<Link>,
    keyset: [u8; 32],
}

async fn party(net: &Arc<Net>, seed: u8, amounts: &[u64]) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(&format!("{HUB}/")).await.unwrap();
    for amount in amounts {
        wallet
            .receive(&net.pay(HUB, &wallet.address(), *amount))
            .unwrap();
    }
    let keyset = *net.hub(HUB).info().keysets[0].id();
    Party {
        _dir: dir,
        wallet,
        keyset,
    }
}

fn available_at(wallet: &Wallet<Link>, hub: &str) -> Msat {
    (wallet.balance().unwrap().iter())
        .filter(|b| b.hub == hub)
        .map(|b| b.available)
        .sum()
}

fn exported(result: &Result<impl std::fmt::Debug, Error>) -> bool {
    matches!(result, Err(Error::Invalid(m)) if m.contains("exported"))
}

fn slot(p: &Party, cap: u64) -> ClaimSlot {
    ClaimSlot {
        id: ID,
        keyset: p.keyset,
        cap,
        max: 32,
    }
}

#[tokio::test]
async fn a_phone_s_notes_at_a_hub_go_to_a_paired_laptop_and_stay_frozen_until_unfrozen() {
    let net = Net::new();
    net.start(HUB, FEE);
    net.start(OTHER, FEE);
    let phone = party(&net, 3, &[100]).await;
    let laptop = party(&net, 1, &[4]).await;
    let payee = party(&net, 2, &[]).await;
    let (p, l) = (&phone.wallet, &laptop.wallet);
    p.add_hub(&format!("{OTHER}/")).await.unwrap();
    p.receive(&net.pay(OTHER, &p.address(), 50)).unwrap();
    // A payment stuck on the hub: its lock's refund goes with the notes.
    p.lock(
        HUB,
        &payee.wallet.address(),
        Msat::sats(10),
        lock_hash(&[7; 32]),
        Some(8),
    )
    .await
    .unwrap();
    let at_hub = available_at(p, HUB);
    assert!(at_hub > Msat::ZERO);
    assert!(p.exported_hubs().unwrap().is_empty());

    // Each pairing of its own, read back from its code.
    let pairing = l.pairing().unwrap();
    assert_ne!(l.pairing().unwrap(), pairing);
    let code = pairing.code();
    assert_eq!(Pairing::parse(&code).unwrap(), pairing);
    assert!(p.export_hub("http://unknown.test", &pairing).is_err());

    let sealed = p.export_hub(HUB, &Pairing::parse(&code).unwrap()).unwrap();
    assert_eq!((sealed.amount, sealed.locks), (at_hub, 1));
    let imported = l.import_notes(&sealed.sealed).unwrap();
    assert_eq!(
        (
            imported.added,
            imported.amount,
            imported.locks,
            imported.unknown
        ),
        (sealed.notes, sealed.amount, 1, 0)
    );
    assert_eq!(imported.source, hex::encode(pairing.source));
    let listed = p.exported_hubs().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].hub.as_str(), listed[0].pairing), (HUB, pairing));

    // Frozen: none of its notes there is handed to the hub, nor claimed by
    // a recovery of the phone's own; the other hub's are spent as ever.
    let to = payee.wallet.address();
    assert!(exported(&p.send(HUB, &to, Msat::sats(5)).await));
    assert!(exported(
        &p.lock(HUB, &to, Msat::sats(5), lock_hash(&[8; 32]), Some(8))
            .await
    ));
    p.send(OTHER, &to, Msat::sats(5)).await.unwrap();
    let slots = [slot(&phone, 1_000)];
    assert_eq!(p.recoverable(&slots, 1_000, None).unwrap()[&ID], 0);

    // Received there all the same, and exported again to the same
    // pairing only: what is new is added.
    p.receive(&net.pay(HUB, &p.address(), 20)).unwrap();
    // Nothing unlinked, renewed or remade there by itself, quietly: the
    // other hub's notes unlinked first, no unlink is asked at all.
    p.unlink().await.unwrap();
    net.fail(licash_api::UNLINK, Fault::Lost);
    assert_eq!(p.unlink().await.unwrap(), 0);
    assert_eq!(p.maintain_notes().await.unwrap(), 0);
    assert_eq!(available_at(p, HUB), at_hub + Msat::sats(20));
    assert!(exported(&p.export_hub(HUB, &l.pairing().unwrap())));
    let again = p.export_hub(HUB, &pairing).unwrap();
    assert_eq!(again.amount, at_hub + Msat::sats(20));
    let more = l.import_notes(&again.sealed).unwrap();
    assert_eq!(
        (more.amount, more.known),
        (Msat::sats(20), sealed.notes + 1)
    );

    // The laptop's recovery claims them, past its own notes.
    let filled = l.claim_imported(&ID, &laptop.keyset, 1_000, 31).unwrap();
    let claimed: Msat = filled.iter().map(|n| n.note.message().denomination()).sum();
    assert_eq!(claimed, at_hub + Msat::sats(20));
    assert_eq!(l.unclaim_notes(&ID).unwrap(), filled.len());

    // Undone: forgotten on the laptop, then unfrozen on the phone.
    assert!(l.discard_imported(&imported.source).unwrap() > 0);
    assert!(p.unfreeze_hub(&format!("{HUB}/")).unwrap());
    assert!(!p.unfreeze_hub(HUB).unwrap());
    assert!(p.exported_hubs().unwrap().is_empty());
    // Its linked notes there unlinked again, the first ask lost.
    assert!(p.unlink().await.is_err());
    assert!(p.unlink().await.unwrap() > 0);
    p.send(HUB, &to, Msat::sats(5)).await.unwrap();
    assert!(p.recoverable(&slots, 1_000, None).unwrap()[&ID] > 0);
}

/// Cold storage withdraws from a hub the wallet spends at: never from one
/// frozen, however much it holds there, nor counting what it holds there.
#[tokio::test]
async fn cold_storage_withdraws_from_no_hub_frozen() {
    use bitcoin::bip32::{Xpriv, Xpub};
    use licash_wallet::{ColdRules, ColdScript};
    let net = Net::new();
    net.start(HUB, FEE);
    net.start(OTHER, FEE);
    let phone = party(&net, 3, &[100]).await;
    let laptop = party(&net, 1, &[]).await;
    let p = &phone.wallet;
    p.add_hub(&format!("{OTHER}/")).await.unwrap();
    p.receive(&net.pay(OTHER, &p.address(), 50)).unwrap();
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let master = Xpriv::new_master(bitcoin::NetworkKind::Test, &[0xc0; 32]).unwrap();
    let tpub = Xpub::from_priv(&secp, &master).to_string();
    let rules = ColdRules {
        threshold: 30,
        keep: 0,
        max_fee_percent: 10.0,
    };
    p.set_cold(&tpub, Some(ColdScript::Wpkh), rules, 0).unwrap();
    // Thawed, from the hub holding the most.
    let due = p.cold_due().unwrap().expect("due past 30");
    assert!(due.from.starts_with(HUB), "{due:?}");

    p.export_hub(HUB, &laptop.wallet.pairing().unwrap())
        .unwrap();
    let due = p.cold_due().unwrap().expect("due past 30 at the other hub");
    assert!(due.from.starts_with(OTHER), "{due:?}");
    assert!(due.amount <= 50, "{due:?}");
}
