//! The locks of a transaction's terms, claimed on Bitcoin: what a contract's
//! recovery files of them, and what it shows of each.
//!
//! A lock either wallet holds, as payer or as payee, is claimed on the
//! branch `licash::recovery::tx_lock_owes` says it owes: the Pay with the
//! inclusion of its transaction, or by default once the chain reaches its
//! expiry at depth; the Refund with a conflict of it, never by expiry. The
//! claim's items are the wallet's own outputs of that branch, and the
//! evidence is what the application found on the chain
//! ([`Wallet::record_tx_evidence`]); none is invented here.

use licash::{
    amount::Msat,
    authorization::SignedProposal,
    chain::{Checkpoint, Conflict, TxInclusion},
    claim::{Branch, Item, Source, TxFact, TxRecord},
    crypto::Signature,
    note::Keyset,
    recovery::{tx_lock_owes, SourceWitness, TxProof, TxWitness},
    source::Certificate,
    spend::{Proposal, ProposalId, TxTerms},
};
use rusqlite::params;

use crate::{claims::keyset_in, invalid, Error, LockClaim, Transport, Wallet};

/// What the chain shows of a lock of a transaction's terms: its
/// transaction included in its window, or a conflict of it.
#[derive(Clone)]
pub enum TxEvidence {
    Included(TxInclusion),
    Conflicted(Conflict),
}

impl TxEvidence {
    /// What a claim advertises of it.
    pub fn fact(&self) -> TxFact {
        match self {
            Self::Included(i) => TxFact::Included(i.reference),
            Self::Conflicted(c) => TxFact::Conflicted(c.reference),
        }
    }

    /// The block's height it is in.
    pub fn height(&self) -> u32 {
        match self {
            Self::Included(i) => i.reference.height,
            Self::Conflicted(c) => c.reference.height,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Included(_) => "included",
            Self::Conflicted(_) => "conflicted",
        }
    }

    fn json(&self) -> Result<String, Error> {
        match self {
            Self::Included(i) => serde_json::to_string(i),
            Self::Conflicted(c) => serde_json::to_string(c),
        }
        .map_err(invalid)
    }

    fn read(kind: &str, json: &str) -> Result<Self, Error> {
        Ok(match kind {
            "included" => Self::Included(serde_json::from_str(json).map_err(invalid)?),
            _ => Self::Conflicted(serde_json::from_str(json).map_err(invalid)?),
        })
    }
}

/// What a claim of a lock of a transaction's terms names of it and shows:
/// the checkpoint its terms name, and what the chain shows of it, if
/// anything. `payer` is whether the lock is the wallet's own, not one that
/// pays it.
#[derive(Clone)]
pub struct TxClaim {
    pub anchor: Checkpoint,
    pub evidence: Option<TxEvidence>,
    pub payer: bool,
}

impl TxClaim {
    /// What the claim advertises of `source`: none by default.
    pub fn record(&self, source: ProposalId) -> Option<TxRecord> {
        let fact = self.evidence.as_ref()?.fact();
        Some(TxRecord { source, fact })
    }

    /// What the filing shows of it.
    pub fn witness(&self) -> TxWitness {
        let proof = self.evidence.as_ref().map(|e| match e {
            TxEvidence::Included(i) => TxProof::Included(i.inclusion.clone()),
            TxEvidence::Conflicted(c) => TxProof::Conflicted {
                unsigned: c.unsigned.clone(),
                inclusion: c.inclusion.clone(),
            },
        });
        TxWitness {
            anchor: self.anchor.clone(),
            proof,
        }
    }
}

/// A lock of a transaction's terms the application watches the chain for,
/// of either role, not settled by its hub.
#[derive(Clone)]
pub struct TxWatch {
    pub id: ProposalId,
    /// The URL its hub is reached at.
    pub hub: String,
    pub payer: bool,
    /// The most a claim of it recovers for the wallet: its Pay outputs,
    /// or, of one it made, the larger of its Pay outputs (its change) and
    /// its Refund outputs.
    pub value: Msat,
    pub keyset: [u8; 32],
    pub terms: TxTerms,
    /// The transaction without witnesses.
    pub transaction: Vec<u8>,
    /// The checkpoint its terms name, once known.
    pub anchor: Option<Checkpoint>,
    pub evidence: Option<TxEvidence>,
    /// Whether a recovery claims it.
    pub claimed: bool,
}

