mod common;

use common::mint;
use k256::Scalar;
use licash::Msat;
use licash::{
    crypto::{self, Point, ScalarBytes},
    note::{Derivation, HoldRoot, IssuerKeys, Message, Note, MESSAGE_BYTES},
};

fn point(key: u64) -> Point {
    Point::from_projective(&crypto::generator_mul(&Scalar::from(key)))
}

fn derive(index: u32, hold: &HoldRoot) -> Derivation {
    derive_amount(Msat::sats(1), index, hold)
}

fn derive_amount(amount: Msat, index: u32, hold: &HoldRoot) -> Derivation {
    Derivation::derive(amount, point(17), hold.public(), &[23; 32], index).unwrap()
}

#[test]
fn canonical_message_is_the_owner_and_hold_key_and_no_amount() {
    let root = HoldRoot::from_scalar(Scalar::from(29u64)).unwrap();
    let output = derive(0, &root);
    let message = output.message();
    let bytes = message.to_bytes();
    assert_eq!(MESSAGE_BYTES, 64);
    assert_eq!(&bytes[..32], message.owner());
    assert_eq!(&bytes[32..], message.hold());
    assert_eq!(Message::from_bytes(&bytes).unwrap(), *message);
    // The identity is the same whatever the note is worth.
    let other = derive_amount(Msat::sats(8), 0, &root);
    assert_eq!(other.message(), message);
    assert_ne!(other.opening().v, output.opening().v);
    for field in 0..2 {
        let mut altered = bytes;
        match field {
            0 => altered[..32].copy_from_slice(&point(31).x_only()),
            _ => altered[32..].copy_from_slice(&point(37).x_only()),
        }
        assert_ne!(Message::from_bytes(&altered).unwrap(), *message);
    }
}

#[test]
fn invalid_encodings_do_not_acquire_default_authority() {
    let root = HoldRoot::from_seed(&[3; 32]).unwrap();
    let output = derive(0, &root);
    let bytes = output.message().to_bytes();
    assert!(Message::from_bytes(&bytes[..63]).is_err());
    let mut trailing = bytes.to_vec();
    trailing.push(0);
    assert!(Message::from_bytes(&trailing).is_err());
    assert!(Message::new([0xff; 32], point(29).x_only()).is_err());
    assert!(Message::new(point(17).x_only(), [0xff; 32]).is_err());
    assert!(
        Derivation::derive(Msat::sats(1), Point([0; 33]), root.public(), &[23; 32], 0).is_err()
    );
    assert!(Derivation::derive(Msat::sats(1), point(17), Point([0; 33]), &[23; 32], 0).is_err());
    // An amount past 48 bits is not a note's.
    assert!(Derivation::derive(
        Msat::from_msat(1 << 48),
        point(17),
        root.public(),
        &[23; 32],
        0
    )
    .is_err());
}

#[test]
fn root_derivation_is_independent_and_secret_debug_output_is_redacted() {
    let seed = [5; 32];
    let root = HoldRoot::from_seed(&seed).unwrap();
    let expected = crypto::scalar_from_hash(&crypto::tagged_hash("licash/root/hold/v2", &[&seed]));
    assert_eq!(root.to_bytes(), ScalarBytes::from_scalar(&expected).0);
    assert_eq!(
        HoldRoot::from_bytes(root.to_bytes()).unwrap().public(),
        root.public()
    );
    assert!(HoldRoot::from_bytes([0; 32]).is_err());
    assert!(HoldRoot::from_bytes([0xff; 32]).is_err());
    assert_eq!(format!("{root:?}"), "HoldRoot(..)");
    assert_eq!(
        format!("{:?}", derive(0, &root).message()),
        "NoteMessage(..)"
    );
    assert_eq!(format!("{:?}", derive(0, &root)), "NoteDerivation(..)");
}

#[test]
fn what_is_derived_for_an_output_prints_no_key() {
    let receipt = licash::note::derive_output(&point(17), &[23; 32], 1).unwrap();
    let printed = format!("{receipt:?} {receipt:#?}");
    for key in [&receipt.seed[..], &receipt.blinding.0[..]] {
        assert!(!printed.contains(&hex::encode(key)), "{printed}");
        assert!(!printed.contains(&format!("{key:?}")), "{printed}");
    }
    assert!(
        !printed.contains(&format!("{:?}", receipt.seed)),
        "{printed}"
    );
    assert!(printed.starts_with("Derived"), "{printed}");
}

#[test]
fn a_scan_agent_derives_hold_authority_without_the_spending_scalar() {
    let root = HoldRoot::from_seed(&[7; 32]).unwrap();
    let output = derive(1, &root);
    let spend = point(17);
    let receipt = licash::note::derive_output(&spend, &[23; 32], 1).unwrap();
    let tweak = crypto::scalar_from_hash(&crypto::tagged_hash(
        "licash/hold-tweak/v2",
        &[&root.public().0, &spend.0, &receipt.seed],
    ));
    let expected = root.public().to_projective().unwrap() + crypto::generator_mul(&tweak);
    assert_eq!(
        output.message().hold(),
        &Point::from_projective(&expected).x_only()
    );
    let key = output.hold_key(&root).unwrap().to_scalar().unwrap();
    assert_eq!(
        &Point::from_projective(&crypto::generator_mul(&key)).x_only(),
        output.message().hold()
    );
    let digest = crypto::tagged_hash("test/next-note-hold", &[&output.message().to_bytes()]);
    let sig = crypto::schnorr_sign(&key, &digest).unwrap();
    crypto::schnorr_verify(output.message().hold(), &digest, &sig).unwrap();
    assert!(crypto::schnorr_verify(output.message().owner(), &digest, &sig).is_err());
}

