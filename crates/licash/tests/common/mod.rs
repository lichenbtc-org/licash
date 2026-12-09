//! Fixtures shared by the integration tests: value notes issued in public
//! (as a hub's mint or a deposit does), the one way a test makes a note
//! without a spend.
#![allow(dead_code)]

use licash::{
    crypto::{self, Point},
    note::{Derivation, IssuerKeys, Keyset, Note},
    value::{self, Issued},
};

/// The public-issuance context and index the fixtures' notes are under.
pub const MINT_CTX: [u8; 32] = [0xAB; 32];

pub fn point(value: u64) -> Point {
    Point::from_projective(&crypto::generator_mul(&k256::Scalar::from(value)))
}

/// The note of `d`, issued by `keys` in public: the hub saw its amount.
pub fn mint(keys: &IssuerKeys, d: &Derivation) -> Note {
    let keyset = keys.keyset();
    let index = 0;
    let c = d.commitment(keyset);
    let issued = keys.value().issue(&MINT_CTX, index, &c).unwrap();
    Note::new(keyset, d.opening(), MINT_CTX, index, issued).unwrap()
}

/// `mint`, as the credential note a spend shows.
pub fn credential(keys: &IssuerKeys, d: &Derivation) -> value::Note {
    mint(keys, d).to_value().unwrap()
}

/// An [`Issued`] of `d` under another context, for tests of tampering.
pub fn issue_elsewhere(keys: &IssuerKeys, keyset: &Keyset, d: &Derivation) -> Issued {
    keys.value()
        .issue(&[0xCD; 32], 9, &d.commitment(keyset))
        .unwrap()
}
