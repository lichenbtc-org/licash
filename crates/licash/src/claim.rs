//! Unsigned claim composition and its digest E, not a recovery or counter
//! predicate.
//!
//! Public construction checks metadata consistency and the exact Q-authorization
//! union. It does not prove issuance, ownership, source-output openings,
//! source-body matching, positive activation, publication or final-D authority.

use crate::{
    amount::MSAT_PER_SAT,
    chain::{ActivationRef, TxReference},
    crypto::{tagged_hash, ScalarBytes},
    hold,
    note::{Keyset, Message},
    source::{self, Certificate},
    spend::{LockTerms, PointTerms, ProposalId, SignatureTerms, TimedTerms, TxTerms},
    value::{Opening, RANGE_BITS},
    Error, Msat,
};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_ITEMS: usize = 64;
fn bad(reason: &str) -> Error {
    Error::Protocol(reason.into())
}
fn count(n: usize) -> Result<[u8; 4], Error> {
    Ok(u32::try_from(n)
        .map_err(|_| bad("claim component count overflow"))?
        .to_be_bytes())
}

/// Externally authenticated opening context. Merely naming these values does
/// not authorize them; the complete predicate must verify the actual opening.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Context {
    /// The opening's Base digest ([`crate::base::Base::digest`]).
    pub base: [u8; 32],
    pub deposit: [u8; 36],
    pub cap: u32,
}
impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClaimContext(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Branch {
    Pay,
    Refund,
}
impl Branch {
    fn tag(self) -> u8 {
        match self {
            Self::Pay => 0,
            Self::Refund => 1,
        }
    }
}

/// The terms of a lock of the holder's own notes: a hash, point or signature
/// lock's. Never a transaction lock's: such a lock is certified by its hub
/// or not claimed.
#[derive(Clone, PartialEq, Eq)]
pub enum OwnTerms {
    Hash(TimedTerms),
    Point(PointTerms),
    Signature(SignatureTerms),
}
impl std::fmt::Debug for OwnTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnTerms(..)")
    }
}
impl From<TimedTerms> for OwnTerms {
    fn from(terms: TimedTerms) -> Self {
        Self::Hash(terms)
    }
}
impl From<PointTerms> for OwnTerms {
    fn from(terms: PointTerms) -> Self {
        Self::Point(terms)
    }
}
impl TryFrom<&LockTerms> for OwnTerms {
    type Error = Error;

    fn try_from(terms: &LockTerms) -> Result<Self, Error> {
        match terms {
            LockTerms::Hash(terms) => Ok(Self::Hash(terms.clone())),
            LockTerms::Point(terms) => Ok(Self::Point(terms.clone())),
            LockTerms::Signature(terms) => Ok(Self::Signature(terms.clone())),
            LockTerms::Tx(_) => Err(bad("the lock is neither a hash nor a point lock")),
        }
    }
}
impl OwnTerms {
    /// The terms' bytes: [`crate::spend::TIMED_TERMS_BYTES`] or
    /// [`crate::spend::POINT_TERMS_BYTES`].
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Hash(terms) => terms.to_bytes().to_vec(),
            Self::Point(terms) => terms.to_bytes().to_vec(),
            Self::Signature(terms) => terms.to_bytes().to_vec(),
        }
    }
}

