//! Deposits on Bitcoin through a swap provider ([`swaps::Deposits`]): a
//! coin hash-locked to the provider under the wallet's hash, paid on with a
//! lock of the provider's notes at the hub, which the wallet claims with
//! the preimage, as a hub's own deposit. The provider looks for no coin:
//! the wallet finds the payment in the blocks it follows and tells the
//! provider of it once deep enough ([`Wallet::follow_deposits_through`]),
//! which checks it there before it locks. The provider is asked to lock to
//! a one-time address of the wallet's, one for each deposit, never the
//! address it reuses (`receive_owners`).
//!
//! Recorded as the hub's deposits are, their payment refunded alike after
//! the timeout ([`Wallet::deposits_to_refund`]), and the provider each was
//! asked of kept beside them, in a table made when the first is asked: a
//! file whose wallet never asked one has none, and holds no such deposit.
//! Their preimage and refund key are drawn at random, as the provider knows
//! no deposit by its refund key: a wallet that lost its file can neither
//! find one again nor take its coin back, so a deposit is paid only from
//! this wallet's file, and its notes claimed within the blocks after.

use std::sync::PoisonError;

use bitcoin::{hashes::Hash, secp256k1::XOnlyPublicKey, OutPoint, Txid};
use licash::{amount::Msat, spend::lock_hash};
use licash_api::{
    swaps::{self, DepositRequest},
    Code, Depositing, Funding, Hex, ReceiveState, ReceiveStatus,
};
use licash_onchain::deposit::Htlc;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension};

use crate::{
    deposits::{keep_terms, random_key, x_only, TIP_MARGIN},
    hub_url, invalid,
    market::{self, Outcome, ProviderKind},
    now,
    payouts::checked_block,
    sql, unavailable, Blocks, Deposit, Error, Transport, Wallet,
};

/// The most blocks kept as looked in for deposits' payments
/// ([`Wallet::find_deposit_payments`]).
const LOOKED_MOST: usize = 4096;

/// The component of the providers deposits were asked of, and its version.
const VIA_COMPONENT: &str = "deposit_providers";
const VIA_VERSION: i64 = 1;
const VIA_SCHEMA: &str = "
-- The swap provider asked for a deposit in place of its hub, by the
-- deposit's hash: its payment is looked for from block `from_height`, at
-- `depth` confirmations, as the provider asks.
CREATE TABLE deposit_providers (
    hash BLOB PRIMARY KEY REFERENCES deposits (hash),
    provider TEXT NOT NULL,
    from_height INTEGER NOT NULL,
    depth INTEGER NOT NULL CHECK (depth > 0)
) STRICT;
";

/// A deposit's provider, as recorded.
pub(crate) struct Via {
    pub(crate) provider: String,
    from_height: u32,
    depth: u32,
}

/// Whether the file keeps the providers of deposits: none if its wallet
/// never asked one.
pub(crate) fn kept(c: &rusqlite::Connection) -> Result<bool, Error> {
    let version = licash_store::component_version(c, VIA_COMPONENT)
        .map_err(|e| Error::Setup(e.to_string()))?;
    Ok(version.is_some())
}

/// The provider the deposit of `hash` was asked of, if one was.
pub(crate) fn via(c: &rusqlite::Connection, hash: &[u8; 32]) -> Result<Option<Via>, Error> {
    if !kept(c)? {
        return Ok(None);
    }
    Ok(c.query_row(
        "SELECT provider, from_height, depth FROM deposit_providers WHERE hash = ?1",
        [hash],
        |r| {
            Ok(Via {
                provider: r.get(0)?,
                from_height: r.get(1)?,
                depth: r.get(2)?,
            })
        },
    )
    .optional()?)
}

/// What a swap provider takes for a deposit on Bitcoin at a hub
/// ([`Wallet::deposit_offer`]).
#[derive(Clone, Debug)]
pub struct DepositOffer {
    pub info: swaps::Info,
    pub terms: swaps::Deposits,
    /// The most it locks there now: its terms, and what it holds there.
    pub max: u64,
}

impl<T: Transport> Wallet<T> {
    /// Whether the deposit under `hash`, never locked to, was asked
    /// before a provider forgets the deposits canceled unlocked
    /// ([`swaps::FORGOTTEN_AFTER`]).
    fn deposit_forgotten(&self, hash: &[u8; 32]) -> Result<bool, Error> {
        let before = now().saturating_sub(swaps::FORGOTTEN_AFTER);
        self.store.read(|c| {
            Ok(c.prepare(
                "SELECT 1 FROM deposits WHERE hash = ?1 AND lock IS NULL AND created_at < ?2",
            )?
            .exists(params![hash, before])?)
        })
    }

