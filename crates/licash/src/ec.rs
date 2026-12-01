//! Curve points as the verifier handles them, and multi-scalar
//! multiplication: the statement's only expensive operations.
//!
//! In the SP1 guest every curve addition and doubling is one call to a
//! secp256k1 precompile, while `k256`'s own field arithmetic (the modular
//! inversion in every projective-to-affine conversion, the square root in
//! every decompression) runs as plain instructions. So the guest keeps
//! points affine in the precompile's representation (`Pt`),
//! compresses them without an inversion, and multiplies with a Strauss MSM
//! (4-bit windows: 252 shared doublings, 14 table additions plus at most 64
//! additions per term). Natively `Pt` wraps a `k256` projective point and
//! `msm` is the plain sum, so both sides compute the same function.

use k256::{AffinePoint, ProjectivePoint, Scalar};

/// SP1 (riscv64): every addition and doubling one precompile call, with
/// a Strauss MSM.
#[cfg(all(target_os = "zkvm", target_arch = "riscv64"))]
mod imp {
    use k256::elliptic_curve::sec1::ToEncodedPoint;
    use k256::{AffinePoint, ProjectivePoint, Scalar};
    use sp1_lib::secp256k1::Secp256k1Point as Raw;
    use sp1_lib::utils::{AffinePoint as _, WeierstrassAffinePoint as _};

    use crate::crypto::Point;
    use crate::Error;

    #[derive(Clone, Copy)]
    pub struct Pt(Raw);

    /// A coordinate, SEC1's 32 big-endian bytes, as four little-endian limbs.
    fn limbs(bytes_be: &[u8]) -> [u64; 4] {
        let mut l = [0u64; 4];
        for (i, chunk) in bytes_be.chunks(8).enumerate() {
            l[3 - i] = u64::from_be_bytes(chunk.try_into().unwrap());
        }
        l
    }

    fn bytes_be(l: &[u64]) -> [u8; 32] {
        let mut b = [0u8; 32];
        for (i, limb) in l.iter().rev().enumerate() {
            b[8 * i..8 * i + 8].copy_from_slice(&limb.to_be_bytes());
        }
        b
    }

    fn sum(a: &Raw, b: &Raw) -> Raw {
        let mut out = *a;
        out.weierstrass_add_assign(b);
        out
    }

    impl Pt {
        pub fn identity() -> Pt {
            Pt(Raw::infinity())
        }

        pub fn is_identity(&self) -> bool {
            self.0.is_infinity()
        }

        pub fn from_affine(a: &AffinePoint) -> Pt {
            let enc = a.to_encoded_point(false);
            match (enc.x(), enc.y()) {
                (Some(x), Some(y)) => {
                    let mut xy = [0u64; 8];
                    xy[..4].copy_from_slice(&limbs(x));
                    xy[4..].copy_from_slice(&limbs(y));
                    Pt(Raw::new(xy))
                }
                _ => Pt::identity(),
            }
        }

        /// Decompress (one square root, in `k256`).
        pub fn from_point(p: &Point) -> Result<Pt, Error> {
            p.to_affine().map(|a| Pt::from_affine(&a))
        }

        /// Compress: the parity of `y` and `x`, no inversion. The identity
        /// has no SEC1 compressed form; it is 33 zero bytes here.
        pub fn to_point(&self) -> Point {
            if self.is_identity() {
                return Point([0u8; 33]);
            }
            let xy = self.0.limbs_ref();
            let mut out = [0u8; 33];
            out[0] = 0x02 | (xy[4] & 1) as u8;
            out[1..].copy_from_slice(&bytes_be(&xy[..4]));
            Point(out)
        }

        pub fn to_projective(&self) -> ProjectivePoint {
            if self.is_identity() {
                return ProjectivePoint::IDENTITY;
            }
            self.to_point()
                .to_projective()
                .expect("the precompile returns points on the curve")
        }

        pub fn add(&self, other: &Pt) -> Pt {
            Pt(sum(&self.0, &other.0))
        }
    }

