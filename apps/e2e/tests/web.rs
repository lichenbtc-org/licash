//! The stack the web wallet's browser tests (`apps/web/e2e/run.sh`) run
//! against: its nodes funded, its Lightning channels open and the swap
//! provider stocked at hub 1, which that script leaves up.

use licash_e2e::Eco;

/// What the provider holds at hub 1 for the browser tests: the 20,000 sat
/// they receive over Lightning, and its fee on the locks.
const STOCK: u64 = 40_000;

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn prepare_the_web_wallet() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    eco.stock_at(eco.hub(1), STOCK).await?;
    Ok(())
}
