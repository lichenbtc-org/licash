//! A wallet's backups at its hubs: what it writes, when, under which ids,
//! what it pays, and how it notices a hub that lost them.

#[allow(dead_code)]
mod net;

use std::{collections::HashSet, sync::Arc};

use licash::{address::OwnerKeys, crypto::tagged_hash, spend::ChainProfile};
use licash_api::backups::{self, Terms, OBJECT};
use licash_wallet::{
    open_backup, AuditOutcome, BackupOutcome, BackupRecord, BackupRound, BackupTurn, ClaimSlot,
    HubId, Msat, Restored, RestoredRecord, State, Wallet, MOST_RECORD_PARTS, MOST_STATUS,
};
use net::{Fault, Link, Lost, Net, HUB};

const DAY: u64 = 86_400;
const SEED: [u8; 32] = [1; 32];
const FEE: licash_api::SpendFee = licash_api::SpendFee {
    base: Msat::sats(2),
};
const D: u64 = 20_000;

fn late(day: u64) -> u64 {
    day * DAY + DAY - 1
}

fn at(net: &Net, url: &str, now: u64) {
    net.backups(url).lock().unwrap().now = now as i64;
}

fn terms(price: u64) -> Terms {
    Terms {
        price: Msat::sats(price),
        ..Terms::default()
    }
}

async fn wallet_with(
    net: &Arc<Net>,
    hubs: &[&str],
    notes: usize,
) -> (tempfile::TempDir, Wallet<Link>) {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &SEED,
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    for hub in hubs {
        wallet.add_hub(hub).await.unwrap();
        for i in 0..notes {
            let payment = net.pay(hub, &wallet.address(), 3000 + i as u64);
            wallet.receive(&payment).unwrap();
        }
    }
    (dir, wallet)
}

async fn one_hub(price: u64, notes: usize) -> (Arc<Net>, tempfile::TempDir, Wallet<Link>) {
    let net = Net::new();
    net.start(HUB, FEE);
    net.keep_backups(HUB, terms(price), (D * DAY) as i64);
    let (dir, wallet) = wallet_with(&net, &[HUB], notes).await;
    (net, dir, wallet)
}

fn outcome(round: &BackupRound, url: &str) -> BackupOutcome {
    round.hubs.iter().find(|(u, _)| u == url).unwrap().1.clone()
}

fn kept(net: &Net, url: &str) -> Vec<([u8; 32], Vec<u8>)> {
    let stored = net.backups(url);
    let stored = stored.lock().unwrap();
    let mut objects: Vec<_> = stored
        .objects
        .iter()
        .map(|(id, o)| (*id, o.body.clone()))
        .collect();
    objects.sort();
    objects
}

fn object_id(wallet: &Wallet<Link>, day: u64, slot: u8, part: u8) -> [u8; 32] {
    let parts: [&[u8]; 2] = [&SEED, b"regtest"];
    let id_key = tagged_hash("licash/checkpoint/id", &parts);
    let hub = HubId::of(&wallet.hubs().unwrap()[0].1.address);
    tagged_hash(
        "licash/checkpoint/object",
        &[
            &id_key,
            &hub.0,
            &(day as u32).to_be_bytes(),
            &[slot],
            &[part],
        ],
    )
}

fn payments(wallet: &Wallet<Link>) -> usize {
    wallet
        .sends()
        .unwrap()
        .iter()
        .filter(|s| s.maintenance)
        .count()
}

/// An object is exactly the size every object is, each part pays the hub its
/// price beyond the fee, and what was written opens, under the seed, to the
/// notes the wallet holds.
#[tokio::test]
async fn a_round_writes_uniform_objects_paid_by_price_and_opens_to_the_wallets_notes() {
    let (net, _dir, wallet) = one_hub(2, 5).await;
    let before = wallet.balance().unwrap()[0].available;
    let round = wallet.backup_round(late(D)).await.unwrap();
    let BackupOutcome::Wrote { parts, kept_until } = outcome(&round, HUB) else {
        panic!("{round:?}");
    };
    assert_eq!(parts, 1);
    assert_eq!(
        kept_until,
        (D * DAY + Terms::default().kept_for as u64) as i64
    );
    let objects = kept(&net, HUB);
    assert_eq!(objects.len(), 1);
    assert!(objects.iter().all(|(_, body)| body.len() == OBJECT));
    let stored = net.backups(HUB);
    assert!(stored
        .lock()
        .unwrap()
        .objects
        .values()
        .all(|o| o.paid == Msat::sats(2)));
    let sent = wallet.sends().unwrap();
    assert_eq!((sent.len(), sent[0].state.clone()), (1, State::Done));
    assert_eq!(sent[0].fee, Msat::sats(4), "its price on its own fee");
    let after = wallet.balance().unwrap()[0].available;
    assert_eq!(before.saturating_sub(after), Msat::sats(4));

    let view = wallet.backup_view().unwrap();
    let read = open_backup(&SEED, ChainProfile::Core30DefaultRegtest, &objects).unwrap();
    assert_eq!(read.digest, view.digest);
    assert_eq!((read.hubs, read.keysets, read.notes), (1, 1, 5));
    assert_eq!(read.inbox_after, view.inbox_after);
    for i in 0..10 {
        let payment = net.pay(HUB, &wallet.address(), 5000 + i);
        wallet.receive(&payment).unwrap();
    }
    let more = wallet.backup_view().unwrap();
    let per_note = (more.bytes - read.bytes) / (more.notes - read.notes);
    eprintln!(
        "checkpoint: {} bytes for {} notes, {per_note} bytes more for each note, {} notes an object",
        more.bytes,
        more.notes,
        (OBJECT - 58) / per_note
    );
    assert!(per_note < 500, "{per_note}");

    let other = open_backup(&[2; 32], ChainProfile::Core30DefaultRegtest, &objects);
    assert!(other.is_err(), "another seed opens nothing");
    let moved = [(objects[0].0.map(|b| b ^ 1), objects[0].1.clone())];
    let moved = open_backup(&SEED, ChainProfile::Core30DefaultRegtest, &moved);
    assert!(moved.is_err(), "an object under another id does not open");
}

/// Nothing is written again the same day, nor on a later day while nothing
/// changed (the payments of a write do not count as a change); a change is
/// written once a day, under new ids, none ever twice.
#[tokio::test]
async fn nothing_is_written_twice_and_a_change_goes_under_new_ids() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet.backup_round(late(D)).await.unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
    at(&net, HUB, late(D + 1));
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "{round:?}");
    assert_eq!(net.backups(HUB).lock().unwrap().writes, 1);

    wallet
        .receive(&net.pay(HUB, &wallet.address(), 4000))
        .unwrap();
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 4001))
        .unwrap();
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "one a day");
    at(&net, HUB, late(D + 2));
    let round = wallet.backup_round(late(D + 2)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    let ids: HashSet<_> = kept(&net, HUB).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(net.backups(HUB).lock().unwrap().writes, 3);
    assert!(ids.contains(&object_id(&wallet, D, 0, 0)));
    assert!(ids.contains(&object_id(&wallet, D + 1, 0, 0)));
    assert!(ids.contains(&object_id(&wallet, D + 2, 0, 0)));
}

/// The second of `day` the wallet's turn at `hub` comes, as the id key
/// and the hub's identity make it.
fn turn(wallet: &Wallet<Link>, day: u64) -> u64 {
    let parts: [&[u8]; 2] = [&SEED, b"regtest"];
    let id_key = tagged_hash("licash/checkpoint/id", &parts);
    let hub = HubId::of(&wallet.hubs().unwrap()[0].1.address);
    let hash = tagged_hash(
        "licash/checkpoint/time",
        &[&id_key, &hub.0, &(day as u32).to_be_bytes()],
    );
    u64::from(u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]])) % DAY
}

/// A hub's turn comes at its own time of the day, not before.
#[tokio::test]
async fn a_hub_is_written_at_its_own_time_of_the_day() {
    let (_net, _dir, wallet) = one_hub(2, 3).await;
    let turn = turn(&wallet, D);
    if turn > 0 {
        let round = wallet.backup_round(D * DAY + turn - 1).await.unwrap();
        assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
    }
    let round = wallet.backup_round(D * DAY + turn).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
}

/// A round and an audit asked for now do not wait for the hub's time of the
/// day, record the time they are given, and keep the rules of the day: one
/// write, one audit.
#[tokio::test]
async fn a_round_and_an_audit_asked_for_now_skip_the_time_of_the_day_only() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    let turn = turn(&wallet, D);
    let now = D * DAY + turn.saturating_sub(1);
    if turn > 0 {
        let round = wallet.backup_round(now).await.unwrap();
        assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
    }
    let round = wallet.backup_round_now(now).await.unwrap();
    assert!(
        matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }),
        "{round:?}"
    );
    let round = wallet.backup_round_now(now).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
    assert_eq!(net.backups(HUB).lock().unwrap().writes, 1);
    assert_eq!(
        wallet.backup_status().unwrap()[0].last_write,
        Some(now as i64)
    );

    let audits = wallet.backup_audit_now(now).await.unwrap();
    assert_eq!(audits[0].1, AuditOutcome::Passed);
    assert_eq!(
        wallet.backup_status().unwrap()[0]
            .last_audit
            .as_ref()
            .unwrap()
            .at,
        now as i64
    );
    let audits = wallet.backup_audit_now(now).await.unwrap();
    assert_eq!(audits[0].1, AuditOutcome::NotDue);

    wallet.set_hub_backups(false).unwrap();
    assert!(wallet
        .backup_round_now(now + 1)
        .await
        .unwrap()
        .hubs
        .is_empty());
    assert!(wallet.backup_audit_now(now + 1).await.unwrap().is_empty());
}