/// Source inputs are public identities `P ‖ Q`, never private payer note
/// openings. Source
/// classes are explicit, not inferred from absent persisted admission data.
#[derive(Clone)]
pub enum Source {
    Plain {
        id: ProposalId,
        inputs: Vec<Message>,
    },
    OwnInputs {
        id: ProposalId,
        inputs: Vec<Message>,
        terms: OwnTerms,
    },
    Admitted(Certificate),
}
impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClaimSource(..)")
    }
}
impl Source {
    pub fn id(&self) -> ProposalId {
        match self {
            Self::Plain { id, .. } | Self::OwnInputs { id, .. } => *id,
            Self::Admitted(cert) => cert.metadata().source_id(),
        }
    }
    pub fn inputs(&self) -> &[Message] {
        match self {
            Self::Plain { inputs, .. } | Self::OwnInputs { inputs, .. } => inputs,
            Self::Admitted(cert) => cert.metadata().inputs(),
        }
    }
    /// The terms of a hash lock: none of a plain source, nor of a
    /// transaction lock ([`Self::tx_terms`]) or a point lock
    /// ([`Self::point_terms`]).
    pub fn terms(&self) -> Option<&TimedTerms> {
        match self {
            Self::Plain { .. } => None,
            Self::OwnInputs { terms, .. } => match terms {
                OwnTerms::Hash(terms) => Some(terms),
                OwnTerms::Point(_) | OwnTerms::Signature(_) => None,
            },
            Self::Admitted(cert) => cert.metadata().terms().hash(),
        }
    }
    /// The terms of a lock of her own notes: none of another source.
    pub fn own_terms(&self) -> Option<&OwnTerms> {
        match self {
            Self::OwnInputs { terms, .. } => Some(terms),
            Self::Plain { .. } | Self::Admitted(_) => None,
        }
    }
    /// The expiry and depth of a hash, point or signature lock: none of a plain
    /// source, nor of a transaction lock.
    pub fn timed_horizon(&self) -> Option<(u32, u32)> {
        match (self.terms(), self.point_terms()) {
            (Some(t), _) => Some((t.expiry(), t.depth())),
            (None, Some(t)) => Some((t.expiry(), t.depth())),
            (None, None) => self.signature_terms().map(|t| (t.expiry(), t.depth())),
        }
    }
    /// The terms of a point lock: a certified source or a lock of her own
    /// notes may be one.
    pub fn point_terms(&self) -> Option<&PointTerms> {
        match self {
            Self::Admitted(cert) => cert.metadata().terms().point(),
            Self::OwnInputs {
                terms: OwnTerms::Point(terms),
                ..
            } => Some(terms),
            Self::Plain { .. } | Self::OwnInputs { .. } => None,
        }
    }
    /// The terms binding a recipient signature to this proposal.
    pub fn signature_terms(&self) -> Option<&SignatureTerms> {
        match self {
            Self::Admitted(cert) => cert.metadata().terms().signature(),
            Self::OwnInputs {
                terms: OwnTerms::Signature(terms),
                ..
            } => Some(terms),
            _ => None,
        }
    }
    /// The terms of a transaction lock: only a certified source is one.
    pub fn tx_terms(&self) -> Option<&TxTerms> {
        match self {
            Self::Admitted(cert) => cert.metadata().terms().tx(),
            Self::Plain { .. } | Self::OwnInputs { .. } => None,
        }
    }
    fn reference_bytes(&self) -> Result<Vec<u8>, Error> {
        source::input_root(self.inputs())?;
        let mut bytes = vec![match self {
            Self::Plain { .. } => 0,
            Self::OwnInputs {
                terms: OwnTerms::Hash(_),
                ..
            } => 1,
            Self::Admitted(_) => 2,
            Self::OwnInputs {
                terms: OwnTerms::Point(_),
                ..
            } => 3,
            Self::OwnInputs {
                terms: OwnTerms::Signature(_),
                ..
            } => 4,
        }];
        bytes.extend(self.id().as_bytes());
        // Admitted metadata lives in the separately counted certificate root.
        if !matches!(self, Self::Admitted(_)) {
            bytes.extend(count(self.inputs().len())?);
            for input in self.inputs() {
                bytes.extend(input.to_bytes());
            }
            if let Some(terms) = self.own_terms() {
                bytes.extend(terms.to_bytes());
            }
        }
        Ok(bytes)
    }
    fn same_unsigned(&self, other: &Self) -> Result<bool, Error> {
        if self.reference_bytes()? != other.reference_bytes()? {
            return Ok(false);
        }
        Ok(match (self, other) {
            (Self::Admitted(a), Self::Admitted(b)) => a.metadata() == b.metadata(),
            _ => true,
        })
    }
}

