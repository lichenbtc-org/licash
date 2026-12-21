//! Claims on Bitcoin, cooperative closes and the citations of spends,
//! over value notes: notes are retired by their identity `P ‖ Q`.

mod common;

use common::*;
use licash::{
    amount::Msat,
    authorization::Authorization,
    recovery::{evidence_from_bytes, evidence_to_bytes, voids_note, Evidence as Against},
    spend::Proposal,
};
use licash_api::SpendFee;
use licash_hub::{Error, Hub, Policy, Refusal, MAX_OFFERS};

/// A hub, its keys and its owners' fixtures.
fn hub_of(files: &Files, policy: Policy) -> Hub {
    open(files, policy)
}

fn flat(base: u64) -> Policy {
    Policy {
        spend: SpendFee { base: sats(base) },
        ..Policy::default()
    }
}

#[test]
fn a_note_a_claim_on_bitcoin_names_is_retired_for_good() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let (claimed, other) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(4)));
    // A spend offered before the claim is read is not released after it.
    let early = Spend::new(
        &keyset,
        std::slice::from_ref(&claimed),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let grant = early.offer(&hub).unwrap();
    let y = id(&claimed);
    assert_eq!(hub.spent(std::slice::from_ref(&y)).unwrap(), [false]);
    let contract = [1; 32];
    hub.retire_claimed(&contract, &filed([7; 32], &keyset, &[&claimed]).held(), &[])
        .unwrap();
    // Read again, as after a restart: the same.
    hub.retire_claimed(&contract, &filed([7; 32], &keyset, &[&claimed]).held(), &[])
        .unwrap();
    assert_eq!(rows(&files.db, "claimed"), 1);
    assert_eq!(hub.spent(std::slice::from_ref(&y)).unwrap(), [true]);
    let signed = early.sign(Authorization::Granted(Box::new(grant)));
    assert_eq!(
        refused(hub.release(&signed, &early.witness())),
        Refusal::Spent
    );
    let late = Spend::new(
        &keyset,
        std::slice::from_ref(&claimed),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    assert_eq!(refused(late.offer_held(&hub)), Refusal::Spent);
    assert_eq!(refused(early.offer_held(&hub)), Refusal::Spent);
    // A note the claim does not name is spent as ever.
    Spend::new(&keyset, &[other], &[(bob.address(), sats(4))], Msat::ZERO).complete(&hub);
    // Across a restart, still retired.
    drop(hub);
    let hub = hub_of(&files, Policy::default());
    assert_eq!(refused(late.offer_held(&hub)), Refusal::Spent);
    assert_eq!(hub.spent(&[y]).unwrap(), [true]);
}

/// A claim retires the notes its hold keys signed for, and no other.
#[test]
fn a_claim_retires_the_notes_it_names_and_no_others() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keyset = issuer(&files).keyset().clone();
    let keys = issuer(&files);
    let alice = owner(1);
    let (a, b, c) = (
        mint(&keys, &alice, sats(1)),
        mint(&keys, &alice, sats(2)),
        mint(&keys, &alice, sats(3)),
    );
    let held = filed([7; 32], &keyset, &[&a, &b]).held();
    assert_eq!(held.records().len(), 2);
    hub.retire_claimed(&[1; 32], &held, &[]).unwrap();
    assert_eq!(
        hub.spent(&[id(&a), id(&b), id(&c)]).unwrap(),
        [true, true, false]
    );
}

#[test]
fn a_note_claimed_in_one_contract_is_cited_against_its_claim_in_another() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let alice = owner(1);
    let (twice, once) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(4)));
    let first = filed([7; 32], &keyset, &[&twice, &once]);
    hub.retire_claimed(&[1; 32], &first.held(), &[]).unwrap();
    // Not against the claim itself.
    assert!(hub.evidence(first.claim()).unwrap().is_empty());
    // Against another claim of one of its notes: that note's signature of
    // the first claim.
    let second = filed([9; 32], &keyset, &[&twice]);
    let found = hub.evidence(second.claim()).unwrap();
    let [Against::SecondClaim { context, record }] = &found[..] else {
        panic!("not the first claim alone");
    };
    assert_eq!(*context, first.claim().hold_context());
    assert_eq!(record.message, id(&twice));
    assert!(voids_note(&keyset, &id(&twice), &found[0]).unwrap());
}