/// A hub asking too much, a wallet holding too little there, and a wallet
/// that turned backups off write nothing, and say why.
#[tokio::test]
async fn too_dear_too_poor_or_off_writes_nothing() {
    let (net, _dir, wallet) = one_hub(6, 3).await;
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Skipped(_)));
    assert!(net.backups(HUB).lock().unwrap().objects.is_empty());
    assert!(wallet.backup_status().unwrap()[0].reason.is_some());
    assert_eq!(payments(&wallet), 0);

    assert!(wallet.hub_backups().unwrap());
    wallet.set_hub_backups(false).unwrap();
    assert!(!wallet.hub_backups().unwrap());
    assert!(wallet.backup_round(late(D)).await.unwrap().hubs.is_empty());
    assert!(wallet.backup_audit(late(D)).await.unwrap().is_empty());
    wallet.set_hub_backups(true).unwrap();
}

/// A wallet holding enough writes, and one short of 1000 prices does not.
#[tokio::test]
async fn a_wallet_holding_less_than_a_thousand_prices_is_passed_over() {
    let net = Net::new();
    net.start(HUB, FEE);
    net.keep_backups(HUB, terms(2), (D * DAY) as i64);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &SEED,
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 1999))
        .unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Skipped(_)));
    wallet.receive(&net.pay(HUB, &wallet.address(), 1)).unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
}

/// A write whose post is lost, before or after the hub kept it, is posted
/// again with the payment it made and the body it sealed: no second payment,
/// and a hub that kept it answers the same.
#[tokio::test]
async fn an_interrupted_write_is_posted_again_with_the_same_payment_and_body() {
    for lost in [Lost::Request, Lost::Answer] {
        let (net, _dir, wallet) = one_hub(2, 3).await;
        net.backups(HUB).lock().unwrap().lose = Some(lost);
        let round = wallet.backup_round(late(D)).await.unwrap();
        assert!(matches!(outcome(&round, HUB), BackupOutcome::Failed(_)));
        assert_eq!(payments(&wallet), 1);
        assert!(wallet.backup_status().unwrap()[0].reason.is_some());
        let round = wallet.backup_round(late(D)).await.unwrap();
        assert!(
            matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }),
            "{round:?}"
        );
        assert_eq!(payments(&wallet), 1, "the payment made is the one posted");
        let stored = net.backups(HUB);
        let stored = stored.lock().unwrap();
        assert_eq!((stored.objects.len(), stored.writes), (1, 1));
        drop(stored);
        assert!(wallet.backup_status().unwrap()[0].reason.is_none());
    }
}

/// An id another install of the seed wrote is taken: the write goes to the
/// next slot, paid anew, and the wallet says so.
#[tokio::test]
async fn an_id_taken_moves_the_write_to_the_next_slot() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    let taken = object_id(&wallet, D, 0, 0);
    net.backups(HUB)
        .lock()
        .unwrap()
        .plant(taken, vec![7; OBJECT]);
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert!(round
        .warnings
        .iter()
        .any(|w| w.contains("another device writes backups with this seed")));
    let ids: HashSet<_> = kept(&net, HUB).into_iter().map(|(id, _)| id).collect();
    assert!(ids.contains(&object_id(&wallet, D, 1, 0)));
    assert_eq!(ids.len(), 2);
    assert_eq!(payments(&wallet), 2);
    let planted = net.backups(HUB).lock().unwrap().objects[&taken]
        .body
        .clone();
    assert_eq!(planted, vec![7; OBJECT], "the other's object is untouched");
}

/// An audit reads an object back once a day: a missing or altered one fails
/// it, and the next round writes again.
#[tokio::test]
async fn an_audit_finds_a_missing_or_altered_object_and_the_next_round_writes_again() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    assert_eq!(
        wallet.backup_audit(late(D)).await.unwrap()[0].1,
        AuditOutcome::Nothing
    );
    wallet.backup_round(late(D)).await.unwrap();
    let audited = wallet.backup_audit(late(D)).await.unwrap();
    assert_eq!(audited[0].1, AuditOutcome::Passed);
    let again = wallet.backup_audit(late(D)).await.unwrap();
    assert_eq!(again[0].1, AuditOutcome::NotDue, "one a day");
    let status = &wallet.backup_status().unwrap()[0];
    assert!(status.last_audit.as_ref().unwrap().ok);
    assert!(status.last_write.is_some() && status.kept_until.is_some());
    assert_eq!(status.parts, 1);

    let stored = net.backups(HUB);
    let id = *stored.lock().unwrap().objects.keys().next().unwrap();
    stored.lock().unwrap().objects.get_mut(&id).unwrap().body[100] ^= 1;
    at(&net, HUB, late(D + 1));
    let audited = wallet.backup_audit(late(D + 1)).await.unwrap();
    assert!(
        matches!(&audited[0].1, AuditOutcome::Failed(_)),
        "{audited:?}"
    );
    let status = &wallet.backup_status().unwrap()[0];
    assert!(!status.last_audit.as_ref().unwrap().ok);

    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert_eq!(kept(&net, HUB).len(), 2);
    at(&net, HUB, late(D + 2));
    assert_eq!(
        wallet.backup_audit(late(D + 2)).await.unwrap()[0].1,
        AuditOutcome::Passed,
        "the altered write is given up, so the object read is of the new one"
    );

    let stored = net.backups(HUB);
    stored.lock().unwrap().objects.clear();
    at(&net, HUB, late(D + 3));
    let audited = wallet.backup_audit(late(D + 3)).await.unwrap();
    assert!(matches!(&audited[0].1, AuditOutcome::Failed(why) if why.contains("gone")));
    let round = wallet.backup_round(late(D + 3)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
}

/// A write is made again before the hub forgets it.
#[tokio::test]
async fn a_write_is_renewed_before_it_expires() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet.backup_round(late(D)).await.unwrap();
    let kept_for = Terms::default().kept_for as u64 / DAY;
    let early = D + kept_for - 31;
    at(&net, HUB, late(early));
    let round = wallet.backup_round(late(early)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
    let soon = D + kept_for - 29;
    at(&net, HUB, late(soon));
    let round = wallet.backup_round(late(soon)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
}

/// A hub's inbox is one feed for all its users: another's payment there moves
/// the wallet's place in it, and is no change of the wallet to pay a write for.
#[tokio::test]
async fn a_mailbox_payment_of_another_is_no_change_to_write() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet.backup_round(late(D)).await.unwrap();
    let cursor = wallet.backup_view().unwrap().inbox_after;
    let stranger = OwnerKeys::from_seed(&[0xee; 32]).unwrap().address();
    net.pay_kept(HUB, &stranger, 4, &stranger);
    let collected = wallet.collect_inbox().await.unwrap();
    assert!(collected.received.is_empty() && collected.failed.is_empty());
    assert_ne!(
        wallet.backup_view().unwrap().inbox_after,
        cursor,
        "it moved"
    );
    at(&net, HUB, late(D + 1));
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "{round:?}");
    assert_eq!(writes(&net, HUB), 1);
}

/// Rounds run each day from `first` to `last` of `wallet`: the days written.
async fn days_written(net: &Net, wallet: &Wallet<Link>, first: u64, last: u64) -> Vec<u64> {
    let mut days = Vec::new();
    for day in first..=last {
        at(net, HUB, late(day));
        let before = writes(net, HUB);
        wallet.backup_round(late(day)).await.unwrap();
        if writes(net, HUB) > before {
            days.push(day);
        }
    }
    days
}

/// The days after a write on day `first` that its renewal is due, by day.
fn renewals(first: u64, count: u64) -> Vec<u64> {
    let kept_for = Terms::default().kept_for as u64 / DAY;
    let every = kept_for - 30 + 1;
    (1..=count).map(|n| first + n * every).collect()
}

/// An idle wallet writes only to renew: as the newest write nears its end,
/// and not again when an older write's record is dropped.
#[tokio::test]
async fn an_idle_wallet_writes_on_its_renewal_days_only() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    let days = days_written(&net, &wallet, D, D + 200).await;
    assert_eq!(days, [vec![D], renewals(D, 3)].concat());
    assert_eq!(renewals(D, 1), [D + 61]);
}

