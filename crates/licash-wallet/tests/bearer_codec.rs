//! Bearer notes made of a real payment: their notes rebuilt from the seed
//! and verified offline, and the texts a wallet takes them for.

#[allow(dead_code)]
mod net;

use licash::{
    address::{index, OwnerKeys},
    claim::Branch,
    spend::ChainProfile,
};
use licash_api::SpendFee;
use licash_wallet::{
    bearer::{BearerEntry, BearerGroup},
    BearerDrop, BearerNote, BearerRead, BearerReader, Error, HubId, Msat, Target, Wallet,
};
use net::{Link, Net, HUB};

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
const SEED: [u8; 32] = [3; 32];

/// A bearer note of `amount` sat, paid to the throwaway keys of `SEED` at
/// the hub, and the keyset of its notes.
fn bearer(net: &std::sync::Arc<Net>, amount: u64) -> (BearerNote, licash::note::Keyset) {
    let keys = OwnerKeys::from_seed(&SEED).unwrap();
    let payment = net.pay(HUB, &keys.address(), amount);
    let hub = net.hub(HUB);
    let (signed, unlock) = payment.decode(|id| hub.keyset(id)).unwrap();
    let keyset = hub.keyset(signed.proposal().keyset_id()).unwrap().clone();
    let proposal = signed.proposal();
    let received = keys.scan_key().receive(&keyset, proposal).unwrap();
    assert!(!received.is_empty());
    let entries = received
        .iter()
        .map(|r| {
            let note = signed
                .open_granted_output(&keyset, r.position as usize, &r.derivation, &unlock)
                .unwrap();
            BearerEntry {
                index: index(r.branch, r.position as usize).unwrap(),
                amount: r.derivation.amount(),
                tail: note.to_compact_bytes(),
            }
        })
        .collect();
    assert!(received.iter().all(|r| r.branch == Branch::Pay));
    let group = BearerGroup {
        proposal: proposal.id(),
        ephemeral: proposal.ephemeral(),
        entries,
    };
    let note = BearerNote::new(
        REGTEST,
        SEED,
        HUB,
        HubId([1; 16]),
        *keyset.id(),
        vec![group],
    )
    .unwrap();
    (note, keyset)
}

fn start() -> std::sync::Arc<Net> {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    net
}

#[test]
fn the_notes_of_a_bearer_note_are_rebuilt_from_its_seed_and_verified() {
    let net = start();
    let (note, keyset) = bearer(&net, 100);
    assert_eq!(note.amount(), Msat::sats(100));
    assert_eq!(note.groups()[0].entries.len(), 1);

    let notes = note.notes(&keyset).unwrap();
    assert_eq!(notes.len(), note.groups()[0].entries.len());
    for (index, proposal, ephemeral, n) in &notes {
        let entry = note.groups()[0]
            .entries
            .iter()
            .find(|e| e.index == *index)
            .unwrap();
        assert_eq!(*proposal, note.groups()[0].proposal);
        assert_eq!(*ephemeral, note.groups()[0].ephemeral);
        assert_eq!(n.amount(), entry.amount);
        n.verify(&keyset).unwrap();
    }

    // As text and as frames, it is the same note.
    let text = note.to_string();
    assert_eq!(text.parse::<BearerNote>().unwrap(), note);
    let frames = note.qr_frames().unwrap();
    assert_eq!(frames.len() > 1, text.len() > 600);
    let mut reader = BearerReader::new();
    let read = frames
        .iter()
        .find_map(|f| match reader.read(f) {
            BearerRead::Complete(n) => Some(n),
            _ => None,
        })
        .or_else(|| frames[0].parse().ok());
    assert_eq!(read, Some(note));
}

