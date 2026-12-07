//! Notes a contract's force close claims on Bitcoin: taken out of every
//! payment, all or none, given back only when asked.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::sync::Arc;

use licash::spend::ChainProfile;
use licash_api::Fee;
use licash_wallet::{ClaimNote, ClaimSlot, Error, Wallet};
use net::{Link, Net, HUB};

const FEE: Fee = Fee {
    base: Msat::sats(2),
    ppm: 0,
};
const ID: [u8; 32] = [7; 32];

struct Party {
    _dir: tempfile::TempDir,
    wallet: Wallet<Link>,
    keyset: [u8; 32],
}

/// A wallet of the owner of `[seed; 32]` that added the hub at [`HUB`],
/// paid `amounts` there.
async fn party(net: &Arc<Net>, seed: u8, amounts: &[u64]) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(&format!("{HUB}/")).await.unwrap();
    for amount in amounts {
        wallet
            .receive(&net.pay(HUB, &wallet.address(), *amount))
            .unwrap();
    }
    let keyset = *net.hub(HUB).info().keysets[0].id();
    Party {
        _dir: dir,
        wallet,
        keyset,
    }
}

fn network() -> Arc<Net> {
    let net = Net::new();
    net.start(HUB, FEE);
    net
}

fn available(wallet: &Wallet<Link>) -> Msat {
    wallet.balance().unwrap().iter().map(|b| b.available).sum()
}

/// The slot of contract `id` at the hub of `p`'s keyset.
fn slot(p: &Party, id: [u8; 32], cap: u64, max: usize) -> ClaimSlot {
    ClaimSlot {
        id,
        keyset: p.keyset,
        cap,
        max,
    }
}

fn denominations(notes: &[ClaimNote]) -> Vec<Msat> {
    notes
        .iter()
        .map(|n| n.note.message().denomination())
        .collect()
}

#[tokio::test]
async fn a_claim_takes_the_notes_recovering_its_cap_out_of_every_payment() {
    let net = network();
    // 64 + 32 + 4, then 4.
    let p = party(&net, 1, &[100, 4]).await;
    let w = &p.wallet;
    assert_eq!(available(w), Msat::sats(104));

    // A contract alone recovers its whole cap: of 64 + 4 + 4, 2 sat lost,
    // rather than 68 of 64 + 4 (or 26 lost of 64 + 32).
    let slots = [slot(&p, ID, 70, 32)];
    assert_eq!(w.recoverable(&slots, 0, None).unwrap()[&ID], 70);
    let claimed = w.claim_notes(&ID, &slots).unwrap();
    assert_eq!(
        denominations(&claimed),
        [Msat::sats(64), Msat::sats(4), Msat::sats(4)]
    );
    assert_eq!(available(w), Msat::sats(32));
    let again = w.claimed_notes(&ID, &p.keyset).unwrap();
    assert_eq!(
        denominations(&again),
        [Msat::sats(64), Msat::sats(4), Msat::sats(4)]
    );

    // No payment takes them.
    let to = party(&net, 2, &[]).await.wallet.address();
    assert!(matches!(
        w.send(HUB, &to, Msat::sats(40)).await,
        Err(Error::Insufficient { .. })
    ));
    w.send(HUB, &to, Msat::sats(30)).await.unwrap();
    assert_eq!(
        denominations(&w.claimed_notes(&ID, &p.keyset).unwrap()),
        [Msat::sats(64), Msat::sats(4), Msat::sats(4)]
    );
}

