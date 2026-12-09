//! Her funded notes issued: the notes she funds her part of a v5
//! contract with, which the hub issues her as its own lock, settled at
//! once, once F is buried and unspent ([`crate::FUNDED`]).
//!
//! Issued by a lock under a preimage of hers ([`FundedAsk`]), any number
//! of asks issue one lock: the ledger keeps one own lock a hash. Her ask
//! carries what only she can make of her outputs, the masked amount and
//! the public-amount proof of each at the lock's context, which the
//! ledger verifies against the commitments and amounts the contract's
//! terms name. The notes pay her outputs, which only she opens, so whoever
//! asks learns nothing of use: the lock and its preimage are hers to claim
//! the notes with.
//! Once her claim on Bitcoin names them, the hub retires those unspent,
//! as it does every note a claim names.

use std::sync::Arc;

use bitcoin::OutPoint;
use licash::crypto::Point;
use licash::spend::FundedOutput;
use licash::value::PublicProof;
use licash_contract::opening::{Hub, HubPhase};

use super::{Openings, Refused};
use crate::{FundedAsk, FundedIssued};

/// How deep F is before her funded notes are issued, at the least: one
/// block's reorganization costs the hub their worth.
pub const FUNDED_DEPTH: u32 = 3;

/// What the ledger issues her: `outputs` of `keyset`, which she derived
/// with `ephemeral`, each as the contract's terms name it, with its masked
/// amount and its proof under the context of the hash of `preimage`
/// ([`licash::value::own_lock_context`]), by the hub's own lock under that
/// hash.
#[derive(Clone, Debug)]
pub struct FundedIssue {
    pub keyset: [u8; 32],
    pub ephemeral: Point,
    pub outputs: Vec<(FundedOutput, u64, PublicProof)>,
    pub preimage: [u8; 32],
}

/// Why the ledger would not issue her ask: the ask is wrong, which asking
/// again does not mend, as opposed to a ledger that cannot serve now.
#[derive(Debug)]
pub struct Declined(pub String);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Declined {}

/// Issue `FundedIssue` on the ledger, settled: the id of its lock. Of a
/// lock under its hash already, that one, settled; else none unless the
/// second argument says to lock anew.
pub type Issuer = dyn Fn(&FundedIssue, bool) -> anyhow::Result<Option<[u8; 32]>> + Send + Sync;

impl Openings {
    /// Issue her funded notes through `f` from now on: without, none are.
    pub fn issue_with(&self, f: Arc<Issuer>) {
        let _ = self.issuer.set(f);
    }

