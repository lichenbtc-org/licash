//! The hub's spends, grants, claims and ledger, over value notes.

mod common;

use common::*;
use licash::{
    address::{Address, Ephemeral},
    amount::Msat,
    authorization::Authorization,
    claim::Branch,
    note::IssuerKeys,
    spend::{Output, Proposal, SpendWitness, TimedLock, TimedTerms},
    value,
};
use licash_api::SpendFee;
use licash_hub::{Error, Hub, Ledger, Notice, Policy, Refusal, Stats, MAX_OFFERS, UNRELEASED_FOR};

fn flat(base: u64) -> Policy {
    Policy {
        spend: SpendFee {
            base: Msat::sats(base),
        },
        ..Policy::default()
    }
}

#[test]
fn init_never_replaces_a_seed_or_ledger_and_open_needs_both_matching() {
    let a = files();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&a.seed).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let seed = std::fs::read(&a.seed).unwrap();
    let dir = a.db.parent().unwrap();
    let (other_seed, other_db) = (dir.join("other-seed"), dir.join("other.sqlite"));
    setup_error(Hub::init(&a.seed, &a.db));
    setup_error(Hub::init(&other_seed, &a.db));
    assert!(!other_seed.exists());
    // A fresh ledger for an existing seed would take its spent notes again.
    setup_error(Hub::init(&a.seed, &other_db));
    assert!(!other_db.exists());
    assert_eq!(std::fs::read(&a.seed).unwrap(), seed);

    setup_error(Hub::open(&other_seed, &a.db, Policy::default()));
    setup_error(Hub::open(&a.seed, &other_db, Policy::default()));
    assert!(!other_db.exists());
    let b = files();
    let why = setup_error(Hub::open(&b.seed, &a.db, Policy::default()));
    assert!(why.contains("does not match"), "{why}");

    let hub = open(&a, Policy::default());
    let why = setup_error(Hub::open(&a.seed, &a.db, Policy::default()));
    assert!(why.contains("another hub"), "{why}");
    drop(hub);
}

/// A ledger of before value notes is refused, untouched, and told which
/// build must finish it. Nothing is migrated.
#[test]
fn a_ledger_of_a_hub_before_value_notes_is_refused_untouched() {
    let a = files();
    drop(open(&a, Policy::default()));
    for version in [5, 4, 1] {
        sql(&a.db)
            .execute(
                "UPDATE schema_versions SET version = ?1 WHERE component = 'ledger'",
                [version],
            )
            .unwrap();
        let before = std::fs::read(&a.db).unwrap();
        let why = setup_error(Hub::open(&a.seed, &a.db, Policy::default()));
        assert!(
            why.contains(&format!("schema {version}"))
                && why.contains("before value notes")
                && why.contains("must finish it")
                && why.contains("init"),
            "{why}"
        );
        let why = setup_error(Ledger::open(&a.db).map(|_| ()));
        assert!(why.contains(&format!("schema {version}")), "{why}");
        assert_eq!(std::fs::read(&a.db).unwrap(), before, "schema {version}");
    }
    // One of a later build is no better read.
    sql(&a.db)
        .execute(
            "UPDATE schema_versions SET version = 9 WHERE component = 'ledger'",
            [],
        )
        .unwrap();
    let why = setup_error(Hub::open(&a.seed, &a.db, Policy::default()));
    assert!(why.contains("schema 9"), "{why}");
}

/// The keyset the hub issues under is its first by index, whatever the
/// order of their ids, which is the order it lists them in.
#[test]
fn a_hub_issues_under_its_keyset_of_the_lowest_index() {
    let files = files();
    let first = issuer(&files);
    assert_eq!(open(&files, Policy::default()).issuing().id(), first.id());
    let mut seed = [0; 32];
    let text = std::fs::read_to_string(&files.seed).unwrap();
    hex::decode_to_slice(text.trim(), &mut seed).unwrap();
    // Any index will do, so look until one has an id below the first's.
    let (index, later) = (1..)
        .map(|index| (index, IssuerKeys::from_seed(&seed, index)))
        .find(|(_, keys)| keys.id() < first.id())
        .unwrap();
    sql(&files.db)
        .execute(
            "INSERT INTO keysets (id, idx, created_at) VALUES (?1, ?2, 0)",
            rusqlite::params![later.id(), index],
        )
        .unwrap();
    let hub = open(&files, Policy::default());
    let listed: Vec<_> = hub.info().keysets.iter().map(|k| *k.id()).collect();
    assert_eq!(listed, [*later.id(), *first.id()]);
    assert_eq!(hub.issuing().id(), first.id());
}

#[test]
fn a_hub_names_one_nostr_key_of_its_seed_across_restarts() {
    use bitcoin::secp256k1::{Keypair, Secp256k1};
    let (a, b) = (files(), files());
    let hub = open(&a, Policy::default());
    let secret = hub.nostr_secret().unwrap();
    let named = hub.advertise().unwrap().nostr.unwrap();
    let pair = Keypair::from_seckey_slice(&Secp256k1::new(), &secret).unwrap();
    assert_eq!(named, hex::encode(pair.x_only_public_key().0.serialize()));
    let seed = std::fs::read_to_string(&a.seed).unwrap();
    assert_ne!(hex::encode(secret), seed.trim());
    drop(hub);
    let again = open(&a, Policy::default());
    assert_eq!(again.nostr_secret().unwrap(), secret);
    assert_eq!(again.advertise().unwrap().nostr.unwrap(), named);
    assert_ne!(open(&b, Policy::default()).nostr_secret().unwrap(), secret);
}