/// A claimed note: its identity `P ‖ Q`, its amount (msat) and its blinding
/// `s`, which together open its commitment `C = v·Xv + m·Xm + s·G`. What
/// makes the amount the note's is the kind of item: a settled note's
/// issuance, a pending or funded note's output `C` in the spend or Base
/// that names it.
///
/// Actual claim positions, including fallbacks, remain the mask bit positions.
#[derive(Clone)]
pub enum Item {
    Settled {
        message: Message,
        amount: Msat,
        blinding: ScalarBytes,
    },
    /// Output `index` of `branch` of the source `source`.
    Pending {
        message: Message,
        amount: Msat,
        blinding: ScalarBytes,
        source: ProposalId,
        branch: Branch,
        index: u32,
        preimage: Option<[u8; 32]>,
    },
    /// A note the holder funded the contract with herself: it opens output
    /// `index` of the outputs the Base commits to. Never a settled note,
    /// though worth its face: only its spend or a second claim of it voids
    /// it.
    Funded {
        message: Message,
        amount: Msat,
        blinding: ScalarBytes,
        index: u32,
    },
}
impl std::fmt::Debug for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClaimItem(..)")
    }
}
impl Item {
    pub fn message(&self) -> &Message {
        match self {
            Self::Settled { message, .. }
            | Self::Pending { message, .. }
            | Self::Funded { message, .. } => message,
        }
    }
    pub fn amount(&self) -> Msat {
        match self {
            Self::Settled { amount, .. }
            | Self::Pending { amount, .. }
            | Self::Funded { amount, .. } => *amount,
        }
    }
    pub fn blinding(&self) -> &ScalarBytes {
        match self {
            Self::Settled { blinding, .. }
            | Self::Pending { blinding, .. }
            | Self::Funded { blinding, .. } => blinding,
        }
    }
    /// The note's opening `(v, P, Q, s)`.
    pub fn opening(&self) -> Result<Opening, Error> {
        Ok(Opening {
            v: self.amount().msat(),
            owner: *self.message().owner(),
            hold: *self.message().hold(),
            s: self.blinding().to_scalar()?,
        })
    }
    /// The bytes after the kind's tag that every kind has:
    /// `P ‖ Q ‖ v ‖ s`.
    pub(crate) fn put_opening(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.message().to_bytes());
        bytes.extend(self.amount().msat().to_be_bytes());
        bytes.extend(self.blinding().0);
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.push(match self {
            Self::Settled { .. } => 0,
            Self::Pending { .. } => 1,
            Self::Funded { .. } => 2,
        });
        self.put_opening(bytes);
        match self {
            Self::Settled { .. } => {}
            Self::Pending {
                source,
                branch,
                index,
                preimage,
                ..
            } => {
                bytes.extend(source.as_bytes());
                bytes.push(branch.tag());
                bytes.extend(index.to_be_bytes());
                bytes.push(u8::from(preimage.is_some()));
                if let Some(z) = preimage {
                    bytes.extend(z);
                }
            }
            Self::Funded { index, .. } => {
                bytes.extend(index.to_be_bytes());
            }
        }
    }
}

/// Metadata only: a reference earns no activation immunity until its exact
/// inclusion/header witness is positively verified against certified terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivationRecord {
    pub source: ProposalId,
    pub reference: ActivationRef,
}

/// What a claim advertises of a transaction lock's transaction `X`: the
/// block and id of `X` itself (`Included`), which owes the Pay early, or of
/// a transaction `Y` spending an input of it (`Conflicted`), which owes the
/// Refund. Metadata only, like an [`ActivationRecord`]: it earns nothing
/// until its witness verifies on the chain the statement reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxFact {
    Included(TxReference),
    Conflicted(TxReference),
}

impl TxFact {
    /// The branch this fact is advertised for.
    pub fn branch(&self) -> Branch {
        match self {
            Self::Included(_) => Branch::Pay,
            Self::Conflicted(_) => Branch::Refund,
        }
    }

    /// `kind ‖ reference`, the kind 0 for `Included`, 1 for `Conflicted`.
    pub(crate) fn encode(&self, bytes: &mut Vec<u8>) {
        let (kind, reference) = match self {
            Self::Included(reference) => (0, reference),
            Self::Conflicted(reference) => (1, reference),
        };
        bytes.push(kind);
        bytes.extend(reference.to_bytes());
    }
}

/// A [`TxFact`] of the transaction lock `source`: at most one a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxRecord {
    pub source: ProposalId,
    pub fact: TxFact,
}

#[derive(Clone)]
pub struct Parts {
    pub items: Vec<Item>,
    pub sources: Vec<Source>,
    pub activations: Vec<ActivationRecord>,
    pub authorizations: Vec<Message>,
}

/// Exact counted public identity. Certificate signatures are verified but never
/// hashed into E; Q signatures and proof witnesses are separate as well.
#[derive(Clone)]
pub struct UnsignedClaim {
    context: Context,
    keyset: [u8; 32],
    amount: u32,
    parts: Parts,
    tx: Vec<TxRecord>,
    hold_root: [u8; 32],
    digest: [u8; 32],
}
impl std::fmt::Debug for UnsignedClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnsignedClaim(..)")
    }
}
impl UnsignedClaim {
    /// A claim that advertises nothing of its transaction locks, if any.
    pub fn new(
        context: Context,
        keyset: &Keyset,
        amount: u32,
        parts: Parts,
        authorization_limit: usize,
    ) -> Result<Self, Error> {
        Self::with_tx(context, keyset, amount, parts, vec![], authorization_limit)
    }

