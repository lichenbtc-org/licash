//! Value notes: a note of any amount, committed and MACed by the hub
//! (µCMZ, ePrint 2024/1552, Figure 9). `docs/value-notes.md` is the
//! contract; this module is its cryptography and nothing else.
//!
//! The group is secp256k1 with `G` and `H`, a point of unknown discrete
//! log ([`H_BYTES`]). A [`Keyset`] is the hub's public `(X0, Xr, Xv, Xm)`,
//! an [`IssuerKey`] its secrets. A note's [`Opening`] `(v, P, Q, s)` has the
//! commitment `C = v·Xv + m·Xm + s·G` and, once the hub has issued it, a
//! MAC `(U, V′)` ([`Issued`]).
//!
//! What the dispute statement (zkVM) runs, [`Opening::commitment`],
//! [`Issued::verify`], [`Sealed::verify`] and [`public_verify`], uses
//! [`Pt`] and [`msm`] and no hash-to-curve: `H` is a constant. The rest
//! (range proofs, showing a note, balance) is the prover's and the hub's,
//! on `k256` points directly.
//!
//! Every challenge hashes its relation's tag, the keyset id, a 32-byte
//! context (`id(S)` of a spend, or a domain of the caller's for a public
//! amount), the position `index` (or `branch`), every point of the
//! statement and every commitment. Proofs are in (e, s) form.

use k256::elliptic_curve::group::GroupEncoding;
use k256::elliptic_curve::ops::{LinearCombination as _, MulByGenerator as _};
use k256::elliptic_curve::subtle::{Choice, ConditionallySelectable};
use k256::elliptic_curve::BatchNormalize;
use k256::{NonZeroScalar, ProjectivePoint, Scalar};
use serde::{Deserialize, Serialize};

use crate::crypto::{
    deserialize_fixed, random_scalar, scalar_from_hash, serialize_fixed, tagged_hash, Point,
    ScalarBytes,
};
use crate::ec::{gen_mul, msm, Pt};
use crate::Error;

/// Bits of an amount: `0 <= v < 2^48` msat.
pub const RANGE_BITS: usize = 48;
/// Notes a spend's branch may spend.
pub const MAX_INPUTS: usize = 64;
/// Notes a spend's branch may create. Each costs its own range proof, and
/// a hub charges for each, so that what bounds a spend is its fee.
pub const MAX_OUTPUTS: usize = 64;
/// The most outputs of a branch that contracts of a graph before
/// [`crate::recovery::WIDE_FROM`] read: their programs are frozen with it.
pub const LEGACY_MAX_OUTPUTS: usize = 16;

/// The version byte of the keyset id and of a [`RangeProof`]'s bytes.
const VERSION: u8 = 1;

/// `H`: `hash_to_curve("licash/value/H")` under [`H_DST`], compressed.
/// A constant, so that the zkVM never hashes to the curve; a test pins it.
pub const H_BYTES: [u8; 33] = [
    0x02, 0x5e, 0x94, 0x4e, 0xd7, 0x01, 0x94, 0x84, 0xa4, 0x52, 0xb4, 0x4d, 0xac, 0x01, 0xf6, 0x66,
    0x75, 0x5a, 0x50, 0x38, 0x8e, 0x71, 0x0e, 0x58, 0xd1, 0x0e, 0x65, 0x0c, 0x43, 0xcd, 0x44, 0xe4,
    0x2c,
];
/// The message and domain `H` is hashed from.
pub const H_MESSAGE: &[u8] = b"licash/value/H";
/// See [`H_MESSAGE`].
pub const H_DST: &[u8] = b"LICASH-VALUE-H\x01";

fn bad(msg: &str) -> Error {
    Error::Protocol(format!("value note: {msg}"))
}

fn h() -> Pt {
    Pt::from_point(&Point(H_BYTES)).expect("H_BYTES is a point")
}

fn enc(p: &ProjectivePoint) -> Point {
    Pt::from_projective(p).to_point()
}

/// `enc` of each point (compressed SEC1, 33 zero bytes for the identity),
/// with one field inversion for all of them. `ps` is not empty (`k256`
/// panics on an empty batch).
fn enc_all(ps: &[ProjectivePoint]) -> Vec<Point> {
    <ProjectivePoint as BatchNormalize<[ProjectivePoint]>>::batch_normalize(ps)
        .iter()
        .map(|a| Point(a.to_bytes().into()))
        .collect()
}

fn dec_nonzero(p: &Point, what: &str) -> Result<Pt, Error> {
    let pt = Pt::from_point(p)?;
    if pt.is_identity() {
        return Err(bad(&format!("{what} is the identity")));
    }
    Ok(pt)
}

/// The context of a public-amount issuance: `H("licash/value/public",
/// purpose ‖ id)`, `id` naming the request it answers. Each output is
/// issued at its position in the request, so the hub and the wallet agree
/// on both without sending them. Live only for a hub's own lock
/// ([`own_lock_context`], used by funded notes); tests build the others.
pub fn public_context(purpose: &str, id: &[u8]) -> [u8; 32] {
    tagged_hash("licash/value/public", &[purpose.as_bytes(), &[0], id])
}

/// The purpose of the public context a hub's own lock's outputs are proven
/// under ([`own_lock_context`]).
pub const OWN_LOCK_PURPOSE: &str = "lock";

/// The context under which the amount of each output of a hub's own lock
/// of `hash` is proven public: at the output's position in the lock's pay
/// branch. The hub proves under it and the wallet that deposits to it
/// proves the same.
pub fn own_lock_context(hash: &[u8; 32]) -> [u8; 32] {
    public_context(OWN_LOCK_PURPOSE, hash)
}

/// `m = H_s("licash/value/m", P ‖ Q)`.
pub fn note_m(owner: &[u8; 32], hold: &[u8; 32]) -> Scalar {
    scalar_from_hash(&tagged_hash("licash/value/m", &[owner, hold]))
}

// ---------------------------------------------------------------------------
// Transcripts
// ---------------------------------------------------------------------------

struct Transcript {
    tag: &'static str,
    buf: Vec<u8>,
}

impl Transcript {
    fn new(tag: &'static str, ks: &Keyset, ctx: &[u8; 32], index: u32) -> Self {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(&ks.id);
        buf.extend_from_slice(ctx);
        buf.extend_from_slice(&index.to_le_bytes());
        Self { tag, buf }
    }

    fn pt(&mut self, p: &Pt) -> &mut Self {
        self.buf.extend_from_slice(&p.to_point().0);
        self
    }

    fn proj(&mut self, p: &ProjectivePoint) -> &mut Self {
        self.buf.extend_from_slice(&enc(p).0);
        self
    }

    fn point(&mut self, p: &Point) -> &mut Self {
        self.buf.extend_from_slice(&p.0);
        self
    }

    fn scalar(&mut self, s: &Scalar) -> &mut Self {
        self.buf.extend_from_slice(&s.to_bytes());
        self
    }

    fn u64(&mut self, n: u64) -> &mut Self {
        self.buf.extend_from_slice(&n.to_le_bytes());
        self
    }

    fn finish(&self) -> Scalar {
        scalar_from_hash(&tagged_hash(self.tag, &[&self.buf]))
    }

    fn finish_with_commits<const N: usize>(mut self, commits: [Pt; N]) -> Scalar {
        for a in &commits {
            self.pt(a);
        }
        self.finish()
    }
}

// ---------------------------------------------------------------------------
// Byte encodings
// ---------------------------------------------------------------------------

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn array<const N: usize>(&mut self) -> [u8; N] {
        let (head, tail) = self.0.split_at(N);
        self.0 = tail;
        head.try_into().expect("length checked by the caller")
    }

    fn point(&mut self) -> Point {
        Point(self.array())
    }

    fn scalar(&mut self) -> ScalarBytes {
        ScalarBytes(self.array())
    }
}