/// The payments of a write of several parts, and of a group given up, stay
/// no change once those writes are forgotten, also in a wallet opened again.
#[tokio::test]
async fn forgotten_multi_part_and_given_up_writes_stay_no_change_after_reopening() {
    let (net, dir, wallet) = one_hub(2, 90).await;
    at(&net, HUB, late(D));
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(payments(&wallet), 2);
    let stored = net.backups(HUB);
    for object in stored.lock().unwrap().objects.values_mut() {
        object.body[100] ^= 1;
    }
    at(&net, HUB, late(D + 1));
    let audited = wallet.backup_audit(late(D + 1)).await.unwrap();
    assert!(matches!(&audited[0].1, AuditOutcome::Failed(_)));
    let mut days = days_written(&net, &wallet, D + 1, D + 100).await;
    drop(wallet);
    let wallet = reopened(&dir, &net);
    days.extend(days_written(&net, &wallet, D + 101, D + 200).await);
    assert_eq!(days, [vec![D + 1], renewals(D + 1, 3)].concat());
    assert_eq!(
        payments(&wallet),
        writes(&net, HUB),
        "each object paid once"
    );
}

/// The next post of the object `id` never reaches its hub.
fn lose_post_of(net: &Net, id: &[u8; 32]) {
    net.fail(Box::leak(backups::path(id).into_boxed_str()), Fault::Lost);
}

/// A write of two parts whose second is posted three days after the first
/// is kept whole until the second is forgotten, but once the first is
/// forgotten it is not a backup the wallet holds: it is neither the last
/// write nor a place a checkpoint lists.
#[tokio::test]
async fn a_write_with_a_part_forgotten_before_another_is_not_kept_whole() {
    let kept_for = Terms::default().kept_for as u64 / DAY;
    let (net, _dir, wallet) = one_hub(2, 90).await;
    at(&net, HUB, late(D));
    lose_post_of(&net, &object_id(&wallet, D, 0, 1));
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Failed(_)));
    assert_eq!(writes(&net, HUB), 1);

    at(&net, HUB, late(D + 3));
    let round = wallet.backup_round(late(D + 3)).await.unwrap();
    assert!(matches!(
        outcome(&round, HUB),
        BackupOutcome::Wrote { parts: 2, .. }
    ));
    let status = wallet.backup_status().unwrap().remove(0);
    assert_eq!(
        (status.parts, status.kept_until),
        (2, Some(late(D) as i64 + (kept_for * DAY) as i64))
    );

    let later = D + kept_for + 1;
    at(&net, HUB, late(later));
    lose_post_of(&net, &object_id(&wallet, later, 0, 0));
    let round = wallet.backup_round(late(later)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Failed(_)));
    let status = wallet.backup_status().unwrap().remove(0);
    assert_eq!(
        (status.last_write, status.kept_until, status.parts),
        (None, None, 0),
        "one part of two is kept: no backup is"
    );
}

/// The same for the body of a record: a place with a part forgotten is not
/// listed by the checkpoint as one the body is kept whole at.
#[tokio::test]
async fn a_body_with_a_part_forgotten_before_another_is_not_listed_as_kept() {
    let kept_for = Terms::default().kept_for as u64 / DAY;
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"open", false)])
        .unwrap();
    at(&net, HUB, late(D));
    lose_post_of(&net, &record_id(&wallet, HUB, D, 0, 1));
    wallet.backup_round(late(D)).await.unwrap();
    assert!(wallet.backup_status().unwrap()[0].body_reason.is_some());
    at(&net, HUB, late(D + 3));
    wallet.backup_round(late(D + 3)).await.unwrap();
    assert!(wallet.backup_status().unwrap()[0].body_reason.is_none());
    let listed = checkpoint_at(&net, &wallet, HUB, D + 3, 0);
    assert_eq!(listed.records[0].2, 1);

    let later = D + kept_for + 1;
    at(&net, HUB, late(later));
    wallet.backup_round(late(later)).await.unwrap();
    let listed = checkpoint_at(&net, &wallet, HUB, later, 0);
    assert_eq!(listed.records[0].2, 1, "the new place only");
}

/// A carried body is written where no copy seen whole is kept: also where
/// a part of the only copy is forgotten.
#[tokio::test]
async fn a_carried_body_is_written_again_where_a_part_of_it_is_forgotten() {
    let kept_for = Terms::default().kept_for as u64 / DAY;
    let (net, _dir, a) = two_hubs().await;
    let content = body(40_000, 4);
    a.set_backup_records(vec![record(content.clone(), b"open", false)])
        .unwrap();
    a.backup_round(late(D)).await.unwrap();
    for part in 0..2 {
        net.backups(HUB2)
            .lock()
            .unwrap()
            .objects
            .remove(&record_id(&a, HUB2, D, 0, part));
    }
    let (_dir_b, b) = from_seed(&net).await;
    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(restored.records[0].body.as_ref(), Some(&content));

    for url in [HUB, HUB2] {
        at(&net, url, late(D + 1));
    }
    lose_post_of(&net, &record_id(&b, HUB2, D + 1, 0, 1));
    b.backup_round(late(D + 1)).await.unwrap();
    for url in [HUB, HUB2] {
        at(&net, url, late(D + 4));
    }
    b.backup_round(late(D + 4)).await.unwrap();
    for part in 0..2 {
        assert!(has(&net, HUB2, &record_id(&b, HUB2, D + 1, 0, part)));
    }

    let later = D + kept_for + 2;
    for url in [HUB, HUB2] {
        at(&net, url, late(later));
    }
    b.backup_round(late(later)).await.unwrap();
    for part in 0..2 {
        assert!(has(&net, HUB2, &record_id(&b, HUB2, later, 0, part)));
    }
}

/// A change made on the day older writes are forgotten is written all the
/// same, and the next day nothing is.
#[tokio::test]
async fn a_change_is_written_on_the_day_older_writes_are_forgotten() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    at(&net, HUB, late(D));
    wallet.backup_round(late(D)).await.unwrap();
    let days = days_written(&net, &wallet, D + 1, D + 89).await;
    assert_eq!(days, renewals(D, 1));
    at(&net, HUB, late(D + 90));
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 4000))
        .unwrap();
    let round = wallet.backup_round(late(D + 90)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    let days = days_written(&net, &wallet, D + 91, D + 100).await;
    assert!(days.is_empty(), "{days:?}");
}

/// A price paid the hub under a key of the wallet's own, not a write's, is
/// a change of the wallet: written once, then no more.
#[tokio::test]
async fn a_price_paid_under_another_key_is_a_change_written_once() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet.backup_round(late(D)).await.unwrap();
    wallet.pay_hub(HUB, Msat::sats(2), [7; 32]).await.unwrap();
    let days = days_written(&net, &wallet, D + 1, D + 100).await;
    assert_eq!(days, [vec![D + 1], renewals(D + 1, 1)].concat());
}

/// One hub failing does not stop the others, and a hub keeping no backups
/// is left out.
#[tokio::test]
async fn hubs_are_written_apart() {
    const HUB2: &str = "http://hub2.test";
    const HUB3: &str = "http://hub3.test";
    let net = Net::new();
    for hub in [HUB, HUB2, HUB3] {
        net.start(hub, FEE);
    }
    net.keep_backups(HUB, terms(2), (D * DAY) as i64);
    net.keep_backups(HUB2, terms(2), (D * DAY) as i64);
    let (_dir, wallet) = wallet_with(&net, &[HUB, HUB2, HUB3], 3).await;
    net.backups(HUB).lock().unwrap().lose = Some(Lost::Request);
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(round.hubs.len(), 2);
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Failed(_)));
    assert!(matches!(outcome(&round, HUB2), BackupOutcome::Wrote { .. }));
    assert_eq!(kept(&net, HUB2).len(), 1);
    let status = wallet.backup_status().unwrap();
    assert_eq!(status.len(), 3);
    assert!(status
        .iter()
        .find(|s| s.hub == HUB3)
        .unwrap()
        .terms
        .is_none());
    let ids: Vec<_> = [HUB, HUB2]
        .iter()
        .map(|h| net.backups(h).lock().unwrap().objects.len())
        .collect();
    assert_eq!(ids, [0, 1]);
}

/// A checkpoint of more notes than an object holds is written in several,
/// each paid for, and opens whole.
#[tokio::test]
async fn a_checkpoint_of_many_notes_is_written_in_several_objects() {
    let (net, _dir, wallet) = one_hub(2, 90).await;
    let round = wallet.backup_round(late(D)).await.unwrap();
    let BackupOutcome::Wrote { parts, .. } = outcome(&round, HUB) else {
        panic!("{round:?}");
    };
    assert_eq!(parts, 2);
    let objects = kept(&net, HUB);
    assert_eq!(objects.len(), 2);
    assert!(objects.iter().all(|(_, body)| body.len() == OBJECT));
    assert_eq!(payments(&wallet), 2);
    let stored = net.backups(HUB);
    assert!(stored
        .lock()
        .unwrap()
        .objects
        .values()
        .all(|o| o.paid == Msat::sats(2)));
    let read = open_backup(&SEED, ChainProfile::Core30DefaultRegtest, &objects).unwrap();
    let view = wallet.backup_view().unwrap();
    assert_eq!(read.digest, view.digest);
    assert_eq!(read.notes, view.notes);
    assert!(open_backup(&SEED, ChainProfile::Core30DefaultRegtest, &objects[..1]).is_err());
    assert_eq!(wallet.backup_status().unwrap()[0].parts, 2);
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
}