#[test]
fn a_fold_retires_exactly_the_asked_identities_once_and_for_the_same_claim_only() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let (a, b, c) = (
        mint(&keys, &alice, sats(8)),
        mint(&keys, &alice, sats(4)),
        mint(&keys, &alice, sats(2)),
    );
    let ys = [id(&a), id(&b)];
    let contract = [1; 32];
    let claim = filed([7; 32], &keyset, &[&a, &b]);
    // Asking retires nothing.
    hub.fold_claimable(&contract, &ys).unwrap();
    assert_eq!(hub.spent(&ys).unwrap(), [false, false]);
    hub.claim_for_fold(&contract, &claim).unwrap();
    // Those named and no other.
    assert_eq!(
        hub.spent(&[id(&a), id(&b), id(&c)]).unwrap(),
        [true, true, false]
    );
    assert_eq!(rows(&files.db, "claimed"), 2);
    // The same claim again, as after a fold that never confirmed: the same.
    hub.fold_claimable(&contract, &ys).unwrap();
    hub.claim_for_fold(&contract, &claim).unwrap();
    assert_eq!(rows(&files.db, "claimed"), 2);
    // Not by a spend any longer, nor by another claim of them.
    let late = Spend::new(
        &keyset,
        std::slice::from_ref(&a),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    assert_eq!(refused(late.offer_held(&hub)), Refusal::Spent);
    assert_eq!(
        refused(hub.claim_for_fold(&[2; 32], &filed([9; 32], &keyset, &[&a]))),
        Refusal::Spent
    );
    assert_eq!(refused(hub.fold_claimable(&[2; 32], &ys)), Refusal::Spent);
    // Nor by a different claim in the same contract.
    assert_eq!(
        refused(hub.claim_for_fold(&contract, &filed([9; 32], &keyset, &[&a]))),
        Refusal::Spent
    );
    // The claim on Bitcoin of the same claim is not cited against itself.
    assert!(hub.evidence(claim.claim()).unwrap().is_empty());
    // A note a claim on Bitcoin retired elsewhere is none's to fold.
    hub.retire_claimed(&[3; 32], &filed([8; 32], &keyset, &[&c]).held(), &[])
        .unwrap();
    assert_eq!(
        refused(hub.claim_for_fold(&contract, &filed([7; 32], &keyset, &[&c]))),
        Refusal::Spent
    );
}

#[test]
fn a_fold_refuses_a_claim_of_a_spent_note_and_retires_none_of_it() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let (spent, kept) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(4)));
    Spend::new(
        &keyset,
        std::slice::from_ref(&spent),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    )
    .complete(&hub);
    let ys = [id(&spent), id(&kept)];
    let contract = [1; 32];
    assert_eq!(refused(hub.fold_claimable(&contract, &ys)), Refusal::Spent);
    assert_eq!(
        refused(hub.claim_for_fold(&contract, &filed([7; 32], &keyset, &[&spent, &kept]))),
        Refusal::Spent
    );
    // All or nothing: the note it did not spend is free still.
    assert_eq!(hub.spent(&[id(&kept)]).unwrap(), [false]);
    assert_eq!(rows(&files.db, "claimed"), 0);
    hub.claim_for_fold(&contract, &filed([7; 32], &keyset, &[&kept]))
        .unwrap();
    assert_eq!(hub.spent(&[id(&kept)]).unwrap(), [true]);
}

