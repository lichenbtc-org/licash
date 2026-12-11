mod common;

use common::{credential, point};
use licash::{
    crypto::{self, Point},
    note::{Derivation, HoldRoot, IssuerKeys, MESSAGE_BYTES},
    spend::{
        body_input, ChainProfile, LockTerms, Output, PointTerms, Proposal, SpendWitness, TimedLock,
        TimedTerms, TxTerms, MAX_INPUTS, MAX_OUTPUTS, POINT_TERMS_BYTES, TIMED_TERMS_BYTES,
        TX_TERMS_BYTES,
    },
    value::{self, Opening},
    Msat,
};

const TAG: &[u8] = b"LICASH-SP\x03";
const HEADER: usize = TAG.len() + 32 + 33;
const OUT_BYTES: usize = 41;

fn derive(msat: u64, index: u32) -> Derivation {
    Derivation::derive(
        Msat::from_msat(msat),
        point(17),
        HoldRoot::from_seed(&[7; 32]).unwrap().public(),
        &[23; 32],
        index,
    )
    .unwrap()
}

fn terms(field: Option<u8>) -> TimedTerms {
    TimedTerms::new(
        if field == Some(0) {
            ChainProfile::Core30Mainnet
        } else {
            ChainProfile::Core30DefaultRegtest
        },
        [if field == Some(1) { 32 } else { 31 }; 32],
        if field == Some(2) { 1_001 } else { 1_000 },
        if field == Some(3) { 4 } else { 3 },
        [if field == Some(4) { 42 } else { 41 }; 32],
    )
    .unwrap()
}

/// Two inputs of 4,000 msat each; payment outputs of 5,000 and 2,900 with a
/// fee of 100; a lock whose refund outputs are 6,000 and 1,900 with a fee
/// of 100.
struct Fixture {
    keys: IssuerKeys,
    inputs: Vec<Derivation>,
    pay: Vec<Derivation>,
    refund: Vec<Derivation>,
    proposal: Proposal,
}

const PAY: [u64; 2] = [5_000, 2_900];
const REFUND: [u64; 2] = [6_000, 1_900];

fn out(keys: &IssuerKeys, d: &Derivation) -> Output {
    Output::from_derivation(keys.keyset(), d).unwrap()
}

fn fixture(locked: bool) -> Fixture {
    let keys = IssuerKeys::random();
    let inputs: Vec<_> = (0..2).map(|i| derive(4_000, i)).collect();
    let pay: Vec<_> = PAY.iter().zip(10..).map(|(v, i)| derive(*v, i)).collect();
    let refund: Vec<_> = REFUND
        .iter()
        .zip(12..)
        .map(|(v, i)| derive(*v, i))
        .collect();
    let lock = locked.then(|| {
        TimedLock::new(
            terms(None),
            refund.iter().map(|d| out(&keys, d)).collect(),
            Msat::from_msat(100),
        )
        .unwrap()
    });
    let proposal = Proposal::new(
        keys.keyset(),
        inputs.iter().map(|d| d.message().clone()).collect(),
        point(19),
        pay.iter().map(|d| out(&keys, d)).collect(),
        Msat::from_msat(100),
        lock,
    )
    .unwrap();
    Fixture {
        keys,
        inputs,
        pay,
        refund,
        proposal,
    }
}

impl Fixture {
    fn notes(&self) -> Vec<value::Note> {
        self.inputs
            .iter()
            .map(|d| credential(&self.keys, d))
            .collect()
    }
    fn openings(&self) -> Vec<Opening> {
        let refund = self.proposal.lock().is_some().then_some(&self.refund);
        (self.pay.iter().chain(refund.into_iter().flatten()))
            .map(|d| d.opening().clone())
            .collect()
    }
    fn witness(&self) -> SpendWitness {
        SpendWitness::prove(
            self.keys.keyset(),
            &self.proposal,
            &self.notes(),
            &self.openings(),
        )
        .unwrap()
    }
}

fn tx_terms() -> TxTerms {
    TxTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        900,
        1_000,
        3,
        [43; 32],
    )
    .unwrap()
}

fn pay_count_offset() -> usize {
    HEADER + 4 + 2 * MESSAGE_BYTES
}
fn fee_offset() -> usize {
    pay_count_offset() + 4 + 2 * OUT_BYTES
}
fn presence_offset() -> usize {
    fee_offset() + 8
}

#[test]
fn canonical_body_roundtrips_and_identity_hashes_exactly_that_buffer() {
    for locked in [false, true] {
        let f = fixture(locked);
        let proposal = &f.proposal;
        let bytes = proposal.commitment_bytes();
        assert_eq!(&bytes[..TAG.len()], TAG);
        assert_eq!(&bytes[TAG.len()..TAG.len() + 32], f.keys.id());
        assert_eq!(&bytes[HEADER..HEADER + 4], &2u32.to_be_bytes());
        assert_eq!(
            &bytes[HEADER + 4..HEADER + 4 + MESSAGE_BYTES],
            &f.inputs[0].message().to_bytes()
        );
        assert_eq!(
            &bytes[pay_count_offset()..pay_count_offset() + 4],
            &2u32.to_be_bytes()
        );
        assert_eq!(
            &bytes[fee_offset()..fee_offset() + 8],
            &100u64.to_be_bytes()
        );
        assert_eq!(bytes[presence_offset()], u8::from(locked));
        assert_eq!(
            proposal.id().as_bytes(),
            &crypto::tagged_hash("licash/source-proposal/v3", &[&bytes])
        );
        let decoded = Proposal::from_commitment_bytes(&bytes).unwrap();
        assert_eq!(&decoded, proposal);
        assert_eq!(decoded.commitment_bytes(), bytes);
        assert_eq!(decoded.keyset_id(), f.keys.id());
        assert_eq!(decoded.ephemeral(), point(19));
        assert_eq!(decoded.fee(), Msat::from_msat(100));
        assert_eq!(
            decoded.outputs()[1].commitment(),
            f.pay[1].commitment(f.keys.keyset())
        );
        assert_eq!(format!("{decoded:?}"), "SpendProposal(..)");
        if locked {
            assert_eq!(decoded.lock().unwrap().fee(), Msat::from_msat(100));
            assert_eq!(decoded.branches().len(), 2);
        }
    }
}

