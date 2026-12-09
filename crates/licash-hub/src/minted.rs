//! Notes the hub mints for its operator ([`Hub::mint`]): issued fresh to
//! a payee's address, as its own lock settled at once, against the
//! bitcoin the hub lent its contracts, which the caller bounds what it
//! mints by. Each is recorded in the transaction that locks it, with the
//! preimage that settles it, and counts for good against that bound.

use licash::{
    address::{Address, Ephemeral},
    amount::Msat,
    claim::Branch,
    spend::{lock_hash, Output, ProposalId, TimedTerms},
    value::RANGE_BITS,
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
    /// Issue `amount` to `to`, fresh, as one note of the issuing keyset, by
    /// the hub's own lock under `terms`, whose hash is that of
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
        if amount.is_zero() || amount.msat() >> RANGE_BITS != 0 {
            return Err(Error::Invalid(licash::Error::Protocol(
                "a note of 1 msat to 2^48 - 1 msat".into(),
            )));
        }
        let keyset = self.issuing().clone();
        let ephemeral = Ephemeral::random();
        let derived = ephemeral.derive(to, amount, Branch::Pay, 0)?;
        let pay = vec![(Output::from_derivation(&keyset, &derived)?, amount)];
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
