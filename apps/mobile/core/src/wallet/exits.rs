//! Her exit from contracts ending, once she consents: each round, the
//! contracts nearing their end whose notes no other contract at their hub
//! recovers have those notes paid out to the address she gave, are folded
//! once paid out, or are forced closed a day before their claim request
//! must confirm ([`licash_contracts::holder::exit`]). Without her consent
//! nothing is done; the app is told, to tell her.

#[cfg(feature = "native")]
use std::sync::{Arc, PoisonError};

use bitcoin::FeeRate;
use licash_contracts::holder::exit::{self, CashOut, Step};
use licash_contracts::holder::Chain as HolderChain;
use licash_wallet::Transport;

#[cfg(feature = "native")]
use super::Wallet;
use crate::LicashError;
#[cfg(feature = "native")]
use crate::{chain::Chain, ChainSource};

/// The fee rate of a forced close the exit makes, in sat/vB, as for one
/// she makes herself.
const RECOVERY_RATE: u64 = 2;

/// The days of exit margin the Android app starts with, in blocks (144 a
/// day on every network): the margin planned while she has consented to
/// none.
#[cfg_attr(feature = "native", allow(dead_code))]
pub const DEFAULT_EXIT_MARGIN: u32 = 14 * 144;

/// Her consent to exit contracts ending.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ExitConsent {
    /// Where her notes are paid out to, on Bitcoin.
    pub address: String,
    /// The blocks kept for a forced close to play out in, as she gave.
    pub exit_margin: u32,
    /// When she gave it, in seconds since the epoch.
    pub given_at: i64,
}

/// What the exit does of a contract now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum ExitStep {
    /// Not near its end yet.
    Waiting,
    /// Her notes at its hub recovered by its others there, or too few.
    Covered,
    /// Her notes at its hub at risk, and no consent to exit: tell her.
    NeedsConsent,
    /// The exit margin never fitted the contract: tell her.
    NeverFitted,
    /// Her notes at its hub being paid out to her address.
    CashingOut,
    /// A payout from its hub under way: waited for.
    Paying,
    /// Paid out, closed early with its hub.
    Folding,
    /// Not paid out in time: forced closed.
    ForceClosing,
}

/// A contract's exit, as it stood this round.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ContractExit {
    /// The contract's id, in hex.
    pub id: String,
    pub hub: String,
    pub step: ExitStep,
    /// From this block on, her notes at its hub are paid out.
    pub cash_at: u32,
    /// From this block on, it is forced closed if they are not.
    pub force_at: u32,
    /// Her notes at its hub the others there do not recover.
    pub uncovered: u64,
    /// Why its step failed this round, if it did.
    pub error: Option<String>,
    /// The locks owed to her only its forced close claims on Bitcoin,
    /// which no payout recovers.
    #[cfg_attr(feature = "native", uniffi(default = 0))]
    pub owed: u64,
    /// Her reserve in it, in sat, as its stored quote has it
    /// (`Contract::reserve`): 0 where it holds none of hers, so that
    /// nothing comes back with its close and her own coins pay its forced
    /// one. None where this build cannot read it: not guessed.
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub reserve: Option<u64>,
}

#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn step(s: Step) -> ExitStep {
    match s {
        Step::Waiting => ExitStep::Waiting,
        Step::Covered => ExitStep::Covered,
        Step::NeedsConsent => ExitStep::NeedsConsent,
        Step::NeverFitted => ExitStep::NeverFitted,
        Step::CashingOut => ExitStep::CashingOut,
        Step::Paying => ExitStep::Paying,
        Step::Folding => ExitStep::Folding,
        Step::ForceClosing => ExitStep::ForceClosing,
    }
}

pub fn shown(c: exit::Consent) -> ExitConsent {
    ExitConsent {
        address: c.address,
        exit_margin: c.exit_margin,
        given_at: c.given_at,
    }
}

fn failed(e: anyhow::Error) -> LicashError {
    LicashError::from_any(e, |reason| LicashError::Failed { reason })
}

/// Her consent to exit contracts ending, if given and not revoked, kept in
/// the file of the wallet `path`.
pub fn consent(path: &std::path::Path) -> Result<Option<ExitConsent>, LicashError> {
    Ok(exit::consent(path).map_err(failed)?.map(shown))
}

/// Consent to exit contracts ending, her notes paid out to `address` on
/// the wallet's network, planned with `exit_margin` blocks: in place of any
/// given before. Refused before a first contract opens. Over the SDK's
/// wallet on any transport, for the browser's to share.
pub fn consent_to<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    address: &str,
    exit_margin: u32,
) -> Result<ExitConsent, LicashError> {
    let given = exit::consent_to(wallet, wallet.path(), address, exit_margin)
        .map_err(|e| LicashError::invalid(format!("{e:#}")))?;
    Ok(shown(given))
}

/// The first of `offers` of paying her notes out, the exit's, in the order
/// the market ranked them ([`licash_wallet::Wallet::rank_offers`]), within
/// the fees it judges usual: 1% of what is paid out and [`exit::FLOOR`]
/// sat. Refused if none is.
pub fn cash_out_choice(offers: Vec<crate::PayoutQuote>) -> Result<crate::PayoutQuote, LicashError> {
    (offers.into_iter())
        .find(|o| o.fee_msat <= crate::onchain_msat(o.amount / 100 + exit::FLOOR))
        .ok_or_else(|| LicashError::Unavailable {
            reason: "no provider pays out within 1% and 1000 sat".into(),
        })
}