    /// What the provider at `provider` takes for a deposit on Bitcoin at
    /// the hub at `hub`, trusted: refused if it takes none, or none there
    /// now.
    pub async fn deposit_offer(&self, provider: &str, hub: &str) -> Result<DepositOffer, Error> {
        let provider = hub_url(provider)?;
        let url = hub_url(hub)?;
        let (_, hub_info) = self.hub(&url)?;
        self.not_disputed(&url, &hub_info)?;
        let judge = |info: &swaps::Info| {
            self.witnessed(&url, &hub_info, info, &provider)?;
            let terms = info.deposits.ok_or_else(|| {
                Error::Invalid(format!("provider {provider} takes no deposits on Bitcoin"))
            })?;
            let max = match info.hub(&hub_info.address) {
                Some(at) => terms.max.min(at.max.sat_floor()),
                None => 0,
            };
            if max < terms.min {
                return Err(Error::Invalid(format!(
                    "provider {provider} takes no deposits on Bitcoin at hub {url} now"
                )));
            }
            Ok((terms, max))
        };
        let (info, (terms, max)) = self.quoted_terms(&provider, judge).await?;
        Ok(DepositOffer { info, terms, max })
    }

    /// Ask the provider at `provider` for a deposit on Bitcoin locking
    /// notes worth `amount` to this wallet at the hub at `url`: where to
    /// pay, and how much, its fee and its claim's miners on top. The
    /// provider sees the amount and a one-time address of the wallet's,
    /// never the one it reuses.
    /// [`Wallet::follow_deposits_through`] tells it of the payment once
    /// deep enough, and claims the notes it locks.
    pub async fn deposit_through(
        &self,
        provider: &str,
        url: &str,
        amount: u64,
    ) -> Result<Deposit, Error> {
        let provider = hub_url(provider)?;
        let url = hub_url(url)?;
        self.not_visited(&url)?;
        let (hub, info) = self.refresh_info(&url).await?;
        let offer = self.deposit_offer(&provider, &url).await?;
        if amount < offer.terms.min || amount > offer.max {
            return Err(Error::Invalid(format!(
                "provider {provider} takes deposits of {} to {} at hub {url}",
                offer.terms.min, offer.max
            )));
        }
        let height = (info.locks.as_ref().map(|l| l.height))
            .ok_or_else(|| Error::Invalid(format!("hub {url} follows no chain")))?;
        let pays = offer.terms.pays(amount);
        let mut preimage = [0; 32];
        OsRng.fill_bytes(&mut preimage);
        let refund = random_key();
        let hash = lock_hash(&preimage);
        // A payment confirms after the tip the provider saw, which the
        // hub's may trail.
        let from = height.saturating_sub(TIP_MARGIN);
        let depth = offer.terms.depth.max(1);
        self.store.write(|tx| {
            licash_store::component_in(tx, VIA_COMPONENT, VIA_VERSION, VIA_SCHEMA)
                .map_err(|e| Error::Setup(e.to_string()))?;
            // A one-time address, its number kept with the row the body is
            // stored in: asked again, the provider is sent this one.
            let body = DepositRequest {
                hub: info.address,
                address: self.address_for_request(tx, &hash)?,
                amount,
                hash: Hex(hash.to_vec()),
                refund: Hex(x_only(&refund).serialize().to_vec()),
            };
            let body = serde_json::to_string(&body).map_err(invalid)?;
            tx.execute(
                "INSERT INTO deposits
                     (hash, hub, preimage, refund_key, amount, pays, body, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    hash,
                    hub,
                    preimage,
                    refund.secret_bytes(),
                    sql(amount)?,
                    sql(pays)?,
                    body,
                    now()
                ],
            )?;
            tx.execute(
                "INSERT INTO deposit_providers (hash, provider, from_height, depth)
                 VALUES (?1, ?2, ?3, ?4)",
                params![hash, provider, from, depth],
            )?;
            Ok(())
        })?;
        tracing::info!(hash = %hex::encode(hash), %url, %provider, %amount, "asking a provider for a deposit");
        self.advance_deposit(&hash).await
    }

