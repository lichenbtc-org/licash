use k256::Scalar;
use licash::Msat;
use licash::{
    address::{index, Address, Ephemeral, OwnerKeys, ScanKey, ADDRESS_BYTES, REFUND_INDEX},
    claim::Branch,
    crypto::{self, Point},
    note::{Derivation, HoldRoot, IssuerKeys, Message},
    spend::{ChainProfile, Output, Proposal, TimedLock, TimedTerms},
};

fn keys(seed: u8) -> OwnerKeys {
    OwnerKeys::from_seed(&[seed; 32]).unwrap()
}

/// The identity of a note of `owner`'s, which a spend names as an input.
fn note(owner: &OwnerKeys, msat: u64, position: usize) -> Message {
    Ephemeral::random()
        .derive(
            &owner.address(),
            Msat::from_msat(msat),
            Branch::Pay,
            position,
        )
        .unwrap()
        .message()
        .clone()
}

fn out(
    keys: &IssuerKeys,
    e: &Ephemeral,
    to: &OwnerKeys,
    msat: u64,
    branch: Branch,
    position: usize,
) -> Output {
    Output::from_derivation(
        keys.keyset(),
        &e.derive(&to.address(), Msat::from_msat(msat), branch, position)
            .unwrap(),
    )
    .unwrap()
}

/// Alice pays Bob 6,000 of her 8,000 (outputs 4,000 and 2,000 to Bob at
/// positions 0 and 2, change 1,900 to herself at position 1, a fee of 100),
/// refundable to her as 7,900 under a lock with the same fee.
fn payment(keys: &IssuerKeys, alice: &OwnerKeys, bob: &OwnerKeys) -> (Ephemeral, Proposal) {
    let inputs = vec![note(alice, 8_000, 0)];
    let e = Ephemeral::random();
    let terms = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [1; 32],
        1_000,
        3,
        [2; 32],
    )
    .unwrap();
    let lock = TimedLock::new(
        terms,
        vec![out(keys, &e, alice, 7_900, Branch::Refund, 0)],
        Msat::from_msat(100),
    )
    .unwrap();
    let outputs = vec![
        out(keys, &e, bob, 4_000, Branch::Pay, 0),
        out(keys, &e, alice, 1_900, Branch::Pay, 1),
        out(keys, &e, bob, 2_000, Branch::Pay, 2),
    ];
    let proposal = Proposal::new(
        keys.keyset(),
        inputs,
        e.public(),
        outputs,
        Msat::from_msat(100),
        Some(lock),
    )
    .unwrap();
    (e, proposal)
}

/// What `scan` finds of `proposal`, from the proposal alone.
fn found(keys: &IssuerKeys, scan: &ScanKey, proposal: &Proposal) -> Vec<(Branch, u32, Msat)> {
    scan.receive(keys.keyset(), proposal)
        .unwrap()
        .into_iter()
        .map(|r| (r.branch, r.position, r.derivation.amount()))
        .collect()
}

#[test]
fn payer_and_recipient_derive_the_same_receipt_secret_and_outputs() {
    let bob = keys(2);
    let e = Ephemeral::random();
    assert_eq!(
        e.shared(&bob.address()).unwrap(),
        bob.scan_key().shared(&e.public()).unwrap()
    );
    let paid = e
        .derive(&bob.address(), Msat::sats(4), Branch::Pay, 3)
        .unwrap();
    let seen = bob
        .scan_key()
        .derive(&e.public(), Msat::sats(4), Branch::Pay, 3)
        .unwrap();
    assert_eq!(paid.message(), seen.message());
    assert_eq!(paid.blinding(), seen.blinding());
    assert_eq!(paid.opening().s, seen.opening().s);
}

#[test]
fn the_receipt_secret_is_the_tagged_x_coordinate_of_the_shared_point() {
    let e = Ephemeral::from_scalar(Scalar::from(5u64)).unwrap();
    let scan = Scalar::from(7u64);
    let shared = Point::from_projective(&crypto::generator_mul(&Scalar::from(35u64)));
    let expected = crypto::tagged_hash("licash/ecdh", &[&shared.x_only()]);
    let address = ScanKey::new(scan, keys(1).address().spend(), keys(1).address().hold())
        .unwrap()
        .address();
    assert_eq!(e.shared(&address).unwrap(), expected);
}

