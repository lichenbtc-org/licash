//! Notes of a bridge exported to its owner's wallet, for her recoveries
//! to claim within what her own notes leave of a contract's cap.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::{collections::HashSet, sync::Arc};

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    ChaCha20Poly1305, Key, Nonce,
};
use k256::Scalar;
use licash::{
    claim::Source,
    crypto::{generator_mul, random_scalar, tagged_hash, x_only_pub, Point},
    spend::{lock_hash, ChainProfile},
};
use licash_api::{bridge::Info, SpendFee};
use licash_wallet::{ClaimNote, ClaimSlot, Error, LockClaim, LockState, Uncertified, Wallet};
use net::{Fault, Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const ID: [u8; 32] = [7; 32];
/// The Nostr key of the bridge exporting.
const SOURCE: [u8; 32] = [0x42; 32];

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

fn available(wallet: &Wallet<Link>) -> Msat {
    wallet.balance().unwrap().iter().map(|b| b.available).sum()
}

/// The wallet's key at the bridge answering as [`SOURCE`].
fn key_at_bridge(wallet: &Wallet<Link>) -> [u8; 32] {
    let info: Info = serde_json::from_value(serde_json::json!({
        "network": "regtest",
        "hub": HUB,
        "nostr": hex::encode(SOURCE),
        "relays": [],
        "open": false,
        "receive_fee": { "base_msat": 1000, "ppm": 0 },
    }))
    .unwrap();
    let mut key = [0; 32];
    hex::decode_to_slice(wallet.bridge_key(&info).unwrap(), &mut key).unwrap();
    key
}

fn amounts(notes: &[ClaimNote]) -> Vec<Msat> {
    notes.iter().map(|n| n.note.amount()).collect()
}

fn slot(p: &Party, id: [u8; 32], cap: u64) -> ClaimSlot {
    ClaimSlot {
        id,
        keyset: p.keyset,
        cap,
        max: 32,
    }
}

#[tokio::test]
async fn a_bridge_s_notes_fill_what_her_own_leave_of_a_claim() {
    let net = Net::new();
    net.start(HUB, FEE);
    // The bridge holds 64 + 32 + 4; she holds 4 of her own.
    let bridge = party(&net, 3, &[64, 32, 4]).await;
    let her = party(&net, 1, &[4]).await;
    let w = &her.wallet;
    // Nothing imported yet: nothing to claim of it.
    assert!(w.imported_notes().unwrap().is_empty());
    assert!(w
        .claim_imported(&ID, &her.keyset, 50, 32)
        .unwrap()
        .is_empty());

    let sealed = bridge
        .wallet
        .export_notes(&SOURCE, &key_at_bridge(w))
        .unwrap();
    assert_eq!((sealed.notes, sealed.amount), (3, Msat::sats(100)));
    // Of no lock: of the format of notes alone.
    assert_eq!(
        (sealed.sealed[0], sealed.locks, sealed.locked),
        (3, 0, Msat::sats(0))
    );
    // Sealed to her key there: no other wallet opens it, nor a copy cut.
    let other = party(&net, 2, &[]).await;
    let refused = other.wallet.import_notes(&sealed.sealed);
    assert!(
        matches!(&refused, Err(Error::Invalid(m)) if m.contains("another")),
        "{refused:?}"
    );
    let mut cut = sealed.sealed.clone();
    *cut.last_mut().unwrap() ^= 1;
    assert!(w.import_notes(&cut).is_err());
    assert!(w.imported_notes().unwrap().is_empty());

    let imported = w.import_notes(&sealed.sealed).unwrap();
    assert_eq!(
        (imported.added, imported.amount, imported.unknown),
        (3, Msat::sats(100), 0)
    );
    assert_eq!(imported.source, hex::encode(SOURCE));
    let again = w.import_notes(&sealed.sealed).unwrap();
    assert_eq!((again.added, again.known), (0, 3));
    // Not hers to spend: her balance, and what she shows protected, are
    // her own notes'.
    assert_eq!(available(w), Msat::sats(4));
    let slots = [slot(&her, ID, 50)];
    assert_eq!(w.recoverable(&slots, 0, None).unwrap()[&ID], 4);

    // Hers first, then the imported cover what is left of the cap.
    let own = w.claim_notes(&ID, &slots).unwrap();
    assert_eq!(amounts(&own), [Msat::sats(4)]);
    let filled = w.claim_imported(&ID, &her.keyset, 46, 31).unwrap();
    assert_eq!(amounts(&filled), [Msat::sats(64)]);
    assert!(w
        .claim_imported(&ID, &her.keyset, 46, 31)
        .unwrap()
        .is_empty());
    assert!(matches!(w.claim_notes(&ID, &slots), Err(Error::Invalid(_))));
    let claimed = w.claimed_notes(&ID, &her.keyset).unwrap();
    assert_eq!(amounts(&claimed), [Msat::sats(4), Msat::sats(64)]);
    // Each authorized by its own hold key: the bridge's, of its note.
    let keys = w.hold_keys(&claimed).unwrap();
    let theirs = bridge.wallet.hold_keys(&claimed[1..]).unwrap();
    assert_eq!(keys[1].1 .0, theirs[0].1 .0);
    for (note, (message, key)) in claimed.iter().zip(&keys) {
        assert_eq!(note.note.message(), message);
        assert_eq!(&x_only_pub(&key.to_scalar().unwrap()), message.hold());
    }
    // Another contract takes what is left, not the same.
    let more = w.claim_imported(&[8; 32], &her.keyset, 1_000, 32).unwrap();
    assert_eq!(amounts(&more), [Msat::sats(32), Msat::sats(4)]);

    // Kept while claimed; given back with her own; dropped for good from
    // a claim not owed whole with them.
    assert!(w.discard_imported(&hex::encode(SOURCE)).is_err());
    assert_eq!(w.unclaim_notes(&ID).unwrap(), 2);
    assert_eq!(available(w), Msat::sats(4));
    let dropped = w.void_imported(&[8; 32], "not owed").unwrap();
    assert_eq!(dropped.len(), 2);
    let listed = &w.imported_notes().unwrap()[0];
    assert_eq!(
        (listed.notes, listed.amount, listed.claimed, listed.void),
        (3, Msat::sats(64), 0, 2)
    );
    let last = w.claim_imported(&[9; 32], &her.keyset, 1_000, 32).unwrap();
    assert_eq!(amounts(&last), [Msat::sats(64)]);
    assert_eq!(w.unclaim_notes(&[9; 32]).unwrap(), 1);
    assert_eq!(w.discard_imported(&hex::encode(SOURCE)).unwrap(), 3);
    assert!(w.imported_notes().unwrap().is_empty());
}

/// Discarded once the recoveries claiming some are over: what none claims
/// forgotten, what they claimed kept, theirs and no other's.
#[tokio::test]
async fn a_discard_forgets_what_no_recovery_claims_once_those_that_do_are_over() {
    let net = Net::new();
    net.start(HUB, FEE);
    // The bridge holds 64 + 32 + 4; she holds 4 of her own.
    let bridge = party(&net, 3, &[64, 32, 4]).await;
    let her = party(&net, 1, &[4]).await;
    let w = &her.wallet;
    let source = hex::encode(SOURCE);
    let sealed = bridge
        .wallet
        .export_notes(&SOURCE, &key_at_bridge(w))
        .unwrap();
    w.import_notes(&sealed.sealed).unwrap();
    let slots = [slot(&her, ID, 50)];
    w.claim_notes(&ID, &slots).unwrap();
    let filled = w.claim_imported(&ID, &her.keyset, 46, 31).unwrap();
    assert_eq!(amounts(&filled), [Msat::sats(64)]);

    // Refused, nothing forgotten, while the recovery claiming is not over.
    let listed = || w.imported_notes().unwrap();
    assert!(w.discard_imported(&source).is_err());
    let others = HashSet::from([[8; 32]]);
    assert!(w.discard_imported_over(&source, &others).is_err());
    assert_eq!((listed()[0].notes, listed()[0].claimed), (3, 1));

    let over = HashSet::from([ID, [8; 32]]);
    assert_eq!(w.discard_imported_over(&source, &over).unwrap(), 2);
    let left = &listed()[0];
    assert_eq!(
        (left.notes, left.amount, left.claimed),
        (1, Msat::sats(64), 1)
    );
    let claimed = w.claimed_notes(&ID, &her.keyset).unwrap();
    assert_eq!(amounts(&claimed), [Msat::sats(4), Msat::sats(64)]);
    // No other recovery takes anything of it.
    assert!(w
        .claim_imported(&[9; 32], &her.keyset, 1_000, 32)
        .unwrap()
        .is_empty());
    // Discarded again: nothing more.
    assert_eq!(w.discard_imported_over(&source, &over).unwrap(), 0);
}

fn signed_by_their_keys(locks: &[LockClaim]) {
    for lock in locks {
        for (message, key) in &lock.keys {
            assert_eq!(&x_only_pub(&key.to_scalar().unwrap()), message.hold());
        }
    }
}

/// The refunds of a bridge's locks its hub never settled, a payment stuck
/// on it, exported with its notes: claimed once owed on Bitcoin, each
/// whole within what is left of a claim's cap, and left out once their
/// notes are held otherwise.
#[tokio::test]
async fn a_bridge_s_unsettled_locks_are_exported_and_claimed_once_owed() {
    let net = Net::new();
    net.start(HUB, FEE);
    let bridge = party(&net, 3, &[64, 32, 4]).await;
    let her = party(&net, 1, &[4]).await;
    let payee = party(&net, 2, &[]).await;
    let b = &bridge.wallet;
    let certified = b
        .lock(
            HUB,
            &payee.wallet.address(),
            Msat::sats(10),
            lock_hash(&[7; 32]),
            Some(8),
        )
        .await
        .unwrap();
    net.fail(licash_api::LOCK, Fault::Lost);
    let Err(Error::Pending { id: requested, .. }) = b
        .lock(
            HUB,
            &payee.wallet.address(),
            Msat::sats(2),
            lock_hash(&[8; 32]),
            Some(8),
        )
        .await
    else {
        panic!("not pending");
    };
    let w = &her.wallet;
    let sealed = b.export_notes(&SOURCE, &key_at_bridge(w)).unwrap();
    assert_eq!((sealed.sealed[0], sealed.locks), (4, 2));
    let mut later = sealed.sealed.clone();
    later[0] = 5;
    let refused = w.import_notes(&later);
    assert!(
        matches!(&refused, Err(Error::Invalid(m)) if m.contains("of format 5")),
        "{refused:?}"
    );
    let imported = w.import_notes(&sealed.sealed).unwrap();
    assert_eq!(
        (
            imported.added,
            imported.amount,
            imported.locks,
            imported.locked
        ),
        (sealed.notes, sealed.amount, 2, sealed.locked)
    );
    assert_eq!(
        w.import_notes(&sealed.sealed).unwrap().known,
        sealed.notes + 2
    );
    let listed = &w.imported_notes().unwrap()[0];
    assert_eq!((listed.locks, listed.locked), (2, sealed.locked));
    // Not hers: her balance is her own notes'.
    assert_eq!(available(w), Msat::sats(4));

    // Short of their expiry at depth: owed nothing yet.
    assert!(w
        .claim_imported_locks(&ID, &her.keyset, 8, 1_000, 32)
        .unwrap()
        .is_empty());
    // Each whole or not at all: the smaller alone fits.
    let (_, b_claims) = b
        .claim_with_locks(
            &[1; 32],
            &[slot(&bridge, [1; 32], 1_000)],
            100,
            None,
            Uncertified::Whole,
        )
        .unwrap();
    let smallest = b_claims.iter().map(|l| l.value).min().unwrap();
    b.unclaim_notes(&[1; 32]).unwrap();
    let one = w
        .claim_imported_locks(&ID, &her.keyset, 100, smallest.sat_ceil(), 32)
        .unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].value, smallest);
    let released = w.release_imported_locks(&ID, "not owed").unwrap();
    assert_eq!(released, [one[0].id]);
    assert!(w.claimed_locks(&ID, &her.keyset).unwrap().is_empty());

    let locks = w
        .claim_imported_locks(&ID, &her.keyset, 100, 1_000, 32)
        .unwrap();
    assert_eq!(locks.len(), 2);
    signed_by_their_keys(&locks);
    // As the bridge's recovery would claim them, the certified on its
    // certificate, the other on its own inputs.
    let mut ids: Vec<String> = locks.iter().map(|l| hex::encode(l.id.as_bytes())).collect();
    ids.sort();
    let mut theirs = vec![certified.id.clone(), requested.clone()];
    theirs.sort();
    assert_eq!(ids, theirs);
    for lock in &locks {
        let made = b_claims.iter().find(|l| l.id == lock.id).unwrap();
        assert_eq!((lock.value, lock.keys.len()), (made.value, made.keys.len()));
        let own = matches!(lock.source, Source::OwnInputs { .. });
        assert_eq!(own, hex::encode(lock.id.as_bytes()) == requested);
    }
    // Taken: again, or by another contract, none.
    assert!(w
        .claim_imported_locks(&ID, &her.keyset, 100, 1_000, 32)
        .unwrap()
        .is_empty());
    assert!(w
        .claim_imported_locks(&[8; 32], &her.keyset, 100, 1_000, 32)
        .unwrap()
        .is_empty());
    let mut again: Vec<_> = (w.claimed_locks(&ID, &her.keyset).unwrap())
        .iter()
        .map(|l| l.id)
        .collect();
    again.sort();
    let mut taken: Vec<_> = locks.iter().map(|l| l.id).collect();
    taken.sort();
    assert_eq!(again, taken);
    assert!(w.discard_imported(&hex::encode(SOURCE)).is_err());
    // Its recovery over: the notes none claims forgotten, the locks it
    // claimed kept, guarding their refund's notes still (below).
    let over = HashSet::from([ID]);
    let gone = w.discard_imported_over(&hex::encode(SOURCE), &over);
    assert_eq!(gone.unwrap(), sealed.notes);
    let listed = &w.imported_notes().unwrap()[0];
    assert_eq!((listed.notes, listed.locks), (0, 2));

    // Refunded by its hub once expired at depth: its refund's notes, at
    // the points its claim has, exported as notes. Claimed by no other
    // recovery while the lock's claims them.
    net.mine(HUB, 6, None);
    b.resume().await.unwrap();
    let state = &b.locks().unwrap();
    let refunded = state.iter().find(|l| l.id == certified.id).unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
    let refund_points: Vec<[u8; 64]> = (locks.iter())
        .filter(|l| hex::encode(l.id.as_bytes()) == certified.id)
        .flat_map(|l| l.keys.iter().map(|(m, _)| m.to_bytes()))
        .collect();
    assert!(!refund_points.is_empty());
    let sealed = b.export_notes(&SOURCE, &key_at_bridge(w)).unwrap();
    assert!(w.import_notes(&sealed.sealed).unwrap().added >= refund_points.len());
    let notes = w.claim_imported(&[9; 32], &her.keyset, 1_000, 32).unwrap();
    assert!(!notes.is_empty());
    assert!(notes.iter().all(|n| {
        let y = n.note.message().to_bytes();
        !refund_points.contains(&y)
    }));
    w.unclaim_notes(&[9; 32]).unwrap();

    // Given back with her own: the lock is left out of a claim then, which
    // would have its refund's notes twice.
    w.unclaim_notes(&ID).unwrap();
    assert!(w.claimed_locks(&ID, &her.keyset).unwrap().is_empty());
    let left = w
        .claim_imported_locks(&[10; 32], &her.keyset, 100, 1_000, 32)
        .unwrap();
    assert!(left
        .iter()
        .all(|l| hex::encode(l.id.as_bytes()) != certified.id));
    w.unclaim_notes(&[10; 32]).unwrap();
    // Forgotten whole, locks with notes.
    let forgotten = w.discard_imported(&hex::encode(SOURCE)).unwrap();
    let listed = &w.imported_notes().unwrap();
    assert!(listed.is_empty(), "{forgotten} forgotten, left {listed:?}");
}