/// No amount is in the body: a spend's outputs are as long and as readable
/// as commitments, whatever they hold.
#[test]
fn the_body_holds_no_amount_but_the_fees() {
    let f = fixture(true);
    let bytes = f.proposal.commitment_bytes();
    for amount in PAY.iter().chain(&REFUND).chain(&[4_000]) {
        let needle = amount.to_be_bytes();
        assert!(!bytes.windows(8).any(|w| w == needle), "{amount}");
    }
}

#[test]
fn input_output_and_refund_order_are_identity_not_sorting_hints() {
    let f = fixture(true);
    let keyset = f.keys.keyset();
    let proposal = &f.proposal;
    let build = |inputs: Vec<_>, pay, refund| {
        Proposal::new(
            keyset,
            inputs,
            point(19),
            pay,
            Msat::from_msat(100),
            Some(TimedLock::new(terms(None), refund, Msat::from_msat(100)).unwrap()),
        )
        .unwrap()
    };
    let lock = proposal.lock().unwrap();
    let inputs: Vec<_> = proposal.inputs().to_vec();
    let reversed = vec![inputs[1].clone(), inputs[0].clone()];
    assert_ne!(
        build(
            reversed,
            proposal.outputs().to_vec(),
            lock.refund().to_vec()
        )
        .id(),
        proposal.id()
    );
    let (p0, p1) = (proposal.outputs()[0], proposal.outputs()[1]);
    assert_ne!(
        build(inputs.clone(), vec![p1, p0], lock.refund().to_vec()).id(),
        proposal.id()
    );
    let (r0, r1) = (lock.refund()[0], lock.refund()[1]);
    let swapped = build(inputs, proposal.outputs().to_vec(), vec![r1, r0]);
    assert_ne!(swapped.id(), proposal.id());
    assert_eq!(
        Proposal::from_commitment_bytes(&swapped.commitment_bytes())
            .unwrap()
            .lock()
            .unwrap()
            .refund()[0],
        r1
    );
}

#[test]
fn all_timed_terms_fees_and_explicit_lock_presence_change_the_source_id() {
    let f = fixture(true);
    let keyset = f.keys.keyset();
    let proposal = &f.proposal;
    let refund = proposal.lock().unwrap().refund().to_vec();
    let build = |lock: Option<TimedLock>, fee: u64| {
        Proposal::new(
            keyset,
            proposal.inputs().to_vec(),
            point(19),
            proposal.outputs().to_vec(),
            Msat::from_msat(fee),
            lock,
        )
        .unwrap()
    };
    for field in 0..5 {
        let lock =
            TimedLock::new(terms(Some(field)), refund.clone(), Msat::from_msat(100)).unwrap();
        let altered = build(Some(lock), 100);
        assert_ne!(altered.id(), proposal.id());
        assert_ne!(
            altered.lock().unwrap().terms().root(),
            proposal.lock().unwrap().terms().root()
        );
    }
    // Each branch's public fee is in the body.
    let lock =
        |fee| Some(TimedLock::new(terms(None), refund.clone(), Msat::from_msat(fee)).unwrap());
    assert_eq!(build(lock(100), 100).id(), proposal.id());
    assert_ne!(build(lock(101), 100).id(), proposal.id());
    assert_ne!(build(lock(100), 101).id(), proposal.id());
    assert_ne!(build(None, 100).id(), proposal.id());
    let t = terms(None);
    assert_eq!(
        t.root(),
        crypto::tagged_hash(
            "licash/timed-lock-terms/v1",
            &[
                &[1],
                &[31; 32],
                &1_000u32.to_be_bytes(),
                &3u32.to_be_bytes(),
                &[41; 32],
            ]
        )
    );
    assert_eq!(t.profile(), ChainProfile::Core30DefaultRegtest);
    assert_eq!(t.checkpoint(), &[31; 32]);
    assert_eq!((t.expiry(), t.depth(), *t.hash()), (1_000, 3, [41; 32]));
    for (expiry, depth) in [(0, 1), (1, 0), (u32::MAX, 1)] {
        assert!(TimedTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            expiry,
            depth,
            [41; 32]
        )
        .is_err());
    }
}

#[test]
fn output_commitment_and_ephemeral_are_bound() {
    let f = fixture(false);
    let keyset = f.keys.keyset();
    let proposal = &f.proposal;
    let altered = Output::new(point(53), 7).unwrap();
    let next = Proposal::new(
        keyset,
        proposal.inputs().to_vec(),
        point(19),
        vec![altered, proposal.outputs()[1]],
        Msat::from_msat(100),
        None,
    )
    .unwrap();
    assert_ne!(next.id(), proposal.id());
    let other_eph = Proposal::new(
        keyset,
        proposal.inputs().to_vec(),
        point(29),
        proposal.outputs().to_vec(),
        Msat::from_msat(100),
        None,
    )
    .unwrap();
    assert_ne!(other_eph.id(), proposal.id());
    assert_eq!(altered.commitment(), point(53));
    assert!(Output::new(Point([0; 33]), 0).is_err());
    assert_eq!(Output::from_bytes(&altered.to_bytes()).unwrap(), altered);
    assert!(Output::from_bytes(&altered.to_bytes()[..32]).is_err());
    assert_eq!(altered.masked_amount(), 7);
    // The masked amount is in the body: another mask is another spend.
    let remasked = Proposal::new(
        keyset,
        proposal.inputs().to_vec(),
        point(19),
        vec![Output::new(point(53), 8).unwrap(), proposal.outputs()[1]],
        Msat::from_msat(100),
        None,
    )
    .unwrap();
    assert_ne!(remasked.id(), next.id());
}

