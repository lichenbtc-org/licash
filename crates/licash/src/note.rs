//! Notes: the issuer's keyset, note identity, one-time owner keys,
//! independent hold authority and held (issued) value notes
//! (`docs/value-notes.md`; the credential cryptography is [`crate::value`]).

use k256::{ProjectivePoint, Scalar};

use crate::{
    codec::Reader,
    crypto::{generator_mul, scalar_from_hash, tagged_hash, Point, ScalarBytes},
    ec::Pt,
    value::{self, Issued, Opening, RANGE_BITS},
    Error, Msat,
};

const NOTE_TAG: &[u8] = b"LICASH-NT\x07";
const KEYSET_TAG: &[u8] = b"LICASH-KS\x07";

/// A note's identity `P ‖ Q`: its owner and hold keys, x-only.
pub const MESSAGE_BYTES: usize = 64;

fn bad(reason: &str) -> Error {
    Error::Protocol(reason.into())
}

pub(crate) fn non_identity(point: &Point) -> Result<ProjectivePoint, Error> {
    let decoded = point.to_projective()?;
    if decoded == ProjectivePoint::IDENTITY {
        return Err(Error::InvalidPoint);
    }
    Ok(decoded)
}

/// Separately typed public issuer metadata: the credential keyset
/// ([`value::Keyset`], the hub's `(X0, Xr, Xv, Xm)`) and the issuer's
/// Schnorr key. Its ID commits to both.
///
/// The issuer Schnorr key is also monetary admission authority for
/// certified pending claims; it is not a low-trust metadata-signing key.
#[derive(Clone, PartialEq, Eq)]
pub struct Keyset {
    id: [u8; 32],
    value: value::Keyset,
    issuer: [u8; 32],
}

impl std::fmt::Debug for Keyset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keyset(..)")
    }
}

impl Keyset {
    pub fn new(value: value::Keyset, issuer: [u8; 32]) -> Result<Self, Error> {
        k256::schnorr::VerifyingKey::from_bytes(&issuer).map_err(|_| Error::InvalidPoint)?;
        let id = tagged_hash("licash/keyset/v4", &[&value.id(), &issuer]);
        Ok(Self { id, value, issuer })
    }

    pub fn id(&self) -> &[u8; 32] {
        &self.id
    }

    /// Admission authority on the certified branch, not credential issuance
    /// proof. Compromise can create capped pending liabilities on its own.
    pub fn issuer(&self) -> &[u8; 32] {
        &self.issuer
    }

    /// The credential keyset the notes' commitments and proofs are under.
    pub fn value(&self) -> &value::Keyset {
        &self.value
    }

    /// `LICASH-KS\x07 ‖ id ‖ issuer ‖ X0 ‖ Xr ‖ Xv ‖ Xm`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = KEYSET_TAG.to_vec();
        bytes.extend(self.id);
        bytes.extend(self.issuer);
        bytes.extend(self.value.to_bytes());
        bytes
    }

    /// Strict, bounded metadata parsing. No old keyset or missing ID is
    /// interpreted as this format. Secret-key import is deliberately absent.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != KEYSET_TAG.len() + 64 + value::KEYSET_BYTES
            || &bytes[..KEYSET_TAG.len()] != KEYSET_TAG
        {
            return Err(bad("keyset framing"));
        }
        let at = KEYSET_TAG.len();
        let claimed_id: [u8; 32] = bytes[at..at + 32].try_into().expect("checked length");
        let issuer = bytes[at + 32..at + 64].try_into().expect("checked length");
        let keyset = Self::new(value::Keyset::from_bytes(&bytes[at + 64..])?, issuer)?;
        if keyset.id != claimed_id {
            return Err(bad("keyset ID mismatch"));
        }
        Ok(keyset)
    }
}

/// Issuer keys: the hub's credential secrets and its admission secret. This
/// is not Hub state, an admission service or a durable issuance API. The
/// Schnorr admission secret needs the same custody as the credential
/// secrets: a certificate can acknowledge pending debt without issuing a
/// note.
#[derive(Clone)]
pub struct IssuerKeys {
    value: value::IssuerKey,
    issuer: Scalar,
    keyset: Keyset,
}