enum Body {
    Signed(SignedProposal),
    Certified(Proposal, Vec<Signature>),
}

impl Body {
    fn proposal(&self) -> &Proposal {
        match self {
            Self::Signed(s) => s.proposal(),
            Self::Certified(p, _) => p,
        }
    }
}

/// A lock of a transaction's terms as kept, of either role.
struct TxRow {
    hub: i64,
    payer: bool,
    keyset: [u8; 32],
    body: Body,
    certificate: Vec<u8>,
    anchor: Option<Vec<u8>>,
    transaction: Vec<u8>,
    claimed_by: Option<[u8; 32]>,
    evidence: Option<TxEvidence>,
}

impl TxRow {
    fn id(&self) -> ProposalId {
        self.body.proposal().id()
    }

    fn terms(&self) -> Result<&TxTerms, Error> {
        (self.body.proposal().lock())
            .and_then(|lock| lock.terms().tx())
            .ok_or_else(|| Error::Invalid("a lock of no transaction's terms".into()))
    }
}

/// The locks of a transaction's terms the wallet holds, unsettled: those
/// that pay it, then those it made, certified.
fn rows(c: &rusqlite::Connection) -> Result<Vec<TxRow>, Error> {
    let evidence = |kind: Option<String>, json: Option<String>| match kind.zip(json) {
        Some((kind, json)) => TxEvidence::read(&kind, &json).map(Some),
        None => Ok(None),
    };
    let mut rows = Vec::new();
    let mut stmt = c.prepare(
        "SELECT o.hub, o.keyset, o.proposal, o.certificate, o.signatures, o.anchor, o.tx_bytes,
            o.claimed_by, e.kind, e.evidence
         FROM owed_tx_locks o LEFT JOIN tx_evidence e ON e.id = o.id
         WHERE o.settled IS NULL ORDER BY o.id",
    )?;
    let owed = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, [u8; 32]>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, Vec<u8>>(4)?,
                r.get::<_, Option<Vec<u8>>>(5)?,
                r.get::<_, Vec<u8>>(6)?,
                r.get::<_, Option<[u8; 32]>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (hub, keyset, proposal, certificate, signatures, anchor, transaction, claimed_by, k, e) in
        owed
    {
        let (signatures, rest) = signatures.as_chunks::<64>();
        if !rest.is_empty() {
            return Err(Error::Invalid(
                "an owed lock's signatures are cut short".into(),
            ));
        }
        rows.push(TxRow {
            hub,
            payer: false,
            keyset,
            body: Body::Certified(
                Proposal::from_commitment_bytes(&proposal)?,
                signatures.iter().map(|s| Signature(*s)).collect(),
            ),
            certificate,
            anchor,
            transaction,
            claimed_by,
            evidence: evidence(k, e)?,
        });
    }
    let mut stmt = c.prepare(
        "SELECT l.hub, l.request, l.certificate, l.tx_anchor, l.tx_bytes, l.claimed_by, e.kind, e.evidence
         FROM locks l LEFT JOIN tx_evidence e ON e.id = l.id
         WHERE l.tx_bytes IS NOT NULL AND l.certificate IS NOT NULL AND l.abandoned IS NULL
            AND l.id NOT IN (SELECT id FROM lock_settlements) ORDER BY l.id",
    )?;
    let made = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?,
                r.get::<_, Vec<u8>>(4)?,
                r.get::<_, Option<[u8; 32]>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (hub, request, certificate, anchor, transaction, claimed_by, k, e) in made {
        let request: licash_api::Lock = serde_json::from_str(&request).map_err(invalid)?;
        let keyset: [u8; 32] = (request.keyset.0.as_slice())
            .try_into()
            .map_err(|_| Error::Invalid("a lock's keyset id".into()))?;
        let keyset_held = keyset_in(c, &keyset)?;
        let lookup = |id: &[u8; 32]| (id == keyset_held.id()).then_some(&keyset_held);
        let (signed, _) = request.decode(lookup).map_err(invalid)?;
        rows.push(TxRow {
            hub,
            payer: true,
            keyset,
            body: Body::Signed(signed),
            certificate,
            anchor,
            transaction,
            claimed_by,
            evidence: evidence(k, e)?,
        });
    }
    Ok(rows)
}