#[test]
fn decoder_rejects_truncation_counts_tags_trailing_and_invalid_points() {
    let body = fixture(true).proposal.commitment_bytes();
    for n in 0..body.len() {
        assert!(
            Proposal::from_commitment_bytes(&body[..n]).is_err(),
            "prefix {n}"
        );
    }
    for field in 0..13 {
        let mut bytes = body.clone();
        let pay = pay_count_offset() + 4;
        match field {
            0 => bytes[0] ^= 1,
            1 => bytes.push(0),
            2 => bytes[HEADER..HEADER + 4].copy_from_slice(&u32::MAX.to_be_bytes()),
            3 => bytes[HEADER..HEADER + 4].fill(0),
            4 => bytes[pay_count_offset()..pay].copy_from_slice(&u32::MAX.to_be_bytes()),
            5 => bytes[pay_count_offset()..pay].fill(0),
            6 => bytes[presence_offset()] = 2,
            7 => bytes[presence_offset() + 1] = 2,
            8 => bytes[presence_offset() + 38..presence_offset() + 42].fill(0),
            9 => bytes[HEADER - 33..HEADER].fill(0),
            10 => bytes[pay..pay + 33].fill(0),
            // A fee past the range of a note.
            11 => bytes[fee_offset()..fee_offset() + 8].copy_from_slice(&u64::MAX.to_be_bytes()),
            _ => bytes[pay..pay + 33].fill(0xff),
        }
        assert!(
            Proposal::from_commitment_bytes(&bytes).is_err(),
            "field {field}"
        );
    }
}

#[test]
fn duplicate_inputs_outputs_and_empty_or_oversized_branches_are_refused() {
    let f = fixture(true);
    let keyset = f.keys.keyset();
    let proposal = &f.proposal;
    let inputs = proposal.inputs().to_vec();
    let pay = proposal.outputs().to_vec();
    let fee = Msat::from_msat(100);
    let refund = proposal.lock().unwrap().refund().to_vec();
    let lock = |refund: Vec<Output>| Some(TimedLock::new(terms(None), refund, fee).unwrap());
    let new = |inputs: Vec<_>, pay: Vec<Output>, lock| {
        Proposal::new(keyset, inputs, point(19), pay, fee, lock)
    };
    assert!(new(vec![], pay.clone(), None).is_err());
    assert!(new(inputs.clone(), vec![], None).is_err());
    assert!(new(
        vec![inputs[0].clone(), inputs[0].clone()],
        pay.clone(),
        None
    )
    .is_err());
    assert!(new(inputs.clone(), vec![pay[0], pay[0]], None).is_err());
    assert!(TimedLock::new(terms(None), vec![], fee).is_err());
    // An output may not repeat across branches.
    assert!(new(inputs.clone(), pay.clone(), lock(pay.clone())).is_err());
    assert!(new(inputs.clone(), pay.clone(), lock(refund)).is_ok());
    assert!(Proposal::new(
        keyset,
        inputs.clone(),
        Point([0; 33]),
        pay.clone(),
        fee,
        None
    )
    .is_err());
    // A fee is a note's range at most.
    assert!(Proposal::new(
        keyset,
        inputs.clone(),
        point(19),
        pay.clone(),
        Msat::from_msat(1 << 48),
        None
    )
    .is_err());
    assert!(TimedLock::new(terms(None), vec![pay[0]], Msat::from_msat(1 << 48)).is_err());

    let mut bytes = proposal.commitment_bytes();
    let first = bytes[HEADER + 4..HEADER + 4 + MESSAGE_BYTES].to_vec();
    bytes[HEADER + 4 + MESSAGE_BYTES..HEADER + 4 + 2 * MESSAGE_BYTES].copy_from_slice(&first);
    assert!(Proposal::from_commitment_bytes(&bytes).is_err());
}