const HEADER: usize = 1 + 32 + 32 + 33;

fn export_key(shared: &[u8; 32], ephemeral: &Point, to: &[u8; 32]) -> Key {
    Key::from(tagged_hash(
        "licash/notes/export",
        &[shared, &ephemeral.0, to, &SOURCE],
    ))
}

/// What `export` holds, opened with the `secret` it was sealed to, edited
/// by `edit` and sealed again to `to`: an export no wallet made.
fn reseal(
    export: &[u8],
    secret: &Scalar,
    to: &[u8; 32],
    edit: impl FnOnce(&mut serde_json::Value),
) -> Vec<u8> {
    let public = Point(export[65..HEADER].try_into().unwrap());
    let shared = Point::from_projective(&(public.to_projective().unwrap() * *secret)).x_only();
    let cipher = ChaCha20Poly1305::new(&export_key(&shared, &public, &x_only_pub(secret)));
    let payload = Payload {
        msg: &export[HEADER..],
        aad: &export[..HEADER],
    };
    let plain = cipher.decrypt(&Nonce::default(), payload).unwrap();
    let mut plain: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    edit(&mut plain);
    let plain = serde_json::to_vec(&plain).unwrap();

    let ephemeral = random_scalar();
    let public = Point::from_projective(&generator_mul(&ephemeral));
    let mut lifted = [2u8; 33];
    lifted[1..].copy_from_slice(to);
    let lifted = Point(lifted).to_projective().unwrap();
    let shared = Point::from_projective(&(lifted * ephemeral)).x_only();
    let mut sealed = vec![export[0]];
    sealed.extend(SOURCE);
    sealed.extend(to);
    sealed.extend(public.0);
    let payload = Payload {
        msg: &plain,
        aad: &sealed[..HEADER],
    };
    let body = ChaCha20Poly1305::new(&export_key(&shared, &public, to))
        .encrypt(&Nonce::default(), payload)
        .unwrap();
    sealed.extend(body);
    sealed
}

