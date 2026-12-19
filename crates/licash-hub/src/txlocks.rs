//! Locks of the terms of a Bitcoin transaction `X`: the hub's scan decides
//! them, with no preimage.
//!
//! A lock pays once `X` is in a block strictly between its `start` and its
//! `expiry`, buried at its depth, and refunds once a transaction other than
//! `X` that spends one of `X`'s inputs is, likewise; with neither by its
//! expiry and depth, it pays ([`licash::recovery::tx_lock_owes`], which the
//! statement of a claim reads as well, so the hub and a holder's claim can
//! not disagree). The hub watches from its admission: `start` is at or past
//! the block it had scanned then, so that no block before it holds an
//! unwatched conflict. What it saw is a sighting of the best chain: deleted
//! when a rewind takes its block, and decided on only at depth.

use std::collections::HashMap;

use bitcoin::{consensus::serialize, hashes::Hash, Block};
use licash::{
    authorization::{Authorization, SignedProposal},
    chain::{Conflict, Inclusion, Transaction, TxInclusion, TxReference},
    claim::{Branch, TxFact},
    recovery::{tx_lock_owes, Evidence},
    source::Certificate,
    spend::{Proposal, ProposalId, SpendWitness, TxTerms},
    value::Issued,
};
use rusqlite::{params, Connection, OptionalExtension, Savepoint};

use crate::citable::Citable;
use crate::locks::{
    checkpoint_of, is_hash_lock, is_voided, issue, issue_all, issued_branch, tip, Settled,
};
use crate::{count_fee, notify, now, retire, sql, Error, Hub, Notice, Refusal};

/// What the hub issued of a transaction lock, or would: the branch its scan
/// decided and that branch's issuances.
#[derive(Clone, Debug)]
pub struct Decision {
    pub branch: Settled,
    pub issued: Vec<Issued>,
}

/// A transaction lock as the hub holds it.
#[derive(Clone, Debug)]
pub struct TxLock {
    pub proposal: Proposal,
    pub certificate: Certificate,
    pub terms: TxTerms,
    pub settled: Option<Settled>,
    /// The branch its scan decided now, if it did: what [`Hub::decide`]
    /// would issue, or issued.
    pub decision: Option<Settled>,
}

struct Row {
    lock: TxLock,
    keyset: [u8; 32],
    id: ProposalId,
}

fn settled_branch(branch: Branch) -> Settled {
    match branch {
        Branch::Pay => Settled::Pay,
        Branch::Refund => Settled::Refund,
    }
}

