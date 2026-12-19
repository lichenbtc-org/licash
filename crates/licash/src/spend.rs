//! Unsigned spend proposal commitments, not authorization or a spend ledger.
//!
//! The body excludes the proofs of its witness ([`SpendWitness`]: each
//! input shown, each output in range, each branch balanced) and any later
//! grant-dependent owner authorization. Decoding checks structure, not
//! issuer evidence, ownership, spentness, admission, activation, or recovery
//! capacity.
//!
//! An output's issuance index (the position its range proof, its issuance
//! and its keys are derived at) is [`crate::address::index`]: its position
//! in its branch, refund outputs counted from `REFUND_INDEX`. The order of
//! outputs is therefore part of the body. A branch is numbered 0 (the
//! payment) or 1 (the lock's refund) in its balance proof.

use std::collections::BTreeSet;

use crate::{
    address,
    claim::Branch,
    crypto::{self, tagged_hash, Point, ScalarBytes},
    note::{non_identity, Keyset, Message, MESSAGE_BYTES},
    value::{
        self, BalanceProof, Opening, RangeProof, Shown, RANGE_BITS, RANGE_PROOF_BYTES, SHOWN_BYTES,
    },
    Error, Msat,
};

const TAG: &[u8] = b"LICASH-SP\x03";
/// An output's bytes: its commitment `C`.
pub const OUTPUT_BYTES: usize = 33 + 8;

/// The most inputs a proposal spends. A spend is evidence against a claim
/// of any of its notes, and a statement reads at most its Base's
/// `max_authorizations` notes of one (never fewer than this,
/// [`crate::base`]): a spend of more could never be cited, and a hub that
/// retired its notes would answer nothing to a claim of one.
pub const MAX_INPUTS: usize = value::MAX_INPUTS;

/// The most outputs of one branch of a proposal: a payment, its change and
/// splits. Each output carries a range proof of about 6.2 kB in the
/// spend's witness, which the hub reads and never publishes; the proposal
/// itself, with [`MAX_INPUTS`], is the bytes a statement reads of one
/// ([`crate::recovery::MAX_PUBLICATION_BYTES`]), granted or a lock. A
/// contract of a graph before [`crate::recovery::WIDE_FROM`] reads
/// [`LEGACY_MAX_OUTPUTS`] ([`crate::recovery::max_body_bytes`]).
pub const MAX_OUTPUTS: usize = value::MAX_OUTPUTS;
/// The most outputs of a branch that a contract of a graph before
/// [`crate::recovery::WIDE_FROM`] reads.
pub const LEGACY_MAX_OUTPUTS: usize = value::LEGACY_MAX_OUTPUTS;
pub const TIMED_TERMS_BYTES: usize = 1 + 32 + 4 + 4 + 32;
/// A transaction lock's terms' bytes: [`TxTerms::to_bytes`].
pub const TX_TERMS_BYTES: usize = 1 + 32 + 4 + 4 + 4 + 32;
/// A point lock's terms' bytes: [`PointTerms::to_bytes`].
pub const POINT_TERMS_BYTES: usize = 1 + 32 + 4 + 4 + 33;
/// A signature lock's terms' bytes: [`SignatureTerms::to_bytes`].
pub const SIGNATURE_TERMS_BYTES: usize = 1 + 32 + 4 + 4 + 32 + 32;

const _: () = assert!(TX_TERMS_BYTES >= TIMED_TERMS_BYTES);
const _: () = assert!(TX_TERMS_BYTES >= POINT_TERMS_BYTES);

/// A proposal's commitment bytes before its inputs' count: its tag, keyset
/// and ephemeral key.
const BODY_HEAD_BYTES: usize = TAG.len() + 32 + 33;

/// The most bytes a proposal of at most `outputs` outputs a branch commits
/// to ([`Proposal::commitment_bytes`]): a lock of [`MAX_INPUTS`] notes with
/// a fee on each branch and `terms` bytes of lock terms.
const fn body_bytes(outputs: usize, terms: usize) -> usize {
    BODY_HEAD_BYTES
        + 4
        + MAX_INPUTS * MESSAGE_BYTES
        + 2 * (4 + outputs * OUTPUT_BYTES + 8)
        + 1
        + terms
}

/// The most bytes a proposal commits to: [`MAX_OUTPUTS`] outputs a branch
/// and the larger lock terms ([`TX_TERMS_BYTES`]).
pub const MAX_BODY_BYTES: usize = body_bytes(MAX_OUTPUTS, TX_TERMS_BYTES);

/// The most bytes a proposal of [`LEGACY_MAX_OUTPUTS`] outputs a branch
/// commits to: what a contract of a graph before
/// [`crate::recovery::WIDE_FROM`] reads of one, which has no transaction
/// lock ([`TIMED_TERMS_BYTES`] of terms).
pub const LEGACY_MAX_BODY_BYTES: usize = body_bytes(LEGACY_MAX_OUTPUTS, TIMED_TERMS_BYTES);

fn bad(reason: &str) -> Error {
    Error::Protocol(reason.into())
}

/// A source proposal identity, deliberately not a signed-spend authority.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ProposalId([u8; 32]);

impl ProposalId {
    /// Opaque external identifier. This authenticates no proposal body.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for ProposalId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProposalId(..)")
    }
}

/// The chains Licash follows, each under the consensus rules of its node.
///
/// The signets are for testing only: their block signature is in the
/// coinbase, not the header, so header checks alone cannot tell a signet
/// block from one anybody mined at its low difficulty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChainProfile {
    Core30Mainnet,
    Core30DefaultRegtest,
    /// The default signet.
    Core30Signet,
    /// Mutinynet: a signet with blocks every 30 seconds.
    Mutinynet,
}

impl ChainProfile {
    /// Every profile.
    pub const ALL: [Self; 4] = [
        Self::Core30Mainnet,
        Self::Core30DefaultRegtest,
        Self::Core30Signet,
        Self::Mutinynet,
    ];

    /// Its byte in encodings. Tag 2 is unassigned.
    pub fn tag(self) -> u8 {
        match self {
            Self::Core30Mainnet => 0,
            Self::Core30DefaultRegtest => 1,
            Self::Core30Signet => 3,
            Self::Mutinynet => 4,
        }
    }

    pub(crate) fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.tag() == tag)
    }

    /// Its network's name: `bitcoin`, `regtest`, `signet` or `mutinynet`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Core30Mainnet => "bitcoin",
            Self::Core30DefaultRegtest => "regtest",
            Self::Core30Signet => "signet",
            Self::Mutinynet => "mutinynet",
        }
    }

    /// Whether its coins are for testing only.
    pub fn is_test(self) -> bool {
        self != Self::Core30Mainnet
    }

    /// Blocks between retargets of the difficulty, or none if fixed.
    pub fn retarget_interval(self) -> Option<u32> {
        match self {
            Self::Core30Mainnet | Self::Core30Signet => Some(2016),
            Self::Mutinynet => Some(40_320),
            Self::Core30DefaultRegtest => None,
        }
    }

    /// The seconds the chain aims to take for a block.
    pub fn block_seconds(self) -> u32 {
        match self {
            Self::Mutinynet => 30,
            _ => 600,
        }
    }

    /// Blocks a day at its block time: 144 on Bitcoin, 2,880 on Mutinynet.
    /// For the time a count of blocks takes, and for interest by the year.
    /// The protocol's windows, depths and margins are counted in blocks, the
    /// same on every network: this is not their unit.
    pub fn blocks_a_day(self) -> u32 {
        86_400 / self.block_seconds()
    }

    /// Blocks a year at its block time: what a contract's interest by the
    /// year counts ([`blocks_a_day`](Self::blocks_a_day) of 365 days).
    pub fn blocks_a_year(self) -> u32 {
        self.blocks_a_day() * 365
    }
}

