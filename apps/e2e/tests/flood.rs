//! A flood of payments of a millisatoshi each, `LICASH_E2E_FLOOD` of them
//! (50 by default), to one payment code at the first hub, on the stack of
//! `apps/e2e/run.sh`, which runs these: what each costs its payer, what
//! the hub's inbox holds after, what collecting them takes the payee and a
//! bystander at the same hub, and whether newer junk in a mailbox on the
//! stack's relay hides an older payment there. It prints what it measured
//! and checks only what must hold whatever the size: every payment
//! collected, at no cost to the payee, and nothing of the flood the
//! bystander's.

use std::time::{Duration, Instant};

use anyhow::{ensure, Context};
use licash::{spend::ChainProfile, Msat};
use licash_api::inbox::{self, Feed};
use licash_e2e::{Eco, Http, Wallet};
use licash_nostr::{mailbox, wallet as nostr, Route};
use licash_wallet::LicashCode;
use rand_core::{OsRng, RngCore};

/// Junk gift wraps sent to the payee's mailbox after a payment mailed
/// there: more than a look at a relay asks for (500).
const JUNK: usize = 600;

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_flood_of_millisatoshi_payments_breaks_nothing() -> anyhow::Result<()> {
    let flood: u64 = match std::env::var("LICASH_E2E_FLOOD") {
        Ok(n) => n.parse().context("LICASH_E2E_FLOOD")?,
        Err(_) => 50,
    };
    let eco = Eco::up().await?;
    let hub = eco.hub(1);
    let dir = tempfile::tempdir()?;
    let (alice, bob, carol) = (
        eco.wallet("alice")?,
        wallet(&dir, "bob")?,
        eco.wallet("carol")?,
    );
    // Fees of 2 sat each, what the hub asks to keep a payment by default,
    // and some for the payments after.
    eco.pay_in(&alice, hub, 3 * flood + 1_000).await?;
    let to_bob = code(&bob, hub).await?;
    let to_carol = code(&carol, hub).await?;
    let fed = feed_after(&eco, hub).await?.0;

    let started = Instant::now();
    for n in 0..flood {
        let paid = alice
            .pay_code(hub, &to_bob, Msat::from_msat(1))
            .await
            .with_context(|| format!("payment {n}"))?;
        ensure!(paid.kept, "payment {n} not kept");
    }
    let paying = started.elapsed();
    let sends = alice.sends()?;
    ensure!(sends.len() as u64 == flood, "{} sends", sends.len());
    let fees: Msat = sends.iter().map(|s| s.fee).sum();

    // The hub's public feed, past what was in it before.
    let (entries, bytes, pages) = feed_after(&eco, hub)
        .await
        .map(|(n, b, p)| (n - fed, b, p))?;
    let data = String::from_utf8(eco.exec("hub1", &["ls", "-l", "/data"]).await?)?;

    // Bob collects it all, looking as often as it takes.
    let started = Instant::now();
    let (mut received, mut looks) = (0, 0);
    while received < flood && looks < 100 {
        let collected = bob.collect_inbox().await?;
        ensure!(collected.failed.is_empty(), "{:?}", collected.failed);
        received += collected.received.len() as u64;
        looks += 1;
    }
    let collecting = started.elapsed();
    ensure!(received == flood, "{received} of {flood} collected");
    ensure!(
        held(&bob)? == Msat::from_msat(flood),
        "Bob holds {}",
        held(&bob)?
    );
    ensure!(bob.sends()?.is_empty(), "Bob paid for something");
    let notes = bob.notes()?.len() as u64;
    let file = std::fs::metadata(dir.path().join("bob.sqlite"))?.len();

    // Alice hears each was collected: nothing to mail.
    let started = Instant::now();
    let due = alice.due().await?;
    let hearing = started.elapsed();
    ensure!(due.is_empty(), "{} due to mail", due.len());
    ensure!(alice.delivering()? == 0, "still delivering");

    // Carol, at the same hub, looks past the flood, then is paid at once.
    let started = Instant::now();
    let looked = carol.collect_inbox().await?;
    let bystanding = started.elapsed();
    ensure!(
        looked.failed.is_empty() && looked.received.is_empty(),
        "{looked:?}"
    );
    alice.pay_code(hub, &to_carol, Msat::sats(10)).await?;
    let paid = carol.collect_inbox().await?;
    ensure!(paid.received.len() == 1, "{paid:?}");

    let hidden = hidden_by_junk(&eco, &alice, &carol, hub).await?;

    eprintln!(
        "flood of {flood} at {hub}:\n\
         - paying: {paying:.1?} ({:.1?} each), {fees} in fees ({} each)\n\
         - feed: {entries} entries, {bytes} bytes in {pages} pages\n\
         - hub data:\n{data}\
         - Bob collected in {collecting:.1?} over {looks} looks, holding {notes} notes \
         in a wallet file of {file} bytes\n\
         - Alice heard of them in {hearing:.1?}\n\
         - Carol looked past them in {bystanding:.1?}\n\
         - a payment mailed, then {JUNK} junk wraps: {hidden}",
        per(paying, flood),
        Msat::from_msat(fees.msat() / flood.max(1)),
    );
    Ok(())
}

