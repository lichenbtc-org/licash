//! The early release of a client's lock the provider will not use
//! ([`swaps::RELEASE`]).
//!
//! A swap the provider declined, or never took, or gave up before it made
//! any outgoing leg, leaves the client's lock to expire. The provider gives
//! it up instead: its wallet signs away the notes the lock pays it
//! ([`licash_wallet::Wallet::release_incoming`]) and records that before
//! answering, after which neither the wallet nor any take of the lock
//! claims it.
//!
//! A lock is released only if no operation of the provider's own can still
//! claim it: that is, if it has no row in `provider_swaps` (never taken), or
//! its row is `failed`, with no lock of its own at `to`, no coin of a payout
//! funded and no lock to a peer for an invoice. Every other row, accepted,
//! locked, paid, done, lost or refunded, or failed after an outgoing leg,
//! refuses. A payment of an invoice failed at the node ended: it is never
//! started again. The locks of a swap paid by several ([`crate::parts`]) are
//! each released or refused as that swap's row says: all of them once it
//! failed with no lock at `to`.
//!
//! The payout of a confidential split is not told of: its lock is refused
//! as one that pays the provider nothing, taken or not.
//!
//! The release and every take of the lock hold the lock's [`Hold`], so a
//! release under way refuses a take with `unavailable` and the other way
//! around.

use licash_api::{
    swaps::{ReleaseRequest, Released},
    Problem,
};
use licash_wallet::Transport;
use rusqlite::OptionalExtension;

use crate::{declined, refused, unavailable, Hold, Provider, Row, Stage};

impl<T: Transport> Provider<T> {
    /// Give up the client's lock `request` names, which pays the provider,
    /// and answer the release of its notes, to hand to the hub with the
    /// client's own. Asked again, it answers the same release. Declined if
    /// the lock is not one the provider has no use for.
    pub async fn release(&self, request: &ReleaseRequest) -> Result<Released, Problem> {
        let id = request.lock()?;
        let key = *id.as_bytes();
        let hubs = self.wallet.hubs().map_err(unavailable)?;
        let Some((from, _)) = hubs.iter().find(|(_, info)| info.address == request.from) else {
            return Err(declined("no swaps from this hub"));
        };
        let Some(_hold) = Hold::take(&self.busy, key) else {
            return Err(unavailable("the swap is under way"));
        };
        let hidden = self
            .store
            .read(|c| crate::ptlc::hidden(c, &key))
            .map_err(unavailable)?;
        let row = self.swap_of_lock(&key).map_err(unavailable)?;
        if let Some(row) = row.filter(|_| !hidden) {
            if !self.unusable(&row).map_err(unavailable)? {
                return Err(declined(
                    "the provider took this lock: it waits for its expiry",
                ));
            }
        }
        let release = self
            .wallet
            .release_incoming(from, &hex::encode(key))
            .await
            .map_err(|e| match e {
                licash_wallet::Error::Invalid(why) => declined(why),
                licash_wallet::Error::Reused => declined("the lock cannot be released"),
                e => refused(e),
            })?;
        tracing::info!(id = %hex::encode(key), %from, "lock released");
        Ok(Released::new(&release))
    }

    /// Whether the swap `row` ended with no outgoing leg: failed, with no
    /// lock of the provider's at `to`, no coin funded, and no lock to a
    /// peer.
    fn unusable(&self, row: &Row) -> Result<bool, crate::Error> {
        if row.stage != Stage::Failed || row.lock.is_some() {
            return Ok(false);
        }
        self.store.read(|c| {
            let funded = c
                .query_row(
                    "SELECT 1 FROM provider_payout_fundings WHERE id = ?1",
                    [&row.id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            Ok(!funded && crate::chain::by_id(c, &row.id)?.is_none())
        })
    }
}

impl<T: Transport> Provider<T> {
    /// What the client's lock `key` at hub `from` pays the provider, for a
    /// take of it: declined once the provider released it.
    pub(crate) async fn incoming(
        &self,
        from: &str,
        key: &[u8; 32],
    ) -> Result<licash_wallet::Incoming, Problem> {
        self.authorized_incoming(from, key, None).await
    }

    pub(crate) async fn authorized_incoming(
        &self,
        from: &str,
        key: &[u8; 32],
        access: Option<[u8; 32]>,
    ) -> Result<licash_wallet::Incoming, Problem> {
        let id = hex::encode(key);
        if self.wallet.gave_up(&id).map_err(unavailable)? {
            return Err(declined(
                "the provider released this lock: it takes no swap of it",
            ));
        }
        self.wallet
            .provider_incoming(from, &id, access)
            .await
            .map_err(refused)
    }

    /// [`Provider::incoming`] of a lock a preimage pays: a hash lock. A point
    /// lock's `hash` is its point's x coordinate, which no preimage of it
    /// pays, so it is declined.
    pub(crate) async fn incoming_hashed(
        &self,
        from: &str,
        key: &[u8; 32],
    ) -> Result<licash_wallet::Incoming, Problem> {
        let incoming = self.incoming(from, key).await?;
        if incoming.point.is_some() {
            return Err(declined(
                "the lock is a point lock: an invoice or a payout is paid by a lock under a hash",
            ));
        }
        Ok(incoming)
    }
}