    /// Her funded notes of contract `id`, issued: once issued, always;
    /// else only of an F the hub signed, buried [`FUNDED_DEPTH`] deep at
    /// least, and unspent, even in the mempool. Not a guard against
    /// paying twice: a spend of F meanwhile may follow, and a claim naming
    /// the notes issued retires them (`Hub::retire_claimed`) whether or
    /// not they were, so they are never spent as well.
    pub(super) async fn funded(
        &self,
        id: [u8; 32],
        ask: FundedAsk,
    ) -> Result<FundedIssued, Refused> {
        let issuer = self.issuer.get().cloned();
        let issuer =
            issuer.ok_or_else(|| Refused::unavailable("the hub issues no funded notes"))?;
        let ctx = self.context().await?;
        let row = self.store().row(&id).map_err(Refused::unavailable)?;
        let row = row.ok_or_else(|| Refused::bad("no such contract"))?;
        if row.abandoned {
            return Err(Refused::bad("an opening given up"));
        }
        let hub = Hub::load(&row.state, &ctx).map_err(Refused::unavailable)?;
        let notes = hub
            .funded_notes()
            .ok_or_else(|| Refused::bad("she funded none of it"))?;
        let base = hub.base().ok_or_else(|| Refused::bad("no terms"))?;
        let parts = base.parts();
        // Her proofs, one for each output the terms name, in their order.
        if ask.outputs.len() != notes.outputs.len() {
            return Err(Refused::bad(format!(
                "{} proofs for {} funded notes",
                ask.outputs.len(),
                notes.outputs.len()
            )));
        }
        let outputs = (notes.outputs.iter().zip(ask.outputs))
            .map(|(output, (masked, proof))| (*output, masked, proof))
            .collect();
        let issue = FundedIssue {
            keyset: *parts.keyset.id(),
            ephemeral: notes.ephemeral,
            outputs,
            preimage: ask.preimage,
        };
        let preimage = issue.preimage;
        let answer = |lock| FundedIssued { lock, preimage };
        let ledger = issuer.clone();
        let asked = issue.clone();
        let issued = tokio::task::spawn_blocking(move || ledger(&asked, false));
        let issued = issued.await.map_err(Refused::unavailable)?;
        if let Some(lock) = issued.map_err(Refused::unavailable)? {
            return Ok(answer(lock));
        }
        let funding = match hub.phase() {
            HubPhase::Signed | HubPhase::Funded => hub.funding_tx(),
            _ => None,
        };
        let funding = funding.ok_or_else(|| Refused::stale("F is not signed yet"))?;
        let contract = OutPoint {
            txid: funding.compute_txid(),
            vout: 0,
        };
        let depth = parts.chain.funding_depth.max(FUNDED_DEPTH);
        let deep = self.confirmations(contract).await;
        let deep = deep.map_err(Refused::unavailable)?;
        match deep {
            None => return Err(Refused::stale("F is not in a block, or spent")),
            Some(n) if n < depth => {
                return Err(Refused::stale(format!(
                    "F is {n} blocks deep, not yet {depth}"
                )))
            }
            Some(_) => {}
        }
        let issued = tokio::task::spawn_blocking(move || issuer(&issue, true));
        let issued = issued.await.map_err(Refused::unavailable)?;
        let lock = issued.map_err(|e| match e.downcast_ref::<Declined>() {
            Some(declined) => Refused::bad(declined.0.clone()),
            None => Refused::unavailable(e),
        })?;
        let lock = lock.ok_or_else(|| Refused::unavailable("the ledger issued nothing"))?;
        tracing::info!(id = %crate::hex_id(&id), lock = %hex::encode(lock), "her funded notes issued");
        Ok(answer(lock))
    }

    /// What the hub lent its live contracts, in sat: the parts of their
    /// caps their holders did not fund, of those whose F it signed and the
    /// node shows buried as deep as her funded notes need, and unspent.
    /// What its operator mints against (`licash_hub::Hub::mint`): a
    /// contract unread, its F shallower, spent or unknown counts none,
    /// and so does each when the node does not answer.
    pub async fn lent_buried(&self) -> anyhow::Result<u64> {
        let ctx = self
            .context()
            .await
            .map_err(|r| anyhow::anyhow!(r.reason))?;
        let states = self.store().signed_live()?;
        let mut lent = 0u64;
        for state in states {
            let hub = match Hub::load(&state, &ctx) {
                Ok(hub) => hub,
                Err(e) => {
                    tracing::warn!(
                        "a contract the hub signed is unread, counted as lent nothing: {e:#}"
                    );
                    continue;
                }
            };
            let (Some(base), Some(funding)) = (hub.base(), hub.funding_tx()) else {
                continue;
            };
            let parts = base.parts();
            let contract = OutPoint {
                txid: funding.compute_txid(),
                vout: 0,
            };
            let depth = parts.chain.funding_depth.max(FUNDED_DEPTH);
            match self.confirmations(contract).await {
                Ok(Some(n)) if n >= depth => {}
                Ok(_) => continue,
                Err(e) => {
                    tracing::warn!(%contract, "how deep a contract is, counted as lent nothing: {e:#}");
                    continue;
                }
            }
            let funded = u64::from(parts.graph.deposit_units) * parts.graph.unit_sats;
            lent = lent.saturating_add(u64::from(parts.cap).saturating_sub(funded));
        }
        Ok(lent)
    }

    /// How deep `coin` is, unspent even in the mempool: none if spent, or
    /// in no block yet.
    async fn confirmations(&self, coin: OutPoint) -> anyhow::Result<Option<u32>> {
        let out: Option<serde_json::Value> = self
            .wallet
            .rpc_optional(
                "gettxout",
                serde_json::json!([coin.txid.to_string(), coin.vout, true]),
            )
            .await?;
        let n = out.and_then(|o| o.get("confirmations")?.as_u64());
        Ok(n.filter(|n| *n > 0)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)))
    }
}
