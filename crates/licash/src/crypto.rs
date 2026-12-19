//! Curve primitives: BIP340 Schnorr signatures, tagged hashes and
//! serializable point and scalar newtypes.
//!
//! Everything is secp256k1 over SHA-256. Domain strings are licash's own so
//! that notes are never valid Cashu proofs or vice versa.

use k256::elliptic_curve::group::GroupEncoding;
use k256::elliptic_curve::ops::Reduce;
use k256::elliptic_curve::sec1::ToEncodedPoint;
use k256::elliptic_curve::PrimeField;
use k256::{AffinePoint, NonZeroScalar, ProjectivePoint, Scalar, U256};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ec::{msm, Pt};
use crate::Error;

/// A compressed secp256k1 point (33 bytes), serialized as hex.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Point(pub [u8; 33]);

impl Point {
    pub fn from_projective(p: &ProjectivePoint) -> Point {
        let mut out = [0u8; 33];
        out.copy_from_slice(p.to_affine().to_encoded_point(true).as_bytes());
        Point(out)
    }

    pub fn to_projective(&self) -> Result<ProjectivePoint, Error> {
        self.to_affine().map(ProjectivePoint::from)
    }

    /// Decode the canonical encodings only: compressed SEC1 (tag 2 or 3),
    /// or 33 zero bytes for the identity (as `ec::Pt::to_point` writes it).
    /// `k256` also decodes SEC1's compact form (tag 5), a second encoding
    /// of a point that byte comparisons and hashes would take for another.
    pub(crate) fn to_affine(self) -> Result<AffinePoint, Error> {
        if !matches!(self.0[0], 0x00 | 0x02 | 0x03) {
            return Err(Error::InvalidPoint);
        }
        let affine: Option<AffinePoint> = AffinePoint::from_bytes((&self.0).into()).into();
        affine.ok_or(Error::InvalidPoint)
    }

    /// The x-only key (BIP340) of this point.
    pub fn x_only(&self) -> [u8; 32] {
        let mut x = [0u8; 32];
        x.copy_from_slice(&self.0[1..]);
        x
    }
}

impl std::fmt::Debug for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Point({})", hex::encode(self.0))
    }
}

/// Fixed-size byte strings: hex in human-readable formats (JSON), raw
/// bytes in binary ones (bincode, the guest's input), where hex costs
/// cycles.
pub(crate) fn serialize_fixed<S: serde::Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
    if s.is_human_readable() {
        s.serialize_str(&hex::encode(bytes))
    } else {
        s.serialize_bytes(bytes)
    }
}

pub(crate) fn deserialize_fixed<'de, D: serde::Deserializer<'de>, const N: usize>(
    d: D,
    what: &'static str,
) -> Result<[u8; N], D::Error> {
    let v: Vec<u8> = if d.is_human_readable() {
        let s = String::deserialize(d)?;
        // Its width first: a longer string is never decoded.
        if s.len() != 2 * N {
            return Err(serde::de::Error::custom(format!(
                "{what} must be {N} bytes"
            )));
        }
        hex::decode(s).map_err(serde::de::Error::custom)?
    } else {
        serde_bytes::ByteBuf::deserialize(d)?.into_vec()
    };
    v.try_into()
        .map_err(|_| serde::de::Error::custom(format!("{what} must be {N} bytes")))
}

impl Serialize for Point {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize_fixed(&self.0, s)
    }
}

impl<'de> Deserialize<'de> for Point {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        deserialize_fixed::<D, 33>(d, "point").map(Point)
    }
}

/// A scalar in the group order, serialized as 32 big-endian bytes in hex.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ScalarBytes(pub [u8; 32]);

impl ScalarBytes {
    pub fn from_scalar(s: &Scalar) -> ScalarBytes {
        ScalarBytes(s.to_bytes().into())
    }

    pub fn to_scalar(&self) -> Result<Scalar, Error> {
        let s: Option<Scalar> = Scalar::from_repr(k256::FieldBytes::from(self.0)).into();
        s.ok_or(Error::InvalidScalar)
    }

    pub fn to_nonzero(&self) -> Result<NonZeroScalar, Error> {
        let s = self.to_scalar()?;
        let nz: Option<NonZeroScalar> = NonZeroScalar::new(s).into();
        nz.ok_or(Error::InvalidScalar)
    }
}

impl std::fmt::Debug for ScalarBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Scalar(..)")
    }
}

impl Serialize for ScalarBytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize_fixed(&self.0, s)
    }
}

impl<'de> Deserialize<'de> for ScalarBytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        deserialize_fixed::<D, 32>(d, "scalar").map(ScalarBytes)
    }
}

/// SHA-256 of a domain tag followed by the given parts.
pub fn tagged_hash(tag: &str, parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(tag.as_bytes());
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// Reduce 32 bytes to a scalar (mod n).
pub fn scalar_from_hash(bytes: &[u8; 32]) -> Scalar {
    <Scalar as Reduce<U256>>::reduce_bytes(bytes.into())
}

/// Random nonzero scalar from the OS.
pub fn random_scalar() -> Scalar {
    let mut rng = rand_core::OsRng;
    *NonZeroScalar::random(&mut rng)
}

pub fn generator_mul(s: &Scalar) -> ProjectivePoint {
    ProjectivePoint::GENERATOR * s
}

// ---------------------------------------------------------------------------
// BIP340 Schnorr over 32-byte digests
// ---------------------------------------------------------------------------

/// A BIP340 signature (64 bytes), hex in JSON.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Signature(pub [u8; 64]);

impl std::fmt::Debug for Signature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Signature({}..)", hex::encode(&self.0[..8]))
    }
}