impl std::fmt::Debug for IssuerKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IssuerKeys(..)")
    }
}

impl IssuerKeys {
    pub(crate) fn issuer_secret(&self) -> &Scalar {
        &self.issuer
    }

    /// Random keys.
    pub fn random() -> Self {
        Self::from_seed(&crate::crypto::random_scalar().to_bytes().into(), 0)
    }

    /// The keys of keyset `index` of an issuer seed. Each index gives
    /// independent keys.
    pub fn from_seed(seed: &[u8; 32], index: u32) -> Self {
        let path = index.to_be_bytes();
        let value_seed = tagged_hash("licash/issuer/value/v4", &[seed, &path]);
        let issuer = scalar_from_hash(&tagged_hash("licash/issuer/admission/v4", &[seed, &path]));
        let issuer = if issuer == Scalar::ZERO {
            Scalar::ONE
        } else {
            issuer
        };
        let value = value::IssuerKey::from_seed(&value_seed);
        let keyset = Keyset::new(*value.keyset(), crate::crypto::x_only_pub(&issuer))
            .expect("derived keys are valid points");
        Self {
            value,
            issuer,
            keyset,
        }
    }

    pub fn keyset(&self) -> &Keyset {
        &self.keyset
    }

    /// The credential secrets: what issues and checks witnesses.
    pub fn value(&self) -> &value::IssuerKey {
        &self.value
    }

    /// The id of [`Self::keyset`].
    pub fn id(&self) -> &[u8; 32] {
        self.keyset.id()
    }
}

/// An issued note, held: its opening `(v, P, Q, s)`, its issuance
/// `(U, V′, π_is)` or opened seal, and the context and index that issuance
/// is under (the issuing spend's id and the output's index
/// ([`crate::address::index`]), or a public-issuance domain of the caller's
/// for a mint, a deposit or a funded note). Ownership, unspent state and
/// protection are separate checks.
#[derive(Clone, PartialEq, Eq)]
pub struct Note {
    message: Message,
    v: u64,
    s: ScalarBytes,
    ctx: [u8; 32],
    index: u32,
    issued: Issued,
}

impl std::fmt::Debug for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Note(..)")
    }
}

/// `ctx ‖ index ‖ issued`'s fixed head, before the issuance's own bytes.
const COMPACT_HEAD: usize = 32 + 4;

impl Note {
    /// A note of `opening`, issued as `issued` under `ctx` at `index`,
    /// verified under `keyset`.
    pub fn new(
        keyset: &Keyset,
        opening: &Opening,
        ctx: [u8; 32],
        index: u32,
        issued: Issued,
    ) -> Result<Self, Error> {
        let note = Self {
            message: Message::new(opening.owner, opening.hold)?,
            v: opening.v,
            s: ScalarBytes::from_scalar(&opening.s),
            ctx,
            index,
            issued,
        };
        note.verify(keyset)?;
        Ok(note)
    }

    pub fn message(&self) -> &Message {
        &self.message
    }
    pub fn amount(&self) -> Msat {
        Msat::from_msat(self.v)
    }
    /// The blinding `s`: private to the holder, public in a claim.
    pub fn blinding(&self) -> &ScalarBytes {
        &self.s
    }
    pub fn ctx(&self) -> &[u8; 32] {
        &self.ctx
    }
    pub fn index(&self) -> u32 {
        self.index
    }
    pub fn issued(&self) -> &Issued {
        &self.issued
    }

    pub fn opening(&self) -> Result<Opening, Error> {
        opening_of(&self.message, self.v, &self.s)
    }

    /// The credential's note ([`value::Note`]), for showing in a spend.
    pub fn to_value(&self) -> Result<value::Note, Error> {
        Ok(value::Note {
            opening: self.opening()?,
            issued: self.issued,
        })
    }

