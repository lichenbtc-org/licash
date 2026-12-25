//! The locks owed to her on Bitcoin ([`licash_wallet::OwedLock`]): their
//! activations, made as one nears its expiry unpaid ([`keep`]), and as a
//! recovery files them.
//!
//! An activation reveals her preimage to all: made only while it can
//! confirm before the lock's expiry, which makes its hub owe her the lock,
//! and only if a contract of hers at its hub can claim it then.
//!
//! A claim advertising an activation its statement would not verify is
//! owed nothing at all, her notes with it, so each is checked here first,
//! by the statement's own rule, and one in doubt is not filed: its lock is
//! left to its hub.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, ensure, Context as _, Result};
use bitcoin::hashes::Hash as _;
use bitcoin::{FeeRate, ScriptBuf};
use licash::amount::Msat;
use licash::base::Base;
use licash::chain::{
    activation_script, signature_activation_script, Activation, ActivationRef, Chain as Headers,
    Inclusion,
};
use licash::recovery::SourceWitness;
use licash::spend::{LockTerms, ProposalId};
use licash_contract::opening::{Context, Holder};
use licash_wallet::{LockClaim, OwedLock, Protection, Revealing, Transport, TxWatch, Wallet};

use super::exit;
use super::store::Store;
use super::Chain;

/// The most bytes of a block whose transaction's inclusion is captured.
const MAX_BLOCK_BYTES: usize = 4_000_000;

/// The virtual size of an activation, about: one key-path input, its
/// record and change.
const ACTIVATION_VB: u64 = 160;

/// Blocks before a lock's expiry its activation is made from, its hub not
/// having paid it: 12 (two hours of Bitcoin's), for it to confirm in at the rate of a
/// forced close, rebroadcast each round. Counted in blocks, the same on
/// every network.
pub fn lead() -> u32 {
    (exit::DAY / 12).max(6)
}

/// What a round did of an owed lock ([`keep`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The lock's id, in hex.
    pub id: String,
    /// "paid" by its hub at last, "activated" (broadcast), "bumped" (its
    /// fee raised as its expiry nears), "confirmed" (its activation
    /// recorded), "forgotten" (its block left the chain), "late"
    /// (no activation can confirm before its expiry), "unprotected" (no
    /// contract of hers at its hub could claim it), or "unworthy" (its
    /// activation would cost what it pays, or more).
    pub step: &'static str,
    pub error: Option<String>,
}

/// Take each lock owed to the wallet ([`OwedLock`]) a step on, at the
/// tip of `chain`: as it nears its expiry unpaid, ask its hub once more,
/// then activate it on Bitcoin with a coin of hers free of contracts in
/// `wallet_file`, at `rate`; record its activation once confirmed, and forget it
/// should its block leave the chain.
pub async fn keep<T: Transport, C: Chain>(
    wallet: &Wallet<T>,
    chain: &C,
    wallet_file: &Path,
    rate: FeeRate,
) -> Result<Vec<Kept>> {
    let Some(store) = Store::existing(wallet_file)? else {
        return Ok(vec![]);
    };
    let owed: Vec<OwedLock> = (wallet.owed_locks()?.into_iter())
        .filter(|o| !o.claimed)
        .collect();
    if owed.is_empty() {
        return Ok(vec![]);
    }
    let tip = chain.height().await.map_err(|e| anyhow!(e))?;
    let mut kept = Vec::new();
    for o in &owed {
        let id = hex::encode(o.id.as_bytes());
        match step(wallet, chain, &store, wallet_file, o, tip, rate).await {
            Ok(Some(step)) => {
                tracing::info!(lock = %id, step, "a lock owed to her");
                kept.push(Kept {
                    id,
                    step,
                    error: None,
                });
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(lock = %id, "a lock owed to her: {e:#}");
                kept.push(Kept {
                    id,
                    step: "error",
                    error: Some(format!("{e:#}")),
                });
            }
        }
    }
    Ok(kept)
}

