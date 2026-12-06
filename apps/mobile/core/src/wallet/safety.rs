//! A local recovery margin read from the holder's signed terms. This is
//! planning only: no payment, close, pin or new persisted state is made.

use licash_wallet::Transport;

#[cfg(feature = "native")]
use super::Wallet;
use crate::LicashError;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ContractSafety {
    pub request_by: Option<u32>,
    pub assert_height: u32,
    pub response_window: u32,
    pub exit_margin: u32,
    pub timeout_slack: u32,
    /// Blocks she has to challenge the hub's assertion in: during a forced
    /// close, the wallet must come online at least this often.
    pub challenge_window: u32,
    /// The most blocks a recovery without the hub takes, its windows as
    /// she signed them: how long, at most, her notes there take to be back
    /// on Bitcoin should she force it closed.
    #[cfg_attr(feature = "native", uniffi(default = 0))]
    pub exit_blocks: u32,
}

/// The latest planned R confirmation of contract `id` (in hex) with a
/// holder-chosen exit margin, `tip` the chain's height as last seen: over
/// the SDK's wallet on any transport, for the browser's to share.
pub fn safety<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    id: &str,
    exit_margin: u32,
    timeout_slack: u32,
) -> Result<ContractSafety, LicashError> {
    let id = licash_contracts::parse_id(id).map_err(|e| LicashError::Invalid {
        reason: e.to_string(),
    })?;
    let unavailable = |e: anyhow::Error| LicashError::Unavailable {
        reason: format!("{e:#}"),
    };
    let path = wallet.path();
    let of = licash_contracts::holder::safety::of;
    let s = of(wallet, path, &id, tip, exit_margin, timeout_slack).map_err(unavailable)?;
    let windows =
        licash_contracts::holder::safety::windows(wallet, path, &id, tip).map_err(unavailable)?;
    Ok(ContractSafety {
        request_by: s.request_by,
        assert_height: s.assert_height,
        response_window: s.response_window,
        exit_margin: s.exit_margin,
        timeout_slack: s.timeout_slack,
        challenge_window: s.challenge_window,
        exit_blocks: windows.exit_blocks(),
    })
}

#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// Latest planned R confirmation with a holder-chosen exit margin.
    /// The hub can still answer late until the timeout wins on chain.
    pub fn contract_safety(
        &self,
        id: String,
        exit_margin: u32,
        timeout_slack: u32,
    ) -> Result<ContractSafety, LicashError> {
        let tip = self.tip.load(std::sync::atomic::Ordering::Relaxed);
        safety(&self.wallet, tip, &id, exit_margin, timeout_slack)
    }
}