const HUB2: &str = "http://hub2.test";

fn urls() -> Vec<String> {
    vec![HUB.into(), HUB2.into()]
}

async fn two_hubs() -> (Arc<Net>, tempfile::TempDir, Wallet<Link>) {
    let net = Net::new();
    for hub in [HUB, HUB2] {
        net.start(hub, FEE);
        net.keep_backups(hub, terms(2), (D * DAY) as i64);
    }
    let (dir, wallet) = wallet_with(&net, &[HUB, HUB2], 3).await;
    (net, dir, wallet)
}

fn held(wallet: &Wallet<Link>) -> Vec<(String, Msat, bool)> {
    let mut held: Vec<_> = wallet
        .notes()
        .unwrap()
        .into_iter()
        .map(|n| (n.hub, n.amount, n.known_to_hub))
        .collect();
    held.sort();
    held
}

fn balances(wallet: &Wallet<Link>) -> Vec<(String, Msat, Msat)> {
    (wallet.balance().unwrap().into_iter())
        .map(|b| (b.hub, b.available, b.pending))
        .collect()
}

fn hub_urls(wallet: &Wallet<Link>) -> Vec<String> {
    wallet.hubs().unwrap().into_iter().map(|h| h.0).collect()
}

async fn from_seed(net: &Arc<Net>) -> (tempfile::TempDir, Wallet<Link>) {
    wallet_with(net, &[], 0).await
}

fn id_at(wallet: &Wallet<Link>, url: &str, day: u64, slot: u8) -> [u8; 32] {
    let parts: [&[u8]; 2] = [&SEED, b"regtest"];
    let id_key = tagged_hash("licash/checkpoint/id", &parts);
    let info = &wallet
        .hubs()
        .unwrap()
        .into_iter()
        .find(|h| h.0 == url)
        .unwrap()
        .1;
    let hub = HubId::of(&info.address);
    tagged_hash(
        "licash/checkpoint/object",
        &[&id_key, &hub.0, &(day as u32).to_be_bytes(), &[slot], &[0]],
    )
}

/// A wallet of the same seed, with nothing else, restores the notes, the
/// hubs as they were trusted, and the extra codes of the wallet that wrote
/// its checkpoint at two hubs.
#[tokio::test]
async fn a_wallet_of_the_seed_restores_what_a_checkpoint_holds() {
    let (net, _dir, a) = two_hubs().await;
    a.add_code("shop").await.unwrap();
    a.backup_round(late(D)).await.unwrap();
    let (_dir_b, b) = from_seed(&net).await;
    assert!(b.hubs().unwrap().is_empty());

    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(restored.made_at, Some(late(D)));
    assert_eq!((restored.hubs, restored.notes), (2, 6));
    assert!(restored.unreachable.is_empty(), "{restored:?}");
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(held(&b), held(&a));
    assert_eq!(balances(&b), balances(&a));
    assert_eq!(hub_urls(&b), [HUB, HUB2]);
    let available = a
        .balance()
        .unwrap()
        .iter()
        .map(|b| b.available)
        .sum::<Msat>();
    assert_eq!(restored.balance, available);
    let labels: Vec<_> = b.codes().unwrap().into_iter().map(|c| c.label).collect();
    assert_eq!(labels, ["shop"]);

    let again = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!((again.hubs, again.notes), (2, 0), "merged, nothing twice");
    assert_eq!(held(&b), held(&a));
}