#[test]
fn a_branch_has_at_most_max_outputs_and_a_spend_max_inputs() {
    let f = fixture(false);
    let keyset = f.keys.keyset();
    let outputs = |n: usize| -> Vec<Output> {
        (0..n as u64)
            .map(|i| Output::new(point(100 + i), 0).unwrap())
            .collect()
    };
    let inputs = |n: u32| -> Vec<_> { (0..n).map(|i| derive(1, i).message().clone()).collect() };
    let build = |i: u32, o: usize| {
        Proposal::new(keyset, inputs(i), point(19), outputs(o), Msat::ZERO, None)
    };
    assert_eq!(MAX_OUTPUTS, 64);
    assert_eq!(MAX_INPUTS, 64);
    let max = build(MAX_INPUTS as u32, MAX_OUTPUTS).unwrap();
    assert_eq!(
        Proposal::from_commitment_bytes(&max.commitment_bytes()).unwrap(),
        max
    );
    assert!(build(MAX_INPUTS as u32 + 1, 1).is_err());
    assert!(build(1, MAX_OUTPUTS + 1).is_err());
    // The most a body is: 64 inputs and 64 outputs on each of two branches.
    let lock = TimedLock::new(
        terms(None),
        (0..MAX_OUTPUTS as u64)
            .map(|i| Output::new(point(300 + i), 0).unwrap())
            .collect(),
        Msat::ZERO,
    )
    .unwrap();
    let full = Proposal::new(
        keyset,
        inputs(MAX_INPUTS as u32),
        point(19),
        outputs(MAX_OUTPUTS),
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    assert_eq!(
        full.commitment_bytes().len() + TX_TERMS_BYTES - TIMED_TERMS_BYTES,
        licash::spend::MAX_BODY_BYTES
    );
    let lock = TimedLock::new(
        tx_terms(),
        (0..MAX_OUTPUTS as u64)
            .map(|i| Output::new(point(300 + i), 0).unwrap())
            .collect(),
        Msat::ZERO,
    )
    .unwrap();
    let full = Proposal::new(
        keyset,
        inputs(MAX_INPUTS as u32),
        point(19),
        outputs(MAX_OUTPUTS),
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    assert_eq!(full.commitment_bytes().len(), licash::spend::MAX_BODY_BYTES);
    assert_eq!(
        Proposal::from_commitment_bytes(&full.commitment_bytes()).unwrap(),
        full
    );
}

#[test]
fn a_witness_of_the_most_outputs_proves_and_verifies_and_one_more_is_none() {
    let keys = IssuerKeys::random();
    let input = derive(MAX_OUTPUTS as u64 * 10, 0);
    let made =
        |n: usize| -> Vec<Derivation> { (0..n as u32).map(|i| derive(10, 100 + i)).collect() };
    let outputs = made(MAX_OUTPUTS);
    let proposal = Proposal::new(
        keys.keyset(),
        vec![input.message().clone()],
        point(19),
        outputs.iter().map(|d| out(&keys, d)).collect(),
        Msat::ZERO,
        None,
    )
    .unwrap();
    let openings: Vec<_> = outputs.iter().map(|d| d.opening().clone()).collect();
    let witness = SpendWitness::prove(
        keys.keyset(),
        &proposal,
        &[credential(&keys, &input)],
        &openings,
    )
    .unwrap();
    witness.verify(keys.value(), &proposal).unwrap();
    let read = SpendWitness::from_bytes(&proposal, &witness.to_bytes()).unwrap();
    read.verify(keys.value(), &proposal).unwrap();

    let more = made(MAX_OUTPUTS + 1);
    let refused = Proposal::new(
        keys.keyset(),
        vec![input.message().clone()],
        point(19),
        more.iter().map(|d| out(&keys, d)).collect(),
        Msat::ZERO,
        None,
    );
    assert!(refused.is_err());
}

/// What a contract of a graph before `WIDE_FROM` reads of a body is
/// frozen with its program: 16 outputs a branch, 5 585 bytes.
#[test]
fn the_legacy_body_a_frozen_contract_reads_is_pinned() {
    use licash::spend::{LEGACY_MAX_BODY_BYTES, LEGACY_MAX_OUTPUTS};
    assert_eq!(LEGACY_MAX_OUTPUTS, 16);
    assert_eq!(LEGACY_MAX_BODY_BYTES, 5_585);

    let f = fixture(false);
    let keyset = f.keys.keyset();
    let outputs = |from: u64, n: usize| -> Vec<Output> {
        (0..n as u64)
            .map(|i| Output::new(point(from + i), 0).unwrap())
            .collect()
    };
    let inputs: Vec<_> = (0..MAX_INPUTS as u32)
        .map(|i| derive(1, i).message().clone())
        .collect();
    let lock = TimedLock::new(terms(None), outputs(300, LEGACY_MAX_OUTPUTS), Msat::ZERO).unwrap();
    let legacy = Proposal::new(
        keyset,
        inputs.clone(),
        point(19),
        outputs(100, LEGACY_MAX_OUTPUTS),
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    assert_eq!(legacy.commitment_bytes().len(), LEGACY_MAX_BODY_BYTES);

    let before = licash::recovery::WIDE_FROM - 1;
    let from = licash::recovery::WIDE_FROM;
    let read = |body: &[u8], graph: u32| {
        let max = licash::recovery::max_body_bytes(graph);
        body_input(keyset.id(), body, 0, max)
    };
    assert!(!licash::recovery::wide(before) && licash::recovery::wide(from));
    assert_eq!(read(&legacy.commitment_bytes(), before).unwrap(), inputs[0]);

    let lock = TimedLock::new(terms(None), outputs(300, LEGACY_MAX_OUTPUTS), Msat::ZERO).unwrap();
    let wider = Proposal::new(
        keyset,
        inputs.clone(),
        point(19),
        outputs(100, LEGACY_MAX_OUTPUTS + 1),
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    let body = wider.commitment_bytes();
    assert!(body.len() > LEGACY_MAX_BODY_BYTES);
    assert!(read(&body, before).is_err());
    assert_eq!(read(&body, from).unwrap(), inputs[0]);
}

// ---------------------------------------------------------------------------
// The witness
// ---------------------------------------------------------------------------

/// Two inputs, two outputs and a lock with a refund branch, each with its
/// fee: the payer proves, the hub verifies, and nothing of the witness is in
/// the body.
#[test]
fn a_spends_witness_proves_and_verifies_end_to_end() {
    for locked in [false, true] {
        let f = fixture(locked);
        let witness = f.witness();
        let branches = if locked { 2 } else { 1 };
        assert_eq!(witness.shown.len(), 2);
        assert_eq!(witness.range.len(), 2 * branches);
        assert_eq!(witness.balance.len(), branches);
        witness.verify(f.keys.value(), &f.proposal).unwrap();
        // It crosses as bytes whose length the spend fixes, and the body
        // does not depend on it.
        let bytes = witness.to_bytes();
        let decoded = SpendWitness::from_bytes(&f.proposal, &bytes).unwrap();
        assert_eq!(decoded, witness);
        decoded.verify(f.keys.value(), &f.proposal).unwrap();
        assert!(SpendWitness::from_bytes(&f.proposal, &bytes[1..]).is_err());
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(SpendWitness::from_bytes(&f.proposal, &longer).is_err());
        // Each proof is of this spend alone: its id is the context.
        let g = fixture(locked);
        assert!(witness.verify(f.keys.value(), &g.proposal).is_err());
        // And of this hub alone.
        assert!(witness
            .verify(IssuerKeys::random().value(), &f.proposal)
            .is_err());
    }
}

#[test]
fn a_witness_is_not_part_of_the_spends_identity_and_re_proves_differently() {
    let f = fixture(true);
    let (a, b) = (f.witness(), f.witness());
    assert_ne!(a.to_bytes(), b.to_bytes());
    a.verify(f.keys.value(), &f.proposal).unwrap();
    b.verify(f.keys.value(), &f.proposal).unwrap();
    assert_eq!(f.proposal.id(), f.proposal.id());
}

/// Outputs that hold more than the inputs and the fee do: the payer cannot
/// prove it, and a witness made by hand does not verify.
#[test]
fn a_witness_for_outputs_exceeding_inputs_and_fee_fails() {
    let f = fixture(false);
    let keyset = f.keys.keyset();
    let vks = keyset.value();
    // 5,000 + 2,901 + the fee of 100 is one msat more than the inputs.
    let pay = [derive(5_000, 10), derive(2_901, 11)];
    let proposal = Proposal::new(
        keyset,
        f.proposal.inputs().to_vec(),
        point(19),
        pay.iter().map(|d| out(&f.keys, d)).collect(),
        Msat::from_msat(100),
        None,
    )
    .unwrap();
    let openings: Vec<_> = pay.iter().map(|d| d.opening().clone()).collect();
    assert!(SpendWitness::prove(keyset, &proposal, &f.notes(), &openings).is_err());

    // The same by hand, with the credential functions: every proof is
    // honestly made but the balance.
    let ctx = *proposal.id().as_bytes();
    let (mut shown, mut ds, mut rhos) = (vec![], vec![], vec![]);
    for (i, note) in f.notes().iter().enumerate() {
        let (one, rho) = value::show(vks, &ctx, i as u32, note).unwrap();
        ds.push(one.d);
        rhos.push(rho);
        shown.push(one);
    }
    let range = openings
        .iter()
        .enumerate()
        .map(|(i, o)| value::range_prove(vks, &ctx, i as u32, o).unwrap())
        .collect();
    let balance = vec![value::balance_prove(vks, &ctx, 0, &ds, &rhos, &openings, 100).unwrap()];
    let forged = SpendWitness {
        shown,
        range,
        balance,
    };
    assert!(forged.verify(f.keys.value(), &proposal).is_err());
    // The balance proof of a branch that does balance verifies, so it is
    // the amounts that refuse it.
    let honest = [derive(5_000, 10), derive(2_900, 11)];
    let openings: Vec<_> = honest.iter().map(|d| d.opening().clone()).collect();
    value::balance_prove(vks, &ctx, 0, &ds, &rhos, &openings, 100).unwrap();
}

#[test]
fn a_witness_binds_each_input_output_and_fee() {
    let f = fixture(true);
    let witness = f.witness();
    let key = f.keys.value();
    // Another fee on either branch is another spend with another id, and
    // this witness is not its.
    let with_fee = |fee: u64, refund_fee: u64| {
        let lock = f.proposal.lock().unwrap();
        Proposal::new(
            f.keys.keyset(),
            f.proposal.inputs().to_vec(),
            point(19),
            f.proposal.outputs().to_vec(),
            Msat::from_msat(fee),
            Some(
                TimedLock::new(
                    lock.terms().clone(),
                    lock.refund().to_vec(),
                    Msat::from_msat(refund_fee),
                )
                .unwrap(),
            ),
        )
        .unwrap()
    };
    assert!(witness.verify(key, &with_fee(99, 100)).is_err());
    assert!(witness.verify(key, &with_fee(100, 101)).is_err());
    // Swapping two proofs of the same shape.
    let mut swapped = witness.clone();
    swapped.shown.swap(0, 1);
    assert!(swapped.verify(key, &f.proposal).is_err());
    let mut swapped = witness.clone();
    swapped.range.swap(0, 1);
    assert!(swapped.verify(key, &f.proposal).is_err());
    let mut swapped = witness.clone();
    swapped.balance.swap(0, 1);
    assert!(swapped.verify(key, &f.proposal).is_err());
    // A witness that is short of a proof is none.
    let mut short = witness.clone();
    short.range.pop();
    assert!(short.verify(key, &f.proposal).is_err());
    // A note is shown under its own identity: showing input 1 as input 0's
    // identity does not verify.
    let other = Proposal::new(
        f.keys.keyset(),
        vec![
            f.proposal.inputs()[1].clone(),
            f.proposal.inputs()[0].clone(),
        ],
        point(19),
        f.proposal.outputs().to_vec(),
        Msat::from_msat(100),
        f.proposal.lock().cloned(),
    )
    .unwrap();
    assert!(witness.verify(key, &other).is_err());
    // The payer proves only notes the proposal names, and outputs it holds.
    let mut notes = f.notes();
    notes.swap(0, 1);
    assert!(SpendWitness::prove(f.keys.keyset(), &f.proposal, &notes, &f.openings()).is_err());
    let mut openings = f.openings();
    openings.swap(0, 1);
    assert!(SpendWitness::prove(f.keys.keyset(), &f.proposal, &f.notes(), &openings).is_err());
}

#[test]
fn a_note_a_hub_did_not_issue_cannot_be_shown() {
    let f = fixture(false);
    let elsewhere = IssuerKeys::random();
    let notes: Vec<_> = f.inputs.iter().map(|d| credential(&elsewhere, d)).collect();
    let witness = SpendWitness::prove(f.keys.keyset(), &f.proposal, &notes, &f.openings()).unwrap();
    assert!(witness.verify(f.keys.value(), &f.proposal).is_err());
    assert!(witness.verify(elsewhere.value(), &f.proposal).is_err());
}

/// The cost of a spend of two inputs to two outputs, each step timed alone
/// (release build): what the payer proves, what the hub verifies and
/// issues, and one range proof. Then the hub's verify and issue on every
/// core. `cargo test --release -p licash --test spend spend_cost --
/// --ignored --nocapture`.
#[test]
#[ignore = "a benchmark: run in release with --nocapture"]
fn spend_cost() {
    use std::time::Instant;
    const N: u32 = 200;
    let f = fixture(false);
    let keyset = f.keys.keyset();
    let (vks, key) = (keyset.value(), f.keys.value());
    let (notes, openings) = (f.notes(), f.openings());
    let ctx = *f.proposal.id().as_bytes();
    let time = |what: &str, n: u32, mut step: Box<dyn FnMut() + '_>| {
        step();
        let start = Instant::now();
        for _ in 0..n {
            step();
        }
        let ms = start.elapsed().as_secs_f64() * 1e3 / f64::from(n);
        println!("{what:<44} {ms:>8.3} ms");
        ms
    };
    let witness = f.witness();
    println!("witness bytes: {}", witness.to_bytes().len());
    time(
        "payer: prove the witness (2 in, 2 out)",
        N,
        Box::new(|| {
            SpendWitness::prove(keyset, &f.proposal, &notes, &openings).unwrap();
        }),
    );
    let verify = time(
        "hub: verify the witness",
        N,
        Box::new(|| {
            witness.verify(key, &f.proposal).unwrap();
        }),
    );
    let cs: Vec<_> = openings.iter().map(|o| o.commitment(vks)).collect();
    let t = crypto::random_scalar();
    let seal = time(
        "hub: seal both outputs",
        N,
        Box::new(|| {
            for (i, c) in cs.iter().enumerate() {
                key.seal(&ctx, i as u32, c, &t).unwrap();
            }
        }),
    );
    time(
        "hub: issue both outputs (unsealed)",
        N,
        Box::new(|| {
            for (i, c) in cs.iter().enumerate() {
                key.issue(&ctx, i as u32, c).unwrap();
            }
        }),
    );
    let issued = key.issue(&ctx, 0, &cs[0]).unwrap();
    time(
        "payee: verify one note's issuance",
        N,
        Box::new(|| {
            issued.verify(vks, &ctx, 0, &openings[0]).unwrap();
        }),
    );
    let range = value::range_prove(vks, &ctx, 0, &openings[0]).unwrap();
    time(
        "one range proof: prove",
        N,
        Box::new(|| {
            value::range_prove(vks, &ctx, 0, &openings[0]).unwrap();
        }),
    );
    time(
        "one range proof: verify",
        N,
        Box::new(|| {
            value::range_verify(vks, &ctx, 0, &cs[0], &range).unwrap();
        }),
    );

    // The hub's crypto for one spend (verify, then seal its outputs) on
    // every core at once.
    let threads = std::thread::available_parallelism().unwrap().get();
    let per = 100;
    let start = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                for _ in 0..per {
                    witness.verify(key, &f.proposal).unwrap();
                    for (i, c) in cs.iter().enumerate() {
                        key.seal(&ctx, i as u32, c, &t).unwrap();
                    }
                }
            });
        }
    });
    let secs = start.elapsed().as_secs_f64();
    let tps = (threads * per) as f64 / secs;
    println!(
        "hub, one core: {:.0} spends/s; {threads} threads: {tps:.0} spends/s",
        1e3 / (verify + seal)
    );
}