#[test]
fn a_note_a_claim_gives_up_by_a_lock_alone_is_retired_and_its_lock_cited() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let shown = |files: &Files| {
        (
            rows(&files.db, "shown_locks"),
            rows(&files.db, "shown_inputs"),
        )
    };

    // A claim that holds the input of its lock, as a wallet files it: the
    // note is claimed by its hold key, and no lock is kept for it.
    let (mine, refund) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(8)));
    let honest = shown_lock(&keyset, std::slice::from_ref(&mine));
    let held = filed([7; 32], &keyset, &[&mine, &refund]).held();
    hub.retire_claimed(&[1; 32], &held, &[honest]).unwrap();
    assert_eq!(shown(&files), (0, 0));

    // A lock of two notes neither of which the claim holds.
    let inputs = vec![mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(4))];
    let ys: Vec<_> = inputs.iter().map(id).collect();
    let early = Spend::new(
        &keyset,
        &inputs[1..],
        &[(bob.address(), sats(4))],
        Msat::ZERO,
    );
    let grant = early.offer(&hub).unwrap();
    let lock = shown_lock(&keyset, &inputs);
    let refund = mint(&keys, &alice, sats(8));
    let held = filed([8; 32], &keyset, &[&refund]).held();
    assert_eq!(hub.spent(&ys).unwrap(), [false, false]);
    hub.retire_claimed(&[2; 32], &held, std::slice::from_ref(&lock))
        .unwrap();
    assert_eq!(shown(&files), (1, 2));
    // Read again, as after a restart: the same.
    hub.retire_claimed(&[2; 32], &held, std::slice::from_ref(&lock))
        .unwrap();
    assert_eq!(shown(&files), (1, 2));
    assert_eq!(hub.spent(&ys).unwrap(), [true, true]);

    // No spend takes them, offered before or after, and no fold.
    let signed = early.sign(Authorization::Granted(Box::new(grant)));
    assert_eq!(
        refused(hub.release(&signed, &early.witness())),
        Refusal::Spent
    );
    let late = Spend::new(
        &keyset,
        &inputs[..1],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    assert_eq!(refused(late.offer_held(&hub)), Refusal::Spent);
    assert_eq!(
        refused(hub.fold_claimable(&[3; 32], &ys[..1])),
        Refusal::Spent
    );
    let again = filed([9; 32], &keyset, &[&inputs[0]]);
    assert_eq!(
        refused(hub.claim_for_fold(&[3; 32], &again)),
        Refusal::Spent
    );
    // Retired, and spent by nothing: the lock is not served.
    assert_eq!((rows(&files.db, "spent"), rows(&files.db, "locks")), (0, 0));

    // Against another claim of either: the lock, a spend its owners signed,
    // which whoever checks it finds to void both.
    let found = hub.evidence(again.claim()).unwrap();
    assert!(matches!(&found[..], [Against::Spend { unlock: None, .. }]));
    let back = evidence_from_bytes(
        &keyset,
        licash::recovery::WIDE_FROM,
        &evidence_to_bytes(&found),
    )
    .unwrap();
    for coin in &inputs {
        assert!(voids_note(&keyset, coin.note.message(), &back[0]).unwrap());
    }
    // Not against the claim of a note it does not spend.
    assert!(hub
        .evidence(&claim_in(
            [9; 32],
            &keyset,
            &[&mint(&keys, &alice, sats(2))]
        ))
        .unwrap()
        .is_empty());
    // And shown to the holder of either who asks.
    let at = unix();
    let asked = [ask(&keyset, at, &inputs[1])];
    let told = hub.inquire(keyset.id(), at, &asked).unwrap();
    assert!(matches!(
        &told[0][..],
        [Against::Spend { unlock: None, .. }]
    ));

    // Across a restart, still retired and still cited.
    drop(hub);
    let hub = hub_of(&files, Policy::default());
    assert_eq!(hub.spent(&ys).unwrap(), [true, true]);
    assert_eq!(hub.evidence(again.claim()).unwrap().len(), 1);
    assert_eq!(shown(&files), (1, 2));
}