#[test]
fn hold_root_rotation_changes_the_identity_not_the_existing_spending_derivation() {
    let old = HoldRoot::from_seed(&[7; 32]).unwrap();
    let new = HoldRoot::from_seed(&[11; 32]).unwrap();
    let before = derive(2, &old);
    let after = derive(2, &new);
    assert_eq!(before.message().owner(), after.message().owner());
    assert_ne!(before.message().hold(), after.message().hold());
    assert_ne!(before.message(), after.message());
    assert!(after.hold_key(&old).is_err());
    assert!(
        before.hold_key(&old).is_ok(),
        "rotation does not revoke an old note's key"
    );
}

/// A note derives its blinding from the shared secret and its index, so a
/// wallet recovers `s` (and with the amount, `C`) from its seed.
#[test]
fn a_blinding_is_derived_from_the_shared_secret_and_the_index() {
    let root = HoldRoot::from_seed(&[13; 32]).unwrap();
    let output = derive(3, &root);
    let expected = crypto::scalar_from_hash(&crypto::tagged_hash(
        "licash/value/s",
        &[&[23u8; 32], &3u32.to_be_bytes()],
    ));
    assert_eq!(output.blinding(), ScalarBytes::from_scalar(&expected));
    assert_ne!(output.blinding(), derive(4, &root).blinding());
    let keys = IssuerKeys::random();
    let c = output.commitment(keys.keyset());
    assert_eq!(c, output.opening().commitment(keys.keyset().value()));
    // The same amount at another index commits differently.
    assert_ne!(c, derive(4, &root).commitment(keys.keyset()));
}

#[test]
fn an_issued_note_verifies_only_for_its_own_opening_context_and_keyset() {
    let keys = IssuerKeys::random();
    let keyset = keys.keyset();
    let root = HoldRoot::from_seed(&[13; 32]).unwrap();
    let output = derive(3, &root);
    let note = mint(&keys, &output);
    note.verify(keyset).unwrap();
    assert_eq!(note.amount(), Msat::sats(1));
    assert_eq!(note.message(), output.message());
    // Another keyset, a tampered amount, a tampered blinding, another
    // context or index.
    assert!(note.verify(IssuerKeys::random().keyset()).is_err());
    let issued = *note.issued();
    let mut opening = output.opening().clone();
    opening.v += 1;
    assert!(Note::new(keyset, &opening, *note.ctx(), note.index(), issued).is_err());
    let mut opening = output.opening().clone();
    opening.s += Scalar::ONE;
    assert!(Note::new(keyset, &opening, *note.ctx(), note.index(), issued).is_err());
    assert!(Note::new(keyset, output.opening(), [1; 32], note.index(), issued).is_err());
    assert!(Note::new(keyset, output.opening(), *note.ctx(), 1, issued).is_err());
    // An issuance of another note's commitment is not this note's.
    let other = derive(4, &root);
    assert!(Note::new(keyset, other.opening(), *note.ctx(), note.index(), issued).is_err());
    // An amount past the range is no note's, whatever its proof says.
    let mut wide = output.opening().clone();
    wide.v = 1 << 48;
    let issued = keys
        .value()
        .issue(&[5; 32], 0, &wide.commitment(keyset.value()))
        .unwrap();
    assert!(Note::new(keyset, &wide, [5; 32], 0, issued).is_err());
}

#[test]
fn a_note_roundtrips_whole_and_compact_and_decodes_only_under_its_keyset() {
    let keys = IssuerKeys::random();
    let keyset = keys.keyset();
    let root = HoldRoot::from_seed(&[13; 32]).unwrap();
    let output = derive(3, &root);
    let note = mint(&keys, &output);
    let bytes = note.to_bytes();
    assert_eq!(Note::from_bytes(keyset, &bytes).unwrap(), note);
    assert!(Note::from_bytes(IssuerKeys::random().keyset(), &bytes).is_err());
    for n in 0..bytes.len() {
        assert!(Note::from_bytes(keyset, &bytes[..n]).is_err(), "{n}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Note::from_bytes(keyset, &trailing).is_err());
    let compact = note.to_compact_bytes();
    assert_eq!(
        Note::from_compact_bytes(
            keyset,
            note.message(),
            note.amount(),
            note.blinding(),
            &compact
        )
        .unwrap(),
        note
    );
    // A compact note is the note of the message, amount and blinding it is
    // read with, and no other.
    assert!(Note::from_compact_bytes(
        keyset,
        note.message(),
        Msat::sats(2),
        note.blinding(),
        &compact
    )
    .is_err());
    let other = derive(4, &root);
    assert!(Note::from_compact_bytes(
        keyset,
        other.message(),
        note.amount(),
        note.blinding(),
        &compact
    )
    .is_err());
    assert_eq!(format!("{note:?}"), "Note(..)");
}

#[test]
fn all_32_outputs_have_independent_hold_keys_and_identities() {
    let root = HoldRoot::from_seed(&[17; 32]).unwrap();
    let mut identities = std::collections::BTreeSet::new();
    let mut holds = std::collections::BTreeSet::new();
    for index in 0..32 {
        let output = derive(index, &root);
        assert!(identities.insert(output.message().clone()));
        assert!(holds.insert(*output.message().hold()));
        assert!(output.hold_key(&root).is_ok());
    }
    assert_eq!(identities.len(), 32);
}