// ---------------------------------------------------------------------------
// Lock kinds
// ---------------------------------------------------------------------------

/// A body of a hash lock is what a contract of graph 19 reads: byte 1 and
/// the 73 bytes of timed terms, then the refund and its fee.
#[test]
fn a_body_of_no_lock_or_a_hash_lock_is_the_bytes_it_always_was() {
    for locked in [false, true] {
        let f = fixture(locked);
        let mut expected = TAG.to_vec();
        expected.extend(f.keys.id());
        expected.extend(point(19).0);
        expected.extend(2u32.to_be_bytes());
        for input in &f.inputs {
            expected.extend(input.message().to_bytes());
        }
        let outputs = |ds: &[Derivation]| {
            let mut bytes = (ds.len() as u32).to_be_bytes().to_vec();
            for d in ds {
                bytes.extend(out(&f.keys, d).to_bytes());
            }
            bytes
        };
        expected.extend(outputs(&f.pay));
        expected.extend(100u64.to_be_bytes());
        if locked {
            expected.push(1);
            expected.push(ChainProfile::Core30DefaultRegtest.tag());
            expected.extend([31; 32]);
            expected.extend(1_000u32.to_be_bytes());
            expected.extend(3u32.to_be_bytes());
            expected.extend([41; 32]);
            expected.extend(outputs(&f.refund));
            expected.extend(100u64.to_be_bytes());
        } else {
            expected.push(0);
        }
        assert_eq!(f.proposal.commitment_bytes(), expected);
        assert_eq!(
            f.proposal.id().as_bytes(),
            &crypto::tagged_hash("licash/source-proposal/v3", &[&expected])
        );
    }
}

