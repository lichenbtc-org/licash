//! Asking a hub what it holds against the wallet's notes, and believing only
//! proof.
//!
//! The hub answers an inquiry (`licash::inquiry`) with its evidence against
//! a note: the owner-signed spend that retired it, or the hold-key signature
//! of another claim of it. The wallet verifies that itself
//! (`licash::recovery::voids_note`, the statement's own test of an item) and
//! drops a note only on a proof: a hub that says "spent" and shows nothing
//! drops nothing. A spend the hub shows that paid the wallet's change
//! returns that change, for the wallet's scan key opens it
//! ([`Wallet::check`]).
//!
//! Only a signer of a note's hold key can ask about it, so nobody learns the
//! state of the notes of another. The signature is of an inquiry alone and
//! is evidence of nothing against the note.

use std::collections::{BTreeMap, BTreeSet};

use licash::{
    amount::Msat,
    inquiry,
    note::{Keyset, Message},
    recovery::{voids_note, Evidence},
    spend::{body_id, ProposalId},
};
use licash_api::{Evidenced, Inquire, Payment};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{held, now, unavailable, Error, Held, Transport, Wallet};

/// How many spends deep [`Wallet::check`] follows a note's change: each
/// round asks about the notes the last returned.
const ROUNDS: usize = 8;

/// The notes held and not given up, each with its hub's URL, by URL. A
/// note taken by a payment or a recovery is not asked about.
const HELD: &str = "SELECT r.url, n.id FROM notes n
    JOIN keysets k ON k.id = n.keyset JOIN reach r ON r.hub = k.hub
    WHERE n.spent_by IS NULL AND n.gone_at IS NULL";

const COMPONENT: &str = "note_spends";
const VERSION: i64 = 1;

/// No foreign keys, indexes or triggers: nothing an earlier build writing
/// the wallet's tables could ever trip over.
const SCHEMA: &str = "
-- What a hub proved spent a note: the id of the proposal whose signature it
-- showed, or empty for a claim of it elsewhere, which names none. A note
-- has a row for each it was shown. A note gone without one proves nothing:
-- an earlier version dropped it, keeping no record.
CREATE TABLE note_spends (
    note BLOB NOT NULL CHECK (length(note) = 64),
    spend BLOB NOT NULL CHECK (length(spend) IN (0, 32)),
    PRIMARY KEY (note, spend)
) STRICT;
";

fn component_version(c: &Connection) -> Result<Option<i64>, Error> {
    licash_store::component_version(c, COMPONENT).map_err(crate::codes::stored)
}

/// Record in `tx` what a hub proved spent each note of `spends`, none for a
/// claim elsewhere: nothing if the file keeps the record as a later version
/// does.
fn record_spends(
    tx: &Transaction<'_>,
    spends: &[([u8; 64], Option<ProposalId>)],
) -> Result<(), Error> {
    match component_version(tx)? {
        Some(VERSION) => {}
        Some(_) => return Ok(()),
        None => {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA)
                .map_err(crate::codes::stored)?;
        }
    }
    for (y, by) in spends {
        let by = by.as_ref().map_or(&[][..], |id| id.as_bytes());
        tx.execute(
            "INSERT INTO note_spends (note, spend) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            params![y, by],
        )?;
    }
    Ok(())
}

/// Whether one proposal other than `lock` is all that took the `gone` ones
/// of its `inputs`, as a hub proved: two that share a lock's inputs, or a
/// claim of one, void the lock whole. Where no record says what took a gone
/// input, only if it is the one gone.
pub(crate) fn taken_by_one(
    c: &Connection,
    lock: &[u8; 32],
    inputs: &[[u8; 64]],
    gone: &[[u8; 64]],
) -> Result<bool, Error> {
    let mut spends = BTreeSet::new();
    let mut recorded = BTreeSet::new();
    if component_version(c)? == Some(VERSION) {
        let mut stmt =
            c.prepare("SELECT spend FROM note_spends WHERE note = ?1 AND spend != ?2")?;
        for y in inputs {
            for spend in stmt.query_map(params![y, lock], |r| r.get::<_, Vec<u8>>(0))? {
                spends.insert(spend?);
                recorded.insert(*y);
            }
        }
    }
    if spends.len() > 1 || spends.iter().any(Vec::is_empty) {
        return Ok(false);
    }
    Ok(gone.len() == 1 || !gone.is_empty() && gone.iter().all(|y| recorded.contains(y)))
}