#[test]
fn each_party_recognizes_exactly_its_outputs_in_both_branches() {
    let (alice, bob, carol) = (keys(1), keys(2), keys(3));
    let issuer = IssuerKeys::random();
    let (_, proposal) = payment(&issuer, &alice, &bob);
    assert_eq!(
        found(&issuer, bob.scan_key(), &proposal),
        vec![
            (Branch::Pay, 0, Msat::from_msat(4_000)),
            (Branch::Pay, 2, Msat::from_msat(2_000))
        ]
    );
    assert_eq!(
        found(&issuer, alice.scan_key(), &proposal),
        vec![
            (Branch::Pay, 1, Msat::from_msat(1_900)),
            (Branch::Refund, 0, Msat::from_msat(7_900))
        ]
    );
    assert!(found(&issuer, carol.scan_key(), &proposal).is_empty());
    // The keyset it is read under must be the hub's.
    assert!(found(&IssuerKeys::random(), bob.scan_key(), &proposal).is_empty());
    // The amount is the one the output's mask says, and it is the output's
    // commitment that must match: a wrong mask is an output not received,
    // whether it moves the amount a little or out of a note's range.
    let lock = proposal.lock().unwrap().clone();
    for flip in [1u64, 1 << 62] {
        let mut outputs = proposal.outputs().to_vec();
        let first = outputs[0];
        outputs[0] = Output::new(first.commitment(), first.masked_amount() ^ flip).unwrap();
        let remasked = Proposal::new(
            issuer.keyset(),
            proposal.inputs().to_vec(),
            proposal.ephemeral(),
            outputs,
            proposal.fee(),
            Some(lock.clone()),
        )
        .unwrap();
        assert_eq!(
            found(&issuer, bob.scan_key(), &remasked),
            vec![(Branch::Pay, 2, Msat::from_msat(2_000))]
        );
    }
    // The mask is the shared secret's: `v XOR` the first 8 bytes of the
    // tagged hash of the secret and the output's index.
    let received = bob.scan_key().receive(issuer.keyset(), &proposal).unwrap();
    let shared = bob.scan_key().shared(&proposal.ephemeral()).unwrap();
    let hash = crypto::tagged_hash("licash/value/amount", &[&shared, &0u32.to_be_bytes()]);
    assert_eq!(
        proposal.outputs()[0].masked_amount(),
        4_000 ^ u64::from_be_bytes(hash[..8].try_into().unwrap())
    );
    assert_eq!(
        licash::note::mask_amount(&shared, 0, proposal.outputs()[0].masked_amount()),
        received[0].derivation.amount().msat()
    );
}

#[test]
fn an_output_at_another_position_or_branch_is_not_recognized() {
    let (alice, bob) = (keys(1), keys(2));
    let issuer = IssuerKeys::random();
    let inputs = vec![note(&alice, 8_000, 0)];
    let e = Ephemeral::random();
    let build = |e: &Ephemeral, outputs| {
        Proposal::new(
            issuer.keyset(),
            inputs.clone(),
            e.public(),
            outputs,
            Msat::ZERO,
            None,
        )
        .unwrap()
    };
    // Derived for position 1 and for the refund branch, placed at position 0
    // and 1 of the payment branch.
    let proposal = build(
        &e,
        vec![
            out(&issuer, &e, &bob, 4_000, Branch::Pay, 1),
            out(&issuer, &e, &bob, 4_000, Branch::Refund, 1),
        ],
    );
    assert!(found(&issuer, bob.scan_key(), &proposal).is_empty());
    // Under another ephemeral key nothing is recognized either.
    let other = Ephemeral::random();
    let proposal = Proposal::new(
        issuer.keyset(),
        inputs.clone(),
        e.public(),
        vec![
            out(&issuer, &other, &bob, 4_000, Branch::Pay, 0),
            out(&issuer, &other, &bob, 4_000, Branch::Pay, 1),
        ],
        Msat::ZERO,
        None,
    )
    .unwrap();
    assert!(found(&issuer, bob.scan_key(), &proposal).is_empty());
}