    /// The note was issued: its amount is in range and its issuance proof
    /// holds for its commitment, in its context, under `keyset`.
    pub fn verify(&self, keyset: &Keyset) -> Result<(), Error> {
        let opening = self.opening()?;
        self.issued
            .verify(&keyset.value, &self.ctx, self.index, &opening)
    }

    /// `ctx ‖ index ‖ issued`: what a note's bytes say beyond what its holder
    /// already has, its message, amount and blinding, as a filing's witness
    /// of a settled item ([`Note::from_compact_bytes`]).
    pub fn to_compact_bytes(&self) -> Vec<u8> {
        let mut bytes = self.ctx.to_vec();
        bytes.extend(self.index.to_be_bytes());
        bytes.extend(self.issued.to_bytes());
        bytes
    }

    /// `LICASH-NT\x07 ‖ P ‖ Q ‖ v ‖ s ‖ compact`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = NOTE_TAG.to_vec();
        bytes.extend(self.message.to_bytes());
        bytes.extend(self.v.to_be_bytes());
        bytes.extend(self.s.0);
        bytes.extend(self.to_compact_bytes());
        bytes
    }

    /// Decode `to_bytes` and verify the note under `keyset`, the issuer
    /// keyset the caller expects.
    pub fn from_bytes(keyset: &Keyset, bytes: &[u8]) -> Result<Self, Error> {
        let note = Self::decode(bytes)?;
        note.verify(keyset)?;
        Ok(note)
    }

    /// What `to_bytes` say of a note, decoded but not verified: for a
    /// ledger reading back the notes it verified before keeping them. It
    /// proves nothing about the note.
    pub fn from_bytes_unverified(bytes: &[u8]) -> Result<Self, Error> {
        Self::decode(bytes)
    }

    /// Decode `to_compact_bytes` as the note of `message`, `amount` and
    /// `blinding`, and verify it under `keyset`.
    pub fn from_compact_bytes(
        keyset: &Keyset,
        message: &Message,
        amount: Msat,
        blinding: &ScalarBytes,
        bytes: &[u8],
    ) -> Result<Self, Error> {
        let note = Self::from_compact_unverified(message, amount, blinding, bytes)?;
        note.verify(keyset)?;
        Ok(note)
    }

    /// [`Note::from_compact_bytes`], the note not verified: only for the
    /// statement's decoding of a filing whose uncited notes it takes as
    /// they are, and verifies those the Hub cites as invalid
    /// ([`Note::verify`]). Never a note to rely on.
    pub fn from_compact_unverified(
        message: &Message,
        amount: Msat,
        blinding: &ScalarBytes,
        bytes: &[u8],
    ) -> Result<Self, Error> {
        if bytes.len() < COMPACT_HEAD {
            return Err(bad("note truncated"));
        }
        Ok(Self {
            message: message.clone(),
            v: amount.msat(),
            s: *blinding,
            ctx: bytes[..32].try_into().expect("checked length"),
            index: u32::from_be_bytes(bytes[32..COMPACT_HEAD].try_into().expect("checked length")),
            issued: Issued::from_bytes(&bytes[COMPACT_HEAD..])?,
        })
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut r = Reader::new(bytes, "note", NOTE_TAG)?;
        let message = Message::from_bytes(&r.array::<MESSAGE_BYTES>()?)?;
        let amount = Msat::from_msat(r.u64()?);
        let blinding = ScalarBytes(r.array()?);
        let head = NOTE_TAG.len() + MESSAGE_BYTES + 8 + 32;
        Self::from_compact_unverified(&message, amount, &blinding, &bytes[head..])
    }
}

fn opening_of(message: &Message, v: u64, s: &ScalarBytes) -> Result<Opening, Error> {
    if v >> RANGE_BITS != 0 {
        return Err(bad("note amount out of range"));
    }
    Ok(Opening {
        v,
        owner: message.owner,
        hold: message.hold,
        s: s.to_scalar()?,
    })
}