fn refused(result: Result<licash_wallet::Imported, Error>, why: &str) {
    assert!(
        matches!(&result, Err(Error::Invalid(m)) if m.contains(why)),
        "{result:?}"
    );
}

/// The identity is no export's ephemeral key: refused before its secret
/// is taken, which no wallet's key changes.
#[tokio::test]
async fn an_export_whose_ephemeral_key_is_the_identity_is_refused() {
    let net = Net::new();
    net.start(HUB, FEE);
    let bridge = party(&net, 3, &[64, 32, 4]).await;
    let her = party(&net, 1, &[4]).await;
    let w = &her.wallet;
    let sealed = bridge
        .wallet
        .export_notes(&SOURCE, &key_at_bridge(w))
        .unwrap();
    let mut crafted = sealed.sealed.clone();
    crafted[65..HEADER].fill(0);
    refused(w.import_notes(&crafted), "its key");
    assert!(w.imported_notes().unwrap().is_empty());
    assert_eq!(w.import_notes(&sealed.sealed).unwrap().added, 3);
}

/// A hold key of zero is the key of no note: refused, not read as a scalar
/// whose public key is the identity.
#[tokio::test]
async fn an_export_with_a_zero_hold_key_for_a_note_is_refused() {
    let net = Net::new();
    net.start(HUB, FEE);
    let bridge = party(&net, 3, &[64, 32, 4]).await;
    let her = party(&net, 1, &[4]).await;
    let w = &her.wallet;
    let (secret, theirs) = (random_scalar(), key_at_bridge(w));
    let sealed = (bridge.wallet)
        .export_notes(&SOURCE, &x_only_pub(&secret))
        .unwrap();

    let zero = reseal(&sealed.sealed, &secret, &theirs, |plain| {
        plain["notes"][0]["hold_key"] = serde_json::json!("0".repeat(64));
    });
    refused(w.import_notes(&zero), "a hold key not its note's");
    assert!(w.imported_notes().unwrap().is_empty());

    let same = reseal(&sealed.sealed, &secret, &theirs, |_| {});
    assert_eq!(w.import_notes(&same).unwrap().added, 3);
}