/// Take the exit from each live contract a step on through `chain`, as her
/// consent says (`exit_margin` plans those she did not consent to exit, to
/// tell her), her notes paid out by `cash_out`: each contract's exit as it
/// stood. Over the SDK's wallet on any transport, for the browser's to share.
pub async fn drive<T: Transport, C: HolderChain>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &C,
    cash_out: &impl CashOut,
    exit_margin: u32,
) -> Result<Vec<ContractExit>, LicashError> {
    let rate = FeeRate::from_sat_per_vb(RECOVERY_RATE).expect("a rate");
    let driven = exit::drive(wallet, chain, wallet.path(), cash_out, exit_margin, rate);
    let exits = driven.await.map_err(failed)?;
    let reserves = if exits.is_empty() {
        Default::default()
    } else {
        super::recoveries::reserves_in(wallet.path())
    };
    Ok(exits
        .into_iter()
        .map(|e| ContractExit {
            reserve: reserves.get(&e.id).copied(),
            id: hex::encode(e.id),
            hub: e.hub,
            step: step(e.step),
            cash_at: e.cash_at,
            force_at: e.force_at,
            uncovered: e.uncovered,
            error: e.error,
            owed: e.owed,
        })
        .collect())
}

/// Revoke her consent to exit, kept in the file of the wallet `path`.
pub fn revoke(path: &std::path::Path) -> Result<(), LicashError> {
    exit::revoke(path).map_err(failed)
}

/// Exits from contracts ending.
#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// Her consent to exit contracts ending, if given and not revoked.
    pub fn exit_consent(&self) -> Result<Option<ExitConsent>, LicashError> {
        consent(self.wallet.path())
    }

    /// Consent to exit contracts ending, her notes paid out to `address`
    /// on the wallet's network, planned with `exit_margin` blocks: in
    /// place of any given before. Refused before a first contract opens.
    pub fn consent_to_exit(
        &self,
        address: String,
        exit_margin: u32,
    ) -> Result<ExitConsent, LicashError> {
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let given = consent_to(&self.wallet, &address, exit_margin)?;
        tracing::info!(exit_margin, "consented to exit contracts ending");
        Ok(given)
    }

    /// Revoke her consent to exit: no step more is taken, those under way
    /// go on.
    pub fn revoke_exit_consent(&self) -> Result<(), LicashError> {
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        revoke(self.wallet.path())?;
        tracing::info!("consent to exit contracts revoked");
        Ok(())
    }

    /// Take the exit from each live contract a step on through `chain`, as
    /// her consent says: `exit_margin` plans those she did not consent to
    /// exit, to tell her. Skipped while a contract is being opened or
    /// closed. Each contract's exit as it stood.
    pub fn drive_exits(
        &self,
        chain: Arc<dyn ChainSource>,
        exit_margin: u32,
    ) -> Result<Vec<ContractExit>, LicashError> {
        let Ok(_contracting) = self.contracting.try_lock() else {
            return Ok(vec![]);
        };
        let chain = Chain(chain, self.wallet.network());
        let cash_out = Discovered(self);
        self.runtime
            .block_on(drive(&self.wallet, &chain, &cash_out, exit_margin))
    }
}

/// The providers announced on the relays the wallet's hubs name, as for a
/// payout she makes herself.
#[cfg(feature = "native")]
struct Discovered<'a>(&'a Wallet);

#[cfg(feature = "native")]
impl CashOut for Discovered<'_> {
    async fn quote_all(
        &self,
        hub: &str,
        address: &str,
    ) -> anyhow::Result<licash_wallet::PayoutQuote> {
        let wallet = self.0;
        // Discovery blocks on the wallet's runtime, whose future this is.
        tokio::task::block_in_place(|| {
            let offers = wallet.payout_offers(address.to_owned(), None, Some(hub.to_owned()))?;
            let chosen = cash_out_choice(offers)?;
            wallet.ticketed(&chosen)
        })
        .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::cash_out_choice;
    use crate::PayoutQuote;

    fn quoted(provider: &str, amount: u64, fee_msat: u64) -> PayoutQuote {
        PayoutQuote {
            address: "bcrt1q".into(),
            amount,
            fee_msat,
            provider_fee_msat: fee_msat,
            claim_fee: 0,
            lock_fee_msat: 0,
            hub: "https://hub.test".into(),
            provider: provider.into(),
            provider_name: None,
            depth: 1,
        }
    }

    /// The exit takes the first provider the market ranked, as long as it is
    /// within 1% and 1,000 sat of what is paid out, and none dearer: it
    /// would rather wait.
    #[test]
    fn the_exit_takes_the_first_ranked_provider_within_the_fees_it_judges_usual() {
        // 100,000 sat: 1,000 + 1,000 sat at most, 2,000,000 msat.
        let offers = vec![
            quoted("dear", 100_000, 2_000_001),
            quoted("ranked", 100_000, 1_500_000),
            quoted("cheaper", 100_000, 900_000),
        ];
        // Ranked order wins over a lower fee below it.
        assert_eq!(cash_out_choice(offers).unwrap().provider, "ranked");
        let dear = vec![quoted("dear", 100_000, 2_000_001)];
        let error = cash_out_choice(dear).unwrap_err().to_string();
        assert!(error.contains("within 1% and 1000 sat"), "{error}");
        assert!(cash_out_choice(vec![]).is_err());
    }

    /// Discovery blocking on the wallet's runtime from within a future it
    /// runs, as a provider is found for the exit.
    #[test]
    fn the_wallets_runtime_blocks_on_discovery_inside_its_own_future() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let inner = async {
            tokio::task::yield_now().await;
            7
        };
        let outer = async { tokio::task::block_in_place(|| runtime.block_on(inner)) };
        assert_eq!(runtime.block_on(outer), 7);
    }
}