#[test]
fn transaction_terms_have_77_fixed_bytes_a_root_of_their_own_and_refuse_a_bad_horizon() {
    let terms = tx_terms();
    let bytes = terms.to_bytes();
    assert_eq!(bytes.len(), 77);
    assert_eq!(bytes[0], ChainProfile::Core30DefaultRegtest.tag());
    assert_eq!(&bytes[1..33], &[31; 32]);
    assert_eq!(&bytes[33..37], &900u32.to_be_bytes());
    assert_eq!(&bytes[37..41], &1_000u32.to_be_bytes());
    assert_eq!(&bytes[41..45], &3u32.to_be_bytes());
    assert_eq!(&bytes[45..], &[43; 32]);
    assert_eq!(TxTerms::from_bytes(&bytes).unwrap(), terms);
    assert_eq!(
        terms.root(),
        crypto::tagged_hash("licash/tx-lock-terms/v1", &[&bytes])
    );
    assert_eq!(LockTerms::from(terms.clone()).root(), terms.root());
    assert_eq!(
        (terms.start(), terms.expiry(), terms.depth(), terms.txid()),
        (900, 1_000, 3, &[43; 32])
    );
    for n in 0..bytes.len() {
        assert!(TxTerms::from_bytes(&bytes[..n]).is_err(), "prefix {n}");
    }
    let mut long = bytes.to_vec();
    long.push(0);
    assert!(TxTerms::from_bytes(&long).is_err());
    let mut unknown = bytes;
    unknown[0] = 2;
    assert!(TxTerms::from_bytes(&unknown).is_err());

    let regtest = ChainProfile::Core30DefaultRegtest;
    let make =
        |start, expiry, depth| TxTerms::new(regtest, [31; 32], start, expiry, depth, [43; 32]);
    assert!(make(0, 1, 1).is_ok());
    assert!(make(1_000, 1_000, 3).is_err(), "start at expiry");
    assert!(make(1_001, 1_000, 3).is_err(), "start past expiry");
    assert!(make(0, 0, 3).is_err(), "expiry 0");
    assert!(make(0, 1_000, 0).is_err(), "depth 0");
    assert!(make(0, u32::MAX, 1).is_err(), "expiry and depth overflow");
    assert!(TxTerms::from_bytes(&bytes_with(41, 0)).is_err(), "depth 0");
    assert!(
        TxTerms::from_bytes(&bytes_with(33, u32::MAX)).is_err(),
        "start"
    );
}