/// A note spent after the checkpoint is dropped by the restore, and the
/// change of that spend recovered: the restored wallet is what the wallet
/// is now.
#[tokio::test]
async fn a_note_spent_since_the_checkpoint_is_dropped_and_its_change_recovered() {
    let (net, dir, a) = one_hub(2, 3).await;
    a.backup_round(late(D)).await.unwrap();
    let bob = Wallet::create(
        &dir.path().join("bob.sqlite"),
        &[2; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    a.send(HUB, &bob.address(), Msat::sats(1000)).await.unwrap();
    let (_dir_b, b) = from_seed(&net).await;

    let restored = b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(held(&b), held(&a));
    assert_eq!(balances(&b), balances(&a));
    assert_eq!(restored.balance, a.balance().unwrap()[0].available);
    let again = b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert_eq!(held(&b), held(&a));
    assert_eq!(again.notes, 0);
}

/// Of several days' writes, the newest is the one restored.
#[tokio::test]
async fn the_newest_of_several_days_is_restored() {
    let (net, _dir, a) = one_hub(2, 3).await;
    a.backup_round(late(D)).await.unwrap();
    a.receive(&net.pay(HUB, &a.address(), 4000)).unwrap();
    at(&net, HUB, late(D + 1));
    a.backup_round(late(D + 1)).await.unwrap();
    let newest = held(&a);
    a.receive(&net.pay(HUB, &a.address(), 4001)).unwrap();
    at(&net, HUB, late(D + 2));
    let (_dir_b, b) = from_seed(&net).await;
    let restored = b
        .restore_from_hubs(&[HUB.into()], late(D + 2))
        .await
        .unwrap();
    assert_eq!(restored.made_at, Some(late(D + 1)));
    assert_eq!(restored.from.as_deref(), Some(HUB));
    assert_eq!(held(&b), newest);
}

/// An object altered at the hub with the newest copy is not believed: the
/// other hub's copy is taken, or an older day's at that hub alone.
#[tokio::test]
async fn an_altered_object_falls_back_to_another_copy_or_an_older_day() {
    let (net, _dir, a) = two_hubs().await;
    a.backup_round(late(D)).await.unwrap();
    a.receive(&net.pay(HUB, &a.address(), 4000)).unwrap();
    for hub in [HUB, HUB2] {
        at(&net, hub, late(D + 1));
    }
    let round = a.backup_round(late(D + 1)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert!(matches!(outcome(&round, HUB2), BackupOutcome::Wrote { .. }));
    let newest = held(&a);
    let id = id_at(&a, HUB, D + 1, 0);
    net.backups(HUB)
        .lock()
        .unwrap()
        .objects
        .get_mut(&id)
        .unwrap()
        .body[100] ^= 1;

    let (_dir_b, b) = from_seed(&net).await;
    let restored = b.restore_from_hubs(&urls(), late(D + 1)).await.unwrap();
    assert_eq!(restored.made_at, Some(late(D + 1)));
    assert_eq!(restored.from.as_deref(), Some(HUB2));
    assert_eq!(held(&b), newest);

    let (_dir_c, c) = from_seed(&net).await;
    let restored = c
        .restore_from_hubs(&[HUB.into()], late(D + 1))
        .await
        .unwrap();
    assert_eq!(
        restored.made_at,
        Some(late(D)),
        "the day before, at that hub"
    );
}

/// A hub of the checkpoint that does not answer is reported and its notes
/// left; a restore again, once it answers, takes them, none twice.
#[tokio::test]
async fn an_unreachable_hub_is_reported_and_a_later_restore_takes_its_notes() {
    let (net, _dir, a) = two_hubs().await;
    a.backup_round(late(D)).await.unwrap();
    net.stop(HUB2);
    let (_dir_b, b) = from_seed(&net).await;

    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(restored.made_at, Some(late(D)));
    assert_eq!((restored.hubs, restored.notes), (1, 3));
    assert_eq!(restored.unreachable, [HUB2]);
    assert_eq!(hub_urls(&b), [HUB]);
    let at_hub: Vec<_> = held(&a).into_iter().filter(|n| n.0 == HUB).collect();
    assert_eq!(held(&b), at_hub);

    net.restart(HUB2);
    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert!(restored.unreachable.is_empty(), "{restored:?}");
    assert_eq!((restored.hubs, restored.notes), (2, 3));
    assert_eq!(held(&b), held(&a));
    assert_eq!(hub_urls(&b), [HUB, HUB2]);
    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(restored.notes, 0);
    assert_eq!(held(&b), held(&a));
}

/// No hub keeps a checkpoint of the seed: nothing is imported, and a hub is
/// asked a bounded number of times.
#[tokio::test]
async fn no_checkpoint_anywhere_imports_nothing() {
    let net = Net::new();
    net.start(HUB, FEE);
    net.keep_backups(HUB, terms(2), (D * DAY) as i64);
    net.start(HUB2, FEE);
    let (_dir, b) = from_seed(&net).await;
    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(restored, Restored::default());
    assert!(b.hubs().unwrap().is_empty() && b.notes().unwrap().is_empty());
    let asked = net.asked.lock().unwrap();
    let reads = asked
        .iter()
        .filter(|(u, _)| u.contains("/v1/backups/"))
        .count();
    assert!(reads > 0 && reads <= 100, "{reads}");
}

/// A restored wallet writes its next checkpoint to a free id: no 409, no
/// payment wasted, whether it restored the day the checkpoint was written
/// (when it writes the day after) or later.
#[tokio::test]
async fn a_restored_wallets_next_write_meets_no_taken_id() {
    let (net, _dir, a) = one_hub(2, 3).await;
    a.backup_round(late(D)).await.unwrap();
    let (_dir_b, b) = from_seed(&net).await;
    b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    let round = b.backup_round(late(D)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue);
    assert!(round.warnings.is_empty(), "{round:?}");
    at(&net, HUB, late(D + 1));
    let round = b.backup_round(late(D + 1)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert!(round.warnings.is_empty(), "{round:?}");
    assert_eq!(payments(&b), 1);
    assert_eq!(kept(&net, HUB).len(), 2);

    let (_dir_c, c) = from_seed(&net).await;
    c.restore_from_hubs(&[HUB.into()], late(D + 1))
        .await
        .unwrap();
    let round = c.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "{round:?}");
    assert!(round.warnings.is_empty(), "{round:?}");
    at(&net, HUB, late(D + 2));
    let round = c.backup_round(late(D + 2)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert!(round.warnings.is_empty(), "{round:?}");
}

const KEY: [u8; 32] = [5; 32];

fn body(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn record(body: Vec<u8>, status: &[u8], urgent: bool) -> BackupRecord {
    BackupRecord {
        key: KEY,
        body,
        status: status.to_vec(),
        urgent,
    }
}

/// The id of the part `part` of a record's body of `slot` on `day` at `url`.
fn record_id(wallet: &Wallet<Link>, url: &str, day: u64, slot: u8, part: u8) -> [u8; 32] {
    let parts: [&[u8]; 2] = [&SEED, b"regtest"];
    let id_key = tagged_hash("licash/checkpoint/id", &parts);
    let info = &wallet
        .hubs()
        .unwrap()
        .into_iter()
        .find(|h| h.0 == url)
        .unwrap()
        .1;
    let hub = HubId::of(&info.address);
    tagged_hash(
        "licash/checkpoint/record",
        &[
            &id_key,
            &hub.0,
            &(day as u32).to_be_bytes(),
            &[slot],
            &[part],
        ],
    )
}

fn has(net: &Net, url: &str, id: &[u8; 32]) -> bool {
    net.backups(url).lock().unwrap().objects.contains_key(id)
}

/// The checkpoint the objects of the write of `slot` on `day` at `url` hold.
fn checkpoint_at(
    net: &Net,
    wallet: &Wallet<Link>,
    url: &str,
    day: u64,
    slot: u8,
) -> licash_wallet::BackupView {
    let id = id_at(wallet, url, day, slot);
    let object = net.backups(url).lock().unwrap().objects[&id].body.clone();
    open_backup(&SEED, ChainProfile::Core30DefaultRegtest, &[(id, object)]).unwrap()
}

fn writes(net: &Net, url: &str) -> usize {
    net.backups(url).lock().unwrap().writes
}

/// A record's body is its own group of exactly-OBJECT objects at each hub
/// that keeps backups, each paid, before the checkpoint that lists where it
/// is; an unchanged body is not written again the next day.
#[tokio::test]
async fn a_record_body_is_written_once_at_each_hub_as_paid_objects_and_listed() {
    let (net, _dir, wallet) = two_hubs().await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"open", false)])
        .unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    for url in [HUB, HUB2] {
        assert!(
            matches!(outcome(&round, url), BackupOutcome::Wrote { parts: 1, .. }),
            "{round:?}"
        );
        let objects = kept(&net, url);
        assert_eq!(objects.len(), 3, "two of the body, one checkpoint");
        assert!(objects.iter().all(|(_, body)| body.len() == OBJECT));
        for part in 0..2 {
            assert!(has(&net, url, &record_id(&wallet, url, D, 0, part)));
        }
        assert!(!has(&net, url, &record_id(&wallet, url, D, 0, 2)));
        assert!(has(&net, url, &id_at(&wallet, url, D, 0)));
        let stored = net.backups(url);
        assert!(stored
            .lock()
            .unwrap()
            .objects
            .values()
            .all(|o| o.paid == Msat::sats(2)));
        let listed = checkpoint_at(&net, &wallet, url, D, 0);
        assert_eq!(listed.records, [(KEY, b"open".to_vec(), 2)]);
    }
    assert_eq!(payments(&wallet), 6);

    for url in [HUB, HUB2] {
        at(&net, url, late(D + 1));
    }
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "{round:?}");
    assert_eq!(outcome(&round, HUB2), BackupOutcome::NotDue, "{round:?}");
    assert_eq!((writes(&net, HUB), writes(&net, HUB2)), (3, 3));
    assert_eq!(payments(&wallet), 6);
}

/// A status change writes the checkpoint only, with no body object; a body
/// near its expiry is written again, and both places are listed.
#[tokio::test]
async fn a_status_change_writes_only_the_checkpoint_and_a_body_is_renewed_near_expiry() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"open", false)])
        .unwrap();
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(writes(&net, HUB), 3);

    at(&net, HUB, late(D + 1));
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"closing", false)])
        .unwrap();
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert_eq!(writes(&net, HUB), 4, "the checkpoint, no body object");
    assert!(!has(&net, HUB, &record_id(&wallet, HUB, D + 1, 0, 0)));
    let listed = checkpoint_at(&net, &wallet, HUB, D + 1, 0);
    assert_eq!(listed.records, [(KEY, b"closing".to_vec(), 1)]);

    let kept_for = Terms::default().kept_for as u64 / DAY;
    let early = D + kept_for - 31;
    at(&net, HUB, late(early));
    let round = wallet.backup_round(late(early)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "{round:?}");
    let soon = D + kept_for - 29;
    at(&net, HUB, late(soon));
    let round = wallet.backup_round(late(soon)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    for part in 0..2 {
        assert!(has(&net, HUB, &record_id(&wallet, HUB, soon, 0, part)));
    }
    let listed = checkpoint_at(&net, &wallet, HUB, soon, 0);
    assert_eq!(listed.records[0].2, 2, "the old place and the new");
}

/// An urgent change is written at once, even after today's write and before
/// the hub's time of the day, once for each change; one that is not waits.
#[tokio::test]
async fn an_urgent_change_is_written_at_once_and_only_once() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"a", false)])
        .unwrap();
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(writes(&net, HUB), 3);

    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"b", false)])
        .unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "written today");

    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"c", true)])
        .unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(
        matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }),
        "{round:?}"
    );
    assert_eq!(writes(&net, HUB), 4);
    assert_eq!(checkpoint_at(&net, &wallet, HUB, D, 1).records[0].1, b"c");
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "once");

    wallet
        .set_backup_records(vec![record(body(40_000, 2), b"c", true)])
        .unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert_eq!(
        writes(&net, HUB),
        7,
        "a new body of two objects, a checkpoint"
    );
    for part in 0..2 {
        assert!(has(&net, HUB, &record_id(&wallet, HUB, D, 1, part)));
    }
    assert_eq!(checkpoint_at(&net, &wallet, HUB, D, 2).records[0].2, 1);

    let turn = turn(&wallet, D + 1);
    assert!(turn > 0);
    at(&net, HUB, (D + 1) * DAY);
    wallet
        .set_backup_records(vec![record(body(40_000, 2), b"d", false)])
        .unwrap();
    let round = wallet.backup_round((D + 1) * DAY).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "not its time");
    wallet
        .set_backup_records(vec![record(body(40_000, 2), b"e", true)])
        .unwrap();
    let round = wallet.backup_round((D + 1) * DAY).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert_eq!(
        checkpoint_at(&net, &wallet, HUB, D + 1, 0).records[0].1,
        b"e"
    );
}