/// A fixed-size encoding: `BYTES` long, read only from exactly that.
trait Wire: Sized {
    const BYTES: usize;
    fn write(&self, out: &mut Vec<u8>);
    fn read(c: &mut Cursor) -> Result<Self, Error>;
}

fn put_point(out: &mut Vec<u8>, p: &Point) {
    out.extend_from_slice(&p.0);
}

fn put_scalar(out: &mut Vec<u8>, s: &ScalarBytes) {
    out.extend_from_slice(&s.0);
}

/// `to_bytes` and `from_bytes` of a [`Wire`] type: a wrong length is an error.
macro_rules! wire_methods {
    ($t:ty) => {
        impl $t {
            /// Its canonical bytes.
            pub fn to_bytes(&self) -> Vec<u8> {
                let mut out = Vec::with_capacity(<$t as Wire>::BYTES);
                self.write(&mut out);
                out
            }

            /// Parse exactly the canonical length; points and scalars are
            /// checked where the proof is.
            pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
                if bytes.len() != <$t as Wire>::BYTES {
                    return Err(bad(concat!(stringify!($t), " has the wrong length")));
                }
                Self::read(&mut Cursor(bytes))
            }
        }
    };
}

/// Hex in JSON, raw bytes in binary formats, as the crate's other fixed
/// strings are.
macro_rules! wire_serde {
    ($t:ty, $n:expr) => {
        impl Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                serialize_fixed(&self.to_bytes(), s)
            }
        }

        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let bytes = deserialize_fixed::<D, $n>(d, stringify!($t))?;
                Self::from_bytes(&bytes).map_err(serde::de::Error::custom)
            }
        }
    };
}

/// A proof of three scalars: `e` and two responses.
macro_rules! scalar_proof {
    ($(#[$doc:meta])* $name:ident { $($field:ident),+ }, $bytes:expr) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub struct $name {
            pub e: ScalarBytes,
            $(pub $field: ScalarBytes,)+
        }

        impl Wire for $name {
            const BYTES: usize = $bytes;
            fn write(&self, out: &mut Vec<u8>) {
                put_scalar(out, &self.e);
                $(put_scalar(out, &self.$field);)+
            }
            fn read(c: &mut Cursor) -> Result<Self, Error> {
                Ok(Self { e: c.scalar(), $($field: c.scalar(),)+ })
            }
        }

        wire_methods!($name);
    };
}

// ---------------------------------------------------------------------------
// Keysets
// ---------------------------------------------------------------------------

/// A [`Keyset`]'s bytes: `X0 ‖ Xr ‖ Xv ‖ Xm`.
pub const KEYSET_BYTES: usize = 4 * 33;

/// A hub's public parameters `X0 = x0·H`, `Xr = xr·G`, `Xv = xv·G`,
/// `Xm = xm·G`, none the identity.
#[derive(Clone, Copy)]
pub struct Keyset {
    x0: Pt,
    xr: Pt,
    xv: Pt,
    xm: Pt,
    id: [u8; 32],
}

impl Keyset {
    pub fn new(x0: &Point, xr: &Point, xv: &Point, xm: &Point) -> Result<Self, Error> {
        let pts = [x0, xr, xv, xm];
        let [px0, pxr, pxv, pxm] = pts.map(|p| dec_nonzero(p, "a keyset point"));
        let id = tagged_hash(
            "licash/value/keyset",
            &[&[VERSION, RANGE_BITS as u8], &x0.0, &xr.0, &xv.0, &xm.0],
        );
        Ok(Self {
            x0: px0?,
            xr: pxr?,
            xv: pxv?,
            xm: pxm?,
            id,
        })
    }

    /// The tagged hash of the version, the range width and the four points.
    pub fn id(&self) -> [u8; 32] {
        self.id
    }

    pub fn x0(&self) -> Point {
        self.x0.to_point()
    }
    pub fn xr(&self) -> Point {
        self.xr.to_point()
    }
    pub fn xv(&self) -> Point {
        self.xv.to_point()
    }
    pub fn xm(&self) -> Point {
        self.xm.to_point()
    }
}

impl PartialEq for Keyset {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Keyset {}

impl std::fmt::Debug for Keyset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Keyset({})", hex::encode(&self.id[..8]))
    }
}

impl Wire for Keyset {
    const BYTES: usize = KEYSET_BYTES;
    fn write(&self, out: &mut Vec<u8>) {
        for p in [&self.x0, &self.xr, &self.xv, &self.xm] {
            put_point(out, &p.to_point());
        }
    }
    fn read(c: &mut Cursor) -> Result<Self, Error> {
        let (x0, xr, xv, xm) = (c.point(), c.point(), c.point(), c.point());
        Keyset::new(&x0, &xr, &xv, &xm)
    }
}

wire_methods!(Keyset);
wire_serde!(Keyset, KEYSET_BYTES);

/// The hub's secrets: `(x0, xr, xv, xm)` and separate keys for issuance
/// nonces `u` and ephemeral proof scalars.
#[derive(Clone)]
pub struct IssuerKey {
    x0: Scalar,
    xr: Scalar,
    xv: Scalar,
    xm: Scalar,
    u_key: [u8; 32],
    proof_key: [u8; 32],
    keyset: Keyset,
}

impl std::fmt::Debug for IssuerKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "IssuerKey({:?})", self.keyset)
    }
}

fn derive_secret(seed: &[u8; 32], label: &str) -> Scalar {
    for counter in 0u8..=255 {
        let s = scalar_from_hash(&tagged_hash(
            "licash/value/key",
            &[seed, label.as_bytes(), &[counter]],
        ));
        if bool::from(NonZeroScalar::new(s).is_some()) {
            return s;
        }
    }
    unreachable!("a hash is zero mod n once in 2^256")
}