fn bytes_with(at: usize, value: u32) -> Vec<u8> {
    let mut bytes = tx_terms().to_bytes().to_vec();
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
    bytes
}

#[test]
fn a_transaction_lock_is_byte_two_with_its_77_byte_terms_and_is_not_a_hash_lock() {
    let f = fixture(true);
    let keyset = f.keys.keyset();
    let build = |terms: LockTerms| {
        let lock = TimedLock::new(
            terms,
            f.refund.iter().map(|d| out(&f.keys, d)).collect(),
            Msat::from_msat(100),
        )
        .unwrap();
        Proposal::new(
            keyset,
            f.inputs.iter().map(|d| d.message().clone()).collect(),
            point(19),
            f.pay.iter().map(|d| out(&f.keys, d)).collect(),
            Msat::from_msat(100),
            Some(lock),
        )
        .unwrap()
    };
    let hash = build(terms(None).into());
    let tx = build(tx_terms().into());
    let bytes = tx.commitment_bytes();
    assert_eq!(bytes[presence_offset()], 2);
    assert_eq!(
        &bytes[presence_offset() + 1..presence_offset() + 1 + TX_TERMS_BYTES],
        tx_terms().to_bytes().as_slice()
    );
    let refund_at = presence_offset() + 1 + TX_TERMS_BYTES;
    assert_eq!(&bytes[refund_at..refund_at + 4], &2u32.to_be_bytes());
    assert_eq!(
        &bytes[bytes.len() - 8..],
        &100u64.to_be_bytes(),
        "the refund's fee ends the body"
    );
    assert_eq!(
        bytes.len(),
        hash.commitment_bytes().len() + TX_TERMS_BYTES - TIMED_TERMS_BYTES
    );
    assert_ne!(tx.id(), hash.id());

    let decoded = Proposal::from_commitment_bytes(&bytes).unwrap();
    assert_eq!(decoded, tx);
    assert_eq!(decoded.commitment_bytes(), bytes);
    let lock = decoded.lock().unwrap();
    assert_eq!(lock.terms().tx(), Some(&tx_terms()));
    assert!(lock.terms().hash().is_none());
    assert!(lock.terms().hash_only().is_err());
    assert_eq!(lock.refund().len(), 2);
    assert_eq!(lock.fee(), Msat::from_msat(100));
    assert_eq!(decoded.branches().len(), 2);

    let hashed = hash.lock().unwrap().terms();
    assert!(hashed.tx().is_none());
    assert_eq!(hashed.hash_only().unwrap(), &terms(None));

    for n in 0..bytes.len() {
        assert!(
            Proposal::from_commitment_bytes(&bytes[..n]).is_err(),
            "prefix {n}"
        );
    }
    let mut unknown = bytes.clone();
    unknown[presence_offset()] = 4;
    assert!(Proposal::from_commitment_bytes(&unknown).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Proposal::from_commitment_bytes(&trailing).is_err());
    // The hash kind's 73 bytes of terms are not read as a transaction lock's.
    let mut crossed = hash.commitment_bytes();
    crossed[presence_offset()] = 2;
    assert!(Proposal::from_commitment_bytes(&crossed).is_err());
    // A transaction lock's terms under byte 1 are not a hash lock's.
    let mut crossed = bytes.clone();
    crossed[presence_offset()] = 1;
    assert!(Proposal::from_commitment_bytes(&crossed).is_err());
    // A horizon the terms refuse is refused as a body.
    let mut bad = bytes;
    bad[presence_offset() + 1 + 33..presence_offset() + 1 + 37]
        .copy_from_slice(&1_000u32.to_be_bytes());
    assert!(Proposal::from_commitment_bytes(&bad).is_err());
}

fn scalar_point(secret: &[u8; 32]) -> crypto::Point {
    let t = crypto::ScalarBytes(*secret).to_nonzero().unwrap();
    crypto::Point::from_projective(&crypto::generator_mul(&t))
}

fn point_terms(secret: &[u8; 32]) -> PointTerms {
    PointTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        scalar_point(secret),
    )
    .unwrap()
}

#[test]
fn a_hash_locks_terms_and_body_bytes_are_those_of_before_point_locks() {
    let hash = terms(None);
    let mut expected = vec![1];
    expected.extend([31; 32]);
    expected.extend(1_000u32.to_be_bytes());
    expected.extend(3u32.to_be_bytes());
    expected.extend([41; 32]);
    assert_eq!(hash.to_bytes().as_slice(), expected);
    assert_eq!(TIMED_TERMS_BYTES, 73);
    assert_eq!(
        hash.root(),
        crypto::tagged_hash("licash/timed-lock-terms/v1", &[&expected])
    );
    let f = fixture(true);
    let body = f.proposal.commitment_bytes();
    assert_eq!(body[presence_offset()], 1);
    assert_eq!(
        &body[presence_offset() + 1..presence_offset() + 1 + TIMED_TERMS_BYTES],
        expected.as_slice()
    );
}