async fn step<T: Transport, C: Chain>(
    wallet: &Wallet<T>,
    chain: &C,
    store: &Store,
    wallet_file: &Path,
    o: &OwedLock,
    tip: u32,
    rate: FeeRate,
) -> Result<Option<&'static str>> {
    if let Some(at) = o.activated_at {
        let claim = wallet.owed_claim(&o.id, &o.keyset)?.context("not owed")?;
        let (record, _) = claim.activation.as_ref().context("no activation")?;
        // Above the tip, as a chain shorter than the one replaced may
        // be: its block in none.
        let stands = at <= tip
            && chain
                .hash(at)
                .await
                .map_err(|e| anyhow!(e))?
                .to_byte_array()
                == record.reference.block_hash;
        if !stands {
            wallet.record_activation(&o.id, None)?;
            return Ok(Some("forgotten"));
        }
        return Ok(None);
    }
    // Its checkpoint unknown: no activation of it is shown anchored.
    let Some(anchor) = o.anchor.clone() else {
        return Ok(None);
    };
    let script = ScriptBuf::from_bytes(match &o.acceptance {
        Some(signature) => signature_activation_script(signature),
        None => activation_script(&o.preimage),
    });
    let lead = lead();
    let last = o.expiry.saturating_sub(1);
    let spends = wallet.silent_spends_paying(&script)?;
    if let Some(first) = spends.first() {
        // Its versions, each bumping the one before, spend one coin and
        // pay one change: its record is in no block filter, its change is.
        let from = o.expiry.saturating_sub(lead + 1).max(anchor.height() + 1);
        let found = match first
            .tx
            .output
            .iter()
            .find(|o| !o.script_pubkey.is_op_return())
        {
            Some(change) => {
                let txs: Vec<_> = spends.iter().map(|s| &s.tx).collect();
                confirmed(chain, &txs, &change.script_pubkey, from..=tip.min(last)).await?
            }
            None => (spends.iter()).find_map(|s| Some((s.height?, &s.tx))),
        };
        if let Some((height, tx)) = found.filter(|(h, _)| *h > anchor.height() && *h <= last) {
            let activation = activation_of(chain, tx, height).await?;
            wallet.record_activation(&o.id, Some((&activation, &anchor)))?;
            return Ok(Some("confirmed"));
        }
        // Too late to confirm before its expiry: not to reveal it more.
        if tip >= last {
            return Ok(None);
        }
        // The version its coin's spend is now, if not given up.
        let coin = first.tx.input[0].previous_output;
        let Some((txid, None)) = wallet.silent_spender(&coin)? else {
            return Ok(None);
        };
        let Some(live) = spends.iter().find(|s| s.tx.compute_txid() == txid) else {
            return Ok(None);
        };
        let value = (wallet.owed_claim(&o.id, &o.keyset)?).map_or(0, |c| c.value.sat_floor());
        let bump = live
            .fee
            .and_then(|paid| bump_to(rate, tip, o.expiry, lead, value, paid, live.tx.vsize()));
        let (tx, step) = match bump.map(|to| wallet.bump_silent(&txid, to)) {
            Some(Ok(tx)) => (tx, Some("bumped")),
            Some(Err(e)) => {
                tracing::warn!(%txid, "bumping an activation: {e}");
                (live.tx.clone(), None)
            }
            None => (live.tx.clone(), None),
        };
        if let Err(e) = chain.broadcast(&tx).await {
            tracing::warn!(txid = %tx.compute_txid(), "broadcasting an activation: {e}");
        }
        return Ok(step);
    }
    if tip.saturating_add(lead) < o.expiry {
        return Ok(None);
    }
    if tip >= last {
        return Ok(Some("late"));
    }
    if claimant(wallet, store, wallet_file, o, tip)?.is_none() {
        return Ok(Some("unprotected"));
    }
    // Its claim's chain starts at its anchor: one not of the chain is
    // never shown activated, its activation paid for in vain.
    let ours = chain
        .checkpoint(anchor.height())
        .await
        .map_err(|e| anyhow!(e))?;
    if ours.commitment() != anchor.commitment() {
        return Ok(Some("unprotected"));
    }
    // Its hub knows the preimage already: it may pay it still.
    let id = hex::encode(o.id.as_bytes());
    let revealed = match &o.acceptance {
        Some(signature) => (wallet
            .claim_signature_revealed(&o.hub, &id, signature)
            .await)
            .is_ok(),
        None => (wallet.claim_revealed(&o.hub, &id, &o.preimage).await).is_ok(),
    };
    if revealed {
        return Ok(Some("paid"));
    }
    let fee = (rate.fee_vb(ACTIVATION_VB)).context("an activation's fee overflows")?;
    let value = (wallet.owed_claim(&o.id, &o.keyset)?).map_or(0, |c| c.value.sat_floor());
    if fee.to_sat() >= value {
        return Ok(Some("unworthy"));
    }
    let coin = (super::coin(wallet, wallet_file, fee.to_sat())?)
        .context("no coin of hers free to activate the lock with")?;
    let tx = wallet.spend_silent_coin(script, coin.outpoint, Some(0), rate)?;
    if let Err(e) = chain.broadcast(&tx).await {
        tracing::warn!(txid = %tx.compute_txid(), "broadcasting an activation: {e}");
    }
    Ok(Some("activated"))
}

/// The rate to bump an activation to at `tip`, its lock expiring at
/// `expiry`, made `lead` blocks before: `rate`, doubled each quarter of
/// `lead` since, its fee half the lock's `value` at most. None unless that
/// pays more than its `paid` fee and 1 sat/vB of its `vsize`, as a
/// replacement must.
fn bump_to(
    rate: FeeRate,
    tip: u32,
    expiry: u32,
    lead: u32,
    value: u64,
    paid: u64,
    vsize: usize,
) -> Option<FeeRate> {
    let vsize = u64::try_from(vsize).ok()?.max(1);
    let since = tip.saturating_sub(expiry.saturating_sub(lead));
    let doublings = (since / (lead / 4).max(1)).min(4);
    let wanted = rate.to_sat_per_kwu().saturating_mul(1 << doublings);
    let most = (value / 2).saturating_mul(250) / vsize;
    let to = FeeRate::from_sat_per_kwu(wanted.min(most));
    let fee = to.fee_vb(vsize)?.to_sat();
    (fee >= paid.saturating_add(vsize)).then_some(to)
}

/// The block of `chain` in `heights` holding one of `txs`, which all pay
/// `script`, and which: none if none does.
async fn confirmed<'a, C: Chain>(
    chain: &C,
    txs: &[&'a bitcoin::Transaction],
    script: &bitcoin::Script,
    heights: std::ops::RangeInclusive<u32>,
) -> Result<Option<(u32, &'a bitcoin::Transaction)>> {
    let ids: Vec<_> = txs.iter().map(|t| t.compute_txid()).collect();
    for height in heights {
        let hash = chain.hash(height).await.map_err(|e| anyhow!(e))?;
        if let Some(filter) = chain.filter(&hash).await.map_err(|e| anyhow!(e))? {
            if !licash_blockdn::matches_any(&filter, &hash, std::iter::once(script.as_bytes()))? {
                continue;
            }
        }
        let block = chain.block(&hash).await.map_err(|e| anyhow!(e))?;
        ensure!(
            block.block_hash() == hash && block.check_merkle_root(),
            "block {hash} does not match its header"
        );
        for tx in &block.txdata {
            if let Some(i) = ids.iter().position(|id| *id == tx.compute_txid()) {
                return Ok(Some((height, txs[i])));
            }
        }
    }
    Ok(None)
}

