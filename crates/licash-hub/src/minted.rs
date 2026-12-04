//! Notes the hub mints for its operator ([`Hub::mint`]): issued fresh to
//! a payee's address, as its own lock settled at once, against the
//! bitcoin the hub lent its contracts, which the caller bounds what it
//! mints by. Each is recorded in the transaction that locks it, with the
//! preimage that settles it, and counts for good against that bound.

use licash::{
    address::{Address, Ephemeral},
    amount::Msat,
    claim::Branch,
    spend::{lock_hash, Output, ProposalId, TimedTerms, MAX_INPUTS},
};
use rusqlite::{params, OptionalExtension};

use crate::{locks::Lock, now, sql, Error, Hub, Refusal};

/// What [`Hub::mint`] minted under one hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Minted {
    pub hash: [u8; 32],
    pub lock: [u8; 32],
    pub amount: Msat,
    pub preimage: [u8; 32],
}

impl Hub {
    /// Issue `amount` to `to`, fresh, of the issuing keyset's fewest
    /// notes, by the hub's own lock under `terms`, whose hash is that of
    /// `preimage`, recorded as minted in the transaction that locks it,
    /// and settled at once: the lock, for `to`'s wallet to claim with
    /// `preimage`. Refused if all the hub minted, this too, would come to
    /// more than `bound`, if any. Asked again under the same preimage, the
    /// lock minted then, settled, whatever else is asked: no retry mints
    /// twice. Another own lock under its hash is refused.
    pub fn mint(
        &self,
        to: &Address,
        amount: Msat,
        preimage: &[u8; 32],
        terms: TimedTerms,
        bound: Option<Msat>,
    ) -> Result<Lock, Error> {
        let hash = lock_hash(preimage);
        if *terms.hash() != hash {
            return Err(Refusal::Preimage.into());
        }
        if let Some(lock) = self.own_lock_of(&hash)? {
            let minted = self.store.read(|c| minted_under(c, &hash))?;
            let Some(minted) = minted else {
                return Err(Refusal::Exists.into());
            };
            self.settle(&ProposalId::from_bytes(minted.lock), &minted.preimage)?;
            return Ok(lock);
        }
        let keyset = self.issuing().clone();
        let denoms = fewest(keyset.denominations(), amount)?;
        let ephemeral = Ephemeral::random();
        let pay = denoms
            .iter()
            .enumerate()
            .map(|(i, &denom)| {
                Output::from_derivation(&ephemeral.derive(to, denom, Branch::Pay, i)?)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let lock = self.lock_own_with(
            keyset.id(),
            ephemeral.public(),
            pay,
            terms,
            |tx, id, locked| {
                let before: i64 =
                    tx.query_row("SELECT coalesce(sum(amount), 0) FROM minted", [], |r| {
                        r.get(0)
                    })?;
                let before = Msat::from_msat(u64::try_from(before).map_err(|_| Error::Halted)?);
                let after = before.checked_add(locked).ok_or(Error::Halted)?;
                if let Some(bound) = bound.filter(|bound| after > *bound) {
                    return Err(Refusal::Allowance {
                        minted: before,
                        bound,
                    }
                    .into());
                }
                tx.execute(
                    "INSERT INTO minted (hash, lock, amount, preimage, at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![hash, id.as_bytes(), sql(locked.msat())?, preimage, now()],
                )?;
                Ok(())
            },
        )?;
        let id = lock.proposal.id();
        self.settle(&id, preimage)?;
        tracing::info!(lock = %hex::encode(id.as_bytes()), %amount, "minted");
        Ok(lock)
    }

    /// All the hub minted ([`Hub::mint`]): what counts against its bound.
    pub fn minted_total(&self) -> Result<Msat, Error> {
        let total: i64 = self.store.read(|c| {
            Ok(
                c.query_row("SELECT coalesce(sum(amount), 0) FROM minted", [], |r| {
                    r.get(0)
                })?,
            )
        })?;
        Ok(Msat::from_msat(
            u64::try_from(total).map_err(|_| Error::Halted)?,
        ))
    }

    /// What the hub minted under the hash `hash`, if it did.
    pub fn minted(&self, hash: &[u8; 32]) -> Result<Option<Minted>, Error> {
        self.store.read(|c| minted_under(c, hash))
    }

    /// Settle each lock the hub minted and did not settle yet, as when it
    /// stopped between locking and settling: how many it settled. Their
    /// backing is the hub's own word, which needs nothing else kept.
    pub fn settle_minted(&self) -> Result<usize, Error> {
        let unsettled: Vec<([u8; 32], [u8; 32])> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT m.lock, m.preimage FROM minted m JOIN locks l ON l.id = m.lock
                 WHERE l.settled IS NULL ORDER BY m.at, m.lock",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        for (lock, preimage) in &unsettled {
            self.settle(&ProposalId::from_bytes(*lock), preimage)?;
        }
        Ok(unsettled.len())
    }
}

fn minted_under(c: &rusqlite::Connection, hash: &[u8; 32]) -> Result<Option<Minted>, Error> {
    let row: Option<([u8; 32], i64, [u8; 32])> = c
        .query_row(
            "SELECT lock, amount, preimage FROM minted WHERE hash = ?1",
            [hash],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(lock, amount, preimage)| {
        Ok(Minted {
            hash: *hash,
            lock,
            amount: Msat::from_msat(u64::try_from(amount).map_err(|_| Error::Halted)?),
            preimage,
        })
    })
    .transpose()
}

/// The fewest notes of `denoms` that make `amount`, largest first:
/// refused if none, or more than a lock's inputs, which the hub issues
/// itself one a note, may be.
fn fewest(denoms: impl DoubleEndedIterator<Item = Msat>, amount: Msat) -> Result<Vec<Msat>, Error> {
    if amount.is_zero() {
        return Err(Error::Invalid(licash::Error::Protocol(
            "nothing to mint".into(),
        )));
    }
    let mut left = amount;
    let mut notes = Vec::new();
    for denom in denoms.rev() {
        while left >= denom {
            left -= denom;
            notes.push(denom);
            if notes.len() > MAX_INPUTS {
                return Err(Error::Invalid(licash::Error::Protocol(format!(
                    "{amount} takes more than {MAX_INPUTS} notes: mint it in parts"
                ))));
            }
        }
    }
    match left.is_zero() {
        true => Ok(notes),
        false => Err(Error::Invalid(licash::Error::Protocol(format!(
            "the keyset cannot make {amount}"
        )))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fewest_notes_are_minted_largest_first() {
        let denoms = licash::note::denominations(10).unwrap();
        let notes = fewest(denoms.iter().copied(), Msat::from_msat(5_000_501)).unwrap();
        let sats: Vec<u64> = notes.iter().map(|m| m.msat()).collect();
        assert_eq!(
            sats,
            [
                1_024_000, 1_024_000, 1_024_000, 1_024_000, 512_000, 256_000, 128_000, 8_000, 500,
                1
            ]
        );
    }

    #[test]
    fn nothing_and_too_many_notes_are_refused() {
        let denoms = licash::note::denominations(2).unwrap();
        assert!(fewest(denoms.iter().copied(), Msat::ZERO).is_err());
        assert!(fewest(denoms.iter().copied(), Msat::sats(4 * 64)).is_ok());
        assert!(fewest(denoms.iter().copied(), Msat::sats(4 * 64 + 4)).is_err());
    }
}
