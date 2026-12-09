//! The issuer's keyset: strict metadata and seeded keys.

use licash::{
    crypto::{self, Point},
    note::{IssuerKeys, Keyset},
    value,
};

#[test]
fn fresh_keys_and_strict_metadata_are_namespaced() {
    let a = IssuerKeys::random();
    let b = IssuerKeys::random();
    assert_ne!(a.id(), b.id());
    let keyset = a.keyset();
    assert_eq!(a.id(), keyset.id());
    let bytes = keyset.to_bytes();
    assert_eq!(&Keyset::from_bytes(&bytes).unwrap(), keyset);
    assert_eq!(format!("{keyset:?}"), "Keyset(..)");
    assert_eq!(format!("{a:?}"), "IssuerKeys(..)");
    // The note keyset's id commits to the credential keyset and the issuer.
    assert_ne!(keyset.id(), &keyset.value().id());
    let other = Keyset::new(
        *keyset.value(),
        crypto::x_only_pub(&k256::Scalar::from(5u64)),
    )
    .unwrap();
    assert_ne!(other.id(), keyset.id());
}

#[test]
fn metadata_rejects_wrong_ids_lengths_and_curve_keys() {
    let keyset = IssuerKeys::random().keyset().clone();
    let bytes = keyset.to_bytes();
    for n in 0..bytes.len() {
        assert!(Keyset::from_bytes(&bytes[..n]).is_err(), "{n}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Keyset::from_bytes(&trailing).is_err());
    let tag = b"LICASH-KS\x07".len();
    // The claimed id, the issuer key and every credential point are bound.
    for at in [tag, tag + 32, tag + 64, tag + 64 + 33, tag + 64 + 99] {
        let mut changed = bytes.clone();
        changed[at + 5] ^= 1;
        assert!(Keyset::from_bytes(&changed).is_err(), "byte {at}");
    }
    let mut old = bytes;
    old[8] = 6;
    assert!(Keyset::from_bytes(&old).is_err());
    // The identity is no credential key.
    let zero = Point([0; 33]);
    let v = keyset.value();
    assert!(value::Keyset::new(&zero, &v.xr(), &v.xv(), &v.xm()).is_err());
}

#[test]
fn seeded_issuer_keys_are_deterministic_and_independent_per_index() {
    let a = IssuerKeys::from_seed(&[3; 32], 0);
    assert_eq!(a.keyset(), IssuerKeys::from_seed(&[3; 32], 0).keyset());
    assert_ne!(a.id(), IssuerKeys::from_seed(&[3; 32], 1).id());
    assert_ne!(a.id(), IssuerKeys::from_seed(&[4; 32], 0).id());
    // The admission key is not a credential secret.
    assert_ne!(&a.keyset().value().xr().x_only(), a.keyset().issuer());
    // Its credential keys issue notes the keyset verifies and no other does.
    let other = IssuerKeys::from_seed(&[3; 32], 1);
    let opening = value::Opening {
        v: 5,
        owner: crypto::x_only_pub(&k256::Scalar::from(2u64)),
        hold: crypto::x_only_pub(&k256::Scalar::from(3u64)),
        s: k256::Scalar::from(7u64),
    };
    let c = opening.commitment(a.keyset().value());
    let issued = a.value().issue(&[1; 32], 0, &c).unwrap();
    issued
        .verify(a.keyset().value(), &[1; 32], 0, &opening)
        .unwrap();
    assert!(issued
        .verify(other.keyset().value(), &[1; 32], 0, &opening)
        .is_err());
}