/// A note's public identity `P ‖ Q`: what the hub records spent and what a
/// claim, a spend and a second claim name it by. Q is part of the identity,
/// not a detachable certificate. Its amount is the holder's alone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Message {
    owner: [u8; 32],
    hold: [u8; 32],
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NoteMessage(..)")
    }
}

impl Message {
    pub fn new(owner: [u8; 32], hold: [u8; 32]) -> Result<Self, Error> {
        k256::schnorr::VerifyingKey::from_bytes(&owner).map_err(|_| Error::InvalidPoint)?;
        k256::schnorr::VerifyingKey::from_bytes(&hold).map_err(|_| Error::InvalidPoint)?;
        Ok(Self { owner, hold })
    }

    pub fn owner(&self) -> &[u8; 32] {
        &self.owner
    }
    pub fn hold(&self) -> &[u8; 32] {
        &self.hold
    }

    /// `P ‖ Q`.
    pub fn to_bytes(&self) -> [u8; MESSAGE_BYTES] {
        let mut bytes = [0; MESSAGE_BYTES];
        bytes[..32].copy_from_slice(&self.owner);
        bytes[32..].copy_from_slice(&self.hold);
        bytes
    }

    /// Exactly [`MESSAGE_BYTES`], both keys valid.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != MESSAGE_BYTES {
            return Err(bad("noncanonical note message"));
        }
        Self::new(
            bytes[..32].try_into().expect("checked field length"),
            bytes[32..].try_into().expect("checked field length"),
        )
    }
}

/// `to_bytes`, hex in JSON.
impl serde::Serialize for Message {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        crate::crypto::serialize_fixed(&self.to_bytes(), s)
    }
}

impl<'de> serde::Deserialize<'de> for Message {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes = crate::crypto::deserialize_fixed::<D, MESSAGE_BYTES>(d, "note message")?;
        Self::from_bytes(&bytes).map_err(serde::de::Error::custom)
    }
}

/// Long-lived hold authority, not a spending key. Exporting it delegates
/// holds on future receipts too; it cannot be revoked.
#[derive(Clone)]
pub struct HoldRoot(Scalar);

impl std::fmt::Debug for HoldRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HoldRoot(..)")
    }
}

impl HoldRoot {
    /// The hold root derived from a wallet seed.
    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, Error> {
        Self::from_scalar(scalar_from_hash(&tagged_hash(
            "licash/root/hold/v2",
            &[seed],
        )))
    }

    /// Import independent hold authority, never a spending scalar.
    pub fn from_scalar(scalar: Scalar) -> Result<Self, Error> {
        if scalar == Scalar::ZERO {
            return Err(Error::InvalidScalar);
        }
        Ok(Self(scalar))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Result<Self, Error> {
        Self::from_scalar(ScalarBytes(bytes).to_scalar()?)
    }

    /// Sensitive delegation material, not part of a public note message.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0.to_bytes().into()
    }

    pub fn public(&self) -> Point {
        Point::from_projective(&generator_mul(&self.0))
    }
}

fn hold_tweak(hold: &Point, spend: &Point, seed: &[u8; 32]) -> Scalar {
    scalar_from_hash(&tagged_hash(
        "licash/hold-tweak/v2",
        &[&hold.0, &spend.0, seed],
    ))
}

/// Private recovery-root witness, not a spending key or issuance credential.
/// Keep it inside the holder witness. No raw export or persisted encoding
/// is supplied.
#[derive(Clone)]
pub struct Ownership {
    seed: [u8; 32],
}

impl std::fmt::Debug for Ownership {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ownership(..)")
    }
}