impl Hub {
    /// The certificate of the lock `signed`, of a transaction's terms,
    /// admitted as [`Hub::lock`] admits a hash lock, once every contract of
    /// the hub reads such locks ([`crate::Reads`]). `transaction` is the
    /// terms' transaction without witnesses, which the hub watches for: it
    /// must hash to the terms' txid, be no larger than the contracts read,
    /// and not be a coinbase. The terms' `start` must not be below the
    /// block the hub has scanned.
    pub fn lock_tx(
        &self,
        signed: &SignedProposal,
        witness: &SpendWitness,
        transaction: &[u8],
    ) -> Result<Certificate, Error> {
        let proposal = signed.proposal();
        let (keys, keyset) = self.keys(proposal.keyset_id())?;
        let timed = proposal.lock().ok_or(Refusal::NotALock)?;
        let terms = timed
            .terms()
            .tx()
            .ok_or(Refusal::TxTransaction("a hash lock names no transaction"))?;
        if !matches!(signed.authorization(), Authorization::Plain) {
            return Err(Refusal::NotALock.into());
        }
        let id = proposal.id();
        if let Some(row) = self.store.read(|c| self.tx_row(c, &id))? {
            return Ok(row.lock.certificate);
        }
        if self.store.read(|c| is_voided(c, &id))? {
            return Err(Refusal::Settled.into());
        }
        let max_bytes = self.reads().tx_lock_bytes.ok_or(Refusal::TxLockClosed)?;
        let inputs = watched(terms, transaction, max_bytes)?;
        self.check_cost(proposal, timed)?;
        witness.verify(keys.value(), proposal)?;
        let citable = Citable::check(keyset, signed, None)?;
        let amount = self.pays_hub(proposal)?;
        let certificate = Certificate::attest(keys, signed)?;
        let mut spent_by = None;
        let locked = self.store.write(|tx| {
            if let Some(row) = self.tx_row(tx, &id)? {
                return Ok((row.lock.certificate, false));
            }
            if is_voided(tx, &id)? {
                return Err(Refusal::Settled.into());
            }
            let decide_by = self.admit_window(
                tx,
                terms.checkpoint(),
                terms.profile(),
                (terms.expiry(), terms.depth()),
                (self.policy.timing.tx_min_depth, Some(terms.start())),
            )?;
            tx.execute(
                "INSERT INTO proposals (id, keyset, created_at) VALUES (?1, ?2, ?3)",
                params![id.as_bytes(), proposal.keyset_id(), now()],
            )?;
            self.reserve(tx, proposal, timed)?;
            tx.execute(
                "INSERT INTO tx_locks (id, txid, checkpoint, start_height, expiry_height, depth,
                                       decide_by_height, max_bytes, transaction_bytes, proposal,
                                       signed, certificate, amount)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    id.as_bytes(),
                    terms.txid(),
                    terms.checkpoint(),
                    terms.start(),
                    terms.expiry(),
                    terms.depth(),
                    decide_by,
                    sql(max_bytes as u64)?,
                    transaction,
                    proposal.commitment_bytes(),
                    signed.to_bytes(),
                    certificate.to_bytes(),
                    amount.map(|a| sql(a.msat())).transpose()?,
                ],
            )?;
            for (txid, vout) in &inputs {
                tx.execute(
                    "INSERT INTO tx_lock_inputs (lock, prev_txid, prev_vout) VALUES (?1, ?2, ?3)
                     ON CONFLICT DO NOTHING",
                    params![id.as_bytes(), txid, vout],
                )?;
            }
            if let Some(by) = retire(tx, &id, &citable)? {
                spent_by = Some(by);
                return Err(Refusal::Spent.into());
            }
            notify(
                tx,
                &Notice::Locked {
                    proposal: hex::encode(id.as_bytes()),
                    amount,
                    fee: proposal.fee(),
                    expiry: terms.expiry(),
                    own: false,
                },
            )?;
            Ok((certificate, true))
        });
        if let Some(by) = spent_by {
            let (proposal, spent_by) = (hex::encode(id.as_bytes()), hex::encode(by));
            tracing::warn!(%proposal, %spent_by, "double spend refused");
        }
        let (certificate, new) = locked?;
        if new {
            let expiry = terms.expiry();
            tracing::info!(proposal = %hex::encode(id.as_bytes()), expiry, "locked on a transaction");
        }
        Ok(certificate)
    }

    /// Transaction lock `id` as the hub holds it, with the branch its scan
    /// decided: none if it is no transaction lock.
    pub fn tx_locked(&self, id: &ProposalId) -> Result<Option<TxLock>, Error> {
        self.store.read(|c| {
            let Some(row) = self.tx_row(c, id)? else {
                return Ok(None);
            };
            let mut lock = row.lock;
            lock.decision = lock
                .settled
                .or(owed(c, id, &lock.terms)?.map(settled_branch));
            Ok(Some(lock))
        })
    }

    /// The issuances of the branch the scan decided of transaction lock
    /// `id`: its pay branch if its transaction is buried in its window, or
    /// neither it nor a conflict of it is by its expiry and depth; its refund
    /// branch if a conflict is. Asked before it is decided, it is refused as
    /// unexpired; asked again once decided, it gives the same.
    pub fn decide(&self, id: &ProposalId) -> Result<Decision, Error> {
        let Row { lock, keyset, .. } = match self.store.read(|c| self.tx_row(c, id))? {
            Some(row) => row,
            None => {
                return Err(match self.store.read(|c| is_hash_lock(c, id))? {
                    true => Refusal::TxLock,
                    false => Refusal::UnknownLock,
                }
                .into())
            }
        };
        if let Some(branch) = lock.settled {
            let issued = self
                .store
                .read(|c| issued_branch(c, id, to_branch(branch)))?;
            return Ok(Decision { branch, issued });
        }
        let owes = self
            .store
            .read(|c| owed(c, id, &lock.terms))?
            .ok_or(Refusal::Unexpired)?;
        let (keys, _) = self.keys(&keyset)?;
        let timed = lock.proposal.lock().expect("a lock");
        let outputs = match owes {
            Branch::Pay => lock.proposal.outputs(),
            Branch::Refund => timed.refund(),
        };
        let issuances = issue_all(keys, id, owes, outputs)?;
        let fee = match owes {
            Branch::Pay => lock.proposal.fee(),
            Branch::Refund => timed.fee(),
        };
        let issued_now = self.store.write(|tx| {
            if let Some(branch) = settled_of(tx, id)? {
                return match branch == settled_branch(owes) {
                    true => Ok(false),
                    false => Err(Refusal::Settled.into()),
                };
            }
            // The write is the authority: the scan may have moved since.
            if owed(tx, id, &lock.terms)? != Some(owes) {
                return Err(Refusal::Unexpired.into());
            }
            issue(tx, id, outputs, &issuances)?;
            tx.execute(
                "UPDATE tx_locks SET settled = ?2, settled_at = ?3 WHERE id = ?1",
                params![
                    id.as_bytes(),
                    match owes {
                        Branch::Pay => "pay",
                        Branch::Refund => "refund",
                    },
                    now()
                ],
            )?;
            count_fee(tx, id, owes, fee)?;
            let amount = tx
                .query_row(
                    "SELECT amount FROM tx_locks WHERE id = ?1",
                    [id.as_bytes()],
                    |r| r.get::<_, Option<i64>>(0),
                )?
                .map(|m| licash::amount::Msat::from_msat(m as u64));
            notify(
                tx,
                &Notice::Settled {
                    proposal: hex::encode(id.as_bytes()),
                    amount,
                    fee,
                    branch: settled_branch(owes),
                },
            )?;
            Ok(true)
        })?;
        if issued_now {
            tracing::info!(proposal = %hex::encode(id.as_bytes()), ?owes, "transaction lock decided");
        }
        let issued = self.store.read(|c| issued_branch(c, id, owes))?;
        Ok(Decision {
            branch: settled_branch(owes),
            issued,
        })
    }

    fn tx_row(&self, c: &Connection, id: &ProposalId) -> Result<Option<Row>, Error> {
        type Raw = (
            [u8; 32],
            Vec<u8>,
            Vec<u8>,
            [u8; 32],
            u32,
            u32,
            u32,
            Option<String>,
        );
        let raw: Option<Raw> = c
            .query_row(
                "SELECT p.keyset, l.proposal, l.certificate, l.txid, l.start_height,
                        l.expiry_height, l.depth, l.settled
                 FROM tx_locks l JOIN proposals p ON p.id = l.id
                 WHERE l.id = ?1",
                [id.as_bytes()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((keyset, proposal, certificate, txid, start, expiry, depth, settled)) = raw else {
            return Ok(None);
        };
        let proposal = Proposal::from_commitment_bytes(&proposal)?;
        let terms = proposal
            .lock()
            .and_then(|lock| lock.terms().tx())
            .filter(|t| {
                t.txid() == &txid && (t.start(), t.expiry(), t.depth()) == (start, expiry, depth)
            })
            .ok_or(Error::Halted)?
            .clone();
        let settled = match settled.as_deref() {
            Some("pay") => Some(Settled::Pay),
            Some("refund") => Some(Settled::Refund),
            Some(_) => return Err(Error::Halted),
            None => None,
        };
        Ok(Some(Row {
            lock: TxLock {
                certificate: Certificate::from_bytes(self.keyset_of(&keyset)?, &certificate)?,
                proposal,
                terms,
                settled,
                decision: None,
            },
            keyset,
            id: *id,
        }))
    }
}

fn to_branch(settled: Settled) -> Branch {
    match settled {
        Settled::Pay => Branch::Pay,
        Settled::Refund => Branch::Refund,
    }
}

fn settled_of(c: &Connection, id: &ProposalId) -> Result<Option<Settled>, Error> {
    let settled: Option<String> = c.query_row(
        "SELECT settled FROM tx_locks WHERE id = ?1",
        [id.as_bytes()],
        |r| r.get(0),
    )?;
    Ok(match settled.as_deref() {
        Some("pay") => Some(Settled::Pay),
        Some("refund") => Some(Settled::Refund),
        _ => None,
    })
}

/// Whether `id` is a transaction lock of the hub's.
pub(crate) fn is_tx_lock(c: &Connection, id: &ProposalId) -> Result<bool, Error> {
    Ok(c.query_row(
        "SELECT 1 FROM tx_locks WHERE id = ?1",
        [id.as_bytes()],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

/// The outpoints `transaction` spends, if it is the transaction `terms`
/// name and the hub can watch for it: no more than `max_bytes`, in the
/// canonical form without witnesses, not a coinbase, with an input, and not
/// of the 64 bytes a merkle proof cannot tell from a node.
fn watched(
    terms: &TxTerms,
    transaction: &[u8],
    max_bytes: usize,
) -> Result<Vec<([u8; 32], u32)>, Error> {
    if transaction.len() > max_bytes {
        return Err(Refusal::TxTransaction("larger than the contracts read").into());
    }
    if transaction.len() == 64 {
        return Err(Refusal::TxTransaction("64 bytes, which no merkle proof can show").into());
    }
    let parsed = Transaction::parse(transaction, max_bytes).map_err(|_| {
        Refusal::TxTransaction("not a transaction in its canonical form without witnesses")
    })?;
    if parsed.txid() != *terms.txid() {
        return Err(Refusal::TxTransaction("not the transaction of the terms' txid").into());
    }
    if parsed.is_coinbase() {
        return Err(Refusal::TxTransaction("a coinbase").into());
    }
    if parsed.inputs().is_empty() {
        return Err(Refusal::TxTransaction("a transaction with no input").into());
    }
    Ok(parsed
        .inputs()
        .iter()
        .map(|i| (i.previous.txid, i.previous.index))
        .collect())
}

/// The branch the scan shows transaction lock `id` of `terms` owes, if it is decided: its fact at depth on the best chain
/// ([`sighting`]) and the height the scan judged ([`tx_lock_owes`]). None
/// before; a lock with both facts, which no one chain holds, is not decided.
fn owed(c: &Connection, id: &ProposalId, terms: &TxTerms) -> Result<Option<Branch>, Error> {
    let Some((top, _)) = tip(c)? else {
        return Ok(None);
    };
    let included = sighting(c, id, terms, top, "included")?;
    let conflict = sighting(c, id, terms, top, "conflict")?;
    let fact = match (included, conflict) {
        (Some(_), Some(_)) => {
            tracing::error!(proposal = %hex::encode(id.as_bytes()), "a transaction and its conflict both buried");
            return Ok(None);
        }
        (Some(reference), None) => Some(TxFact::Included(reference)),
        (None, Some(reference)) => Some(TxFact::Conflicted(reference)),
        (None, None) => None,
    };
    // Every block after `start` was scanned: else none is judged by default.
    let scanned: u32 = c.query_row(
        "SELECT count(*) FROM blocks WHERE height > ?1 AND height <= ?2",
        params![terms.start(), top],
        |r| r.get(0),
    )?;
    let judged = if top > terms.start() && scanned != top - terms.start() {
        0
    } else {
        top
    };
    Ok(tx_lock_owes(terms, fact.as_ref(), judged))
}

/// The first sighting of `kind` of lock `id` in the window of `terms` that
/// is buried at its depth in the chain scanned to `top`.
fn sighting(
    c: &Connection,
    id: &ProposalId,
    terms: &TxTerms,
    top: u32,
    kind: &str,
) -> Result<Option<TxReference>, Error> {
    Ok(c.query_row(
        "SELECT height, block, txid FROM tx_sightings
         WHERE lock = ?1 AND kind = ?2 AND height > ?3 AND height < ?4
           AND ?5 - height + 1 >= ?6
         ORDER BY height, block LIMIT 1",
        params![
            id.as_bytes(),
            kind,
            terms.start(),
            terms.expiry(),
            top,
            terms.depth()
        ],
        |r| {
            Ok(TxReference {
                height: r.get(0)?,
                block_hash: r.get(1)?,
                txid: r.get(2)?,
            })
        },
    )
    .optional()?)
}

struct Watched {
    id: [u8; 32],
    txid: [u8; 32],
    transaction: Vec<u8>,
    max_bytes: usize,
}

/// Record what block `block`, scanned at `height` and extending the best
/// chain, holds of the transaction locks whose window it is in: their
/// transaction, and a transaction other than it that spends one of its
/// inputs, if the hub can cite it ([`Conflict`]).
pub(crate) fn observe(
    tx: &Savepoint<'_>,
    height: u32,
    hash: &[u8; 32],
    block: &Block,
) -> Result<(), Error> {
    let live: Vec<Watched> = tx
        .prepare(
            "SELECT id, txid, transaction_bytes, max_bytes FROM tx_locks
             WHERE start_height < ?1 AND expiry_height > ?1",
        )?
        .query_map([height], |r| {
            Ok(Watched {
                id: r.get(0)?,
                txid: r.get(1)?,
                transaction: r.get(2)?,
                max_bytes: r.get::<_, i64>(3)? as usize,
            })
        })?
        .collect::<Result<_, _>>()?;
    if live.is_empty() {
        return Ok(());
    }
    let mut spenders: HashMap<([u8; 32], u32), Vec<usize>> = HashMap::new();
    let mut inputs =
        tx.prepare("SELECT prev_txid, prev_vout FROM tx_lock_inputs WHERE lock = ?1")?;
    for (at, lock) in live.iter().enumerate() {
        let rows = inputs.query_map([lock.id], |r| Ok((r.get(0)?, r.get::<_, u32>(1)?)))?;
        for row in rows {
            spenders.entry(row?).or_default().push(at);
        }
    }
    let mut bytes = None;
    for (index, candidate) in block.txdata.iter().enumerate().skip(1) {
        let txid = candidate.compute_txid().to_byte_array();
        let mut hits: Vec<(usize, &str)> = Vec::new();
        for (at, lock) in live.iter().enumerate() {
            if lock.txid == txid {
                hits.push((at, "included"));
            }
        }
        for input in &candidate.input {
            let outpoint = (
                input.previous_output.txid.to_byte_array(),
                input.previous_output.vout,
            );
            for &at in spenders.get(&outpoint).into_iter().flatten() {
                if live[at].txid != txid && !hits.contains(&(at, "conflict")) {
                    hits.push((at, "conflict"));
                }
            }
        }
        if hits.is_empty() {
            continue;
        }
        let block_bytes = bytes.get_or_insert_with(|| serialize(block));
        let Ok(inclusion) = Inclusion::capture(block_bytes, index, block_bytes.len()) else {
            tracing::warn!(
                height,
                "a block of a transaction lock's window not captured"
            );
            continue;
        };
        let reference = TxReference {
            height,
            block_hash: *hash,
            txid,
        };
        for (at, kind) in hits {
            let lock = &live[at];
            let cited = Transaction::parse(&inclusion.transaction, lock.max_bytes).is_ok()
                && inclusion.transaction.len() != 64;
            if !cited {
                tracing::warn!(
                    height,
                    "a transaction lock's sighting too large to cite: ignored"
                );
                continue;
            }
            let evidence = match kind {
                "included" => TxInclusion {
                    reference,
                    inclusion: inclusion.clone(),
                }
                .to_bytes(),
                _ => Conflict {
                    unsigned: lock.transaction.clone(),
                    reference,
                    inclusion: inclusion.clone(),
                }
                .to_bytes(),
            }?;
            tx.execute(
                "INSERT INTO tx_sightings (lock, kind, height, block, txid, evidence)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
                params![lock.id, kind, height, hash, txid, evidence],
            )?;
        }
    }
    Ok(())
}

/// Forget the sightings in blocks from `height` on.
pub(crate) fn rewind(tx: &Savepoint<'_>, height: u32) -> Result<(), Error> {
    tx.execute("DELETE FROM tx_sightings WHERE height >= ?1", [height])?;
    Ok(())
}

impl Hub {
    /// Against the claim's transaction source `id` of `terms`, the conflict
    /// that voids its Pay, if the hub has not paid it and its scan holds one
    /// buried at the lock's depth on the best chain, with the checkpoint the
    /// terms name. Said in `unread` if the hub refunded it and its conflict
    /// is gone from the chain.
    pub(crate) fn against_tx(
        &self,
        c: &Connection,
        id: &ProposalId,
        terms: &TxTerms,
        unread: &mut Vec<String>,
    ) -> Result<Option<Evidence>, Error> {
        let Some(row) = self.tx_row(c, id)? else {
            return Ok(None);
        };
        if row.lock.settled == Some(Settled::Pay) {
            return Ok(None);
        }
        let conflict = match tip(c)? {
            Some((top, _)) => c
                .query_row(
                    "SELECT evidence FROM tx_sightings
                     WHERE lock = ?1 AND kind = 'conflict' AND height > ?2 AND height < ?3
                       AND ?4 - height + 1 >= ?5
                     ORDER BY height, block LIMIT 1",
                    params![
                        id.as_bytes(),
                        terms.start(),
                        terms.expiry(),
                        top,
                        terms.depth()
                    ],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?,
            None => None,
        };
        let anchor = checkpoint_of(c, terms.checkpoint())?;
        match (conflict, anchor) {
            (Some(bytes), Some(anchor)) => Ok(Some(Evidence::Conflict {
                source: row.id,
                conflict: Conflict::from_bytes(&bytes)?,
                anchor: Box::new(anchor),
            })),
            _ => {
                if row.lock.settled == Some(Settled::Refund) {
                    let proposal = hex::encode(id.as_bytes());
                    unread.push(format!(
                        "the conflict of the refunded lock {proposal} is not on the chain the hub scans"
                    ));
                }
                Ok(None)
            }
        }
    }
}
