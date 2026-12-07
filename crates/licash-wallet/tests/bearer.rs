//! Bearer notes made, taken, recovered and watched: money as text, in limbo
//! until someone takes it.

#[allow(dead_code)]
mod net;

use std::{path::PathBuf, sync::Arc};

use licash::spend::ChainProfile;
use licash_api::{Code, Fee, INQUIRE, UNLINK};
use licash_wallet::{BearerNote, BearerQuote, BearerState, Error, Msat, Wallet};
use net::{Fault, Link, Net, HUB};

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

struct Pair {
    net: Arc<Net>,
    dir: tempfile::TempDir,
    alice: Wallet<Link>,
    bob: Wallet<Link>,
}

fn path(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().join(format!("{name}.sqlite"))
}

fn wallet(net: &Arc<Net>, dir: &tempfile::TempDir, name: &str, seed: u8) -> Wallet<Link> {
    Wallet::create(&path(dir, name), &[seed; 32], REGTEST, Link(net.clone())).unwrap()
}

/// Alice, holding 100 at a hub taking 1 sat on a spend, and Bob, who
/// trusts it and holds nothing.
async fn pair() -> Pair {
    let fee = Fee {
        base: Msat::sats(1),
        ppm: 0,
    };
    pair_at(fee, 0, 100).await
}

/// [`pair`], the hub charging `fee`, and `per_note` msat on each note it
/// makes for others, Alice holding `held` sat.
async fn pair_at(fee: Fee, per_note: u64, held: u64) -> Pair {
    pair_keeping(fee, per_note, 0, held).await
}

/// [`pair_at`], the hub asking `min_fee` msat to keep a payment for its
/// payee in an inbox (none if zero).
async fn pair_keeping(fee: Fee, per_note: u64, min_fee: u64, held: u64) -> Pair {
    let net = Net::new();
    net.start_per_note(HUB, fee, per_note);
    if min_fee > 0 {
        *net.keeping.lock().unwrap() = Some(licash_api::inbox::Terms {
            min_fee: Msat::from_msat(min_fee),
            ..Default::default()
        });
    }
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (wallet(&net, &dir, "alice", 1), wallet(&net, &dir, "bob", 2));
    alice.add_hub(HUB).await.unwrap();
    bob.add_hub(HUB).await.unwrap();
    alice
        .receive(&net.pay(HUB, &alice.address(), held))
        .unwrap();
    Pair {
        net,
        dir,
        alice,
        bob,
    }
}

fn held(wallet: &Wallet<Link>) -> Msat {
    wallet.balance().unwrap().iter().map(|b| b.available).sum()
}

/// The file of the wallet of bearer note `id` of the wallet `name`.
fn bearer_file(dir: &tempfile::TempDir, name: &str, id: &str) -> PathBuf {
    let mut folder = path(dir, name).into_os_string();
    folder.push(".bearer");
    PathBuf::from(folder).join(format!("{id}.sqlite"))
}

