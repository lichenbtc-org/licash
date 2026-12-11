//! Value notes held by a wallet: refreshing the notes its hub knows,
//! reshaping notes into amounts, and refusing an identity held before.

#[allow(dead_code)]
mod net;

use std::sync::Arc;

use licash::spend::ChainProfile;
use licash_api::SpendFee;
use licash_wallet::{ClaimSlot, Error, Msat, State, Wallet};
use net::{Link, Net, HUB};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const ID: [u8; 32] = [9; 32];

struct Party {
    dir: tempfile::TempDir,
    wallet: Wallet<Link>,
    keyset: [u8; 32],
}

/// A wallet that added the hub at [`HUB`], paid `amounts` sat there, each
/// in a note of its own.
async fn party(net: &Arc<Net>, amounts: &[u64]) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    for amount in amounts {
        wallet
            .receive(&net.pay(HUB, &wallet.address(), *amount))
            .unwrap();
    }
    let keyset = *net.hub(HUB).info().keysets[0].id();
    Party {
        dir,
        wallet,
        keyset,
    }
}

fn network() -> Arc<Net> {
    let net = Net::new();
    net.start(HUB, FEE);
    net
}

/// The notes the wallet can spend, the largest first, and whether each is
/// known to its hub.
fn held(wallet: &Wallet<Link>) -> Vec<(Msat, bool)> {
    let notes = wallet.notes().unwrap();
    notes.iter().map(|n| (n.amount, n.known_to_hub)).collect()
}

/// A recovery that took every note and gave them back unfinished: they
/// were named in a close, so their hub knows them.
fn named_in_a_close(p: &Party) {
    let slot = ClaimSlot {
        id: ID,
        keyset: p.keyset,
        cap: 1_000,
        max: 32,
    };
    p.wallet.claim_notes(&ID, &[slot]).unwrap();
    p.wallet.unclaim_notes(&ID).unwrap();
}

#[tokio::test]
async fn notes_named_in_a_close_that_did_not_complete_are_paid_to_the_wallet_in_one_spend() {
    let net = network();
    let p = party(&net, &[64, 32, 4]).await;
    let w = &p.wallet;
    assert_eq!(
        held(w),
        [
            (Msat::sats(64), false),
            (Msat::sats(32), false),
            (Msat::sats(4), false)
        ]
    );
    // Nothing is known to the hub: nothing to refresh, nothing asked.
    assert_eq!(w.refresh().await.unwrap(), 0);
    assert!(w.sends().unwrap().is_empty());

    named_in_a_close(&p);
    assert!(held(w).iter().all(|(_, known)| *known));
    // All three in one spend, to one note of what they come to less its fee.
    assert_eq!(w.refresh().await.unwrap(), 3);
    assert_eq!(held(w), [(Msat::sats(98), false)]);
    let sends = w.sends().unwrap();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].state, State::Done);
    assert_eq!(sends[0].payee, w.address());
    assert_eq!(sends[0].fee, Msat::sats(2));
    // A refreshed note is not known: nothing more to do, and it is spent
    // as any is.
    assert_eq!(w.refresh().await.unwrap(), 0);
    assert_eq!(w.sends().unwrap().len(), 1);
    // No payment was made: resuming reports none.
    assert!(w.resume().await.unwrap().paid.is_empty());
}

#[tokio::test]
async fn a_known_note_worth_no_more_than_the_fee_is_left_as_it_is() {
    let net = network();
    let p = party(&net, &[2]).await;
    named_in_a_close(&p);
    assert_eq!(p.wallet.refresh().await.unwrap(), 0);
    assert_eq!(held(&p.wallet), [(Msat::sats(2), true)]);
}