/// The activation `tx` makes in block `height` of `chain`, with its
/// inclusion there.
async fn activation_of<C: Chain>(
    chain: &C,
    tx: &bitcoin::Transaction,
    height: u32,
) -> Result<Activation> {
    let hash = chain.hash(height).await.map_err(|e| anyhow!(e))?;
    let block = chain.block(&hash).await.map_err(|e| anyhow!(e))?;
    let txid = tx.compute_txid();
    let index = (block.txdata.iter().position(|t| t.compute_txid() == txid))
        .context("the activation is not in its block")?;
    let output = (tx
        .output
        .iter()
        .position(|o| o.script_pubkey.is_op_return()))
    .context("an activation of no record")?;
    let bytes = bitcoin::consensus::serialize(&block);
    Ok(Activation {
        reference: ActivationRef {
            height,
            block_hash: hash.to_byte_array(),
            txid: txid.to_byte_array(),
            output: u32::try_from(output)?,
        },
        inclusion: Inclusion::capture(&bytes, index, MAX_BLOCK_BYTES)?,
    })
}

/// The contract of hers in `wallet_file` that claims owed lock `o` once
/// activated, at `tip` ([`claimant_of`]). None if none, or its anchor is
/// unknown.
pub(super) fn claimant<T: Transport>(
    wallet: &Wallet<T>,
    store: &Store,
    wallet_file: &Path,
    o: &OwedLock,
    tip: u32,
) -> Result<Option<[u8; 32]>> {
    let Some(anchor) = o.anchor.as_ref() else {
        return Ok(None);
    };
    let lock = Claimed {
        urls: &wallet.hub_urls(&o.hub)?,
        keyset: o.keyset,
        anchor: anchor.height(),
        expiry: o.expiry,
        depth: o.depth,
        tip,
        tx: None,
        point: o.point.is_some(),
        signature: o.acceptance.is_some(),
    };
    let seed = wallet.contract_secrets().seed;
    Ok(
        match claimant_of(&seed, wallet.network(), wallet_file, store, &lock)? {
            Claimant::By(id) => Some(id),
            Claimant::NoContract | Claimant::Nobody(_) => None,
        },
    )
}

/// The contract of hers in `wallet_file` that claims the lock of a
/// transaction's terms `w`, of either role, on Bitcoin at `tip`
/// ([`claimant_of`]): one of graph 20 or later, its forced close planned
/// after the lock expires at depth, by which a conflict or the transaction
/// in its window is buried. None if none, or its anchor is unknown.
pub(super) fn claimant_tx<T: Transport>(
    wallet: &Wallet<T>,
    store: &Store,
    wallet_file: &Path,
    w: &TxWatch,
    tip: u32,
) -> Result<Option<[u8; 32]>> {
    let Some(anchor) = w.anchor.as_ref() else {
        return Ok(None);
    };
    let lock = Claimed {
        urls: &wallet.hub_urls(&w.hub)?,
        keyset: w.keyset,
        anchor: anchor.height(),
        expiry: w.terms.expiry(),
        depth: w.terms.depth(),
        tip,
        tx: Some(w.value),
        point: false,
        signature: false,
    };
    let seed = wallet.contract_secrets().seed;
    Ok(
        match claimant_of(&seed, wallet.network(), wallet_file, store, &lock)? {
            Claimant::By(id) => Some(id),
            Claimant::NoContract | Claimant::Nobody(_) => None,
        },
    )
}

/// A lock paying her, as [`claimant_of`] reads it: of `keyset` at the hub
/// of `urls`, its checkpoint at block `anchor`, expiring at `expiry` at
/// `depth`, at `tip`.
struct Claimed<'a> {
    urls: &'a [String],
    keyset: [u8; 32],
    anchor: u32,
    expiry: u32,
    depth: u32,
    tip: u32,
    /// What a lock of a transaction's terms pays her: only a contract of a
    /// graph that reads such locks, with a cap that covers it, claims it.
    tx: Option<Msat>,
    /// Whether it is a point lock: only a contract of a graph that reads
    /// them ([`licash::recovery::point_locks`]) claims it.
    point: bool,
    /// Whether it is a signature lock: only a contract of a graph that
    /// reads them ([`licash::recovery::signature_locks`]) claims it.
    signature: bool,
}

/// What claims a lock paying her once activated ([`claimant_of`]).
enum Claimant {
    /// The contract of this id.
    By([u8; 32]),
    /// No live contract of hers at its hub.
    NoContract,
    /// Live contracts of hers at its hub, none claiming it: why.
    Nobody(String),
}