#[test]
fn a_hub_claims_each_deposit_with_a_key_of_its_own_seed() {
    let (a, b) = (files(), files());
    let hub = open(&a, Policy::default());
    let (one, two) = (
        hub.deposit_secret(&[1; 32]).unwrap(),
        hub.deposit_secret(&[2; 32]).unwrap(),
    );
    assert_ne!(one, two);
    assert_ne!(one, hub.nostr_secret().unwrap());
    drop(hub);
    assert_eq!(
        open(&a, Policy::default())
            .deposit_secret(&[1; 32])
            .unwrap(),
        one
    );
    assert_ne!(
        open(&b, Policy::default())
            .deposit_secret(&[1; 32])
            .unwrap(),
        one
    );
}

#[test]
fn a_spend_is_offered_once_released_once_and_counts_its_flat_fee() {
    let files = files();
    let hub = open(&files, flat(1));
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let info = hub.info();
    assert_eq!(info.keysets, vec![keyset.clone()]);
    assert_eq!(info.policy, flat(1));
    assert_eq!(hub.keyset(keyset.id()), Some(&keyset));
    let (alice, bob) = (owner(1), owner(2));
    let coin = mint(&keys, &alice, sats(9));
    let spend = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(8))],
        sats(1),
    );
    // The same proposal, the same offer.
    let grant = spend.offer(&hub).unwrap();
    assert_eq!(spend.offer(&hub).unwrap(), grant);
    assert_eq!(hub.spent(&[coin.note.message().clone()]).unwrap(), [false]);
    let signed = spend.sign(Authorization::Granted(Box::new(grant)));
    let unlock = hub.release(&signed, &spend.witness()).unwrap();
    assert_eq!(hub.spent(&[coin.note.message().clone()]).unwrap(), [true]);
    // Released again, the same unlock, and nothing counted twice.
    assert_eq!(hub.release(&signed, &spend.witness()).unwrap(), unlock);
    let note = signed
        .open_granted_output(&keyset, 0, &spend.outputs[0], &unlock)
        .unwrap();
    note.verify(&keyset).unwrap();
    assert_eq!(note.amount(), sats(8));
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!(
        stats,
        Stats {
            offers: 1,
            released: 1,
            spent: 1,
            issued: 1,
            income: sats(1),
            events: 2,
            ..Stats::default()
        }
    );
    assert_eq!(
        notices(&hub)[1],
        Notice::Released {
            proposal: hex::encode(spend.proposal.id().as_bytes()),
            fee: sats(1)
        }
    );
    assert_eq!(hub.fee_paid(&spend.proposal).unwrap(), sats(1));
    assert_eq!(hub.paid_beyond_fee(&spend.proposal).unwrap(), Msat::ZERO);
}

#[test]
fn a_fee_below_what_the_hub_owes_is_refused_and_one_above_is_counted() {
    let files = files();
    let policy = Policy {
        spend: SpendFee { base: sats(2) },
        output_msat: Msat::from_msat(500),
        ..Policy::default()
    };
    let hub = open(&files, policy);
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let to = |outputs: &[Msat], fee: Msat| {
        let total = outputs.iter().fold(fee, |t, o| t + *o);
        let outs: Vec<_> = outputs.iter().map(|a| (bob.address(), *a)).collect();
        Spend::new(&keyset, &[mint(&keys, &alice, total)], &outs, fee)
    };
    // Two outputs owe 2 sat and 2 × 500 msat.
    let due = Msat::from_msat(3_000);
    let short = to(&[sats(4), sats(4)], due - Msat::from_msat(1));
    assert_eq!(
        refused(short.offer(&hub)),
        Refusal::Fee {
            due,
            paid: due - Msat::from_msat(1)
        }
    );
    // Nothing flat is owed on no fee at all, either.
    assert!(matches!(
        refused(to(&[sats(8)], Msat::ZERO).offer(&hub)),
        Refusal::Fee { .. }
    ));
    // Exactly what is due is served, and more than it is counted whole.
    let exact = to(&[sats(4), sats(4)], due);
    exact.complete(&hub);
    assert_eq!(hub.paid_beyond_fee(&exact.proposal).unwrap(), Msat::ZERO);
    let more = to(&[sats(8)], sats(5));
    more.complete(&hub);
    assert_eq!(
        hub.paid_beyond_fee(&more.proposal).unwrap(),
        sats(5) - Msat::from_msat(2_500)
    );
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!(stats.income, due + sats(5));
}

/// A spend of notes worth `value` to `outputs`, the rest its fee.
fn dust_spend(files: &Files, hub: &Hub, outputs: &[(Address, Msat)], value: Msat) -> Spend {
    let keys = issuer(files);
    let alice = owner(1);
    let coin = mint(&keys, &alice, value);
    let paid = outputs.iter().fold(Msat::ZERO, |t, (_, a)| t + *a);
    let spend = Spend::new(keys.keyset(), &[coin], outputs, value - paid);
    assert!(spend.proposal.fee() < hub.info().policy.fees().spending().due(outputs.len()));
    spend
}