fn remove_file(file: &std::path::Path) {
    assert!(file.exists(), "{}", file.display());
    for suffix in ["", "-wal", "-shm"] {
        let mut name = file.as_os_str().to_owned();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
}

/// Run `sql` on the file of the wallet `name`, as another process would.
fn edit(dir: &tempfile::TempDir, name: &str, sql: &str) {
    let c = rusqlite::Connection::open(path(dir, name)).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(sql).unwrap();
}

fn text_of(bearer: &licash_wallet::Bearer) -> BearerNote {
    bearer.text.as_ref().expect("its text").parse().unwrap()
}

#[tokio::test]
async fn bob_takes_what_alice_made_and_she_finds_it_claimed_and_cannot_recover_it() {
    let Pair { alice, bob, .. } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    assert_eq!(
        (made.made, made.state, made.amount),
        (true, BearerState::Pending, Msat::sats(20))
    );
    // Limbo: in neither balance, and a 20 sat note costs the hub's fee.
    assert_eq!(held(&alice), Msat::sats(100 - 20 - 1));
    // The payment that made it is one of her sends, and nothing swept it.
    let paid = made.paid.clone().expect("the payment that made it");
    assert!(alice.sends().unwrap().iter().any(|s| s.id == paid));
    assert!(made.swept.is_none());
    let note = text_of(&made);
    assert_eq!(hex::encode(note.id()), made.id);

    let preview = bob.preview_bearer(&note).unwrap();
    assert!(preview.trusted && !preview.made_here && preview.state.is_none());
    assert_eq!(preview.amount, Msat::sats(20));
    // Exactly what the take charges: the hub's 1 sat.
    assert_eq!(preview.sweep_fee, Some(Msat::sats(1)));
    let mine = alice.preview_bearer(&note).unwrap();
    assert!(mine.made_here);
    assert_eq!(mine.state, Some(BearerState::Pending));

    let taken = bob.take_bearer(&note).await.unwrap();
    assert_eq!(taken.bearer.state, BearerState::Taken);
    assert!(!taken.bearer.made && taken.bearer.text.is_none());
    assert_eq!(taken.received.amount, Msat::sats(19));
    assert_eq!(taken.fee(), Msat::sats(1));
    assert_eq!(taken.bearer.amount, note.amount());
    assert_eq!(held(&bob), Msat::sats(19));
    assert!(held(&bob) < note.amount());
    // What bob took was made by a sweep: its id is his receipt's, and he
    // paid nothing for it.
    assert_eq!(
        taken.bearer.swept.as_deref(),
        Some(taken.received.id.as_str())
    );
    assert!(taken.bearer.paid.is_none());
    assert!(bob
        .receipts()
        .unwrap()
        .iter()
        .any(|r| r.id == taken.received.id));
    assert_eq!(bob.bearers().unwrap()[0].swept, taken.bearer.swept);
    // Hers still names the payment that made it, the sweep not hers.
    let kept = alice.bearers().unwrap();
    assert_eq!(
        (kept[0].paid.clone(), kept[0].swept.clone()),
        (Some(paid), None)
    );

    // Alice finds it claimed, and recovering it is refused.
    let checked = alice.check_bearers().await.unwrap();
    assert_eq!(checked[0].state, BearerState::Claimed);
    assert!(checked[0].checked_at.is_some() && checked[0].settled_at.is_some());
    assert!(checked[0].text.is_none(), "a claimed note is no money");
    assert!(matches!(
        alice.recover_bearer(&made.id).await,
        Err(Error::BearerClaimed)
    ));
    assert_eq!(held(&alice), Msat::sats(79));

    // Bob taking it again is BearerClaimed (not idempotent), nothing paid.
    assert!(matches!(
        bob.take_bearer(&note).await,
        Err(Error::BearerClaimed)
    ));
    assert_eq!(held(&bob), Msat::sats(19));
    assert_eq!(bob.bearers().unwrap().len(), 1);
}

#[tokio::test]
async fn alice_recovers_her_own_bearer_note_less_fees_and_bob_finds_it_claimed() {
    let Pair { alice, bob, .. } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    let note = text_of(&made);

    // Without a check first: taking it is what finds out.
    let taken = alice.recover_bearer(&made.id).await.unwrap();
    assert_eq!(taken.bearer.state, BearerState::Taken);
    assert!(taken.bearer.made);
    assert_eq!(taken.received.amount, Msat::sats(19));
    // Both are hers: the payment that made it and the sweep that came back.
    assert_eq!(made.paid, taken.bearer.paid);
    assert!(taken.bearer.paid.is_some());
    assert_eq!(
        taken.bearer.swept.as_deref(),
        Some(taken.received.id.as_str())
    );
    // Back, less the hub's fee to make it and its fee to take it.
    assert_eq!(held(&alice), Msat::sats(100 - 2));
    assert_eq!(alice.bearers().unwrap().len(), 1);

    assert!(matches!(
        bob.take_bearer(&note).await,
        Err(Error::BearerClaimed)
    ));
    assert_eq!(bob.bearers().unwrap()[0].state, BearerState::Claimed);
    assert_eq!(held(&bob), Msat::ZERO);
    // Bob asking again is refused with no hub asked.
    assert!(matches!(
        bob.take_bearer(&note).await,
        Err(Error::BearerClaimed)
    ));
}

#[tokio::test]
async fn a_hub_not_trusted_is_asked_of_its_owner_first() {
    let Pair {
        net, dir, alice, ..
    } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    let note = text_of(&made);
    let carol = wallet(&net, &dir, "carol", 3);
    let preview = carol.preview_bearer(&note).unwrap();
    assert!(!preview.trusted && preview.sweep_fee.is_none());
    assert!(matches!(
        carol.take_bearer(&note).await,
        Err(Error::UnknownHub(url)) if url == HUB
    ));
    assert!(carol.bearers().unwrap().is_empty());
    carol.add_hub(HUB).await.unwrap();
    let taken = carol.take_bearer(&note).await.unwrap();
    assert_eq!(taken.received.amount, Msat::sats(19));
    assert_eq!(held(&carol), Msat::sats(19));
}

#[tokio::test]
async fn a_note_whose_evidence_was_altered_is_refused_and_recorded_nowhere() {
    let Pair { alice, bob, .. } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    let mut bytes = text_of(&made).to_bytes();
    *bytes.last_mut().unwrap() ^= 1;
    let altered = BearerNote::from_bytes(&bytes).unwrap();
    assert!(bob.take_bearer(&altered).await.is_err());
    assert!(bob.bearers().unwrap().is_empty());
    assert_eq!(held(&bob), Msat::ZERO);
    // The real one is still there to take.
    assert!(bob.take_bearer(&text_of(&made)).await.is_ok());
}

#[tokio::test]
async fn a_bearer_wallet_deleted_is_made_again_from_the_text() {
    let Pair { dir, alice, .. } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    remove_file(&bearer_file(&dir, "alice", &made.id));
    // Checked, it is made again and found unclaimed: still in limbo.
    let checked = alice.check_bearers().await.unwrap();
    assert_eq!(checked[0].state, BearerState::Pending);
    assert!(checked[0].checked_at.is_some());
    remove_file(&bearer_file(&dir, "alice", &made.id));
    let taken = alice.recover_bearer(&made.id).await.unwrap();
    assert_eq!(taken.received.amount, Msat::sats(19));
    assert_eq!(held(&alice), Msat::sats(98));
}

#[tokio::test]
async fn a_making_row_whose_payment_was_made_is_opened_by_resuming_and_one_unpaid_is_failed() {
    let Pair { dir, alice, .. } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    // Simulated: the process stopped after the payment, before it was
    // opened: the row is `making`, and the bearer wallet is not there.
    alice.resume().await.unwrap();
    let id = made.id.clone();
    edit(
        &dir,
        "alice",
        &format!("UPDATE bearers SET state = 'making', text = NULL WHERE id = x'{id}'"),
    );
    remove_file(&bearer_file(&dir, "alice", &id));
    // Another stopped before paying: a row, and no payment under its key.
    edit(
        &dir,
        "alice",
        &format!(
            "INSERT INTO bearers (id, seed, made, url, amount, state, created_at)
             VALUES (x'{}', x'{}', 1, '{HUB}', 5000, 'making', 1)",
            "ab".repeat(32),
            "cd".repeat(32)
        ),
    );
    let before = alice.bearers().unwrap();
    assert!(before.iter().all(|b| b.text.is_none()));

    let resumed = alice.resume_bearers().await.unwrap();
    assert!(resumed.failed.is_empty(), "{:?}", resumed.failed);
    assert_eq!(resumed.moved.len(), 2);
    let all = alice.bearers().unwrap();
    let opened = all.iter().find(|b| b.id == id).unwrap();
    assert_eq!(opened.state, BearerState::Pending);
    assert!(opened.text.is_some());
    let failed = all.iter().find(|b| b.state == BearerState::Failed).unwrap();
    assert_eq!(failed.reason.as_deref(), Some("nothing was paid"));
    // Paid once: the money is where it was, and recovers.
    assert_eq!(held(&alice), Msat::sats(79));
    alice.recover_bearer(&id).await.unwrap();
    assert_eq!(held(&alice), Msat::sats(98));
    assert!(alice.recover_bearer(&failed.id).await.is_err());
}

#[tokio::test]
async fn a_taking_row_whose_sweep_was_paid_but_not_received_is_finished_by_resuming() {
    let Pair {
        dir, alice, bob, ..
    } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    let note = text_of(&made);
    let taken = bob.take_bearer(&note).await.unwrap();
    assert_eq!(held(&bob), Msat::sats(19));
    // Simulated: the sweep was paid, and the process stopped before Bob took
    // its notes: no notes or receipt of it, the row `taking` with its text.
    let pid = &taken.received.id;
    let bid = &made.id;
    edit(
        &dir,
        "bob",
        &format!(
            "DELETE FROM notes WHERE proposal = x'{pid}';
             DELETE FROM receipts WHERE id = x'{pid}';
             UPDATE bearers SET state = 'taking', text = '{note}', settled_at = NULL
             WHERE id = x'{bid}'"
        ),
    );
    assert_eq!(held(&bob), Msat::ZERO);
    let resumed = bob.resume_bearers().await.unwrap();
    assert!(resumed.failed.is_empty(), "{:?}", resumed.failed);
    assert_eq!(resumed.moved.len(), 1);
    assert_eq!(resumed.moved[0].state, BearerState::Taken);
    assert_eq!(held(&bob), Msat::sats(19));
    // Nothing left to resume, and Alice finds the note claimed.
    assert!(bob.resume_bearers().await.unwrap().moved.is_empty());
    assert_eq!(
        alice.check_bearers().await.unwrap()[0].state,
        BearerState::Claimed
    );
}

#[tokio::test]
async fn a_taking_row_whose_sweep_was_never_paid_is_swept_by_resuming() {
    let Pair {
        dir, alice, bob, ..
    } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(20)).await.unwrap();
    let note = text_of(&made);
    // Simulated: Alice stopped after recording her recovery, before paying.
    edit(
        &dir,
        "alice",
        &format!(
            "UPDATE bearers SET state = 'taking' WHERE id = x'{}'",
            made.id
        ),
    );
    let resumed = alice.resume_bearers().await.unwrap();
    assert_eq!(resumed.moved[0].state, BearerState::Taken);
    assert_eq!(held(&alice), Msat::sats(98));
    assert!(matches!(
        bob.take_bearer(&note).await,
        Err(Error::BearerClaimed)
    ));
}