    /// A claim that advertises `tx` of its transaction locks: in source-id
    /// order, a [`TxFact::Included`] of a source whose items are Pay and a
    /// [`TxFact::Conflicted`] of one whose items are Refund. A claim of a
    /// transaction lock signs them in its digest, under tags a claim of none
    /// does not have, so that none is stripped or swapped.
    pub fn with_tx(
        context: Context,
        keyset: &Keyset,
        amount: u32,
        mut parts: Parts,
        tx: Vec<TxRecord>,
        authorization_limit: usize,
    ) -> Result<Self, Error> {
        if amount == 0
            || amount > context.cap
            || parts.items.is_empty()
            || parts.items.len() > MAX_ITEMS
        {
            return Err(bad("claim amount or item count"));
        }
        let mut sources: BTreeMap<ProposalId, Source> = BTreeMap::new();
        for source in parts.sources {
            source.reference_bytes()?;
            if let Source::Admitted(cert) = &source {
                cert.verify(keyset)?;
            }
            if let Some(previous) = sources.get(&source.id()) {
                if !previous.same_unsigned(&source)? {
                    return Err(bad("conflicting claim source metadata"));
                }
            } else {
                sources.insert(source.id(), source);
            }
        }
        let mut identifiers = BTreeSet::new();
        let mut settled = BTreeSet::new();
        for item in &parts.items {
            if item.amount().msat() >> RANGE_BITS != 0 {
                return Err(bad("claim item amount out of range"));
            }
            item.blinding().to_scalar()?;
            let identity = item.message();
            if !identifiers.insert(identity.clone()) {
                return Err(bad("duplicate claim item"));
            }
            if matches!(item, Item::Settled { .. }) {
                settled.insert(identity.clone());
            }
        }
        let mut required = identifiers.clone();
        let mut branches = BTreeMap::new();
        let mut positions = BTreeSet::new();
        let mut funded = BTreeSet::new();
        let mut value = 0u128;
        for item in &parts.items {
            let fallback = match item {
                Item::Settled { .. } => false,
                Item::Funded { index, .. } => {
                    if !funded.insert(*index) {
                        return Err(bad("duplicate claimed funded output"));
                    }
                    false
                }
                Item::Pending {
                    source,
                    branch,
                    index,
                    preimage,
                    ..
                } => {
                    let metadata = sources
                        .get(source)
                        .ok_or_else(|| bad("missing claim source metadata"))?;
                    if branches
                        .insert(*source, *branch)
                        .is_some_and(|old| old != *branch)
                    {
                        return Err(bad("opposite claim branches for one source"));
                    }
                    if !positions.insert((*source, *branch, *index)) {
                        return Err(bad("duplicate claimed source output"));
                    }
                    match (metadata.terms(), branch, preimage) {
                        _ if metadata.signature_terms().is_some() => {
                            if preimage.is_some() {
                                return Err(bad("a preimage of a signature lock"));
                            }
                        }
                        _ if metadata.tx_terms().is_some() => {
                            if preimage.is_some() {
                                return Err(bad("a preimage of a transaction lock"));
                            }
                        }
                        _ if metadata.point_terms().is_some() => {
                            match (branch, preimage, metadata.point_terms()) {
                                (Branch::Pay, Some(z), Some(terms)) if terms.pays(z) => {}
                                (Branch::Refund, None, _) => {}
                                _ => return Err(bad("claim branch/preimage metadata")),
                            }
                        }
                        (None, Branch::Pay, None) => {
                            if metadata.inputs().iter().any(|y| !settled.contains(y)) {
                                return Err(bad(
                                    "fallback source input missing from settled items",
                                ));
                            }
                        }
                        (Some(terms), Branch::Pay, Some(z)) if terms.pays(z) => {}
                        (Some(_), Branch::Refund, None) => {}
                        _ => return Err(bad("claim branch/preimage metadata")),
                    }
                    if matches!(metadata, Source::OwnInputs { .. }) {
                        required.extend(metadata.inputs().iter().cloned());
                    }
                    matches!(metadata, Source::Plain { .. })
                }
            };
            if !fallback {
                value += u128::from(item.amount().msat());
            }
        }
        // The amount is in whole satoshis, the notes' value in
        // millisatoshis: at most the whole satoshis of it.
        if u128::from(amount) > value / u128::from(MSAT_PER_SAT) {
            return Err(bad("claim amount exceeds nonfallback face value"));
        }
        if branches.len() != sources.len() {
            return Err(bad("unreferenced claim source"));
        }
        // Timed outputs are not additive
        // with their source inputs or a second lock of those same inputs.
        // Plain fallbacks deliberately use the opposite linking rule above.
        let mut timed_inputs = BTreeSet::new();
        for source in sources
            .values()
            .filter(|source| !matches!(source, Source::Plain { .. }))
        {
            for input in source.inputs() {
                if identifiers.contains(input) || !timed_inputs.insert(input.clone()) {
                    return Err(bad("overlapping timed claim value"));
                }
            }
        }
        let mut activation_bytes = count(parts.activations.len())?.to_vec();
        let mut previous = None;
        for activation in &parts.activations {
            if previous.is_some_and(|id| id >= activation.source)
                || !matches!(sources.get(&activation.source), Some(source @ Source::Admitted(_)) if source.timed_horizon().is_some())
                || branches.get(&activation.source) != Some(&Branch::Pay)
            {
                return Err(bad("noncanonical or ineligible activation reference"));
            }
            previous = Some(activation.source);
            activation_bytes.extend(activation.source.as_bytes());
            activation_bytes.extend(activation.reference.to_bytes());
        }
        let mut tx_bytes = count(tx.len())?.to_vec();
        let mut previous = None;
        for record in &tx {
            let own = sources.get(&record.source);
            if previous.is_some_and(|id| id >= record.source)
                || !own.is_some_and(|source| source.tx_terms().is_some())
                || branches.get(&record.source) != Some(&record.fact.branch())
            {
                return Err(bad("noncanonical or ineligible transaction lock record"));
            }
            previous = Some(record.source);
            tx_bytes.extend(record.source.as_bytes());
            record.fact.encode(&mut tx_bytes);
        }
        let hold_root = hold::authorization_root(&parts.authorizations, authorization_limit)?;
        let held: BTreeSet<_> = parts.authorizations.iter().cloned().collect();
        if held != required {
            return Err(bad("claim Q-authorization set mismatch"));
        }
        let mut item_bytes = count(parts.items.len())?.to_vec();
        for item in &parts.items {
            item.encode(&mut item_bytes);
        }
        let mut source_bytes = count(sources.len())?.to_vec();
        let mut certificates = Vec::new();
        for source in sources.values() {
            source_bytes.extend(source.reference_bytes()?);
            if let Source::Admitted(cert) = source {
                certificates.push(cert.clone());
            }
        }
        let items_root = tagged_hash("licash/claim-items/v3", &[&item_bytes]);
        let references_root = tagged_hash("licash/claim-source-references/v2", &[&source_bytes]);
        let metadata_root = source::metadata_root(keyset, &certificates)?;
        let activations_root = tagged_hash("licash/claim-activations/v2", &[&activation_bytes]);
        let amount_bytes = amount.to_be_bytes();
        let mut components: Vec<&[u8]> = vec![
            &context.base,
            &context.deposit,
            keyset.id(),
            &amount_bytes,
            &items_root,
            &references_root,
            &metadata_root,
            &activations_root,
        ];
        let tx_root = tagged_hash("licash/claim-tx-records/v1", &[&tx_bytes]);
        let body_tag = match sources.values().any(|source| source.tx_terms().is_some()) {
            true => {
                components.push(&tx_root);
                "licash/claim-body/v4"
            }
            false => "licash/claim-body/v3",
        };
        let body_root = tagged_hash(body_tag, &components);
        let digest = tagged_hash("licash/claim/v4", &[&body_root, &hold_root]);
        parts.sources = sources.into_values().collect();
        Ok(Self {
            context,
            keyset: *keyset.id(),
            amount,
            parts,
            tx,
            hold_root,
            digest,
        })
    }
    pub fn context(&self) -> &Context {
        &self.context
    }
    pub fn keyset_id(&self) -> &[u8; 32] {
        &self.keyset
    }
    pub fn amount(&self) -> u32 {
        self.amount
    }
    pub fn parts(&self) -> &Parts {
        &self.parts
    }
    /// What it advertises of its transaction locks, in source-id order.
    pub fn tx_records(&self) -> &[TxRecord] {
        &self.tx
    }
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
    pub fn hold_root(&self) -> &[u8; 32] {
        &self.hold_root
    }
    pub fn hold_context(&self) -> hold::Context {
        hold::Context {
            base: self.context.base,
            deposit: self.context.deposit,
            amount: self.amount,
            claim_digest: self.digest,
        }
    }
}