#[test]
fn a_shown_lock_the_ledger_cannot_read_back_is_left_out_alone() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let alice = owner(1);
    let (twice, given, refund) = (
        mint(&keys, &alice, sats(8)),
        mint(&keys, &alice, sats(4)),
        mint(&keys, &alice, sats(4)),
    );
    hub.retire_claimed(&[1; 32], &filed([7; 32], &keyset, &[&twice]).held(), &[])
        .unwrap();
    let lock = shown_lock(&keyset, std::slice::from_ref(&given));
    let held = filed([8; 32], &keyset, &[&refund]).held();
    hub.retire_claimed(&[2; 32], &held, &[lock]).unwrap();
    let second = filed([9; 32], &keyset, &[&twice, &given]);
    assert!(matches!(
        &hub.evidence(second.claim()).unwrap()[..],
        [Against::Spend { .. }, Against::SecondClaim { .. }]
    ));
    // Its bytes not what was kept, then its row not: the other claim of the
    // other note is cited all the same, and the note stays retired.
    drop(hub);
    for damage in ["evidence = x'00'", "keyset = x'00'"] {
        sql(&files.db)
            .execute(&format!("UPDATE shown_locks SET {damage}"), [])
            .unwrap();
        let hub = hub_of(&files, Policy::default());
        assert!(matches!(
            &hub.evidence(second.claim()).unwrap()[..],
            [Against::SecondClaim { .. }]
        ));
        assert_eq!(hub.spent(&[id(&given)]).unwrap(), [true]);
        drop(hub);
    }
}

#[test]
fn a_claim_the_ledger_cannot_read_back_is_left_out_alone() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let alice = owner(1);
    let (one, other) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(4)));
    hub.retire_claimed(
        &[1; 32],
        &filed([7; 32], &keyset, &[&one, &other]).held(),
        &[],
    )
    .unwrap();
    let second = filed([9; 32], &keyset, &[&one, &other]);
    assert_eq!(hub.evidence(second.claim()).unwrap().len(), 2);
    drop(hub);
    // One row's message no longer a note's: the other's claim is cited all
    // the same, to the dispute and to its holder, and both stay retired.
    sql(&files.db)
        .execute(
            "UPDATE claimed SET message = x'00' WHERE y = ?1",
            [&id(&one).to_bytes()],
        )
        .unwrap();
    let hub = hub_of(&files, Policy::default());
    let found = hub.evidence(second.claim()).unwrap();
    let [Against::SecondClaim { record, .. }] = &found[..] else {
        panic!("not the other claim alone");
    };
    assert_eq!(record.message, id(&other));
    let at = unix();
    let asked = [ask(&keyset, at, &one), ask(&keyset, at, &other)];
    let told = hub.inquire(keyset.id(), at, &asked).unwrap();
    assert!(told[0].is_empty());
    assert!(matches!(&told[1][..], [Against::SecondClaim { .. }]));
    assert_eq!(hub.spent(&[id(&one), id(&other)]).unwrap(), [true, true]);
}

/// What the ledger holds against a claim and cannot read back is told to
/// the dispute ([`licash_hub::Found::unread`]), not only logged.
#[test]
fn what_the_ledger_cannot_read_back_is_told_to_the_dispute() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let (spent, claimed) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(4)));
    Spend::new(
        &keyset,
        std::slice::from_ref(&spent),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    )
    .complete(&hub);
    hub.retire_claimed(&[1; 32], &filed([7; 32], &keyset, &[&claimed]).held(), &[])
        .unwrap();
    let claim = filed([9; 32], &keyset, &[&spent, &claimed]);
    let found = hub.found(claim.claim()).unwrap();
    assert_eq!((found.evidence.len(), found.unread.len()), (2, 0));
    drop(hub);

    sql(&files.db)
        .execute(
            "UPDATE grants SET signed = x'00' WHERE released_at IS NOT NULL",
            [],
        )
        .unwrap();
    sql(&files.db)
        .execute(
            "UPDATE claimed SET message = x'00' WHERE y = ?1",
            [&id(&claimed).to_bytes()],
        )
        .unwrap();
    let hub = hub_of(&files, Policy::default());
    let found = hub.found(claim.claim()).unwrap();
    assert!(found.evidence.is_empty());
    assert_eq!(found.unread.len(), 2, "{:?}", found.unread);
    assert!(
        found.unread[0].contains("does not read back"),
        "{:?}",
        found.unread
    );
    // The view without them, as before.
    assert!(hub.evidence(claim.claim()).unwrap().is_empty());
}