#[tokio::test]
async fn contracts_at_a_hub_recover_the_most_together_each_claiming_its_share() {
    let net = network();
    // 64 + 32 + 4 + 4.
    let p = party(&net, 1, &[100, 4]).await;
    let w = &p.wallet;
    let other = [8; 32];
    // The first alone would claim 64 + 4 + 4 for 70: together, all 104,
    // the most to the first.
    let slots = [slot(&p, ID, 70, 32), slot(&p, other, 40, 32)];
    let recoverable = w.recoverable(&slots, 0, None).unwrap();
    assert_eq!((recoverable[&ID], recoverable[&other]), (68, 36));
    // Reading it took nothing.
    assert_eq!(available(w), Msat::sats(104));

    let mine = w.claim_notes(&ID, &slots).unwrap();
    assert_eq!(denominations(&mine), [Msat::sats(64), Msat::sats(4)]);
    // Its recovery took its notes: it holds none back from the other.
    let recoverable = w.recoverable(&slots, 0, None).unwrap();
    assert_eq!((recoverable[&ID], recoverable[&other]), (0, 36));
    let theirs = w.claim_notes(&other, &slots).unwrap();
    assert_eq!(denominations(&theirs), [Msat::sats(32), Msat::sats(4)]);
    assert_eq!(available(w), Msat::sats(0));
    // A recovery claims in a slot of its own only.
    assert!(matches!(
        w.claim_notes(&[9; 32], &slots),
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn a_claimed_note_shows_its_ownership_under_the_wallet_s_spending_root() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    let w = &p.wallet;
    let claimed = w.claim_notes(&ID, &[slot(&p, ID, 1_000, 32)]).unwrap();
    let ownerships = w.ownerships(&claimed).unwrap();
    assert_eq!(ownerships.len(), claimed.len());
    let root = w.address().spend();
    for (n, o) in claimed.iter().zip(&ownerships) {
        o.verify(&root, n.note.message()).unwrap();
    }
    // Another wallet's ownerships are not hers, nor hers of its notes.
    let other = party(&net, 2, &[100]).await;
    let theirs = other
        .wallet
        .claim_notes(&ID, &[slot(&other, ID, 1_000, 32)])
        .unwrap();
    assert!(w.ownerships(&theirs).is_err());
    let root = other.wallet.address().spend();
    assert!(ownerships[0]
        .verify(&root, claimed[0].note.message())
        .is_err());
}

#[tokio::test]
async fn a_claim_takes_as_many_notes_as_it_may_hold() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    let claimed = p
        .wallet
        .claim_notes(&ID, &[slot(&p, ID, 1_000, 2)])
        .unwrap();
    assert_eq!(denominations(&claimed), [Msat::sats(64), Msat::sats(32)]);
}

#[tokio::test]
async fn coverage_previews_whole_notes_once_without_reserving_them() {
    let net = network();
    let p = party(&net, 1, &[100, 4]).await;
    let other = [8; 32];
    let slots = [slot(&p, ID, 70, 32), slot(&p, other, 70, 32)];
    let shares = |w: &Wallet<Link>| {
        let recoverable = w.recoverable(&slots, 0, None).unwrap();
        (recoverable[&ID], recoverable[&other])
    };
    assert_eq!(shares(&p.wallet), (68, 36));
    assert_eq!(available(&p.wallet), Msat::sats(104));
    assert!(p.wallet.claimed_notes(&ID, &p.keyset).unwrap().is_empty());
    let first = p.wallet.claim_notes(&ID, &slots).unwrap();
    assert_eq!(
        denominations(&first).iter().copied().sum::<Msat>(),
        Msat::sats(68)
    );
    assert_eq!(shares(&p.wallet), (0, 36));
    let second = p.wallet.claim_notes(&other, &slots).unwrap();
    assert_eq!(
        denominations(&second).iter().copied().sum::<Msat>(),
        Msat::sats(36)
    );
}

#[tokio::test]
async fn coverage_obeys_note_limits_caps_and_exact_keysets() {
    let net = network();
    let p = party(&net, 1, &[64]).await;
    let alone = |slot: ClaimSlot| p.wallet.recoverable(&[slot], 0, None).unwrap()[&slot.id];
    // A note above the cap recovers the cap, its excess lost.
    assert_eq!(alone(slot(&p, ID, 60, 32)), 60);
    assert_eq!(alone(slot(&p, ID, 128, 0)), 0);
    let elsewhere = ClaimSlot {
        keyset: [9; 32],
        ..slot(&p, ID, 128, 32)
    };
    assert_eq!(alone(elsewhere), 0);
    let p = party(&net, 2, &[100]).await;
    let slots = [slot(&p, ID, 1_000, 2), slot(&p, [8; 32], 1_000, 1)];
    let recoverable = p.wallet.recoverable(&slots, 0, None).unwrap();
    assert_eq!((recoverable[&ID], recoverable[&[8; 32]]), (96, 4));
}

#[tokio::test]
async fn coverage_counts_notes_with_an_unlink_under_way_but_not_dropped_or_taken_ones() {
    let net = network();
    let p = party(&net, 1, &[100, 4]).await;
    let db = rusqlite::Connection::open(p._dir.path().join("w.sqlite")).unwrap();
    db.execute(
        "UPDATE notes SET session = 'unlink-in-progress' WHERE denom = 64000",
        [],
    )
    .unwrap();
    db.execute("UPDATE notes SET gone_at = 1 WHERE denom = 32000", [])
        .unwrap();
    db.execute(
        "UPDATE notes SET spent_by = ?1, spent_kind = 'send'
         WHERE y IN (SELECT y FROM notes WHERE denom = 4000 LIMIT 1)",
        [&ID[..]],
    )
    .unwrap();
    let slots = [slot(&p, [8; 32], 1_000, 32)];
    assert_eq!(p.wallet.recoverable(&slots, 0, None).unwrap()[&[8; 32]], 68);
    assert_eq!(
        denominations(&p.wallet.claim_notes(&[8; 32], &slots).unwrap()),
        [Msat::sats(64), Msat::sats(4)]
    );
}

type Row = (Vec<u8>, Vec<u8>, i64, Option<String>);

/// The wallet's notes, each point with its note's bytes, its unlink state
/// and its session.
fn rows(p: &Party) -> Vec<Row> {
    let db = rusqlite::Connection::open(p._dir.path().join("w.sqlite")).unwrap();
    let mut stmt = db
        .prepare("SELECT y, note, unlinked, session FROM notes ORDER BY y")
        .unwrap();
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

#[tokio::test]
async fn notes_whose_unlink_answer_was_lost_are_claimed_and_unlink_after_given_back() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    let w = &p.wallet;
    // The hub answered, the answer never came: a session stays.
    net.fail(licash_api::UNLINK, net::Fault::Dropped);
    assert!(matches!(w.unlink().await, Err(Error::Unavailable { .. })));
    let before = rows(&p);
    assert_eq!(before.iter().filter(|r| r.3.is_some()).count(), 1);

    let slots = [slot(&p, ID, 1_000, 32)];
    assert_eq!(w.recoverable(&slots, 0, None).unwrap()[&ID], 100);
    let claimed = w.claim_notes(&ID, &slots).unwrap();
    assert_eq!(
        denominations(&claimed).iter().copied().sum::<Msat>(),
        Msat::sats(100)
    );
    // Claimed with the proofs they hold, the session kept.
    assert_eq!(rows(&p), before);
    assert_eq!(w.unlink().await.unwrap(), 0);
    assert_eq!(rows(&p), before);

    // Given back, the next unlink asks the same again: the hub replays.
    assert_eq!(w.unclaim_notes(&ID).unwrap(), 3);
    assert_eq!(w.unlink().await.unwrap(), 3);
    let after = rows(&p);
    assert!(after.iter().all(|r| r.2 == 1 && r.3.is_none()));
    assert_eq!(available(w), Msat::sats(100));
}

/// A transport that has a recovery take every note once the hub answered
/// the next unlink request, before the wallet read the answer: as one
/// in flight meets a recovery.
struct Racing {
    link: Link,
    db: std::path::PathBuf,
    armed: Arc<std::sync::atomic::AtomicBool>,
}

impl licash_wallet::Transport for Racing {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<licash_wallet::Response, String>> + Send {
        let asked = self.link.request(url, body);
        let (db, armed) = (self.db.clone(), self.armed.clone());
        let unlinking = url.ends_with(licash_api::UNLINK);
        async move {
            let answer = asked.await;
            if unlinking && armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
                rusqlite::Connection::open(db)
                    .unwrap()
                    .execute(
                        "UPDATE notes SET spent_by = ?1, spent_kind = 'recovery'
                         WHERE spent_by IS NULL",
                        [&ID[..]],
                    )
                    .unwrap();
            }
            answer
        }
    }
}