#[tokio::test]
async fn nothing_is_refused_but_zero_and_a_note_in_limbo_stays_so() {
    let Pair { net, alice, .. } = pair().await;
    assert!(matches!(
        alice.make_bearer(HUB, Msat::ZERO).await,
        Err(Error::Invalid(_))
    ));
    assert!(alice.bearers().unwrap().is_empty(), "nothing recorded");
    assert_eq!(held(&alice), Msat::sats(100));
    // No cap: a note of nearly all she has is made.
    let made = alice.make_bearer(HUB, Msat::sats(64)).await.unwrap();

    // Never reclaimed by itself: checked, resumed, a hub not answering,
    // it is pending still.
    net.fail(INQUIRE, Fault::Lost);
    let checked = alice.check_bearers().await.unwrap();
    assert_eq!(checked[0].state, BearerState::Pending);
    assert!(checked[0].checked_at.is_none());
    assert!(alice.resume_bearers().await.unwrap().moved.is_empty());
    let checked = alice.check_bearers().await.unwrap();
    assert_eq!(checked[0].state, BearerState::Pending);
    assert!(checked[0].checked_at.is_some());
    assert_eq!(checked[0].text, made.text);
    assert_eq!(held(&alice), Msat::sats(100 - 64 - 1));
}

#[tokio::test]
async fn the_notes_of_a_bearer_note_carry_unlinked_evidence() {
    let Pair { alice, .. } = pair().await;
    let made = alice.make_bearer(HUB, Msat::sats(37)).await.unwrap();
    let note = text_of(&made);
    let entries: Vec<_> = note.groups().iter().flat_map(|g| &g.entries).collect();
    assert!(entries.len() > 1);
    // A signature (33 bytes), then the evidence's tag: 0 unlinked.
    assert!(entries.iter().all(|e| e.tail[33] == 0), "linked evidence");
}