/// The largest spend is released, and what is cited of it fits the
/// publication a statement reads, whatever the spend took and made.
#[test]
fn the_largest_spend_is_released_and_cited_by_its_signatures() {
    use licash::spend::{MAX_INPUTS, MAX_OUTPUTS};
    let files = files();
    let hub = hub_of(&files, Policy::default());
    hub.read_with(std::sync::Arc::new(|| {
        licash_hub::Reads::outputs(MAX_OUTPUTS)
    }));
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let inputs: Vec<_> = (0..MAX_INPUTS)
        .map(|_| mint(&keys, &alice, sats(2)))
        .collect();
    let ys: Vec<_> = inputs.iter().map(id).collect();
    let outputs = vec![(bob.address(), sats(2)); MAX_OUTPUTS];
    let large = Spend::new(&keyset, &inputs, &outputs, Msat::ZERO);
    large.complete(&hub);
    assert_eq!(hub.spent(&ys).unwrap(), vec![true; MAX_INPUTS]);

    let claim = claim_in([7; 32], &keyset, &[&inputs[0]]);
    let found = hub.evidence(&claim).unwrap();
    let [spend @ Against::Spend {
        signed,
        unlock: Some(_),
    }] = &found[..]
    else {
        panic!("not the released spend alone");
    };
    assert_eq!(signed.proposal().inputs().len(), MAX_INPUTS);
    // Cited whole it is within what a publication carries, and by the
    // signatures its statement relies on, a body hashed and one signature.
    let whole = evidence_to_bytes(std::slice::from_ref(spend));
    assert!(
        whole.len() <= licash_hub::MAX_EVIDENCE_BYTES,
        "{}",
        whole.len()
    );
    let cited = licash::recovery::cite(licash::recovery::WIDE_FROM, &claim, spend.clone()).unwrap();
    let bytes = evidence_to_bytes(std::slice::from_ref(&cited));
    assert!(
        bytes.len() < whole.len(),
        "{} of {}",
        bytes.len(),
        whole.len()
    );
    let read = evidence_from_bytes(&keyset, licash::recovery::WIDE_FROM, &bytes).unwrap();
    assert!(voids_note(&keyset, inputs[0].note.message(), &read[0]).unwrap());
    assert!(voids_note(&keyset, inputs[0].note.message(), spend).unwrap());
}