#[test]
fn a_dust_donation_below_the_fee_is_taken_and_counted_as_income() {
    let files = files();
    let hub = open(&files, flat(1));
    let to_hub = hub.info().address;
    let dust = Msat::from_msat(700);
    let spend = dust_spend(&files, &hub, &[(to_hub, Msat::ZERO)], dust);
    assert_eq!(spend.proposal.fee(), dust);
    spend.offer_held(&hub).unwrap();
    spend.complete(&hub);
    assert_eq!(
        hub.spent(&[spend.inputs[0].note.message().clone()])
            .unwrap(),
        [true]
    );
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!(stats.income, dust);
    assert_eq!(hub.fee_paid(&spend.proposal).unwrap(), dust);
    assert_eq!(hub.paid_beyond_fee(&spend.proposal).unwrap(), Msat::ZERO);
}

#[test]
fn a_spend_below_the_fee_is_no_dust_donation_unless_it_pays_the_hub_nothing_once() {
    let files = files();
    let hub = open(&files, flat(1));
    let (to_hub, bob) = (hub.info().address, owner(2).address());
    let dust = Msat::from_msat(700);
    let due = hub.info().policy.fees().spending().due(1);
    let fee_short = |paid| Refusal::Fee { due, paid };

    let elsewhere = dust_spend(&files, &hub, &[(bob, Msat::ZERO)], dust);
    assert_eq!(refused(elsewhere.offer(&hub)), fee_short(dust));
    assert_eq!(refused(elsewhere.offer_held(&hub)), fee_short(dust));

    let some = dust_spend(&files, &hub, &[(to_hub, Msat::from_msat(1))], dust);
    assert_eq!(
        refused(some.offer(&hub)),
        fee_short(dust - Msat::from_msat(1))
    );

    let two_due = hub.info().policy.fees().spending().due(2);
    let two = dust_spend(
        &files,
        &hub,
        &[(to_hub, Msat::ZERO), (to_hub, Msat::ZERO)],
        dust,
    );
    assert_eq!(
        refused(two.offer(&hub)),
        Refusal::Fee {
            due: two_due,
            paid: dust
        }
    );

    let keys = issuer(&files);
    let free = Spend::new(
        keys.keyset(),
        &[mint(&keys, &owner(1), Msat::ZERO)],
        &[(to_hub, Msat::ZERO)],
        Msat::ZERO,
    );
    assert_eq!(refused(free.offer(&hub)), fee_short(Msat::ZERO));
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!(stats.offers, 0);
}

/// A note of 0 msat is issued and spent as any other, its range and the
/// balance proven with nothing in it, so that a payer may pad a spend's
/// outputs and inputs with notes the hub cannot tell from the rest. Each
/// costs its output fee.
#[test]
fn a_note_of_nothing_is_issued_and_spent_as_any_other() {
    let files = files();
    let policy = Policy {
        spend: SpendFee { base: sats(1) },
        output_msat: Msat::from_msat(500),
        ..Policy::default()
    };
    let hub = open(&files, policy);
    let due = |n: usize| policy.fees().spending().due(n);
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob, carol) = (owner(1), owner(2), owner(3));

    let some = sats(10) - due(2);
    let paying = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(10))],
        &[(bob.address(), some), (bob.address(), Msat::ZERO)],
        due(2),
    );
    let notes = paying.complete(&hub);
    assert_eq!(notes[1].amount(), Msat::ZERO);
    notes[1].verify(&keyset).unwrap();
    let held = [paying.coin(&notes, 0, &bob), paying.coin(&notes, 1, &bob)];

    let spending = Spend::new(&keyset, &held, &[(carol.address(), some - due(1))], due(1));
    let paid = spending.complete(&hub);
    assert_eq!(paid[0].amount(), some - due(1));
    let spent: Vec<_> = held.iter().map(|c| c.note.message().clone()).collect();
    assert_eq!(hub.spent(&spent).unwrap(), [true, true]);
    // Spent, it is spent: it pads no other spend.
    let again = Spend::new(
        &keyset,
        &[held[1].clone(), mint(&keys, &bob, sats(2))],
        &[(carol.address(), sats(2) - due(1))],
        due(1),
    );
    assert_eq!(refused(again.offer_held(&hub)), Refusal::Spent);
    let granted = again.offer(&hub).unwrap();
    let signed = again.sign(Authorization::Granted(Box::new(granted)));
    assert_eq!(
        refused(hub.release(&signed, &again.witness())),
        Refusal::Spent
    );
}

#[test]
fn a_hub_advertises_that_it_takes_dust_donations() {
    let files = files();
    let hub = open(&files, flat(1));
    assert!(hub
        .advertise()
        .unwrap()
        .features
        .contains(&licash_api::FEATURE_DUST_DONATIONS.to_owned()));
}

/// A spend of `n` outputs of 1 sat paid with the fee `fee`.
fn of_outputs(files: &Files, n: usize, fee: Msat) -> Spend {
    let keys = issuer(files);
    let (alice, bob) = (owner(1), owner(2));
    let coin = mint(&keys, &alice, sats(n as u64) + fee);
    let outs = vec![(bob.address(), sats(1)); n];
    Spend::new(keys.keyset(), &[coin], &outs, fee)
}