/// The contract of hers in `wallet_file` of `seed` on `network` that
/// claims `lock` once activated: of those at its hub protecting notes, not
/// under recovery, of a Base of its keyset valuing a pay branch by its
/// activation, whose checkpoint is no later than its anchor (its claim's
/// chain starts there), and whose forced close her exit plans after its
/// expiry at depth ([`exit::planned_force_at`]), the one planned last.
/// One forced closed or under recovery, not over, claims nothing yet
/// counts as one there: what its hub may keep is not left to it. That the
/// anchor is of the chain is for the caller to check.
fn claimant_of(
    seed: &[u8; 32],
    network: licash::spend::ChainProfile,
    wallet_file: &Path,
    store: &Store,
    lock: &Claimed<'_>,
) -> Result<Claimant> {
    let recovering: HashSet<[u8; 32]> = store.recoveries()?.iter().map(|r| r.id).collect();
    let after = lock.expiry.saturating_add(lock.depth);
    let ctx = Context {
        tip: lock.tip,
        trust: crate::trust(network)?,
    };
    let (mut last, mut why) = (None, Vec::new());
    for c in store.list()? {
        if !c.at(lock.urls) {
            continue;
        }
        let id = crate::hex_id(&c.id);
        // Forced closed, or recovered: what its hub may keep is not left
        // to it.
        if (recovering.contains(&c.id) || c.forced) && !c.over(lock.tip) {
            why.push(format!("contract {id} is being forced closed"));
            continue;
        }
        if !c.live(lock.tip) {
            continue;
        }
        if super::other_mode(network, c.mock, &ctx.trust) {
            super::left_for_its_mode(&c.id, c.mock);
            why.push(format!(
                "contract {id} is of the other mode on regtest: carried on by a process of {}",
                super::mode_of(c.mock)
            ));
            continue;
        }
        let (state, _) = store.state(&c.id)?;
        let opening = Holder::load(&state, seed, &ctx)?.signed()?;
        let parts = opening.base.parts();
        let checkpoint = parts.chain.checkpoint.height();
        if *parts.keyset.id() != lock.keyset {
            why.push(format!("contract {id} is of another keyset"));
            continue;
        }
        if checkpoint > lock.anchor {
            why.push(format!(
                "contract {id}'s checkpoint, block {checkpoint}, is after the lock's, block {}",
                lock.anchor
            ));
            continue;
        }
        if lock.point && !licash::recovery::point_locks(parts.graph.id) {
            why.push(format!(
                "contract {id} reads graph {}, before {} which reads point locks",
                parts.graph.id,
                licash::recovery::POINT_LOCKS_FROM
            ));
            continue;
        }
        if lock.signature && !licash::recovery::signature_locks(parts.graph.id) {
            why.push(format!(
                "contract {id} reads graph {}, before {} which reads signature locks",
                parts.graph.id,
                licash::recovery::SIGNATURE_LOCKS_FROM
            ));
            continue;
        }
        if let Some(amount) = lock.tx {
            let graph = parts.graph.id;
            if !licash::recovery::tx_locks(graph) {
                why.push(format!(
                    "contract {id} reads graph {graph}, before {} which reads transaction locks",
                    licash::recovery::TX_LOCK_FROM
                ));
                continue;
            }
            if Msat::from_sat(u64::from(parts.cap)).is_none_or(|cap| cap < amount) {
                why.push(format!("contract {id}'s cap does not cover {amount}"));
                continue;
            }
        }
        let force_at = exit::planned_force_at(seed, network, wallet_file, &c.id, lock.tip)?;
        if force_at < after {
            why.push(format!(
                "contract {id} is forced closed from block {force_at}, before the lock is owed \
                 at depth, block {after}"
            ));
            continue;
        }
        if last.is_none_or(|(at, _)| force_at > at) {
            last = Some((force_at, c.id));
        }
    }
    Ok(match (last, why.is_empty()) {
        (Some((_, id)), _) => Claimant::By(id),
        (None, true) => Claimant::NoContract,
        (None, false) => Claimant::Nobody(why.join("; ")),
    })
}

/// Reveal the preimage of a lock paying `wallet` for a deposit or a
/// protected invoice only where a contract of hers in `wallet_file` claims
/// it once activated (`claimant_of`), or where none protects notes at
/// its hub ([`Wallet::guard_reveals`]); and the scalar of a point lock only
/// where one of graph 21 or later does ([`Wallet::guard_point_locks`]), and
/// the signature of a signature lock only where one of graph 22 or later does
/// ([`Wallet::guard_signature_locks`]), the others not counted. Their
/// anchors are checked against the chain [`see_chain`] tells the wallet of.
pub fn guard_reveals<T: Transport>(wallet: &Wallet<T>, wallet_file: &Path) {
    let (seed, network) = (wallet.contract_secrets().seed, wallet.network());
    let file = wallet_file.to_path_buf();
    wallet.guard_reveals(Arc::new(move |r: &Revealing<'_>| {
        protection_of(&seed, network, &file, r, false, false).map_err(|e| format!("{e:#}"))
    }));
    let file = wallet_file.to_path_buf();
    wallet.guard_point_locks(Arc::new(move |r: &Revealing<'_>| {
        protection_of(&seed, network, &file, r, true, false).map_err(|e| format!("{e:#}"))
    }));
    let file = wallet_file.to_path_buf();
    wallet.guard_signature_locks(Arc::new(move |r: &Revealing<'_>| {
        protection_of(&seed, network, &file, r, false, true).map_err(|e| format!("{e:#}"))
    }));
}

/// What [`guard_reveals`] answers of lock `r` paying `wallet`, by its
/// contracts in `wallet_file`.
pub fn protection<T: Transport>(
    wallet: &Wallet<T>,
    wallet_file: &Path,
    r: &Revealing<'_>,
) -> Result<Protection> {
    let seed = wallet.contract_secrets().seed;
    protection_of(&seed, wallet.network(), wallet_file, r, false, false)
}

/// What [`guard_reveals`] answers of point lock `r` paying `wallet`: as
/// [`protection`], of the contracts of graph 21 or later alone.
pub fn point_protection<T: Transport>(
    wallet: &Wallet<T>,
    wallet_file: &Path,
    r: &Revealing<'_>,
) -> Result<Protection> {
    let seed = wallet.contract_secrets().seed;
    protection_of(&seed, wallet.network(), wallet_file, r, true, false)
}

fn protection_of(
    seed: &[u8; 32],
    network: licash::spend::ChainProfile,
    wallet_file: &Path,
    r: &Revealing<'_>,
    point: bool,
    signature: bool,
) -> Result<Protection> {
    let Some(store) = Store::existing(wallet_file)? else {
        return Ok(Protection::NoContract);
    };
    let lock = Claimed {
        urls: r.urls,
        keyset: r.keyset,
        anchor: r.anchor.height(),
        expiry: r.expiry,
        depth: r.depth,
        tip: r.tip,
        tx: r.tx,
        point,
        signature,
    };
    Ok(
        match claimant_of(seed, network, wallet_file, &store, &lock)? {
            Claimant::By(_) => Protection::Claimable,
            Claimant::NoContract => Protection::NoContract,
            Claimant::Nobody(why) => Protection::Unclaimable(why),
        },
    )
}