/// A zero hold key of a lock's refund, of an input or of an output, is the
/// key of no note: refused, whole, not read as a scalar whose public key is
/// the identity.
#[tokio::test]
async fn an_export_with_a_zero_hold_key_in_a_lock_s_refund_is_refused() {
    let net = Net::new();
    net.start(HUB, FEE);
    let bridge = party(&net, 3, &[64, 32, 4]).await;
    let her = party(&net, 1, &[4]).await;
    let payee = party(&net, 2, &[]).await;
    let b = &bridge.wallet;
    b.lock(
        HUB,
        &payee.wallet.address(),
        Msat::sats(10),
        lock_hash(&[7; 32]),
        Some(8),
    )
    .await
    .unwrap();
    net.fail(licash_api::LOCK, Fault::Lost);
    let pending = b
        .lock(
            HUB,
            &payee.wallet.address(),
            Msat::sats(2),
            lock_hash(&[8; 32]),
            Some(8),
        )
        .await;
    assert!(matches!(pending, Err(Error::Pending { .. })));
    let w = &her.wallet;
    let (secret, theirs) = (random_scalar(), key_at_bridge(w));
    let sealed = b.export_notes(&SOURCE, &x_only_pub(&secret)).unwrap();
    assert_eq!(sealed.locks, 2);

    let zero = "0".repeat(64);
    let of_inputs = reseal(&sealed.sealed, &secret, &theirs, |plain| {
        for lock in plain["locks"].as_array_mut().unwrap() {
            if lock["certificate"].is_null() {
                lock["inputs"][0] = serde_json::json!(zero);
            }
        }
    });
    refused(
        w.import_notes(&of_inputs),
        "an input's hold key not its note's",
    );
    assert!(w.imported_notes().unwrap().is_empty());

    let of_outputs = reseal(&sealed.sealed, &secret, &theirs, |plain| {
        for lock in plain["locks"].as_array_mut().unwrap() {
            if !lock["certificate"].is_null() {
                lock["outputs"][0]["hold_key"] = serde_json::json!(zero);
            }
        }
    });
    refused(
        w.import_notes(&of_outputs),
        "an output's hold key not its note's",
    );
    assert!(w.imported_notes().unwrap().is_empty());

    let same = reseal(&sealed.sealed, &secret, &theirs, |_| {});
    let imported = w.import_notes(&same).unwrap();
    assert_eq!((imported.added, imported.locks), (sealed.notes, 2));
}