impl std::fmt::Display for ChainProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for ChainProfile {
    type Err = Error;

    /// A profile by its network's [`name`](Self::name).
    fn from_str(name: &str) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|p| p.name() == name)
            .ok_or_else(|| bad("unknown network: bitcoin, regtest, signet or mutinynet"))
    }
}

/// What a timed lock's terms say of its activation, whatever its secret is
/// checked against: the chain and checkpoint its activation is read on, the
/// height it must be before, and the depth it must be buried at.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Horizon {
    profile: ChainProfile,
    checkpoint: [u8; 32],
    expiry: u32,
    depth: u32,
}

impl Horizon {
    fn new(
        profile: ChainProfile,
        checkpoint: [u8; 32],
        expiry: u32,
        depth: u32,
    ) -> Result<Self, Error> {
        if expiry == 0 || depth == 0 || expiry.checked_add(depth).is_none() {
            return Err(bad("invalid timed activation horizon"));
        }
        Ok(Self {
            profile,
            checkpoint,
            expiry,
            depth,
        })
    }

    pub(crate) fn profile(&self) -> ChainProfile {
        self.profile
    }
    pub(crate) fn checkpoint(&self) -> &[u8; 32] {
        &self.checkpoint
    }
    pub(crate) fn expiry(&self) -> u32 {
        self.expiry
    }
    pub(crate) fn depth(&self) -> u32 {
        self.depth
    }

    fn write(&self, bytes: &mut [u8]) {
        bytes[0] = self.profile.tag();
        bytes[1..33].copy_from_slice(&self.checkpoint);
        bytes[33..37].copy_from_slice(&self.expiry.to_be_bytes());
        bytes[37..41].copy_from_slice(&self.depth.to_be_bytes());
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self, Error> {
        let profile = ChainProfile::from_tag(reader.array::<1>()?[0])
            .ok_or_else(|| bad("unknown activation chain profile"))?;
        Self::new(profile, reader.array()?, reader.u32()?, reader.u32()?)
    }
}

/// Source-bound public activation terms. A digest alone authenticates no
/// checkpoint history. Admission must match its profile and lower scan height
/// and check expiry against that anchor, before checking the actual ancestry.
#[derive(Clone, PartialEq, Eq)]
pub struct TimedTerms {
    horizon: Horizon,
    hash: [u8; 32],
}

impl std::fmt::Debug for TimedTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TimedTerms(..)")
    }
}

impl TimedTerms {
    pub fn new(
        profile: ChainProfile,
        checkpoint: [u8; 32],
        expiry: u32,
        depth: u32,
        hash: [u8; 32],
    ) -> Result<Self, Error> {
        Ok(Self {
            horizon: Horizon::new(profile, checkpoint, expiry, depth)?,
            hash,
        })
    }

    pub fn profile(&self) -> ChainProfile {
        self.horizon.profile
    }
    pub fn checkpoint(&self) -> &[u8; 32] {
        &self.horizon.checkpoint
    }
    pub fn expiry(&self) -> u32 {
        self.horizon.expiry
    }
    pub fn depth(&self) -> u32 {
        self.horizon.depth
    }
    pub fn hash(&self) -> &[u8; 32] {
        &self.hash
    }
    pub(crate) fn horizon(&self) -> &Horizon {
        &self.horizon
    }

    /// Whether `secret` is the preimage of the hash: its SHA256.
    pub fn pays(&self, secret: &[u8; 32]) -> bool {
        lock_hash(secret) == self.hash
    }

    pub fn to_bytes(&self) -> [u8; TIMED_TERMS_BYTES] {
        let mut bytes = [0; TIMED_TERMS_BYTES];
        self.horizon.write(&mut bytes);
        bytes[41..].copy_from_slice(&self.hash);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != TIMED_TERMS_BYTES {
            return Err(bad("timed terms length"));
        }
        Self::decode(&mut Reader(bytes))
    }

    /// Same fixed public metadata root as the isolated certificate model.
    pub fn root(&self) -> [u8; 32] {
        tagged_hash("licash/timed-lock-terms/v1", &[&self.to_bytes()])
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self, Error> {
        let horizon = Horizon::decode(reader)?;
        Ok(Self {
            horizon,
            hash: reader.array()?,
        })
    }
}

/// The terms of a point lock: a timed lock as [`TimedTerms`] names, paid by
/// a scalar `t` with `t·G = T`, the point `T` the terms name, in place of a
/// preimage. The activation still reveals 32 bytes, which are `t`. Graphs from
/// [`crate::recovery::POINT_LOCKS_FROM`] read them.
#[derive(Clone, PartialEq, Eq)]
pub struct PointTerms {
    horizon: Horizon,
    point: Point,
}

impl std::fmt::Debug for PointTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PointTerms(..)")
    }
}

impl PointTerms {
    /// Terms of the point `point`, a valid compressed point and not the
    /// identity, which no nonzero scalar reaches.
    pub fn new(
        profile: ChainProfile,
        checkpoint: [u8; 32],
        expiry: u32,
        depth: u32,
        point: Point,
    ) -> Result<Self, Error> {
        non_identity(&point)?;
        Ok(Self {
            horizon: Horizon::new(profile, checkpoint, expiry, depth)?,
            point,
        })
    }

    pub fn profile(&self) -> ChainProfile {
        self.horizon.profile
    }
    pub fn checkpoint(&self) -> &[u8; 32] {
        &self.horizon.checkpoint
    }
    pub fn expiry(&self) -> u32 {
        self.horizon.expiry
    }
    pub fn depth(&self) -> u32 {
        self.horizon.depth
    }
    /// The point `T` its scalar must reach.
    pub fn point(&self) -> &Point {
        &self.point
    }
    pub(crate) fn horizon(&self) -> &Horizon {
        &self.horizon
    }

    /// Whether `secret` is a nonzero scalar `t` with `t·G` the point.
    pub fn pays(&self, secret: &[u8; 32]) -> bool {
        ScalarBytes(*secret)
            .to_nonzero()
            .is_ok_and(|t| Point::from_projective(&crypto::generator_mul(&t)) == self.point)
    }

    /// `profile ‖ checkpoint ‖ expiry ‖ depth ‖ T`, big-endian, `T` compressed.
    pub fn to_bytes(&self) -> [u8; POINT_TERMS_BYTES] {
        let mut bytes = [0; POINT_TERMS_BYTES];
        self.horizon.write(&mut bytes);
        bytes[41..].copy_from_slice(&self.point.0);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != POINT_TERMS_BYTES {
            return Err(bad("point lock terms length"));
        }
        Self::decode(&mut Reader(bytes))
    }