/// A hub takes no more than 16 outputs of a branch until the contracts it
/// opened allow it: a graph before `WIDE_FROM` reads no spend of more.
#[test]
fn a_branch_of_more_than_16_outputs_is_refused_until_the_contracts_allow_it() {
    let files = files();
    let hub = open(&files, flat(1));
    assert_eq!(hub.max_outputs(), 16);
    assert_eq!(hub.advertise().unwrap().max_outputs, None);

    let sixteen = of_outputs(&files, 16, sats(1));
    sixteen.offer(&hub).unwrap();
    let seventeen = of_outputs(&files, 17, sats(1));
    assert_eq!(
        refused(seventeen.offer(&hub)),
        Refusal::Outputs { most: 16 }
    );
    assert_eq!(
        refused(seventeen.offer_held(&hub)),
        Refusal::Outputs { most: 16 }
    );

    // The contracts say no more than 16, or something below, or more than
    // the protocol: read as 16 at least, 64 at most.
    for told in [16, 1, 0] {
        hub.read_with(std::sync::Arc::new(move || {
            licash_hub::Reads::outputs(told)
        }));
        assert_eq!(hub.max_outputs(), 16);
    }
    assert_eq!(
        refused(seventeen.offer(&hub)),
        Refusal::Outputs { most: 16 }
    );
}

#[test]
fn a_branch_of_up_to_64_outputs_is_served_once_the_contracts_allow_it() {
    let files = files();
    let hub = open(&files, flat(1));
    hub.read_with(std::sync::Arc::new(|| licash_hub::Reads::outputs(1_000)));
    assert_eq!(hub.max_outputs(), 64);
    assert_eq!(hub.advertise().unwrap().max_outputs, Some(64));

    let most = of_outputs(&files, 64, sats(1));
    most.complete(&hub);
    let seventeen = of_outputs(&files, 17, sats(1));
    seventeen.complete(&hub);
}

/// The count of outputs and the fee, which need no witness, are refused
/// before the witness is verified: a witness of another spend, which would
/// be refused as invalid, is not read.
#[test]
fn the_fee_and_the_outputs_are_refused_before_the_witness_is_verified() {
    let files = files();
    let policy = Policy {
        spend: SpendFee { base: sats(2) },
        output_msat: Msat::from_msat(500),
        ..Policy::default()
    };
    let hub = open(&files, policy);
    let due = |n: usize| policy.fees().spending().due(n);
    let spend = of_outputs(&files, 2, due(2) - Msat::from_msat(1));
    let broken = of_outputs(&files, 2, due(2)).witness();
    assert_eq!(
        refused(hub.offer(&spend.proposal, &broken)),
        Refusal::Fee {
            due: due(2),
            paid: due(2) - Msat::from_msat(1)
        }
    );
    let holds = vec![licash::crypto::Signature([0; 64]); 1];
    assert!(matches!(
        hub.offer_held(&spend.proposal, &broken, Some(&holds)),
        Err(Error::Refused(Refusal::Fee { .. }))
    ));
    // At the fee it owes, the broken witness is what is refused.
    let paying = of_outputs(&files, 2, due(2));
    let invalid = hub.offer(&paying.proposal, &broken);
    assert!(matches!(invalid, Err(Error::Invalid(_))), "{invalid:?}");

    let wide = of_outputs(&files, 17, Msat::ZERO);
    assert_eq!(
        refused(hub.offer(&wide.proposal, &broken)),
        Refusal::Outputs { most: 16 }
    );
}

/// A witness that does not show the spend as it is made is refused before
/// anything is granted, recorded or retired: outputs beyond the inputs and
/// the fee, a fee other than the proposal's, a witness of another spend.
#[test]
fn a_spend_whose_outputs_exceed_its_inputs_and_fee_is_refused() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let coin = mint(&keys, &alice, sats(8));
    // Outputs of 9 sat out of 8: the payer proves what she can.
    let spend = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(9))],
        Msat::ZERO,
    );
    let vks = keyset.value();
    let ctx = *spend.proposal.id().as_bytes();
    let (shown, rho) = value::show(vks, &ctx, 0, &coin.note.to_value().unwrap()).unwrap();
    let opening = spend.outputs[0].opening().clone();
    let forged = SpendWitness {
        range: vec![value::range_prove(vks, &ctx, 0, &opening).unwrap()],
        balance: vec![value::balance_prove(
            vks,
            &ctx,
            0,
            &[shown.d],
            &[rho],
            std::slice::from_ref(&opening),
            0,
        )
        .unwrap()],
        shown: vec![shown],
    };
    let invalid = |e: Error| matches!(e, Error::Invalid(_));
    assert!(invalid(hub.offer(&spend.proposal, &forged).unwrap_err()));
    // Nor is it released, though offered: the witness is checked again.
    let honest_offer = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let grant = honest_offer.offer(&hub).unwrap();
    let signed = honest_offer.sign(Authorization::Granted(Box::new(grant)));
    assert!(invalid(hub.release(&signed, &forged).unwrap_err()));

    // An honest witness of a smaller spend is not this one's.
    let honest = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    assert!(invalid(
        hub.offer(&spend.proposal, &honest.witness()).unwrap_err()
    ));
    // Nor is a witness of the same outputs under another fee.
    let fee = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(7))],
        sats(1),
    );
    let lower = Proposal::new(
        &keyset,
        fee.proposal.inputs().to_vec(),
        fee.proposal.ephemeral(),
        fee.proposal.outputs().to_vec(),
        Msat::ZERO,
        None,
    )
    .unwrap();
    assert!(invalid(hub.offer(&lower, &fee.witness()).unwrap_err()));
    // Nothing was recorded, and the note is not spent.
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.offers, stats.released, stats.spent), (1, 0, 0));
    assert_eq!(hub.spent(&[coin.note.message().clone()]).unwrap(), [false]);
    // The honest spend of it is served.
    honest.complete(&hub);
}