#[test]
fn point_terms_round_trip_and_refuse_what_names_no_point_or_horizon() {
    let secret = [83; 32];
    let terms = point_terms(&secret);
    let bytes = terms.to_bytes();
    assert_eq!(bytes.len(), POINT_TERMS_BYTES);
    assert_eq!(POINT_TERMS_BYTES, 74);
    assert_eq!(bytes[0], 1);
    assert_eq!(&bytes[1..33], &[31; 32]);
    assert_eq!(&bytes[33..37], &1_000u32.to_be_bytes());
    assert_eq!(&bytes[37..41], &3u32.to_be_bytes());
    assert_eq!(&bytes[41..], &scalar_point(&secret).0);
    assert_eq!(PointTerms::from_bytes(&bytes).unwrap(), terms);
    assert_eq!(
        terms.root(),
        crypto::tagged_hash("licash/point-lock-terms/v1", &[&bytes])
    );
    assert_ne!(terms.root(), self::terms(None).root());
    assert_eq!(LockTerms::from(terms.clone()).root(), terms.root());
    assert_eq!(LockTerms::from(terms.clone()).to_bytes(), bytes.to_vec());
    assert_eq!(
        (
            terms.profile(),
            terms.checkpoint(),
            terms.expiry(),
            terms.depth()
        ),
        (ChainProfile::Core30DefaultRegtest, &[31; 32], 1_000, 3)
    );
    assert_eq!(terms.point(), &scalar_point(&secret));
    for n in 0..bytes.len() {
        assert!(PointTerms::from_bytes(&bytes[..n]).is_err(), "prefix {n}");
    }
    let mut long = bytes.to_vec();
    long.push(0);
    assert!(PointTerms::from_bytes(&long).is_err());
    let mut profile = bytes;
    profile[0] = 2;
    assert!(PointTerms::from_bytes(&profile).is_err());

    let regtest = ChainProfile::Core30DefaultRegtest;
    let make = |expiry, depth, at| PointTerms::new(regtest, [31; 32], expiry, depth, at);
    let on = scalar_point(&secret);
    assert!(make(1_000, 3, on).is_ok());
    assert!(make(0, 3, on).is_err(), "expiry 0");
    assert!(make(1_000, 0, on).is_err(), "depth 0");
    assert!(make(u32::MAX, 1, on).is_err(), "expiry and depth overflow");
    assert!(make(1_000, 3, crypto::Point([0; 33])).is_err(), "identity");
    let mut uncompressed = on;
    uncompressed.0[0] = 5;
    assert!(make(1_000, 3, uncompressed).is_err(), "not compressed");
    let mut off_curve = on;
    off_curve.0[1..].fill(0xff);
    assert!(make(1_000, 3, off_curve).is_err(), "off the curve");
    let mut bad = terms.to_bytes();
    bad[41..].fill(0);
    assert!(PointTerms::from_bytes(&bad).is_err(), "identity bytes");
}

#[test]
fn a_point_lock_is_byte_three_with_its_74_byte_terms() {
    let f = fixture(true);
    let keyset = f.keys.keyset();
    let build = |terms: LockTerms| {
        let lock = TimedLock::new(
            terms,
            f.refund.iter().map(|d| out(&f.keys, d)).collect(),
            Msat::from_msat(100),
        )
        .unwrap();
        Proposal::new(
            keyset,
            f.inputs.iter().map(|d| d.message().clone()).collect(),
            point(19),
            f.pay.iter().map(|d| out(&f.keys, d)).collect(),
            Msat::from_msat(100),
            Some(lock),
        )
        .unwrap()
    };
    let hash = build(terms(None).into());
    let locked = build(point_terms(&[83; 32]).into());
    let bytes = locked.commitment_bytes();
    assert_eq!(bytes[presence_offset()], 3);
    assert_eq!(
        &bytes[presence_offset() + 1..presence_offset() + 1 + POINT_TERMS_BYTES],
        point_terms(&[83; 32]).to_bytes().as_slice()
    );
    assert_eq!(
        bytes.len(),
        hash.commitment_bytes().len() + POINT_TERMS_BYTES - TIMED_TERMS_BYTES
    );
    assert_ne!(locked.id(), hash.id());
    assert_ne!(
        locked.id(),
        build(point_terms(&[84; 32]).into()).id(),
        "another point is another spend"
    );

    let decoded = Proposal::from_commitment_bytes(&bytes).unwrap();
    assert_eq!(decoded, locked);
    assert_eq!(decoded.commitment_bytes(), bytes);
    let terms = decoded.lock().unwrap().terms();
    assert_eq!(terms.point(), Some(&point_terms(&[83; 32])));
    assert!(terms.hash().is_none() && terms.tx().is_none());
    assert!(terms.hash_only().is_err());
    assert_eq!(decoded.branches().len(), 2);
    assert!(hash.lock().unwrap().terms().point().is_none());

    for n in 0..bytes.len() {
        assert!(
            Proposal::from_commitment_bytes(&bytes[..n]).is_err(),
            "prefix {n}"
        );
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Proposal::from_commitment_bytes(&trailing).is_err());
    let mut crossed = hash.commitment_bytes();
    crossed[presence_offset()] = 3;
    assert!(Proposal::from_commitment_bytes(&crossed).is_err());
    for kind in [1, 2] {
        let mut crossed = bytes.clone();
        crossed[presence_offset()] = kind;
        assert!(Proposal::from_commitment_bytes(&crossed).is_err(), "{kind}");
    }
    let mut invalid = bytes;
    invalid[presence_offset() + 1 + 41..presence_offset() + 1 + 41 + 33].fill(0);
    assert!(Proposal::from_commitment_bytes(&invalid).is_err());
}

#[test]
fn a_secret_pays_the_terms_of_its_own_kind_and_no_other() {
    let secret = [83; 32];
    let hash = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        licash::spend::lock_hash(&secret),
    )
    .unwrap();
    let on = point_terms(&secret);
    let (hash, on) = (LockTerms::from(hash), LockTerms::from(on));
    assert!(hash.pays(&secret) && on.pays(&secret));
    // The hash is no scalar of the point, nor the scalar a preimage of the hash.
    let image = licash::spend::lock_hash(&secret);
    assert!(!hash.pays(&image) && !on.pays(&image));
    assert!(!on.pays(&[84; 32]) && !hash.pays(&[84; 32]));
    // A hash lock of the point's own bytes is not paid by its scalar.
    let of_point = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        licash::spend::lock_hash(&scalar_point(&secret).x_only()),
    )
    .unwrap();
    assert!(!LockTerms::from(of_point).pays(&secret));
    // A point lock refuses the scalars no point has: zero and the order.
    assert!(!on.pays(&[0; 32]));
    assert!(!on.pays(&[0xff; 32]));
    let tx = LockTerms::from(tx_terms());
    assert!(!tx.pays(&secret) && !tx.pays(&[0; 32]));
}