impl IssuerKey {
    /// The keyset a seed derives, always the same.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        let (x0, xr, xv, xm) = (
            derive_secret(seed, "x0"),
            derive_secret(seed, "xr"),
            derive_secret(seed, "xv"),
            derive_secret(seed, "xm"),
        );
        let u_key = tagged_hash("licash/value/u-key", &[seed]);
        let proof_key = tagged_hash("licash/value/proof-key", &[seed]);
        let keyset = Keyset::new(
            &enc(&(h().to_projective() * x0)),
            &enc(&(ProjectivePoint::GENERATOR * xr)),
            &enc(&(ProjectivePoint::GENERATOR * xv)),
            &enc(&(ProjectivePoint::GENERATOR * xm)),
        )
        .expect("a nonzero multiple of a point is not the identity");
        Self {
            x0,
            xr,
            xv,
            xm,
            u_key,
            proof_key,
            keyset,
        }
    }

    pub fn keyset(&self) -> &Keyset {
        &self.keyset
    }

    /// `u = H_s("licash/value/u", seed key ‖ keyset id ‖ ctx ‖ index ‖ C)`:
    /// never random, so a `C` is MACed under one `u` only.
    fn nonce(&self, ctx: &[u8; 32], index: u32, c: &Point) -> Result<Scalar, Error> {
        let u = scalar_from_hash(&tagged_hash(
            "licash/value/u",
            &[
                &self.u_key,
                &self.keyset.id,
                ctx,
                &index.to_le_bytes(),
                &c.0,
            ],
        ));
        if bool::from(NonZeroScalar::new(u).is_none()) {
            return Err(bad("a zero nonce"));
        }
        Ok(u)
    }

    /// `(u, U, C″, V′)` of a `C`.
    fn mac(&self, ctx: &[u8; 32], index: u32, c: &Point) -> Result<Mac, Error> {
        let c_pt = dec_nonzero(c, "C")?;
        let u = self.nonce(ctx, index, c)?;
        let u_pt = ProjectivePoint::GENERATOR * u;
        let c2 = c_pt.to_projective() + self.keyset.xr.to_projective();
        let v_prime = u_pt * self.x0 + c2 * u;
        Ok(Mac {
            u,
            u_pt,
            c2,
            v_prime,
        })
    }

    /// Share the OS draw across all roles so a repeated draw on the same
    /// statement reproduces the whole proof. Bump the nonce domain if the
    /// proof equations or challenge encoding change.
    fn proof_scalars<const N: usize>(
        &self,
        statement: &Transcript,
        aux: [u8; 32],
    ) -> Result<[Scalar; N], Error> {
        use bitcoin::hashes::{sha256, Hash, HashEngine, Hmac, HmacEngine};

        let mut base = HmacEngine::<sha256::Hash>::new(&self.proof_key);
        base.input(b"licash/value/proof-nonce/v1");
        base.input(statement.tag.as_bytes());
        base.input(&statement.buf);
        base.input(&aux);
        let mut scalars = [Scalar::ZERO; N];
        for (role, scalar) in scalars.iter_mut().enumerate() {
            *scalar = (0..=u8::MAX)
                .find_map(|counter| {
                    let mut engine = base.clone();
                    engine.input(&[role as u8, counter]);
                    let candidate = Hmac::from_engine(engine).to_byte_array();
                    ScalarBytes(candidate).to_nonzero().ok()
                })
                .map(|s| *s)
                .ok_or(Error::InvalidScalar)?;
        }
        Ok(scalars)
    }

    /// Issue `C` at position `index` of the context: `U = u·G`,
    /// `V′ = x0·U + u·(C + Xr)` and `π_is`.
    pub fn issue(&self, ctx: &[u8; 32], index: u32, c: &Point) -> Result<Issued, Error> {
        let m = self.mac(ctx, index, c)?;
        let statement = issue_challenge(
            &self.keyset,
            ctx,
            index,
            c,
            &Pt::from_projective(&m.u_pt),
            &Pt::from_projective(&m.v_prime),
        );
        let [a, b] = self.proof_scalars(&statement, os_aux()?)?;
        let g = ProjectivePoint::GENERATOR;
        let h = h().to_projective();
        let commits = [g * b, h * a, m.u_pt * a + m.c2 * b];
        let e = statement.finish_with_commits(commits.map(|p| Pt::from_projective(&p)));
        Ok(Issued::Plain {
            u: enc(&m.u_pt),
            v_prime: enc(&m.v_prime),
            proof: IssueProof {
                e: ScalarBytes::from_scalar(&e),
                s_x: ScalarBytes::from_scalar(&(a + e * self.x0)),
                s_u: ScalarBytes::from_scalar(&(b + e * m.u)),
            },
        })
    }

    /// Issue `C` sealed under the spend's `T = t·G`: `Ṽ = V′ + t·U` and
    /// `π_seal`, which proves that releasing `t` opens it to the issuance
    /// of `C` and to nothing else.
    pub fn seal(&self, ctx: &[u8; 32], index: u32, c: &Point, t: &Scalar) -> Result<Sealed, Error> {
        if bool::from(NonZeroScalar::new(*t).is_none()) {
            return Err(bad("a zero unlock key"));
        }
        let m = self.mac(ctx, index, c)?;
        let v_tilde = m.v_prime + m.u_pt * t;
        let t_pt = ProjectivePoint::GENERATOR * t;
        let statement = seal_challenge(
            &self.keyset,
            ctx,
            index,
            c,
            &Pt::from_projective(&m.u_pt),
            &Pt::from_projective(&v_tilde),
            &Pt::from_projective(&t_pt),
        );
        let [a, b, k] = self.proof_scalars(&statement, os_aux()?)?;
        let g = ProjectivePoint::GENERATOR;
        let h = h().to_projective();
        let commits = [g * b, h * a, g * k, m.u_pt * (a + k) + m.c2 * b];
        let e = statement.finish_with_commits(commits.map(|p| Pt::from_projective(&p)));
        Ok(Sealed {
            u: enc(&m.u_pt),
            v_tilde: enc(&v_tilde),
            proof: SealProof {
                e: ScalarBytes::from_scalar(&e),
                s_x: ScalarBytes::from_scalar(&(a + e * self.x0)),
                s_u: ScalarBytes::from_scalar(&(b + e * m.u)),
                s_t: ScalarBytes::from_scalar(&(k + e * t)),
            },
        })
    }
}

fn os_aux() -> Result<[u8; 32], Error> {
    use rand_core::RngCore;

    let mut aux = [0; 32];
    rand_core::OsRng
        .try_fill_bytes(&mut aux)
        .map_err(|_| bad("issuance proof randomness unavailable"))?;
    Ok(aux)
}

struct Mac {
    u: Scalar,
    u_pt: ProjectivePoint,
    c2: ProjectivePoint,
    v_prime: ProjectivePoint,
}

// ---------------------------------------------------------------------------
// Openings
// ---------------------------------------------------------------------------

/// A note's secrets: its amount, its owner and hold keys (`P`, `Q`) and its
/// blinding.
#[derive(Clone)]
pub struct Opening {
    pub v: u64,
    pub owner: [u8; 32],
    pub hold: [u8; 32],
    pub s: Scalar,
}

impl std::fmt::Debug for Opening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Opening(v: {}, ..)", self.v)
    }
}

impl Opening {
    pub fn m(&self) -> Scalar {
        note_m(&self.owner, &self.hold)
    }

    /// `C = v·Xv + m·Xm + s·G`.
    pub fn commitment(&self, ks: &Keyset) -> Point {
        self.commitment_pt(ks).to_point()
    }

    fn commitment_pt(&self, ks: &Keyset) -> Pt {
        msm(&[
            (ks.xv, Scalar::from(self.v)),
            (ks.xm, self.m()),
            (Pt::generator(), self.s),
        ])
    }

    /// `P ‖ Q`: what the hub records spent.
    pub fn identity(&self) -> [u8; 64] {
        let mut id = [0u8; 64];
        id[..32].copy_from_slice(&self.owner);
        id[32..].copy_from_slice(&self.hold);
        id
    }
}

// ---------------------------------------------------------------------------
// Issuance and seals
// ---------------------------------------------------------------------------

scalar_proof!(
    /// `π_is = PK{(x0, u): U = u·G ∧ X0 = x0·H ∧ V′ = x0·U + u·(C + Xr)}`.
    IssueProof { s_x, s_u },
    96
);

scalar_proof!(
    /// `π_seal = PK{(x0, u, t): U = u·G ∧ X0 = x0·H ∧ T = t·G ∧
    /// Ṽ = x0·U + u·(C + Xr) + t·U}`.
    SealProof { s_x, s_u, s_t },
    128
);

fn issue_challenge(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    u: &Pt,
    v_prime: &Pt,
) -> Transcript {
    let mut t = Transcript::new("licash/value/is", ks, ctx, index);
    t.point(c).pt(u).pt(v_prime);
    t
}

fn seal_challenge(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    u: &Pt,
    v_tilde: &Pt,
    t_pt: &Pt,
) -> Transcript {
    let mut t = Transcript::new("licash/value/seal", ks, ctx, index);
    t.point(c).pt(u).pt(v_tilde).pt(t_pt);
    t
}

/// `π_is` on `(C, U, V′)`.
fn issue_check(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    u: &Point,
    v_prime: &Point,
    proof: &IssueProof,
) -> Result<(), Error> {
    let (e, s_x, s_u) = (
        proof.e.to_scalar()?,
        proof.s_x.to_scalar()?,
        proof.s_u.to_scalar()?,
    );
    let u = dec_nonzero(u, "U")?;
    let v_prime = Pt::from_point(v_prime)?;
    let c2 = Pt::from_point(c)?.add(&ks.xr);
    let neg_e = -e;
    let commits = [
        msm(&[(Pt::generator(), s_u), (u, neg_e)]),
        msm(&[(h(), s_x), (ks.x0, neg_e)]),
        msm(&[(u, s_x), (c2, s_u), (v_prime, neg_e)]),
    ];
    if issue_challenge(ks, ctx, index, c, &u, &v_prime).finish_with_commits(commits) == e {
        Ok(())
    } else {
        Err(Error::BadDleq)
    }
}