impl Ownership {
    /// Import explicitly retained private witness data. Missing seeds do not
    /// acquire a default, and a supplied scalar tweak is never accepted.
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self { seed }
    }

    /// Recompute H("licash/tweak", compressed root, seed), then root+tG.
    /// This checks only the owner field. Issuance, amount, Q authorization
    /// and eligibility remain separate predicate obligations.
    pub fn verify(&self, root: &Point, message: &Message) -> Result<(), Error> {
        non_identity(root)?;
        if !owner_bound(
            root,
            &crate::ec::Pt::from_point(root)?,
            &self.seed,
            message.owner(),
        )? {
            return Err(bad("note owner is not bound to recovery root"));
        }
        Ok(())
    }

    /// The signing secret of the one-time owner key under the spend root
    /// whose secret is `spend`: `spend + H("licash/tweak", spend G, seed)`.
    pub fn owner_secret(&self, spend: &Scalar) -> Result<Scalar, Error> {
        if *spend == Scalar::ZERO {
            return Err(Error::InvalidScalar);
        }
        let root = Point::from_projective(&generator_mul(spend));
        Ok(*spend + bound_tweak(&root, &self.seed).to_scalar()?)
    }
}

/// Private output derivation. Sender and scan agent use public spend/hold
/// roots and the receipt shared secret; neither needs a spending scalar.
#[derive(Clone)]
pub struct Derivation {
    message: Message,
    spend_root: Point,
    hold_root: Point,
    seed: [u8; 32],
    opening: Opening,
    masked: u64,
}

impl std::fmt::Debug for Derivation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NoteDerivation(..)")
    }
}

impl Derivation {
    pub fn derive(
        amount: Msat,
        spend_root: Point,
        hold_root: Point,
        shared: &[u8; 32],
        index: u32,
    ) -> Result<Self, Error> {
        if amount.msat() >> RANGE_BITS != 0 {
            return Err(bad("note amount out of range"));
        }
        let hold = non_identity(&hold_root)?;
        non_identity(&spend_root)?;
        let derived = derive_output(&spend_root, shared, index)?;
        let point = hold + generator_mul(&hold_tweak(&hold_root, &spend_root, &derived.seed));
        if point == ProjectivePoint::IDENTITY {
            return Err(Error::InvalidPoint);
        }
        let s = derived.blinding.to_scalar()?;
        if s == Scalar::ZERO {
            return Err(Error::InvalidScalar);
        }
        let message = Message::new(
            derived.owner_point.x_only(),
            Point::from_projective(&point).x_only(),
        )?;
        let opening = Opening {
            v: amount.msat(),
            owner: *message.owner(),
            hold: *message.hold(),
            s,
        };
        Ok(Self {
            message,
            spend_root,
            hold_root,
            seed: derived.seed,
            masked: mask_amount(shared, index, opening.v),
            opening,
        })
    }

    /// The amount masked for the payee, as its output carries it
    /// ([`mask_amount`]).
    pub fn masked_amount(&self) -> u64 {
        self.masked
    }

    /// Receiving code must compare the actual public message to this expected
    /// derivation, including Q, before accepting addressed output data.
    pub fn message(&self) -> &Message {
        &self.message
    }

    pub fn amount(&self) -> Msat {
        Msat::from_msat(self.opening.v)
    }

    /// Private opening data, never public hold data.
    pub fn opening(&self) -> &Opening {
        &self.opening
    }

    /// The blinding `s`, derived from the shared secret and the index.
    pub fn blinding(&self) -> ScalarBytes {
        ScalarBytes::from_scalar(&self.opening.s)
    }

    /// The output's commitment `C = v·Xv + m·Xm + s·G` under `keyset`.
    pub fn commitment(&self, keyset: &Keyset) -> Point {
        self.opening.commitment(&keyset.value)
    }

    pub fn ownership(&self) -> Ownership {
        Ownership::from_seed(self.seed)
    }

    /// Plain additive tweak of the compressed spend root for this output.
    /// An external signer can check the resulting x-only key against `P`.
    pub fn spend_tweak(&self) -> ScalarBytes {
        bound_tweak(&self.spend_root, &self.seed)
    }

    /// Plain additive tweak of the compressed hold root for this output.
    /// Check the resulting x-only key against `Q` before signing a claim.
    pub fn hold_tweak(&self) -> ScalarBytes {
        ScalarBytes::from_scalar(&hold_tweak(&self.hold_root, &self.spend_root, &self.seed))
    }

