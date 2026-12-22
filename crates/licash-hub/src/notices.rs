//! The public feed of lock notices ([`licash_api::notices`]): one sealed
//! message from the payer of each point or signature lock the hub admitted,
//! for its payee to find. The hub reads nothing of a notice but what keeps
//! it honest and bounded, and keeps nothing of who it is for. A notice of a
//! lock settled or expired is refused, and one kept is deleted once its lock
//! is settled or expired at depth. Its sequence numbers start, at each opening
//! but a ledger's first, above the time of day in microseconds, so that they
//! only grow even when an older copy of the ledger is restored.

use std::time::{SystemTime, UNIX_EPOCH};

use licash::crypto::schnorr_verify;
use licash_api::notices::{Entry, Notice, MAX_ENTRIES};
use rusqlite::{params, OptionalExtension, Savepoint};

use crate::{locks, Error, Hub, Refusal};

/// The most notices of dead locks one posted notice deletes.
const PRUNED_PER_POST: i64 = 64;

/// Number the notices kept from this opening on above the time of day in
/// microseconds, and above each kept so far: the ledger may be a copy older
/// than notices that wallets have read, which skip any numbered at or below
/// those. A ledger never opened before, with no event, numbered none and
/// starts at 1. The numbers stay below 2^53, which JSON readers of any kind
/// hold, until the year 2255.
pub(crate) fn start_numbers(tx: &Savepoint<'_>) -> Result<(), Error> {
    let opened: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM events)", [], |r| r.get(0))?;
    if !opened {
        return Ok(());
    }
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|t| i64::try_from(t.as_micros()).ok())
        .ok_or_else(|| Error::Setup("the clock is before 1970".into()))?;
    let raised = tx.execute(
        "UPDATE sqlite_sequence SET seq = max(seq, ?1) WHERE name = 'notices'",
        [micros],
    )?;
    if raised == 0 {
        tx.execute(
            "INSERT INTO sqlite_sequence (name, seq) VALUES ('notices', ?1)",
            [micros],
        )?;
    }
    Ok(())
}

impl Hub {
    /// Keep `notice` in the feed, if it is the one notice of an admitted
    /// point or signature lock: its sealed message of
    /// [`licash_api::notices::SEALED`] bytes, its
    /// ephemeral key a valid point, not the identity, not its lock's own
    /// and not one any notice used before, and its signature the owner
    /// key's of its lock's first input over [`Notice::digest`]. The same
    /// notice again changes nothing; another for the same lock is
    /// [`Refusal::NoticeTaken`]. A new one for a lock settled or whose expiry
    /// the tip reached is [`Refusal::Settled`] or [`Refusal::LockExpired`].
    /// Each notice kept deletes the oldest `PRUNED_PER_POST` of locks
    /// settled or expired at depth. Its recipient is not asked: no key or
    /// address of it is read or kept.
    pub fn post_notice(&self, notice: &Notice) -> Result<(), Error> {
        let id = notice
            .lock()
            .map_err(|_| Refusal::Notice("the id is not 32 bytes"))?;
        let sealed = notice
            .sealed()
            .map_err(|_| Refusal::Notice("the sealed message is not 1536 bytes"))?;
        if !matches!(notice.ephemeral.0[0], 0x02 | 0x03)
            || notice.ephemeral.to_projective().is_err()
        {
            return Err(Refusal::Notice("the ephemeral key is not a valid point").into());
        }
        let lock = self.locked(&id)?;
        let terms = lock.lock_terms();
        if terms.point().is_none() && terms.signature().is_none() {
            return Err(Refusal::Notice("only a point or signature lock has a notice").into());
        }
        if lock.proposal.ephemeral() == notice.ephemeral {
            return Err(Refusal::Notice("the ephemeral key is the lock's own").into());
        }
        let payer = lock
            .proposal
            .inputs()
            .first()
            .ok_or(Refusal::Notice("the lock has no input"))?;
        schnorr_verify(payer.owner(), &notice.digest(), &notice.signature)
            .map_err(|_| Refusal::Notice("not signed by the payer"))?;
        self.store.write(|tx| {
            let kept: Option<(Vec<u8>, Vec<u8>)> = tx
                .query_row(
                    "SELECT ephemeral, sealed FROM notices WHERE id = ?1",
                    [id.as_bytes()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((ephemeral, kept)) = kept {
                return match ephemeral == notice.ephemeral.0 && kept == sealed {
                    true => Ok(()),
                    false => Err(Refusal::NoticeTaken.into()),
                };
            }
            if locks::settled_of(tx, &id)?.is_some() {
                return Err(Refusal::Settled.into());
            }
            let (top, _) = locks::tip(tx)?.ok_or(Refusal::NoChain)?;
            if lock.timed().expiry() <= top {
                return Err(Refusal::LockExpired.into());
            }
            let reused = tx
                .query_row(
                    "SELECT 1 FROM notices WHERE ephemeral = ?1",
                    [notice.ephemeral.0.as_slice()],
                    |_| Ok(()),
                )
                .optional()?;
            if reused.is_some() {
                return Err(Refusal::Notice("the ephemeral key was used before").into());
            }
            tx.execute(
                "INSERT INTO notices (id, ephemeral, sealed, signature)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    id.as_bytes(),
                    notice.ephemeral.0.as_slice(),
                    sealed.as_slice(),
                    notice.signature.0.as_slice()
                ],
            )?;
            tx.execute(
                "DELETE FROM notices WHERE seq IN (
                     SELECT n.seq FROM notices n
                     JOIN locks l ON l.id = n.id
                     LEFT JOIN signature_locks s ON s.id = l.id
                     WHERE coalesce(l.settled, s.settled) IS NOT NULL
                        OR l.expiry_height + l.depth <= ?1
                     ORDER BY n.seq LIMIT ?2)",
                params![top, PRUNED_PER_POST],
            )?;
            Ok(())
        })
    }

    /// The entries of the feed after `after`, in the order kept: at most
    /// [`MAX_ENTRIES`].
    pub fn lock_notices(&self, after: u64) -> Result<Vec<Entry>, Error> {
        let Ok(after) = i64::try_from(after) else {
            return Ok(vec![]);
        };
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT seq, id, ephemeral, sealed, signature FROM notices
                 WHERE seq > ?1 ORDER BY seq LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![after, MAX_ENTRIES as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (seq, id, ephemeral, sealed, signature) = row?;
                let corrupt = || Error::Setup("a kept notice is malformed".into());
                Ok(Entry {
                    seq: seq as u64,
                    notice: Notice {
                        id: licash_api::Hex(id),
                        ephemeral: licash::crypto::Point(
                            ephemeral.try_into().map_err(|_| corrupt())?,
                        ),
                        sealed: licash_api::Hex(sealed),
                        signature: licash::crypto::Signature(
                            signature.try_into().map_err(|_| corrupt())?,
                        ),
                    },
                })
            })
            .collect()
        })
    }
}