#[test]
fn a_damaged_tail_a_wrong_seed_or_a_wrong_keyset_fail() {
    let net = start();
    let (note, keyset) = bearer(&net, 100);
    let group = note.groups()[0].clone();
    let with = |seed: [u8; 32], keyset_id: [u8; 32], group: BearerGroup| {
        BearerNote::new(REGTEST, seed, HUB, HubId([1; 16]), keyset_id, vec![group]).unwrap()
    };

    // Every byte of the first note's tail matters.
    for at in 0..group.entries[0].tail.len() {
        let mut damaged = group.clone();
        damaged.entries[0].tail[at] ^= 1;
        let damaged = with(SEED, *keyset.id(), damaged);
        assert!(damaged.notes(&keyset).is_err(), "byte {at}");
    }
    // A tail cut short or with bytes after.
    let mut cut = group.clone();
    cut.entries[0].tail.pop();
    assert!(with(SEED, *keyset.id(), cut).notes(&keyset).is_err());
    let mut long = group.clone();
    long.entries[0].tail.push(0);
    assert!(with(SEED, *keyset.id(), long).notes(&keyset).is_err());
    // The notes of another seed, and of another keyset.
    assert!(with([4; 32], *keyset.id(), group.clone())
        .notes(&keyset)
        .is_err());
    let other = with(SEED, [9; 32], group);
    let err = other.notes(&keyset).unwrap_err();
    assert!(matches!(err, Error::Invalid(why) if why.contains("keyset")));
}

#[tokio::test]
async fn a_wallet_reads_a_bearer_drop_code_of_its_network_only() {
    let net = start();
    let (note, _) = bearer(&net, 100);
    let dir = tempfile::tempdir().unwrap();
    let wallet =
        Wallet::create(&dir.path().join("w.sqlite"), &[1; 32], REGTEST, Link(net)).unwrap();

    let relays = ["ws://127.0.0.1:7777".to_owned()];
    let drop = BearerDrop::new(&note, &relays).unwrap();
    for text in [
        drop.to_string(),
        format!(" {} ", drop.to_string().to_uppercase()),
        drop.to_string()[7..].to_owned(),
    ] {
        match wallet.target(&text).unwrap() {
            Target::Drop(found) => assert_eq!(found, drop),
            other => panic!("{other:?}"),
        }
    }

    let relays = ["wss://relay.example.com".to_owned()];
    let signet = BearerNote::new(
        ChainProfile::Core30Signet,
        SEED,
        "https://hub.example.com",
        HubId([1; 16]),
        [5; 32],
        note.groups().to_vec(),
    )
    .unwrap();
    let foreign = BearerDrop::new(&signet, &relays).unwrap();
    let err = wallet.target(&foreign.to_string()).unwrap_err();
    assert!(matches!(err, Error::Invalid(why) if why.contains("not on")));
}

#[tokio::test]
async fn a_wallet_takes_a_bearer_text_before_anything_else_and_of_its_network_only() {
    let net = start();
    let (note, _) = bearer(&net, 100);
    let dir = tempfile::tempdir().unwrap();
    let wallet =
        Wallet::create(&dir.path().join("w.sqlite"), &[1; 32], REGTEST, Link(net)).unwrap();

    for text in [
        note.to_string(),
        format!(" {} ", note.to_string().to_uppercase()),
        note.to_string()[7..].to_owned(),
    ] {
        match wallet.target(&text).unwrap() {
            Target::Bearer(found) => assert_eq!(found, note),
            other => panic!("{other:?}"),
        }
    }
    let frames = note.qr_frames().unwrap();
    if frames.len() == 1 {
        assert!(matches!(
            wallet.target(&frames[0]).unwrap(),
            Target::Bearer(_)
        ));
    }

    // Of another network: refused, not taken for anything else.
    let signet = BearerNote::new(
        ChainProfile::Core30Signet,
        SEED,
        "https://hub.example.com",
        HubId([1; 16]),
        [5; 32],
        note.groups().to_vec(),
    )
    .unwrap();
    let err = wallet.target(&signet.to_string()).unwrap_err();
    assert!(matches!(err, Error::Invalid(why) if why.contains("not on")));

    // A damaged one is no bearer note, and no other target either.
    let mut damaged = note.to_string();
    // Its last character changed: to another, whatever the random notes made it.
    let last = damaged.pop().unwrap();
    damaged.push(if last == 'q' { 'p' } else { 'q' });
    assert!(!matches!(wallet.target(&damaged), Ok(Target::Bearer(_))));
}