/// `π_seal` on `(C, U, Ṽ, T)`.
#[allow(clippy::too_many_arguments)]
fn seal_check(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    u: &Point,
    v_tilde: &Point,
    t_pt: &Pt,
    proof: &SealProof,
) -> Result<(), Error> {
    let (e, s_x, s_u, s_t) = (
        proof.e.to_scalar()?,
        proof.s_x.to_scalar()?,
        proof.s_u.to_scalar()?,
        proof.s_t.to_scalar()?,
    );
    if t_pt.is_identity() {
        return Err(bad("T is the identity"));
    }
    let u = dec_nonzero(u, "U")?;
    let v_tilde = Pt::from_point(v_tilde)?;
    let c2 = Pt::from_point(c)?.add(&ks.xr);
    let neg_e = -e;
    let commits = [
        msm(&[(Pt::generator(), s_u), (u, neg_e)]),
        msm(&[(h(), s_x), (ks.x0, neg_e)]),
        msm(&[(Pt::generator(), s_t), (*t_pt, neg_e)]),
        msm(&[(u, s_x + s_t), (c2, s_u), (v_tilde, neg_e)]),
    ];
    if seal_challenge(ks, ctx, index, c, &u, &v_tilde, t_pt).finish_with_commits(commits) == e {
        Ok(())
    } else {
        Err(Error::BadDleq)
    }
}

/// The hub's sealed answer for a `C`: `U`, `Ṽ = V′ + t·U` and `π_seal`.
/// Until `t` is released it verifies as sealed ([`Sealed::verify`]) and
/// never as issued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub u: Point,
    pub v_tilde: Point,
    pub proof: SealProof,
}

/// A [`Sealed`]'s bytes: `U ‖ Ṽ ‖ π_seal`.
pub const SEALED_BYTES: usize = 33 + 33 + 128;

impl Wire for Sealed {
    const BYTES: usize = SEALED_BYTES;
    fn write(&self, out: &mut Vec<u8>) {
        put_point(out, &self.u);
        put_point(out, &self.v_tilde);
        self.proof.write(out);
    }
    fn read(c: &mut Cursor) -> Result<Self, Error> {
        Ok(Self {
            u: c.point(),
            v_tilde: c.point(),
            proof: SealProof::read(c)?,
        })
    }
}

wire_methods!(Sealed);

impl Sealed {
    /// The payer's check before the unlock key is released: this answer
    /// seals the issuance of `c` under `t_pt = T`.
    pub fn verify(
        &self,
        ks: &Keyset,
        ctx: &[u8; 32],
        index: u32,
        c: &Point,
        t_pt: &Point,
    ) -> Result<(), Error> {
        let t_pt = Pt::from_point(t_pt)?;
        seal_check(
            ks,
            ctx,
            index,
            c,
            &self.u,
            &self.v_tilde,
            &t_pt,
            &self.proof,
        )
    }

    /// With the released `t`: the note's issuance `V′ = Ṽ − t·U`, checkable
    /// by anyone from `(U, Ṽ, t, π_seal)` ([`Issued::verify`]).
    pub fn open(&self, t: &Scalar) -> Issued {
        Issued::Sealed {
            u: self.u,
            v_tilde: self.v_tilde,
            t: ScalarBytes::from_scalar(t),
            proof: self.proof,
        }
    }
}

/// A note's issuance, as a claim publishes it: `(U, V′, π_is)` or the
/// opened seal `(U, Ṽ, t, π_seal)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issued {
    Plain {
        u: Point,
        v_prime: Point,
        proof: IssueProof,
    },
    Sealed {
        u: Point,
        v_tilde: Point,
        t: ScalarBytes,
        proof: SealProof,
    },
}

/// A plain [`Issued`]'s bytes: `0 ‖ U ‖ V′ ‖ π_is`.
pub const ISSUED_PLAIN_BYTES: usize = 1 + 33 + 33 + 96;
/// An opened seal's [`Issued`] bytes: `1 ‖ U ‖ Ṽ ‖ t ‖ π_seal`.
pub const ISSUED_SEALED_BYTES: usize = 1 + 33 + 33 + 32 + 128;

impl Issued {
    pub fn u(&self) -> &Point {
        match self {
            Issued::Plain { u, .. } | Issued::Sealed { u, .. } => u,
        }
    }

    fn v_prime_proj(&self) -> Result<ProjectivePoint, Error> {
        match self {
            Issued::Plain { v_prime, .. } => v_prime.to_projective(),
            Issued::Sealed { u, v_tilde, t, .. } => {
                Ok(v_tilde.to_projective()? - u.to_projective()? * t.to_scalar()?)
            }
        }
    }

    /// `V′`.
    pub fn v_prime(&self) -> Result<Point, Error> {
        Ok(enc(&self.v_prime_proj()?))
    }

    /// The note was issued: `U ≠ 0` and the proof holds for the commitment
    /// of `opening` under `ks`, in this context and position. Runs in the
    /// zkVM.
    pub fn verify(
        &self,
        ks: &Keyset,
        ctx: &[u8; 32],
        index: u32,
        opening: &Opening,
    ) -> Result<(), Error> {
        let c = opening.commitment(ks);
        match self {
            Issued::Plain { u, v_prime, proof } => {
                issue_check(ks, ctx, index, &c, u, v_prime, proof)
            }
            Issued::Sealed {
                u,
                v_tilde,
                t,
                proof,
            } => {
                let t_pt = gen_mul(&t.to_scalar()?);
                seal_check(ks, ctx, index, &c, u, v_tilde, &t_pt, proof)
            }
        }
    }

    /// The bytes of either kind, by their first byte.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ISSUED_SEALED_BYTES);
        match self {
            Issued::Plain { u, v_prime, proof } => {
                out.push(0);
                put_point(&mut out, u);
                put_point(&mut out, v_prime);
                proof.write(&mut out);
            }
            Issued::Sealed {
                u,
                v_tilde,
                t,
                proof,
            } => {
                out.push(1);
                put_point(&mut out, u);
                put_point(&mut out, v_tilde);
                put_scalar(&mut out, t);
                proof.write(&mut out);
            }
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let mut c = Cursor(bytes);
        match (bytes.first(), bytes.len()) {
            (Some(0), ISSUED_PLAIN_BYTES) => {
                c.array::<1>();
                Ok(Issued::Plain {
                    u: c.point(),
                    v_prime: c.point(),
                    proof: IssueProof::read(&mut c)?,
                })
            }
            (Some(1), ISSUED_SEALED_BYTES) => {
                c.array::<1>();
                Ok(Issued::Sealed {
                    u: c.point(),
                    v_tilde: c.point(),
                    t: c.scalar(),
                    proof: SealProof::read(&mut c)?,
                })
            }
            _ => Err(bad("Issued has an unknown kind or the wrong length")),
        }
    }
}

/// A held note: its opening and its issuance.
#[derive(Clone, Debug)]
pub struct Note {
    pub opening: Opening,
    pub issued: Issued,
}

/// A MAC `(U, V)` on `(v, m)`: `V = (x0 + xr + v·xv + m·xm)·U`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacPoints {
    pub u: Point,
    pub v: Point,
}

impl Note {
    /// `(U, V′ − s·U)`.
    pub fn mac(&self) -> Result<MacPoints, Error> {
        let u = self.issued.u().to_projective()?;
        let v = self.issued.v_prime_proj()? - u * self.opening.s;
        Ok(MacPoints {
            u: enc(&u),
            v: enc(&v),
        })
    }
}

// ---------------------------------------------------------------------------
// Public amount
// ---------------------------------------------------------------------------