/// An identity is spent once: the second spend of it, whatever it pays, is
/// refused when it is held, and at its release when it is not.
#[test]
fn an_identity_spent_twice_is_refused_and_alerted_once() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob, carol) = (owner(1), owner(2), owner(3));
    let coin = mint(&keys, &alice, sats(8));
    let first = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let second = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(carol.address(), sats(8))],
        Msat::ZERO,
    );
    let granted = second.offer(&hub).unwrap();
    first.complete(&hub);
    // Held by its owner, it is refused at the offer.
    assert_eq!(refused(second.offer_held(&hub)), Refusal::Spent);
    // Unheld, it is answered as if the note were not spent; its release is
    // what is refused.
    let signed = second.sign(Authorization::Granted(Box::new(granted)));
    let spent = |hub: &Hub| refused(hub.release(&signed, &second.witness()));
    assert_eq!(spent(&hub), Refusal::Spent);
    assert_eq!(spent(&hub), Refusal::Spent);
    let doubles: Vec<_> = notices(&hub)
        .into_iter()
        .filter(|n| matches!(n, Notice::DoubleSpend { .. }))
        .collect();
    assert_eq!(
        doubles,
        [Notice::DoubleSpend {
            proposal: hex::encode(second.proposal.id().as_bytes()),
            spent_by: hex::encode(first.proposal.id().as_bytes()),
        }]
    );
    assert_eq!(hub.spent(&[coin.note.message().clone()]).unwrap(), [true]);
}

#[test]
fn racing_releases_retire_an_input_once() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob, carol) = (owner(1), owner(2), owner(3));
    let coin = mint(&keys, &alice, sats(8));
    let one = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let two = Spend::new(&keyset, &[coin], &[(carol.address(), sats(8))], Msat::ZERO);
    let release = |spend: &Spend| {
        let grant = spend.offer(&hub).unwrap();
        (
            spend.sign(Authorization::Granted(Box::new(grant))),
            spend.witness(),
        )
    };
    let (a, b) = (release(&one), release(&two));
    let results = std::thread::scope(|s| {
        let x = s.spawn(|| hub.release(&a.0, &a.1));
        let y = s.spawn(|| hub.release(&b.0, &b.1));
        [x.join().unwrap(), y.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.released, stats.spent), (1, 1));
}

#[test]
fn outputs_are_issued_once() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let first = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    first.complete(&hub);
    // Another spend of another note to the same output: made again, as by
    // an ephemeral key used twice.
    let again = {
        let coin = mint(&keys, &alice, sats(8));
        let proposal = Proposal::new(
            &keyset,
            vec![coin.note.message().clone()],
            first.proposal.ephemeral(),
            first.proposal.outputs().to_vec(),
            Msat::ZERO,
            None,
        )
        .unwrap();
        Spend {
            inputs: vec![coin],
            proposal,
            outputs: first.outputs.clone(),
            keyset: keyset.clone(),
        }
    };
    assert_eq!(refused(again.offer(&hub)), Refusal::Reissued);
}

#[test]
fn only_the_hubs_own_offers_release_and_only_untimed_spends_are_served() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let spend = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    // Never offered: no release.
    let grant = spend.offer(&hub).unwrap();
    let other = open(&common::files(), Policy::default());
    let signed = spend.sign(Authorization::Granted(Box::new(grant.clone())));
    assert_eq!(
        refused(other.release(&signed, &spend.witness())),
        Refusal::UnknownKeyset
    );
    let again = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let signed = again.sign(Authorization::Plain);
    assert_eq!(
        refused(hub.release(&signed, &again.witness())),
        Refusal::UnknownOffer
    );
    // A timed spend is a lock's.
    let coin = mint(&keys, &alice, sats(8));
    let e = Ephemeral::random();
    let (pay, back) = (
        e.derive(&bob.address(), sats(8), Branch::Pay, 0).unwrap(),
        e.derive(&alice.address(), sats(8), Branch::Refund, 0)
            .unwrap(),
    );
    let terms = TimedTerms::new(
        licash::spend::ChainProfile::Core30DefaultRegtest,
        [3; 32],
        100,
        3,
        licash::spend::lock_hash(&[4; 32]),
    )
    .unwrap();
    let lock = TimedLock::new(
        terms,
        vec![Output::from_derivation(&keyset, &back).unwrap()],
        Msat::ZERO,
    )
    .unwrap();
    let proposal = Proposal::new(
        &keyset,
        vec![coin.note.message().clone()],
        e.public(),
        vec![Output::from_derivation(&keyset, &pay).unwrap()],
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    let witness = SpendWitness::prove(
        &keyset,
        &proposal,
        &[coin.note.to_value().unwrap()],
        &[pay.opening().clone(), back.opening().clone()],
    )
    .unwrap();
    assert_eq!(refused(hub.offer(&proposal, &witness)), Refusal::Timed);
}