    /// The fixed public metadata root, under a tag of its own.
    pub fn root(&self) -> [u8; 32] {
        tagged_hash("licash/point-lock-terms/v1", &[&self.to_bytes()])
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self, Error> {
        let horizon = Horizon::decode(reader)?;
        let point = Point(reader.array()?);
        non_identity(&point)?;
        Ok(Self { horizon, point })
    }
}

/// The terms of a signature lock: a timed lock as [`TimedTerms`] names, paid
/// by the BIP340 signature of the x-only `key` over [`Self::digest`], which
/// binds the source and the opaque receipt `commitment` the signer accepts.
#[derive(Clone, PartialEq, Eq)]
pub struct SignatureTerms {
    horizon: Horizon,
    key: [u8; 32],
    commitment: [u8; 32],
}

impl std::fmt::Debug for SignatureTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignatureTerms(..)")
    }
}

impl SignatureTerms {
    /// Terms of the x-only key `key`, which must be a valid BIP340 key.
    pub fn new(
        profile: ChainProfile,
        checkpoint: [u8; 32],
        expiry: u32,
        depth: u32,
        key: [u8; 32],
        commitment: [u8; 32],
    ) -> Result<Self, Error> {
        let mut lifted = [2; 33];
        lifted[1..].copy_from_slice(&key);
        Point(lifted).to_affine()?;
        Ok(Self {
            horizon: Horizon::new(profile, checkpoint, expiry, depth)?,
            key,
            commitment,
        })
    }

    pub fn profile(&self) -> ChainProfile {
        self.horizon.profile
    }
    pub fn checkpoint(&self) -> &[u8; 32] {
        &self.horizon.checkpoint
    }
    pub fn expiry(&self) -> u32 {
        self.horizon.expiry
    }
    pub fn depth(&self) -> u32 {
        self.horizon.depth
    }
    /// The x-only key whose signature pays.
    pub fn key(&self) -> &[u8; 32] {
        &self.key
    }
    /// The opaque receipt commitment the signature accepts.
    pub fn commitment(&self) -> &[u8; 32] {
        &self.commitment
    }
    pub(crate) fn horizon(&self) -> &Horizon {
        &self.horizon
    }

    /// What the key signs to pay `source`: its id and the commitment.
    pub fn digest(&self, source: &ProposalId) -> [u8; 32] {
        Self::acceptance_digest(source, self.commitment())
    }

    pub(crate) fn acceptance_digest(source: &ProposalId, commitment: &[u8; 32]) -> [u8; 32] {
        tagged_hash(
            "licash/signature-lock-accept/v1",
            &[source.as_bytes(), commitment],
        )
    }

    /// Whether `signature` is the key's over [`Self::digest`] of `source`.
    pub fn pays(&self, source: &ProposalId, signature: &crypto::Signature) -> bool {
        crypto::schnorr_verify(&self.key, &self.digest(source), signature).is_ok()
    }

    /// `profile ‖ checkpoint ‖ expiry ‖ depth ‖ key ‖ commitment`, big-endian.
    pub fn to_bytes(&self) -> [u8; SIGNATURE_TERMS_BYTES] {
        let mut bytes = [0; SIGNATURE_TERMS_BYTES];
        self.horizon.write(&mut bytes);
        bytes[41..73].copy_from_slice(&self.key);
        bytes[73..].copy_from_slice(&self.commitment);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != SIGNATURE_TERMS_BYTES {
            return Err(bad("signature lock terms length"));
        }
        Self::decode(&mut Reader(bytes))
    }

    /// The fixed public metadata root, under a tag of its own.
    pub fn root(&self) -> [u8; 32] {
        tagged_hash("licash/signature-lock-terms/v1", &[&self.to_bytes()])
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self, Error> {
        let horizon = Horizon::decode(reader)?;
        Self::new(
            horizon.profile,
            horizon.checkpoint,
            horizon.expiry,
            horizon.depth,
            reader.array()?,
            reader.array()?,
        )
    }
}

/// The terms of a transaction lock: its Pay is owed once the Bitcoin
/// transaction `txid` is included strictly between `start` and `expiry`
/// and buried `depth` deep, or when neither it nor a conflict of it is by
/// `expiry + depth`. A conflict (another transaction spending one of its
/// inputs), likewise included and buried, owes the Refund. The anchor
/// (`checkpoint`) is at or below `start`.
#[derive(Clone, PartialEq, Eq)]
pub struct TxTerms {
    profile: ChainProfile,
    checkpoint: [u8; 32],
    start: u32,
    expiry: u32,
    depth: u32,
    txid: [u8; 32],
}

impl std::fmt::Debug for TxTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TxTerms(..)")
    }
}

impl TxTerms {
    pub fn new(
        profile: ChainProfile,
        checkpoint: [u8; 32],
        start: u32,
        expiry: u32,
        depth: u32,
        txid: [u8; 32],
    ) -> Result<Self, Error> {
        if start >= expiry || expiry == 0 || depth == 0 || expiry.checked_add(depth).is_none() {
            return Err(bad("invalid transaction lock horizon"));
        }
        Ok(Self {
            profile,
            checkpoint,
            start,
            expiry,
            depth,
            txid,
        })
    }

    pub fn profile(&self) -> ChainProfile {
        self.profile
    }
    pub fn checkpoint(&self) -> &[u8; 32] {
        &self.checkpoint
    }
    /// The height an inclusion must be above.
    pub fn start(&self) -> u32 {
        self.start
    }
    /// The height an inclusion must be below.
    pub fn expiry(&self) -> u32 {
        self.expiry
    }
    pub fn depth(&self) -> u32 {
        self.depth
    }
    /// The transaction id of the CoinJoin.
    pub fn txid(&self) -> &[u8; 32] {
        &self.txid
    }

    /// `profile ‖ checkpoint ‖ start ‖ expiry ‖ depth ‖ txid`, big-endian.
    pub fn to_bytes(&self) -> [u8; TX_TERMS_BYTES] {
        let mut bytes = [0; TX_TERMS_BYTES];
        bytes[0] = self.profile.tag();
        bytes[1..33].copy_from_slice(&self.checkpoint);
        bytes[33..37].copy_from_slice(&self.start.to_be_bytes());
        bytes[37..41].copy_from_slice(&self.expiry.to_be_bytes());
        bytes[41..45].copy_from_slice(&self.depth.to_be_bytes());
        bytes[45..].copy_from_slice(&self.txid);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != TX_TERMS_BYTES {
            return Err(bad("transaction lock terms length"));
        }
        Self::decode(&mut Reader(bytes))
    }

    /// The fixed public metadata root, under a tag of its own.
    pub fn root(&self) -> [u8; 32] {
        tagged_hash("licash/tx-lock-terms/v1", &[&self.to_bytes()])
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self, Error> {
        let profile = ChainProfile::from_tag(reader.array::<1>()?[0])
            .ok_or_else(|| bad("unknown activation chain profile"))?;
        Self::new(
            profile,
            reader.array()?,
            reader.u32()?,
            reader.u32()?,
            reader.u32()?,
            reader.array()?,
        )
    }
}

/// What a lock's Pay waits for: a preimage ([`TimedTerms`]), a scalar of a
/// point ([`PointTerms`]), a signature ([`SignatureTerms`]) or a Bitcoin
/// transaction ([`TxTerms`]).
#[derive(Clone, PartialEq, Eq)]
pub enum LockTerms {
    Hash(TimedTerms),
    Tx(TxTerms),
    Point(PointTerms),
    Signature(SignatureTerms),
}

impl std::fmt::Debug for LockTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockTerms(..)")
    }
}

impl From<TimedTerms> for LockTerms {
    fn from(terms: TimedTerms) -> Self {
        Self::Hash(terms)
    }
}