#[tokio::test]
async fn an_unlink_answered_after_a_recovery_took_the_note_leaves_it_as_claimed() {
    let net = network();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("w.sqlite");
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wallet = Wallet::create(
        &db,
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        Racing {
            link: Link(net.clone()),
            db: db.clone(),
            armed: armed.clone(),
        },
    )
    .unwrap();
    wallet.add_hub(&format!("{HUB}/")).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let read = || {
        let db = rusqlite::Connection::open(&db).unwrap();
        let mut stmt = db
            .prepare("SELECT y, note, unlinked, session, spent_by FROM notes ORDER BY y")
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<Vec<u8>>>(4)?,
                ))
            })
            .unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    };
    let before = read();

    // The hub answers the first note's unlink, and the recovery takes
    // the notes before the wallet writes it.
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(wallet.unlink().await.unwrap(), 0);
    let taken = read();
    assert_eq!(taken.len(), 3);
    for (was, now) in before.iter().zip(&taken) {
        assert_eq!((&now.0, &now.1, now.2), (&was.0, &was.1, 0));
        assert_eq!(now.4.as_deref(), Some(&ID[..]));
    }
    // The note asked keeps its session, to ask the same again.
    assert_eq!(taken.iter().filter(|r| r.3.is_some()).count(), 1);
    assert_eq!(wallet.unlink().await.unwrap(), 0);
    assert_eq!(read(), taken);

    // Given back, the hub replays its answer to the same request.
    assert_eq!(wallet.unclaim_notes(&ID).unwrap(), 3);
    assert_eq!(wallet.unlink().await.unwrap(), 3);
    assert!(read().iter().all(|r| r.2 == 1 && r.3.is_none()));
}