impl Serialize for Signature {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize_fixed(&self.0, s)
    }
}

impl<'de> Deserialize<'de> for Signature {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        deserialize_fixed::<D, 64>(d, "signature").map(Signature)
    }
}

/// Sign a 32-byte digest with the secret scalar `sk` (negated internally if
/// its point has odd y, as BIP340 requires).
pub fn schnorr_sign(sk: &Scalar, digest: &[u8; 32]) -> Result<Signature, Error> {
    let nz: Option<NonZeroScalar> = NonZeroScalar::new(*sk).into();
    let key = k256::schnorr::SigningKey::from(nz.ok_or(Error::InvalidScalar)?);
    let mut aux = [0u8; 32];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut aux);
    let sig = key
        .sign_prehash_with_aux_rand(digest, &aux)
        .map_err(|_| Error::InvalidScalar)?;
    Ok(Signature(sig.to_bytes()))
}

/// The BIP340 challenge `e` of a signature with nonce x-coordinate `r_x`
/// by `x_only` over `digest`.
pub(crate) fn schnorr_challenge(r_x: &[u8; 32], x_only: &[u8; 32], digest: &[u8; 32]) -> Scalar {
    let tag: [u8; 32] = Sha256::digest(b"BIP0340/challenge").into();
    let mut h = Sha256::new();
    h.update(tag);
    h.update(tag);
    h.update(r_x);
    h.update(x_only);
    h.update(digest);
    scalar_from_hash(&h.finalize().into())
}

/// Verify a BIP340 signature by an x-only key over a 32-byte digest.
/// BIP340 verification, written out so that `R = s G - e P` is one MSM:
/// `k256`'s verifier multiplies the two terms separately.
pub fn schnorr_verify(x_only: &[u8; 32], digest: &[u8; 32], sig: &Signature) -> Result<(), Error> {
    let mut enc = [0u8; 33];
    enc[0] = 0x02;
    enc[1..].copy_from_slice(x_only);
    let p = Pt::from_point(&Point(enc))?;
    let r_x: [u8; 32] = sig.0[..32].try_into().unwrap();
    let s = ScalarBytes(sig.0[32..].try_into().unwrap()).to_scalar()?;
    let e = schnorr_challenge(&r_x, x_only, digest);
    let r = msm(&[(Pt::generator(), s), (p, -e)]).to_point();
    if r.0[0] == 0x02 && r.0[1..] == r_x {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}

/// The x-only public key of a secret scalar.
pub fn x_only_pub(sk: &Scalar) -> [u8; 32] {
    Point::from_projective(&(ProjectivePoint::GENERATOR * sk)).x_only()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A string of the wrong width is refused before it is decoded: no
    /// matter its length, nothing but the honest width is allocated.
    #[test]
    fn a_hex_string_of_the_wrong_width_is_refused_undecoded() {
        let point = Point([2; 33]);
        let honest = serde_json::to_string(&point).unwrap();
        assert_eq!(serde_json::from_str::<Point>(&honest).unwrap(), point);
        let long = format!("\"{}\"", "ab".repeat(1 << 20));
        let e = serde_json::from_str::<Point>(&long)
            .unwrap_err()
            .to_string();
        assert!(e.contains("must be"), "{e}");
        let short = format!("\"{}\"", "ab".repeat(32));
        assert!(serde_json::from_str::<Point>(&short).is_err());
    }

    #[test]
    fn schnorr_roundtrip() {
        let sk = random_scalar();
        let pk = x_only_pub(&sk);
        let digest = tagged_hash("test", &[b"msg"]);
        let sig = schnorr_sign(&sk, &digest).unwrap();
        schnorr_verify(&pk, &digest, &sig).unwrap();
        let other = tagged_hash("test", &[b"other"]);
        assert!(schnorr_verify(&pk, &other, &sig).is_err());
    }

    #[test]
    fn point_serde() {
        let p = Point::from_projective(&ProjectivePoint::GENERATOR);
        let s = serde_json::to_string(&p).unwrap();
        let back: Point = serde_json::from_str(&s).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn only_canonical_encodings_decode() {
        for k in [1u64, 2, 17, 19] {
            let p = Point::from_projective(&generator_mul(&Scalar::from(k)));
            assert_eq!(Point::from_projective(&p.to_projective().unwrap()), p);
            assert_eq!(Pt::from_point(&p).unwrap().to_point(), p);
            // Every other tag, SEC1's compact form (5) included, which
            // `k256` decodes to a point whose canonical encoding differs.
            for tag in (0u8..=255).filter(|t| ![0x02, 0x03].contains(t)) {
                let mut other = p;
                other.0[0] = tag;
                assert_eq!(other.to_projective(), Err(Error::InvalidPoint));
                assert!(Pt::from_point(&other).is_err());
            }
        }
        let identity = Point([0; 33]);
        assert_eq!(identity.to_projective(), Ok(ProjectivePoint::IDENTITY));
        assert!(Pt::from_point(&identity).unwrap().is_identity());
    }
}