/// What a hub proved of notes asked about.
#[derive(Default)]
pub(crate) struct Shown {
    /// The notes its evidence proves spent, or claimed elsewhere.
    pub spent: Vec<[u8; 64]>,
    /// The granted spends among that evidence, by id, each of which may
    /// have paid the wallet's change.
    pub payments: Vec<(ProposalId, Payment)>,
    /// The wallet's own locks its hub never certified among that evidence,
    /// each with the notes it spends: its hub made them, whatever it said.
    pub locks: Vec<(ProposalId, Vec<[u8; 64]>)>,
    /// Each note with the proposal its evidence shows spending it: none
    /// of a claim of it elsewhere, which is no proposal at all.
    voided_by: Vec<([u8; 64], Option<ProposalId>)>,
}

impl Shown {
    /// The notes some evidence shows spent by another proposal than `id`,
    /// or claimed elsewhere. A hub that holds the signatures of `id` shows
    /// it spending its own inputs whenever it likes: that frees nothing.
    pub(crate) fn elsewhere(&self, id: &ProposalId) -> Vec<[u8; 64]> {
        let mut gone = Vec::new();
        for (y, by) in &self.voided_by {
            if by.as_ref() != Some(id) && !gone.contains(y) {
                gone.push(*y);
            }
        }
        gone
    }
}

/// What [`Wallet::check`] found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// The value of the notes dropped, shown spent.
    pub dropped: Msat,
    /// The value of the change of those spends the wallet found and took.
    pub recovered: Msat,
}

impl<T: Transport> Wallet<T> {
    /// Ask the hub at `url` about the notes `ys` held, and what it proves.
    pub(crate) async fn shown(&self, url: &str, ys: &[[u8; 64]]) -> Result<Shown, Error> {
        let by_keyset: BTreeMap<[u8; 32], Vec<[u8; 64]>> = self.store.read(|c| {
            let mut stmt = c.prepare("SELECT keyset FROM notes WHERE id = ?1")?;
            let mut by_keyset = BTreeMap::<_, Vec<_>>::new();
            for y in ys {
                if let Some(id) = stmt
                    .query_row([y], |r| r.get::<_, [u8; 32]>(0))
                    .optional()?
                {
                    by_keyset.entry(id).or_default().push(*y);
                }
            }
            Ok(by_keyset)
        })?;
        let mut shown = Shown::default();
        let mut spends = BTreeSet::new();
        for (id, ys) in by_keyset {
            let keyset = self.keyset_of(&id)?;
            for ys in ys.chunks(inquiry::MAX_NOTES) {
                self.inquire(url, &keyset, ys, &mut shown, &mut spends)
                    .await?;
            }
        }
        Ok(shown)
    }