#[tokio::test]
async fn notes_too_large_to_write_are_swept_back_and_the_row_ends_failed() {
    let Pair { net, alice, .. } = pair().await;
    alice
        .receive(&net.pay(HUB, &alice.address(), 2000))
        .unwrap();
    let before = held(&alice);
    // A hub refusing to unlink leaves the notes linked, their evidence
    // large: some two dozen of them do not fit a bearer note.
    for _ in 0..64 {
        net.fail(UNLINK, Fault::Refused(Code::Expired));
    }
    let refused = alice.make_bearer(HUB, Msat::sats(1500)).await;
    let Err(Error::Invalid(why)) = refused else {
        panic!("{refused:?}")
    };
    assert!(why.contains("taken back"), "{why}");
    let rows = alice.bearers().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, BearerState::Failed);
    assert!(rows[0].text.is_none() && rows[0].settled_at.is_some());
    assert!(rows[0].reason.as_deref().unwrap().contains("taken back"));
    // Its payment and the sweep that took it back are both hers.
    let (paid, swept) = (
        rows[0].paid.clone().unwrap(),
        rows[0].swept.clone().unwrap(),
    );
    assert!(alice.sends().unwrap().iter().any(|s| s.id == paid));
    assert!(alice.receipts().unwrap().iter().any(|r| r.id == swept));
    // Back, less the hub's fees to make it and to take it back.
    let back = held(&alice);
    assert!(back < before && before - back <= Msat::sats(4), "{back}");
    assert!(back > before - Msat::sats(1500));
    // Left alone: nothing more is paid, and nothing is reclaimed again.
    let resumed = alice.resume_bearers().await.unwrap();
    assert!(resumed.moved.is_empty() && resumed.failed.is_empty());
    assert_eq!(held(&alice), back);
    assert_eq!(alice.bearers().unwrap(), rows);
}

