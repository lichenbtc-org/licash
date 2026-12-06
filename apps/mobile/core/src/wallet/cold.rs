//! Cold storage: notes withdrawn now and then to an external wallet by its
//! extended public key, never to an address twice, and what it holds,
//! looked for in the light client's blocks ([`licash_wallet::Cold`]).
//!
//! What it is shown as, how its coins are looked for and when a withdrawal
//! is within its fee limit are over the SDK's wallet on any transport, for
//! the browser's to share; the wallet's calls, and how a withdrawal is
//! paid out, are native.

use licash_wallet::{Blocks, Msat, Transport};

#[cfg(feature = "native")]
use std::sync::Arc;

#[cfg(feature = "native")]
use licash_wallet::{ColdRules, ColdScript};

#[cfg(feature = "native")]
use super::{Chain, Wallet};
#[cfg(feature = "native")]
use crate::ChainSource;
use crate::LicashError;

/// Blocks looked in for cold storage's coins at a time.
pub const BATCH: u32 = 1_000;

/// Cold storage, as configured and last looked for.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ColdStorage {
    /// The extended public key, as given.
    pub key: String,
    /// Its addresses' kind: "wpkh" (native segwit) or "tr" (taproot).
    pub script: String,
    /// The notes held, in sat, past which a withdrawal is due.
    pub threshold: u64,
    /// The notes kept, in sat, when withdrawing.
    pub keep: u64,
    /// The most a withdrawal may cost, in percent of it.
    pub max_fee_percent: f64,
    /// The first block looked in.
    pub birthday: u32,
    /// The last block looked in, if any yet.
    pub scanned: Option<u32>,
    /// What it holds in the blocks looked in, in sat.
    pub balance: u64,
    pub coins: u32,
    /// The address the next withdrawal pays.
    pub next: String,
    /// The withdrawal under way, by its payout's hash.
    pub pending: Option<String>,
}

pub fn shown(cold: licash_wallet::Cold) -> ColdStorage {
    ColdStorage {
        key: cold.key,
        script: cold.script.as_str().into(),
        threshold: cold.rules.threshold,
        keep: cold.rules.keep,
        max_fee_percent: cold.rules.max_fee_percent,
        birthday: cold.birthday,
        scanned: cold.scanned,
        balance: cold.balance,
        coins: u32::try_from(cold.coins).unwrap_or(u32::MAX),
        next: cold.next,
        pending: cold.pending,
    }
}

/// What cold storage holds, looked for through `chain` up to its height
/// `tip`, `batch` blocks at a time and as long as each look gets further, at
/// most `looks` times (a chain behind its tip meanwhile is looked in next
/// time): where it stands. None if not configured.
pub async fn look<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &impl Blocks,
    tip: u32,
    (batch, looks): (u32, usize),
) -> Result<Option<licash_wallet::Cold>, LicashError> {
    let mut before = None;
    for _ in 0..looks.max(1) {
        let cold = wallet.scan_cold(chain, batch).await?;
        match &cold {
            Some(c) if c.scanned.is_some_and(|s| s < tip) && c.scanned != before => {
                before = c.scanned;
            }
            _ => return Ok(cold),
        }
    }
    Ok(wallet.cold()?)
}

/// Whether paying `due` out costs `fee_msat` within the limit its rules set.
pub fn within_limit(due: &licash_wallet::ColdWithdrawal, fee_msat: u64) -> Result<(), LicashError> {
    let fee = crate::msat(fee_msat);
    if Msat::from_sat(due.max_fee).is_none_or(|max| fee > max) {
        return Err(LicashError::invalid(format!(
            "its fees, {fee}, exceed the limit of {} sat",
            due.max_fee
        )));
    }
    Ok(())
}

#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// Cold storage as configured and last looked for, if any.
    pub fn cold(&self) -> Result<Option<ColdStorage>, LicashError> {
        Ok(self.wallet.cold()?.map(shown))
    }

    /// Withdraw to the wallet of `key`, an extended public key of its
    /// account: a zpub (vpub off mainnet) for native segwit addresses, or
    /// an xpub (tpub) with `script` chosen, "wpkh" or "tr". Once the notes
    /// exceed `threshold`, all but `keep` is paid out to its next address
    /// unused, through a swap provider charging at most `max_fee_percent`
    /// of it. Its coins are looked for from block `birthday`, by default
    /// the chain's height as last seen.
    pub fn set_cold(
        &self,
        key: String,
        script: Option<String>,
        threshold: u64,
        keep: u64,
        max_fee_percent: f64,
        birthday: Option<u32>,
    ) -> Result<ColdStorage, LicashError> {
        let script = script.map(|s| s.parse::<ColdScript>()).transpose()?;
        let rules = ColdRules {
            threshold,
            keep,
            max_fee_percent,
        };
        let birthday = birthday.unwrap_or_else(|| self.tip());
        Ok(shown(self.wallet.set_cold(&key, script, rules, birthday)?))
    }

    /// Stop withdrawing to cold storage: what it holds stays there.
    pub fn clear_cold(&self) -> Result<(), LicashError> {
        Ok(self.wallet.clear_cold()?)
    }

    /// Look for what cold storage holds through `chain`, up to its height,
    /// then withdraw if due, through the provider preferred, within the
    /// rules' fee limit: where it stands. None if not configured. A
    /// withdrawal not made now is tried again next time.
    pub fn run_cold(
        &self,
        chain: Arc<dyn ChainSource>,
    ) -> Result<Option<ColdStorage>, LicashError> {
        let chain = Chain(chain, self.wallet.network());
        let tip = self
            .runtime
            .block_on(licash_wallet::Blocks::height(&chain))
            .map_err(|reason| LicashError::Unavailable { reason })?;
        let cold = self
            .runtime
            .block_on(look(&self.wallet, &chain, tip, (BATCH, usize::MAX)))?;
        if cold.is_none() {
            return Ok(None);
        }
        if let Some(due) = self.wallet.cold_due()? {
            match self.withdraw(&due) {
                Ok(hash) => {
                    tracing::info!(%hash, amount = due.amount, "withdrawing to cold storage")
                }
                Err(e) => tracing::info!(
                    amount = due.amount,
                    "no withdrawal to cold storage now: {e}"
                ),
            }
        }
        self.cold()
    }
}

#[cfg(feature = "native")]
impl Wallet {
    /// Pay `due` out, if quoted within its fee limit: the payout's hash.
    fn withdraw(&self, due: &licash_wallet::ColdWithdrawal) -> Result<String, LicashError> {
        let quote = self.payout_quote(due.to.clone(), Some(due.amount), Some(due.from.clone()))?;
        within_limit(due, quote.fee_msat)?;
        Ok(self.pay_out(quote)?.id)
    }
}
