//! A Groth16 setup on BLS12-381 whose trapdoor is kept: a proof under its
//! key is made of any statement of SP1's five public inputs, with no
//! circuit and no SP1. Whoever holds the trapdoor proves anything: for tests
//! alone.

use std::sync::Arc;

use anyhow::{bail, ensure, Context, Result};
use ark_bls12_381::{Fr, G1Projective, G2Projective};
use ark_ec::{CurveGroup, PrimeGroup};
use ark_ff::{Field, PrimeField};
use ark_serialize::{CanonicalDeserialize, CanonicalSerialize};
use lichen_babe::sp1::Key;
use lichen_babe::statement::{Kind, Statement};
use lichen_babe::Suite;
use rand_core::{OsRng, RngCore as _};

/// α, β, γ, δ and the scalars of the six input points.
#[derive(Clone, PartialEq)]
pub struct Trapdoor {
    alpha: Fr,
    beta: Fr,
    gamma: Fr,
    delta: Fr,
    ic: [Fr; 6],
}

/// The bytes of a [`Trapdoor`]: its ten scalars.
pub const TRAPDOOR_LEN: usize = 10 * 32;

fn scalar() -> Fr {
    let mut bytes = [0; 64];
    OsRng.fill_bytes(&mut bytes);
    Fr::from_le_bytes_mod_order(&bytes)
}

fn g1(s: Fr) -> ark_bls12_381::G1Affine {
    (G1Projective::generator() * s).into_affine()
}

fn g2(s: Fr) -> ark_bls12_381::G2Affine {
    (G2Projective::generator() * s).into_affine()
}

fn put(to: &mut Vec<u8>, x: &impl CanonicalSerialize) {
    x.serialize_compressed(to)
        .expect("serialized into a vector");
}

impl Trapdoor {
    pub fn random() -> Self {
        Self {
            alpha: scalar(),
            beta: scalar(),
            gamma: scalar(),
            delta: scalar(),
            ic: std::array::from_fn(|_| scalar()),
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(TRAPDOOR_LEN);
        let first = [self.alpha, self.beta, self.gamma, self.delta];
        for s in first.iter().chain(&self.ic) {
            put(&mut bytes, s);
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == TRAPDOOR_LEN,
            "a trapdoor is {TRAPDOOR_LEN} bytes"
        );
        let s = bytes
            .as_chunks::<32>()
            .0
            .iter()
            .map(|scalar| Fr::deserialize_compressed(&scalar[..]))
            .collect::<Result<Vec<_>, _>>()
            .context("a scalar of the trapdoor")?;
        Ok(Self {
            alpha: s[0],
            beta: s[1],
            gamma: s[2],
            delta: s[3],
            ic: std::array::from_fn(|i| s[4 + i]),
        })
    }

    /// Its verifying key, as gnark writes one of SP1's circuit.
    pub fn vk(&self) -> Vec<u8> {
        let mut vk = Vec::new();
        put(&mut vk, &g1(self.alpha));
        put(&mut vk, &g1(self.beta));
        put(&mut vk, &g2(self.beta));
        put(&mut vk, &g2(self.gamma));
        put(&mut vk, &g1(self.delta));
        put(&mut vk, &g2(self.delta));
        vk.extend(6u32.to_be_bytes());
        for s in self.ic {
            put(&mut vk, &g1(s));
        }
        vk.extend([0; 8]);
        vk
    }

    pub fn key(&self) -> Result<Key> {
        Key::from_verified_setup(Suite::Bls12_381, &self.vk())
    }

    /// The seal of a proof under its key that `program` committed `journal`:
    /// random A and B, and the C which the pairing equation then asks for.
    pub fn seal(&self, program: &[u8; 32], journal: &[u8]) -> Result<Vec<u8>> {
        let kind = Kind::Sp1Own(*program, Arc::new(self.key()?));
        let Statement::Bls12_381(statement) = kind.statement(journal) else {
            bail!("a statement of another curve");
        };
        ensure!(statement.public.len() == 5, "not SP1's five public inputs");
        let input: Fr = self.ic[0]
            + statement
                .public
                .iter()
                .zip(&self.ic[1..])
                .map(|(x, ic)| *x * ic)
                .sum::<Fr>();
        let (r, s) = (scalar(), scalar());
        let delta = self.delta.inverse().context("δ is zero")?;
        let c = (r * s - self.alpha * self.beta - input * self.gamma) * delta;
        // Uncompressed, arkworks writes each coordinate big-endian and B's
        // as x.c1, x.c0, y.c1, y.c0: the seal gnark writes.
        let mut seal = Vec::new();
        for written in [
            g1(r).serialize_uncompressed(&mut seal),
            g2(s).serialize_uncompressed(&mut seal),
            g1(c).serialize_uncompressed(&mut seal),
        ] {
            written.context("a point of the proof")?;
        }
        Ok(seal)
    }
}