#[tokio::test]
async fn a_hub_not_answering_while_opening_leaves_the_row_making_not_taken_back() {
    let Pair { net, alice, .. } = pair().await;
    net.fail(UNLINK, Fault::Lost);
    assert!(alice.make_bearer(HUB, Msat::sats(20)).await.is_err());
    assert_eq!(alice.bearers().unwrap()[0].state, BearerState::Making);
    let resumed = alice.resume_bearers().await.unwrap();
    assert_eq!(resumed.moved[0].state, BearerState::Pending);
    assert!(resumed.moved[0].text.is_some());
}

/// Whatever the hub charges and the amount, the fee previewed is exactly
/// what taking the note, or recovering it, charges: its amount less what
/// reaches the wallet. A hub charging by note made the old bound, which
/// counted change that sweeping never makes, several sat too high.
#[tokio::test]
async fn the_fee_previewed_is_what_taking_or_recovering_charges() {
    let sat = |base: u64, ppm: u64| Fee {
        base: Msat::from_msat(base),
        ppm,
    };
    let hubs = [
        (sat(1_000, 0), 0),
        (sat(500, 20_000), 0),
        (sat(0, 10_000), 100),
    ];
    for (fee, per_note) in hubs {
        let Pair { alice, bob, .. } = pair_at(fee, per_note, 2_400).await;
        for sats in [4, 22, 1_000] {
            let made = alice.make_bearer(HUB, Msat::sats(sats)).await.unwrap();
            let note = text_of(&made);
            let said = bob.preview_bearer(&note).unwrap();
            assert_eq!(
                said.sweep_fee,
                alice.preview_bearer(&note).unwrap().sweep_fee
            );
            let said = said.sweep_fee.expect("a hub it trusts");
            let what = format!("{fee:?} and {per_note} msat a note, {sats} sat");
            assert!(said < Msat::sats(sats), "{what}");
            let before = held(&bob);
            let taken = bob.take_bearer(&note).await.unwrap();
            assert_eq!(taken.fee(), said, "{what}");
            assert_eq!(taken.received.amount, Msat::sats(sats) - said, "{what}");
            assert_eq!(held(&bob), before + Msat::sats(sats) - said, "{what}");
        }
        // Recovering what she made is charged as the preview said, too.
        let made = alice.make_bearer(HUB, Msat::sats(22)).await.unwrap();
        let said = alice.preview_bearer(&text_of(&made)).unwrap();
        let before = held(&alice);
        let taken = alice.recover_bearer(&made.id).await.unwrap();
        assert_eq!(Some(taken.fee()), said.sweep_fee);
        assert_eq!(held(&alice), before + Msat::sats(22) - taken.fee());
    }
}

/// A hub asking 2 sat to keep a payment in an inbox, and almost nothing
/// to spend (the terms of the mutinynet hub): taking or recovering a
/// bearer note is a plain payment to the wallet itself, kept nowhere, so it
/// pays the spend fee alone, never that floor; a note worth less than the
/// floor is made and taken all the same.
#[tokio::test]
async fn taking_a_note_pays_no_inbox_floor_and_a_note_under_it_can_be_made() {
    let fee = Fee {
        base: Msat::ZERO,
        ppm: 1,
    };
    let floor = Msat::sats(2);
    let Pair { alice, bob, .. } = pair_keeping(fee, 100, 2_000, 1_000).await;
    for sats in [4, 21, 100] {
        let made = alice.make_bearer(HUB, Msat::sats(sats)).await.unwrap();
        let note = text_of(&made);
        let said = bob.preview_bearer(&note).unwrap().sweep_fee.unwrap();
        assert!(said < Msat::sats(sats), "{sats} sat");
        let taken = bob.take_bearer(&note).await.unwrap();
        assert_eq!(taken.fee(), said, "{sats} sat");
        eprintln!("{sats} sat note: take fee {:?}", taken.fee());
        assert!(taken.fee() < floor, "{sats} sat paid {:?}", taken.fee());
    }
    // Recovering one, too.
    let made = alice.make_bearer(HUB, Msat::sats(21)).await.unwrap();
    let said = alice.preview_bearer(&text_of(&made)).unwrap().sweep_fee;
    let taken = alice.recover_bearer(&made.id).await.unwrap();
    assert_eq!(Some(taken.fee()), said);
    assert!(taken.fee() < floor, "paid {:?}", taken.fee());
}