/// A restore returns each record's status and body, the body from another
/// location when one hub lost it, none when every location did; the restored
/// wallet lists what it found in its own checkpoints until the objects
/// expire, unless the app sets the record, which then replaces it.
#[tokio::test]
async fn a_restore_returns_records_and_the_restored_wallet_keeps_them_listed() {
    let (net, _dir, a) = two_hubs().await;
    let content = body(100_000, 3);
    a.set_backup_records(vec![record(content.clone(), b"open", false)])
        .unwrap();
    a.backup_round(late(D)).await.unwrap();
    let found = RestoredRecord {
        key: KEY,
        status: b"open".to_vec(),
        body: Some(content.clone()),
    };

    let (_dir_b, b) = from_seed(&net).await;
    let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(restored.records, std::slice::from_ref(&found));
    assert_eq!(
        b.backup_view().unwrap().records,
        [(KEY, b"open".to_vec(), 2)]
    );
    b.set_backup_records(vec![record(content.clone(), b"open", false)])
        .unwrap();
    for url in [HUB, HUB2] {
        at(&net, url, late(D + 1));
    }
    b.backup_round(late(D + 1)).await.unwrap();
    for url in [HUB, HUB2] {
        assert!(
            !has(&net, url, &record_id(&b, url, D + 1, 0, 0)),
            "a body read at both places is written at neither"
        );
    }
    for url in [HUB, HUB2] {
        at(&net, url, late(D));
    }

    for part in 0..4 {
        net.backups(HUB)
            .lock()
            .unwrap()
            .objects
            .remove(&record_id(&a, HUB, D, 0, part));
    }
    let (_dir_c, c) = from_seed(&net).await;
    let restored = c.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(
        restored.records,
        std::slice::from_ref(&found),
        "from the other location"
    );

    for part in 0..4 {
        net.backups(HUB2)
            .lock()
            .unwrap()
            .objects
            .remove(&record_id(&a, HUB2, D, 0, part));
    }
    let (_dir_d, d) = from_seed(&net).await;
    let restored = d.restore_from_hubs(&urls(), late(D)).await.unwrap();
    assert_eq!(
        restored.records,
        [RestoredRecord {
            body: None,
            ..found.clone()
        }]
    );
    assert!(!restored.problems.is_empty());

    for url in [HUB, HUB2] {
        at(&net, url, late(D + 1));
    }
    let round = d.backup_round(late(D + 1)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert_eq!(
        checkpoint_at(&net, &d, HUB, D + 1, 0).records,
        [(KEY, b"open".to_vec(), 2)],
        "unreadable, and still listed"
    );
    d.set_backup_records(vec![record(content, b"open", false)])
        .unwrap();
    at(&net, HUB, late(D + 2));
    at(&net, HUB2, late(D + 2));
    d.backup_round(late(D + 2)).await.unwrap();
    for url in [HUB, HUB2] {
        for part in 0..4 {
            assert!(
                has(&net, url, &record_id(&d, url, D + 2, 0, part)),
                "the places that held nothing are written to"
            );
        }
    }

    let kept_for = Terms::default().kept_for as u64 / DAY;
    let after = D + 2 + kept_for + 1;
    for url in [HUB, HUB2] {
        at(&net, url, late(after));
    }
    let (_dir_e, e) = from_seed(&net).await;
    e.restore_from_hubs(&urls(), late(D + 2)).await.unwrap();
    e.backup_round(late(after)).await.unwrap();
    assert!(
        e.backup_view().unwrap().records.is_empty(),
        "a carried record is given up when its objects expire"
    );
}

/// The notes a contract's recovery claimed are carried with the contract's
/// id and restored claimed, not spendable, and the checkpoint is not written
/// again for them.
#[tokio::test]
async fn notes_a_recovery_claimed_are_carried_and_restored_claimed() {
    let (net, _dir, a) = one_hub(2, 4).await;
    let contract = [7; 32];
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = ClaimSlot {
        id: contract,
        keyset,
        cap: 6_500,
        max: 32,
    };
    let claimed = a.claim_notes(&contract, &[slot]).unwrap();
    assert!(!claimed.is_empty());
    assert_eq!(held(&a).len(), 4 - claimed.len());

    let round = a.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    let spendable = held(&a);
    assert_eq!(
        a.backup_view().unwrap().claimed,
        vec![contract; claimed.len()]
    );
    at(&net, HUB, late(D + 1));
    let round = a.backup_round(late(D + 1)).await.unwrap();
    assert_eq!(outcome(&round, HUB), BackupOutcome::NotDue, "{round:?}");

    let (_dir_b, b) = from_seed(&net).await;
    let restored = b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(held(&b), spendable);
    let again = b.claimed_notes(&contract, &keyset).unwrap();
    let amounts = |notes: &[licash_wallet::ClaimNote]| {
        notes.iter().map(|n| n.note.amount()).collect::<Vec<_>>()
    };
    assert_eq!(amounts(&again), amounts(&claimed));
    assert_eq!(b.unclaim_notes(&contract).unwrap(), claimed.len());
    assert_eq!(held(&b).len(), 4);
}

/// A set of records refused changes nothing.
#[tokio::test]
async fn a_set_of_records_too_large_or_with_a_key_twice_is_refused_whole() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(10, 1), b"kept", false)])
        .unwrap();
    let big = record(body(10, 1), &vec![0; MOST_STATUS + 1], false);
    let long = record(vec![0; MOST_RECORD_PARTS * 33_000], b"", false);
    assert!(wallet.set_backup_records(vec![big]).is_err());
    assert!(wallet.set_backup_records(vec![long]).is_err());
    let twice = record(body(10, 1), b"x", false);
    assert!(wallet
        .set_backup_records(vec![twice.clone(), twice])
        .is_err());
    wallet.backup_round(late(D)).await.unwrap();
    let object = kept(&net, HUB)
        .into_iter()
        .find(|(id, _)| *id == id_at(&wallet, HUB, D, 0))
        .unwrap();
    let listed = open_backup(&SEED, ChainProfile::Core30DefaultRegtest, &[object]).unwrap();
    assert_eq!(listed.records, [(KEY, b"kept".to_vec(), 1)]);
}

/// A body write interrupted is finished with the payment already made, and
/// an id of the record domain that is taken moves it to the next slot.
#[tokio::test]
async fn an_interrupted_body_write_is_finished_and_a_taken_id_moves_it_a_slot() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"open", false)])
        .unwrap();
    net.backups(HUB).lock().unwrap().lose = Some(Lost::Request);
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert!(wallet.backup_status().unwrap()[0].body_reason.is_some());
    assert_eq!(payments(&wallet), 3, "both parts paid, then the checkpoint");
    assert_eq!(writes(&net, HUB), 1);
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(payments(&wallet), 3, "no body paid twice");
    assert_eq!(writes(&net, HUB), 3);
    assert!(wallet.backup_status().unwrap()[0].body_reason.is_none());

    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"open", false)])
        .unwrap();
    net.backups(HUB)
        .lock()
        .unwrap()
        .plant(record_id(&wallet, HUB, D, 0, 0), vec![7; OBJECT]);
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }));
    assert!(round
        .warnings
        .iter()
        .any(|w| w.contains("another device writes backups with this seed")));
    for part in 0..2 {
        assert!(has(&net, HUB, &record_id(&wallet, HUB, D, 1, part)));
    }
    assert_eq!(checkpoint_at(&net, &wallet, HUB, D, 0).records[0].2, 1);
}

/// A hub refusing a body does not stop its checkpoint: the round warns, the
/// status says why, the checkpoint lists no place there, no other body is
/// begun (and paid for) that day, and the body is written once it is taken.
#[tokio::test]
async fn a_body_a_hub_refuses_does_not_stop_its_checkpoint() {
    let (net, _dir, wallet) = one_hub(2, 3).await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"open", false)])
        .unwrap();
    net.backups(HUB)
        .lock()
        .unwrap()
        .refuse
        .insert(record_id(&wallet, HUB, D, 0, 0));
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(
        matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }),
        "{round:?}"
    );
    assert!(round
        .warnings
        .iter()
        .any(|w| w.contains(HUB) && w.contains("record body")));
    let status = &wallet.backup_status().unwrap()[0];
    assert!(status.body_reason.is_some());
    assert!(status.reason.is_none());
    assert_eq!(
        checkpoint_at(&net, &wallet, HUB, D, 0).records,
        [(KEY, b"open".to_vec(), 0)]
    );
    assert!(!has(&net, HUB, &record_id(&wallet, HUB, D, 0, 0)));
    let paid = payments(&wallet);

    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"closed", true)])
        .unwrap();
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!(
        checkpoint_at(&net, &wallet, HUB, D, 1).records[0].1,
        b"closed"
    );
    assert_eq!(payments(&wallet), paid + 1, "the checkpoint's, no body");

    at(&net, HUB, late(D + 1));
    wallet.backup_round(late(D + 1)).await.unwrap();
    assert!(has(&net, HUB, &record_id(&wallet, HUB, D + 1, 0, 0)));
    assert!(wallet.backup_status().unwrap()[0].body_reason.is_none());
}

/// A restore trusts only the places it read the body at: the app's record
/// (or, if the app never sets it, the carried body) is written where it was
/// missing and not where it was found.
#[tokio::test]
async fn a_restore_writes_the_body_only_where_it_was_not_found() {
    let (net, _dir, a) = two_hubs().await;
    let content = body(40_000, 4);
    a.set_backup_records(vec![record(content.clone(), b"open", false)])
        .unwrap();
    a.backup_round(late(D)).await.unwrap();
    for part in 0..2 {
        net.backups(HUB2)
            .lock()
            .unwrap()
            .objects
            .remove(&record_id(&a, HUB2, D, 0, part));
    }

    for set in [true, false] {
        let (_dir_b, b) = from_seed(&net).await;
        let restored = b.restore_from_hubs(&urls(), late(D)).await.unwrap();
        assert_eq!(restored.records[0].body.as_ref(), Some(&content));
        if set {
            b.set_backup_records(vec![record(content.clone(), b"open", false)])
                .unwrap();
        }
        let before = writes(&net, HUB);
        for url in [HUB, HUB2] {
            at(&net, url, late(D + 1));
        }
        b.backup_round(late(D + 1)).await.unwrap();
        for part in 0..2 {
            assert!(has(&net, HUB2, &record_id(&b, HUB2, D + 1, 0, part)));
            assert!(!has(&net, HUB, &record_id(&b, HUB, D + 1, 0, part)));
        }
        assert_eq!(writes(&net, HUB), before + 1, "its checkpoint only");
        for url in [HUB, HUB2] {
            at(&net, url, late(D));
            let stored = net.backups(url);
            stored.lock().unwrap().objects.retain(|id, _| {
                (0..2).all(|p| *id != record_id(&b, url, D + 1, 0, p))
                    && *id != id_at(&b, url, D + 1, 0)
            });
        }
    }
}