    /// `sum k_i P_i`, Strauss with 4-bit windows.
    pub fn msm(terms: &[(Pt, Scalar)]) -> Pt {
        let mut tables: Vec<[Raw; 16]> = Vec::with_capacity(terms.len());
        let mut scalars: Vec<[u8; 32]> = Vec::with_capacity(terms.len());
        for (p, k) in terms {
            let mut t = [Raw::infinity(); 16];
            t[1] = p.0;
            for i in 2..16 {
                t[i] = sum(&t[i - 1], &p.0);
            }
            tables.push(t);
            scalars.push(k.to_bytes().into());
        }
        let mut acc = Raw::infinity();
        for w in 0..64 {
            if w > 0 && !acc.is_infinity() {
                for _ in 0..4 {
                    acc.double();
                }
            }
            for (t, k) in tables.iter().zip(&scalars) {
                let byte = k[w / 2];
                let nib = if w % 2 == 0 { byte >> 4 } else { byte & 0xf } as usize;
                if nib != 0 {
                    acc.weierstrass_add_assign(&t[nib]);
                }
            }
        }
        Pt(acc)
    }
}

#[cfg(not(all(target_os = "zkvm", target_arch = "riscv64")))]
mod imp {
    use k256::{AffinePoint, ProjectivePoint, Scalar};

    use crate::crypto::Point;
    use crate::Error;

    #[derive(Clone, Copy)]
    pub struct Pt(ProjectivePoint);

    impl Pt {
        pub fn identity() -> Pt {
            Pt(ProjectivePoint::IDENTITY)
        }

        pub fn is_identity(&self) -> bool {
            self.0 == ProjectivePoint::IDENTITY
        }

        pub fn from_affine(a: &AffinePoint) -> Pt {
            Pt(ProjectivePoint::from(*a))
        }

        pub fn from_point(p: &Point) -> Result<Pt, Error> {
            p.to_affine().map(|a| Pt::from_affine(&a))
        }

        pub fn to_point(&self) -> Point {
            if self.is_identity() {
                return Point([0u8; 33]);
            }
            Point::from_projective(&self.0)
        }

        pub fn to_projective(&self) -> ProjectivePoint {
            self.0
        }

        pub fn add(&self, other: &Pt) -> Pt {
            Pt(self.0 + other.0)
        }
    }

    pub fn msm(terms: &[(Pt, Scalar)]) -> Pt {
        Pt(terms
            .iter()
            .fold(ProjectivePoint::IDENTITY, |acc, (p, k)| acc + p.0 * k))
    }
}

pub use imp::{msm, Pt};

impl Pt {
    pub fn generator() -> Pt {
        Pt::from_affine(&AffinePoint::GENERATOR)
    }

    pub fn from_projective(p: &ProjectivePoint) -> Pt {
        Pt::from_affine(&p.to_affine())
    }
}

/// `k G`.
pub fn gen_mul(k: &Scalar) -> Pt {
    msm(&[(Pt::generator(), *k)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{random_scalar, Point};

    #[test]
    fn msm_matches_naive_and_points_roundtrip() {
        let (a, b, c) = (random_scalar(), random_scalar(), random_scalar());
        let p = ProjectivePoint::GENERATOR * random_scalar();
        let q = ProjectivePoint::GENERATOR * random_scalar();
        let want = ProjectivePoint::GENERATOR * a + p * b + q * c;
        let got = msm(&[
            (Pt::generator(), a),
            (Pt::from_projective(&p), b),
            (Pt::from_projective(&q), c),
        ]);
        assert_eq!(got.to_projective(), want);
        assert_eq!(gen_mul(&a).to_projective(), ProjectivePoint::GENERATOR * a);
        assert!(msm(&[]).is_identity());
        let cp = Point::from_projective(&p);
        assert_eq!(Pt::from_point(&cp).unwrap().to_point(), cp);
        assert_eq!(
            Pt::from_projective(&p)
                .add(&Pt::from_projective(&(-p)))
                .to_point(),
            Point([0u8; 33])
        );
    }
}