#[tokio::test]
async fn a_reshape_turns_notes_into_the_amounts_asked_and_one_of_what_is_left() {
    let net = network();
    let p = party(&net, &[100]).await;
    let w = &p.wallet;
    let amounts = [Msat::sats(10), Msat::sats(20), Msat::sats(30)];
    let paid = w.reshape(HUB, &amounts).await.unwrap();
    // 100 less its flat fee of 2: 60 in the notes asked, 38 in one more.
    let notes = held(w);
    assert_eq!(
        notes,
        [
            (Msat::sats(38), false),
            (Msat::sats(30), false),
            (Msat::sats(20), false),
            (Msat::sats(10), false)
        ]
    );
    let sent = w.sends().unwrap();
    assert_eq!(
        (sent[0].id.as_str(), sent[0].fee),
        (paid.id.as_str(), Msat::sats(2))
    );
    assert_eq!(w.operation_notes(&paid.id).unwrap().made.len(), 4);

    // Notes of what it asks exactly leave none of change.
    let exact = w.reshape(HUB, &[Msat::sats(38 - 2)]).await.unwrap();
    assert!(!exact.id.is_empty());
    let amounts: Vec<Msat> = held(w).iter().map(|(a, _)| *a).collect();
    assert_eq!(amounts.iter().copied().sum::<Msat>(), Msat::sats(96));
    assert!(amounts.contains(&Msat::sats(36)));
}

#[tokio::test]
async fn a_reshape_asks_what_the_wallet_holds_and_the_hub_takes() {
    let net = network();
    let p = party(&net, &[100]).await;
    let w = &p.wallet;
    for refused in [vec![], vec![Msat::ZERO], vec![Msat::sats(1); 17]] {
        let refused = w.reshape(HUB, &refused).await;
        assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    }
    // 17 notes with no change: more than a spend may make.
    let more = w.reshape(HUB, &[Msat::sats(1); 16]).await;
    assert!(matches!(more, Err(Error::Invalid(_))), "{more:?}");
    // More than it holds, its fee included.
    let short = w.reshape(HUB, &[Msat::sats(100)]).await;
    assert!(
        matches!(short, Err(Error::Insufficient { .. })),
        "{short:?}"
    );
    assert_eq!(held(w), [(Msat::sats(100), false)]);
    assert!(w.sends().unwrap().is_empty());
    // Sixteen notes, none of change, are as many as a spend makes.
    let sixteen = w.reshape(HUB, &[Msat::from_msat(6_125); 16]).await;
    assert!(sixteen.is_ok(), "{sixteen:?}");
    assert_eq!(held(w).len(), 16);
}

/// A reshape makes no more notes than its hub says it accepts: 16 of a hub
/// that says none, as hubs before its telling, and what it tells of one
/// that does, at most the protocol's 64.
#[tokio::test]
async fn a_reshape_makes_as_many_notes_as_its_hub_tells_it_accepts() {
    let amounts = |n: usize| vec![Msat::sats(1); n];
    let net = network();
    let silent = party(&net, &[100]).await;
    assert_eq!(silent.wallet.hubs().unwrap()[0].1.max_outputs, None);
    let more = silent.wallet.reshape(HUB, &amounts(17)).await;
    assert!(matches!(more, Err(Error::Invalid(_))), "{more:?}");

    let wide = Net::new();
    wide.start(HUB, FEE);
    wide.hub(HUB)
        .read_with(Arc::new(|| licash_hub::Reads::outputs(64)));
    let p = party(&wide, &[100]).await;
    assert_eq!(p.wallet.hubs().unwrap()[0].1.max_outputs, Some(64));
    let w = &p.wallet;
    let over = w.reshape(HUB, &amounts(65)).await;
    assert!(matches!(over, Err(Error::Invalid(_))), "{over:?}");
    assert_eq!(held(w), [(Msat::sats(100), false)]);
    // 17 notes and one of the change, as many as one spend makes of 18.
    let made = w.reshape(HUB, &amounts(17)).await;
    assert!(made.is_ok(), "{made:?}");
    assert_eq!(held(w).len(), 18);
}

