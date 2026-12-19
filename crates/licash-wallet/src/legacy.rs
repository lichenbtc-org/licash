//! Locks an earlier version gave up on its hub's refusal.
//!
//! Such a lock (`abandoned` set, never certified) freed its notes, though
//! its signed request reached the hub, which may hold it and cite it as a
//! spend of those notes in a dispute. It is taken on again as a refused
//! lock, its notes reserved, only while every input of its request is still
//! a note the wallet holds free: with one gone or spent elsewhere, two
//! signatures would be outstanding and no repair is safe, so it is left as
//! it is.
//!
//! Two things revive it, and `locks.legacy` says which: 1, on resume at a
//! hub that voids refused requests, which asks it to void the request; 2,
//! for a recovery claiming its refund, which is given back with the claim.
//! A lock whose void its hub refuses, or whose claim is given back, is
//! given up again, its notes freed as before, and marked as it was before:
//! 1 if its hub refused to void it (no resume revives it again), else 0.

use std::collections::HashMap;

use licash::{note::Keyset, spend::ProposalId};
use licash_api::FEATURE_LOCK_VOID;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{inquiry::reserve_for_lock, invalid, Error, Transport, Wallet};

/// Why a lock is taken on again, and the `locks.legacy` it is marked with.
#[derive(Clone, Copy)]
pub(crate) enum Revival {
    /// On resume, to have its request voided: from no mark only.
    Resume,
    /// For a recovery's claim of its refund: from no mark or a given up
    /// again lock, and never a transaction lock, which has no such claim.
    Claim,
}

impl Revival {
    fn mark(self) -> i64 {
        match self {
            Self::Resume => 1,
            Self::Claim => 2,
        }
    }
}

/// The notes the request of a lock spends, as `lookup` finds its keyset.
fn request_inputs<'k>(
    request: &str,
    lookup: impl Fn(&[u8; 32]) -> Option<&'k Keyset>,
) -> Result<Vec<[u8; 64]>, Error> {
    let request: licash_api::Lock = serde_json::from_str(request).map_err(invalid)?;
    let (signed, _) = request.decode(lookup).map_err(invalid)?;
    Ok(signed
        .proposal()
        .inputs()
        .iter()
        .map(|m| m.to_bytes())
        .collect())
}

/// Whether the wallet holds every one of `ys`, free.
fn all_free(c: &Connection, ys: &[[u8; 64]]) -> Result<bool, Error> {
    for y in ys {
        let free: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM notes
             WHERE id = ?1 AND spent_by IS NULL AND gone_at IS NULL)",
            [y],
            |r| r.get(0),
        )?;
        if !free {
            return Ok(false);
        }
    }
    Ok(!ys.is_empty())
}

/// Take lock `id` on again, as refused for the reason it was given up for,
/// and reserve its inputs `ys` to it, if every condition holds still:
/// whether it did.
fn revive(
    tx: &Transaction<'_>,
    id: &ProposalId,
    ys: &[[u8; 64]],
    how: Revival,
) -> Result<bool, Error> {
    if !all_free(tx, ys)? {
        return Ok(false);
    }
    let revived = tx.execute(
        "UPDATE locks SET refused = abandoned, abandoned = NULL, legacy = ?2
         WHERE id = ?1 AND abandoned IS NOT NULL AND refused IS NULL AND certificate IS NULL
            AND claimed_by IS NULL AND legacy < ?2 AND (tx_bytes IS NULL OR ?2 < 2)
            AND id NOT IN (SELECT id FROM lock_settlements)",
        params![id.as_bytes(), how.mark()],
    )? == 1;
    if revived {
        reserve_for_lock(tx, id, ys)?;
    }
    Ok(revived)
}

/// Give lock `id` up again, if it was taken on again and is still refused,
/// uncertified, unsettled and unclaimed: its notes freed, and why it was
/// given up first. It is marked as it was before it was taken on again,
/// whichever way: 1 if its hub refused to void it, else 0, which a resume
/// takes on again.
pub(crate) fn release(tx: &Transaction<'_>, id: &ProposalId) -> Result<Option<String>, Error> {
    let reason: Option<String> = tx
        .query_row(
            "UPDATE locks SET abandoned = refused, refused = NULL,
                legacy = CASE WHEN void_refused IS NULL THEN 0 ELSE 1 END
             WHERE id = ?1 AND legacy > 0 AND refused IS NOT NULL AND certificate IS NULL
                AND claimed_by IS NULL AND id NOT IN (SELECT id FROM lock_settlements)
             RETURNING abandoned",
            [id.as_bytes()],
            |r| r.get(0),
        )
        .optional()?;
    if reason.is_some() {
        tx.execute(
            "UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_by = ?1",
            [id.as_bytes()],
        )?;
    }
    Ok(reason)
}