/// A wallet of `name` in `dir`, to tell its file's size.
fn wallet(dir: &tempfile::TempDir, name: &str) -> anyhow::Result<Wallet> {
    let mut seed = [0; 32];
    OsRng.fill_bytes(&mut seed);
    Ok(Wallet::create(
        &dir.path().join(format!("{name}.sqlite")),
        &seed,
        ChainProfile::Core30DefaultRegtest,
        Http::new(None)?,
    )?)
}

/// `wallet`'s code, naming `hub`, which it trusts.
async fn code(wallet: &Wallet, hub: &str) -> anyhow::Result<LicashCode> {
    let info = wallet.add_hub(hub).await?;
    ensure!(
        info.features.iter().any(|f| f == inbox::batches::FEATURE),
        "hub lacks inbox batches"
    );
    wallet
        .payment_code(&[hub.to_owned()])?
        .licash
        .context("a Licash code")
}

fn held(wallet: &Wallet) -> anyhow::Result<Msat> {
    Ok(wallet.balance()?.iter().map(|b| b.available).sum())
}

fn per(took: Duration, n: u64) -> Duration {
    took / n.max(1) as u32
}

/// The entries of `hub`'s feed, the bytes of its answers and how many.
async fn feed_after(eco: &Eco, hub: &str) -> anyhow::Result<(u64, usize, usize)> {
    let (mut after, mut entries, mut bytes, mut pages) = (0, 0, 0, 0);
    loop {
        let url = format!("{hub}{}", inbox::feed(after));
        let body = reqwest_get(eco, &url).await?;
        bytes += body.len();
        pages += 1;
        let feed: Feed = serde_json::from_str(&body)?;
        entries += feed.entries.len() as u64;
        match feed.entries.last() {
            Some(last) if feed.more => after = last.seq,
            _ => return Ok((entries, bytes, pages)),
        }
    }
}

async fn reqwest_get(eco: &Eco, url: &str) -> anyhow::Result<String> {
    Ok(eco.get_json(url).await?.to_string())
}

/// Whether a payment mailed to `payee`'s mailbox is still found once
/// [`JUNK`] gift wraps were sent there after it, on the stack's relay.
async fn hidden_by_junk(
    eco: &Eco,
    payer: &Wallet,
    payee: &Wallet,
    hub: &str,
) -> anyhow::Result<String> {
    let relays = eco.info(hub).await?.relays;
    let code = payee
        .payment_code(&[hub.to_owned()])?
        .licash
        .context("a code")?;
    let to = code.mailbox.context("a mailbox")?;
    let amount = Msat::sats(3);
    let paid = payer.send(hub, &code.address, amount).await?;
    let content = serde_json::to_string(&paid.payment)?;
    ensure!(mailbox::send(&to, &content, &relays, &Route::Direct).await? == 1);
    let started = Instant::now();
    let mut taken = 0;
    for n in 0..JUNK {
        if mailbox::send(&to, &format!("junk {n}"), &relays, &Route::Direct)
            .await
            .is_ok()
        {
            taken += 1;
        }
    }
    let junking = started.elapsed();
    let collected = nostr::collect(payee, &Route::Direct).await?;
    let found = collected.received.iter().any(|r| r.amount == amount);
    Ok(format!(
        "{taken} taken in {junking:.1?}; the payment {}, {} skipped, relays full: {:?}",
        if found { "found" } else { "HIDDEN" },
        collected.skipped.len(),
        collected.full,
    ))
}