#[test]
fn received_outputs_open_spend_and_hold_under_the_owner_keys() {
    let (alice, bob) = (keys(1), keys(2));
    let issuer = IssuerKeys::random();
    let (_, proposal) = payment(&issuer, &alice, &bob);
    let received = bob.scan_key().receive(issuer.keyset(), &proposal).unwrap();
    assert_eq!(received.len(), 2);
    for received in received {
        let d = &received.derivation;
        let owner = d.ownership().owner_secret(bob.spend_secret()).unwrap();
        assert_eq!(&crypto::x_only_pub(&owner), d.message().owner());
        d.ownership()
            .verify(&bob.address().spend(), d.message())
            .unwrap();
        let hold = d.hold_key(bob.hold_root()).unwrap().to_scalar().unwrap();
        assert_eq!(&crypto::x_only_pub(&hold), d.message().hold());
        assert!(d.hold_key(alice.hold_root()).is_err());
        assert!(d
            .ownership()
            .owner_secret(alice.spend_secret())
            .is_ok_and(|s| { &crypto::x_only_pub(&s) != d.message().owner() }));
    }
}

#[test]
fn derivation_indices_put_refunds_in_their_own_space() {
    assert_eq!(index(Branch::Pay, 0).unwrap(), 0);
    assert_eq!(index(Branch::Pay, 7).unwrap(), 7);
    assert_eq!(index(Branch::Refund, 0).unwrap(), REFUND_INDEX);
    assert_eq!(index(Branch::Refund, 7).unwrap(), REFUND_INDEX + 7);
    assert!(index(Branch::Pay, REFUND_INDEX as usize).is_err());
    assert!(index(Branch::Refund, REFUND_INDEX as usize).is_err());
    // The same as deriving at the index directly.
    let bob = keys(2);
    let e = Ephemeral::random();
    let direct = Derivation::derive(
        Msat::sats(4),
        bob.address().spend(),
        bob.address().hold(),
        &e.shared(&bob.address()).unwrap(),
        REFUND_INDEX + 2,
    )
    .unwrap();
    let derived = e
        .derive(&bob.address(), Msat::sats(4), Branch::Refund, 2)
        .unwrap();
    assert_eq!(direct.message(), derived.message());
}

#[test]
fn seeds_give_distinct_deterministic_keys() {
    let a = keys(1).address();
    assert_eq!(a, keys(1).address());
    assert_ne!(a, keys(2).address());
    assert_ne!(a.spend(), a.scan());
    assert_ne!(a.spend(), a.hold());
    assert_ne!(a.scan(), a.hold());
    assert_eq!(a.hold(), HoldRoot::from_seed(&[1; 32]).unwrap().public());
    assert_eq!(
        crypto::x_only_pub(keys(1).spend_secret()),
        a.spend().x_only()
    );
    assert_eq!(format!("{:?}", keys(1)), "OwnerKeys(..)");
    assert_eq!(format!("{:?}", keys(1).scan_key()), "ScanKey(..)");
}

#[test]
fn addresses_roundtrip_and_refuse_malformed_keys() {
    let a = keys(1).address();
    let bytes = a.to_bytes();
    assert_eq!(bytes.len(), ADDRESS_BYTES);
    assert_eq!(Address::from_bytes(&bytes).unwrap(), a);
    assert!(Address::from_bytes(&bytes[..ADDRESS_BYTES - 1]).is_err());
    assert!(Address::from_bytes(&[bytes.as_slice(), &[0]].concat()).is_err());
    for key in 0..3 {
        for bad in [[0u8; 33], [255; 33]] {
            let mut b = bytes;
            b[33 * key..33 * (key + 1)].copy_from_slice(&bad);
            assert!(Address::from_bytes(&b).is_err());
        }
    }
    let json = serde_json::to_string(&a).unwrap();
    assert_eq!(json, format!("\"{}\"", hex::encode(bytes)));
    assert_eq!(serde_json::from_str::<Address>(&json).unwrap(), a);
    let bin = bincode::serialize(&a).unwrap();
    assert_eq!(bincode::deserialize::<Address>(&bin).unwrap(), a);
    let mut b = bytes;
    b[0] = 0x05;
    assert!(serde_json::from_str::<Address>(&format!("\"{}\"", hex::encode(b))).is_err());
}

#[test]
fn zero_secrets_are_refused() {
    assert!(Ephemeral::from_scalar(Scalar::ZERO).is_err());
    let hold = HoldRoot::from_seed(&[1; 32]).unwrap();
    assert!(OwnerKeys::from_parts(Scalar::ZERO, Scalar::ONE, hold.clone()).is_err());
    assert!(OwnerKeys::from_parts(Scalar::ONE, Scalar::ZERO, hold).is_err());
}