scalar_proof!(
    /// `PK{(m, s): C − v·Xv = m·Xm + s·G}` for a public `v`.
    PublicProof { s_m, s_s },
    96
);

fn public_challenge(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    v: u64,
    c: &Point,
    commit: &Pt,
) -> Scalar {
    let mut t = Transcript::new("licash/value/public", ks, ctx, index);
    t.u64(v).point(c).pt(commit);
    t.finish()
}

/// Prove the knowledge of `(m, s)` of `opening`'s commitment, whose amount
/// is public.
pub fn public_prove(ks: &Keyset, ctx: &[u8; 32], index: u32, opening: &Opening) -> PublicProof {
    let (a, b) = (random_scalar(), random_scalar());
    let commit = ks.xm.to_projective() * a + ProjectivePoint::GENERATOR * b;
    let c = opening.commitment(ks);
    let e = public_challenge(ks, ctx, index, opening.v, &c, &Pt::from_projective(&commit));
    PublicProof {
        e: ScalarBytes::from_scalar(&e),
        s_m: ScalarBytes::from_scalar(&(a + e * opening.m())),
        s_s: ScalarBytes::from_scalar(&(b + e * opening.s)),
    }
}

/// `C` commits to the public `v`: `C − v·Xv` is `m·Xm + s·G` of a prover
/// who knows `(m, s)`. Runs in the zkVM.
pub fn public_verify(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    v: u64,
    c: &Point,
    proof: &PublicProof,
) -> Result<(), Error> {
    let (e, s_m, s_s) = (
        proof.e.to_scalar()?,
        proof.s_m.to_scalar()?,
        proof.s_s.to_scalar()?,
    );
    let neg_e = -e;
    let y = msm(&[(Pt::from_point(c)?, Scalar::ONE), (ks.xv, -Scalar::from(v))]);
    let commit = msm(&[(ks.xm, s_m), (Pt::generator(), s_s), (y, neg_e)]);
    if public_challenge(ks, ctx, index, v, c, &commit) == e {
        Ok(())
    } else {
        Err(Error::BadDleq)
    }
}

// ---------------------------------------------------------------------------
// Range proofs
// ---------------------------------------------------------------------------

/// A [`RangeProof`]'s bytes: version, `e`, `s_m`, `s_s`, then per bit
/// `B ‖ e0 ‖ s0 ‖ s1`.
pub const RANGE_PROOF_BYTES: usize = 1 + 3 * 32 + RANGE_BITS * (33 + 3 * 32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BitProof {
    b: Point,
    e0: ScalarBytes,
    s0: ScalarBytes,
    s1: ScalarBytes,
}

/// `C` commits to `v < 2^48`: 48 bit commitments `B_i = b_i·Xv + ρ_i·G`,
/// each proved 0 or 1 (Cramer, Damgård, Schoenmakers OR-proofs under one
/// challenge `e`), and `PK{(m, s′): C − Σ 2^i·B_i = m·Xm + s′·G}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeProof {
    e: ScalarBytes,
    s_m: ScalarBytes,
    s_s: ScalarBytes,
    bits: Vec<BitProof>,
}

impl Wire for RangeProof {
    const BYTES: usize = RANGE_PROOF_BYTES;
    fn write(&self, out: &mut Vec<u8>) {
        out.push(VERSION);
        put_scalar(out, &self.e);
        put_scalar(out, &self.s_m);
        put_scalar(out, &self.s_s);
        for bit in &self.bits {
            put_point(out, &bit.b);
            put_scalar(out, &bit.e0);
            put_scalar(out, &bit.s0);
            put_scalar(out, &bit.s1);
        }
    }
    fn read(c: &mut Cursor) -> Result<Self, Error> {
        if c.array::<1>()[0] != VERSION {
            return Err(bad("unknown range proof version"));
        }
        let (e, s_m, s_s) = (c.scalar(), c.scalar(), c.scalar());
        let bits = (0..RANGE_BITS)
            .map(|_| BitProof {
                b: c.point(),
                e0: c.scalar(),
                s0: c.scalar(),
                s1: c.scalar(),
            })
            .collect();
        Ok(Self { e, s_m, s_s, bits })
    }
}

wire_methods!(RangeProof);
wire_serde!(RangeProof, RANGE_PROOF_BYTES);

fn range_challenge(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    bits: &[Point],
    commits: &[Point],
) -> Scalar {
    let mut t = Transcript::new("licash/value/range", ks, ctx, index);
    t.point(c);
    for b in bits {
        t.point(b);
    }
    for a in commits {
        t.point(a);
    }
    t.finish()
}

/// Prove that `opening`'s amount is below `2^48`.
pub fn range_prove(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    opening: &Opening,
) -> Result<RangeProof, Error> {
    if opening.v >> RANGE_BITS != 0 {
        return Err(bad("amount does not fit the range"));
    }
    let bits: [u8; RANGE_BITS] = std::array::from_fn(|i| ((opening.v >> i) & 1) as u8);
    Ok(range_prove_bits(
        ks,
        ctx,
        index,
        &opening.commitment(ks),
        &opening.m(),
        &opening.s,
        &bits,
    ))
}

/// The prover for given digits `bits` of the committed value: an honest
/// digit is 0 or 1, and any other is proved as if it were 1 (and fails to
/// verify). Tests forge with it.
fn range_prove_bits(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    m: &Scalar,
    s: &Scalar,
    bits: &[u8; RANGE_BITS],
) -> RangeProof {
    let xv = ks.xv.to_projective();
    let xm = ks.xm.to_projective();
    let mul_g = |k: &Scalar| ProjectivePoint::mul_by_generator(k);

    let rho: Vec<Scalar> = (0..RANGE_BITS).map(|_| random_scalar()).collect();
    // `B_i = b_i·Xv + ρ_i·G`, `b_i` selected without branching.
    let big_b: Vec<ProjectivePoint> = bits
        .iter()
        .zip(&rho)
        .map(|(b, r)| {
            let low = mul_g(r);
            ProjectivePoint::conditional_select(&low, &(low + xv), Choice::from((*b != 0) as u8))
        })
        .collect();
    let b_points = enc_all(&big_b);

    // Per bit: the real branch's nonce, the fake branch's challenge and
    // response, and both commitments. Branch 0 proves `B = ρ·G`, branch 1
    // proves `B − Xv = ρ·G`. With the fake branch's `(e′, s′)`, its
    // commitment is `s′·G − e′·T = (s′ − e′ρ)·G ∓ e′·Xv`, the sign `−` when
    // the fake branch is 0 (`b = 1`, `T = B = ρ·G + Xv`) and `+` when it is
    // 1 (`T = B − Xv = ρ·G − Xv` at `b = 0`).
    let mut ks_nonce = Vec::new();
    let mut fake = Vec::new();
    let mut commits = Vec::with_capacity(2 * RANGE_BITS + 1);
    for (b, r) in bits.iter().zip(&rho) {
        let real_one = Choice::from((*b != 0) as u8);
        let (k, e_fake, s_fake) = (random_scalar(), random_scalar(), random_scalar());
        let a_real = mul_g(&k);
        let e_xv = Scalar::conditional_select(&e_fake, &-e_fake, !real_one);
        let a_fake = mul_g(&(s_fake - e_fake * r)) - xv * e_xv;
        commits.push(ProjectivePoint::conditional_select(
            &a_real, &a_fake, real_one,
        ));
        commits.push(ProjectivePoint::conditional_select(
            &a_fake, &a_real, real_one,
        ));
        ks_nonce.push(k);
        fake.push((e_fake, s_fake));
    }

    // The link: `C − Σ 2^i·B_i = m·Xm + s′·G`.
    let weight = |i: usize| Scalar::from(1u64 << i);
    let rho_total = rho
        .iter()
        .enumerate()
        .fold(Scalar::ZERO, |acc, (i, r)| acc + weight(i) * r);
    let (alpha, beta) = (random_scalar(), random_scalar());
    commits.push(ProjectivePoint::lincomb(
        &xm,
        &alpha,
        &ProjectivePoint::GENERATOR,
        &beta,
    ));

    let e = range_challenge(ks, ctx, index, c, &b_points, &enc_all(&commits));

    let mut out = Vec::with_capacity(RANGE_BITS);
    for (i, b) in bits.iter().enumerate() {
        let real_one = Choice::from((*b != 0) as u8);
        let (e_fake, s_fake) = fake[i];
        let e_real = e - e_fake;
        let s_real = ks_nonce[i] + e_real * rho[i];
        let e0 = Scalar::conditional_select(&e_real, &e_fake, real_one);
        let s0 = Scalar::conditional_select(&s_real, &s_fake, real_one);
        let s1 = Scalar::conditional_select(&s_fake, &s_real, real_one);
        out.push(BitProof {
            b: b_points[i],
            e0: ScalarBytes::from_scalar(&e0),
            s0: ScalarBytes::from_scalar(&s0),
            s1: ScalarBytes::from_scalar(&s1),
        });
    }
    RangeProof {
        e: ScalarBytes::from_scalar(&e),
        s_m: ScalarBytes::from_scalar(&(alpha + e * m)),
        s_s: ScalarBytes::from_scalar(&(beta + e * (*s - rho_total))),
        bits: out,
    }
}