#[tokio::test]
async fn a_recovery_claims_once_and_its_notes_come_back_when_given_up() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    let w = &p.wallet;
    let slots = [slot(&p, ID, 1_000, 32), slot(&p, [8; 32], 1_000, 32)];
    w.claim_notes(&ID, &slots).unwrap();
    assert_eq!(available(w), Msat::sats(0));
    assert!(matches!(w.claim_notes(&ID, &slots), Err(Error::Invalid(_))));
    // Another contract's recovery finds none left.
    assert!(w.claim_notes(&[8; 32], &slots).unwrap().is_empty());

    assert_eq!(w.unclaim_notes(&ID).unwrap(), 3);
    assert_eq!(available(w), Msat::sats(100));
    assert!(w.claimed_notes(&ID, &p.keyset).unwrap().is_empty());
}

#[tokio::test]
async fn a_claim_of_a_keyset_the_wallet_never_had_is_refused() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    assert!(matches!(
        p.wallet.claim_notes(
            &ID,
            &[ClaimSlot {
                keyset: [9; 32],
                ..slot(&p, ID, 1_000, 32)
            }]
        ),
        Err(Error::Invalid(_))
    ));
    assert_eq!(available(&p.wallet), Msat::sats(100));
}

#[tokio::test]
async fn claimed_notes_keep_their_keys_and_read_back_from_their_bytes() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    let claimed = (p.wallet)
        .claim_notes(&ID, &[slot(&p, ID, 1_000, 32)])
        .unwrap();
    let keys = p.wallet.hold_keys(&claimed).unwrap();
    assert_eq!(keys.len(), 3);
    for (note, (message, _)) in claimed.iter().zip(&keys) {
        assert_eq!(note.note.message(), message);
    }

    let keyset = net.hub(HUB).keyset(&p.keyset).unwrap().clone();
    for note in &claimed {
        let back = ClaimNote::from_bytes(&keyset, &note.to_bytes()).unwrap();
        assert_eq!(back.to_bytes(), note.to_bytes());
    }
    assert!(ClaimNote::from_bytes(&keyset, &claimed[0].to_bytes()[1..]).is_err());
    // A length that wraps past 38 more on a 32-bit target: refused.
    for len in [u32::MAX, u32::MAX - 37] {
        assert!(ClaimNote::from_bytes(&keyset, &len.to_be_bytes()).is_err());
    }

    // Another wallet's keys do not derive them.
    let other = party(&net, 2, &[]).await;
    assert!(other.wallet.hold_keys(&claimed).is_err());
}