fn file_of(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("w.sqlite")
}

async fn seedless_with(
    net: &Arc<Net>,
    hubs: &[&str],
    notes: usize,
) -> (tempfile::TempDir, Wallet<Link>) {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create_without_seed(
        &file_of(&dir),
        &SEED,
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    for hub in hubs {
        wallet.add_hub(hub).await.unwrap();
        for i in 0..notes {
            let payment = net.pay(hub, &wallet.address(), 3000 + i as u64);
            wallet.receive(&payment).unwrap();
        }
    }
    (dir, wallet)
}

fn reopened(dir: &tempfile::TempDir, net: &Arc<Net>) -> Wallet<Link> {
    Wallet::open_with_seed(&file_of(dir), &SEED, Link(net.clone())).unwrap()
}

fn file_stores_seed(dir: &tempfile::TempDir) -> bool {
    rusqlite::Connection::open(file_of(dir))
        .unwrap()
        .query_row("SELECT seed IS NOT NULL FROM meta", [], |r| r.get(0))
        .unwrap()
}

fn settings_rows(dir: &tempfile::TempDir) -> i64 {
    let file = rusqlite::Connection::open(file_of(dir)).unwrap();
    let made: i64 = file
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'settings'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    match made {
        0 => 0,
        _ => file
            .query_row("SELECT count(*) FROM settings", [], |r| r.get(0))
            .unwrap(),
    }
}

fn hub_net(price: u64) -> Arc<Net> {
    let net = Net::new();
    net.start(HUB, FEE);
    net.keep_backups(HUB, terms(price), (D * DAY) as i64);
    net
}

/// A wallet whose file stores no seed, opened with it, writes its backups
/// paid as any wallet's, audits them after reopening, and a fresh one of the
/// same seed restores its notes; its file stores no seed throughout.
#[tokio::test]
async fn a_seedless_wallet_writes_audits_and_restores_with_its_seed() {
    let net = hub_net(2);
    let (dir, a) = seedless_with(&net, &[HUB], 3).await;
    a.set_hub_backups(true).unwrap();
    let round = a.backup_round(late(D)).await.unwrap();
    assert!(
        matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }),
        "{round:?}"
    );
    assert!(round.warnings.is_empty(), "{round:?}");
    assert_eq!(payments(&a), 1);
    let objects = kept(&net, HUB);
    assert_eq!(objects.len(), 1);
    assert!(net
        .backups(HUB)
        .lock()
        .unwrap()
        .objects
        .values()
        .all(|o| o.paid == Msat::sats(2)));
    assert!(has(&net, HUB, &id_at(&a, HUB, D, 0)));
    drop(a);

    let a = reopened(&dir, &net);
    assert!(a.hub_backups().unwrap());
    let audits = a.backup_audit(late(D)).await.unwrap();
    assert_eq!(audits[0].1, AuditOutcome::Passed);

    let (dir_b, b) = seedless_with(&net, &[], 0).await;
    let restored = b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!((restored.hubs, restored.notes), (1, 3));
    assert_eq!(held(&b), held(&a));
    assert!(!file_stores_seed(&dir));
    assert!(!file_stores_seed(&dir_b));
}