/// `C` commits to an amount below `2^48`.
pub fn range_verify(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    proof: &RangeProof,
) -> Result<(), Error> {
    if proof.bits.len() != RANGE_BITS {
        return Err(bad("a range proof has 48 bits"));
    }
    let xv = ks.xv.to_projective();
    let xm = ks.xm.to_projective();
    let e = proof.e.to_scalar()?;
    let c_pt = c.to_projective()?;

    let mut b_points = Vec::with_capacity(RANGE_BITS);
    let mut commits = Vec::with_capacity(2 * RANGE_BITS + 1);
    let mut bs = Vec::with_capacity(RANGE_BITS);
    for bit in &proof.bits {
        let big_b = bit.b.to_projective()?;
        let (e0, s0, s1) = (
            bit.e0.to_scalar()?,
            bit.s0.to_scalar()?,
            bit.s1.to_scalar()?,
        );
        let e1 = e - e0;
        commits.push(ProjectivePoint::mul_by_generator(&s0) - big_b * e0);
        commits.push(ProjectivePoint::mul_by_generator(&s1) - (big_b - xv) * e1);
        bs.push(big_b);
        b_points.push(bit.b);
    }
    // `Σ 2^i·B_i` by Horner's rule: doublings, no multiplication.
    let weighted = bs
        .iter()
        .rev()
        .fold(ProjectivePoint::IDENTITY, |acc, b| acc.double() + b);
    let y = c_pt - weighted;
    let (s_m, s_s) = (proof.s_m.to_scalar()?, proof.s_s.to_scalar()?);
    commits.push(
        ProjectivePoint::mul_by_generator(&s_s) + ProjectivePoint::lincomb(&xm, &s_m, &y, &-e),
    );
    if range_challenge(ks, ctx, index, c, &b_points, &enc_all(&commits)) == e {
        Ok(())
    } else {
        Err(Error::BadDleq)
    }
}

// ---------------------------------------------------------------------------
// Showing a note
// ---------------------------------------------------------------------------

scalar_proof!(
    /// `PK{(v, r_v, r′, ρ): Z = r_v·Xv − r′·H ∧ C_v = v·U* + r_v·G ∧
    /// D = v·Xv + ρ·G}`, `v` shared by the second and third.
    ShowProof {
        s_v,
        s_rv,
        s_rp,
        s_rho
    },
    160
);

/// A note shown: its re-randomized MAC `(U*, C_V)`, a commitment `C_v` to
/// its amount under `U*`, `D = v·Xv + ρ·G` for the balance, and the proof.
/// The hub computes `Z` itself and the proof hashes it unsent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub u_star: Point,
    pub c_v_big: Point,
    pub c_v: Point,
    pub d: Point,
    pub proof: ShowProof,
}

/// A [`Shown`]'s bytes: `U* ‖ C_V ‖ C_v ‖ D ‖ π`.
pub const SHOWN_BYTES: usize = 4 * 33 + 160;

impl Wire for Shown {
    const BYTES: usize = SHOWN_BYTES;
    fn write(&self, out: &mut Vec<u8>) {
        for p in [&self.u_star, &self.c_v_big, &self.c_v, &self.d] {
            put_point(out, p);
        }
        self.proof.write(out);
    }
    fn read(c: &mut Cursor) -> Result<Self, Error> {
        Ok(Self {
            u_star: c.point(),
            c_v_big: c.point(),
            c_v: c.point(),
            d: c.point(),
            proof: ShowProof::read(c)?,
        })
    }
}

wire_methods!(Shown);

#[allow(clippy::too_many_arguments)]
fn show_challenge(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    m: &Scalar,
    z: &ProjectivePoint,
    shown: [&Point; 4],
    commits: [&ProjectivePoint; 3],
) -> Scalar {
    let mut t = Transcript::new("licash/value/show", ks, ctx, index);
    t.scalar(m).proj(z);
    for p in shown {
        t.point(p);
    }
    for a in commits {
        t.proj(a);
    }
    t.finish()
}

/// Show `note` at position `index` of the context: the blinding `ρ` of `D`
/// goes to the branch's balance proof.
pub fn show(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    note: &Note,
) -> Result<(Shown, Scalar), Error> {
    let op = &note.opening;
    let g = ProjectivePoint::GENERATOR;
    let xv = ks.xv.to_projective();
    let hp = h().to_projective();
    let m = op.m();
    let v = Scalar::from(op.v);

    let u = dec_nonzero(note.issued.u(), "U")?.to_projective();
    let mac_v = note.issued.v_prime_proj()? - u * op.s;
    let (r, r_p, r_v, rho) = (
        random_scalar(),
        random_scalar(),
        random_scalar(),
        random_scalar(),
    );
    let u_star = u * r;
    let c_v_big = mac_v * r + hp * r_p;
    let c_v = u_star * v + g * r_v;
    let d = xv * v + g * rho;
    let z = xv * r_v - hp * r_p;

    let (a_v, a_rv, a_rp, a_rho) = (
        random_scalar(),
        random_scalar(),
        random_scalar(),
        random_scalar(),
    );
    let commits = [
        xv * a_rv - hp * a_rp,
        u_star * a_v + g * a_rv,
        xv * a_v + g * a_rho,
    ];
    let points = [enc(&u_star), enc(&c_v_big), enc(&c_v), enc(&d)];
    let e = show_challenge(
        ks,
        ctx,
        index,
        &m,
        &z,
        [&points[0], &points[1], &points[2], &points[3]],
        [&commits[0], &commits[1], &commits[2]],
    );
    let shown = Shown {
        u_star: points[0],
        c_v_big: points[1],
        c_v: points[2],
        d: points[3],
        proof: ShowProof {
            e: ScalarBytes::from_scalar(&e),
            s_v: ScalarBytes::from_scalar(&(a_v + e * v)),
            s_rv: ScalarBytes::from_scalar(&(a_rv + e * r_v)),
            s_rp: ScalarBytes::from_scalar(&(a_rp + e * r_p)),
            s_rho: ScalarBytes::from_scalar(&(a_rho + e * rho)),
        },
    };
    Ok((shown, rho))
}