    async fn inquire(
        &self,
        url: &str,
        keyset: &Keyset,
        ys: &[[u8; 64]],
        shown: &mut Shown,
        spends: &mut BTreeSet<[u8; 32]>,
    ) -> Result<(), Error> {
        let at = u64::try_from(now()).unwrap_or(0);
        let notes: Vec<Held> = self
            .store
            .read(|c| ys.iter().map(|y| held(c, keyset, y)).collect())?;
        let signed = notes
            .iter()
            .map(|h| {
                let message = h.note.message();
                let key = self.hold_key_of(h)?;
                Ok((
                    message.clone(),
                    inquiry::sign(keyset.id(), at, message, &key)?,
                ))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let answer: Evidenced = self
            .post(
                url,
                licash_api::INQUIRE,
                &Inquire::new(keyset.id(), at, &signed),
            )
            .await?;
        let evidence = answer
            .decode(keyset, notes.len())
            .map_err(|problem| unavailable(url, problem))?;
        let known = shown.voided_by.len();
        for ((y, held), evidence) in ys.iter().zip(&notes).zip(&evidence) {
            let mut spent = false;
            for e in evidence {
                match voids_note(keyset, held.note.message(), e) {
                    Ok(true) => {
                        spent = true;
                        let by = match e {
                            Evidence::Spend { signed, .. } => Some(signed.proposal().id()),
                            Evidence::Signed { body, .. } => Some(body_id(body)),
                            _ => None,
                        };
                        shown.voided_by.push((*y, by));
                    }
                    Ok(false) => continue,
                    Err(error) => {
                        tracing::warn!(%url, %error, "evidence of a spent note that does not verify");
                        continue;
                    }
                }
                let Evidence::Spend { signed, unlock } = e else {
                    continue;
                };
                let id = signed.proposal().id();
                if !spends.insert(*id.as_bytes()) {
                    continue;
                }
                match unlock {
                    Some(unlock) => {
                        let payment = Payment::new(url, signed, unlock);
                        shown.payments.push((id, payment));
                    }
                    // Perhaps a lock of the wallet's given up on its hub's
                    // word, which it served all the same.
                    None => {
                        if let Some(inputs) = self.revive_lock(&id, signed.proposal().inputs())? {
                            shown.locks.push((id, inputs));
                        }
                    }
                }
            }
            if spent {
                shown.spent.push(*y);
            }
        }
        let spends = &shown.voided_by[known..];
        if !spends.is_empty() {
            self.store.write(|tx| record_spends(tx, spends))?;
        }
        Ok(())
    }

    /// Take the lock `id` on again, if the wallet gave it up uncertified,
    /// its hub having shown its signed request spending `inputs`: the
    /// hub's refusal was a lie. Those of its inputs still free are its own
    /// again, not dropped as spent; a lock its hub certified or settled is
    /// as it was. The points of its inputs if `id` is a lock of the
    /// wallet's, not certified, now under way. It is no given up lock of an
    /// earlier version any more ([`crate::legacy`]): a refusal of it now
    /// keeps its notes reserved.
    fn revive_lock(
        &self,
        id: &ProposalId,
        inputs: &[Message],
    ) -> Result<Option<Vec<[u8; 64]>>, Error> {
        let ys: Vec<[u8; 64]> = inputs.iter().map(Message::to_bytes).collect();
        let (revived, live) = self.store.write(|tx| {
            let revived = tx.execute(
                "UPDATE locks SET abandoned = NULL, legacy = 0
                 WHERE id = ?1 AND abandoned IS NOT NULL AND certificate IS NULL",
                [id.as_bytes()],
            )? == 1;
            if revived {
                reserve_for_lock(tx, id, &ys)?;
            }
            let live: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM locks
                 WHERE id = ?1 AND abandoned IS NULL AND certificate IS NULL)",
                [id.as_bytes()],
                |r| r.get(0),
            )?;
            Ok((revived, live))
        })?;
        if revived {
            let id = hex::encode(id.as_bytes());
            tracing::warn!(%id, "a lock given up on its hub's refusal, shown made, taken on again");
        }
        Ok(live.then_some(ys))
    }