/// An offer not signed by its notes' hold keys never consults whether a
/// note is spent: each outcome of a spent note's equals that of an unspent
/// one's (a refusal of the fee, of an output issued before, a grant, the
/// same grant again, the limit), and so does what it counts toward the
/// limit and the rows it makes.
#[test]
fn an_unheld_offer_of_a_spent_note_is_answered_as_of_an_unspent_one() {
    let files = files();
    let hub = hub_of(&files, flat(1));
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let paying = |to: licash::address::Address| [(to, sats(4)), (to, sats(2)), (to, sats(1))];
    let (spent, unspent) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(8)));
    Spend::new(
        &keyset,
        std::slice::from_ref(&spent),
        &paying(bob.address()),
        sats(1),
    )
    .complete(&hub);
    assert_eq!(hub.spent(&[id(&spent)]).unwrap(), [true]);
    // The same history for the other: a grant of a spend, never released.
    Spend::new(
        &keyset,
        std::slice::from_ref(&unspent),
        &paying(bob.address()),
        sats(1),
    )
    .offer(&hub)
    .unwrap();
    // Another spend released: the outputs an offer of any note may reuse.
    let issued = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &paying(bob.address()),
        sats(1),
    );
    issued.complete(&hub);

    let rows_of = || {
        (
            rows(&files.db, "grants"),
            rows(&files.db, "proposals"),
            rows(&files.db, "issued"),
        )
    };
    // What a payer sees offering `coin` again and again, and the rows made.
    let trace = |coin: &Coin| -> Vec<String> {
        let before = rows_of();
        let mut seen = Vec::new();
        let show = |result: &Result<_, Error>| match result {
            Ok(_) => "grant".to_string(),
            Err(Error::Refused(refusal)) => format!("{refusal:?}"),
            Err(e) => panic!("expected a grant or a refusal, got {e}"),
        };
        let one = std::slice::from_ref(coin);
        // Unpaid, many times: refused each time, and counting nothing.
        for _ in 0..=MAX_OFFERS + 4 {
            let unpaid = Spend::new(&keyset, one, &[(owner(3).address(), sats(8))], Msat::ZERO);
            seen.push(show(&unpaid.offer(&hub)));
        }
        assert_eq!(rows_of(), before);
        // An output issued before: refused, and counting nothing.
        let mut copy = Spend::new(&keyset, one, &paying(owner(4).address()), sats(1));
        copy.outputs = issued.outputs.clone();
        copy.proposal = Proposal::new(
            &keyset,
            vec![coin.note.message().clone()],
            issued.proposal.ephemeral(),
            issued.proposal.outputs().to_vec(),
            sats(1),
            None,
        )
        .unwrap();
        for _ in 0..=MAX_OFFERS + 4 {
            seen.push(show(&copy.offer(&hub)));
        }
        assert_eq!(rows_of(), before);
        // Fresh and paying: a grant, the same again, up to the limit, one
        // grant of it made before.
        let fresh: Vec<_> = (0..MAX_OFFERS - 1)
            .map(|k| Spend::new(&keyset, one, &paying(owner(10 + k).address()), sats(1)))
            .collect();
        let mut grants = Vec::new();
        for spend in &fresh {
            let grant = spend.offer(&hub);
            seen.push(show(&grant));
            grants.push(grant.unwrap());
        }
        for (spend, grant) in fresh.iter().zip(&grants) {
            assert!(&spend.offer(&hub).unwrap() == grant);
        }
        let over = Spend::new(&keyset, one, &paying(owner(100).address()), sats(1));
        seen.push(show(&over.offer(&hub)));
        seen.push(show(&copy.offer(&hub)));
        let after = rows_of();
        seen.push(format!(
            "rows +{} +{} +{}",
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2
        ));
        seen
    };
    let (of_spent, of_unspent) = (trace(&spent), trace(&unspent));
    assert_eq!(of_spent, of_unspent);
    assert!(of_unspent[0].starts_with("Fee"));
    assert!(of_unspent.contains(&"Reissued".to_string()));
    assert!(of_unspent.contains(&"Offered".to_string()));
}

/// The grants an offer not signed by its notes' hold keys counts stay
/// counted when a spend of the note is released: the offer answered
/// `Offered` once the limit is reached is answered so whether the note is
/// spent or not.
#[test]
fn an_unheld_offer_at_the_limit_is_answered_alike_once_a_spend_is_released() {
    let files = files();
    let hub = hub_of(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let alice = owner(1);
    let (spent, unspent) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(8)));
    let to = |coin: &Coin, k: u8| {
        Spend::new(
            &keyset,
            std::slice::from_ref(coin),
            &[(owner(k).address(), sats(8))],
            Msat::ZERO,
        )
    };
    for k in 0..MAX_OFFERS {
        to(&spent, 10 + k).offer(&hub).unwrap();
        to(&unspent, 40 + k).offer(&hub).unwrap();
    }
    assert_eq!(refused(to(&spent, 100).offer(&hub)), Refusal::Offered);
    assert_eq!(refused(to(&unspent, 101).offer(&hub)), Refusal::Offered);

    let release = to(&spent, 200);
    let grant = release.offer_held(&hub).unwrap();
    let signed = release.sign(Authorization::Granted(Box::new(grant)));
    hub.release(&signed, &release.witness()).unwrap();
    assert_eq!(hub.spent(&[id(&spent)]).unwrap(), [true]);

    assert_eq!(refused(to(&spent, 102).offer(&hub)), Refusal::Offered);
    assert_eq!(refused(to(&unspent, 103).offer(&hub)), Refusal::Offered);
}