    /// Take every deposit asked of a provider and under way on, `chain`
    /// the application's view of Bitcoin: look there for its payment, tell
    /// the provider of it once deep enough, and claim the notes it locks.
    /// Where each stands, and why those still under way wait.
    pub async fn follow_deposits_through(
        &self,
        chain: &impl Blocks,
    ) -> Result<(Vec<Deposit>, Vec<(String, String)>), Error> {
        let (mut followed, mut pending) = (Vec::new(), self.find_deposit_payments(chain).await?);
        for hash in self.open_deposits()? {
            if self.store.read(|c| via(c, &hash))?.is_none() {
                continue;
            }
            match self.advance_deposit(&hash).await {
                Ok(deposit) => followed.push(deposit),
                Err(Error::Pending { id, reason }) => {
                    pending.push((id, reason));
                    followed.push(self.deposit_record(&hash)?);
                }
                Err(Error::Unprotected { .. }) => followed.push(self.deposit_record(&hash)?),
                Err(e) => return Err(e),
            }
        }
        Ok((followed, pending))
    }

    /// Look in `chain`, the application's view of Bitcoin, for the payments
    /// of the deposits asked of a provider and under way, recorded as
    /// found, for [`Wallet::resume`] to tell their provider of: why those
    /// whose payment could not be looked for wait.
    pub async fn find_deposit_payments(
        &self,
        chain: &impl Blocks,
    ) -> Result<Vec<(String, String)>, Error> {
        let mut pending = Vec::new();
        let tip = chain.height().await.map_err(Error::Chain)?;
        self.saw_tip(tip);
        for hash in self.open_deposits()? {
            let Some(via) = self.store.read(|c| via(c, &hash))? else {
                continue;
            };
            if let Err(e) = self.find_deposit_payment(&hash, &via, chain, tip).await {
                pending.push((hex::encode(hash), e.to_string()));
            }
        }
        Ok(pending)
    }

