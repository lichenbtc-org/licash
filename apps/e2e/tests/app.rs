//! The Android app among the stack of `apps/e2e/run.sh`, on the emulator or
//! phone adb picks, as its user sees it: made, paid on Bitcoin and in
//! Licash, paying, told what went wrong, and started again. Skipped unless
//! `LICASH_E2E_APP` names the app's APK. What it showed and logged on a
//! failure is kept beside the stack's logs.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context};
use licash::Msat;
use licash_e2e::{
    phone::{amount, msat_amount, Phone, View},
    until, Eco, OUTSIDE,
};
use licash_nostr::{wallet, Route};
use licash_wallet::{BearerNote, BearerRead, BearerReader, PaymentCode, PaymentNote};
use serde_json::{json, Value};

/// The most keeping its notes few costs at a time, in sat: the wallet
/// remints notes by itself once they have rested a while of its choosing,
/// so between reading a balance and looking again, a few sat may go.
const NOTES_UPKEEP: u64 = 50;

/// The sat in the offer's flow picture at the end tagged `id` (`flow-spend`,
/// `flow-reserve`, `flow-fee`, `flow-room`), waiting for it: an end of
/// nothing is not drawn.
async fn flow(phone: &Phone, id: &str) -> anyhow::Result<u64> {
    Ok(amount(&phone.by_id(id, 10).await?.text))
}