/// Take on again, for a claim of their refunds at `tip`, the locks under
/// `keyset` given up whose refund the claim would owe: those expired by
/// `tip`. Those it does not claim after all are [`release`]d by the caller.
pub(crate) fn revive_for_claim(
    tx: &Transaction<'_>,
    keyset: &Keyset,
    tip: u32,
) -> Result<Vec<ProposalId>, Error> {
    let thawed = crate::exports::thawed_sql(tx, "hub")?;
    let mut stmt = tx.prepare(&format!(
        "SELECT id, request FROM locks
         WHERE abandoned IS NOT NULL AND refused IS NULL AND certificate IS NULL
            AND claimed_by IS NULL AND legacy < 2 AND tx_bytes IS NULL AND expiry_height <= ?1
            AND id NOT IN (SELECT id FROM lock_settlements) AND {thawed}"
    ))?;
    let rows = stmt
        .query_map([tip], |r| {
            Ok((r.get::<_, [u8; 32]>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut revived = Vec::new();
    for (id, request) in rows {
        let id = ProposalId::from_bytes(id);
        let lookup = |k: &[u8; 32]| (k == keyset.id()).then_some(keyset);
        match request_inputs(&request, lookup) {
            Ok(ys) if revive(tx, &id, &ys, Revival::Claim)? => revived.push(id),
            Ok(_) => {}
            Err(e) => tracing::debug!(
                id = %hex::encode(id.as_bytes()), "a lock given up not read back: {e}"
            ),
        }
    }
    Ok(revived)
}

/// Give back the locks the recovery `claim` took after [`revive_for_claim`]
/// took them on again: given up again as they were, their notes freed.
/// How many.
pub(crate) fn give_back(tx: &Transaction<'_>, claim: &[u8; 32]) -> Result<usize, Error> {
    let mut stmt = tx.prepare("SELECT id FROM locks WHERE claimed_by = ?1 AND legacy = 2")?;
    let ids = stmt
        .query_map([claim], |r| r.get::<_, [u8; 32]>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut given = 0;
    for id in ids {
        tx.execute("UPDATE locks SET claimed_by = NULL WHERE id = ?1", [id])?;
        given += usize::from(release(tx, &ProposalId::from_bytes(id))?.is_some());
    }
    Ok(given)
}

impl<T: Transport> Wallet<T> {
    /// Take on again, as refused locks whose requests the hub is asked to
    /// void ([`Wallet::void_request`]), the locks given up by an earlier
    /// version at hubs that void them ([`FEATURE_LOCK_VOID`]), whose inputs
    /// are all still free. Durable before the hub is asked: an
    /// interruption resumes as a refused lock. One read of the locks and,
    /// for each whose inputs are all free, of its hub's info, per resume.
    pub(crate) async fn take_up_given_up_locks(&self) -> Result<(), Error> {
        let rows: Vec<(ProposalId, i64, String, String)> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT l.id, l.hub, r.url, l.request FROM locks l JOIN reach r ON r.hub = l.hub
                 WHERE l.abandoned IS NOT NULL AND l.refused IS NULL AND l.certificate IS NULL
                    AND l.legacy = 0 AND l.claimed_by IS NULL
                    AND l.id NOT IN (SELECT id FROM lock_settlements)
                 ORDER BY l.created_at",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    ProposalId::from_bytes(r.get(0)?),
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut voids: HashMap<String, bool> = HashMap::new();
        for (id, hub, url, request) in rows {
            let key = hex::encode(id.as_bytes());
            let keysets = self.keysets(hub)?;
            let ys = match request_inputs(&request, |k| keysets.iter().find(|s| s.id() == k)) {
                Ok(ys) => ys,
                Err(e) => {
                    tracing::debug!(id = %key, "a lock given up not read back: {e}");
                    continue;
                }
            };
            if !self.store.read(|c| all_free(c, &ys))? {
                tracing::debug!(id = %key, "a lock given up left as it is: an input is not free");
                continue;
            }
            if !voids.contains_key(&url) {
                let voids_requests = match self.refresh_info(&url).await {
                    Ok((_, info)) => info.features.iter().any(|f| f == FEATURE_LOCK_VOID),
                    Err(e) => {
                        tracing::debug!(%url, "a hub not asked of its features: {e}");
                        false
                    }
                };
                voids.insert(url.clone(), voids_requests);
            }
            if !voids[&url] {
                continue;
            }
            if self
                .store
                .write(|tx| revive(tx, &id, &ys, Revival::Resume))?
            {
                tracing::info!(id = %key, %url, "a lock given up by an earlier version taken on again to be voided");
            }
        }
        Ok(())
    }
}