impl Shown {
    /// The hub's check of a shown note whose `m` it recomputed from `P ‖ Q`
    /// ([`note_m`]): `U* ≠ 0`, `Z = (x0 + xr + m·xm)·U* + xv·C_v − C_V` and
    /// the proof. Returns `D` for the branch's balance.
    pub fn verify(
        &self,
        key: &IssuerKey,
        ctx: &[u8; 32],
        index: u32,
        m: &Scalar,
    ) -> Result<Point, Error> {
        let ks = &key.keyset;
        let g = ProjectivePoint::GENERATOR;
        let xv = ks.xv.to_projective();
        let hp = h().to_projective();
        let u_star = dec_nonzero(&self.u_star, "U*")?.to_projective();
        let c_v_big = self.c_v_big.to_projective()?;
        let c_v = self.c_v.to_projective()?;
        let d = self.d.to_projective()?;
        let z = u_star * (key.x0 + key.xr + *m * key.xm) + c_v * key.xv - c_v_big;

        let p = &self.proof;
        let (e, s_v, s_rv, s_rp, s_rho) = (
            p.e.to_scalar()?,
            p.s_v.to_scalar()?,
            p.s_rv.to_scalar()?,
            p.s_rp.to_scalar()?,
            p.s_rho.to_scalar()?,
        );
        let commits = [
            xv * s_rv - hp * s_rp - z * e,
            u_star * s_v + g * s_rv - c_v * e,
            xv * s_v + g * s_rho - d * e,
        ];
        let shown = [&self.u_star, &self.c_v_big, &self.c_v, &self.d];
        let want = show_challenge(
            ks,
            ctx,
            index,
            m,
            &z,
            shown,
            [&commits[0], &commits[1], &commits[2]],
        );
        if want == e {
            Ok(self.d)
        } else {
            Err(Error::BadDleq)
        }
    }
}

// ---------------------------------------------------------------------------
// Balance
// ---------------------------------------------------------------------------

scalar_proof!(
    /// `PK{(a, b): Σ D_k − Σ C_j − f·Xv = a·G + b·Xm}`.
    BalanceProof { s_a, s_b },
    96
);

fn balance_challenge(
    ks: &Keyset,
    ctx: &[u8; 32],
    branch: u32,
    ds: &[Point],
    cs: &[Point],
    fee: u64,
    commit: &ProjectivePoint,
) -> Scalar {
    let mut t = Transcript::new("licash/value/balance", ks, ctx, branch);
    t.u64(ds.len() as u64);
    for d in ds {
        t.point(d);
    }
    t.u64(cs.len() as u64);
    for c in cs {
        t.point(c);
    }
    t.u64(fee).proj(commit);
    t.finish()
}

fn check_counts(ds: usize, cs: usize) -> Result<(), Error> {
    if ds > MAX_INPUTS || cs > MAX_OUTPUTS {
        return Err(bad("too many inputs or outputs"));
    }
    Ok(())
}

/// Prove a branch balanced: the shown inputs' `ds` and blindings `rhos`,
/// the outputs' openings and the public fee `fee`. `a = Σ ρ_k − Σ s_j`,
/// `b = −Σ m_j`; the proof exists only when the amounts balance.
pub fn balance_prove(
    ks: &Keyset,
    ctx: &[u8; 32],
    branch: u32,
    ds: &[Point],
    rhos: &[Scalar],
    outputs: &[Opening],
    fee: u64,
) -> Result<BalanceProof, Error> {
    check_counts(ds.len(), outputs.len())?;
    if ds.len() != rhos.len() {
        return Err(bad("a blinding for each input"));
    }
    let cs: Vec<Point> = outputs.iter().map(|o| o.commitment(ks)).collect();
    let a_wit = rhos.iter().sum::<Scalar>() - outputs.iter().map(|o| o.s).sum::<Scalar>();
    let b_wit = -outputs.iter().map(|o| o.m()).sum::<Scalar>();
    let (alpha, beta) = (random_scalar(), random_scalar());
    let commit = ProjectivePoint::GENERATOR * alpha + ks.xm.to_projective() * beta;
    let e = balance_challenge(ks, ctx, branch, ds, &cs, fee, &commit);
    Ok(BalanceProof {
        e: ScalarBytes::from_scalar(&e),
        s_a: ScalarBytes::from_scalar(&(alpha + e * a_wit)),
        s_b: ScalarBytes::from_scalar(&(beta + e * b_wit)),
    })
}