impl From<PointTerms> for LockTerms {
    fn from(terms: PointTerms) -> Self {
        Self::Point(terms)
    }
}

impl From<SignatureTerms> for LockTerms {
    fn from(terms: SignatureTerms) -> Self {
        Self::Signature(terms)
    }
}

impl From<TxTerms> for LockTerms {
    fn from(terms: TxTerms) -> Self {
        Self::Tx(terms)
    }
}

impl LockTerms {
    /// The terms of a hash lock, or none of another kind.
    pub fn hash(&self) -> Option<&TimedTerms> {
        match self {
            Self::Hash(terms) => Some(terms),
            Self::Tx(_) | Self::Point(_) | Self::Signature(_) => None,
        }
    }

    /// The terms of a transaction lock, or none of another kind.
    pub fn tx(&self) -> Option<&TxTerms> {
        match self {
            Self::Tx(terms) => Some(terms),
            Self::Hash(_) | Self::Point(_) | Self::Signature(_) => None,
        }
    }

    /// The terms of a point lock, or none of another kind.
    pub fn point(&self) -> Option<&PointTerms> {
        match self {
            Self::Point(terms) => Some(terms),
            Self::Hash(_) | Self::Tx(_) | Self::Signature(_) => None,
        }
    }

    /// The terms of a signature lock, or none of another kind.
    pub fn signature(&self) -> Option<&SignatureTerms> {
        match self {
            Self::Signature(terms) => Some(terms),
            Self::Hash(_) | Self::Tx(_) | Self::Point(_) => None,
        }
    }

    /// The terms of a hash lock, or the refusal of another kind by
    /// whatever reads only the hash kind.
    pub fn hash_only(&self) -> Result<&TimedTerms, Error> {
        self.hash()
            .ok_or_else(|| bad("the lock is not a hash lock"))
    }

    /// Whether `secret` pays these terms: the preimage of a hash lock, the
    /// scalar of a point lock. No secret pays a transaction or a signature
    /// lock, and one kind's secret never pays another's.
    pub fn pays(&self, secret: &[u8; 32]) -> bool {
        match self {
            Self::Hash(terms) => terms.pays(secret),
            Self::Point(terms) => terms.pays(secret),
            Self::Tx(_) | Self::Signature(_) => false,
        }
    }

    /// The root its certificate signs ([`crate::source::Certificate`]).
    pub fn root(&self) -> [u8; 32] {
        match self {
            Self::Hash(terms) => terms.root(),
            Self::Tx(terms) => terms.root(),
            Self::Point(terms) => terms.root(),
            Self::Signature(terms) => terms.root(),
        }
    }

    /// Its terms' bytes: [`TIMED_TERMS_BYTES`], [`TX_TERMS_BYTES`],
    /// [`POINT_TERMS_BYTES`] or [`SIGNATURE_TERMS_BYTES`].
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Hash(terms) => terms.to_bytes().to_vec(),
            Self::Tx(terms) => terms.to_bytes().to_vec(),
            Self::Point(terms) => terms.to_bytes().to_vec(),
            Self::Signature(terms) => terms.to_bytes().to_vec(),
        }
    }
}

/// Output intent only: the output's commitment `C = v·Xv + m·Xm + s·G`,
/// which hides its amount from the hub, and the amount masked under the
/// payer's secret shared with the payee ([`crate::note::mask_amount`]), so
/// that the payee reads it from the proposal alone. Both are in the body
/// and so in its id. The commitment must match the recipient's private
/// derivation when accepting a receipt; structure alone cannot establish it,
/// and a wrong mask is an output not received.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Output {
    commitment: Point,
    masked: u64,
}

impl std::fmt::Debug for Output {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpendOutput(..)")
    }
}

impl Output {
    pub fn new(commitment: Point, masked: u64) -> Result<Self, Error> {
        non_identity(&commitment)?;
        Ok(Self { commitment, masked })
    }

    /// The output the payer makes of `output`: its commitment under
    /// `keyset` and its amount masked for the payee.
    pub fn from_derivation(
        keyset: &Keyset,
        output: &crate::note::Derivation,
    ) -> Result<Self, Error> {
        Self::new(output.commitment(keyset), output.masked_amount())
    }

    pub fn commitment(&self) -> Point {
        self.commitment
    }

    /// The amount as the payee's shared secret masks it: unmask with
    /// [`crate::note::mask_amount`].
    pub fn masked_amount(&self) -> u64 {
        self.masked
    }

    /// Whether `opening` is this output: what a claim of it as an item
    /// opens it with. Says nothing of who may sign for its note.
    pub fn opened_by(&self, keyset: &Keyset, opening: &Opening) -> bool {
        opening.commitment(keyset.value()) == self.commitment
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.commitment.0);
        bytes.extend(self.masked.to_be_bytes());
    }

    /// `C ‖ masked amount`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(OUTPUT_BYTES);
        self.encode(&mut bytes);
        bytes
    }

    /// Exactly [`OUTPUT_BYTES`] of [`Output::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != OUTPUT_BYTES {
            return Err(bad("output length"));
        }
        Self::decode(&mut Reader(bytes))
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self, Error> {
        Self::new(Point(reader.array()?), reader.u64()?)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TimedLock {
    terms: LockTerms,
    refund: Vec<Output>,
    fee: Msat,
}

impl std::fmt::Debug for TimedLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TimedLock(..)")
    }
}

impl TimedLock {
    /// A lock whose refund branch pays the public `fee`.
    pub fn new(terms: impl Into<LockTerms>, refund: Vec<Output>, fee: Msat) -> Result<Self, Error> {
        bounded(&refund, MAX_OUTPUTS)?;
        check_fee(fee)?;
        Ok(Self {
            terms: terms.into(),
            refund,
            fee,
        })
    }
    pub fn terms(&self) -> &LockTerms {
        &self.terms
    }
    pub fn refund(&self) -> &[Output] {
        &self.refund
    }
    /// The refund branch's fee.
    pub fn fee(&self) -> Msat {
        self.fee
    }
}

fn check_fee(fee: Msat) -> Result<(), Error> {
    if fee.msat() >> RANGE_BITS != 0 {
        return Err(bad("fee out of range"));
    }
    Ok(())
}

/// Ordered unsigned body. Neither its ID nor its witness authorizes
/// consumption. Owner signatures and a complete grant must be checked by a
/// later, separate authorization layer before any state change.
#[derive(Clone, PartialEq, Eq)]
pub struct Proposal {
    keyset: [u8; 32],
    eph: Point,
    inputs: Vec<Message>,
    outputs: Vec<Output>,
    fee: Msat,
    lock: Option<TimedLock>,
}

impl std::fmt::Debug for Proposal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpendProposal(..)")
    }
}

impl Proposal {
    /// Build an unsigned proposal of the notes `inputs` (their identities),
    /// whose payment branch pays the public `fee`. How much the outputs hold
    /// is the witness's ([`SpendWitness`]), not the body's.
    pub fn new(
        keyset: &Keyset,
        inputs: Vec<Message>,
        eph: Point,
        outputs: Vec<Output>,
        fee: Msat,
        lock: Option<TimedLock>,
    ) -> Result<Self, Error> {
        let proposal = Self {
            keyset: *keyset.id(),
            eph,
            inputs,
            outputs,
            fee,
            lock,
        };
        proposal.verify_structure()?;
        Ok(proposal)
    }