impl<T: Transport> Wallet<T> {
    /// The locks of a transaction's terms of the wallet's, either role,
    /// that their hub did not settle, certified.
    pub fn tx_watches(&self) -> Result<Vec<TxWatch>, Error> {
        self.store.read(|c| {
            rows(c)?
                .into_iter()
                .map(|row| {
                    let hub: String =
                        c.query_row("SELECT url FROM reach WHERE hub = ?1", [row.hub], |r| {
                            r.get(0)
                        })?;
                    let keyset = keyset_in(c, &row.keyset)?;
                    let value = self.tx_value(&keyset, &row)?;
                    Ok(TxWatch {
                        id: row.id(),
                        hub,
                        payer: row.payer,
                        value,
                        keyset: row.keyset,
                        terms: row.terms()?.clone(),
                        transaction: row.transaction.clone(),
                        anchor: (row.anchor.as_deref())
                            .map(Checkpoint::from_bytes)
                            .transpose()?,
                        evidence: row.evidence.clone(),
                        claimed: row.claimed_by.is_some(),
                    })
                })
                .collect()
        })
    }

    /// Record what the chain shows of the lock `id` ([`TxEvidence`]); none
    /// forgets it, as when its block left the chain. Refused once a recovery
    /// claims the lock.
    pub fn record_tx_evidence(
        &self,
        id: &ProposalId,
        evidence: Option<&TxEvidence>,
    ) -> Result<(), Error> {
        let json = evidence.map(TxEvidence::json).transpose()?;
        self.store.write(|t| {
            let known = rows(t)?.iter().any(|r| r.id() == *id);
            let claimed = rows(t)?
                .iter()
                .any(|r| r.id() == *id && r.claimed_by.is_some());
            if !known || claimed {
                return Err(Error::Invalid(format!(
                    "lock {}: no unclaimed transaction lock to record evidence of",
                    hex::encode(id.as_bytes())
                )));
            }
            match (evidence, json) {
                (Some(e), Some(json)) => t.execute(
                    "INSERT INTO tx_evidence (id, kind, evidence, height) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (id) DO UPDATE SET kind = excluded.kind,
                        evidence = excluded.evidence, height = excluded.height",
                    params![id.as_bytes(), e.kind(), json, e.height()],
                )?,
                _ => t.execute("DELETE FROM tx_evidence WHERE id = ?1", [id.as_bytes()])?,
            };
            Ok(())
        })
    }

    /// The claim of the lock `id` under `keyset` as a recovery at `tip`
    /// would file it, without taking it: none if it is not owed yet, or
    /// pays the wallet nothing on the branch it owes.
    pub fn tx_claim(
        &self,
        id: &ProposalId,
        keyset: &[u8; 32],
        tip: u32,
    ) -> Result<Option<LockClaim>, Error> {
        let keyset = self.keyset_of(keyset)?;
        let rows = self.store.read(rows)?;
        match rows.iter().find(|r| r.id() == *id) {
            Some(row) => self.tx_lock_claim(&keyset, row, tip),
            None => Ok(None),
        }
    }