/// A payer knows the notes she paid, and may offer her payee's in spends
/// of her own until the hub refuses them: an offer signed by each note's
/// hold key, which only its owner has, counts apart, so the owner still
/// offers hers.
#[test]
fn a_note_is_offered_in_a_bounded_number_of_spends_until_the_hub_restarts() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let alice = owner(1);
    let coin = mint(&keys, &alice, sats(8));
    let to = |k: u8| {
        Spend::new(
            &keyset,
            std::slice::from_ref(&coin),
            &[(owner(10 + k).address(), sats(8))],
            Msat::ZERO,
        )
    };
    let first = to(1);
    let grant = first.offer(&hub).unwrap();
    for k in 2..=MAX_OFFERS {
        to(k).offer(&hub).unwrap();
    }
    let over = to(MAX_OFFERS + 1);
    assert_eq!(refused(over.offer(&hub)), Refusal::Offered);
    // Offered before: the same grant all the same.
    assert_eq!(first.offer(&hub).unwrap(), grant);
    // Her own offers count apart, to the most as well.
    for k in 0..MAX_OFFERS {
        to(40 + k).offer_held(&hub).unwrap();
    }
    assert_eq!(refused(to(60).offer_held(&hub)), Refusal::Offered);
    // A restart forgets.
    drop(hub);
    let hub = open(&files, Policy::default());
    over.offer(&hub).unwrap();
}

#[test]
fn grants_left_unreleased_a_day_are_deleted_and_offered_again() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let pay = || {
        let coin = mint(&keys, &alice, sats(8));
        Spend::new(&keyset, &[coin], &[(bob.address(), sats(8))], Msat::ZERO)
    };
    let (left, released) = (pay(), pay());
    let grant = left.offer(&hub).unwrap();
    released.complete(&hub);
    let count = |table: &str| -> i64 {
        sql(&files.db)
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    let (grants, proposals) = (count("grants"), count("proposals"));
    sql(&files.db)
        .execute(
            "UPDATE proposals SET created_at = created_at - ?1",
            [UNRELEASED_FOR + 1],
        )
        .unwrap();
    let signed = left.sign(Authorization::Granted(Box::new(grant.clone())));
    drop(hub);
    // Not before an offer comes, once this process deleted none yet.
    let hub = open(&files, Policy::default());
    assert_eq!((count("grants"), count("proposals")), (grants, proposals));
    pay().offer(&hub).unwrap();
    assert_eq!(
        (count("grants"), count("proposals")),
        (grants, proposals),
        "one deleted, one made"
    );
    assert_eq!(
        refused(hub.release(&signed, &left.witness())),
        Refusal::UnknownOffer
    );
    // Offered again: a grant anew, released.
    let again = left.offer(&hub).unwrap();
    assert_ne!(again, grant);
    let signed = left.sign(Authorization::Granted(Box::new(again)));
    hub.release(&signed, &left.witness()).unwrap();
}

#[test]
fn an_offer_or_a_release_asked_again_commits_nothing() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let pay = || {
        let coin = mint(&keys, &alice, sats(8));
        Spend::new(&keyset, &[coin], &[(bob.address(), sats(8))], Msat::ZERO)
    };
    let (plain, held, done) = (pay(), pay(), pay());
    let (plain_grant, held_grant) = (plain.offer(&hub).unwrap(), held.offer_held(&hub).unwrap());
    let done_grant = done.offer(&hub).unwrap();
    let signed = done.sign(Authorization::Granted(Box::new(done_grant.clone())));
    let unlock = hub.release(&signed, &done.witness()).unwrap();

    let before = commits(&files.db);
    assert_eq!(plain.offer(&hub).unwrap(), plain_grant);
    assert_eq!(held.offer_held(&hub).unwrap(), held_grant);
    assert_eq!(held.offer(&hub).unwrap(), held_grant);
    assert_eq!(done.offer(&hub).unwrap(), done_grant);
    assert_eq!(hub.release(&signed, &done.witness()).unwrap(), unlock);
    assert_eq!(commits(&files.db), before);
}

#[test]
fn a_grant_due_to_be_deleted_is_not_answered_to_the_first_offer_after_a_restart() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let coin = mint(&keys, &alice, sats(8));
    let left = Spend::new(&keyset, &[coin], &[(bob.address(), sats(8))], Msat::ZERO);
    let grant = left.offer(&hub).unwrap();
    sql(&files.db)
        .execute(
            "UPDATE proposals SET created_at = created_at - ?1",
            [UNRELEASED_FOR + 1],
        )
        .unwrap();
    drop(hub);
    let hub = open(&files, Policy::default());
    let again = left.offer(&hub).unwrap();
    assert_ne!(again, grant);
    let signed = left.sign(Authorization::Granted(Box::new(again)));
    hub.release(&signed, &left.witness()).unwrap();
}

#[test]
fn offers_survive_a_restart_and_release_after_it() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let spend = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let grant = spend.offer(&hub).unwrap();
    drop(hub);
    let hub = open(&files, Policy::default());
    assert_eq!(spend.offer(&hub).unwrap(), grant);
    let signed = spend.sign(Authorization::Granted(Box::new(grant)));
    let unlock = hub.release(&signed, &spend.witness()).unwrap();
    signed
        .open_granted_output(&keyset, 0, &spend.outputs[0], &unlock)
        .unwrap()
        .verify(&keyset)
        .unwrap();
}