    pub fn hold_key(&self, root: &HoldRoot) -> Result<ScalarBytes, Error> {
        if root.public() != self.hold_root {
            return Err(bad("hold root does not match receiving address"));
        }
        let key = root.0 + hold_tweak(&self.hold_root, &self.spend_root, &self.seed);
        if key == Scalar::ZERO {
            return Err(Error::InvalidScalar);
        }
        Ok(ScalarBytes::from_scalar(&key))
    }
}

/// The one-time key's tweak for root `spend` and output seed `seed`:
/// `H("licash/tweak", spend, seed)`, a commitment to the root (as a taproot
/// tweak commits to its internal key). A free tweak let a holder rewrite a
/// note's owner `P + tG` as `(P + dG) + (t - d)G` and claim it again under
/// a related root with another claim key; here no other root opens the
/// same owner.
pub fn bound_tweak(spend: &Point, seed: &[u8; 32]) -> ScalarBytes {
    ScalarBytes::from_scalar(&scalar_from_hash(&tagged_hash(
        "licash/tweak",
        &[&spend.0, seed],
    )))
}

/// `v` masked (or, given a masked amount, unmasked) under the shared secret
/// at output index `index`: `v XOR` the first 8 bytes, big-endian, of
/// `tagged_hash("licash/value/amount", shared ‖ index)`. An output's amount is
/// in its encoding only so, so the payee reads it from the proposal alone and
/// nobody else does.
pub fn mask_amount(shared: &[u8; 32], index: u32, v: u64) -> u64 {
    let hash = tagged_hash("licash/value/amount", &[shared, &index.to_be_bytes()]);
    v ^ u64::from_be_bytes(hash[..8].try_into().expect("eight bytes"))
}

/// Everything derived for output `j` of a spend addressed to `recipient`
/// under shared secret `shared`.
#[derive(Clone)]
pub struct Derived {
    pub tweak: ScalarBytes,
    pub seed: [u8; 32],
    /// `s = H_s("licash/value/s", shared ‖ j)`.
    pub blinding: ScalarBytes,
    pub owner_point: Point,
}

/// Names the point alone: the seed, the tweak and the blinding are keys,
/// which no log or panic message may print.
impl std::fmt::Debug for Derived {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Derived")
            .field("owner_point", &self.owner_point)
            .finish_non_exhaustive()
    }
}

pub fn derive_output(recipient_spend: &Point, shared: &[u8; 32], j: u32) -> Result<Derived, Error> {
    // The owner key is one-time only if the shared secret is: a payer
    // draws its ephemeral key anew for each spend. Reusing one gives the
    // same output again, which the hub issues once.
    let jb = j.to_be_bytes();
    let seed = tagged_hash("licash/seed", &[shared, &jb]);
    let tweak = bound_tweak(recipient_spend, &seed).to_scalar()?;
    let owner = recipient_spend.to_projective()? + generator_mul(&tweak);
    let owner_point = Point::from_projective(&owner);
    let blinding = scalar_from_hash(&tagged_hash("licash/value/s", &[shared, &jb]));
    Ok(Derived {
        tweak: ScalarBytes::from_scalar(&tweak),
        seed,
        blinding: ScalarBytes::from_scalar(&blinding),
        owner_point,
    })
}

/// Is `owner` (x-only) the one-time key of root `spend` (`spend_pt`,
/// decompressed) and `seed`? What a claim checks of every item.
pub fn owner_bound(
    spend: &Point,
    spend_pt: &Pt,
    seed: &[u8; 32],
    owner: &[u8; 32],
) -> Result<bool, Error> {
    owner_matches_pt(spend_pt, &bound_tweak(spend, seed), owner)
}

/// `owner_matches` with the spend key already decompressed (a claim checks
/// every item against the same key).
pub fn owner_matches_pt(spend: &Pt, tweak: &ScalarBytes, owner: &[u8; 32]) -> Result<bool, Error> {
    let p = spend.add(&crate::ec::gen_mul(&tweak.to_scalar()?));
    Ok(p.to_point().x_only() == *owner)
}