    /// Look in `chain`, whose tip is `tip`, for the payment of the deposit
    /// of `hash`, asked of a provider as `via` says, unless one was found:
    /// an output paying its address exactly what it asks, confirmed by its
    /// `fund_by` at the depth the provider asks, recorded once found.
    async fn find_deposit_payment(
        &self,
        hash: &[u8; 32],
        via: &Via,
        chain: &impl Blocks,
        tip: u32,
    ) -> Result<(), Error> {
        type Row = (Option<String>, Option<u32>, i64, bool);
        let (address, fund_by, pays, found): Row = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT t.address, t.fund_by_height, d.pays,
                    d.lock IS NOT NULL
                        OR EXISTS (SELECT 1 FROM deposit_fundings f WHERE f.hash = d.hash)
                 FROM deposits d LEFT JOIN deposit_terms t ON t.hash = d.hash
                 WHERE d.hash = ?1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?)
        })?;
        let (Some(address), Some(fund_by), false) = (address, fund_by, found) else {
            return Ok(());
        };
        let network = licash_onchain::network(self.network());
        let script = address
            .parse::<bitcoin::Address<bitcoin::address::NetworkUnchecked>>()
            .map_err(invalid)?
            .require_network(network)
            .map_err(invalid)?
            .script_pubkey();
        let Some(deep) = tip.checked_add(1).and_then(|t| t.checked_sub(via.depth)) else {
            return Ok(());
        };
        for height in via.from_height..=fund_by.min(deep) {
            let block_hash = chain.hash(height).await.map_err(Error::Chain)?;
            if self.looked_in(hash, &block_hash) {
                continue;
            }
            let matched = match chain.filter(&block_hash).await.map_err(Error::Chain)? {
                None => true,
                Some(filter) => licash_blockdn::matches_any(
                    &filter,
                    &block_hash,
                    std::iter::once(script.as_bytes()),
                )
                .map_err(|e| Error::Chain(format!("the filter of block {block_hash}: {e}")))?,
            };
            if !matched {
                self.looked_in_none(hash, block_hash);
                continue;
            }
            let block = checked_block(chain, &block_hash).await?;
            let paid = block.txdata.iter().find_map(|tx| {
                let vout = tx
                    .output
                    .iter()
                    .position(|o| o.script_pubkey == script && o.value.to_sat() == pays as u64)?;
                Some(OutPoint::new(tx.compute_txid(), vout as u32))
            });
            if let Some(coin) = paid {
                self.store.write(|tx| {
                    tx.execute(
                        "INSERT INTO deposit_fundings (hash, txid, vout, height)
                         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (hash) DO NOTHING",
                        params![hash, coin.txid.to_byte_array(), coin.vout, height],
                    )?;
                    Ok(())
                })?;
                tracing::info!(hash = %hex::encode(hash), %coin, height, "deposit's payment found");
                return Ok(());
            }
            self.looked_in_none(hash, block_hash);
        }
        Ok(())
    }

    /// Whether the block of `block_hash` was looked in for the payment of
    /// the deposit of `hash`, none found.
    fn looked_in(&self, hash: &[u8; 32], block_hash: &bitcoin::BlockHash) -> bool {
        let looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        looked.contains(&(*hash, *block_hash))
    }

    /// Keep that the block of `block_hash` held no payment of the deposit
    /// of `hash`, until [`LOOKED_MOST`] are kept: then forget them all, to
    /// look again.
    fn looked_in_none(&self, hash: &[u8; 32], block_hash: bitcoin::BlockHash) {
        let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        if looked.len() >= LOOKED_MOST {
            looked.clear();
        }
        looked.insert((*hash, block_hash));
    }

    /// [`Wallet::advance_deposit`] of the deposit of `hash` asked of a
    /// provider, paying at the hub at `url`: of `preimage`, taken back
    /// with `refund`, locking `amount` for a payment of `pays`; `body`
    /// what it asks the provider, `answered` once the provider's terms are
    /// kept.
    pub(crate) async fn advance_deposit_via(
        &self,
        hash: &[u8; 32],
        (url, via): (&str, &Via),
        (preimage, refund, (amount, pays)): ([u8; 32], &bitcoin::secp256k1::SecretKey, (u64, u64)),
        body: &str,
        answered: bool,
    ) -> Result<(), Error> {
        let provider = via.provider.as_str();
        if !answered {
            let body: DepositRequest = serde_json::from_str(body).map_err(invalid)?;
            let asked = self
                .post::<Depositing>(provider, swaps::DEPOSITS, &body)
                .await;
            let terms = match asked {
                Ok(terms) => terms,
                // Refused before the provider named an address.
                Err(Error::Refused { problem, .. }) => {
                    let reason = format!("refused: {problem}");
                    let blame = Some((provider, Outcome::Declined));
                    return self.cancel_deposit_by(hash, &reason, blame);
                }
                Err(e) => return Err(e),
            };
            let htlc = match self
                .check_terms_via(url, provider, hash, refund, pays, &terms)
                .await
            {
                Ok(htlc) => htlc,
                // Terms of the provider's that are wrong (it is named first):
                // nothing is paid. Any other refusal is of the hub's say.
                Err(Error::Invalid(reason)) => {
                    let blame = reason
                        .starts_with("provider ")
                        .then_some((provider, Outcome::Declined));
                    return self.cancel_deposit_by(hash, &reason, blame);
                }
                Err(e) => return Err(e),
            };
            // Nothing is kept of terms refused: the deposit moved nothing.
            if let Err(e) = self.protected_to(url, terms.timeout.saturating_add(via.depth)) {
                if matches!(e, Error::Unprotected { .. }) {
                    self.cancel_deposit(hash, &e.to_string())?;
                }
                return Err(e);
            }
            let network = licash_onchain::network(self.network());
            self.store
                .write(|tx| keep_terms(tx, hash, &htlc, &terms, network))?;
            let (address, pays) = (&terms.address, terms.amount);
            tracing::info!(hash = %hex::encode(hash), %provider, %address, %pays, "deposit terms");
        }
        type Told = (Option<[u8; 32]>, Option<u32>, Option<u32>, bool);
        let (txid, vout, height, locked): Told = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT f.txid, f.vout, f.height, d.lock IS NOT NULL
                 FROM deposits d LEFT JOIN deposit_fundings f ON f.hash = d.hash
                 WHERE d.hash = ?1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?)
        })?;
        let path = swaps::deposit_state(hash);
        let status: ReceiveStatus = match (txid, vout, height, locked) {
            (Some(txid), Some(vout), Some(height), false) => {
                let funding = Funding {
                    txid: Txid::from_byte_array(txid).to_string(),
                    vout,
                    height,
                };
                match self.post::<ReceiveStatus>(provider, &path, &funding).await {
                    Ok(status) => status,
                    // Not found where the wallet found it, as after a
                    // reorganization, or not deep enough yet where the
                    // provider looks: looked for again.
                    Err(Error::Refused { problem, .. }) if problem.code == Code::Invalid => {
                        self.store.write(|tx| {
                            tx.execute("DELETE FROM deposit_fundings WHERE hash = ?1", [hash])?;
                            Ok(())
                        })?;
                        return Err(unavailable(provider, problem));
                    }
                    // Paid too late, say: its coin is the payer's after
                    // its timeout.
                    Err(Error::Refused { problem, .. }) => {
                        return self
                            .cancel_deposit(hash, &format!("its payment refused: {problem}"));
                    }
                    Err(e) => return Err(e),
                }
            }
            (txid, ..) => match self.get(provider, &path).await {
                // Never told paid, and older than a provider keeps a
                // deposit canceled so: one it knows not is one it forgot.
                Err(Error::Refused { problem, .. })
                    if problem.code == Code::UnknownLock
                        && txid.is_none()
                        && !locked
                        && self.deposit_forgotten(hash)? =>
                {
                    return self.cancel_deposit_by(
                        hash,
                        "forgotten by its provider, never paid",
                        None,
                    );
                }
                status => status?,
            },
        };
        let lock = status.lock().map_err(|p| unavailable(provider, p))?;
        let lock = match (status.state, lock) {
            (ReceiveState::Open, _) | (ReceiveState::Unknown, None) => return Ok(()),
            // Failed if it was paid: a provider cancels the unpaid as they expire.
            (ReceiveState::Canceled, _) => {
                let blame = txid.map(|_| (provider, Outcome::Failed));
                return self.cancel_deposit_by(hash, "canceled by its provider", blame);
            }
            (_, None) => return Err(unavailable(provider, "a deposit locked to no lock")),
            (_, Some(lock)) => lock,
        };
        self.store.write(|tx| {
            tx.execute(
                "UPDATE deposits SET lock = ?2 WHERE hash = ?1",
                params![hash, lock.as_bytes()],
            )?;
            Ok(())
        })?;
        // As a hub's deposit: the preimage revealed only as her contracts
        // at the hub allow ([`Wallet::guard_reveals`]).
        let lock = hex::encode(lock.as_bytes());
        let least = Msat::from_sat(amount).unwrap_or(Msat::MAX);
        let owner = self.owner_of_request(hash)?;
        let claimed = match self.tip()? {
            Some(_) => {
                self.claim_protected(url, &lock, &preimage, least, owner)
                    .await
            }
            None => self.claim_paying(url, &lock, &preimage, least, owner).await,
        };
        match claimed {
            Ok(_) | Err(Error::AlreadyReceived) => {}
            // Its lock is no good, paid for: refunded, too late, or paying less.
            Err(Error::Invalid(reason)) => {
                let blame = Some((provider, Outcome::Failed));
                return self.cancel_deposit_by(hash, &reason, blame);
            }
            Err(Error::PaysNothing) => {
                let blame = Some((provider, Outcome::Failed));
                return self.cancel_deposit_by(hash, "its lock pays this wallet nothing", blame);
            }
            Err(e) => return Err(e),
        }
        self.store.write(|tx| {
            let done = tx.execute(
                "UPDATE deposits SET done_at = ?2 WHERE hash = ?1 AND done_at IS NULL",
                params![hash, now()],
            )?;
            if done == 1 {
                let kind = ProviderKind::Deposit;
                market::record(tx, kind, provider, Outcome::Done, now())?;
            }
            Ok(())
        })?;
        tracing::info!(hash = %hex::encode(hash), %url, %provider, %amount, "deposit received");
        let cosigns =
            |info: &swaps::Info| Ok(info.features.iter().any(|f| f == swaps::FEATURE_COSIGN));
        match self.quoted_terms(provider, cosigns).await {
            Ok((_, true)) => {
                let paths = (swaps::deposit_cosign(hash), swaps::deposit_sweep(hash));
                self.cosign_deposit_claim(hash, provider, paths).await;
            }
            Ok((_, false)) => {}
            Err(e) => tracing::info!(%provider, "no terms to cosign a deposit's claim: {e}"),
        }
        Ok(())
    }

    /// The deposit `terms` the provider at `provider` answers for `hash`,
    /// for a payment of `pays` to lock notes at the hub at `url`: its
    /// address that of the provider's claim and the wallet's `refund`, its
    /// amount the payment asked, its timeout no later than the provider
    /// promises from the hub's tip. Other terms get nothing paid to them:
    /// the deposit is canceled unpaid.
    async fn check_terms_via(
        &self,
        url: &str,
        provider: &str,
        hash: &[u8; 32],
        refund: &bitcoin::secp256k1::SecretKey,
        pays: u64,
        terms: &Depositing,
    ) -> Result<Htlc, Error> {
        // Asked at once, each a round trip over Tor; failed as when asked
        // in turn, the hub's failure first.
        let (said, info) = crate::both(self.refresh_info(url), self.fresh_terms(provider)).await;
        let (_, hub_info) = said?;
        let info = info?;
        let wrong =
            |why: String| Error::Invalid(format!("provider {provider} answered a deposit {why}"));
        let deposits = info
            .deposits
            .ok_or_else(|| wrong("but takes none".into()))?;
        let height = (hub_info.locks.as_ref().map(|l| l.height))
            .ok_or_else(|| Error::Invalid(format!("hub {url} follows no chain")))?;
        let claim = XOnlyPublicKey::from_slice(&terms.claim.0)
            .map_err(|_| wrong("claimed by no key".into()))?;
        let htlc = Htlc {
            hash: *hash,
            claim,
            refund: x_only(refund),
            timeout: terms.timeout,
            sized: false,
        };
        let network = licash_onchain::network(self.network());
        let address = terms
            .address
            .parse::<bitcoin::Address<bitcoin::address::NetworkUnchecked>>()
            .ok()
            .and_then(|a| a.require_network(network).ok());
        if address.is_none_or(|a| a.script_pubkey() != htlc.script_pubkey()) {
            return Err(wrong(format!("at {}, not its terms", terms.address)));
        }
        if terms.amount != pays {
            return Err(wrong(format!("of {} for {pays}", terms.amount)));
        }
        let latest = height
            .saturating_add(deposits.timeout)
            .saturating_add(TIP_MARGIN);
        if terms.timeout > latest || terms.fund_by.saturating_add(deposits.depth) > terms.timeout {
            return Err(wrong(format!(
                "timing out at block {}, paid by {}",
                terms.timeout, terms.fund_by
            )));
        }
        Ok(htlc)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use bitcoin::{
        absolute::LockTime,
        block::{Header, Version},
        pow::CompactTarget,
        script::PushBytesBuf,
        transaction, Amount, Block, BlockHash, ScriptBuf, Sequence, Transaction, TxIn,
        TxMerkleNode, TxOut, Witness,
    };
    use licash::spend::ChainProfile;

    use super::*;
    use crate::Response;

    const PAYS: u64 = 50_000;
    const HASH: [u8; 32] = [3; 32];

    struct Offline;

    impl Transport for Offline {
        async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
            Err("offline".into())
        }
    }

    /// A chain without filters, as an Esplora's, counting the blocks
    /// fetched.
    #[derive(Default)]
    struct Chain {
        blocks: Mutex<Vec<Block>>,
        fetched: Mutex<Vec<BlockHash>>,
    }

    impl Chain {
        /// A block at the end of the chain, `time` telling it from
        /// another at its height, paying `pays` to `script` if it is given.
        fn block(height: u32, time: u32, script: Option<&ScriptBuf>) -> Block {
            let mut tag = PushBytesBuf::new();
            tag.extend_from_slice(&time.to_le_bytes()).unwrap();
            let tx = Transaction {
                version: transaction::Version::TWO,
                lock_time: LockTime::ZERO,
                input: vec![TxIn {
                    previous_output: bitcoin::OutPoint::new(Txid::all_zeros(), height),
                    script_sig: ScriptBuf::new(),
                    sequence: Sequence::MAX,
                    witness: Witness::new(),
                }],
                output: vec![match script {
                    Some(script) => TxOut {
                        value: Amount::from_sat(PAYS),
                        script_pubkey: script.clone(),
                    },
                    None => TxOut {
                        value: Amount::from_sat(1_000),
                        script_pubkey: ScriptBuf::new_op_return(&tag),
                    },
                }],
            };
            let mut block = Block {
                header: Header {
                    version: Version::TWO,
                    prev_blockhash: BlockHash::all_zeros(),
                    merkle_root: TxMerkleNode::all_zeros(),
                    time,
                    bits: CompactTarget::from_consensus(0x207f_ffff),
                    nonce: 0,
                },
                txdata: vec![tx],
            };
            block.header.merkle_root = block.compute_merkle_root().unwrap();
            block
        }

        fn mine(&self, count: u32, time: u32, script: Option<&ScriptBuf>) {
            let mut blocks = self.blocks.lock().unwrap();
            for _ in 0..count {
                let height = blocks.len() as u32;
                blocks.push(Self::block(height, time, script));
            }
        }

        fn fetched(&self) -> usize {
            std::mem::take(&mut *self.fetched.lock().unwrap()).len()
        }
    }

    impl Blocks for Chain {
        async fn height(&self) -> Result<u32, String> {
            Ok(self.blocks.lock().unwrap().len() as u32 - 1)
        }

        async fn hash(&self, height: u32) -> Result<BlockHash, String> {
            let blocks = self.blocks.lock().unwrap();
            Ok(blocks.get(height as usize).ok_or("no block")?.block_hash())
        }

        async fn filter(&self, _: &BlockHash) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }

        async fn block(&self, hash: &BlockHash) -> Result<Block, String> {
            let blocks = self.blocks.lock().unwrap();
            let block = blocks.iter().find(|b| b.block_hash() == *hash);
            self.fetched.lock().unwrap().push(*hash);
            block.cloned().ok_or_else(|| "no block".into())
        }
    }

    /// A wallet with a deposit asked of a provider, paid at `address`
    /// by block 10, looked for from block 2 at depth 1.
    fn wallet_with_deposit(dir: &tempfile::TempDir, address: &str) -> Wallet<Offline> {
        let path = dir.path().join("w.sqlite");
        let wallet =
            Wallet::create(&path, &[1; 32], ChainProfile::Core30DefaultRegtest, Offline).unwrap();
        wallet
            .store
            .write(|tx| {
                licash_store::component_in(tx, VIA_COMPONENT, VIA_VERSION, VIA_SCHEMA).unwrap();
                tx.execute(
                    "INSERT INTO hubs (id, info, updated_at) VALUES (1, '{}', 0)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO deposits
                         (hash, hub, preimage, refund_key, amount, pays, body, created_at)
                     VALUES (?1, 1, ?2, ?2, 1, ?3, '{}', 0)",
                    params![HASH, [4u8; 32], PAYS as i64],
                )?;
                tx.execute(
                    "INSERT INTO deposit_terms
                         (hash, claim_key, timeout_height, address, fund_by_height)
                     VALUES (?1, ?2, 100, ?3, 10)",
                    params![HASH, [5u8; 32], address],
                )?;
                tx.execute(
                    "INSERT INTO deposit_providers (hash, provider, from_height, depth)
                     VALUES (?1, 'https://provider.test', 2, 1)",
                    [HASH],
                )?;
                Ok(())
            })
            .unwrap();
        wallet
    }

    fn found(wallet: &Wallet<Offline>) -> Vec<u32> {
        wallet
            .store
            .read(|c| {
                let mut stmt = c.prepare("SELECT height FROM deposit_fundings")?;
                let rows = stmt.query_map([], |r| r.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_block_looked_in_for_a_deposits_payment_is_not_read_again_unless_replaced() {
        let script = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::from_byte_array([9; 20]));
        let address = bitcoin::Address::from_script(&script, bitcoin::Network::Regtest).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet_with_deposit(&dir, &address.to_string());
        let chain = Chain::default();
        chain.mine(9, 0, None);
        // Blocks 2 to 8 are the window: each read once over two rounds.
        assert!(wallet
            .find_deposit_payments(&chain)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(chain.fetched(), 7);
        assert!(wallet
            .find_deposit_payments(&chain)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(chain.fetched(), 0);
        assert!(found(&wallet).is_empty());

        // Another block at height 6, as after a reorganization: looked in.
        chain.blocks.lock().unwrap()[6] = Chain::block(6, 1, None);
        wallet.find_deposit_payments(&chain).await.unwrap();
        assert_eq!(chain.fetched(), 1);
        wallet.find_deposit_payments(&chain).await.unwrap();
        assert_eq!(chain.fetched(), 0);

        // A payment in a later block: only that block is read.
        chain.mine(1, 2, Some(&script));
        wallet.find_deposit_payments(&chain).await.unwrap();
        assert_eq!(chain.fetched(), 1);
        assert_eq!(found(&wallet), vec![9]);
    }
}