#[test]
fn a_database_changed_under_the_running_hub_halts_it() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let spend = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    spend.offer(&hub).unwrap();
    // As a restored backup would be: one write behind.
    sql(&files.db)
        .execute("UPDATE meta SET seq = seq - 1", [])
        .unwrap();
    assert!(!hub.halted());
    assert!(matches!(spend.offer(&hub), Err(Error::Halted)));
    assert!(hub.halted());
    assert!(matches!(hub.events(0, 10), Err(Error::Halted)));
    drop(hub);
    // A restart serves the database as it is.
    let hub = open(&files, Policy::default());
    spend.offer(&hub).unwrap();
}

#[test]
fn a_hub_is_shared_across_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<Hub>();
}

#[test]
fn an_empty_database_beside_a_seed_is_no_hub() {
    let a = files();
    let dir = a.db.parent().unwrap();
    let empty = dir.join("empty.sqlite");
    rusqlite::Connection::open(&empty).unwrap();
    setup_error(Hub::open(&a.seed, &empty, Policy::default()));
}

#[test]
fn the_ledger_reads_beside_the_running_hub_and_writes_nothing() {
    let files = files();
    let hub = open(&files, flat(1));
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let ledger = Ledger::open(&files.db).unwrap();
    assert_eq!(ledger.stats().unwrap().events, 1);
    Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(9))],
        &[(bob.address(), sats(8))],
        sats(1),
    )
    .complete(&hub);
    let stats = ledger.stats().unwrap();
    assert_eq!((stats.released, stats.income), (1, sats(1)));
    assert_eq!(ledger.last_event().unwrap(), stats.events);
    let totals = ledger.totals().unwrap();
    assert_eq!(
        (totals.fees, totals.notes_issued, totals.notes_retired),
        (sats(1), 1, 1)
    );
    // Value left beyond what was ever issued in public: the watch.
    assert_eq!(totals.excess(), sats(1));
    let moved = ledger.movements().unwrap();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].amount, sats(1));
    hub.record_payout(&[9; 32], licash_hub::Payout::Fold, sats(5))
        .unwrap();
    hub.record_payout(&[9; 32], licash_hub::Payout::Fold, sats(7))
        .unwrap();
    assert_eq!(ledger.totals().unwrap().paid_out, sats(5));
}

#[test]
fn events_of_unknown_kinds_are_read_as_stored() {
    let files = files();
    let hub = open(&files, Policy::default());
    sql(&files.db)
        .execute(
            "INSERT INTO events (at, kind, json) VALUES (1, 'later', '{\"kind\":\"later\"}')",
            [],
        )
        .unwrap();
    let events = hub.events(0, 10).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, "later");
    assert!(events[1].notice().is_none());
}

/// A holder is shown what the hub holds against her notes, as the spend
/// that retired them, which she verifies herself; and no one else is.
#[test]
fn a_holder_is_shown_what_the_hub_holds_against_her_notes_and_no_one_else() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let spent = mint(&keys, &alice, sats(8));
    let unspent = mint(&keys, &alice, sats(8));
    let spend = Spend::new(
        &keyset,
        std::slice::from_ref(&spent),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    spend.complete(&hub);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let ask = |coin: &Coin, at: u64| {
        let key = coin.derivation.hold_key(coin.owner.hold_root()).unwrap();
        let sig = licash::inquiry::sign(keyset.id(), at, coin.note.message(), &key).unwrap();
        (coin.note.message().clone(), sig)
    };
    let shown = hub
        .inquire(keyset.id(), at, &[ask(&spent, at), ask(&unspent, at)])
        .unwrap();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].len(), 1);
    assert!(licash::recovery::voids_note(&keyset, spent.note.message(), &shown[0][0]).unwrap());
    // Nothing is held against the other, which shows nothing of its state.
    assert!(shown[1].is_empty());
    // Without the hold key's signature, nothing: an inquiry that does not
    // verify is refused whole.
    let (message, _) = ask(&spent, at);
    let (_, forged) = ask(&unspent, at);
    assert!(hub.inquire(keyset.id(), at, &[(message, forged)]).is_err());
    // Nor one out of its time.
    assert!(hub
        .inquire(keyset.id(), at - 100_000, &[ask(&spent, at - 100_000)])
        .is_err());
}

/// A standby on a copy of the ledger cites what the hub retired, holds no
/// key that issues and serves no wallet.
#[test]
fn a_standby_cites_as_its_hub_and_holds_no_key_that_issues() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let spent = mint(&keys, &alice, sats(8));
    let spend = Spend::new(
        &keyset,
        std::slice::from_ref(&spent),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    spend.complete(&hub);
    drop(hub);
    let dir = files.db.parent().unwrap();
    let standby_keys = dir.join("standby.json");
    licash_hub::write_standby_keys(&files.seed, &files.db, &standby_keys).unwrap();
    let copy = dir.join("copy.sqlite");
    std::fs::copy(&files.db, &copy).unwrap();
    let standby = Hub::open_standby(&standby_keys, &copy, Policy::default()).unwrap();
    assert!(standby.standby());
    // It mints no note, nor serves a spend.
    let other = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    assert!(matches!(other.offer(&standby), Err(Error::Setup(_))));
    // It cites the spend it retired.
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key = spent.derivation.hold_key(spent.owner.hold_root()).unwrap();
    let sig = licash::inquiry::sign(keyset.id(), at, spent.note.message(), &key).unwrap();
    let shown = standby
        .inquire(keyset.id(), at, &[(spent.note.message().clone(), sig)])
        .unwrap();
    assert!(licash::recovery::voids_note(&keyset, spent.note.message(), &shown[0][0]).unwrap());
}