/// An output whose identity the wallet held before, spent or not, is not
/// taken: its payer reused it, and its hub records it spent.
#[tokio::test]
async fn an_output_of_an_identity_held_before_is_not_taken() {
    let net = network();
    let alice = party(&net, &[]).await;
    let w = &alice.wallet;
    let payment = net.pay(HUB, &w.address(), 10);
    // Held before, by another payment: its row is a note of the same
    // identity that another payment made.
    let held_before = |spent: bool| {
        let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
        db.execute("UPDATE notes SET proposal = x'aa'", []).unwrap();
        if spent {
            db.execute("UPDATE notes SET spent_by = x'bb', spent_kind = 'send'", [])
                .unwrap();
        }
    };
    assert_eq!(w.receive(&payment).unwrap().amount, Msat::sats(10));
    held_before(true);
    let again = w.receive(&payment);
    assert!(matches!(again, Err(Error::Reused)), "{again:?}");
    assert_eq!(w.receipts().unwrap().len(), 1);
    assert_eq!(held(w), []);

    // Unspent, the same: refused, not taken a second time.
    let other = party(&net, &[]).await;
    let w = &other.wallet;
    let payment = net.pay(HUB, &w.address(), 10);
    assert_eq!(w.receive(&payment).unwrap().amount, Msat::sats(10));
    let db = rusqlite::Connection::open(other.dir.path().join("w.sqlite")).unwrap();
    db.execute("UPDATE notes SET proposal = x'aa'", []).unwrap();
    assert!(matches!(w.receive(&payment), Err(Error::Reused)));
    assert_eq!(held(w), [(Msat::sats(10), false)]);

    // The same payment again is the one received, not a reuse.
    let third = party(&net, &[]).await;
    let w = &third.wallet;
    let payment = net.pay(HUB, &w.address(), 10);
    w.receive(&payment).unwrap();
    assert!(matches!(w.receive(&payment), Err(Error::AlreadyReceived)));
}

/// A lock of the hub's own notes asked in public, as a deposit asks one:
/// its outputs mask no amount, so the wallet reads them at the amounts it
/// asked. Its notes are known to the hub, and `refresh` pays them on.
#[tokio::test]
async fn the_notes_of_a_lock_asked_in_public_are_known_to_the_hub_until_refreshed() {
    use licash::{
        address::Ephemeral,
        claim::Branch,
        spend::{lock_hash, FundedOutput, TimedTerms},
        value::public_prove,
    };
    use licash_api::{Deposit, Hex, Receive};

    let net = network();
    let alice = party(&net, &[]).await;
    let w = &alice.wallet;
    let hub = net.hub(HUB);
    let locks = hub.advertise().unwrap().locks.unwrap();
    let checkpoint = locks.checkpoint().unwrap();
    let depth = locks.min_depth.max(1);
    let expiry = locks.latest_expiry(depth).unwrap();
    let (preimage, keyset) = ([5; 32], hub.info().keysets[0].clone());
    let hash = lock_hash(&preimage);
    let terms = TimedTerms::new(
        checkpoint.profile(),
        checkpoint.commitment(),
        expiry,
        depth,
        hash,
    )
    .unwrap();
    // Two notes asked, 10 and 25 sat, proven under the hub's own context.
    let ephemeral = Ephemeral::random();
    let context = licash_hub::own_lock_context(&hash);
    let outputs: Vec<_> = [10, 25]
        .into_iter()
        .enumerate()
        .map(|(i, sat)| {
            let d = ephemeral
                .derive(&w.address(), Msat::sats(sat), Branch::Pay, i)
                .unwrap();
            let output = FundedOutput::from_opening(&keyset, d.opening()).unwrap();
            (
                output,
                d.masked_amount(),
                public_prove(keyset.value(), &context, i as u32, d.opening()),
            )
        })
        .collect();
    let lock = hub
        .lock_own(keyset.id(), ephemeral.public(), outputs.clone(), terms)
        .unwrap();
    let id = lock.proposal.id();
    // The wallet recorded the deposit that asked it, as it does.
    let body = Deposit {
        receive: Receive::new(keyset.id(), &ephemeral.public(), &outputs, &hash),
        refund: Hex(vec![0; 32]),
        close: None,
    };
    rusqlite::Connection::open(alice.dir.path().join("w.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO deposits (hash, hub, preimage, refund_key, amount, pays, body, lock,
                created_at)
             VALUES (?1, (SELECT id FROM hubs), ?2, x'00', 35, 35, ?3, ?4, 0)",
            rusqlite::params![
                hash,
                preimage,
                serde_json::to_string(&body).unwrap(),
                id.as_bytes()
            ],
        )
        .unwrap();

    let hex = hex::encode(id.as_bytes());
    assert_eq!(
        w.claim(HUB, &hex, &preimage).await.unwrap().amount,
        Msat::sats(35)
    );
    assert_eq!(held(w), [(Msat::sats(25), true), (Msat::sats(10), true)]);
    // Paid to the wallet itself, they are not known: one note, less a fee.
    assert_eq!(w.refresh().await.unwrap(), 2);
    assert_eq!(held(w), [(Msat::sats(33), false)]);
}