/// Tell `wallet` of `chain`, the application's view of Bitcoin, to check
/// the checkpoints of the locks it reveals preimages of against
/// ([`Wallet::see_checkpoints`]): for as long as it is open.
pub fn see_chain<T: Transport, C: Chain + Send + Sync + 'static>(wallet: &Wallet<T>, chain: C) {
    let chain = Arc::new(chain);
    wallet.see_checkpoints(Arc::new(move |height| {
        let chain = chain.clone();
        Box::pin(async move { chain.checkpoint(height).await })
    }));
}

/// What the locks owed to her that only a forced close may claim are
/// worth, in whole satoshis, by the contract claiming each ([`claimant`]),
/// at `tip`: those unclaimed, activated or still to be before their
/// expiry. Less than a satoshi, they are worth no forced close.
pub(super) fn at_stake<T: Transport>(
    wallet: &Wallet<T>,
    store: &Store,
    wallet_file: &Path,
    tip: u32,
) -> Result<HashMap<[u8; 32], u64>> {
    let mut stake: HashMap<[u8; 32], Msat> = HashMap::new();
    for o in wallet.owed_locks()? {
        if o.claimed || (o.activated_at.is_none() && tip >= o.expiry) {
            continue;
        }
        let Some(id) = claimant(wallet, store, wallet_file, &o, tip)? else {
            continue;
        };
        let Some(claim) = wallet.owed_claim(&o.id, &o.keyset)? else {
            continue;
        };
        let at = stake.entry(id).or_insert(Msat::ZERO);
        *at = at.saturating_add(claim.value);
    }
    // The locks of a transaction's terms, either role, unsettled and
    // unclaimed: none is lost by expiring, as its Pay is owed by default.
    for w in wallet.tx_watches()? {
        if w.claimed {
            continue;
        }
        let Some(id) = claimant_tx(wallet, store, wallet_file, &w, tip)? else {
            continue;
        };
        let at = stake.entry(id).or_insert(Msat::ZERO);
        *at = at.saturating_add(w.value);
    }
    // In the whole satoshis a claim of them is owed.
    Ok(stake
        .into_iter()
        .map(|(id, v)| (id, v.sat_floor()))
        .collect())
}

/// The owed locks of `base`'s keyset, activated at depth by `tip`, whose
/// activation the statement of a claim filed under `base` shows on
/// `chain`: none unless `base` is of a version that values a pay branch
/// by its activation.
pub(super) async fn shown<T: Transport, C: Chain>(
    wallet: &Wallet<T>,
    chain: &C,
    base: &Base,
    tip: u32,
) -> Result<BTreeSet<ProposalId>> {
    let mut shown = BTreeSet::new();
    let parts = base.parts();
    let keyset = *parts.keyset.id();
    let from = parts.chain.checkpoint.height();
    let max = parts.limits.max_transaction_bytes as usize;
    for owed in wallet.owed_locks()? {
        let due = owed.activated_at.zip(Some(owed.depth));
        if owed.claimed
            || owed.keyset != keyset
            || due.is_none_or(|(at, depth)| at.saturating_add(depth) > tip.saturating_add(1))
        {
            continue;
        }
        let Some(claim) = wallet.owed_claim(&owed.id, &keyset)? else {
            continue;
        };
        match verify(chain, &claim, from, max).await {
            Ok(()) => {
                shown.insert(owed.id);
            }
            Err(e) => tracing::warn!(
                lock = %hex::encode(owed.id.as_bytes()),
                "an activation not filed: {e:#}"
            ),
        }
    }
    Ok(shown)
}