/// What a quote says is what making charges, tidying of a wallet holding
/// many notes included, and what it says of taking is what taking charges.
#[tokio::test]
async fn the_quote_is_what_making_charges_and_what_taking_costs() {
    let sat = |base: u64, ppm: u64| Fee {
        base: Msat::from_msat(base),
        ppm,
    };
    let hubs = [
        (sat(1_000, 0), 0),
        (sat(500, 20_000), 100),
        (sat(0, 10_000), 100),
    ];
    for (fee, per_note) in hubs {
        let Pair { alice, bob, .. } = pair_at(fee, per_note, 2_400).await;
        for sats in [4, 21, 1_000] {
            let what = format!("{fee:?} and {per_note} msat a note, {sats} sat");
            let amount = Msat::sats(sats);
            let before = held(&alice);
            let quote = alice.quote_bearer(HUB, amount).unwrap();
            assert_eq!(held(&alice), before, "quoting pays nothing, {what}");
            assert_eq!(quote.url, HUB, "{what}");
            let made = alice.make_bearer(HUB, amount).await.unwrap();
            assert_eq!(held(&alice), before - amount - quote.fee, "{what}");
            let note = text_of(&made);
            let said = bob.preview_bearer(&note).unwrap().sweep_fee;
            assert_eq!(said, Some(quote.take_fee), "{what}");
            let taken = bob.take_bearer(&note).await.unwrap();
            assert_eq!(taken.fee(), quote.take_fee, "{what}");
        }
    }
}

/// There is no least amount: a note of 1 or 4 sat is quoted and made at a
/// hub charging 100 msat on each note, and one worth no more than its take
/// fee says so in its quote and is made all the same.
#[tokio::test]
async fn no_amount_is_too_small_to_make_and_the_quote_says_what_taking_costs() {
    let fee = Fee {
        base: Msat::sats(1),
        ppm: 0,
    };
    let Pair { alice, bob, .. } = pair_at(fee, 100, 100).await;
    for sats in [1, 4] {
        let amount = Msat::sats(sats);
        let quote = alice.quote_bearer(HUB, amount).unwrap();
        let before = held(&alice);
        let made = alice.make_bearer(HUB, amount).await.unwrap();
        assert_eq!(held(&alice), before - amount - quote.fee, "{sats} sat");
        let said = bob.preview_bearer(&text_of(&made)).unwrap().sweep_fee;
        assert_eq!(said, Some(quote.take_fee), "{sats} sat");
    }
    // 1 sat costs 1 sat and 100 msat to take: taking it is refused, nothing
    // can be paid out of it, and it stays in limbo.
    let BearerQuote { take_fee, .. } = alice.quote_bearer(HUB, Msat::sats(1)).unwrap();
    assert!(take_fee >= Msat::sats(1), "{take_fee:?}");
    let note = text_of(&alice.bearers().unwrap()[1]);
    assert!(bob.take_bearer(&note).await.is_err());
    assert!(matches!(
        alice.quote_bearer(HUB, Msat::ZERO),
        Err(Error::Invalid(_))
    ));
}

/// Quoting is refused as paying is, for the same reasons.
#[tokio::test]
async fn a_quote_is_refused_as_making_is() {
    let Pair { alice, .. } = pair().await;
    assert!(matches!(
        alice.quote_bearer(HUB, Msat::sats(500)),
        Err(Error::Insufficient { .. })
    ));
    assert!(matches!(
        alice.make_bearer(HUB, Msat::sats(500)).await,
        Err(Error::Insufficient { .. })
    ));
    assert!(matches!(
        alice.quote_bearer("https://elsewhere.example", Msat::sats(5)),
        Err(Error::UnknownHub(_))
    ));
}