    pub fn keyset_id(&self) -> &[u8; 32] {
        &self.keyset
    }
    pub fn ephemeral(&self) -> Point {
        self.eph
    }
    /// The identities of the notes it spends, in body order.
    pub fn inputs(&self) -> &[Message] {
        &self.inputs
    }
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }
    /// The payment branch's fee.
    pub fn fee(&self) -> Msat {
        self.fee
    }
    pub fn lock(&self) -> Option<&TimedLock> {
        self.lock.as_ref()
    }

    /// The branches with their outputs and fees, the payment first.
    pub fn branches(&self) -> Vec<(Branch, &[Output], Msat)> {
        let mut branches = vec![(Branch::Pay, self.outputs.as_slice(), self.fee)];
        if let Some(lock) = &self.lock {
            branches.push((Branch::Refund, lock.refund.as_slice(), lock.fee));
        }
        branches
    }

    /// The proposal is of `keyset`: what is read of it without a curve
    /// operation. The notes' issuance is the hub's to check
    /// ([`SpendWitness::verify`]).
    pub(crate) fn names(&self, keyset: &Keyset) -> Result<(), Error> {
        if &self.keyset != keyset.id() {
            return Err(bad("proposal keyset"));
        }
        Ok(())
    }

    fn verify_structure(&self) -> Result<(), Error> {
        non_identity(&self.eph)?;
        bounded(&self.inputs, MAX_INPUTS)?;
        check_fee(self.fee)?;
        let mut seen = BTreeSet::new();
        for input in &self.inputs {
            if !seen.insert(input.to_bytes()) {
                return Err(bad("duplicate proposal input"));
            }
        }
        let mut targets = BTreeSet::new();
        let mut check_outputs = |outputs: &[Output]| -> Result<(), Error> {
            bounded(outputs, MAX_OUTPUTS)?;
            for output in outputs {
                non_identity(&output.commitment)?;
                if !targets.insert(output.commitment) {
                    return Err(bad("duplicate proposal output"));
                }
            }
            Ok(())
        };
        check_outputs(&self.outputs)?;
        if let Some(lock) = &self.lock {
            check_outputs(&lock.refund)?;
            check_fee(lock.fee)?;
            if lock.terms().signature().is_some() && self.commitment_bytes().len() > MAX_BODY_BYTES
            {
                return Err(bad("signature lock exceeds the contract body limit"));
            }
        }
        Ok(())
    }

    /// Canonical commitment body, not a complete signed-source wire message.
    /// No proof, signature, grant, activation witness or private capability is
    /// included. Preserve order because output positions identify receipts.
    pub fn commitment_bytes(&self) -> Vec<u8> {
        let mut bytes = TAG.to_vec();
        bytes.extend(self.keyset);
        bytes.extend(self.eph.0);
        bytes.extend(count(&self.inputs).expect("validated inputs").to_be_bytes());
        for input in &self.inputs {
            bytes.extend(input.to_bytes());
        }
        encode_outputs(&self.outputs, &mut bytes);
        bytes.extend(self.fee.msat().to_be_bytes());
        match &self.lock {
            None => bytes.push(0),
            Some(lock) => {
                bytes.push(match lock.terms {
                    LockTerms::Hash(_) => 1,
                    LockTerms::Tx(_) => 2,
                    LockTerms::Point(_) => 3,
                    LockTerms::Signature(_) => 4,
                });
                bytes.extend(lock.terms.to_bytes());
                encode_outputs(&lock.refund, &mut bytes);
                bytes.extend(lock.fee.msat().to_be_bytes());
            }
        }
        bytes
    }

    pub fn id(&self) -> ProposalId {
        body_id(&self.commitment_bytes())
    }

    /// Structural decoding only. A valid body can still have no valid
    /// witness, supported keyset or owner authorization. Call
    /// verify separately; this decoder is deliberately context-free.
    pub fn from_commitment_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader(bytes);
        if reader.take(TAG.len())? != TAG {
            return Err(bad("proposal tag"));
        }
        let keyset_id = reader.array()?;
        let eph = Point(reader.array()?);
        let n = reader.count(MESSAGE_BYTES)?;
        let mut inputs = Vec::new();
        for _ in 0..n {
            inputs.push(Message::from_bytes(reader.take(MESSAGE_BYTES)?)?);
        }
        let outputs = decode_outputs(&mut reader)?;
        let fee = Msat::from_msat(reader.u64()?);
        let lock = match reader.array::<1>()?[0] {
            0 => None,
            kind @ (1..=4) => {
                let terms = match kind {
                    1 => {
                        if reader.0.len() < TIMED_TERMS_BYTES {
                            return Err(bad("truncated timed terms"));
                        }
                        LockTerms::Hash(TimedTerms::decode(&mut reader)?)
                    }
                    2 => {
                        if reader.0.len() < TX_TERMS_BYTES {
                            return Err(bad("truncated transaction lock terms"));
                        }
                        LockTerms::Tx(TxTerms::decode(&mut reader)?)
                    }
                    3 => {
                        if reader.0.len() < POINT_TERMS_BYTES {
                            return Err(bad("truncated point lock terms"));
                        }
                        LockTerms::Point(PointTerms::decode(&mut reader)?)
                    }
                    _ => {
                        if reader.0.len() < SIGNATURE_TERMS_BYTES {
                            return Err(bad("truncated signature lock terms"));
                        }
                        LockTerms::Signature(SignatureTerms::decode(&mut reader)?)
                    }
                };
                let refund = decode_outputs(&mut reader)?;
                Some(TimedLock::new(
                    terms,
                    refund,
                    Msat::from_msat(reader.u64()?),
                )?)
            }
            _ => return Err(bad("unknown proposal lock tag")),
        };
        if !reader.0.is_empty() {
            return Err(bad("trailing proposal bytes"));
        }
        let proposal = Self {
            keyset: keyset_id,
            eph,
            inputs,
            outputs,
            fee,
            lock,
        };
        proposal.verify_structure()?;
        Ok(proposal)
    }
}

/// A spend's witness: what the hub checks before it grants or records the
/// spend, and need not keep. It is never part of [`Proposal::id`] nor of
/// [`Proposal::commitment_bytes`], and no dispute reads it: it shows each
/// input note (its MAC re-randomized, its amount committed), each output's
/// amount in range and each branch balanced against its public fee.
///
/// Every proof's context is the proposal's id: a witness is of one
/// proposal. Input `i` is shown at index `i`; an output at its issuance
/// index ([`crate::address::index`]); a branch's balance at 0 (payment) or
/// 1 (refund).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendWitness {
    /// Each input, in body order.
    pub shown: Vec<Shown>,
    /// Each output, the payment's then the refund's, in body order.
    pub range: Vec<RangeProof>,
    /// Each branch, the payment's then the refund's.
    pub balance: Vec<BalanceProof>,
}

const BALANCE_BYTES: usize = 96;

fn branch_number(branch: Branch) -> u32 {
    match branch {
        Branch::Pay => 0,
        Branch::Refund => 1,
    }
}

/// The helper threads that range proofs may run on, in all, so that callers
/// serving many spends at once cannot make one thread per output each.
#[cfg(not(target_arch = "wasm32"))]
struct HelperBudget {
    used: std::sync::atomic::AtomicUsize,
    limit: usize,
}