/// Check `claim`'s activation as the statement does
/// ([`Activation::verify`]): its anchor a block of `chain` no earlier than
/// `from`, Base's checkpoint, which the claim's chain starts at; its
/// transaction in a block of `chain` after it and before the lock's
/// expiry, buried at the lock's depth, of no more than `max` bytes.
async fn verify<C: Chain>(chain: &C, claim: &LockClaim, from: u32, max: usize) -> Result<()> {
    let (record, witness) = claim.activation.as_ref().context("no activation")?;
    let anchor = witness.anchor.as_ref().context("no anchor")?;
    let SourceWitness::Certified { proposal, .. } = &claim.witness else {
        return Err(anyhow!("not a lock paying her"));
    };
    let terms = proposal.lock().context("a lock of no terms")?.terms();
    let depth = match terms {
        LockTerms::Hash(terms) => terms.depth(),
        LockTerms::Point(terms) => terms.depth(),
        LockTerms::Signature(terms) => terms.depth(),
        LockTerms::Tx(_) => bail!("a transaction lock is not activated by a secret"),
    };
    ensure!(
        anchor.height() >= from,
        "its anchor, block {}, precedes the contract's checkpoint, block {from}",
        anchor.height()
    );
    let ours = (chain.checkpoint(anchor.height()).await).map_err(|e| anyhow!(e))?;
    ensure!(
        ours.commitment() == anchor.commitment(),
        "its anchor is not of the chain"
    );
    // Through the block that buries it at its depth.
    let last = (record.reference.height)
        .saturating_add(depth)
        .saturating_sub(1);
    let mut headers = Vec::new();
    for height in anchor.height() + 1..=last {
        let header = chain.header(height).await.map_err(|e| anyhow!(e))?;
        let bytes: [u8; 80] = (bitcoin::consensus::serialize(&header).try_into())
            .map_err(|_| anyhow!("a header of other than 80 bytes"))?;
        headers.push(bytes);
    }
    let count = headers.len();
    let headers = Headers::verify(ours, &anchor.commitment(), headers, count)?;
    let activation = Activation {
        reference: record.reference,
        inclusion: witness.inclusion.clone(),
    };
    match terms {
        LockTerms::Hash(terms) => activation.verify(&headers, anchor, terms, max),
        LockTerms::Point(terms) => activation.verify_point(&headers, anchor, terms, max),
        LockTerms::Signature(terms) => {
            activation.verify_signature(&headers, anchor, terms, &record.source, max)?;
            return Ok(());
        }
        LockTerms::Tx(_) => bail!("a transaction lock is not activated by a secret"),
    }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_activation_is_bumped_ever_higher_as_its_expiry_nears_half_its_lock_at_most() {
        let rate = FeeRate::from_sat_per_vb_u32(2);
        let (expiry, lead, vsize) = (1_000, 12, 150);
        let at = |tip, value, paid| {
            bump_to(rate, tip, expiry, lead, value, paid, vsize).map(FeeRate::to_sat_per_vb_floor)
        };
        // Made at its rate: not bumped until a quarter of its lead passed,
        // then doubled each quarter, sixteen-fold by its last blocks.
        assert_eq!(at(988, 100_000, 300), None);
        assert_eq!(at(990, 100_000, 300), None);
        assert_eq!(at(991, 100_000, 300), Some(4));
        assert_eq!(at(994, 100_000, 600), Some(8));
        assert_eq!(at(997, 100_000, 1_200), Some(16));
        assert_eq!(at(998, 100_000, 2_400), None);
        // Doubled four times at most.
        assert_eq!(at(1_100, 100_000, 1_200), Some(32));
        // Its fee half the lock's value at most: 1 500 sat, 10 sat/vB.
        assert_eq!(at(997, 3_000, 300), Some(10));
        // Paying that already, or about: not bumped.
        assert_eq!(at(997, 3_000, 1_400), None);
        assert_eq!(at(999, 0, 0), None);
    }

    /// A lock's preimage is revealed with room for its activation's lead
    /// and a round more to make it in.
    #[test]
    fn a_protected_lock_is_revealed_with_room_to_activate_it() {
        assert!(licash_wallet::PROTECTED_MARGIN >= lead() + 3);
    }

    /// A lock paying her is claimable only by a live contract of hers at
    /// its hub, of its keyset, forced closed no earlier than its expiry at
    /// depth; at a hub of no contract
    /// of hers it is trusted to the hub; one being forced closed there
    /// claims nothing, and leaves nothing to trust.
    #[test]
    fn a_lock_paying_her_is_claimable_by_a_live_contract_at_its_hub_outlasting_it() {
        use bitcoin::hashes::Hash as _;
        use licash::chain::Checkpoint;
        use licash::spend::ChainProfile;

        use super::super::store::New;

        let regtest = ChainProfile::Core30DefaultRegtest;
        let dir = tempfile::tempdir().unwrap();
        let file = crate::testing::wallet_file(dir.path());
        let saved = crate::testing::opened();
        let ctx = Context {
            tip: 0,
            trust: crate::trust(regtest).unwrap(),
        };
        let o = Holder::load(&saved.holder, &saved.seed, &ctx)
            .unwrap()
            .signed()
            .unwrap();
        let parts = o.base.parts();
        let (keyset, checkpoint) = (*parts.keyset.id(), parts.chain.checkpoint.clone());
        let tip = checkpoint.height();
        let at = vec!["http://hub.example/".to_owned()];
        let judge = |urls: &[String], keyset, anchor: &Checkpoint, expiry| {
            let r = Revealing {
                urls,
                keyset,
                anchor,
                expiry,
                depth: 1,
                tip,
                tx: None,
            };
            protection_of(&saved.seed, regtest, &file, &r, false, false).unwrap()
        };
        // No contract ever opened: her hub trusted.
        assert_eq!(
            judge(&at, keyset, &checkpoint, tip + 10),
            Protection::NoContract
        );

        let id = o.base.parts().nonce;
        let store = Store::open(&file).unwrap();
        let deposit = o.base.deposit_outpoint();
        store
            .insert(&New {
                id,
                hub: "http://hub.example",
                mock: true,
                deposit: bitcoin::OutPoint {
                    txid: bitcoin::Txid::from_byte_array(deposit.txid),
                    vout: deposit.index,
                },
                value: 60_000,
                price: 23_000,
                cap: parts.cap,
                assert_height: parts.graph.request_height,
                close_height: parts.graph.close_height,
                since: 0,
                state: &saved.holder,
            })
            .unwrap();
        // Still opening: protecting nothing yet.
        assert_eq!(
            judge(&at, keyset, &checkpoint, tip + 10),
            Protection::NoContract
        );
        store.set_fate(&id, super::super::Fate::Live).unwrap();
        let force_at = exit::planned_force_at(&saved.seed, regtest, &file, &id, tip).unwrap();
        assert!(force_at > tip + 2, "forced closed from {force_at}");

        // Owed at depth by its planned forced close: claimed.
        let last = force_at - 1;
        assert_eq!(judge(&at, keyset, &checkpoint, last), Protection::Claimable);
        // A block later, or of another keyset: not. (Its checkpoint is the
        // chain's first block: none is anchored before it.)
        let unclaimable = |p: Protection, why: &str| {
            assert!(
                matches!(&p, Protection::Unclaimable(r) if r.contains(why)),
                "{p:?}, not {why}"
            );
        };
        unclaimable(judge(&at, keyset, &checkpoint, last + 1), "forced closed");
        unclaimable(judge(&at, [0; 32], &checkpoint, last), "another keyset");
        // At another hub: trusted to it.
        let elsewhere = vec!["http://other.example".to_owned()];
        assert_eq!(
            judge(&elsewhere, keyset, &checkpoint, last),
            Protection::NoContract
        );
        // A transaction lock is read by contracts of graph 20 or later: a
        // contract of this earlier graph claims none.
        let tx = Revealing {
            urls: &at,
            keyset,
            anchor: &checkpoint,
            expiry: last,
            depth: 1,
            tip,
            tx: Some(Msat::sats(1)),
        };
        let judged = protection_of(&saved.seed, regtest, &file, &tx, false, false).unwrap();
        unclaimable(judged, "reads graph");
        // A point lock, by graph 21 or later: a contract of this earlier
        // graph claims none.
        let plain = Revealing { tx: None, ..tx };
        let point = protection_of(&saved.seed, regtest, &file, &plain, true, false).unwrap();
        unclaimable(point, "reads point locks");
        // Being forced closed: what the hub keeps is not left to it.
        assert!(store.start_recovery(&id, 1, "requested", b"state").unwrap());
        unclaimable(judge(&at, keyset, &checkpoint, last), "being forced closed");
        // Of a contract that cannot be read: refused, not trusted.
        let unread = [9; 32];
        store
            .insert(&New {
                id: unread,
                hub: "http://other.example",
                mock: true,
                deposit: bitcoin::OutPoint {
                    txid: bitcoin::Txid::all_zeros(),
                    vout: 9,
                },
                value: 60_000,
                price: 23_000,
                cap: 4_096,
                assert_height: tip + 1_000,
                close_height: tip + 2_000,
                since: 0,
                state: b"of a later version",
            })
            .unwrap();
        store.set_fate(&unread, super::super::Fate::Live).unwrap();
        let r = Revealing {
            urls: &elsewhere,
            keyset,
            anchor: &checkpoint,
            expiry: last,
            depth: 1,
            tip,
            tx: None,
        };
        assert!(protection_of(&saved.seed, regtest, &file, &r, false, false).is_err());
    }

    /// A point lock paying her is claimable by a live contract of graph 21 or
    /// later, as a hash lock is by one of any graph; none of an earlier graph
    /// counts, at a hub where it alone protects notes.
    #[test]
    fn a_point_lock_paying_her_is_claimable_only_by_a_contract_of_graph_21_or_later() {
        use bitcoin::hashes::Hash as _;
        use licash::spend::ChainProfile;

        use super::super::store::New;

        let regtest = ChainProfile::Core30DefaultRegtest;
        let at = vec!["http://hub.example/".to_owned()];
        let judged = |saved: &crate::testing::Opened| {
            let dir = tempfile::tempdir().unwrap();
            let file = crate::testing::wallet_file(dir.path());
            let ctx = Context {
                tip: 0,
                trust: crate::trust(regtest).unwrap(),
            };
            let o = Holder::load(&saved.holder, &saved.seed, &ctx)
                .unwrap()
                .signed()
                .unwrap();
            let parts = o.base.parts();
            let id = parts.nonce;
            let store = Store::open(&file).unwrap();
            let deposit = o.base.deposit_outpoint();
            store
                .insert(&New {
                    id,
                    hub: "http://hub.example",
                    mock: true,
                    deposit: bitcoin::OutPoint {
                        txid: bitcoin::Txid::from_byte_array(deposit.txid),
                        vout: deposit.index,
                    },
                    value: 60_000,
                    price: 23_000,
                    cap: parts.cap,
                    assert_height: parts.graph.request_height,
                    close_height: parts.graph.close_height,
                    since: 0,
                    state: &saved.holder,
                })
                .unwrap();
            store.set_fate(&id, super::super::Fate::Live).unwrap();
            let tip = parts.chain.checkpoint.height();
            let last = exit::planned_force_at(&saved.seed, regtest, &file, &id, tip).unwrap() - 1;
            let anchor = parts.chain.checkpoint.clone();
            let r = Revealing {
                urls: &at,
                keyset: *parts.keyset.id(),
                anchor: &anchor,
                expiry: last,
                depth: 1,
                tip,
                tx: None,
            };
            let judge =
                |point| protection_of(&saved.seed, regtest, &file, &r, point, false).unwrap();
            (judge(false), judge(true))
        };
        let (hash, point) = judged(crate::testing::opened_points());
        assert_eq!(hash, Protection::Claimable);
        assert_eq!(point, Protection::Claimable);
        let (hash, point) = judged(crate::testing::opened_wide());
        assert_eq!(hash, Protection::Claimable);
        assert!(
            matches!(&point, Protection::Unclaimable(r) if r.contains("reads point locks")),
            "{point:?}"
        );
    }

    /// A contract of the other mode claims nothing and hides no other: alone
    /// at its hub, the lock is unclaimable there, never trusted to the hub.
    #[test]
    fn a_contract_of_the_other_mode_claims_no_lock_and_stops_no_other() {
        use licash::spend::ChainProfile;

        use super::super::tests::keep_other_mode;

        let regtest = ChainProfile::Core30DefaultRegtest;
        let dir = tempfile::tempdir().unwrap();
        let file = crate::testing::wallet_file(dir.path());
        let saved = crate::testing::opened_slim();
        let ctx = Context {
            tip: 0,
            trust: crate::trust(regtest).unwrap(),
        };
        let o = Holder::load(&saved.holder, &saved.seed, &ctx)
            .unwrap()
            .signed()
            .unwrap();
        let parts = o.base.parts();
        let urls = vec!["http://hub.example/".to_owned()];
        let tip = parts.chain.checkpoint.height();
        let lock = Claimed {
            urls: &urls,
            keyset: *parts.keyset.id(),
            anchor: tip,
            expiry: tip + 1,
            depth: 1,
            tip,
            tx: None,
            point: false,
            signature: false,
        };
        let store = Store::open(&file).unwrap();
        let claimant = || claimant_of(&saved.seed, regtest, &file, &store, &lock).unwrap();
        let theirs = keep_other_mode(&store, "http://hub.example");
        let alone = claimant();
        assert!(
            matches!(&alone, Claimant::Nobody(why) if why.contains(&crate::hex_id(&theirs))
                && why.contains("--contracts-experimental-bls12-381"))
        );
        let mine = super::super::keep_funded(&store, saved, "http://hub.example", 0).unwrap();
        assert!(matches!(claimant(), Claimant::By(id) if id == mine));
    }

    /// A lock of a transaction's terms paying her is a stake of the contract
    /// that claims it, as one of a hash is, while unsettled and unclaimed: so
    /// that it is forced closed, not folded, in time, and only one the
    /// contract's forced close is planned after the lock is owed at depth.
    #[test]
    fn a_lock_of_a_transaction_paying_her_is_a_stake_of_the_contract_claiming_it() {
        use licash::address::Ephemeral;
        use licash::claim::Branch;
        use licash::spend::ChainProfile;
        use licash::spend::{Output, Proposal, TimedLock, TxTerms};

        use super::super::store::New;

        let regtest = ChainProfile::Core30DefaultRegtest;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("wallet.sqlite");
        let wallet = Wallet::create(&file, &[7; 32], regtest, crate::testing::Offline).unwrap();
        let saved = crate::testing::opened_wide();
        assert_eq!(wallet.contract_secrets().seed, saved.seed);
        let ctx = Context {
            tip: 0,
            trust: crate::trust(regtest).unwrap(),
        };
        let o = Holder::load(&saved.holder, &saved.seed, &ctx)
            .unwrap()
            .signed()
            .unwrap();
        let parts = o.base.parts();
        let (keyset, anchor) = (parts.keyset.clone(), parts.chain.checkpoint.clone());
        let tip = anchor.height();
        let store = Store::open(&file).unwrap();
        let id = parts.nonce;
        let deposit = o.base.deposit_outpoint();
        store
            .insert(&New {
                id,
                hub: "http://hub.example",
                mock: true,
                deposit: bitcoin::OutPoint {
                    txid: bitcoin::Txid::from_byte_array(deposit.txid),
                    vout: deposit.index,
                },
                value: 60_000,
                price: 23_000,
                cap: parts.cap,
                assert_height: parts.graph.request_height,
                close_height: parts.graph.close_height,
                since: 0,
                state: &saved.holder,
            })
            .unwrap();
        store.set_fate(&id, super::super::Fate::Live).unwrap();
        let force_at = exit::planned_force_at(&saved.seed, regtest, &file, &id, tip).unwrap();
        assert!(force_at > tip + 4, "forced closed from {force_at}");

        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute(
            "INSERT INTO hubs (id, info, updated_at) VALUES (1, '{}', 0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO hub_urls (url, hub) VALUES ('http://hub.example', 1)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO keysets (id, hub, bytes) VALUES (?1, 1, ?2)",
            rusqlite::params![keyset.id(), keyset.to_bytes()],
        )
        .unwrap();
        // A lock of 5 sat to her, expiring at `expiry`, at depth 1.
        let lock = |expiry: u32, tag: u8| {
            let e = Ephemeral::random();
            let me = wallet.address();
            let payer = licash::address::OwnerKeys::from_seed(&[9; 32]).unwrap();
            let out = |d: &licash::note::Derivation| Output::from_derivation(&keyset, d).unwrap();
            let pay = e.derive(&me, Msat::sats(5), Branch::Pay, 0).unwrap();
            let refund = e
                .derive(&payer.address(), Msat::sats(5), Branch::Refund, 0)
                .unwrap();
            let input = e
                .derive(&payer.address(), Msat::sats(5), Branch::Pay, 1)
                .unwrap();
            let terms =
                TxTerms::new(regtest, anchor.commitment(), 0, expiry, 1, [tag; 32]).unwrap();
            let timed = TimedLock::new(terms, vec![out(&refund)], Msat::ZERO).unwrap();
            let proposal = Proposal::new(
                &keyset,
                vec![input.message().clone()],
                e.public(),
                vec![out(&pay)],
                Msat::ZERO,
                Some(timed),
            )
            .unwrap();
            db.execute(
                "INSERT INTO owed_tx_locks (id, hub, keyset, proposal, certificate, signatures,
                    anchor, tx_bytes, txid, amount, start_height, expiry_height, depth, created_at)
                 VALUES (?1, 1, ?2, ?3, x'00', x'', ?4, x'00', ?5, 5000, 0, ?6, 1, 0)",
                rusqlite::params![
                    proposal.id().as_bytes(),
                    keyset.id(),
                    proposal.commitment_bytes(),
                    anchor.to_bytes(),
                    [tag; 32],
                    expiry
                ],
            )
            .unwrap();
            proposal.id()
        };
        let stake = |wallet: &Wallet<crate::testing::Offline>| {
            at_stake(wallet, &store, &file, tip).unwrap()
        };
        assert!(stake(&wallet).is_empty());
        // Owed at depth before the contract's forced close is planned: its
        // stake.
        let timely = lock(force_at - 3, 1);
        assert_eq!(stake(&wallet).get(&id), Some(&5));
        // One owed only after it is no stake: not claimed by this contract.
        lock(force_at, 2);
        assert_eq!(stake(&wallet).get(&id), Some(&5));
        // Claimed by a recovery, or settled by its hub: no longer one.
        db.execute(
            "UPDATE owed_tx_locks SET claimed_by = ?2 WHERE id = ?1",
            rusqlite::params![timely.as_bytes(), [1u8; 32]],
        )
        .unwrap();
        assert!(stake(&wallet).is_empty());
        db.execute(
            "UPDATE owed_tx_locks SET claimed_by = NULL, settled = 'pay' WHERE id = ?1",
            rusqlite::params![timely.as_bytes()],
        )
        .unwrap();
        assert!(stake(&wallet).is_empty());
    }
}