/// The outputs she funds a contract with are hers, worth what she funds,
/// and named in a claim by notes she derives again from their ephemeral
/// key alone: no other wallet's.
#[tokio::test]
async fn funded_outputs_are_derived_again_as_her_notes_and_no_one_elses() {
    let net = network();
    let p = party(&net, 1, &[]).await;
    let other = party(&net, 2, &[]).await;
    let keyset = net.hub(HUB).info().keysets[0].clone();
    let (ephemeral, outputs) = p.wallet.funded_outputs(&keyset, 1_000).unwrap();
    let worth: Msat = outputs.iter().map(|o| o.denomination()).sum();
    assert_eq!(worth, Msat::sats(1_000));
    assert!(outputs
        .windows(2)
        .all(|w| w[0].denomination() >= w[1].denomination()));
    let notes = p.wallet.funded_notes(&ephemeral, &outputs).unwrap();
    for (i, (note, output)) in notes.iter().zip(&outputs).enumerate() {
        assert_eq!(note.index, i as u32);
        assert_eq!(
            &licash::spend::Output::from_derivation(&note.derivation).unwrap(),
            output
        );
    }
    assert!(other.wallet.funded_notes(&ephemeral, &outputs).is_err());
    let mut swapped = outputs.clone();
    swapped.swap(0, 1);
    assert!(p.wallet.funded_notes(&ephemeral, &swapped).is_err());
}

#[tokio::test]
async fn notes_below_a_satoshi_are_never_claimed_alone() {
    let net = network();
    let p = party(&net, 1, &[100]).await;
    for msat in [500, 500, 100] {
        let paid = net.pay_msat(HUB, &p.wallet.address(), Msat::from_msat(msat));
        p.wallet.receive(&paid).unwrap();
    }
    assert_eq!(available(&p.wallet), Msat::from_msat(101_100));
    // A claim is in whole satoshis, of the notes of a satoshi or more:
    // what is below one stays the wallet's.
    let slots = [slot(&p, ID, 1_000, 32)];
    assert_eq!(p.wallet.recoverable(&slots, 0, None).unwrap()[&ID], 100);
    let claimed = p.wallet.claim_notes(&ID, &slots).unwrap();
    assert!(denominations(&claimed).iter().all(|d| d.is_whole_sat()));
    assert_eq!(available(&p.wallet), Msat::from_msat(1_100));
}

/// The notes a payment of hers spent, read for a claim of more than she
/// holds (a test of disputes): those of a whole satoshi and more, its hub
/// done with the payment, never those a claim took; reading them takes
/// nothing.
#[tokio::test]
async fn the_notes_she_spent_are_read_for_an_overclaim_and_left_spent() {
    let net = network();
    // 64 + 32.
    let p = party(&net, 1, &[96]).await;
    let w = &p.wallet;
    assert!(w.spent_notes(&p.keyset, 1_000, 32).unwrap().is_empty());
    let to = party(&net, 2, &[]).await.wallet.address();
    w.send(HUB, &to, Msat::sats(40)).await.unwrap();
    let before = available(w);
    let spent = w.spent_notes(&p.keyset, 1_000, 32).unwrap();
    let total: Msat = denominations(&spent).into_iter().sum();
    assert!(total >= Msat::sats(42), "{total:?}");
    assert!(denominations(&spent)
        .iter()
        .all(|d| [Msat::sats(64), Msat::sats(32)].contains(d)));
    assert!(w.spent_notes(&p.keyset, 0, 32).unwrap().is_empty());
    assert!(w.spent_notes(&p.keyset, 1_000, 0).unwrap().is_empty());
    // Read only: nothing taken, nothing to give back.
    assert_eq!(available(w), before);
    assert!(w.claimed_notes(&ID, &p.keyset).unwrap().is_empty());
    // A claim's own notes are not among them.
    let claimed = w.claim_notes(&ID, &[slot(&p, ID, 1_000, 32)]).unwrap();
    assert!(!claimed.is_empty());
    assert_eq!(
        denominations(&w.spent_notes(&p.keyset, 1_000, 32).unwrap()),
        denominations(&spent)
    );
    assert_eq!(w.unclaim_notes(&ID).unwrap(), claimed.len());
    assert_eq!(available(w), before);
}