    /// Ask each hub about the notes held and drop those it proves spent:
    /// after restoring an old copy of the wallet file, whose notes a newer
    /// copy may have spent. A spend that paid the wallet's change returns
    /// it, and that change is asked about in turn. A hub learns that one
    /// party holds the notes asked about; no other party can ask.
    pub async fn check(&self) -> Result<Checked, Error> {
        let held = self.store.read(|c| {
            let mut stmt = c.prepare(&format!("{HELD} ORDER BY r.url"))?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        self.check_held(held).await
    }

    /// [`Wallet::check`] of the notes `ys` alone, those of them held: as a
    /// close that its hub refused for notes it says are spent asks.
    pub async fn check_notes(&self, ys: &[[u8; 64]]) -> Result<Checked, Error> {
        let mut held = self.store.read(|c| {
            let mut stmt = c.prepare(&format!("{HELD} AND n.id = ?1"))?;
            let mut held = Vec::new();
            for y in ys {
                let rows = stmt.query_map([y], |r| Ok((r.get(0)?, r.get(1)?)))?;
                for row in rows {
                    held.push(row?);
                }
            }
            Ok(held)
        })?;
        held.sort();
        self.check_held(held).await
    }

    /// Whether the hub at `url` shows none of the notes `ys` spent, the
    /// ones it does dropped, before they are signed into one request. Any
    /// failure to ask is [`Error::Unavailable`], with nothing signed: a hub
    /// that cannot say is not taken to have said nothing.
    pub(crate) async fn all_unspent(&self, url: &str, ys: &[[u8; 64]]) -> Result<bool, Error> {
        match self.check_notes(ys).await {
            Ok(checked) => Ok(checked.dropped.is_zero()),
            Err(Error::Refused { problem, .. }) => Err(unavailable(url, problem)),
            Err(e) => Err(e),
        }
    }

    /// [`Wallet::check`] of `held`, each note with its hub's URL, in URL order.
    async fn check_held(&self, held: Vec<(String, [u8; 64])>) -> Result<Checked, Error> {
        let mut checked = Checked::default();
        for at in held.chunk_by(|a, b| a.0 == b.0) {
            let url = &at[0].0;
            let mut ys: Vec<[u8; 64]> = at.iter().map(|(_, y)| *y).collect();
            for _ in 0..ROUNDS {
                if ys.is_empty() {
                    break;
                }
                let shown = self.shown(url, &ys).await?;
                checked.dropped += self.drop_spent(url, &shown.spent)?;
                ys = Vec::new();
                for (_, payment) in &shown.payments {
                    let Ok(opened) = self.open_payment(payment) else {
                        continue;
                    };
                    let change = opened
                        .ours
                        .iter()
                        .map(|(_, note)| note.message().to_bytes())
                        .collect::<Vec<_>>();
                    match self.keep(
                        &opened.keyset,
                        opened.url,
                        opened.signed.proposal(),
                        &opened.ours,
                        None,
                        None,
                        false,
                    ) {
                        Ok(received) => {
                            checked.recovered += received.amount;
                            ys.extend(change);
                        }
                        Err(Error::AlreadyReceived | Error::PaysNothing) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(checked)
    }

    /// Drop the notes `spent` that the hub at `url` proved so, still held:
    /// their value.
    pub(crate) fn drop_spent(&self, url: &str, spent: &[[u8; 64]]) -> Result<Msat, Error> {
        let dropped = self.store.write(|tx| {
            let mut dropped = Msat::ZERO;
            for y in spent {
                let amount: Option<i64> = tx
                    .query_row(
                        "UPDATE notes SET gone_at = ?2
                         WHERE id = ?1 AND spent_by IS NULL AND gone_at IS NULL
                         RETURNING amount",
                        params![y, now()],
                        |r| r.get(0),
                    )
                    .optional()?;
                dropped += amount.map_or(Msat::ZERO, crate::store::msat);
            }
            Ok(dropped)
        })?;
        if !spent.is_empty() {
            tracing::warn!(%url, notes = spent.len(), "notes shown spent by a copy of the wallet dropped");
        }
        Ok(dropped)
    }
}

/// Reserve for the lock `id` those of its inputs `ys` that are free: in no
/// payment or recovery, and not dropped.
pub(crate) fn reserve_for_lock(
    tx: &rusqlite::Transaction<'_>,
    id: &ProposalId,
    ys: &[[u8; 64]],
) -> Result<(), Error> {
    for y in ys {
        tx.execute(
            "UPDATE notes SET spent_by = ?1, spent_kind = ?3
             WHERE id = ?2 AND spent_by IS NULL AND gone_at IS NULL",
            params![id.as_bytes(), y, crate::Spender::Lock.name()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_of_the_operation_itself_is_no_proof_of_another_spend() {
        let (own, other) = (
            ProposalId::from_bytes([1; 32]),
            ProposalId::from_bytes([2; 32]),
        );
        let shown = Shown {
            voided_by: vec![
                ([1; 64], Some(own)),
                ([2; 64], Some(own)),
                ([2; 64], Some(other)),
                ([3; 64], None),
            ],
            ..Shown::default()
        };
        assert_eq!(shown.elsewhere(&own), vec![[2; 64], [3; 64]]);
        assert_eq!(shown.elsewhere(&other), vec![[1; 64], [2; 64], [3; 64]]);
    }
}