    /// The claims of the locks under `keyset` owed by `tip`, unclaimed, of
    /// those `keep` keeps.
    pub(crate) fn tx_due(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        tip: u32,
        keep: &dyn Fn(&LockClaim) -> bool,
    ) -> Result<Vec<LockClaim>, Error> {
        let mut due = Vec::new();
        for row in rows(c)?
            .iter()
            .filter(|r| r.keyset == *keyset.id() && r.claimed_by.is_none())
        {
            match self.tx_lock_claim(keyset, row, tip) {
                Ok(Some(claim)) if keep(&claim) => due.push(claim),
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    lock = %hex::encode(row.id().as_bytes()), "a transaction lock not claimable: {e}"
                ),
            }
        }
        Ok(due)
    }

    /// The claims the recovery `id` took of locks under `keyset`.
    pub(crate) fn tx_claimed(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        id: &[u8; 32],
    ) -> Result<Vec<LockClaim>, Error> {
        let mut claimed = Vec::new();
        for row in rows(c)?
            .iter()
            .filter(|r| r.keyset == *keyset.id() && r.claimed_by == Some(*id))
        {
            claimed.extend(self.tx_lock_claim(keyset, row, u32::MAX)?);
        }
        Ok(claimed)
    }

    /// The most a claim of `row` recovers: see [`TxWatch::value`].
    fn tx_value(&self, keyset: &Keyset, row: &TxRow) -> Result<Msat, Error> {
        let received = self.received(keyset, row.body.proposal(), None)?;
        let sum = |branch| {
            (received.iter())
                .filter(|r| r.branch == branch)
                .fold(Msat::ZERO, |sum, r| {
                    sum.saturating_add(r.derivation.amount())
                })
        };
        Ok(sum(Branch::Pay).max(sum(Branch::Refund)))
    }

    /// The branch `row` owes at `tip` as a claim of the wallet's own
    /// outputs of it: none if none is owed, or it pays the wallet nothing.
    fn tx_lock_claim(
        &self,
        keyset: &Keyset,
        row: &TxRow,
        tip: u32,
    ) -> Result<Option<LockClaim>, Error> {
        let Some(anchor) = row.anchor.as_deref() else {
            return Ok(None);
        };
        let anchor = Checkpoint::from_bytes(anchor)?;
        let fact = row.evidence.as_ref().map(TxEvidence::fact);
        let Some(branch) = tx_lock_owes(row.terms()?, fact.as_ref(), tip) else {
            return Ok(None);
        };
        let proposal = row.body.proposal();
        let (mut items, mut keys, mut value) = (Vec::new(), Vec::new(), Msat::ZERO);
        let received = self.received(keyset, proposal, None)?;
        for r in received.iter().filter(|r| r.branch == branch) {
            let message = r.derivation.message().clone();
            keys.push((
                message.clone(),
                r.derivation.hold_key(self.owner.hold_root())?,
            ));
            items.push(Item::Pending {
                message,
                amount: r.derivation.amount(),
                source: proposal.id(),
                branch,
                index: r.position,
                blinding: r.derivation.blinding(),
                preimage: None,
            });
            value = value.saturating_add(r.derivation.amount());
        }
        if items.is_empty() {
            return Ok(None);
        }
        let certificate = Certificate::from_bytes(keyset, &row.certificate)?;
        let witness = match &row.body {
            Body::Signed(signed) => SourceWitness::Signed {
                signed: signed.clone(),
                notes: Vec::new(),
            },
            Body::Certified(proposal, signatures) => SourceWitness::Certified {
                proposal: proposal.clone(),
                signatures: signatures.clone(),
            },
        };
        Ok(Some(LockClaim {
            id: proposal.id(),
            branch,
            items,
            source: Source::Admitted(certificate),
            witness,
            keys,
            value,
            activation: None,
            tx: Some(TxClaim {
                anchor,
                evidence: row.evidence.clone(),
                payer: row.payer,
            }),
        }))
    }
}

/// The recovery `id` took the lock `lock`, of the wallet's own if `payer`,
/// else one paying it: false if another already had.
pub(crate) fn take(
    t: &rusqlite::Transaction<'_>,
    id: &[u8; 32],
    lock: &LockClaim,
    payer: bool,
) -> Result<bool, Error> {
    let table = match payer {
        true => "locks",
        false => "owed_tx_locks",
    };
    let taken = t.execute(
        &format!("UPDATE {table} SET claimed_by = ?1 WHERE id = ?2 AND claimed_by IS NULL"),
        params![id, lock.id.as_bytes()],
    )?;
    Ok(taken == 1)
}