/// A taken helper slot, given back when dropped, a panic included.
#[cfg(not(target_arch = "wasm32"))]
struct HelperSlot<'a>(&'a HelperBudget);

#[cfg(not(target_arch = "wasm32"))]
impl HelperBudget {
    fn new(limit: usize) -> Self {
        Self {
            used: std::sync::atomic::AtomicUsize::new(0),
            limit,
        }
    }

    /// A slot if fewer than `limit` are taken, else none.
    fn take(&self) -> Option<HelperSlot<'_>> {
        use std::sync::atomic::Ordering::{AcqRel, Acquire};
        self.used
            .try_update(AcqRel, Acquire, |n| (n < self.limit).then_some(n + 1))
            .ok()
            .map(|_| HelperSlot(self))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for HelperSlot<'_> {
    fn drop(&mut self) {
        self.0
            .used
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// `f` of each item, in order: the range proofs of a spend's outputs run
/// side by side where threads exist. Helper threads, past the calling one,
/// number at most the machine's cores in all, over every caller: an item
/// with no slot free, or whose thread cannot start, runs on the calling
/// thread. The work and the results are those of `items.iter().map(f)`.
#[cfg(not(target_arch = "wasm32"))]
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    static BUDGET: std::sync::OnceLock<HelperBudget> = std::sync::OnceLock::new();
    let budget = BUDGET.get_or_init(|| {
        HelperBudget::new(std::thread::available_parallelism().map_or(1, usize::from))
    });
    par_map_within(budget, items, f)
}

#[cfg(not(target_arch = "wasm32"))]
fn par_map_within<T: Sync, R: Send>(
    budget: &HelperBudget,
    items: &[T],
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let Some((first, rest)) = items.split_first() else {
        return Vec::new();
    };
    std::thread::scope(|scope| {
        let f = &f;
        let spawned: Vec<_> = rest
            .iter()
            .map(|x| {
                let slot = budget.take()?;
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        let _slot = slot;
                        f(x)
                    })
                    .ok()
            })
            .collect();
        let mut out = vec![f(first)];
        out.extend(rest.iter().zip(spawned).map(|(x, t)| match t {
            None => f(x),
            Some(t) => match t.join() {
                Ok(r) => r,
                Err(panic) => std::panic::resume_unwind(panic),
            },
        }));
        out
    })
}

/// Browsers have no threads to spawn.
#[cfg(target_arch = "wasm32")]
fn par_map<T, R>(items: &[T], f: impl Fn(&T) -> R) -> Vec<R> {
    items.iter().map(f).collect()
}

impl SpendWitness {
    /// The payer's witness of `proposal`: `inputs` are the notes it spends,
    /// in body order, and `outputs` the openings of its outputs, the
    /// payment's then the refund's, in body order. Fails if the notes are
    /// not the proposal's, if an opening is not its output, or if a branch
    /// does not balance.
    pub fn prove(
        keyset: &Keyset,
        proposal: &Proposal,
        inputs: &[value::Note],
        outputs: &[Opening],
    ) -> Result<Self, Error> {
        proposal.names(keyset)?;
        let vks = keyset.value();
        let ctx = *proposal.id().as_bytes();
        if inputs.len() != proposal.inputs.len() {
            return Err(bad("a note for each input"));
        }
        let mut shown = Vec::new();
        let mut ds = Vec::new();
        let mut rhos = Vec::new();
        for (i, (note, identity)) in inputs.iter().zip(&proposal.inputs).enumerate() {
            if note.opening.identity() != identity.to_bytes() {
                return Err(bad("input note is not the proposal's"));
            }
            let (one, rho) = value::show(vks, &ctx, index_u32(i)?, note)?;
            ds.push(one.d);
            rhos.push(rho);
            shown.push(one);
        }
        let branches = proposal.branches();
        let total: usize = branches.iter().map(|(_, outs, _)| outs.len()).sum();
        if outputs.len() != total {
            return Err(bad("an opening for each output"));
        }
        let held: u128 = inputs.iter().map(|n| u128::from(n.opening.v)).sum();
        let (mut jobs, mut balance) = (Vec::new(), Vec::new());
        let mut rest = outputs;
        for (branch, outs, fee) in branches {
            let (openings, tail) = rest.split_at(outs.len());
            rest = tail;
            let paid: u128 = openings.iter().map(|o| u128::from(o.v)).sum();
            if paid + u128::from(fee.msat()) != held {
                return Err(bad("a branch's outputs and fee are not its inputs"));
            }
            for (position, (opening, output)) in openings.iter().zip(outs).enumerate() {
                if !output.opened_by(keyset, opening) {
                    return Err(bad("opening is not the proposal's output"));
                }
                jobs.push((branch, position, opening));
            }
            balance.push(value::balance_prove(
                vks,
                &ctx,
                branch_number(branch),
                &ds,
                &rhos,
                openings,
                fee.msat(),
            )?);
        }
        let range = par_map(&jobs, |&(branch, position, opening)| {
            value::range_prove(vks, &ctx, address::index(branch, position)?, opening)
        })
        .into_iter()
        .collect::<Result<_, _>>()?;
        Ok(Self {
            shown,
            range,
            balance,
        })
    }

    /// The hub's check: every input shown is a note it issued (its MAC under
    /// its own `m`, recomputed from the identity), every output is in range
    /// and every branch's inputs equal its outputs and fee.
    pub fn verify(&self, key: &value::IssuerKey, proposal: &Proposal) -> Result<(), Error> {
        let vks = key.keyset();
        let ctx = *proposal.id().as_bytes();
        let branches = proposal.branches();
        let total: usize = branches.iter().map(|(_, outs, _)| outs.len()).sum();
        if self.shown.len() != proposal.inputs.len()
            || self.range.len() != total
            || self.balance.len() != branches.len()
        {
            return Err(bad("the witness does not line up with the spend"));
        }
        let mut ds = Vec::new();
        for (i, (shown, identity)) in self.shown.iter().zip(&proposal.inputs).enumerate() {
            let m = value::note_m(identity.owner(), identity.hold());
            ds.push(shown.verify(key, &ctx, index_u32(i)?, &m)?);
        }
        let mut jobs = Vec::new();
        let mut proofs = self.range.iter();
        for (branch, outs, _) in &branches {
            for (position, output) in outs.iter().enumerate() {
                let proof = proofs.next().expect("counted above");
                jobs.push((*branch, position, &output.commitment, proof));
            }
        }
        let mut ranges = par_map(&jobs, |&(branch, position, c, proof)| {
            value::range_verify(vks, &ctx, address::index(branch, position)?, c, proof)
        })
        .into_iter();
        for ((branch, outs, fee), balance) in branches.into_iter().zip(&self.balance) {
            let mut cs = Vec::new();
            for output in outs {
                ranges.next().expect("counted above")?;
                cs.push(output.commitment);
            }
            value::balance_verify(
                vks,
                &ctx,
                branch_number(branch),
                &ds,
                &cs,
                fee.msat(),
                balance,
            )?;
        }
        Ok(())
    }