/// A branch's inputs `ds` equal its outputs `cs` and its public `fee`.
pub fn balance_verify(
    ks: &Keyset,
    ctx: &[u8; 32],
    branch: u32,
    ds: &[Point],
    cs: &[Point],
    fee: u64,
    proof: &BalanceProof,
) -> Result<(), Error> {
    check_counts(ds.len(), cs.len())?;
    let (e, s_a, s_b) = (
        proof.e.to_scalar()?,
        proof.s_a.to_scalar()?,
        proof.s_b.to_scalar()?,
    );
    let mut y = -(ks.xv.to_projective() * Scalar::from(fee));
    for d in ds {
        y += d.to_projective()?;
    }
    for c in cs {
        y -= c.to_projective()?;
    }
    let commit = ProjectivePoint::GENERATOR * s_a + ks.xm.to_projective() * s_b - y * e;
    if balance_challenge(ks, ctx, branch, ds, cs, fee, &commit) == e {
        Ok(())
    } else {
        Err(Error::BadDleq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTX: [u8; 32] = [9; 32];

    fn setup() -> (IssuerKey, Opening) {
        let key = IssuerKey::from_seed(&[1; 32]);
        let opening = Opening {
            v: 0,
            owner: [3; 32],
            hold: [4; 32],
            s: random_scalar(),
        };
        (key, opening)
    }

    #[test]
    fn issuance_hedge_binds_every_role_even_with_repeated_os_bytes() {
        let key = IssuerKey::from_seed(&[1; 32]);
        let c = Point(H_BYTES);
        let m = key.mac(&CTX, 3, &c).unwrap();
        let aux = [0; 32];
        let u = Pt::from_projective(&m.u_pt);
        let v = Pt::from_projective(&m.v_prime);
        let issue = |ks, ctx, index, c| issue_challenge(ks, ctx, index, c, &u, &v);
        let ks = key.keyset();
        let statement = issue(ks, &CTX, 3, &c);
        let plain = key.proof_scalars::<2>(&statement, aux).unwrap();
        assert_eq!(plain, key.proof_scalars(&statement, aux).unwrap());
        assert_ne!(plain[0], plain[1]);
        let other = IssuerKey::from_seed(&[2; 32]);
        let other_c = enc(&ProjectivePoint::GENERATOR);
        for changed in [
            key.proof_scalars::<2>(&statement, [1; 32]),
            key.proof_scalars(&issue(ks, &[8; 32], 3, &c), aux),
            key.proof_scalars(&issue(ks, &CTX, 4, &c), aux),
            key.proof_scalars(&issue(ks, &CTX, 3, &other_c), aux),
            other.proof_scalars(&statement, aux),
            key.proof_scalars(&issue(other.keyset(), &CTX, 3, &c), aux),
        ] {
            for s in changed.unwrap() {
                assert!(!plain.contains(&s));
            }
        }

        let seal = |v, t, bytes| {
            let statement = seal_challenge(
                ks,
                &CTX,
                3,
                &c,
                &u,
                &Pt::from_projective(&v),
                &Pt::from_projective(&t),
            );
            key.proof_scalars::<3>(&statement, bytes).unwrap()
        };
        let t = ProjectivePoint::GENERATOR;
        let v = m.v_prime + m.u_pt;
        let sealed = seal(v, t, aux);
        assert_eq!(sealed, seal(v, t, aux));
        for (i, s) in sealed.iter().enumerate() {
            assert!(!plain.contains(s));
            assert!(!sealed[..i].contains(s));
        }
        for changed in [seal(v, t, [1; 32]), seal(v, -t, aux), seal(-v, t, aux)] {
            for s in changed {
                assert!(!sealed.contains(&s));
            }
        }
        assert!(!plain.contains(&Scalar::ZERO));
        assert!(!sealed.contains(&Scalar::ZERO));
    }

    /// The straightforward range prover (a generic multiplication for every
    /// product, one inversion per point): the reference the optimized
    /// [`range_prove_bits`] must stay bit-compatible with.
    fn naive_range_prove(ks: &Keyset, ctx: &[u8; 32], index: u32, op: &Opening) -> RangeProof {
        let g = ProjectivePoint::GENERATOR;
        let (xv, xm) = (ks.xv.to_projective(), ks.xm.to_projective());
        let c = op.commitment(ks);
        let bits: Vec<bool> = (0..RANGE_BITS).map(|i| (op.v >> i) & 1 == 1).collect();
        let rho: Vec<Scalar> = bits.iter().map(|_| random_scalar()).collect();
        let big_b: Vec<ProjectivePoint> = bits
            .iter()
            .zip(&rho)
            .map(|(b, r)| xv * Scalar::from(*b as u64) + g * r)
            .collect();
        let b_points: Vec<Point> = big_b.iter().map(enc).collect();
        let (mut nonce, mut fake, mut commits) = (vec![], vec![], vec![]);
        for (i, b) in bits.iter().enumerate() {
            let (k, e_f, s_f) = (random_scalar(), random_scalar(), random_scalar());
            let target = if *b { big_b[i] } else { big_b[i] - xv };
            let (a_real, a_fake) = (g * k, g * s_f - target * e_f);
            let (a0, a1) = if *b {
                (a_fake, a_real)
            } else {
                (a_real, a_fake)
            };
            commits.push(enc(&a0));
            commits.push(enc(&a1));
            nonce.push(k);
            fake.push((e_f, s_f));
        }
        let rho_total = rho.iter().enumerate().fold(Scalar::ZERO, |acc, (i, r)| {
            acc + Scalar::from(1u64 << i) * r
        });
        let (alpha, beta) = (random_scalar(), random_scalar());
        commits.push(enc(&(xm * alpha + g * beta)));
        let e = range_challenge(ks, ctx, index, &c, &b_points, &commits);
        let out = (0..RANGE_BITS)
            .map(|i| {
                let (e_f, s_f) = fake[i];
                let (e_r, s_r) = (e - e_f, nonce[i] + (e - e_f) * rho[i]);
                let (e0, s0, s1) = if bits[i] {
                    (e_f, s_f, s_r)
                } else {
                    (e_r, s_r, s_f)
                };
                BitProof {
                    b: b_points[i],
                    e0: ScalarBytes::from_scalar(&e0),
                    s0: ScalarBytes::from_scalar(&s0),
                    s1: ScalarBytes::from_scalar(&s1),
                }
            })
            .collect();
        RangeProof {
            e: ScalarBytes::from_scalar(&e),
            s_m: ScalarBytes::from_scalar(&(alpha + e * op.m())),
            s_s: ScalarBytes::from_scalar(&(beta + e * (op.s - rho_total))),
            bits: out,
        }
    }

    /// The straightforward range verifier, as [`naive_range_prove`].
    fn naive_range_verify(
        ks: &Keyset,
        ctx: &[u8; 32],
        index: u32,
        c: &Point,
        proof: &RangeProof,
    ) -> bool {
        let g = ProjectivePoint::GENERATOR;
        let (xv, xm) = (ks.xv.to_projective(), ks.xm.to_projective());
        let e = proof.e.to_scalar().unwrap();
        let (mut b_points, mut commits) = (vec![], vec![]);
        let mut weighted = ProjectivePoint::IDENTITY;
        for (i, bit) in proof.bits.iter().enumerate() {
            let big_b = bit.b.to_projective().unwrap();
            let (e0, s0, s1) = (
                bit.e0.to_scalar().unwrap(),
                bit.s0.to_scalar().unwrap(),
                bit.s1.to_scalar().unwrap(),
            );
            commits.push(enc(&(g * s0 - big_b * e0)));
            commits.push(enc(&(g * s1 - (big_b - xv) * (e - e0))));
            weighted += big_b * Scalar::from(1u64 << i);
            b_points.push(bit.b);
        }
        let y = c.to_projective().unwrap() - weighted;
        let (s_m, s_s) = (
            proof.s_m.to_scalar().unwrap(),
            proof.s_s.to_scalar().unwrap(),
        );
        commits.push(enc(&(xm * s_m + g * s_s - y * e)));
        range_challenge(ks, ctx, index, c, &b_points, &commits) == e
    }

    /// The optimized prover and verifier agree with the straightforward
    /// ones, on amounts with no, all, and mixed bits set.
    #[test]
    fn optimized_range_proofs_match_the_naive_ones() {
        let (key, mut op) = setup();
        let ks = key.keyset();
        for v in [0, 1, (1 << RANGE_BITS) - 1, 0xA5A5_A5A5_A5A5, 1 << 47] {
            op.v = v;
            let c = op.commitment(ks);
            let fast = range_prove(ks, &CTX, 7, &op).unwrap();
            let slow = naive_range_prove(ks, &CTX, 7, &op);
            assert!(naive_range_verify(ks, &CTX, 7, &c, &fast), "v = {v}");
            assert!(naive_range_verify(ks, &CTX, 7, &c, &slow), "v = {v}");
            range_verify(ks, &CTX, 7, &c, &slow).unwrap();
            range_verify(ks, &CTX, 7, &c, &fast).unwrap();
        }
    }

    /// `enc_all` is `enc` for each point, the identity included.
    #[test]
    fn enc_all_matches_enc() {
        let ps: Vec<ProjectivePoint> = (1..6u64)
            .map(|i| ProjectivePoint::GENERATOR * Scalar::from(i))
            .chain([ProjectivePoint::IDENTITY])
            .collect();
        let expected: Vec<Point> = ps.iter().map(enc).collect();
        assert_eq!(enc_all(&ps), expected);
    }

    /// A commitment to `2·2^47 = 2^48` with the digit 2 at the top bit:
    /// the sums match, so only the OR-proof of that bit can refuse it.
    #[test]
    fn a_bit_commitment_of_two_is_refused() {
        let (key, op) = setup();
        let ks = key.keyset();
        let value = Scalar::from(1u64 << RANGE_BITS);
        let (m, s) = (op.m(), op.s);
        let c = enc(&(ks.xv.to_projective() * value
            + ks.xm.to_projective() * m
            + ProjectivePoint::GENERATOR * s));
        let mut bits = [0u8; RANGE_BITS];
        bits[RANGE_BITS - 1] = 2;
        let proof = range_prove_bits(ks, &CTX, 0, &c, &m, &s, &bits);
        assert!(range_verify(ks, &CTX, 0, &c, &proof).is_err());
    }

    /// `v = n − 1`: no 48 digits sum to it, so the link fails.
    #[test]
    fn wraparound_is_refused() {
        let (key, op) = setup();
        let ks = key.keyset();
        let (m, s) = (op.m(), op.s);
        let c = enc(&(-ks.xv.to_projective()
            + ks.xm.to_projective() * m
            + ProjectivePoint::GENERATOR * s));
        for bits in [[1u8; RANGE_BITS], [0u8; RANGE_BITS]] {
            let proof = range_prove_bits(ks, &CTX, 0, &c, &m, &s, &bits);
            assert!(range_verify(ks, &CTX, 0, &c, &proof).is_err());
        }
    }

    /// The honest prover through the same code verifies.
    #[test]
    fn the_forging_prover_is_honest_on_bits() {
        let (key, mut op) = setup();
        let ks = key.keyset();
        op.v = (1 << RANGE_BITS) - 1;
        let c = op.commitment(ks);
        let bits = [1u8; RANGE_BITS];
        let proof = range_prove_bits(ks, &CTX, 0, &c, &op.m(), &op.s, &bits);
        range_verify(ks, &CTX, 0, &c, &proof).unwrap();
    }
}
