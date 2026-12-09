//! Public-amount issuance: what a mint, a deposit or a funded note is.

mod common;

use common::{mint, point, MINT_CTX};
use licash::{
    note::{Derivation, HoldRoot, IssuerKeys, Note},
    value::{public_prove, public_verify},
    Msat,
};

fn derive(index: u32) -> Derivation {
    let hold = HoldRoot::from_seed(&[7; 32]).unwrap();
    Derivation::derive(Msat::sats(5), point(17), hold.public(), &[23; 32], index).unwrap()
}

/// The hub issues a `C` whose amount it was told, once the payer has proved
/// she knows the rest of the opening; the note it makes verifies under only
/// that keyset.
#[test]
fn a_public_issuance_opens_a_verified_note_under_only_its_exact_keyset() {
    let keys = IssuerKeys::random();
    let keyset = keys.keyset();
    let d = derive(0);
    let c = d.commitment(keyset);
    let proof = public_prove(keyset.value(), &MINT_CTX, 0, d.opening());
    public_verify(keyset.value(), &MINT_CTX, 0, d.opening().v, &c, &proof).unwrap();
    let issued = keys.value().issue(&MINT_CTX, 0, &c).unwrap();
    let note = Note::new(keyset, d.opening(), MINT_CTX, 0, issued).unwrap();
    assert_eq!(note.amount(), Msat::sats(5));
    assert!(note.verify(IssuerKeys::random().keyset()).is_err());
    // The proof is of this amount, this commitment and this context.
    assert!(public_verify(keyset.value(), &MINT_CTX, 0, d.opening().v + 1, &c, &proof).is_err());
    assert!(public_verify(keyset.value(), &[1; 32], 0, d.opening().v, &c, &proof).is_err());
    assert!(public_verify(keyset.value(), &MINT_CTX, 1, d.opening().v, &c, &proof).is_err());
    let other = derive(1).commitment(keyset);
    assert!(public_verify(keyset.value(), &MINT_CTX, 0, d.opening().v, &other, &proof).is_err());
}

/// A commitment is issued under one nonce only: asking again gives the
/// same `U`, never a second MAC of it.
#[test]
fn an_issuance_of_one_commitment_is_replayed_not_reissued() {
    let keys = IssuerKeys::random();
    let d = derive(0);
    let c = d.commitment(keys.keyset());
    let a = keys.value().issue(&MINT_CTX, 0, &c).unwrap();
    let b = keys.value().issue(&MINT_CTX, 0, &c).unwrap();
    assert_eq!(a.u(), b.u());
    assert_eq!(a.v_prime().unwrap(), b.v_prime().unwrap());
    // Another position is another nonce.
    let elsewhere = keys.value().issue(&MINT_CTX, 1, &c).unwrap();
    assert_ne!(a.u(), elsewhere.u());
}

#[test]
fn all_32_minted_outputs_have_verified_distinct_notes() {
    let keys = IssuerKeys::random();
    let mut seen = std::collections::BTreeSet::new();
    for index in 0..32 {
        let note = mint(&keys, &derive(index));
        note.verify(keys.keyset()).unwrap();
        assert!(seen.insert(note.message().clone()));
    }
}

#[test]
fn invalid_requests_are_refused() {
    let keys = IssuerKeys::random();
    assert!(keys
        .value()
        .issue(&MINT_CTX, 0, &licash::crypto::Point([0; 33]))
        .is_err());
    assert!(keys
        .value()
        .issue(&MINT_CTX, 0, &licash::crypto::Point([9; 33]))
        .is_err());
}
