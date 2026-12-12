//! A bearer note left on the stack's relay (nostr-rs-relay) under a small
//! code, on the stack of `apps/e2e/run.sh`, which runs these: the code alone
//! finds and opens the note, which its maker then sees claimed.

use anyhow::ensure;
use licash::Msat;
use licash_e2e::{until, Eco};
use licash_nostr::{mailbox, Route};
use licash_wallet::{bearer_drop::drop_mailbox_secret, BearerDrop, BearerNote, BearerState};

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_bearer_note_is_taken_from_its_drop_code() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let hub = eco.hub(1);
    let (maker, taker) = (eco.wallet("maker")?, eco.wallet("taker")?);
    eco.pay_in(&maker, hub, 10_000).await?;

    // The maker's note, left on the relays its hub names, under a code.
    let made = maker.make_bearer(hub, Msat::sats(5_000)).await?;
    let text = made
        .text
        .clone()
        .ok_or_else(|| anyhow::anyhow!("no text"))?;
    let note: BearerNote = text.parse()?;
    let info = eco.info(hub).await?;
    let relays = info.mailbox_relays(maker.network());
    ensure!(!relays.is_empty(), "the hub names no mailbox relay");
    let took =
        mailbox::send_drop(&drop_mailbox_secret(&note), &text, &relays, &Route::Direct).await?;
    ensure!(!took.is_empty(), "no relay took the drop");
    let code = BearerDrop::new(&note, &took)?;
    let shown = code.to_string();
    ensure!(shown.parse::<BearerDrop>()?.to_string() == shown);
    ensure!(
        shown.len() * 3 < text.len(),
        "a code of {} characters for a note of {}",
        shown.len(),
        text.len()
    );

    // The taker has the code alone: it names the relays and opens the note.
    let code: BearerDrop = shown.parse()?;
    code.check(taker.network())?;
    let contents = until("the drop on the relay", 30, || async {
        let found =
            mailbox::fetch_drop(&code.mailbox_secret(), code.relays(), &Route::Direct).await?;
        Ok((!found.is_empty()).then_some(found))
    })
    .await?;
    let opened = code.open(&contents)?;
    ensure!(opened == note, "the note found is not the one left");
    taker.add_hub(hub).await?;
    let taken = taker.take_bearer(&opened).await?;
    ensure!(
        taken.received.amount <= Msat::sats(5_000) && taken.received.amount > Msat::sats(4_900),
        "{} taken of 5000 sat",
        taken.received.amount
    );

    // The maker finds it claimed.
    let looked = maker.check_bearers().await?;
    let line = looked.iter().find(|b| b.id == made.id);
    ensure!(
        line.is_some_and(|b| b.state == BearerState::Claimed),
        "{line:?} after the note was taken"
    );
    Ok(())
}