    /// `shown ‖ range ‖ balance`, each counted by the proposal's shape.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for shown in &self.shown {
            bytes.extend(shown.to_bytes());
        }
        for range in &self.range {
            bytes.extend(range.to_bytes());
        }
        for balance in &self.balance {
            bytes.extend(balance.to_bytes());
        }
        bytes
    }

    /// Decode [`SpendWitness::to_bytes`] as the witness of `proposal`: the
    /// counts are the proposal's, so they are never read from the bytes.
    pub fn from_bytes(proposal: &Proposal, bytes: &[u8]) -> Result<Self, Error> {
        let branches = proposal.branches();
        let outputs: usize = branches.iter().map(|(_, outs, _)| outs.len()).sum();
        let inputs = proposal.inputs.len();
        if bytes.len()
            != inputs * SHOWN_BYTES + outputs * RANGE_PROOF_BYTES + branches.len() * BALANCE_BYTES
        {
            return Err(bad("witness length"));
        }
        let (shown, rest) = bytes.split_at(inputs * SHOWN_BYTES);
        let (range, balance) = rest.split_at(outputs * RANGE_PROOF_BYTES);
        Ok(Self {
            shown: shown
                .chunks(SHOWN_BYTES)
                .map(Shown::from_bytes)
                .collect::<Result<_, _>>()?,
            range: range
                .chunks(RANGE_PROOF_BYTES)
                .map(RangeProof::from_bytes)
                .collect::<Result<_, _>>()?,
            balance: balance
                .chunks(BALANCE_BYTES)
                .map(BalanceProof::from_bytes)
                .collect::<Result<_, _>>()?,
        })
    }
}

fn index_u32(i: usize) -> Result<u32, Error> {
    u32::try_from(i).map_err(|_| bad("input index"))
}

fn count<T>(items: &[T]) -> Result<u32, Error> {
    if items.is_empty() {
        return Err(bad("empty proposal vector"));
    }
    u32::try_from(items.len()).map_err(|_| bad("proposal count overflow"))
}

/// [`count`], and no more than `most`.
fn bounded<T>(items: &[T], most: usize) -> Result<u32, Error> {
    if items.len() > most {
        return Err(bad("more inputs or outputs than a proposal may have"));
    }
    count(items)
}

/// The id of the proposal that commits to `body`
/// ([`Proposal::commitment_bytes`]), with nothing of it read. Whoever signed
/// the id knows what the bytes say; whoever only cites her signature need
/// not ([`body_input`]).
pub fn body_id(body: &[u8]) -> ProposalId {
    ProposalId(tagged_hash("licash/source-proposal/v3", &[body]))
}

/// Input `index` of the proposal of `keyset` that commits to `body`, read
/// where it lies: nothing else of the body is decoded, so reading it costs
/// the same whatever the proposal spends and makes. The body is one a
/// proposal may have as far as it is read: its tag, its keyset, from one
/// to [`MAX_INPUTS`] inputs, no more than `max_bytes`
/// ([`crate::recovery::max_body_bytes`] of its contract's graph). Whether
/// the rest of it is a proposal is for whoever signed its id to have known.
pub fn body_input(
    keyset: &[u8; 32],
    body: &[u8],
    index: u32,
    max_bytes: usize,
) -> Result<Message, Error> {
    if body.len() > max_bytes {
        return Err(bad("proposal body too long"));
    }
    let head = body
        .get(..BODY_HEAD_BYTES + 4)
        .ok_or_else(|| bad("truncated proposal body"))?;
    if &head[..TAG.len()] != TAG {
        return Err(bad("proposal tag"));
    }
    if &head[TAG.len()..TAG.len() + 32] != keyset {
        return Err(bad("proposal keyset"));
    }
    let inputs = u32::from_be_bytes(head[BODY_HEAD_BYTES..].try_into().expect("four bytes"));
    if inputs == 0 || inputs as usize > MAX_INPUTS {
        return Err(bad("proposal body input count"));
    }
    if index >= inputs {
        return Err(bad("proposal body input index"));
    }
    // Bounded by MAX_INPUTS, so nothing here overflows.
    let at = BODY_HEAD_BYTES + 4 + index as usize * MESSAGE_BYTES;
    let bytes = body
        .get(at..at + MESSAGE_BYTES)
        .ok_or_else(|| bad("truncated proposal body"))?;
    Message::from_bytes(bytes)
}

/// One of the outputs a Base's holder funds: a funded note is issued in
/// public ([`crate::value::public_verify`]), so its amount is named in the
/// clear beside its commitment `C`, and the statement checks that they sum to
/// her deposit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FundedOutput {
    commitment: Point,
    amount: Msat,
}

impl std::fmt::Debug for FundedOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FundedOutput(..)")
    }
}

/// A [`FundedOutput`]'s bytes: `C ‖ v`.
pub const FUNDED_OUTPUT_BYTES: usize = 33 + 8;

impl FundedOutput {
    pub fn new(commitment: Point, amount: Msat) -> Result<Self, Error> {
        non_identity(&commitment)?;
        if amount.msat() >> RANGE_BITS != 0 {
            return Err(bad("funded amount out of range"));
        }
        Ok(Self { commitment, amount })
    }

    /// The funded output of `opening` under `keyset`, whose amount it names.
    pub fn from_opening(keyset: &Keyset, opening: &Opening) -> Result<Self, Error> {
        Self::new(
            opening.commitment(keyset.value()),
            Msat::from_msat(opening.v),
        )
    }

    pub fn commitment(&self) -> Point {
        self.commitment
    }

    /// Its public amount: what a funded item of it must say it is worth.
    pub fn amount(&self) -> Msat {
        self.amount
    }

    /// Whether `opening` is this output: its commitment is `C` and its
    /// amount the public one.
    pub fn opened_by(&self, keyset: &Keyset, opening: &Opening) -> bool {
        opening.v == self.amount.msat() && opening.commitment(keyset.value()) == self.commitment
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.commitment.0);
        bytes.extend(self.amount.msat().to_be_bytes());
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(FUNDED_OUTPUT_BYTES);
        self.encode(&mut bytes);
        bytes
    }

    /// Exactly [`FUNDED_OUTPUT_BYTES`] of [`FundedOutput::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != FUNDED_OUTPUT_BYTES {
            return Err(bad("funded output length"));
        }
        let mut reader = Reader(bytes);
        Self::new(
            Point(reader.array()?),
            Msat::from_msat(u64::from_be_bytes(reader.array()?)),
        )
    }
}

/// The commitment a Base makes to the outputs its holder funds, in
/// order: refused if there are none.
pub fn funded_root(outputs: &[FundedOutput]) -> Result<[u8; 32], Error> {
    count(outputs)?;
    let mut bytes = u32::try_from(outputs.len())
        .map_err(|_| bad("proposal count overflow"))?
        .to_be_bytes()
        .to_vec();
    for output in outputs {
        output.encode(&mut bytes);
    }
    Ok(tagged_hash("licash/funded-outputs/v3", &[&bytes]))
}

fn encode_outputs(outputs: &[Output], bytes: &mut Vec<u8>) {
    bytes.extend(count(outputs).expect("validated outputs").to_be_bytes());
    for output in outputs {
        output.encode(bytes);
    }
}

fn decode_outputs(reader: &mut Reader<'_>) -> Result<Vec<Output>, Error> {
    let n = reader.count(OUTPUT_BYTES)?;
    let mut outputs = Vec::new();
    for _ in 0..n {
        outputs.push(Output::decode(reader)?);
    }
    Ok(outputs)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.0.len() {
            return Err(bad("truncated proposal body"));
        }
        let (bytes, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(bytes)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.take(N)?.try_into().expect("checked field width"))
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(self.array()?))
    }
    fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_be_bytes(self.array()?))
    }
    fn count(&mut self, width: usize) -> Result<usize, Error> {
        let n = usize::try_from(self.u32()?).map_err(|_| bad("proposal count overflow"))?;
        // Check before looping or allocating. This is a framing bound, not
        // a measured production witness or source-capacity profile.
        if n == 0 || n > self.0.len() / width {
            return Err(bad("proposal count exceeds body"));
        }
        Ok(n)
    }
}

