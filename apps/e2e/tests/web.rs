//! The stack the web wallet's browser tests (`apps/web/e2e/run.sh`) run
//! against: its nodes funded, its Lightning channels open and the swap
//! provider stocked at hubs 1 and 2, which that script leaves up.

use anyhow::{ensure, Context};
use licash::Msat;
use licash_e2e::Eco;
use licash_nostr::{mailbox, Route};
use licash_wallet::PaymentCode;

/// What the provider holds at hub 1 for the browser tests: the 20,000 sat
/// they receive over Lightning, and its fee on the locks.
const STOCK: u64 = 40_000;

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn prepare_the_stack_for_the_browser() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    eco.stock_at(eco.hub(1), STOCK).await?;
    // And at hub 2, for the notes the browser tests move there.
    eco.stock_at(eco.hub(2), STOCK).await?;
    Ok(())
}

/// The payment code of the web wallet under test, which its browser test
/// passes in `LICASH_WEB_PAYEE`.
fn payee() -> anyhow::Result<PaymentCode> {
    let text =
        std::env::var("LICASH_WEB_PAYEE").context("LICASH_WEB_PAYEE: the web wallet's code")?;
    let code: PaymentCode = text.trim().parse()?;
    code.check(licash::spend::ChainProfile::Core30DefaultRegtest)?;
    Ok(code)
}

#[tokio::test]
#[ignore = "run by apps/web/e2e: needs the stack and LICASH_WEB_PAYEE"]
async fn a_web_wallets_code_names_its_mailbox() -> anyhow::Result<()> {
    let licash = payee()?.licash.context("a Licash code")?;
    ensure!(licash.mailbox.is_some(), "the code names no mailbox");
    Ok(())
}

/// A payment to the web wallet's code at a hub that does not keep it for
/// the payee (it is sent with `Wallet::send`, as the payer who mails it
/// does), mailed to the mailbox the code names on the stack's relay: the
/// browser test then sees the web wallet collect it.
#[tokio::test]
#[ignore = "run by apps/web/e2e: needs the stack and LICASH_WEB_PAYEE"]
async fn a_payment_is_mailed_to_a_web_wallet() -> anyhow::Result<()> {
    let licash = payee()?.licash.context("a Licash code")?;
    let to = licash.mailbox.context("the code names no mailbox")?;
    let eco = Eco::up().await?;
    let hub = eco.hub(1);
    let payer = eco.wallet("web-payer")?;
    eco.pay_in(&payer, hub, 10_000).await?;
    let amount = Msat::sats(1_500);
    ensure!(payer.hub_to_pay(&licash, amount)?.as_deref() == Some(hub));
    let info = eco.info(hub).await?;
    let relays = info.mailbox_relays(payer.network());
    ensure!(!relays.is_empty(), "the hub names no mailbox relay");
    let paid = payer.send(hub, &licash.address, amount).await?;
    let content = serde_json::to_string(&paid.payment)?;
    let sent = mailbox::send(&to, &content, &relays, &Route::Direct).await?;
    ensure!(sent >= 1, "taken by {sent} relays");
    Ok(())
}

/// A payment on Bitcoin to the silent payment address of the web wallet
/// under test (`LICASH_WEB_PAYEE`), from a key of its own the miner's wallet
/// funds, unconfirmed: the browser test mines it and sees the wallet find it.
#[tokio::test]
#[ignore = "run by apps/web/e2e: needs the stack and LICASH_WEB_PAYEE"]
async fn a_payment_is_made_to_a_web_wallets_silent_address() -> anyhow::Result<()> {
    let silent = std::env::var("LICASH_WEB_PAYEE")
        .context("LICASH_WEB_PAYEE: the web wallet's silent payment address")?;
    let eco = Eco::up().await?;
    eco.pay_silent(silent.trim(), 20_000).await?;
    Ok(())
}

/// A recovery device, a wallet of its owner's with the hub added: it writes
/// its pairing code to `pairing` in the directory `LICASH_WEB_DEVICE_DIR`,
/// waits for the web wallet's export of its notes there to be saved as
/// `export` (what the page's file holds, in hex), imports it, and writes what
/// it imported to `imported` as JSON: the browser test reads it back.
#[tokio::test]
#[ignore = "run by apps/web/e2e: needs the stack and LICASH_WEB_DEVICE_DIR"]
async fn a_recovery_device_imports_a_web_wallets_notes() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(
        std::env::var("LICASH_WEB_DEVICE_DIR").context("LICASH_WEB_DEVICE_DIR: a directory")?,
    );
    let eco = Eco::up().await?;
    let device = eco.wallet("device")?;
    // The hub's keysets known, to import its notes.
    device.add_hub(eco.hub(1)).await?;
    // Written whole: the browser test reads it once it is there.
    std::fs::write(dir.join("pairing.part"), device.pairing()?.code())?;
    std::fs::rename(dir.join("pairing.part"), dir.join("pairing"))?;
    let file = dir.join("export");
    let mut waited = 0;
    while !file.exists() {
        ensure!(waited < 300, "no export saved in five minutes");
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        waited += 1;
    }
    // Given a moment to be written whole.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let text = std::fs::read_to_string(&file)?;
    let imported = device.import_notes(&hex::decode(text.trim())?)?;
    ensure!(
        imported.unknown == 0,
        "{imported:?}: notes of no known keyset"
    );
    std::fs::write(
        dir.join("imported"),
        serde_json::json!({ "added": imported.added, "msat": imported.amount.msat() }).to_string(),
    )?;
    Ok(())
}