/// The two kinds of wallet of one seed write under the same ids and read
/// each other's checkpoints.
#[tokio::test]
async fn checkpoints_of_either_kind_of_wallet_restore_into_the_other() {
    let net = hub_net(2);
    let (_dir_a, stored) = wallet_with(&net, &[HUB], 3).await;
    stored.backup_round(late(D)).await.unwrap();
    let (_dir_b, seedless) = seedless_with(&net, &[], 0).await;
    let restored = seedless
        .restore_from_hubs(&[HUB.into()], late(D))
        .await
        .unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(restored.notes, 3);
    assert_eq!(held(&seedless), held(&stored));

    let other = hub_net(2);
    let (_dir_c, writer) = seedless_with(&other, &[HUB], 3).await;
    writer.set_hub_backups(true).unwrap();
    writer.backup_round(late(D)).await.unwrap();
    let (_dir_d, reader) = from_seed(&other).await;
    let restored = reader
        .restore_from_hubs(&[HUB.into()], late(D))
        .await
        .unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(restored.notes, 3);
    assert_eq!(held(&reader), held(&writer));

    let net = hub_net(2);
    let ids = |net: &Net| {
        (kept(net, HUB).into_iter())
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    let (_dir_e, stored) = wallet_with(&net, &[HUB], 3).await;
    stored.backup_round(late(D)).await.unwrap();
    let by_stored = ids(&net);
    assert_eq!(by_stored, [id_at(&stored, HUB, D, 0)]);
    net.backups(HUB).lock().unwrap().objects.clear();
    let (_dir_f, seedless) = seedless_with(&net, &[HUB], 3).await;
    seedless.set_hub_backups(true).unwrap();
    seedless.backup_round(late(D)).await.unwrap();
    assert_eq!(ids(&net), by_stored);
}

/// With no choice made, a wallet storing its seed writes and one that does
/// not neither writes, pays nor warns; a choice, either way, is honored by
/// both and survives reopening.
#[tokio::test]
async fn the_setting_is_the_choice_else_whether_the_file_stores_the_seed() {
    for stores in [true, false] {
        let net = hub_net(2);
        let (dir, wallet) = match stores {
            true => wallet_with(&net, &[HUB], 3).await,
            false => seedless_with(&net, &[HUB], 3).await,
        };
        assert_eq!(file_stores_seed(&dir), stores);
        assert_eq!(wallet.hub_backups_chosen().unwrap(), None);
        assert_eq!(wallet.hub_backups().unwrap(), stores);

        if !stores {
            let before = wallet.balance().unwrap()[0].available;
            let round = wallet.backup_round(late(D)).await.unwrap();
            assert!(
                round.hubs.is_empty() && round.warnings.is_empty(),
                "{round:?}"
            );
            let round = wallet.backup_round_now(late(D)).await.unwrap();
            assert!(
                round.hubs.is_empty() && round.warnings.is_empty(),
                "{round:?}"
            );
            assert!(wallet.backup_audit(late(D)).await.unwrap().is_empty());
            assert!(wallet.backup_audit_now(late(D)).await.unwrap().is_empty());
            assert_eq!(writes(&net, HUB), 0);
            assert_eq!(payments(&wallet), 0);
            assert_eq!(wallet.balance().unwrap()[0].available, before);
            assert_eq!(settings_rows(&dir), 0);
        }

        let mut wallet = wallet;
        for on in [false, true, false] {
            wallet.set_hub_backups(on).unwrap();
            assert_eq!(wallet.hub_backups_chosen().unwrap(), Some(on));
            assert_eq!(wallet.hub_backups().unwrap(), on);
            drop(wallet);
            wallet = reopened(&dir, &net);
            assert_eq!(wallet.hub_backups_chosen().unwrap(), Some(on));
            assert_eq!(wallet.hub_backups().unwrap(), on);
            let round = wallet.backup_round_now(late(D)).await.unwrap();
            assert_eq!(!round.hubs.is_empty(), on, "{round:?}");
        }
        assert_eq!(settings_rows(&dir), 1);
    }
}

/// A restore works while backups are off, and neither turns them on nor
/// writes the choice.
#[tokio::test]
async fn a_restore_leaves_the_setting_of_a_seedless_wallet_as_it_was() {
    let net = hub_net(2);
    let (_dir_a, a) = wallet_with(&net, &[HUB], 3).await;
    a.backup_round(late(D)).await.unwrap();

    let (dir, b) = seedless_with(&net, &[], 0).await;
    assert!(!b.hub_backups().unwrap());
    let restored = b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(restored.notes, 3);
    assert_eq!(held(&b), held(&a));
    assert_eq!(b.hub_backups_chosen().unwrap(), None);
    assert!(!b.hub_backups().unwrap());
    assert_eq!(settings_rows(&dir), 0);
    assert_eq!(payments(&b), 0);

    let (dir, c) = seedless_with(&net, &[], 0).await;
    c.set_hub_backups(false).unwrap();
    c.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert_eq!(c.hub_backups_chosen().unwrap(), Some(false));
    assert_eq!(held(&c), held(&a));
    assert_eq!(settings_rows(&dir), 1);
}

/// A seedless wallet's records are written, listed and restored as a
/// seed-storing wallet's are.
#[tokio::test]
async fn a_seedless_wallets_records_are_restored_into_another_of_its_seed() {
    let net = hub_net(2);
    let (_dir_a, a) = seedless_with(&net, &[HUB], 3).await;
    a.set_hub_backups(true).unwrap();
    let content = body(100_000, 3);
    a.set_backup_records(vec![record(content.clone(), b"open", false)])
        .unwrap();
    let round = a.backup_round(late(D)).await.unwrap();
    assert!(
        matches!(outcome(&round, HUB), BackupOutcome::Wrote { .. }),
        "{round:?}"
    );
    for part in 0..4 {
        assert!(has(&net, HUB, &record_id(&a, HUB, D, 0, part)));
    }

    let (_dir_b, b) = seedless_with(&net, &[], 0).await;
    let restored = b.restore_from_hubs(&[HUB.into()], late(D)).await.unwrap();
    assert!(restored.problems.is_empty(), "{restored:?}");
    assert_eq!(
        restored.records,
        [RestoredRecord {
            key: KEY,
            status: b"open".to_vec(),
            body: Some(content),
        }]
    );
    assert_eq!(held(&b), held(&a));
}

/// The hubs a turn wrote at, and those it left alone.
fn split(turn: &BackupTurn) -> (Vec<&str>, Vec<&str>) {
    let (wrote, rest): (Vec<_>, Vec<_>) = (turn.round.hubs.iter())
        .map(|(url, outcome)| (url.as_str(), outcome))
        .partition(|(_, outcome)| matches!(outcome, BackupOutcome::Wrote { .. }));
    (
        wrote.into_iter().map(|(url, _)| url).collect(),
        rest.into_iter().map(|(url, _)| url).collect(),
    )
}

/// Two hubs both due write one after the other, a turn at a time, so that
/// they never see the wallet at once; a hub left waiting is not asked.
#[tokio::test]
async fn a_turn_writes_at_one_hub_and_the_next_at_the_other() {
    let (net, _dir, wallet) = two_hubs().await;
    let first = wallet.backup_turn(late(D)).await.unwrap();
    let (wrote, waiting) = split(&first);
    assert_eq!((wrote.len(), waiting.len()), (1, 1), "{first:?}");
    let (wrote, waiting) = (wrote[0], waiting[0]);
    assert_eq!(outcome(&first.round, waiting), BackupOutcome::NotDue);
    assert_eq!((writes(&net, wrote), writes(&net, waiting)), (1, 0));
    assert_eq!(payments(&wallet), 1);

    let second = wallet.backup_turn(late(D)).await.unwrap();
    assert!(
        matches!(outcome(&second.round, waiting), BackupOutcome::Wrote { .. }),
        "{second:?}"
    );
    assert_eq!(outcome(&second.round, wrote), BackupOutcome::NotDue);
    assert_eq!((writes(&net, wrote), writes(&net, waiting)), (1, 1));

    let third = wallet.backup_turn(late(D)).await.unwrap();
    assert!(split(&third).0.is_empty(), "{third:?}");
    assert_eq!((writes(&net, wrote), writes(&net, waiting)), (1, 1));
}

/// A turn audits the hub it wrote at and no other; one that wrote nothing
/// asks one hub at most, the others waiting for a later turn.
#[tokio::test]
async fn a_turn_audits_at_one_hub_only() {
    let (net, _dir, wallet) = two_hubs().await;
    let first = wallet.backup_turn(late(D)).await.unwrap();
    let wrote = split(&first).0[0].to_owned();
    assert_eq!(first.audits, [(wrote.clone(), AuditOutcome::Passed)]);
    let second = wallet.backup_turn(late(D)).await.unwrap();
    let other = split(&second).0[0].to_owned();
    assert_ne!(other, wrote);
    assert_eq!(second.audits, [(other.clone(), AuditOutcome::Passed)]);

    for url in [HUB, HUB2] {
        at(&net, url, late(D + 1));
    }
    let idle = wallet.backup_turn(late(D + 1)).await.unwrap();
    assert!(split(&idle).0.is_empty(), "{idle:?}");
    let asked = |turn: &BackupTurn| {
        (turn.audits.iter())
            .filter(|(_, outcome)| *outcome != AuditOutcome::NotDue)
            .count()
    };
    assert_eq!(asked(&idle), 1, "{idle:?}");
    assert_eq!(idle.audits.last().unwrap().1, AuditOutcome::Passed);
    let next = wallet.backup_turn(late(D + 1)).await.unwrap();
    assert_eq!(asked(&next), 1, "{next:?}");
    assert_ne!(next.audits.last().unwrap().0, idle.audits.last().unwrap().0);
    let done = wallet.backup_turn(late(D + 1)).await.unwrap();
    assert_eq!(asked(&done), 0, "{done:?}");
}

/// An urgent change of a record is written at every hub in one turn, though
/// a hub took the turn already.
#[tokio::test]
async fn an_urgent_change_is_written_at_both_hubs_in_one_turn() {
    let (net, _dir, wallet) = two_hubs().await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"a", false)])
        .unwrap();
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!((writes(&net, HUB), writes(&net, HUB2)), (3, 3));

    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"b", true)])
        .unwrap();
    let turn = wallet.backup_turn(late(D)).await.unwrap();
    for url in [HUB, HUB2] {
        assert!(
            matches!(outcome(&turn.round, url), BackupOutcome::Wrote { .. }),
            "{turn:?}"
        );
    }
    assert_eq!((writes(&net, HUB), writes(&net, HUB2)), (4, 4));
    assert_eq!(turn.audits.len(), 1, "{turn:?}");

    let again = wallet.backup_turn(late(D)).await.unwrap();
    assert!(split(&again).0.is_empty(), "{again:?}");
}

/// An urgent change with a new body is written at both hubs in one turn,
/// the bodies at both before either checkpoint, so that each checkpoint
/// lists the body at both hubs.
#[tokio::test]
async fn an_urgent_new_body_is_listed_at_both_hubs_by_each_checkpoint() {
    let (net, _dir, wallet) = two_hubs().await;
    wallet
        .set_backup_records(vec![record(body(40_000, 1), b"a", false)])
        .unwrap();
    wallet.backup_round(late(D)).await.unwrap();
    assert_eq!((writes(&net, HUB), writes(&net, HUB2)), (3, 3));

    wallet
        .set_backup_records(vec![record(body(40_000, 2), b"b", true)])
        .unwrap();
    let turn = wallet.backup_turn(late(D)).await.unwrap();
    for url in [HUB, HUB2] {
        assert!(
            matches!(outcome(&turn.round, url), BackupOutcome::Wrote { .. }),
            "{turn:?}"
        );
        assert_eq!(
            writes(&net, url),
            3 + 3,
            "a body of two objects, a checkpoint"
        );
        for part in 0..2 {
            assert!(has(&net, url, &record_id(&wallet, url, D, 1, part)));
        }
        let listed = checkpoint_at(&net, &wallet, url, D, 1);
        assert_eq!(listed.records, [(KEY, b"b".to_vec(), 2)], "{url}");
    }
}

/// A hub passed over, too dear or holding too little of the wallet's, does
/// not take the turn: the other is written in it, whatever their order.
#[tokio::test]
async fn a_hub_passed_over_does_not_take_the_turn() {
    for dear in [true, false] {
        for _ in 0..4 {
            let net = Net::new();
            for hub in [HUB, HUB2] {
                net.start(hub, FEE);
                net.keep_backups(
                    hub,
                    terms(if hub == HUB && dear { 6 } else { 2 }),
                    (D * DAY) as i64,
                );
            }
            let (_dir, wallet) = match dear {
                true => wallet_with(&net, &[HUB, HUB2], 3).await,
                false => {
                    let made = wallet_with(&net, &[HUB2], 3).await;
                    made.1.add_hub(HUB).await.unwrap();
                    made.1
                        .receive(&net.pay(HUB, &made.1.address(), 1999))
                        .unwrap();
                    made
                }
            };
            let turn = wallet.backup_turn(late(D)).await.unwrap();
            assert!(
                matches!(
                    outcome(&turn.round, HUB),
                    BackupOutcome::Skipped(_) | BackupOutcome::NotDue
                ),
                "{turn:?}"
            );
            assert!(
                matches!(outcome(&turn.round, HUB2), BackupOutcome::Wrote { .. }),
                "{turn:?}"
            );
            assert_eq!((writes(&net, HUB), writes(&net, HUB2)), (0, 1));
            assert_eq!(turn.audits, [(HUB2.to_owned(), AuditOutcome::Passed)]);
        }
    }
}

/// A turn does nothing while backups are off.
#[tokio::test]
async fn a_turn_does_nothing_while_backups_are_off() {
    let (net, _dir, wallet) = two_hubs().await;
    wallet.set_hub_backups(false).unwrap();
    assert_eq!(
        wallet.backup_turn(late(D)).await.unwrap(),
        BackupTurn::default()
    );
    assert_eq!((writes(&net, HUB), writes(&net, HUB2)), (0, 0));
}