// Six tests, each from a fresh app, so that CI runs them side by side,
// each on a runner of its own: one after another they take over half an
// hour.

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh and an Android device"]
async fn the_app_is_paid_and_pays_on_bitcoin_and_in_licash() -> anyhow::Result<()> {
    let Some((eco, phone)) = started().await? else {
        return Ok(());
    };
    let used = paid_and_pays(&eco, &phone).await;
    kept(&phone, used).await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh and an Android device"]
async fn the_app_outlasts_its_hub_and_pays_at_other_hubs_and_bridges() -> anyhow::Result<()> {
    let Some((eco, phone)) = started().await? else {
        return Ok(());
    };
    let used = outlasts_and_reaches(&eco, &phone).await;
    kept(&phone, used).await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh and an Android device"]
async fn the_app_protects_its_notes_and_comes_back_from_its_backup() -> anyhow::Result<()> {
    let Some((eco, phone)) = started().await? else {
        return Ok(());
    };
    let used = protected_and_restored(&eco, &phone).await;
    kept(&phone, used).await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh and an Android device"]
async fn the_app_withdraws_to_cold_storage_and_hands_its_notes_to_a_recovery_device(
) -> anyhow::Result<()> {
    let Some((eco, phone)) = started().await? else {
        return Ok(());
    };
    let used = cold_and_recovery_device(&eco, &phone).await;
    kept(&phone, used).await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh and an Android device"]
async fn the_app_takes_makes_and_takes_back_bearer_notes() -> anyhow::Result<()> {
    let Some((eco, phone)) = started().await? else {
        return Ok(());
    };
    let used = bearer_notes(&eco, &phone).await;
    kept(&phone, used).await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh and an Android device"]
async fn the_app_accepts_and_pays_signed_receipts() -> anyhow::Result<()> {
    let Some((eco, phone)) = started().await? else {
        return Ok(());
    };
    let used = signed_receipts(&eco, &phone).await;
    kept(&phone, used).await
}

/// The stack, and the app installed afresh on the phone; none without an
/// APK of the app named.
async fn started() -> anyhow::Result<Option<(Eco, Phone)>> {
    let Some(phone) = Phone::from_env() else {
        eprintln!("skipped: LICASH_E2E_APP names no APK of the app");
        return Ok(None);
    };
    let eco = Eco::up().await?;
    phone.fresh(&eco).await?;
    Ok(Some((eco, phone)))
}

/// What a test came to, what the app showed and logged kept if it failed.
async fn kept(phone: &Phone, used: anyhow::Result<()>) -> anyhow::Result<()> {
    if used.is_err() {
        keep(phone).await;
    }
    used
}

/// How long a test has taken by the end of `what`, to see where its time
/// goes.
fn mark(since: Instant, what: &str) {
    eprintln!("{what}: done at {:?}", since.elapsed());
}

/// What the app shows and logged, beside the stack's logs.
async fn keep(phone: &Phone) {
    let dir = std::env::var_os("LICASH_E2E_LOGS").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/e2e"),
        PathBuf::from,
    );
    let _ = std::fs::create_dir_all(&dir);
    let _ = phone.screenshot(&dir.join("app.png")).await;
    for log in ["app.log", "chain.log"] {
        if let Ok(text) = phone.file(&format!("files/logs/{log}")).await {
            let _ = std::fs::write(dir.join(format!("app-{log}")), text);
        }
    }
}

/// A hub as the app names it: its host and port.
fn name(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.trim_end_matches('/')
}

/// Whatever waits in the mempool, mined.
async fn mine(eco: &Eco) -> anyhow::Result<()> {
    let waiting = eco.core("getmempoolinfo", json!([])).await?["size"].as_u64();
    if waiting.unwrap_or(0) > 0 {
        eco.mine(1).await?;
    }
    Ok(())
}

/// Home, from Home, with `coin` sat onchain and nothing in notes: its
/// balance, in msat, is what is onchain, as nothing else is held. Found
/// by mining what waits.
async fn only_onchain(eco: &Eco, phone: &Phone, coin: u64) -> anyhow::Result<()> {
    let shown = std::cell::Cell::new(0);
    until(
        &format!("{coin} sat onchain alone on Home"),
        300,
        || async {
            mine(eco).await?;
            shown.set(phone.balance_msat().await?);
            Ok((shown.get() == coin * 1_000).then_some(()))
        },
    )
    .await
    .with_context(|| format!("{} msat shown", shown.get()))
}

/// Home, from Home, with `coin` sat onchain beside notes: the balance keeps
/// to the notes, the coin is a row of its own saying `<N> sat onchain`, and
/// the Balance page's total is both, to the msat, less what keeping the
/// notes few may have cost between the two reads. Found by mining what
/// waits; Home again after.
async fn mixed_balance(eco: &Eco, phone: &Phone, coin: u64) -> anyhow::Result<()> {
    let held = std::cell::Cell::new(None);
    until(&format!("{coin} sat onchain on Home"), 300, || async {
        mine(eco).await?;
        held.set(phone.onchain_held().await?);
        Ok((held.get() == Some(coin)).then_some(()))
    })
    .await
    .with_context(|| format!("{:?} onchain said", held.get()))?;
    let row = phone.by_id("onchain-balance", 10).await?;
    ensure!(
        row.text == format!("{} sat onchain", digits(coin)),
        "{:?} said of {coin} sat onchain",
        row.text
    );
    let notes = phone.balance_msat().await?;
    phone.tap_id("balance").await?;
    let total = msat_amount(&phone.by_id("wallet-total", 30).await?.text);
    let onchain = amount(&phone.by_id("onchain", 10).await?.text);
    ensure!(
        onchain == coin,
        "{onchain} onchain on the Balance page, {coin} on Home"
    );
    let in_notes = total.checked_sub(coin * 1_000);
    ensure!(
        in_notes.is_some_and(|n| (notes.saturating_sub(NOTES_UPKEEP * 1_000)..=notes).contains(&n)),
        "{total} msat in all on the Balance page, {coin} sat onchain and {notes} msat of notes on Home"
    );
    phone.back_to("receive").await?;
    Ok(())
}

/// Empty wallet, opened from the Balance page and left for it: what is
/// available in Licash, led to Send, and the `coin` sat onchain, led to
/// the Onchain page, each back to Empty wallet.
async fn emptied(phone: &Phone, coin: u64) -> anyhow::Result<()> {
    let notes = phone.balance().await?;
    phone.tap_id("balance").await?;
    let entry = phone.scroll_to_id("empty-wallet").await?;
    phone.tap_view(&entry).await?;
    let available = amount(&phone.by_id("empty-available", 30).await?.text);
    ensure!(
        (notes.saturating_sub(NOTES_UPKEEP)..=notes).contains(&available),
        "{available} available in Empty wallet, {notes} on Home"
    );
    phone.tap_id("empty-available").await?;
    phone.by_id("segment Bearer note", 30).await?;
    phone.back_to("empty-available").await?;
    let coins = phone.scroll_to_id("empty-coins").await?;
    ensure!(
        amount(&coins.text) == coin,
        "{:?} in coins in Empty wallet, {coin} sat onchain",
        coins.text
    );
    phone.tap_view(&coins).await?;
    phone.by_id("coin-row", 60).await?;
    phone.back_to("empty-available").await?;
    phone.back_to("wallet-total").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// The history, opened from Home: what it shows.
async fn history(phone: &Phone) -> anyhow::Result<Vec<View>> {
    phone.tap_id("activity").await?;
    // Home says "Activity" too: the history's own list, then.
    phone.by_id("history", 30).await?;
    phone.views().await
}

/// What the history came to, opened from it: the fees paid in all of it said,
/// as a sum, and a way back to Home.
async fn stats(phone: &Phone) -> anyhow::Result<()> {
    history(phone).await?;
    phone.tap_id("stats-open").await?;
    phone.by_id("stats", 30).await?;
    phone.tap("All").await?;
    // Paid and received by now: something cost, and the page says what.
    let fees = phone.by_id("stats-fees", 30).await?;
    ensure!(
        fees.text == "None" || fees.text.ends_with(" sat"),
        "fees paid said as {:?}",
        fees.text
    );
    // Back to the history, and Home.
    phone.back_to("history").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// The newest line of the history titled `title`, opened from Home: where
/// it stands is shown first.
async fn opened(phone: &Phone, title: &str) -> anyhow::Result<()> {
    phone.tap_id("activity").await?;
    let line = until(&format!("a line {title:?} in the history"), 30, || async {
        Ok(phone.views().await?.into_iter().find(|v| v.text == title))
    })
    .await?;
    phone.tap_view(&line).await?;
    phone.by_id("state", 30).await?;
    Ok(())
}

/// The newest move into the balance, opened from Home, and what it cost in
/// msat as its details show it: the provider's fee and the miners' of its
/// payment on Bitcoin.
async fn move_fees(phone: &Phone) -> anyhow::Result<(u64, u64)> {
    opened(phone, "From onchain").await?;
    phone.tagged("state", "In your balance", 10).await?;
    let provider = msat_amount(&phone.by_id("fee-provider", 10).await?.text);
    let network = msat_amount(&phone.by_id("fee-network", 10).await?.text);
    ensure!(network > 0, "no network fee shown");
    Ok((provider, network))
}

/// What a payment to confirm must say before it is agreed to: what it
/// costs, and when it arrives.
async fn reviewed(phone: &Phone, secs: u64) -> anyhow::Result<()> {
    let fee = phone.by_id("fee", secs).await?;
    ensure!(!fee.text.is_empty(), "no fee said");
    let arrives = phone.by_id("arrives", 10).await?;
    ensure!(!arrives.text.is_empty(), "no time of arrival said");
    Ok(())
}

/// Mine whatever waits in the mempool until Home says nothing is under
/// way, and the history shows `moves` payments on Bitcoin moved into the
/// balance.
async fn settle(eco: &Eco, phone: &Phone, moves: usize) -> anyhow::Result<()> {
    let what = format!("{moves} payments on Bitcoin moved into the balance");
    until(&what, 300, || async {
        mine(eco).await?;
        // Home's one line of what is going on: gone once nothing is.
        if phone.has("status").await? {
            return Ok(None);
        }
        let lines = history(phone).await?;
        let moved = lines.iter().filter(|v| v.text == "From onchain").count();
        // On its way, or found on Bitcoin and not moved in yet.
        let busy = lines
            .iter()
            .any(|v| v.id == "pending" || v.text == "Arriving" || v.text == "Onchain");
        phone.back_to("receive").await?;
        Ok((moved == moves && !busy).then_some(()))
    })
    .await
}

/// In the move chooser, adding the coin to the balance, whatever it
/// recommends: the way is there once a contract can be opened with the
/// coin, else adding is all there is, so none is waited for long.
async fn add_to_balance(phone: &Phone) -> anyhow::Result<()> {
    if phone.by_id("move-way-add", 20).await.is_ok() {
        phone.tap_id("move-way-add").await?;
    }
    Ok(())
}

/// What was paid on Bitcoin, once found there, added to the balance with
/// no contract, as its owner asks from its coin's sheet: nothing moves by
/// itself.
async fn move_in(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    on_bitcoin(phone).await?;
    until("the payment found on Bitcoin", 300, || async {
        mine(eco).await?;
        Ok(phone
            .views()
            .await?
            .into_iter()
            .find(|v| v.id == "coin-row"))
    })
    .await?;
    ensure!(
        !phone.has("moving").await?,
        "what was paid on Bitcoin moved in by itself"
    );
    phone.tap_id("coin-row").await?;
    phone.tap_id("move-in").await?;
    phone.by_id("move-coin", 10).await?;
    add_to_balance(phone).await?;
    phone.tap_id("move-in-anyway").await?;
    phone.gone("move-in-anyway", 30).await?;
    // The move's own page, with its steps, opens as it is made.
    phone.by_id("state", 30).await?;
    phone.back().await?;
    phone.back_past_sheet_to("onchain").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// The swap provider funded on Bitcoin, if need be, to pay out `at_least`
/// sat: within its most, 200 000 sat.
async fn provider_pays(eco: &Eco, at_least: u64) -> anyhow::Result<()> {
    let pays = || async {
        let chain = eco.swaps_info().await?.chain;
        anyhow::Ok(
            chain
                .context("the provider pays nothing out on Bitcoin")?
                .max,
        )
    };
    if pays().await? >= at_least {
        return Ok(());
    }
    let address = eco.exec("swaps", &["licash-swaps", "address"]).await?;
    eco.send_to(String::from_utf8(address)?.trim(), 300_000)
        .await?;
    eco.mine(1).await?;
    until("the provider's coins found", 120, || async {
        Ok((pays().await? >= at_least).then_some(()))
    })
    .await
}

/// Wait for the balance Home shows to change from `from`: the new one.
async fn changed(phone: &Phone, from: u64, secs: u64) -> anyhow::Result<u64> {
    until("the balance to change", secs, || async {
        let now = phone.balance().await?;
        Ok((now != from).then_some(now))
    })
    .await
}

/// Its silent payment address `silent` alone, in Receive's Other tab, for
/// any amount.
async fn silently(phone: &Phone, silent: &str) -> anyhow::Result<()> {
    phone.tap_id("receive").await?;
    phone.tap_id("segment Other").await?;
    phone.tap_id("way-silent").await?;
    phone.tagged("silent", silent, 30).await?;
    phone.tagged("asking", "Any amount, onchain", 10).await?;
    phone.tap("Back").await?;
    phone.home(30).await
}

/// Bob paid again, picked by name among the contacts rather than scanned.
/// A separate code, made on Receive under a name: not the wallet's own,
/// paid by Bob, moved to the balance less the hub's fee, and shown in the
/// history as paid to it.
async fn separate_code(phone: &Phone, bob: &licash_e2e::Wallet) -> anyhow::Result<()> {
    let own = phone.code().await?;
    phone.tap_id("receive").await?;
    phone.wait("QR code", 30).await?;
    // Picked on the Licash tab, which says it.
    phone.tap_id("which-code").await?;
    phone.tap_id("new-code").await?;
    // Typed, the keyboard not hidden after: in a sheet, Escape closes the
    // sheet when no keyboard takes it, and the sheet clears one that shows.
    phone.tap_id("code-label").await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    phone.type_text("Forum").await?;
    phone.tap_id("create-code").await?;
    let shown = until("the separate code", 30, || async {
        let shown = phone.qr(30).await?;
        Ok((shown != own).then_some(shown))
    })
    .await?;
    phone.tap("Back").await?;
    phone.home(30).await?;

    let before = phone.balance().await?;
    let before_msat = phone.balance_msat().await?;
    let code: PaymentCode = shown.parse()?;
    let paid = wallet::pay(bob, &code, Some(Msat::sats(2_000)), &PaymentNote::default()).await?;
    ensure!(paid.paid.kept, "not kept at the hub: {paid:?}");
    changed(phone, before, 90).await?;
    // Less the hub's fee, to the msat: under a sat of it may be taken.
    let moved = phone.balance_msat().await? - before_msat;
    ensure!(
        (1_900_000..2_000_000).contains(&moved),
        "{moved} msat moved in of 2000 sat paid to a separate code"
    );
    let lines = history(phone).await?;
    ensure!(
        lines
            .iter()
            .any(|v| v.id == "row-code" && v.text == "To Forum"),
        "no payment to the separate code in the history"
    );
    phone.back_to("receive").await?;
    Ok(())
}

/// A code with a reference and a memo: both shown, the reference in place
/// of the note field, and sent as the note's text.
async fn referenced(
    phone: &Phone,
    bob: &licash_e2e::Wallet,
    bobs: &PaymentCode,
) -> anyhow::Result<()> {
    let before = phone.balance().await?;
    let mut code = bobs.clone();
    code.reference = Some("order-7".into());
    code.memo = Some("Two coffees".into());
    phone.link(&code.to_string()).await?;
    phone.tagged("memo", "Two coffees", 30).await?;
    phone.tagged("reference", "order-7", 10).await?;
    ensure!(
        !phone.has("note-field").await?,
        "a note field beside the reference"
    );
    until("the amount to type in", 10, || async {
        let views = phone.views().await?;
        Ok(views
            .iter()
            .any(|v| v.id == "amount" && v.focused)
            .then_some(()))
    })
    .await?;
    phone.type_text("1500").await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sent", 60).await?;
    phone.tap_id("done").await?;
    ensure!(
        collected(bob, 60).await? == Msat::sats(1_500),
        "Bob got other than 1500"
    );
    let notes = bob.payment_notes()?;
    ensure!(
        notes.values().any(|n| n.text.as_deref() == Some("order-7")),
        "Bob read no reference: {notes:?}"
    );
    changed(phone, before, 30).await?;
    Ok(())
}

async fn contact(phone: &Phone, bob: &licash_e2e::Wallet) -> anyhow::Result<()> {
    let before = phone.balance().await?;
    phone.tap_id("send").await?;
    phone.tap_id("contact Bob").await?;
    until("the amount to type in", 10, || async {
        let views = phone.views().await?;
        Ok(views
            .iter()
            .any(|v| v.id == "amount" && v.focused)
            .then_some(()))
    })
    .await?;
    phone.type_text("1000").await?;
    // Whom it pays, a contact: by name.
    phone.tagged("to", "Bob", 10).await?;
    phone.tagged("arrives", "Instantly", 10).await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sent", 60).await?;
    phone.tagged("contact", "To Bob", 10).await?;
    phone.tap_id("done").await?;
    ensure!(
        collected(bob, 60).await? == Msat::sats(1_000),
        "Bob got other than 1000"
    );
    changed(phone, before, 30).await?;
    Ok(())
}

/// Paid over Lightning: an invoice the swap provider makes asking the
/// amount it enters, the provider's fee in it, shown as a QR code as soon
/// as it has an amount, which a node outside pays. Its notes are taken while shown, and the payment is in the
/// history.
async fn lightning(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    // What the wallet gets of an invoice asking 4000: the most that fits
    // with the provider's fee on it, to the msat, paid in notes it holds
    // at a hub.
    eco.stock_at(eco.hub(1), 4_000).await?;
    let before_msat = phone.balance_msat().await?;
    let provider = eco.swaps_info().await?;
    let receive = provider
        .receive
        .context("the provider takes no payments")?
        .fee;
    let asked = Msat::sats(4_000);
    let gets = (0..=asked.msat())
        .rev()
        .map(Msat::from_msat)
        .find(|n| *n + receive.due(*n) <= asked)
        .context("no amount fits 4000 with its fee")?;
    phone.tap_id("receive").await?;
    // Its own tab, asking its own amount: the editor opens at once.
    phone.tap_id("segment Lightning").await?;
    phone.tap_id("amount").await?;
    phone.type_text("4000").await?;
    // A memo for the payer: the provider puts one in its invoices.
    phone.fill_id("memo-field", "Pizza night").await?;
    phone.tap_id("done").await?;
    phone.tagged("way", "Lightning invoice", 10).await?;
    phone.tagged("asking", "4,000 sat", 10).await?;
    phone
        .tagged("memo", "\u{201c}Pizza night\u{201d}", 10)
        .await?;
    // In upper case, as a QR code holds it best.
    let shown = phone.qr(60).await?;
    let request = shown.to_lowercase();
    ensure!(
        request.starts_with("lnbcrt"),
        "{shown} shown for an invoice"
    );
    let paying = eco.pay(OUTSIDE, &request);
    let says = format!("Received {} sat", in_sat(gets));
    phone.tagged("received", &says, 120).await?;
    ensure!(paying.await??, "the node outside did not pay {request}");
    // What was received, tapped: its line of the history, Back to Receive.
    phone.tap_id("received").await?;
    phone.tagged("state", "In your balance", 30).await?;
    phone.back().await?;
    phone.by_id("way", 30).await?;
    phone.tap("Back").await?;
    phone.home(30).await?;
    // What it got in the balance, less what keeping its notes few may cost
    // meanwhile: the wallet may remint them by itself as it arrives.
    let gained = before_msat + gets.msat();
    let held = gained - NOTES_UPKEEP * 1_000..=gained;
    let what = format!("{held:?} msat held after {gets} of 4000 over Lightning");
    until(&what, 30, || async {
        Ok(held.contains(&phone.balance_msat().await?).then_some(()))
    })
    .await?;
    opened(phone, "Received over Lightning").await?;
    phone.tagged("state", "In your balance", 10).await?;
    phone.tagged("memo", "Pizza night", 10).await?;
    phone.back().await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// Paid an invoice of the node outside through the swap provider, chosen
/// in advanced mode: the provider's node pays it for
/// a lock of the app's notes at hub 1, and claims the lock with the
/// preimage. The confirm screen names the provider and how long the sats
/// would wait should it not pay; the history, who paid it.
async fn paid_through_provider(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let before = phone.balance_msat().await?;
    let (request, hash) = eco.invoice(OUTSIDE, 2_000).await?;
    phone.link(&format!("lightning:{request}")).await?;
    phone.tagged("paying", "2,000.000 sat", 120).await?;
    // Every way to pay it: the provider, announced as "swaps", chosen
    // unless it was already.
    phone.tap_id("providers").await?;
    phone.wait("swaps", 120).await?;
    if phone.has("use swaps").await? {
        phone.tap_id("use swaps").await?;
    }
    phone.tagged("through", "swaps", 30).await?;
    let wait = phone.by_id("refund-wait", 10).await?;
    ensure!(
        wait.text.contains("declines or fails"),
        "{:?} said of a payment the provider may not make",
        wait.text
    );
    phone.tagged("arrives", "In seconds", 10).await?;
    phone.tap_id("confirm").await?;
    // Paid at once, or under way while the provider pays.
    let result = until("the payment's result", 60, || async {
        let views = phone.views().await?;
        let result = views.into_iter().find(|v| v.id == "result");
        Ok(result.filter(|v| v.text.starts_with("Paid") || v.text == "Under way"))
    })
    .await?;
    eprintln!("paying through the provider: {:?}", result.text);
    phone.tap_id("done").await?;
    until("the outside invoice settled", 180, || async {
        let (state, _) = eco.invoice_state(OUTSIDE, &hash).await?;
        Ok((state == "SETTLED").then_some(()))
    })
    .await?;
    phone.back_to("receive").await?;
    // Less what it asked and fees of a few sat, once the lock's change is
    // back in the balance.
    // In msat: fees of under a sat may be paid.
    let after = until("the balance less the payment", 60, || async {
        let now = phone.balance_msat().await?;
        Ok((now < before - 2_000_000 && now > before - 2_100_000).then_some(now))
    })
    .await?;
    eprintln!("{after} msat held after paying 2000 sat through the provider from {before}");
    // Claimed by the provider with the preimage: paid, through it.
    opened(phone, "Paid over Lightning").await?;
    phone.tagged("state", "Paid", 180).await?;
    let through = phone.by_id("through", 10).await?;
    eprintln!("paid through {:?}", through.text);
    phone.back().await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// Paid at its static donation address, among the other ways on Receive
/// once the provider announced takes donations at its hub: an LNURL of the
/// provider's, its code in it, which the node outside pays while the app is
/// stopped. The provider pays the donation, its fee taken, in notes kept at
/// the hub, which the app takes once started again.
async fn donated(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    use bitcoin::bech32;

    let terms = eco.swaps_info().await?.donations;
    let terms = terms.context("the provider takes no donations")?;
    let code: PaymentCode = phone.code().await?.parse()?;
    let code = code.licash.context("a Licash code")?.to_string();
    phone.tap_id("receive").await?;
    phone.tap_id("segment Other").await?;
    // Listed once the provider is found, looked for as Receive opens.
    phone.by_id("way-donations", 120).await?;
    phone.tap_id("way-donations").await?;
    phone.tagged("way", "Donation address", 30).await?;
    let range = format!("{} sat to {} sat", in_sat(terms.min), in_sat(terms.max));
    phone.tagged("asking", &range, 10).await?;
    phone.wait("Paid to you by swaps", 10).await?;
    // In upper case, as a QR code holds it best: the app's very code, at
    // the URL payers reach the provider at.
    let shown = phone.qr(30).await?;
    ensure!(shown.starts_with("LNURL1"), "{shown} shown for donations");
    let (_, url) = bech32::decode(&shown)?;
    let url = String::from_utf8(url)?;
    ensure!(
        url == format!("{}/v1/lnurlp/{code}", terms.url),
        "{url} for the code {code}"
    );
    phone.tap("Back").await?;
    phone.home(30).await?;

    // Stopped, the app is paid as LNURL-pay has it.
    let before = phone.balance().await?;
    phone
        .shell(&format!("am force-stop {}", licash_e2e::phone::PACKAGE))
        .await?;
    let request = eco.get_json(&url).await?;
    ensure!(request["tag"] == "payRequest", "{request}");
    let callback = request["callback"].as_str().context("a callback")?;
    // Enough that the provider's fee on it covers the hub's on the notes
    // it spends, a flat fee however large: else it declines.
    let donated = 10_000;
    let invoice = eco
        .get_json(&format!("{callback}?amount={}", donated * 1_000))
        .await?;
    let pr = invoice["pr"]
        .as_str()
        .with_context(|| format!("{invoice}"))?;
    ensure!(
        eco.pay(OUTSIDE, pr).await??,
        "the node outside did not pay {pr}"
    );

    phone.launch().await?;
    phone.home(60).await?;
    let donated = Msat::sats(donated);
    let gets = donated - terms.fee.due(donated);
    // Resuming can also charge a note refresh fee. Check the donation
    // itself in Activity, where it is separate from that fee.
    until(
        "the balance to increase after the donation",
        120,
        || async { Ok((phone.balance().await? > before).then_some(())) },
    )
    .await?;
    opened(phone, "Received").await?;
    phone
        .tagged("amount", &format!("+{} sat", in_sat(gets)), 10)
        .await?;
    phone.tagged("state", "Received", 10).await?;
    phone.back().await?;
    phone.back_to("receive").await
}

/// `12,345.5`, as the app writes an amount in notes: its whole sat
/// thousands apart, its thousandths of a sat after a point, trailing zeros
/// dropped.
fn in_sat(amount: Msat) -> String {
    let whole = digits(amount.sat_floor());
    match amount.sub_sat().msat() {
        0 => whole,
        rest => format!("{whole}.{}", format!("{rest:03}").trim_end_matches('0')),
    }
}

/// `12,345`, as the app writes amounts.
fn digits(amount: u64) -> String {
    let text = amount.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Collect Bob's mailbox, for up to `secs`, until it holds payments: their
/// sum.
async fn collected(bob: &licash_e2e::Wallet, secs: u64) -> anyhow::Result<Msat> {
    until("a payment in Bob's mailbox", secs, || async {
        let collected = wallet::collect(bob, &Route::Direct).await?;
        let sum: Msat = collected.received.iter().map(|r| r.amount).sum();
        Ok((!sum.is_zero()).then_some(sum))
    })
    .await
}

/// From its first start: funded on Bitcoin twice, refusing what it cannot
/// pay, paying and paid at its hub, over Lightning, through its provider,
/// and given to.
async fn paid_and_pays(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let since = Instant::now();
    let hub = eco.hub(1);
    // The provider able to take every move from Bitcoin below at hub1,
    // which takes none itself.
    eco.stock_at(hub, 200_000).await?;
    let first = phone.launch().await?;
    eprintln!("first start in {first:?}");
    phone.onboard().await?;
    phone.connect(hub).await?;

    // Its code names the hub and its mailbox, nothing on Bitcoin; its
    // address on Bitcoin, in a tab of its own, bare, for any wallet; its
    // silent payment address under Receive's Other tab, the hub serving tweaks.
    let shown: PaymentCode = phone.code().await?.parse()?;
    ensure!(
        shown.address.is_none() && shown.silent.is_none(),
        "Bitcoin in {shown}"
    );
    let licash = shown.licash.clone().context("a Licash code")?;
    ensure!(licash.mailbox.is_some(), "no mailbox in {shown}");
    let code: PaymentCode = phone.bitcoin_code().await?.parse()?;
    ensure!(code.licash.is_none(), "a Licash code in {code}");
    let fallback = code.address.clone().context("a fallback address")?;
    let fallback = fallback.assume_checked().to_string();
    ensure!(code.silent.is_none(), "a silent payment address in {code}");
    let silent = phone.silent_address().await?;
    // A wallet with nothing yet: its first funding is a screen of its
    // own, which Home's card leads back to, to that same address, bare,
    // and one figure to send at least.
    phone.tap_id("setup-card-go").await?;
    phone
        .tagged("funding-title", "Fund your contract", 30)
        .await?;
    let asked = phone.by_id("funding-how-much", 10).await?;
    ensure!(
        asked.text.starts_with("Send at least 50,000 sat."),
        "{:?} asked for",
        asked.text
    );
    let guided = phone.qr(30).await?;
    ensure!(
        guided == format!("BITCOIN:{}", fallback.to_uppercase()),
        "{guided} guided to, {fallback} on Receive"
    );
    // Paid at the fallback address: its steps say it was seen, and Home,
    // once gone to, that it is on its way; then it is found in a block
    // and moved into the balance once asked, the next address shown from
    // then on.
    eco.send_to(&fallback, 30_000).await?;
    phone.tagged("funding-title", "Seen", 60).await?;
    phone.home(30).await?;
    phone.tagged("status", "Receiving 30,000 sat", 60).await?;
    eco.mine(1).await?;
    // Found on Bitcoin, all it holds: Home's balance is those sat, not
    // yet in notes.
    only_onchain(eco, phone, 30_000).await?;
    move_in(eco, phone).await?;
    settle(eco, phone, 1).await?;
    let moved_msat = phone.balance_msat().await?;
    // Opened, the move shows what it cost and through whom: the
    // provider's 5000 ppm and 500 for its claim's miners, and the miners'
    // of the move on Bitcoin, at what the chain's last blocks paid. The
    // balance is the coin less those.
    let (provider, network) = move_fees(phone).await?;
    ensure!(
        (600_000..=650_000).contains(&provider),
        "a provider fee of {provider} msat"
    );
    ensure!(
        (moved_msat + provider + network).abs_diff(30_000_000) < 20_000,
        "{moved_msat} msat of 30000 sat moved in, less {provider} and {network} msat"
    );
    phone.by_id("through", 10).await?;
    phone.back().await?;
    phone.back_to("receive").await?;
    let next: PaymentCode = phone.bitcoin_code().await?.parse()?;
    ensure!(next.address != code.address, "paid at, and shown again");
    ensure!(
        phone.silent_address().await? == silent,
        "another silent payment address"
    );

    let bob = eco.wallet("bob")?;
    bob.add_hub(hub).await?;
    let bobs = bob.payment_code(&[hub.to_owned()])?;
    // Check refusals before later payments.
    refused(eco, phone, &bobs).await?;

    // Paid at its silent payment address: found and moved in too.
    eco.pay_silent(&silent, 20_000).await?;
    eco.mine(1).await?;
    // Beside notes now: kept apart from the balance, said as onchain.
    mixed_balance(eco, phone, 20_000).await?;
    move_in(eco, phone).await?;
    settle(eco, phone, 2).await?;
    let held = phone.balance().await?;
    let held_msat = phone.balance_msat().await?;
    let (provider, network) = move_fees(phone).await?;
    ensure!(
        (held_msat - moved_msat + provider + network).abs_diff(20_000_000) < 20_000,
        "{} msat of 20000 sat moved in, less {provider} and {network} msat",
        held_msat - moved_msat
    );
    phone.back().await?;
    phone.back_to("receive").await?;
    silently(phone, &silent).await?;

    // It pays Bob at the hub, an amount it enters, to his mailbox.
    phone.link(&bobs.to_string()).await?;
    // Typed straight in: the field has the focus, untouched.
    until("the amount to type in", 10, || async {
        let views = phone.views().await?;
        Ok(views
            .iter()
            .any(|v| v.id == "amount" && v.focused)
            .then_some(()))
    })
    .await?;
    phone.type_text("5000").await?;
    // What it costs, as the wallet would pay it, and when it arrives,
    // before it is paid.
    let fee = until("the fee of 5000", 10, || async {
        let views = phone.views().await?;
        let fee = views.into_iter().find(|v| v.id == "fee");
        // In sat to the msat.
        Ok(fee.and_then(|v| match v.text.as_str() {
            "None" => Some(0),
            text => text.ends_with(" sat").then(|| msat_amount(text)),
        }))
    })
    .await?;
    eprintln!("paying 5000, fee: {fee} msat");
    // Whom it pays, no contact yet: his code's prefix and the first
    // characters of his own key, past the four every code here shares
    // (Send.kt `shortCode`).
    let text = bobs.to_string().to_lowercase();
    let body = text.strip_prefix("licash:").unwrap_or(&text);
    let data = body
        .strip_prefix("tlicash1")
        .expect("a test network's code");
    phone
        .tagged("to", &format!("tlicash1…{}", &data[4..10]), 10)
        .await?;
    phone.tagged("arrives", "Instantly", 10).await?;
    // A note for Bob, sealed for him alone.
    phone.fill_id("note-field", "for the pizza").await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sent", 60).await?;
    // Bob, kept as a contact once paid.
    phone.tap_id("save-contact").await?;
    phone.fill_id("contact-name", "Bob").await?;
    // Saved, Send ends: Home, with no Done to tap.
    phone.tap_id("save-contact-name").await?;
    phone.home(30).await?;
    ensure!(
        collected(&bob, 60).await? == Msat::sats(5_000),
        "Bob got other than 5000"
    );
    let notes = bob.payment_notes()?;
    ensure!(
        notes
            .values()
            .any(|n| n.text.as_deref() == Some("for the pizza") && n.from.is_none()),
        "Bob read no note: {notes:?}"
    );
    changed(phone, held, 30).await?;
    let after = phone.balance_msat().await?;
    // At most what was shown, to the msat: the wallet pays no more than it
    // quoted, the notes it makes counted.
    ensure!(
        (5_000_000..=5_000_000 + fee).contains(&(held_msat - after)),
        "{} msat spent paying 5000",
        held_msat - after
    );
    let after = phone.balance().await?;

    // Bob pays its code back, kept at the hub for the app, which takes it
    // there by itself: nothing mailed.
    let code: PaymentCode = phone.code().await?.parse()?;
    // With a note, and his code: the app shows the note.
    let thanks = PaymentNote {
        text: Some("thanks".into()),
        from: bobs.licash.clone(),
    };
    let paid = wallet::pay(&bob, &code, Some(Msat::sats(3_000)), &thanks).await?;
    ensure!(paid.paid.kept, "not kept at the hub: {paid:?}");
    let now = changed(phone, after, 90).await?;
    ensure!(now == after + 3_000, "{now} held after 3000 received");
    let lines = history(phone).await?;
    ensure!(
        lines.iter().any(|v| v.text == "Received"),
        "no payment received in the history"
    );
    ensure!(
        lines
            .iter()
            .any(|v| v.id == "row-memo" && v.text == "thanks"),
        "no note shown in the history"
    );
    phone.back_to("receive").await?;
    contact(phone, &bob).await?;
    separate_code(phone, &bob).await?;
    referenced(phone, &bob, &bobs).await?;
    mark(since, "funded, refusing, paying and paid at its hub");

    lightning(eco, phone).await?;
    mark(since, "Lightning");
    paid_through_provider(eco, phone).await?;
    mark(since, "paid through its provider");
    donated(eco, phone).await?;
    mark(since, "given to");
    Ok(())
}

/// A fresh app onboarded at hub1 and paid 50 000 sat on Bitcoin, moved
/// into notes: where what an app in use does starts. Its silent payment
/// address.
async fn funded(eco: &Eco, phone: &Phone) -> anyhow::Result<String> {
    let hub = eco.hub(1);
    eco.stock_at(hub, 200_000).await?;
    phone.launch().await?;
    phone.onboard().await?;
    phone.connect(hub).await?;
    let silent = phone.silent_address().await?;
    let code: PaymentCode = phone.bitcoin_code().await?.parse()?;
    let fallback = code.address.context("a fallback address")?;
    eco.send_to(&fallback.assume_checked().to_string(), 50_000)
        .await?;
    eco.mine(1).await?;
    move_in(eco, phone).await?;
    settle(eco, phone, 1).await?;
    Ok(silent)
}

/// The bearer note the QR code on screen shows, read as a camera reads
/// it: whole at once if static, else from the frames of an animated one,
/// taken as the screen passes them.
async fn bearer_on_screen(phone: &Phone) -> anyhow::Result<BearerNote> {
    let mut reader = BearerReader::new();
    let start = Instant::now();
    let mut progress = 0;
    while start.elapsed() < Duration::from_secs(120) {
        let Ok(text) = phone.qr(2).await else {
            continue;
        };
        match reader.read(&text) {
            BearerRead::NotAFrame => return Ok(text.parse()?),
            BearerRead::Progress { percent } => {
                if percent == progress {
                    // Shift by a frame if screenshots keep sampling the same part of the loop.
                    let ms = licash_wallet::frames::FRAME_MS;
                    tokio::time::sleep(Duration::from_millis(ms.into())).await;
                }
                progress = percent;
            }
            BearerRead::Complete(note) => return Ok(note),
            BearerRead::Invalid(e) => anyhow::bail!("frames of no bearer note: {e}"),
        }
    }
    anyhow::bail!("a bearer note's code not read after 120 s ({progress}% recovered)")
}

/// Home's Send, in its Bearer note mode: straight on the amount of a note to make.
async fn send_bearer(phone: &Phone) -> anyhow::Result<()> {
    phone.tap_id("send").await?;
    phone.tap_id("segment Bearer note").await
}

/// A bearer note's screen, opened from Activity, left for Activity, and
/// Home from there.
async fn left_bearers(phone: &Phone) -> anyhow::Result<()> {
    phone.back_to("history").await?;
    phone.back().await?;
    phone.home(30).await
}

/// The bearer note waiting, opened from Activity's Pending filter: its screen.
async fn open_waiting_bearer(phone: &Phone) -> anyhow::Result<()> {
    phone.tap_id("activity").await?;
    phone.by_id("history", 30).await?;
    phone.tap_id("segment Pending").await?;
    let row = phone.wait("Waiting", 60).await?;
    phone.tap_view(&row).await
}

/// The msat of the first amount in `text`, a sat amount as the app shows
/// it, a fee's share of its amount or other words after it left out.
fn msat_of(text: &str) -> u64 {
    msat_amount(text.split(" sat").next().unwrap_or(text))
}

/// A bearer note of `sat` made in Send's Bearer note mode, its code read from the
/// screen, Home after: with the fee the make step said, in msat, which is
/// exact, not an estimate.
async fn made_bearer(phone: &Phone, sat: u64) -> anyhow::Result<(BearerNote, u64)> {
    send_bearer(phone).await?;
    phone.by_id("bearer-warning", 30).await?;
    phone.fill_id("amount", &sat.to_string()).await?;
    // The core's quote for the amount: the fee making it charges, and what taking it costs.
    let said = phone.by_id("fee", 30).await?;
    ensure!(
        !said.text.contains("Up to"),
        "{:?} said of the fee to make a note of {sat}, not an exact one",
        said.text
    );
    // "None" reads as 0.
    let fee = msat_of(&said.text);
    let taking = phone.by_id("bearer-take-fee", 10).await?;
    ensure!(
        !taking.text.is_empty(),
        "no cost to take a note of {sat} said"
    );
    phone.tap_id("confirm").await?;
    let shown = phone.by_id("bearer-amount", 60).await?;
    ensure!(
        amount(&shown.text) == sat,
        "{:?} shown for {sat}",
        shown.text
    );
    let note = bearer_on_screen(phone).await?;
    ensure!(
        note.amount() == Msat::sats(sat),
        "{} made for {sat} sat",
        note.amount()
    );
    phone.tap_id("done").await?;
    phone.home(30).await?;
    Ok((note, fee))
}

/// An app with nothing: a bearer note of a wallet of the command line taken
/// by opening its text; its own, made in Send's Bearer note mode, read off the
/// screen, listed as waiting, taken by another wallet, and found claimed on
/// the list's refresh; and another, taken back from the list.
async fn bearer_notes(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let since = Instant::now();
    let hub = eco.hub(1);
    let maker = eco.wallet("maker")?;
    eco.pay_in(&maker, hub, 30_000).await?;
    phone.launch().await?;
    phone.onboard().await?;
    phone.connect(hub).await?;
    mark(since, "app and maker ready");

    // Text handed over as any link is: previewed as it is, its amount whole,
    // with the fee to take it said and on the button, and taken.
    let made = maker.make_bearer(hub, Msat::sats(10_000)).await?;
    let text = made.text.context("the text of a bearer note made")?;
    phone.link(&text).await?;
    let preview = phone.by_id("paying", 60).await?;
    ensure!(
        msat_amount(&preview.text) == 10_000_000 && preview.text == "10,000.000 sat",
        "{:?} shown for a note of 10000 sat",
        preview.text
    );
    let fee = msat_of(&phone.by_id("fee", 10).await?.text);
    ensure!(
        (1..=500_000).contains(&fee),
        "{fee} msat to take a note of 10000 sat"
    );
    // The button's words are its own view's, the tag on the one around it.
    let button = phone.wait("Take, ", 10).await?;
    ensure!(
        button.text.ends_with(" fee"),
        "{:?} on the button to take a note",
        button.text
    );
    ensure!(
        msat_of(button.text.trim_start_matches("Take, ")) == fee,
        "{:?} on the button, a fee of {fee} msat said",
        button.text
    );
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Received 10,000 sat", 60).await?;
    let said = phone.wait("Fee ", 10).await?;
    ensure!(
        msat_of(said.text.trim_start_matches("Fee ")) == fee,
        "{:?} said of the fee, {fee} msat on the preview",
        said.text
    );
    phone.tap_id("done").await?;
    phone.home(30).await?;
    phone.wait_balance(9_500..=10_000, 60).await?;
    // Its line in the history is the note's amount, its fee in the details.
    let lines = history(phone).await?;
    ensure!(
        lines.iter().any(|v| v.text == "+10,000.000 sat"),
        "no line of +10,000.000 sat in the history"
    );
    phone.back_to("receive").await?;
    opened(phone, "Received").await?;
    phone.tagged("amount", "+10,000 sat", 10).await?;
    let paid = phone.by_id("fee", 10).await?;
    ensure!(
        msat_of(&paid.text) == fee,
        "{:?} fee in the details, {fee} msat on the preview",
        paid.text
    );
    let gained = phone.by_id("gained", 10).await?;
    ensure!(
        msat_of(&gained.text) == 10_000_000 - fee,
        "{:?} added to the balance, a fee of {fee} msat",
        gained.text
    );
    phone.back().await?;
    phone.back_to("receive").await?;
    mark(since, "a bearer note taken");

    // Taken twice: said so, not offered again.
    phone.link(&text).await?;
    phone.by_id("ask", 60).await?;
    phone.tap_id("done").await?;
    phone.home(30).await?;
    let held = phone.balance().await?;

    // Made: its code shows the amount and carries the note whole.
    let (note, quoted) = made_bearer(phone, 2_000).await?;
    let after = phone.balance().await?;
    ensure!(
        (2_000..=2_000 + NOTES_UPKEEP + 100).contains(&(held - after)),
        "{} left the balance for a bearer note of 2000",
        held.saturating_sub(after)
    );
    // Its line waits, under Pending too.
    open_waiting_bearer(phone).await?;
    phone.by_id("bearer-code", 30).await?;
    left_bearers(phone).await?;
    mark(since, "a bearer note made");

    // Waiting in Activity while nobody takes it.
    let carol = eco.wallet("carol")?;
    carol.add_hub(hub).await?;
    let taken = carol.take_bearer(&note).await?;
    ensure!(
        taken.received.amount <= Msat::sats(2_000) && taken.received.amount > Msat::sats(1_900),
        "{} taken of 2000 sat",
        taken.received.amount
    );
    // Opening it asks the hub: the note is claimed, not waiting.
    open_waiting_bearer(phone).await?;
    phone.wait("Claimed by someone", 60).await?;
    phone.gone("bearer-take-back", 5).await?;
    left_bearers(phone).await?;
    // Its line says it was taken, and the fee the make step said, no more or less.
    opened(phone, "Bearer note").await?;
    let charged = msat_of(&phone.by_id("fee", 10).await?.text);
    ensure!(
        charged == quoted,
        "{charged} msat of fee on the made note's line, {quoted} msat said before making it"
    );
    phone.back().await?;
    phone.back_to("receive").await?;
    mark(since, "a bearer note claimed");

    // Another, recovered from the list by its maker.
    let before = phone.balance().await?;
    let _ = made_bearer(phone, 1_000).await?;
    open_waiting_bearer(phone).await?;
    // Its code drawn first, which moves Take back down, then Take back
    // until it asks: in CI one tap was lost.
    phone.by_id("bearer-code", 30).await?;
    phone
        .tap_id_until("bearer-take-back", "bearer-confirm", 10)
        .await?;
    phone.tap_id("bearer-confirm").await?;
    phone.tagged("bearer-said", "Taken back", 60).await?;
    left_bearers(phone).await?;
    // Back, less the hub's fee and the notes' upkeep.
    let back = phone.balance().await?;
    ensure!(
        before.saturating_sub(back) <= NOTES_UPKEEP + 100,
        "{back} held after taking back a note, {before} before"
    );
    mark(since, "a bearer note taken back");
    Ok(())
}

/// An app in use: its hub down a while, other hubs found and paid at, cash
/// out to Bitcoin, bridges found and paid through, and all of it, hub2's
/// notes and the bridge's too, back from its backup.
async fn outlasts_and_reaches(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let since = Instant::now();
    let hub = eco.hub(1);
    let silent = funded(eco, phone).await?;
    mark(since, "funded");
    let bob = eco.wallet("bob")?;
    bob.add_hub(hub).await?;
    let bobs = bob.payment_code(&[hub.to_owned()])?;
    hub_down(eco, phone, &bob, &bobs).await?;
    mark(since, "its hub down");
    found_hubs(phone).await?;
    cashed_out(eco, phone).await?;
    mark(since, "hubs found, cashed out");
    visited(eco, phone).await?;
    mark(since, "paid at hub2");
    adopted_bridge(phone).await?;
    bridged(eco, phone).await?;
    mark(since, "bridges");
    restored(phone, hub, &silent).await?;
    mark(since, "restored");
    Ok(())
}

/// An app in use, paid in many small amounts: its notes protected by a
/// contract, what it all came to, started again, its logs, its network,
/// its guide, and back from its backup, the contract with it.
async fn protected_and_restored(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let since = Instant::now();
    let hub = eco.hub(1);
    let silent = funded(eco, phone).await?;
    mark(since, "funded");
    // Many small payments, kept at the hub for it: notes of many sizes,
    // more than a claim names, as a wallet in use has (contracted).
    let bob = eco.wallet("bob")?;
    const PAID: [u64; 8] = [1_111, 2_222, 333, 4_444, 555, 777, 1_999, 3_001];
    let total: u64 = PAID.iter().sum();
    eco.pay_in(&bob, hub, total + 1_000).await?;
    let code: PaymentCode = phone.code().await?.parse()?;
    let held = phone.balance().await?;
    for sat in PAID {
        let paid = wallet::pay(&bob, &code, Some(Msat::sats(sat)), &PaymentNote::default()).await?;
        ensure!(paid.paid.kept, "not kept at the hub: {paid:?}");
    }
    phone
        .wait_balance(held + total - NOTES_UPKEEP..=held + total, 120)
        .await?;
    mark(since, "paid in small amounts");
    toured(phone, true).await?;

    contracted(eco, phone).await?;
    mark(since, "protected");
    stats(phone).await?;

    // Started again: at once, holding the same, less what keeping its
    // notes few may cost meanwhile.
    let held = phone.balance().await?;
    let again = phone.launch().await?;
    ensure!(again < Duration::from_secs(10), "{again:?} to start again");
    phone
        .wait_balance(held.saturating_sub(NOTES_UPKEEP)..=held, 30)
        .await?;
    logs(phone).await?;
    network(phone).await?;
    toured(phone, false).await?;
    mark(since, "started again, logs, network, tour");
    restored(phone, hub, &silent).await?;
    mark(since, "restored");
    Ok(())
}

/// An app in use, its savings withdrawn to cold storage twice, each time
/// to a new address of it; then its notes at its hub handed to a recovery
/// device, a wallet of its owner's with contracts, frozen there until the
/// device discards them.
async fn cold_and_recovery_device(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let since = Instant::now();
    let hub = eco.hub(1);
    funded(eco, phone).await?;
    mark(since, "funded");
    let bob = eco.wallet("bob")?;
    eco.pay_in(&bob, hub, 40_000).await?;
    let bobs = bob.payment_code(&[hub.to_owned()])?;
    withdrawn_to_cold(eco, phone, &bob).await?;
    mark(since, "withdrawn to cold storage");
    handed_to_device(eco, phone, &bob, &bobs).await?;
    mark(since, "handed to a recovery device");
    Ok(())
}

/// What the wallet `wallet` of Bitcoin Core's received at `address`,
/// confirmed, in sat.
async fn received_at(eco: &Eco, wallet: &str, address: &str) -> anyhow::Result<u64> {
    let btc = eco
        .in_wallet(wallet, "getreceivedbyaddress", json!([address, 1]))
        .await?;
    let btc = btc.as_f64().context("an amount")?;
    Ok(bitcoin::Amount::from_btc(btc)?.to_sat())
}

/// Wait for the address `address` of the wallet `wallet` of Bitcoin
/// Core's to be paid, mining what the withdrawal puts in the mempool: what
/// it received.
async fn withdrawn(eco: &Eco, wallet: &str, address: &str) -> anyhow::Result<u64> {
    until(&format!("a withdrawal to {address}"), 600, || async {
        mine(eco).await?;
        let paid = received_at(eco, wallet, address).await?;
        Ok((paid > 0).then_some(paid))
    })
    .await
}

/// Wait for the cold storage page to count `sat` there.
async fn counted(phone: &Phone, sat: u64) -> anyhow::Result<()> {
    let shown = std::cell::RefCell::new(String::new());
    until(&format!("{sat} counted in cold storage"), 120, || async {
        let view = phone.by_id("cold-balance", 30).await?;
        let counted = amount(&view.text) == sat;
        *shown.borrow_mut() = view.text;
        Ok(counted.then_some(()))
    })
    .await
    .with_context(|| format!("{:?} counted", shown.borrow()))
}

/// Cold storage set up with the account key of a taproot wallet of Bitcoin
/// Core's, a tpub, its kind of address chosen: past the threshold, all but
/// what is kept withdrawn to the wallet's first address, found paid by
/// Core and counted by the app; past it again once Bob pays, to its
/// second, the first never paid again. Then stopped.
async fn withdrawn_to_cold(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
) -> anyhow::Result<()> {
    const THRESHOLD: u64 = 30_000;
    const KEEP: u64 = 10_000;
    provider_pays(eco, 100_000).await?;
    let (cold, key) = eco.core_wallet("cold", "tr").await?;
    let mut addresses = Vec::new();
    for _ in 0..2 {
        let address = eco
            .in_wallet(&cold, "getnewaddress", json!(["", "bech32m"]))
            .await?;
        addresses.push(address.as_str().context("an address")?.to_owned());
    }
    let [first, second] = &addresses[..] else {
        unreachable!()
    };
    let held = phone.balance().await?;
    ensure!(held > THRESHOLD, "{held} held, not past {THRESHOLD}");

    phone.tap("Settings").await?;
    let entry = phone.scroll_to_id("cold").await?;
    phone.tap_view(&entry).await?;
    phone.retype_id("cold-key", &key).await?;
    phone.tap("Taproot").await?;
    phone.scroll_to_id("cold-threshold").await?;
    phone
        .retype_id("cold-threshold", &THRESHOLD.to_string())
        .await?;
    phone.scroll_to_id("cold-keep").await?;
    phone.retype_id("cold-keep", &KEEP.to_string()).await?;
    phone.scroll_to_id("cold-fee").await?;
    phone.retype_id("cold-fee", "20").await?;
    // Reviewed before it is saved: the key and kind of address to compare
    // with the cold wallet's own, saved only once they are said to match.
    let review = phone.scroll_to_id("cold-review").await?;
    ensure!(
        !phone.has("cold-save").await?,
        "saved before it was reviewed"
    );
    phone.tap_view(&review).await?;
    let shown = phone.by_id("cold-review-key", 30).await?;
    ensure!(shown.text == key, "{:?} to review, {key} typed", shown.text);
    phone.tagged("cold-review-script", "Taproot", 10).await?;
    let matches = phone.scroll_to_id("toggle Matches my cold storage").await?;
    phone.tap_view(&matches).await?;
    let save = phone.scroll_to_id("cold-save").await?;
    phone.tap_view(&save).await?;
    // Set, and withdrawing at once past the threshold: the next address
    // Core's first, or its second once the withdrawal to the first is
    // under way, the app's taproot addresses of the key Core's.
    let next = until("an address of Core's next", 60, || async {
        let shown = phone.by_id("cold-next", 30).await?.text;
        Ok([first, second].contains(&&shown).then_some(shown))
    })
    .await?;
    eprintln!("cold storage set, next address {next}");

    // Withdrawn on a sync: all but what is kept, less what keeping its
    // notes few may cost meanwhile.
    let paid = withdrawn(eco, &cold, first).await?;
    eprintln!("withdrawn to cold storage: {paid} of {held} held");
    ensure!(
        (held - KEEP - NOTES_UPKEEP..=held - KEEP).contains(&paid),
        "{paid} withdrawn of {held}, keeping {KEEP}"
    );
    // Its fee paid from what is kept.
    phone.back_to("cold").await?;
    phone.back_to("receive").await?;
    phone.wait_balance(KEEP / 2..=KEEP, 120).await?;
    let kept = phone.balance().await?;
    phone.tap("Settings").await?;
    let entry = phone.scroll_to_id("cold").await?;
    phone.tap_view(&entry).await?;
    counted(phone, paid).await?;
    phone.tagged("cold-next", second, 60).await?;
    phone.gone("cold-pending", 60).await?;
    phone.back_to("cold").await?;
    phone.back_to("receive").await?;

    // Bob pays it past the threshold again: withdrawn to the second
    // address, the first paid once.
    let code: PaymentCode = phone.code().await?.parse()?;
    let paying = Msat::sats(30_000);
    let bobs = wallet::pay(bob, &code, Some(paying), &PaymentNote::default()).await?;
    ensure!(bobs.paid.kept, "not kept at the hub: {bobs:?}");
    phone.tap("Settings").await?;
    let entry = phone.scroll_to_id("cold").await?;
    phone.tap_view(&entry).await?;
    let again = withdrawn(eco, &cold, second).await?;
    eprintln!("withdrawn to cold storage again: {again}, {kept} kept before");
    let due = kept + 30_000 - KEEP;
    ensure!(
        (due - NOTES_UPKEEP..=due).contains(&again),
        "{again} withdrawn again, {due} due"
    );
    ensure!(
        received_at(eco, &cold, first).await? == paid,
        "the first address paid again"
    );
    counted(phone, paid + again).await?;

    // Stopped: its empty form shown again, to review, what it holds left there.
    let stop = phone.scroll_to_id("cold-clear").await?;
    phone.tap_view(&stop).await?;
    phone.by_id("cold-review", 30).await?;
    ensure!(!phone.has("cold-save").await?, "saved with an empty form");
    phone.back_to("cold").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// The export the sheet open makes once confirmed, shared as a file, read
/// where the app wrote it, and imported by `device`: what the app said it exported, in
/// notes and msat, and what the device imported. Back on the recovery
/// device's page, the hub frozen.
async fn imported_by(
    phone: &Phone,
    device: &licash_e2e::Wallet,
) -> anyhow::Result<(usize, u64, licash_wallet::Imported)> {
    phone.tap_id("confirm-export").await?;
    let said = phone.by_id("exported", 120).await?;
    // "N notes worth X sat. Send this to the recovery device ..."
    let (notes, worth) = (said.text.split_once(" notes worth "))
        .and_then(|(notes, rest)| Some((notes.parse().ok()?, rest.split_once(" sat")?.0)))
        .with_context(|| format!("{:?} said of the export", said.text))?;
    let worth = msat_amount(worth);
    // Shared as a file: Android's chooser over the app, then left. Tapped
    // again while the file is still written, the button not yet enabled.
    until("Android's chooser over the export", 60, || async {
        phone.tap_id("share-export").await?;
        Ok(phone.gone("export-done", 5).await.ok())
    })
    .await?;
    phone.back_to("export-done").await?;
    phone.tap_id("export-done").await?;
    phone.by_id("frozen-hub", 30).await?;
    // What it shared, read where it wrote it.
    let shared = phone.last_shared("exports").await?;
    let imported = device.import_notes(&hex::decode(shared.trim())?)?;
    Ok((notes, worth, imported))
}

/// Its notes at its hub handed to a recovery device by the pairing code
/// the device shows: imported there whole. Frozen, the app pays nothing
/// there, and still receives: exported again, what arrived since is
/// imported. Started again, still frozen; unfrozen once the device
/// discarded them, it pays there again.
async fn handed_to_device(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
    bobs: &PaymentCode,
) -> anyhow::Result<()> {
    let hub = eco.hub(1);
    let device = eco.wallet("device")?;
    // The hub's keysets known, to import its notes.
    device.add_hub(hub).await?;
    let pairing = device.pairing()?.code();
    phone.tap("Settings").await?;
    let entry = phone.scroll_to_id("recovery-device").await?;
    phone.tap_view(&entry).await?;
    phone.scroll_to_id("pairing-code").await?;
    // Type the long code in pieces from the first attempt.
    phone.retype_id("pairing-code", &pairing).await?;
    phone.tap_id("export-to-device").await?;
    let (notes, worth, imported) = imported_by(phone, &device).await?;
    eprintln!("exported {notes} notes worth {worth} msat, imported {imported:?}");
    ensure!(
        imported.added == notes && imported.amount.msat() == worth && imported.unknown == 0,
        "{imported:?} imported, {notes} notes worth {worth} msat exported"
    );
    phone.back_to("recovery-device").await?;
    phone.back_to("receive").await?;

    // Frozen: paying at its hub refused, nothing spent.
    let held = phone.balance().await?;
    let mut asking = bobs.clone();
    asking.amount = Some(Msat::sats(1_000));
    phone.link(&asking.to_string()).await?;
    phone.tap_id("confirm").await?;
    let told = until("what became of paying at a frozen hub", 60, || async {
        let views = phone.views().await?;
        Ok(views
            .into_iter()
            .find(|v| v.id == "ask" || v.id == "result"))
    })
    .await?;
    eprintln!(
        "paying at a frozen hub, told {:?}: {:?}",
        told.id, told.text
    );
    ensure!(
        told.id == "ask",
        "told {:?} paying at a frozen hub",
        told.text
    );
    phone.tap_id("cancel").await?;
    phone.home(10).await?;
    ensure!(phone.balance().await? == held, "spent at a frozen hub");

    // Received there all the same, and exported again: what arrived since
    // imported, nothing else new.
    let code: PaymentCode = phone.code().await?.parse()?;
    let paid = wallet::pay(bob, &code, Some(Msat::sats(2_000)), &PaymentNote::default()).await?;
    ensure!(paid.paid.kept, "not kept at the hub: {paid:?}");
    phone.wait_balance(held + 2_000..=held + 2_000, 120).await?;
    phone.tap("Settings").await?;
    let entry = phone.scroll_to_id("recovery-device").await?;
    phone.tap_view(&entry).await?;
    phone.tap_id("export-again").await?;
    let (_, again, more) = imported_by(phone, &device).await?;
    ensure!(
        again == worth + 2_000_000 && more.amount == Msat::sats(2_000),
        "{more:?} imported again of {again} msat exported, {worth} before"
    );
    phone.back_to("recovery-device").await?;
    phone.back_to("receive").await?;

    // Started again: still frozen.
    phone.launch().await?;
    phone.home(30).await?;
    phone.tap("Settings").await?;
    let entry = phone.scroll_to_id("recovery-device").await?;
    phone.tap_view(&entry).await?;
    phone.by_id("frozen-hub", 30).await?;

    // Discarded on the device, then unfrozen: it pays there again.
    ensure!(
        device.discard_imported(&imported.source)? > 0,
        "nothing discarded on the device"
    );
    phone.tap_id("unfreeze").await?;
    phone.tap_id("confirm-unfreeze").await?;
    phone.gone("frozen-hub", 30).await?;
    phone.by_id("pairing-code", 30).await?;
    phone.back_to("recovery-device").await?;
    phone.back_to("receive").await?;
    phone.link(&asking.to_string()).await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sent", 60).await?;
    phone.tap_id("done").await?;
    ensure!(
        collected(bob, 60).await? == Msat::sats(1_000),
        "Bob got other than 1000"
    );
    phone.home(10).await?;
    Ok(())
}

/// The wallet chooses the open bridge announced on the stack's relay
/// itself, from Connected apps: its page opens, an empty account. Forgotten
/// again, as the bridge for its owner alone is added below.
async fn adopted_bridge(phone: &Phone) -> anyhow::Result<()> {
    phone.tap("Settings").await?;
    phone.tap_id("bridges").await?;
    let get = phone.scroll_to_id("adopt-bridge").await?;
    phone.tap_view(&get).await?;
    phone.tap_id("adopt-bridge-confirm").await?;
    phone.tagged("bridge-balance", "0 sat", 120).await?;
    let remove = phone.scroll_to_id("remove-bridge").await?;
    phone.tap_view(&remove).await?;
    phone.tap_id("confirm").await?;
    // Back at the bridges' page, which offers the account again.
    phone.by_id("adopt-bridge", 30).await?;
    phone.tap("Back").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// An account at the bridge at hub 1 kept for its owner alone, added with
/// the pairing code its operator reads out: topped up in notes at hub 1, an
/// app connected with the URI it copies, paid from outside at its Lightning
/// Address, which Receive shows, then frozen and its notes exported to the
/// app.
async fn bridged(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let bridge = eco.bridge2();
    // Paid through the provider, which holds notes at its hub, hub 1.
    eco.bridge_ready(bridge, eco.hub(1), 2_000).await?;
    // Renewed: a code to pair with however often the stack ran.
    let pairing = eco
        .exec("bridge2", &["licash-bridge", "pairing", "--renew"])
        .await?;
    let pairing = String::from_utf8(pairing)?.trim().to_owned();
    ensure!(!pairing.is_empty(), "no pairing code printed");
    phone.tap("Settings").await?;
    phone.tap_id("bridges").await?;
    phone.fill_id("bridge-url", bridge).await?;
    phone.fill_id("bridge-pairing", &pairing).await?;
    // The stack's bridge is reached over plain HTTP.
    phone.tap_id("toggle Allow plain HTTP").await?;
    phone.tap_id("add-bridge").await?;
    // Added, its page open: nothing in the account yet.
    phone.tagged("bridge-balance", "0 sat", 60).await?;

    // Topped up in notes at hub 1, from a sheet of its own which says where
    // the money comes from: credited whole.
    phone.tap_id("bridge-top-up").await?;
    phone.wait("Paid from what you hold at", 10).await?;
    phone.fill_id("bridge-top-up-amount", "2000").await?;
    phone.tap_id("bridge-top-up-confirm").await?;
    phone.tagged("bridge-top-up-said", "Topped up", 60).await?;
    phone.back().await?;
    phone.gone("bridge-top-up-confirm", 10).await?;
    let topped = bridge_balance(phone, 0).await?;
    ensure!(topped == 2_000, "{topped} sat credited of 2000");

    // An app connected: its URI copied, pasted as into the app (in a
    // field of the page's, left before it is imported).
    let connect = phone.scroll_to_id("connect-app").await?;
    phone.tap_view(&connect).await?;
    phone.fill_id("app-name", "Zapper").await?;
    phone.tap_id("connect").await?;
    phone.tap_id("copy-uri").await?;
    phone.copied().await?;
    phone.tap_id("connected-done").await?;
    phone.by_id("bridge-app", 30).await?;
    // The bridges' page, its sheet gone.
    phone.back_past_sheet_to("bridge").await?;
    phone.scroll_to_id("import-text").await?;
    let pasted = phone.paste_id("import-text").await?;
    ensure!(
        pasted.starts_with("nostr+walletconnect://"),
        "{pasted:?} pasted"
    );

    // Its Lightning Address, named, at the URL it is published at: the
    // bridges' page opened again, what was pasted gone with it. Left by
    // the system's back, its own Back scrolled out of sight above: a press
    // the keyboard, said shown though none is drawn on CI, may take first.
    phone.back_past_sheet_to("bridges").await?;
    phone.tap_id("bridges").await?;
    phone.tap_id("bridge").await?;
    // Given a Lightning Address as it was added, at random, then renamed.
    let host = bridge.strip_prefix("http://").unwrap_or(bridge);
    let given = until("a Lightning Address given at adding", 30, || async {
        let views = phone.views().await?;
        Ok((views.into_iter())
            .find(|v| v.id == "bridge-address" && v.text.ends_with(&format!("@{host}"))))
    })
    .await?;
    ensure!(
        !given.text.starts_with("phone@"),
        "{:?} given at random",
        given.text
    );
    // Cleared, then named by hand.
    phone.tap_id("bridge-address").await?;
    phone.tap("Clear").await?;
    phone.tagged("bridge-address", "None", 30).await?;
    phone.tap_id("bridge-address").await?;
    phone.fill_id("address-name", "phone").await?;
    phone.tap_id("save-address").await?;
    phone
        .tagged("bridge-address", &format!("phone@{host}"), 30)
        .await?;
    // A zap key set by its npub, shown short: the address takes zaps for it.
    phone.tap_id("bridge-zap-key").await?;
    phone
        .fill_id(
            "zap-key",
            "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6",
        )
        .await?;
    phone.tap_id("save-zap-key").await?;
    phone
        .tagged("bridge-zap-key", "npub180cvv07…yjh6w6", 30)
        .await?;
    // Shown on Receive, under its Other tab.
    phone.back_past_sheet_to("bridge").await?;
    phone.tap("Back").await?;
    phone.back_to("receive").await?;
    phone.tap_id("receive").await?;
    phone.tap_id("segment Other").await?;
    phone.by_id("way-address", 60).await?;
    phone.tap_id("way-address").await?;
    phone
        .tagged("lightning-address", &format!("phone@{host}"), 30)
        .await?;
    phone.tap("Back").await?;
    phone.home(30).await?;
    // Paid there from outside, as LNURL-pay has it: through the provider,
    // which pays the bridge in notes it holds at hub 1.
    let pay = eco
        .get_json(&format!("{bridge}/.well-known/lnurlp/phone"))
        .await?;
    ensure!(pay["tag"] == "payRequest", "{pay}");
    ensure!(pay["allowsNostr"] == true, "{pay} takes no zaps");
    let callback = pay["callback"].as_str().context("a callback")?;
    let invoice = eco.get_json(&format!("{callback}?amount=1000000")).await?;
    let pr = invoice["pr"]
        .as_str()
        .with_context(|| format!("{invoice}"))?;
    ensure!(
        eco.pay(OUTSIDE, pr).await??,
        "the node outside did not pay {pr}"
    );
    phone.tap("Settings").await?;
    phone.tap_id("bridges").await?;
    phone.tap_id("bridge").await?;
    // Its page left by the arrow above it: back on the bridges' list, not
    // on Settings' first page.
    phone.by_id("bridge-balance", 30).await?;
    phone.tap("Back").await?;
    phone.by_id("bridge", 30).await?;
    phone.tap_id("bridge").await?;
    let paid = bridge_balance(phone, topped).await?;
    ensure!(
        (topped + 900..=topped + 1_000).contains(&paid),
        "{} sat credited of 1000",
        paid - topped
    );

    // Frozen, its notes exported to the app: imported, of a hub it uses.
    let export = phone.scroll_to_id("export-bridge").await?;
    phone.tap_view(&export).await?;
    phone.tap_id("confirm").await?;
    let said = phone.by_id("confirmed", 120).await?;
    ensure!(
        said.text.contains(" imported")
            && !said.text.starts_with("0 sat")
            && !said.text.contains("left out"),
        "{:?} said of the export",
        said.text
    );
    phone.tap("Done").await?;
    phone.back_past_sheet_to("bridge").await?;
    phone.scroll_to_id("imported").await?;
    phone.back_to("bridges").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// The balance of the bridge account whose page is open, in sat, once
/// above `above`: the page left and opened again until it is, as it reads
/// the account as it opens.
async fn bridge_balance(phone: &Phone, above: u64) -> anyhow::Result<u64> {
    until(
        &format!("a bridge account above {above} sat"),
        180,
        || async {
            phone.back().await?;
            phone.tap_id("bridge").await?;
            let shown = until("the account read", 30, || async {
                let view = phone.by_id("bridge-balance", 10).await?;
                Ok(view.text.ends_with(" sat").then_some(amount(&view.text)))
            })
            .await?;
            Ok((shown > above).then_some(shown))
        },
    )
    .await
}

/// Tor found on the first page of Settings, as the Network row says it is
/// off (by default); its switch and Bitcoin behind it, and Back from Bitcoin
/// to Network, then to the first page.
async fn network(phone: &Phone) -> anyhow::Result<()> {
    phone.launch().await?;
    phone.tap("Settings").await?;
    let row = phone.scroll_to_id("network").await?;
    phone.wait("Tor off", 10).await?;
    phone.tap_view(&row).await?;
    // The switch, said by what it does.
    phone.wait("Hides where you are, slower", 10).await?;
    phone.tap_id("chain").await?;
    phone.back_to("chain").await?;
    phone.back_to("network").await?;
    Ok(())
}

/// The onboarding again, from Settings, for a wallet in use: the tour,
/// ending on the guide to a vault if `offered` (holding notes, no vault
/// yet), else on Done alone (a vault protecting: it would be guided to
/// fund another). Left with Done, the guide not asked for.
async fn toured(phone: &Phone, offered: bool) -> anyhow::Result<()> {
    phone.launch().await?;
    ensure!(
        !phone.has("funding").await?,
        "a wallet in use guided unasked"
    );
    phone.tap("Settings").await?;
    phone.tap_id("how-it-works").await?;
    // Skip leaves a replay: its last page is come to a page at a time.
    until("the tour's last page", 30, || async {
        if phone.has("tour-done").await? {
            return Ok(Some(()));
        }
        phone.tap_id("tour-next").await?;
        Ok(None)
    })
    .await?;
    ensure!(
        phone.has("guide-start").await? == offered,
        "the guide to a vault offered: {}, expected {offered}",
        !offered
    );
    phone.tap_id("tour-done").await?;
    phone.gone("tour-done", 10).await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// Backed up from Settings, deleted and brought back from the first
/// screen: from its backup file, all it held; from its 24 words, past the
/// phone's own backup they find, its keys, the same silent payment address.
async fn restored(phone: &Phone, hub: &str, silent: &str) -> anyhow::Result<()> {
    phone.launch().await?;
    let held = phone.balance().await?;
    phone.tap("Settings").await?;
    phone.tap_id("backup").await?;
    phone.tap_id("backup-words").await?;
    phone.tap_id("show-words").await?;
    phone.by_id("word 24", 30).await?;
    let views = phone.views().await?;
    let words = (1..=24)
        .map(|i| {
            let word = views.iter().find(|v| v.id == format!("word {i}"));
            Ok(word.with_context(|| format!("no word {i}"))?.text.clone())
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    // Made here, their being written down not yet said: asked once, apart
    // from Done, which only closes them.
    phone.by_id("words-recorded", 10).await?;
    // Copied too, to keep them elsewhere: only past a warning recommending
    // paper, which back leaves without copying.
    phone.tap_id("copy-words").await?;
    phone.tap_id("copy-words-back").await?;
    phone.tap_id("copy-words").await?;
    phone.tap_id("copy-words-confirm").await?;
    phone.copied().await?;
    // Back on the words, the button resting as Copied (`copied` waited for
    // it): tapping it leads nowhere (the warning is not asked again).
    phone.tap_id("copy-words").await?;
    phone.by_id("words-done", 10).await?;
    anyhow::ensure!(
        !phone.has("copy-words-confirm").await?,
        "Copied asks the warning again"
    );
    phone.tap_id("words-done").await?;
    phone.gone("words-done", 10).await?;
    // Done left them not acknowledged: shown again, still asking; "I wrote
    // them down" acknowledges them, and they are not asked again.
    phone.tap_id("backup-words").await?;
    phone.tap_id("show-words").await?;
    phone.tap_id("words-recorded").await?;
    phone.gone("words-recorded", 10).await?;
    phone.tap_id("backup-words").await?;
    phone.tap_id("show-words").await?;
    phone.by_id("words-done", 10).await?;
    ensure!(
        !phone.has("words-recorded").await?,
        "the words asked to be acknowledged again"
    );
    phone.tap_id("words-done").await?;
    phone.gone("words-done", 10).await?;
    phone.tap_id("backup-file").await?;
    phone.tap_id("save-backup").await?;
    // The system's file picker, the file's name suggested.
    picked(phone, |text| text.eq_ignore_ascii_case("save")).await?;
    phone.tap_id("backup-done").await?;
    deleted(phone).await?;

    phone.tap_id("restore-wallet").await?;
    phone.tap_id("restore-file").await?;
    picked(phone, |text| text.starts_with("licash-regtest-backup-")).await?;
    phone.home(120).await?;
    // All it held, less what keeping its notes few may cost meanwhile.
    phone
        .wait_balance(held.saturating_sub(NOTES_UPKEEP)..=held, 60)
        .await?;
    deleted(phone).await?;

    phone.tap_id("restore-wallet").await?;
    phone.tap_id("restore-words").await?;
    // A few words at a time: typed all at once, the last ones can be lost.
    phone.tap_id("phrase").await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for few in words.chunks(6) {
        phone.type_text(&format!("{} ", few.join(" "))).await?;
    }
    // The keyboard left as it is: the words are in a sheet, which Escape
    // closes, back to the first screen, unless a keyboard shown takes it.
    phone.wait("24 of 24", 10).await?;
    phone.tap_id("restore").await?;
    // The phone's own backup, which deleting the wallet leaves, is found
    // first and offered whole: its keys only are taken instead, and no hub
    // until one is added again.
    phone.tap_id("restore-keys").await?;
    phone.home(120).await?;
    phone.tap_id("receive").await?;
    phone.tap_id("add-hub").await?;
    phone.fill_id("hub-address", hub).await?;
    phone.tap_id("add-address").await?;
    phone.by_id("hub", 60).await?;
    phone.back_past_sheet_to("hubs").await?;
    phone.back().await?;
    phone.home(60).await?;
    silently(phone, silent).await
}

/// In the system's file picker, tap the first view whose text `wanted`.
async fn picked(phone: &Phone, wanted: impl Fn(&str) -> bool) -> anyhow::Result<()> {
    let view = until("the file picker", 60, || async {
        Ok(phone.views().await?.into_iter().find(|v| wanted(&v.text)))
    })
    .await?;
    phone.tap_view(&view).await
}

/// The wallet deleted from Settings' advanced page, from Home or a page
/// of Settings: the first screen shown again.
async fn deleted(phone: &Phone) -> anyhow::Result<()> {
    phone.launch().await?;
    phone.tap("Settings").await?;
    phone.tap_id("advanced").await?;
    let delete = phone.scroll_to_id("delete-wallet").await?;
    phone.tap_view(&delete).await?;
    phone.fill_id("delete-confirm", "delete").await?;
    phone.tap_id("delete").await?;
    phone.past_tour().await
}

/// The question the app asks, or what it says went wrong, starting with
/// `text`, waiting up to `secs` for it.
async fn asked(phone: &Phone, text: &str, secs: u64) -> anyhow::Result<()> {
    phone.tagged("ask", text, secs).await?;
    Ok(())
}

/// What it cannot pay: told why, nothing spent.
async fn refused(eco: &Eco, phone: &Phone, bobs: &PaymentCode) -> anyhow::Result<()> {
    let held = phone.balance().await?;
    let mut asking = bobs.clone();
    asking.amount = Some(Msat::sats(10_000_000));
    phone.link(&asking.to_string()).await?;
    phone.tap_id("confirm").await?;
    asked(phone, "Not enough", 60).await?;
    phone.tap_id("cancel").await?;

    phone.link("licash:nonsense").await?;
    asked(phone, "Neither a Licash address", 30).await?;
    phone.tap_id("cancel").await?;

    // A code naming only a hub it does not use.
    let carol = eco.wallet("carol")?;
    carol.add_hub(eco.hub(2)).await?;
    let carols = carol.payment_code(&[eco.hub(2).to_owned()])?;
    phone.link(&carols.to_string()).await?;
    asked(phone, "Their hub is not one of yours", 30).await?;
    phone.tap_id("cancel").await?;
    phone.home(10).await?;
    ensure!(phone.balance().await? == held, "spent refusing");
    Ok(())
}

/// Where the money is, from Home, then the page of the hub at `url`.
async fn at_hub(phone: &Phone, url: &str) -> anyhow::Result<()> {
    phone.tap_id("balance").await?;
    phone.by_id("onchain", 30).await?;
    phone.tap(name(url)).await?;
    phone.by_id("cash-out", 30).await?;
    Ok(())
}

/// Where the money is, from Home, then what is on Bitcoin: its row tapped
/// where it rests, again until that page shows (its rows, or nothing
/// there). The Balance page grows above the row as what it holds loads or
/// a payment is found, and a tap where the row just was lands elsewhere;
/// the Balance page says "Onchain" too.
async fn on_bitcoin(phone: &Phone) -> anyhow::Result<()> {
    const ROWS: [&str; 4] = ["kept", "moving", "change", "coming"];
    phone.tap_id("balance").await?;
    until("the Onchain page", 60, || async {
        let views = phone.views().await?;
        if views
            .iter()
            .any(|v| ROWS.contains(&v.id.as_str()) || v.text == "Nothing here")
        {
            return Ok(Some(()));
        }
        if views.iter().any(|v| v.id == "onchain") {
            let row = phone.scroll_to_id("onchain").await?;
            phone.tap_view(&row).await?;
        }
        Ok(None)
    })
    .await
}

/// A code naming only a hub it does not use, saying where to reach it:
/// paid there once asked and reviewed, a swap bringing notes there from
/// its hub. What the swap brought past the payment shows apart until the
/// hub is added.
async fn visited(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    eco.stock(5_000).await?;
    let held = phone.balance().await?;
    let dave = eco.wallet("dave")?;
    dave.add_hub(eco.hub(2)).await?;
    let mut daves = dave.payment_code(&[eco.hub(2).to_owned()])?;
    // Less than the provider swaps at least: some is left there.
    daves.amount = Some(Msat::sats(800));
    phone.link(&daves.to_string()).await?;
    // Its amount asked: straight to what it costs.
    asked(phone, "Their hub is not one of yours", 30).await?;
    phone.tap_id("confirm").await?;
    // At a hub not added, notes moved there first: both said.
    phone.by_id("not-added", 120).await?;
    phone.by_id("moves", 10).await?;
    reviewed(phone, 10).await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sent", 180).await?;
    phone.tap_id("done").await?;
    ensure!(
        collected(&dave, 60).await? == Msat::sats(800),
        "Dave got other than 800"
    );
    // More than the 800 gone: waited for as such, not for any change, the
    // wallet's own upkeep taking a few sat at any time (NOTES_UPKEEP).
    let after = until("more than 800 spent swapping for 800", 30, || async {
        let now = phone.balance().await?;
        Ok((held.saturating_sub(now) > 800).then_some(now))
    })
    .await?;

    // What is left there, apart: added with a tap and a word of warning.
    phone.tap_id("balance").await?;
    phone.tap_id("visited").await?;
    phone
        .wait("Left over from paying someone at this hub", 10)
        .await?;
    phone.tap_id("add-visited").await?;
    // The sheet closed, then its hub among those used.
    phone.gone("add-visited", 30).await?;
    phone.by_id("onchain", 30).await?;
    phone.gone("visited", 60).await?;
    phone.back_to("receive").await?;
    until("more held once the hub was added", 60, || async {
        let now = phone.balance().await?;
        Ok((now > after).then_some(now))
    })
    .await?;
    Ok(())
}

/// Cashed out to itself: half its notes paid out on Bitcoin to its own
/// address, the rest left in the balance, and kept there rather than moved
/// back into the balance, until it is asked to.
async fn cashed_out(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let pays = || async {
        let chain = eco.swaps_info().await?.chain;
        anyhow::Ok(
            chain
                .context("the provider pays nothing out on Bitcoin")?
                .max,
        )
    };
    if pays().await? < 100_000 {
        let address = eco.exec("swaps", &["licash-swaps", "address"]).await?;
        eco.send_to(String::from_utf8(address)?.trim(), 300_000)
            .await?;
        eco.mine(1).await?;
        until("the provider's coins found", 120, || async {
            Ok((pays().await? >= 100_000).then_some(()))
        })
        .await?;
    }
    let held = phone.balance().await?;
    at_hub(phone, eco.hub(1)).await?;
    phone.tap_id("cash-out").await?;
    phone.tap_id("to-own").await?;
    // As much as chosen: half of it, the rest left there.
    phone.tagged("to", "To this wallet", 30).await?;
    let half = held / 2;
    phone.fill_id("amount", &half.to_string()).await?;
    phone.tap_id("continue").await?;
    phone.tagged("to", "This wallet", 120).await?;
    reviewed(phone, 10).await?;
    // In advanced mode (since onboarding), every provider's offer: the
    // stack's only one, the one picked.
    phone.tap_id("providers").await?;
    phone.wait("The only provider", 120).await?;
    phone.wait("Chosen", 10).await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sending", 60).await?;
    phone.tap_id("done").await?;
    // Under way, watched in a foreground service: finished out of sight too.
    until("the watching notification", 30, || async {
        Ok(phone.notifying("watching").await?.then_some(()))
    })
    .await?;
    // Home tells it is under way, no block mined yet; opened from there,
    // where it stands, at one of its first steps.
    phone.back_to("onchain").await?;
    phone.back_to("receive").await?;
    let going = phone.tagged("status", "Sending", 30).await?;
    phone.tap_view(&going).await?;
    let stands = phone.tagged("state", "On its way", 30).await?;
    eprintln!("cashing out, on Home: {:?}, {:?}", going.text, stands.text);
    phone.tap_id("more").await?;
    phone.scroll_to_id("step locked").await?;
    phone.back_to("receive").await?;
    on_bitcoin(phone).await?;
    // Claimed once the provider's coin confirms, then found on Bitcoin:
    // kept there.
    let kept = until("the payout kept on Bitcoin", 300, || async {
        mine(eco).await?;
        Ok(phone.views().await?.into_iter().find(|v| v.id == "kept"))
    })
    .await?;
    eprintln!("cashed out, kept: {:?}", kept.text);
    // Half of it, not all.
    let cashed = amount(&kept.text);
    ensure!(
        cashed >= half && cashed < held * 6 / 10,
        "{cashed} kept once {half} of {held} cashed out"
    );
    // Beside the notes left, the coin is said apart on Home and the Balance
    // page, and reviewed from Empty wallet.
    phone.back_to("onchain").await?;
    phone.back_to("receive").await?;
    mixed_balance(eco, phone, cashed).await?;
    emptied(phone, cashed).await?;
    on_bitcoin(phone).await?;
    // Rounds later, not moved back in by itself.
    tokio::time::sleep(Duration::from_secs(20)).await;
    mine(eco).await?;
    tokio::time::sleep(Duration::from_secs(10)).await;
    ensure!(
        !phone.has("moving").await?,
        "what was cashed out moved back in by itself"
    );
    phone.by_id("kept", 10).await?;
    // The provider able to take it back in at hub1.
    eco.stock_at(eco.hub(1), cashed + 1_000).await?;
    // Asked to from its coin's sheet, once warned: moved in, none left on Bitcoin.
    phone.tap_id("coin-row").await?;
    phone.tap_id("move-in").await?;
    add_to_balance(phone).await?;
    phone.tap_id("move-in-anyway").await?;
    // The sheet stays while it is done, then the move's own page opens: the
    // page behind is seen again once that is left.
    phone.gone("move-in-anyway", 60).await?;
    phone.by_id("state", 30).await?;
    phone.back().await?;
    until("all moved back into the balance", 300, || async {
        mine(eco).await?;
        let views = phone.views().await?;
        let busy = views
            .iter()
            .any(|v| ["kept", "moving", "coming"].contains(&v.id.as_str()));
        Ok((!busy).then_some(()))
    })
    .await?;
    phone.back_to("onchain").await?;
    phone.back_to("receive").await?;
    let back = phone.balance().await?;
    ensure!(
        back < held && back > held * 8 / 10,
        "{back} held once {held} cashed out and moved back in"
    );
    // In the history, arrived, each of its steps there once asked for.
    opened(phone, "Sent onchain").await?;
    phone.tagged("state", "Arrived", 60).await?;
    phone.tap_id("more").await?;
    for step in [
        "step locked",
        "step coin",
        "step coin-confirmed",
        "step claimed",
        "step arrived",
    ] {
        phone.scroll_to_id(step).await?;
    }
    // In advanced mode, exported as JSON for debugging: what it holds said
    // first, and left unshared.
    let export = phone.scroll_to_id("export-details").await?;
    phone.tap_view(&export).await?;
    phone
        .wait("For debugging. It holds this payment's ids", 30)
        .await?;
    phone.by_id("export-details-confirm", 10).await?;
    phone.back_past_sheet_to("export-details").await?;
    phone.back().await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// Protection at its hub, a recovery contract, set up as its user would:
/// with no coin on Bitcoin to pay its price, offered a cover for what it
/// holds there and the coin to cash out to itself first, what is not
/// protected there, the hub funding the rest of the smallest cover it
/// fills (mostly the hub's, under More); then, that coin cashed
/// out, of the length it chooses, that cover, taking the coin whole: its
/// price itemized, the rest of the coin its own part, issued back as notes. Signed, confirmed and
/// protecting the notes there, on credit no longer, nothing left on
/// Bitcoin. Ending it, it is told to cash out instead.
async fn contracted(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    // hub1's opening fee, and over it 5% a year of the part of the cover
    // it funds (licash-hub's --contracts-fee and --contracts-rate by
    // default), none of hers: the cost shown. Its reserve, hers, would be
    // paid beside it, apart: the hubs quote graph 18, which has none.
    const OPENING: u64 = 10_000;
    const RESERVE: u64 = 0;
    // The least cap, 2^17 - 1 sat.
    const LEAST: u64 = 131_071;
    // Her own part of the coin she is told to cash out for it.
    const PART: u64 = 1_000;
    // What is moved into the balance for it, in sat. With no reserve of hers
    // to take 25,000 sat of the coin, her part of it is that much larger: a
    // coin of 100,000 would make her part more than the least cap, the hub
    // funding none of it and charging no interest, which the rest of this
    // is about. So much less is moved in, and her part stays below it.
    const MOVED: u64 = 75_000;
    // What a coin spent whole may leave unpaid: less than an output is
    // worth.
    const DUST: u64 = 330;
    /// What a mock contract is worth, said wherever one shows.
    const MOCK: &str = "Test only: protects nothing";
    let cost = |cap: u64, funded: u64, blocks: u32| {
        OPENING
            + licash_api::rate(
                50_000,
                u32::try_from(cap - funded).unwrap_or(u32::MAX),
                blocks,
                licash_api::YEAR_BLOCKS,
            )
    };
    // Enough in notes to pay for it, and to pay with after.
    let code: PaymentCode = phone.bitcoin_code().await?.parse()?;
    let fallback = code.address.context("a fallback address")?;
    let held = phone.balance().await?;
    // The provider able to take it in at hub1.
    eco.stock_at(eco.hub(1), MOVED + 1_000).await?;
    eco.send_to(&fallback.assume_checked().to_string(), MOVED)
        .await?;
    // Worth protecting, its fee and interest well within half of it:
    // offered once in a block, on the page of what is on Bitcoin (Home
    // leads to the guide asked for, not to the offer). Moved in all the
    // same, unprotected.
    on_bitcoin(phone).await?;
    // From its coin's move chooser, which offers a contract once it is quoted,
    // the coin being in a block.
    until("the coin found on Bitcoin", 300, || async {
        mine(eco).await?;
        Ok(phone.has("coin-row").await?.then_some(()))
    })
    .await?;
    phone.tap_id("coin-row").await?;
    phone.tap_id("move-in").await?;
    until("protection offered for its coin", 300, || async {
        mine(eco).await?;
        Ok(phone.has("move-way-open").await?.then_some(()))
    })
    .await?;
    // The sheet closed, then the page left.
    phone.back_past_sheet_to("onchain").await?;
    phone.back_to("receive").await?;
    move_in(eco, phone).await?;
    until("its coin moved into the balance", 300, || async {
        mine(eco).await?;
        // Home's one line of what is going on: gone once nothing is.
        let busy = phone.has("status").await?;
        Ok((!busy && phone.balance().await? > held + MOVED - MOVED / 10).then_some(()))
    })
    .await?;

    // No coin on Bitcoin pays its price: offered a cover for what it holds
    // at hub1 not protected there, laid out as for a coin, of a coin bought
    // with those notes: the cost and reserve paid from it and the rest its
    // part, in a contract of the least cap at least, the hub funding the
    // rest. What it is for, its cost, reserve, part and the coin, in sight;
    // one button, nothing else to choose before More.
    at_hub(phone, eco.hub(1)).await?;
    phone.tap_id("open-contract").await?;
    let wanted = amount(&phone.by_id("quote-cap", 60).await?.text);
    ensure!(
        licash_api::is_cap(u32::try_from(wanted)?) && wanted >= LEAST,
        "a cover of {wanted} offered with no coin"
    );
    let first = amount(&phone.by_id("quote-price", 10).await?.text);
    ensure!(first > OPENING, "{first} for {wanted}");
    let part = flow(phone, "flow-spend").await?;
    // No reserve of hers to itemize in the flow picture: its end is not drawn.
    ensure!(
        !phone.has("flow-reserve").await?,
        "a reserve itemized for a contract that has none"
    );
    let asked = amount(&phone.by_id("contract-paid-with", 10).await?.text);
    let spent = first + RESERVE + part;
    ensure!(
        part > PART && (spent..spent + DUST).contains(&asked),
        "a coin of {asked} for {first}, its reserve and {part} back"
    );
    // The coin each time offered for what is not protected there: as
    // first, less what keeping its notes few cost meanwhile, done by
    // itself once they rested (paid in small amounts, they are many), at
    // any time from here on.
    let again = |coin: u64| (asked - NOTES_UPKEEP..=asked).contains(&coin);
    phone.by_id("pay-with-notes", 10).await?;
    phone.tagged("worth", MOCK, 10).await?;
    for gone in [
        "protect",
        "contract-cap",
        "contract-problem",
        "cash-out-first",
    ] {
        ensure!(!phone.has(gone).await?, "{gone:?} with no coin");
    }
    // Sized by what it is for, as with a coin: to receive, three times what
    // is held there, of the same coin, the hub funding more of it at its
    // interest. Back to paying, kept as it was.
    phone.tap_id("segment Receive").await?;
    let (dearer, coin) = until("a cover to receive", 10, || async {
        let views = phone.views().await?;
        let of = |id: &str| views.iter().find(|v| v.id == id).map(|v| amount(&v.text));
        let (Some(cap), Some(paid), Some(coin)) =
            (of("quote-cap"), of("quote-price"), of("contract-paid-with"))
        else {
            return Ok(None);
        };
        Ok((cap > wanted).then_some((paid, coin)))
    })
    .await?;
    ensure!(
        dearer > first && again(coin),
        "{dearer} on {coin} to receive, {first} on {asked} to pay"
    );
    phone.tap_id("segment Pay").await?;
    phone
        .tagged("quote-cap", &format!("{} sat", digits(wanted)), 10)
        .await?;
    // Using less of its balance, under More: the same cover, a coin of
    // its price and a small part, the hub funding nearly all of it,
    // costing more.
    phone.tap_id("contract-more").await?;
    phone
        .scroll_to_id("toggle Use less of your balance")
        .await?;
    let words = phone.scroll_to_text("Cash out ").await?;
    ensure!(
        words.text.ends_with(" to yourself instead") && again(amount(&words.text)),
        "{:?} for {asked}",
        words.text
    );
    phone.tap_id("toggle Use less of your balance").await?;
    let less = until("less of its balance moved", 10, || async {
        let views = phone.views().await?;
        Ok(views
            .iter()
            .find(|v| v.text.starts_with("Cash out "))
            .map(|v| amount(&v.text))
            .filter(|coin| *coin < asked))
    })
    .await?;
    let dearer = amount(&phone.scroll_to_text("Protect for ").await?.text);
    ensure!(
        less > first + RESERVE && dearer > first,
        "{dearer} moving {less} out, {first} moving {asked}"
    );
    phone.back().await?;
    phone.gone("pay-with-notes", 10).await?;
    // Paid for with the notes there, the same coin: quoted through a
    // provider found on Nostr, its fees on top. Not paid this way here: the
    // coin cashed out by hand is what the rest opens on.
    provider_pays(eco, asked).await?;
    phone.tap_id("open-contract").await?;
    let offered = amount(&phone.by_id("contract-paid-with", 60).await?.text);
    ensure!(again(offered), "a coin of {offered} for {asked}");
    let words = phone.scroll_to_text("Protect for ").await?;
    ensure!(
        amount(&words.text) == amount(&phone.by_id("quote-price", 10).await?.text),
        "{:?} for its cost",
        words.text
    );
    // The button whole above the navigation bar, not only its words: a
    // tap on its part under the bar goes to the bar.
    let pay = phone.scroll_to_id("pay-with-notes").await?;
    phone.tap_view(&pay).await?;
    // As offered, unless keeping its notes few cost some since.
    let paid_coin = amount(&phone.by_id("paid-coin", 120).await?.text);
    ensure!(
        (offered - NOTES_UPKEEP..offered + DUST).contains(&paid_coin),
        "a coin of {paid_coin} paid for {offered}"
    );
    let paid_cap = amount(&phone.by_id("paid-cap", 10).await?.text);
    ensure!(
        paid_cap == wanted,
        "a cap of {paid_cap} paid for, {wanted} offered"
    );
    let fees = amount(&phone.by_id("paid-fees", 10).await?.text);
    phone.by_id("paid-provider", 10).await?;
    phone.by_id("pay-paid", 10).await?;
    let total = amount(&phone.scroll_to_text("Pay ").await?.text);
    ensure!(
        total == paid_coin + fees,
        "{total} to pay for {paid_coin} and {fees} in fees"
    );
    phone.back().await?;
    phone.gone("pay-paid", 10).await?;
    // Or cashed out to itself by hand, under More.
    phone.tap_id("open-contract").await?;
    let offered = amount(&phone.by_id("contract-paid-with", 60).await?.text);
    ensure!(again(offered), "a coin of {offered} for {asked}");
    phone.tap_id("contract-more").await?;
    let words = phone.scroll_to_text("Cash out ").await?;
    // The same coin, less what keeping its notes few cost since it was
    // read (seen in CI: 6 sat between the two).
    let cash = amount(&words.text);
    ensure!(
        (offered.saturating_sub(NOTES_UPKEEP)..=offered).contains(&cash),
        "{:?} for {offered}",
        words.text
    );

    // Cashed out to itself from there, that much (or that less upkeep).
    phone.tap_view(&words).await?;
    phone.tagged("to", "This wallet", 120).await?;
    let paying = amount(&phone.by_id("paying", 10).await?.text);
    ensure!(
        (cash.saturating_sub(NOTES_UPKEEP)..=cash).contains(&paying),
        "{paying} cashed out for {cash}"
    );
    reviewed(phone, 10).await?;
    phone.tap_id("confirm").await?;
    phone.tagged("result", "Sending", 60).await?;
    phone.tap_id("done").await?;
    phone.back_to("onchain").await?;
    phone.tap_id("onchain").await?;
    let coin = until("the payout kept on Bitcoin", 300, || async {
        mine(eco).await?;
        Ok(phone.views().await?.into_iter().find(|v| v.id == "kept"))
    })
    .await?;
    let coin = amount(&coin.text);
    ensure!(
        (paying..paying + 1_000).contains(&coin),
        "a coin of {coin} cashed out for {paying}"
    );
    phone.back_to("onchain").await?;
    // Not shown at zero: none on credit reads as none.
    let views = phone.views().await?;
    let credit = views
        .iter()
        .find(|v| v.id == "credit")
        .map_or(0, |v| amount(&v.text));
    phone.back_to("receive").await?;
    // The coin beside the notes: its own row on Home, not in the balance.
    mixed_balance(eco, phone, coin).await?;
    let before = phone.balance().await?;
    eprintln!("a coin of {coin} kept, {before} in notes, {credit} on credit");

    // Paid from it now: the cover offered for it, of her part (the least,
    // it being less), its price as hub1 prices it, all the rest of the coin
    // her part, less than dust left. Larger covers take it whole too: hers
    // to choose.
    at_hub(phone, eco.hub(1)).await?;
    phone.tap_id("open-contract").await?;
    let cap = amount(&phone.by_id("quote-cap", 60).await?.text);
    ensure!(
        cap == wanted,
        "a cap of {cap} offered on {coin}, cashed out for {wanted}"
    );
    for gone in ["contract-funding", "cash-out-first"] {
        ensure!(!phone.has(gone).await?, "{gone:?} on {coin}");
    }
    // Its reserve apart from its cost, hers, her part and the coin paying
    // it, in sight as one flow picture with what the hub protects then and
    // what it is for; its exact size and how long folded under More.
    flow(phone, "flow-spend").await?;
    ensure!(
        !phone.has("flow-reserve").await?,
        "a reserve itemized on {coin} for a contract that has none"
    );
    phone.by_id("contract-flow", 10).await?;
    for shown in ["contract-after", "contract-paid-with", "segment Both"] {
        phone.by_id(shown, 10).await?;
    }
    for folded in ["contract-blocks", "contract-cap"] {
        ensure!(!phone.has(folded).await?, "{folded:?} unfolded");
    }
    phone.tap_id("contract-more").await?;
    // Its fit over `blocks`, as shown: her part and its cost, the reserve
    // paid beside them.
    let fit = |blocks: u32| async move {
        until(
            &format!("the fit of {coin} over {blocks} blocks"),
            10,
            || async {
                let views = phone.views().await?;
                let of = |id: &str| views.iter().find(|v| v.id == id).map(|v| amount(&v.text));
                let funded = of("flow-spend");
                let (Some(funded), Some(paid)) = (funded, of("quote-price")) else {
                    return Ok(None);
                };
                let spent = funded + paid + RESERVE;
                let whole = funded > 0
                    && paid == cost(cap, funded, blocks)
                    && (spent..spent + DUST).contains(&coin);
                Ok(whole.then_some((funded, paid)))
            },
        )
        .await
    };
    let (funded, paid) = fit(1_000).await?;
    eprintln!("{coin} pays {paid} and funds {funded} of {cap}");
    // The hub's fee, its opening fee and its interest, is the whole cost,
    // and more than the opening fee alone.
    let fee = flow(phone, "flow-fee").await?;
    ensure!(
        fee == paid && fee > OPENING,
        "{fee} of hub fee, {paid} for the cost and {OPENING} for opening it, on {} of {cap}",
        cap - funded
    );
    // The hub's part, in sight; none on her part, its only coin, nothing to
    // say against it.
    ensure!(
        flow(phone, "flow-room").await? == cap - funded,
        "a hub's part other than {} of {cap}",
        cap - funded
    );
    for gone in ["contract-coin", "contract-problem"] {
        ensure!(!phone.has(gone).await?, "{gone:?} on {coin}");
    }
    // Its shortest costs less, at once, and funds more of hers; the
    // longest again, to protect.
    phone.slide_id("contract-blocks", 0.0).await?;
    let (shortest, cheaper) = fit(200).await?;
    ensure!(
        cheaper < paid && shortest >= funded,
        "{cheaper} for {shortest} over 200 blocks, {paid} for {funded} over 1000"
    );
    phone.slide_id("contract-blocks", 1.0).await?;
    ensure!(
        fit(1_000).await? == (funded, paid),
        "another fit over 1000 blocks"
    );
    // Its size, unfolded below what it costs.
    phone.scroll_to_id("contract-cap").await?;
    // Below what was unfolded: scrolled to, its words in sight. The button,
    // tagged, has none for uiautomator: they are those of the text in it.
    let words = phone.scroll_to_text("Protect for").await?;
    ensure!(
        amount(&words.text) == paid,
        "{:?} for a cost of {paid}",
        words.text
    );
    // The button whole above the navigation bar, not only its words: a
    // tap on its part under the bar goes to the bar (the sheet grew with
    // the hub's interest, the button half under it).
    let protect = phone.scroll_to_id("protect").await?;
    phone.tagged("worth", MOCK, 10).await?;
    phone.tap_view(&protect).await?;
    // Being set up: said at once, then the step it is at.
    until("protection being set up", 30, || async {
        let views = phone.views().await?;
        Ok(views
            .into_iter()
            .find(|v| v.id == "opening" || v.id == "contract-step"))
    })
    .await?;
    // Its first vault since the guide was asked for: once it protects,
    // said ready at once in Home's place, with a cheer, from wherever she
    // was; then Home, and back to it.
    until("the vault said ready", 900, || async {
        mine(eco).await?;
        Ok(phone.has("setup-ready").await?.then_some(()))
    })
    .await?;
    phone.by_id("setup-ready-money", 10).await?;
    phone.tap_id("setup-done").await?;
    phone.home(30).await?;
    at_hub(phone, eco.hub(1)).await?;
    let protecting = phone.tagged("contract-state", "Protecting", 30).await?;
    eprintln!("contract {:?}", protecting.text);
    // What it is worth, in sight without a tap.
    phone.tagged("worth", MOCK, 10).await?;
    // Unfolded: her part, issued back to her once its funding is buried,
    // 3 blocks deep at hub1: mined, as nothing else waits to be.
    phone.tap_view(&protecting).await?;
    eco.mine(3).await?;
    let issued = until("her part in the balance", 600, || async {
        mine(eco).await?;
        let views = phone.views().await?;
        let shown = views.into_iter().find(|v| v.id == "contract-funded");
        Ok(shown.filter(|v| v.text.ends_with("in your balance")))
    })
    .await?;
    ensure!(
        amount(issued.text.split('·').next().unwrap_or_default()) == funded,
        "{:?} funded of {funded}",
        issued.text
    );
    // Closing it is on its card, above its details.
    let end = phone.scroll_to_id("close-contract").await?;
    phone.tap_view(&end).await?;
    // Closing pays what is held there, up to its cap, onchain by the hub
    // itself; what is beyond it stays at the hub, cashed out from its page,
    // not from here. Not pressed: the contract stays.
    phone.by_id("end-close", 10).await?;
    phone.tagged("end-gets", "You get", 10).await?;
    phone.wait("The hub pays you onchain itself", 10).await?;
    ensure!(
        !phone.has("end-cash-out").await?,
        "cashing out first offered in the sheet closing a contract"
    );
    phone.by_id("end-back", 10).await?;
    phone.back().await?;
    phone.gone("end-close", 10).await?;
    phone.by_id("close-contract", 10).await?;
    // Its cost a plain row of the page, the same as quoted.
    let cost = amount(&phone.by_id("contract-cost", 10).await?.text);
    ensure!(cost == paid, "{cost} cost on its page, of {paid}");
    // In advanced mode, since onboarding: forcing it, not yet. Below its
    // details: scrolled to, as often as the page moves.
    phone.scroll_to_id("force-close").await?;
    phone.back_to("onchain").await?;

    // Its notes protected; nothing left on Bitcoin, its coin spent whole;
    // no reserve in the balance, so no row of its own for it.
    let protected = until("its notes protected", 30, || async {
        let views = phone.views().await?;
        let of = |id: &str| views.iter().find(|v| v.id == id).map(|v| amount(&v.text));
        let (protected, onchain) = (of("protected"), of("onchain"));
        let reserved = of("reserve-held").is_none();
        Ok(protected.filter(|&p| p > 0 && onchain == Some(0) && reserved))
    })
    .await?;
    // Not shown at zero: none on credit reads as none.
    let views = phone.views().await?;
    let now_msat = views
        .iter()
        .find(|v| v.id == "credit")
        .map_or(0, |v| msat_amount(&v.text));
    let now = now_msat / 1_000;
    // Said ready once: Home, not again.
    phone.back_to("receive").await?;
    ensure!(!phone.has("setup-ready").await?, "said ready again");
    // Its coin spent whole, none said onchain on Home any more.
    ensure!(
        phone.onchain_held().await?.is_none(),
        "bitcoin said onchain on Home, its coin spent whole"
    );
    let after = phone.balance().await?;
    // Notes alone: her part of the coin back in them, less what keeping
    // them few may have cost meanwhile (a few sat, at times). Its cost, and
    // what less than dust it left, went from the coin, and any reserve of
    // hers is no part of the balance.
    let gained = after.checked_sub(before);
    ensure!(
        gained.is_some_and(|g| (funded.saturating_sub(NOTES_UPKEEP)..=funded).contains(&g)),
        "{after} in notes, {before} before, a coin of {coin} funding {funded}, {RESERVE} reserved"
    );
    eprintln!("{after} in notes, {protected} protected, {now} on credit");
    // A claim names so many notes at most, `MAX_ITEMS` (64): the smallest past
    // them are on credit, which the many payments before, and her part's
    // notes, leave a few of, unless the wallet made its notes few first,
    // by itself once they rested. Nearly all of it is protected, then.
    ensure!(
        now * 100 <= protected,
        "{now} on credit, {protected} protected, {credit} on credit before"
    );
    // Home says it is protected, of the notes available alone: all of it
    // with under 512 sat on credit, which no claim pays (the Balance page
    // still lists it), else its share.
    let share = phone.by_id("protection", 10).await?;
    let says = if now_msat < 512_000 {
        share.text == "Protected"
    } else {
        share.text.ends_with("% protected")
    };
    ensure!(
        says,
        "{:?} on Home with a contract protecting, {now} on credit",
        share.text
    );
    // Its reserve counted, never said apart on Home.
    ensure!(!phone.has("reserve").await?, "the reserve said on Home");
    // What it cost her in the history, once its funding confirmed: its cost
    // alone, the reserve staying hers and her part of the coin being in her
    // balance, both said in its details; her part is no line of its own.
    opened(phone, "Contract").await?;
    let shown = amount(&phone.by_id("amount", 10).await?.text);
    ensure!(
        shown == paid,
        "{shown} paid for it in the history, of a cost of {paid}"
    );
    phone.tagged("state", "Set up", 30).await?;
    phone.by_id("at", 10).await?;
    phone.tagged("paid-from", "Onchain", 10).await?;
    // No reserve of hers to itemize beside what it cost her, once it is
    // shown: the line is not drawn.
    let into = amount(&phone.by_id("contract-into", 10).await?.text);
    ensure!(
        !phone.has("contract-reserve").await?,
        "a reserve itemized for a contract that has none"
    );
    ensure!(
        into == funded,
        "{into} into her balance in the history, of her part of {funded}"
    );
    ensure!(
        !phone.has("contract-cost").await?,
        "a cost said again in its line's details, beside the amount"
    );
    phone.back().await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// The other hub, announced on the relay its hub names: found in Settings,
/// offered to add with a tap and a word of warning.
async fn found_hubs(phone: &Phone) -> anyhow::Result<()> {
    phone.tap("Settings").await?;
    phone.tap_id("hubs").await?;
    let find = phone.scroll_to_id("find-hubs").await?;
    phone.tap_view(&find).await?;
    phone.wait("hub2", 60).await?;
    phone.tap_id("add-found").await?;
    // Which it is, and what adding it means, before it is added.
    let url = phone.by_id("found-url", 10).await?;
    ensure!(url.text.contains("://"), "{:?} for its address", url.text);
    phone
        .wait(
            "The amount your contract protects can be taken back onchain",
            10,
        )
        .await?;
    phone.by_id("add-hub", 10).await?;
    // Not now: paid there first, below.
    phone.back().await?;
    phone.gone("add-hub", 10).await?;
    phone.tap("Back").await?;
    // In advanced mode, since onboarding: its page listed.
    phone.scroll_to_id("toggle Advanced mode").await?;
    phone.scroll_to_id("advanced").await?;
    phone.back_to("receive").await?;
    Ok(())
}

/// Its hub down: paying is under way, and once the hub is back up the app
/// finishes it by itself, to Bob's mailbox, paid once.
async fn hub_down(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
    bobs: &PaymentCode,
) -> anyhow::Result<()> {
    let held = phone.balance().await?;
    let fee = (eco.info(eco.hub(1)).await?.fees.spending())
        .due(2)
        .sat_ceil();
    let mut asking = bobs.clone();
    asking.amount = Some(Msat::sats(1_000));
    eco.stop("hub1").await?;
    let told = async {
        phone.link(&asking.to_string()).await?;
        phone.tap_id("confirm").await?;
        // Said to be under way, or sent, or asked to try again.
        until("what became of paying", 120, || async {
            let views = phone.views().await?;
            Ok(views
                .into_iter()
                .find(|v| v.id == "result" || v.text == "Try again"))
        })
        .await
    }
    .await;
    eco.start("hub1").await?;
    let told = told?;
    ensure!(
        told.text.starts_with("Under way"),
        "told {:?} with its hub down",
        told.text
    );
    phone.tap_id("done").await?;
    phone.home(10).await?;

    // Back up: finished and sent on within a few rounds of the app.
    ensure!(
        collected(bob, 180).await? == Msat::sats(1_000),
        "Bob got other than 1000"
    );
    // Resuming can also charge a note refresh fee, a few sat.
    let spent = until("the payment done", 60, || async {
        let spent = held - phone.balance().await?;
        Ok((1_000..=1_000 + fee + NOTES_UPKEEP)
            .contains(&spent)
            .then_some(spent))
    })
    .await?;
    eprintln!("{spent} spent paying 1000 while its hub was down");
    // Once: nothing more for Bob a round later.
    tokio::time::sleep(Duration::from_secs(30)).await;
    let again = wallet::collect(bob, &Route::Direct).await?;
    ensure!(
        again.received.is_empty(),
        "paid twice: {:?}",
        again.received
    );
    Ok(())
}

/// The app's log and the light client's, and both exported from About in
/// Settings, which shows what the app keeps on the phone.
async fn logs(phone: &Phone) -> anyhow::Result<()> {
    let app = phone.file("files/logs/app.log").await?;
    for want in ["light client of regtest started", "moving to notes"] {
        ensure!(app.contains(want), "no {want:?} in the app's log");
    }
    let chain = phone.file("files/logs/chain.log").await?;
    ensure!(
        chain.contains("LCHN"),
        "no neutrino in the light client's log"
    );
    phone.tap("Settings").await?;
    phone.tap_id("about").await?;
    // What the app keeps on the phone, its light client's and its own
    // code among it, in a sheet.
    phone.tap_id("storage").await?;
    phone.by_id("storage-total", 30).await?;
    phone.scroll_to_id("storage-chain").await?;
    phone.scroll_to_id("storage-app").await?;
    phone.back().await?;
    let export = phone.scroll_to_id("export-logs").await?;
    phone.tap_view(&export).await?;
    phone.wait("licash-logs.txt", 30).await?;
    phone.back().await?;
    Ok(())
}

/// What a wallet's receipt action answered, as the app's own engine asks
/// for it.
async fn receipt(wallet: &licash_e2e::Wallet, request: Value) -> anyhow::Result<Value> {
    let answer = wallet.receipt_app_action(&request.to_string()).await?;
    Ok(serde_json::from_str(&answer)?)
}

/// Why a wallet's receipt action was refused, in lower case.
async fn receipt_refused(wallet: &licash_e2e::Wallet, request: Value) -> anyhow::Result<String> {
    match wallet.receipt_action(&request.to_string()).await {
        Ok(answer) => bail!("{request} answered {answer}, a refusal expected"),
        Err(refused) => Ok(refused.to_string().to_lowercase()),
    }
}

/// The receipt a wallet holds of the payment of lock `id`, once its payee
/// signed.
async fn receipt_of(wallet: &licash_e2e::Wallet, id: &str) -> anyhow::Result<String> {
    until("the payer holding a receipt", 120, || async {
        let lines = receipt(wallet, json!({"action": "list"})).await?;
        let line = lines
            .as_array()
            .and_then(|lines| lines.iter().find(|line| line["id"] == id));
        Ok(line.and_then(|line| line["receipt"].as_str().map(str::to_owned)))
    })
    .await
}

/// A receipt checked as any wallet does, offline: whose signature it is, of
/// what, and what it was issued as.
async fn proven(
    wallet: &licash_e2e::Wallet,
    proof: &str,
    attribution: &str,
    recipient: &[u8],
    words: &str,
) -> anyhow::Result<()> {
    let checked = receipt(wallet, json!({"action": "inspect", "text": proof})).await?;
    ensure!(
        checked["kind"] == "proof"
            && checked["attribution"] == attribution
            && checked["amount_msat"] == 10_000
            && checked["description"] == words
            && checked["recipient"] == hex::encode(recipient),
        "{checked} proved, a {attribution} receipt of 10 sat for {words:?} signed by {} expected",
        hex::encode(recipient)
    );
    Ok(())
}

/// Signed receipts, with wallets of the stack as the other side: a payment
/// offer pasted into Send is reviewed and accepted, and its receipt checked
/// from Activity; an invoice of a wallet is paid from Send, once; and an
/// invoice made in Receive is paid by one wallet and accepted, a second
/// wallet's payment of it told as already paid once.
async fn signed_receipts(eco: &Eco, phone: &Phone) -> anyhow::Result<()> {
    let since = Instant::now();
    funded(eco, phone).await?;
    let code = phone.code().await?;
    let recipient = code
        .parse::<PaymentCode>()?
        .licash
        .context("a Licash code")?
        .address
        .to_bytes();
    let carol = eco.wallet("payer")?;
    eco.pay_in(&carol, eco.hub(1), 30_000).await?;
    let bob = eco.wallet("payee")?;
    eco.pay_in(&bob, eco.hub(1), 30_000).await?;
    mark(since, "app and wallets ready");

    accepts_offer(eco, phone, &carol, &code, &recipient).await?;
    mark(since, "a payment offer accepted");
    pays_invoice(eco, phone, &bob, &carol).await?;
    mark(since, "an invoice paid");
    issues_invoice(eco, phone, &carol, &bob, &recipient).await?;
    mark(since, "an invoice made and paid");
    requests_signature(eco, phone, &bob).await?;
    mark(since, "a payment made to a code with a signature required");
    Ok(())
}

async fn receipt_screen(phone: &Phone, name: &str, start: Instant) -> anyhow::Result<()> {
    mark(start, name);
    if let Some(dir) = std::env::var_os("LICASH_RECEIPT_SHOTS") {
        phone
            .screenshot(&PathBuf::from(dir).join(format!("{name}.png")))
            .await?;
    }
    Ok(())
}

async fn requests_signature(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
) -> anyhow::Result<()> {
    let code = bob.payment_code(&[eco.hub(1).to_owned()])?;
    let start = Instant::now();
    phone.link(&code.to_string()).await?;
    phone.by_id("amount", 30).await?;
    receipt_screen(phone, "send", start).await?;
    phone.fill_id("amount", "10").await?;
    phone.tap_id("toggle Require signed receipt").await?;
    phone.fill_id("signed-description", "Lunch").await?;
    let start = Instant::now();
    phone.tap_id("confirm").await?;
    phone.by_id("confirm-fee", 60).await?;
    receipt_screen(phone, "signature-review", start).await?;
    let lock = confirm_receipt(eco, phone, bob).await?;
    let line = receipt(bob, json!({"action":"sync","accept":true})).await?;
    ensure!(
        line.as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["id"] == lock
                && row["description"] == "Lunch"
                && row["state"] == "paid")),
        "signed payment missing"
    );
    activity_says(phone, &["Paid", "Receipt"], 180).await
}

/// `text` handed to the app from another one, and read by Send: what Send
/// then reviews. This also covers legacy JSON that adb's `input text` drops.
async fn pasted(phone: &Phone, text: &str) -> anyhow::Result<()> {
    phone.share(text).await
}

/// A payment offer pasted into Send: its review, as the app reads it.
async fn offer_reviewed(phone: &Phone, offer: &str, words: &str) -> anyhow::Result<()> {
    let start = Instant::now();
    pasted(phone, offer).await?;
    phone.by_id("receipt-offer-review", 60).await?;
    let amount = phone.by_id("offer-amount", 30).await?;
    ensure!(
        msat_amount(&amount.text) == 10_000,
        "{:?} to accept of an offer of 10 sat",
        amount.text
    );
    phone.tagged("offer-description", words, 10).await?;
    receipt_screen(phone, "incoming", start).await?;
    Ok(())
}

/// A receipt text of a wallet handed to the phone and checked there: the
/// recipient it names, and what for.
async fn verified(phone: &Phone, proof: &str, recipient: &[u8], words: &str) -> anyhow::Result<()> {
    let start = Instant::now();
    pasted(phone, proof).await?;
    phone.by_id("receipt-proof", 30).await?;
    receipt_screen(phone, "proof", start).await?;
    let signer = phone.by_id("proof-recipient", 10).await?;
    let whole = hex::encode(recipient);
    let short = format!("{}…{}", &whole[..10], &whole[whole.len() - 8..]);
    ensure!(
        signer.text == short,
        "{:?} shown as the recipient of a receipt signed by {whole}, {short:?} expected",
        signer.text
    );
    ensure!(
        msat_amount(&phone.by_id("proof-amount", 10).await?.text) == 10_000,
        "another amount than 10 sat verified"
    );
    phone.tagged("proof-description", words, 10).await?;
    phone.tap_id("proof-close").await?;
    phone.home(30).await
}

/// What the receipts of Activity say of their states, as it opens: asked
/// again, an opening after another 15 s, until one says one of `states`.
async fn activity_says(phone: &Phone, states: &[&str], secs: u64) -> anyhow::Result<()> {
    until(
        &format!("Activity saying a receipt {states:?}"),
        secs,
        || async {
            phone.tap_id("activity").await?;
            phone.by_id("history", 30).await?;
            tokio::time::sleep(Duration::from_secs(3)).await;
            let views = phone.views().await?;
            let said = views
                .iter()
                .filter(|v| v.id == "row-receipt" || v.id == "receipt-row-state")
                .any(|v| states.contains(&v.text.as_str()));
            phone.back_to("activity").await?;
            phone.home(30).await?;
            if !said {
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
            Ok(said.then_some(()))
        },
    )
    .await
}

/// A wallet sends a payment to the app's code under a signature the app
/// gives: the offer pasted into Send is reviewed, accepted, and the wallet
/// holds the app's receipt, which the app verifies too.
async fn accepts_offer(
    eco: &Eco,
    phone: &Phone,
    carol: &licash_e2e::Wallet,
    code: &str,
    recipient: &[u8],
) -> anyhow::Result<()> {
    let words = "bike-order";
    let sent = receipt(
        carol,
        json!({"action": "send", "url": eco.hub(1), "code": code, "amount_msat": 10_000,
               "description": words}),
    )
    .await?;
    let (lock, offer) = (
        sent["id"].as_str().context("a lock's id")?,
        sent["text"].as_str().context("an offer's text")?,
    );
    eco.mine(1).await?;
    offer_reviewed(phone, offer, words).await?;
    phone.by_id("receipt-accept", 60).await?;
    phone.tap_id("receipt-accept").await?;
    phone.by_id("accepted", 120).await?;
    phone.tap_id("receipt-done").await?;
    phone.home(30).await?;
    activity_says(phone, &["Paid", "Receipt"], 120).await?;

    let proof = receipt_of(carol, lock).await?;
    proven(carol, &proof, "offer", recipient, words).await?;
    verified(phone, &proof, recipient, words).await
}

/// The app pays an invoice of `bob`, pasted into Send: priced, locked, and
/// `bob` accepts it. Pasted again, it is refused at the preview, which
/// locks nothing; `carol`'s payment of it is locked, and `bob`, who
/// accepted the first, is told another was selected and refuses it.
async fn pays_invoice(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
    carol: &licash_e2e::Wallet,
) -> anyhow::Result<()> {
    let words = "pizza-order";
    let issued = receipt(
        bob,
        json!({"action": "invoice", "url": eco.hub(1), "amount_msat": 10_000, "description": words}),
    )
    .await?;
    let invoice = issued["text"].as_str().context("an invoice's text")?;

    let start = Instant::now();
    pasted(phone, invoice).await?;
    phone.by_id("receipt-invoice-review", 60).await?;
    let amount = phone.by_id("confirm-amount", 60).await?;
    receipt_screen(phone, "invoice-review", start).await?;
    ensure!(
        msat_amount(&amount.text) == 10_000,
        "{:?} to pay of an invoice of 10 sat",
        amount.text
    );
    phone.tagged("confirm-description", words, 10).await?;
    for shown in [
        "confirm-fee",
        "confirm-total",
        "confirm-expiry",
        "invoice-once",
    ] {
        phone.by_id(shown, 10).await?;
    }
    let lock = confirm_receipt(eco, phone, bob).await?;
    activity_says(phone, &["Paid", "Receipt"], 180).await?;
    duplicate_invoice(eco, phone, bob, carol, invoice, &lock).await
}

async fn confirm_receipt(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
) -> anyhow::Result<String> {
    let start = Instant::now();
    phone.tap_id("receipt-confirm").await?;
    phone.wait("Locked", 120).await?;
    receipt_screen(phone, "locked", start).await?;
    phone.tap("Details").await?;
    let lock = phone.by_id("handover-id", 10).await?.text;
    phone.tap("Details").await?;
    phone.tap_id("receipt-done").await?;
    phone.home(30).await?;
    eco.mine(1).await?;

    // Its payee is handed the payment, accepts it, and the app says paid.
    let handed = until("the payee handed the payment", 60, || async {
        let lines = receipt(bob, json!({"action": "list"})).await?;
        let line = lines.as_array().and_then(|lines| {
            lines
                .iter()
                .find(|line| line["id"] == lock.as_str() && line["incoming"] == true)
        });
        Ok(line.and_then(|line| line["text"].as_str().map(str::to_owned)))
    })
    .await?;
    until("the payee accepting the payment", 120, || async {
        Ok(Some(
            receipt(bob, json!({"action": "accept", "text": handed})).await?,
        ))
    })
    .await?;
    Ok(lock)
}

async fn duplicate_invoice(
    eco: &Eco,
    phone: &Phone,
    bob: &licash_e2e::Wallet,
    carol: &licash_e2e::Wallet,
    invoice: &str,
    lock: &str,
) -> anyhow::Result<()> {
    // The same invoice, again: no price, nothing to lock.
    pasted(phone, invoice).await?;
    phone.by_id("receipt-invoice-review", 60).await?;
    phone.by_id("receipt-preview-failed", 60).await?;
    until("the refusal said", 10, || async {
        phone.containing("already attempted").await
    })
    .await?;
    phone.tap_id("confirm-cancel").await?;
    phone.home(30).await?;

    // Another wallet's payment of it locks, and its payee sees it was not
    // the one selected.
    let second = receipt(carol, json!({"action": "pay", "text": invoice})).await?;
    ensure!(second["id"] != lock, "one lock for two payers");
    eco.mine(1).await?;
    let offer = second["text"].as_str().context("an offer's text")?;
    let seen = receipt(bob, json!({"action": "inspect", "text": offer})).await?;
    ensure!(
        seen["state"] == "duplicate",
        "{seen} said of a second payment of an invoice paid"
    );
    let refused = receipt_refused(bob, json!({"action": "accept", "text": offer})).await?;
    ensure!(
        refused.contains("another payment was already accepted"),
        "{refused:?} said of accepting a second payment"
    );
    Ok(())
}

/// The app makes an invoice of 10 sat in Receive: `carol` pays it, paying
/// again is refused her, and `bob`'s payment of it is locked too. The app
/// accepts one of the two by itself, its payer's receipt is the app's
/// signature, and the other, pasted into Send, is already paid once, with
/// nothing to accept.
async fn issues_invoice(
    eco: &Eco,
    phone: &Phone,
    carol: &licash_e2e::Wallet,
    bob: &licash_e2e::Wallet,
    recipient: &[u8],
) -> anyhow::Result<()> {
    let words = "ride-order";
    phone.tap_id("receive").await?;
    phone.tap_id("segment Other").await?;
    let start = Instant::now();
    phone.tap_id("way-invoice").await?;
    phone.by_id("invoice-description", 30).await?;
    receipt_screen(phone, "invoice-form", start).await?;
    phone.fill_id("amount", "10").await?;
    phone.fill_id("invoice-description", words).await?;
    let start = Instant::now();
    phone.tap_id("invoice-make").await?;
    phone.by_id("invoice-made", 60).await?;
    receipt_screen(phone, "invoice-made", start).await?;
    let invoice = phone.qr(30).await?;
    ensure!(
        invoice
            .to_ascii_lowercase()
            .starts_with("licash:tlicashreceipt1"),
        "{invoice} shown as an invoice"
    );
    phone.tap_id("invoice-done").await?;
    phone.tap("Back").await?;
    phone.home(30).await?;

    let first = receipt(carol, json!({"action": "pay", "text": invoice})).await?;
    let lock = first["id"].as_str().context("a lock's id")?;
    let refused = receipt_refused(carol, json!({"action": "pay", "text": invoice})).await?;
    ensure!(
        refused.contains("already attempted"),
        "{refused:?} said of paying an invoice twice"
    );
    let second = receipt(bob, json!({"action": "pay", "text": invoice})).await?;
    let other_lock = second["id"].as_str().context("a lock's id")?;
    ensure!(other_lock != lock, "one lock for two payers");
    eco.mine(1).await?;

    // The app's own sync accepts one of the two payments, whichever it reads
    // first: nothing is tapped. Its payer holds the app's signature.
    let payers = [(carol, lock), (bob, other_lock)];
    let offers = [
        first["text"].as_str().context("an offer's text")?,
        second["text"].as_str().context("an offer's text")?,
    ];
    let (winner, proof) = until("a payer holding the app's receipt", 300, || async {
        for (at, (wallet, id)) in payers.iter().enumerate() {
            let lines = receipt(wallet, json!({"action": "list"})).await?;
            let held = lines
                .as_array()
                .and_then(|lines| lines.iter().find(|line| line["id"] == *id))
                .and_then(|line| line["receipt"].as_str().map(str::to_owned));
            if let Some(proof) = held {
                return Ok(Some((at, proof)));
            }
        }
        Ok(None)
    })
    .await?;
    let (loser, loser_id) = (1 - winner, payers[1 - winner].1);
    let lines = receipt(payers[loser].0, json!({"action": "list"})).await?;
    ensure!(
        lines
            .as_array()
            .and_then(|lines| lines.iter().find(|line| line["id"] == loser_id))
            .is_some_and(|line| line["receipt"].as_str().is_none_or(str::is_empty)),
        "a receipt for both payments of one invoice"
    );
    proven(payers[winner].0, &proof, "invoice", recipient, words).await?;
    activity_says(phone, &["Paid", "Receipt"], 300).await?;

    // The other payment is told as paid once already, with nothing to accept.
    offer_reviewed(phone, offers[loser], words).await?;
    phone
        .tagged(
            "accept-blocked",
            "A payment for this order was already accepted.",
            60,
        )
        .await?;
    ensure!(
        !phone.has("receipt-accept").await?,
        "a payment to accept, the invoice paid already"
    );
    phone.tap_id("receipt-not-now").await?;
    phone.home(30).await
}
