//! The stack's part of the web wallet's vault test
//! (`apps/web/e2e/tests/vaults.spec.ts`): a coin on Bitcoin large enough for
//! a first vault, paid to the silent payment address of the wallet under
//! test, which the browser test passes in `LICASH_WEB_PAYEE`. Run by that
//! test, against the stack `apps/web/e2e/run.sh` leaves up.

use anyhow::Context;
use licash_e2e::Eco;

/// What the coin is worth, in sat: a first vault, as the hubs' regtest range
/// prices it (`apps/e2e/tests/contracts.rs` pays for one from 60,000 sat).
const COIN: u64 = 60_000;

#[tokio::test]
#[ignore = "run by apps/web/e2e: needs the stack and LICASH_WEB_PAYEE"]
async fn a_coin_for_a_vault_is_paid_to_a_web_wallets_silent_address() -> anyhow::Result<()> {
    let silent = std::env::var("LICASH_WEB_PAYEE")
        .context("LICASH_WEB_PAYEE: the web wallet's silent payment address")?;
    let eco = Eco::up().await?;
    eco.pay_silent(silent.trim(), COIN).await?;
    Ok(())
}