/// A cooperative close claims notes by their identity: open to it only
/// while nothing spent them.
#[test]
fn a_fold_is_open_to_notes_nothing_spent() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let (spent, unspent) = (mint(&keys, &alice, sats(8)), mint(&keys, &alice, sats(8)));
    Spend::new(
        &keyset,
        std::slice::from_ref(&spent),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    )
    .complete(&hub);
    let (spent, unspent) = (spent.note.message().clone(), unspent.note.message().clone());
    hub.fold_claimable(&[1; 32], std::slice::from_ref(&unspent))
        .unwrap();
    assert_eq!(
        refused(hub.fold_claimable(&[1; 32], &[unspent, spent])),
        Refusal::Spent
    );
}

/// An offered and signed spend of a note of its own, for the tests of the
/// services a spend pays for.
fn offered_spend(files: &Files, hub: &Hub) -> (Spend, licash::authorization::SignedProposal) {
    let keys = issuer(files);
    let keyset = keys.keyset().clone();
    let (alice, bob) = (owner(1), owner(2));
    let spend = Spend::new(
        &keyset,
        &[mint(&keys, &alice, sats(8))],
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let grant = spend.offer(hub).unwrap();
    let signed = spend.sign(Authorization::Granted(Box::new(grant)));
    (spend, signed)
}

#[test]
fn a_spend_pays_for_one_service_and_gets_its_unlock_again_from_that_one() {
    let files = files();
    let hub = open(&files, Policy::default());
    let (spend, signed) = offered_spend(&files, &hub);
    let unlock = hub.release_for(&signed, &spend.witness(), "a").unwrap();
    assert_eq!(
        hub.release_for(&signed, &spend.witness(), "a").unwrap(),
        unlock
    );
    assert_eq!(
        refused(hub.release_for(&signed, &spend.witness(), "b")),
        Refusal::AlreadyPaid
    );
    assert_eq!(Refusal::AlreadyPaid.code(), licash_api::Code::Taken);
    assert_eq!(hub.release(&signed, &spend.witness()).unwrap(), unlock);
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.released, stats.spent), (1, 1));
    assert_eq!(rows(&files.db, "paid_for"), 1);
}

#[test]
fn a_spend_released_without_a_service_is_taken_once_by_one() {
    let files = files();
    let hub = open(&files, Policy::default());
    let (spend, signed) = offered_spend(&files, &hub);
    let unlock = hub.release(&signed, &spend.witness()).unwrap();
    assert_eq!(rows(&files.db, "paid_for"), 0);
    assert_eq!(
        hub.release_for(&signed, &spend.witness(), "a").unwrap(),
        unlock
    );
    assert_eq!(
        refused(hub.release_for(&signed, &spend.witness(), "b")),
        Refusal::AlreadyPaid
    );
    assert_eq!(hub.release(&signed, &spend.witness()).unwrap(), unlock);
}

#[test]
fn a_release_that_is_refused_takes_the_spend_for_no_service() {
    let files = files();
    let hub = open(&files, Policy::default());
    let keys = issuer(&files);
    let keyset = keys.keyset().clone();
    let (alice, bob, carol) = (owner(1), owner(2), owner(3));
    let coin = mint(&keys, &alice, sats(8));
    let first = Spend::new(
        &keyset,
        std::slice::from_ref(&coin),
        &[(bob.address(), sats(8))],
        Msat::ZERO,
    );
    let second = Spend::new(&keyset, &[coin], &[(carol.address(), sats(8))], Msat::ZERO);
    let granted = second.offer(&hub).unwrap();
    first.complete(&hub);
    let signed = second.sign(Authorization::Granted(Box::new(granted)));
    for service in ["a", "b", "a"] {
        assert_eq!(
            refused(hub.release_for(&signed, &second.witness(), service)),
            Refusal::Spent
        );
    }
    assert_eq!(rows(&files.db, "paid_for"), 0);
}

#[test]
fn racing_services_take_a_spend_for_one() {
    let files = files();
    let hub = open(&files, Policy::default());
    let (spend, signed) = offered_spend(&files, &hub);
    let witness = spend.witness();
    let results = std::thread::scope(|s| {
        let x = s.spawn(|| hub.release_for(&signed, &witness, "a"));
        let y = s.spawn(|| hub.release_for(&signed, &witness, "b"));
        [x.join().unwrap(), y.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.released, stats.spent), (1, 1));
    assert_eq!(rows(&files.db, "paid_for"), 1);
}

#[test]
fn a_ledger_of_before_the_services_are_kept_is_opened_with_none_taken() {
    let files = files();
    let hub = open(&files, Policy::default());
    let (spend, signed) = offered_spend(&files, &hub);
    let unlock = hub.release(&signed, &spend.witness()).unwrap();
    drop(hub);
    sql(&files.db)
        .execute_batch(
            "DROP TABLE paid_for;
             DELETE FROM schema_versions WHERE component = 'paid_for';",
        )
        .unwrap();
    let hub = open(&files, Policy::default());
    assert_eq!(rows(&files.db, "paid_for"), 0);
    assert_eq!(
        hub.release_for(&signed, &spend.witness(), "b").unwrap(),
        unlock
    );
    assert_eq!(rows(&files.db, "paid_for"), 1);
    assert_eq!(
        refused(hub.release_for(&signed, &spend.witness(), "a")),
        Refusal::AlreadyPaid
    );
}