/// The hash of a timed lock's preimage: SHA256, as in Bitcoin and Lightning.
pub fn lock_hash(preimage: &[u8; 32]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(preimage).into()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod par_map_tests {
    use super::{par_map_within, HelperBudget};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[test]
    fn par_map_bounds_live_threads_over_many_callers() {
        const CALLERS: usize = 64;
        const LIMIT: usize = 4;
        let budget = HelperBudget::new(LIMIT);
        let live = AtomicUsize::new(0);
        let high = AtomicUsize::new(0);
        let items: Vec<usize> = (0..32).collect();
        std::thread::scope(|scope| {
            for _ in 0..CALLERS {
                scope.spawn(|| {
                    let out = par_map_within(&budget, &items, |&i| {
                        let now = live.fetch_add(1, SeqCst) + 1;
                        high.fetch_max(now, SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        live.fetch_sub(1, SeqCst);
                        i * 2
                    });
                    assert_eq!(out, items.iter().map(|i| i * 2).collect::<Vec<_>>());
                });
            }
        });
        assert!(
            high.load(SeqCst) <= LIMIT + CALLERS,
            "{}",
            high.load(SeqCst)
        );
        assert_eq!(budget.used.load(SeqCst), 0);
    }

    #[test]
    fn par_map_with_no_slots_runs_on_the_caller() {
        let budget = HelperBudget::new(0);
        let me = std::thread::current().id();
        let out = par_map_within(&budget, &[1, 2, 3], |&i| {
            assert_eq!(std::thread::current().id(), me);
            i + 1
        });
        assert_eq!(out, [2, 3, 4]);
    }

    #[test]
    fn par_map_panic_is_resumed_and_frees_its_slot() {
        let budget = HelperBudget::new(4);
        let caught = std::panic::catch_unwind(|| {
            par_map_within(&budget, &[0, 1, 2, 3], |&i| {
                if i == 2 {
                    panic!("item 2");
                }
                i
            })
        });
        let panic = caught.expect_err("the panic is resumed");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"item 2"));
        assert_eq!(budget.used.load(SeqCst), 0);
    }
}

#[cfg(test)]
mod signature_lock_tests {
    use super::*;
    use crate::note::IssuerKeys;
    use k256::Scalar;

    fn terms(key: [u8; 32]) -> SignatureTerms {
        SignatureTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            1_000,
            3,
            key,
            [43; 32],
        )
        .unwrap()
    }

    fn proposal(terms: SignatureTerms) -> Proposal {
        let keys = IssuerKeys::random();
        let key = |k: u64| crypto::x_only_pub(&Scalar::from(k));
        let point = |k: u64| Point::from_projective(&crypto::generator_mul(&Scalar::from(k)));
        let output = Output::new(point(5), 7).unwrap();
        let refund = Output::new(point(6), 7).unwrap();
        let lock = TimedLock::new(terms, vec![refund], Msat::from_msat(0)).unwrap();
        Proposal::new(
            keys.keyset(),
            vec![Message::new(key(17), key(19)).unwrap()],
            point(3),
            vec![output],
            Msat::from_msat(0),
            Some(lock),
        )
        .unwrap()
    }

    #[test]
    fn signature_lock_terms_round_trip_and_expose_fields() {
        let key = crypto::x_only_pub(&Scalar::from(9u64));
        let terms = terms(key);
        assert_eq!(terms.key(), &key);
        assert_eq!(terms.commitment(), &[43; 32]);
        assert_eq!(terms.expiry(), 1_000);
        assert_eq!(terms.depth(), 3);
        let bytes = terms.to_bytes();
        assert_eq!(bytes.len(), SIGNATURE_TERMS_BYTES);
        assert_eq!(&bytes[41..73], &key);
        assert_eq!(&bytes[73..], &[43; 32]);
        assert_eq!(SignatureTerms::from_bytes(&bytes).unwrap(), terms);
        assert!(SignatureTerms::from_bytes(&bytes[1..]).is_err());
        assert!(SignatureTerms::from_bytes(&[bytes.as_slice(), &[0]].concat()).is_err());
        let lock = LockTerms::from(terms.clone());
        assert_eq!(lock.signature(), Some(&terms));
        assert!(lock.hash().is_none() && lock.tx().is_none() && lock.point().is_none());
        assert_eq!(lock.to_bytes(), bytes);
        assert_eq!(lock.root(), terms.root());
    }

    #[test]
    fn signature_lock_refuses_an_invalid_key_and_a_bad_horizon() {
        assert!(SignatureTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            1_000,
            3,
            [0; 32],
            [0; 32],
        )
        .is_err());
        let key = crypto::x_only_pub(&Scalar::from(9u64));
        assert!(SignatureTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            0,
            3,
            key,
            [0; 32],
        )
        .is_err());
        let mut bytes = terms(key).to_bytes();
        bytes[41..73].fill(0);
        assert!(SignatureTerms::from_bytes(&bytes).is_err());
    }

    #[test]
    fn signature_lock_pays_only_the_keys_signature_of_its_source_and_commitment() {
        let sk = Scalar::from(9u64);
        let terms = terms(crypto::x_only_pub(&sk));
        let source = ProposalId::from_bytes([37; 32]);
        let other = ProposalId::from_bytes([38; 32]);
        assert_ne!(terms.digest(&source), terms.digest(&other));
        assert_eq!(
            terms.digest(&source),
            tagged_hash(
                "licash/signature-lock-accept/v1",
                &[source.as_bytes(), &[43; 32]]
            )
        );
        let signature = crypto::schnorr_sign(&sk, &terms.digest(&source)).unwrap();
        assert!(terms.pays(&source, &signature));
        assert!(!terms.pays(&other, &signature));
        let wrong = crypto::schnorr_sign(&Scalar::from(10u64), &terms.digest(&source)).unwrap();
        assert!(!terms.pays(&source, &wrong));
        assert!(!LockTerms::from(terms).pays(&[0; 32]));
    }

    #[test]
    fn signature_lock_proposal_bytes_use_kind_four_and_round_trip() {
        let terms = terms(crypto::x_only_pub(&Scalar::from(9u64)));
        let proposal = proposal(terms.clone());
        let bytes = proposal.commitment_bytes();
        let kind_at = bytes.len() - (1 + SIGNATURE_TERMS_BYTES + 4 + OUTPUT_BYTES + 8);
        assert_eq!(bytes[kind_at], 4);
        assert_eq!(
            &bytes[kind_at + 1..kind_at + 1 + SIGNATURE_TERMS_BYTES],
            &terms.to_bytes()
        );
        let decoded = Proposal::from_commitment_bytes(&bytes).unwrap();
        assert_eq!(decoded, proposal);
        assert_eq!(decoded.lock().unwrap().terms().signature(), Some(&terms));
        assert_eq!(decoded.id(), proposal.id());
        assert!(Proposal::from_commitment_bytes(&bytes[..bytes.len() - 1]).is_err());
    }
}
