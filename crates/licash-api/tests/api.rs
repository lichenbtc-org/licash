use licash::{
    address::{index, Ephemeral, OwnerKeys},
    amount::Msat,
    authorization::{Authorization, PreparedGrant, SignedProposal},
    claim::Branch,
    crypto::{schnorr_sign, tagged_hash, Signature},
    note::{Derivation, IssuerKeys, Keyset, Note},
    source::Certificate,
    spend::{
        lock_hash, ChainProfile, FundedOutput, Output, Proposal, ProposalId, SpendWitness,
        TimedLock, TimedTerms,
    },
    value::{public_prove, public_verify, PublicProof},
};
use licash_api::{
    rate, Code, ContractRange, Contracts, Fee, Fees, Hex, Info, Inquire, Inquired, Issued, Lock,
    LockState, Locked, Locks, Offer, Offered, Payment, Pinned, Problem, Refund, RefundReleased,
    Release, Released, Settle, Settled, SpendFee,
};
use serde::{de::DeserializeOwned, Serialize};

fn json<T: Serialize + DeserializeOwned>(value: &T) -> T {
    serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
}

/// The public fee of each branch of the fixture's spends.
const FEE: Msat = Msat::from_msat(200);

/// The context and index the fixture's input is issued under.
const MINT_CTX: [u8; 32] = [0xAB; 32];

struct Fixture {
    keys: IssuerKeys,
    keyset: Keyset,
    owner: OwnerKeys,
    input: (Note, Derivation),
    proposal: Proposal,
    outputs: Vec<Derivation>,
    witness: SpendWitness,
}

/// The note of `d`, issued in public as a hub's mint does.
fn note(keys: &IssuerKeys, d: &Derivation) -> Note {
    let issued = keys
        .value()
        .issue(&MINT_CTX, 0, &d.commitment(keys.keyset()))
        .unwrap();
    Note::new(keys.keyset(), d.opening(), MINT_CTX, 0, issued).unwrap()
}

fn fixture() -> Fixture {
    let keys = IssuerKeys::random();
    let keyset = keys.keyset().clone();
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let d = Ephemeral::random()
        .derive(&owner.address(), Msat::sats(8), Branch::Pay, 0)
        .unwrap();
    let input = (note(&keys, &d), d);
    let e = Ephemeral::random();
    let outputs: Vec<_> = (0..2)
        .map(|i| {
            e.derive(&owner.address(), Msat::from_msat(3_900), Branch::Pay, i)
                .unwrap()
        })
        .collect();
    let proposal = Proposal::new(
        &keyset,
        vec![input.0.message().clone()],
        e.public(),
        outputs
            .iter()
            .map(|d| Output::from_derivation(&keyset, d).unwrap())
            .collect(),
        FEE,
        None,
    )
    .unwrap();
    let witness = SpendWitness::prove(
        &keyset,
        &proposal,
        &[input.0.to_value().unwrap()],
        &outputs
            .iter()
            .map(|d| d.opening().clone())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    Fixture {
        keys,
        keyset,
        owner,
        input,
        proposal,
        outputs,
        witness,
    }
}

#[test]
fn bodies_carry_the_canonical_bytes_through_json() {
    let f = fixture();
    let lookup = |id: &[u8; 32]| (id == f.keyset.id()).then_some(&f.keyset);

    let fees = Fees {
        spend: SpendFee {
            base: Msat::sats(1),
        },
        ..Fees::default()
    };
    let info = json(&Info::new(
        std::slice::from_ref(&f.keyset),
        f.owner.address(),
        fees,
        None,
    ));
    assert_eq!(info.keysets().unwrap(), vec![f.keyset.clone()]);
    assert_eq!(info.address, f.owner.address());
    assert_eq!(info.fees, fees);

    let offer = json(&Offer::new(&f.proposal, &f.witness));
    let (proposal, witness) = offer.decode(lookup).unwrap();
    assert_eq!(proposal.id(), f.proposal.id());
    assert_eq!(witness, f.witness);
    // The hub verifies the witness it is sent; it need not keep it.
    witness.verify(f.keys.value(), &proposal).unwrap();
    assert_eq!(offer.holds().unwrap(), None);
    assert!(!serde_json::to_string(&offer).unwrap().contains("holds"));
    // Signed by its inputs' hold keys: one signature each, kept as made.
    let holds = vec![licash::crypto::Signature([5; 64])];
    let held = json(&Offer::held(&f.proposal, &f.witness, &holds));
    assert_eq!(held.holds().unwrap(), Some(holds));
    assert!(held.decode(lookup).is_ok());
    let mut short = held.clone();
    short.holds.as_mut().unwrap()[0].0.pop();
    assert_eq!(short.holds().unwrap_err().code, Code::Invalid);
    // Not one for each input.
    let mut more = held.clone();
    more.holds.as_mut().unwrap().push(Hex(vec![0; 64]));
    assert_eq!(more.decode(lookup).unwrap_err().code, Code::Invalid);

    let prepared = PreparedGrant::new(&f.keys, &f.proposal).unwrap();
    let grant = prepared.offer();
    assert_eq!(
        json(&Offered::new(&grant).unwrap()).decode().unwrap(),
        grant
    );

    let secret = f
        .input
        .1
        .ownership()
        .owner_secret(f.owner.spend_secret())
        .unwrap();
    let signed = SignedProposal::sign(
        &f.keyset,
        f.proposal.clone(),
        Authorization::Granted(Box::new(grant)),
        &[secret],
    )
    .unwrap();
    let (back, decoded) = json(&Release::new(&signed, &f.witness))
        .decode(lookup)
        .unwrap();
    assert_eq!(back.to_bytes(), signed.to_bytes());
    assert_eq!(decoded, f.witness);
    let unlock = prepared.release(&f.keyset, &signed).unwrap();
    assert_eq!(json(&Released::new(&unlock)).decode().unwrap(), unlock);

    // The payee's view of it: no witness, the grant's unlock.
    let payment = json(&Payment::new("http://hub.example", &signed, &unlock));
    assert_eq!(payment.hub, "http://hub.example");
    let (paid, paid_unlock) = payment.decode(lookup).unwrap();
    assert_eq!(paid.to_bytes(), signed.to_bytes());
    assert_eq!(paid_unlock, unlock);
    let mut wrong = payment.clone();
    wrong.unlock = Hex(vec![0; 32]);
    assert_eq!(wrong.decode(lookup).unwrap_err().code, Code::Invalid);
    let none = |_: &[u8; 32]| None;
    assert_eq!(payment.decode(none).unwrap_err().code, Code::UnknownKeyset);
    let fields = serde_json::to_value(&payment).unwrap();
    let mut keys: Vec<_> = fields.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["hub", "keyset", "signed", "unlock"]);

    // The payee opens the output it derived to a note issued under the
    // grant's seal.
    let paid = signed
        .open_granted_output(&f.keyset, 0, &f.outputs[0], &unlock)
        .unwrap();
    assert_eq!(paid.amount(), Msat::from_msat(3_900));

    let note = f.input.0.message().clone();
    let signature = Signature([3; 64]);
    let asked = json(&Inquire::new(
        &[1; 32],
        1_700_000_000,
        &[(note.clone(), signature)],
    ));
    let (keyset, at, notes) = asked.decode().unwrap();
    assert_eq!((keyset, at), ([1; 32], 1_700_000_000));
    assert!(notes == vec![(note, signature)]);
}

#[test]
fn an_inquiry_asks_of_whole_notes_and_a_bounded_number() {
    let f = fixture();
    let ask = |notes: usize, signature: usize| Inquire {
        keyset: Hex(vec![1; 32]),
        at: 1,
        notes: vec![
            Inquired {
                note: Hex(f.input.0.message().to_bytes().to_vec()),
                signature: Hex(vec![2; signature]),
            };
            notes
        ],
    };
    let most = licash::inquiry::MAX_NOTES;
    assert_eq!(ask(most, 64).decode().unwrap().2.len(), most);
    for refused in [ask(most + 1, 64), ask(1, 63)] {
        assert_eq!(refused.decode().err().map(|p| p.code), Some(Code::Invalid));
    }
}

#[test]
fn malformed_and_foreign_bodies_are_problems() {
    let f = fixture();
    let none = |_: &[u8; 32]| None;
    assert_eq!(
        Offer::new(&f.proposal, &f.witness)
            .decode(none)
            .unwrap_err()
            .code,
        Code::UnknownKeyset
    );
    let lookup = |id: &[u8; 32]| (id == f.keyset.id()).then_some(&f.keyset);
    let mut offer = Offer::new(&f.proposal, &f.witness);
    offer.proposal.0.pop();
    assert_eq!(offer.decode(lookup).unwrap_err().code, Code::Invalid);
    // A witness is the length its proposal's shape says.
    let mut offer = Offer::new(&f.proposal, &f.witness);
    offer.witness.0.pop();
    assert_eq!(offer.decode(lookup).unwrap_err().code, Code::Invalid);
    let short = Released {
        unlock: Hex(vec![0; 31]),
    };
    assert_eq!(short.decode().unwrap_err().code, Code::Invalid);
    let release = Release {
        keyset: Hex(vec![0; 31]),
        signed: Hex(vec![]),
        witness: Hex(vec![]),
    };
    assert_eq!(release.decode(lookup).unwrap_err().code, Code::Invalid);
}

#[test]
fn problems_and_their_statuses_are_the_wire_contract() {
    let problem = Problem::new(Code::Spent, "an input is already spent");
    assert_eq!(
        serde_json::to_string(&problem).unwrap(),
        r#"{"code":"spent","message":"an input is already spent"}"#
    );
    assert_eq!(json(&problem), problem);
    for (code, name, status) in [
        (Code::Invalid, "invalid", 400),
        (Code::UnknownKeyset, "unknown_keyset", 404),
        (Code::UnknownOffer, "unknown_offer", 404),
        (Code::NotIssued, "not_issued", 404),
        (Code::Timed, "timed", 409),
        (Code::Spent, "spent", 409),
        (Code::Reissued, "reissued", 409),
        (Code::Fee, "fee", 409),
        (Code::UnknownLock, "unknown_lock", 404),
        (Code::NotALock, "not_a_lock", 409),
        (Code::Checkpoint, "checkpoint", 409),
        (Code::Timing, "timing", 409),
        (Code::Preimage, "preimage", 409),
        (Code::Settled, "settled", 409),
        (Code::LockExpired, "lock_expired", 409),
        (Code::Unexpired, "unexpired", 409),
        (Code::Activated, "activated", 409),
        (Code::Unavailable, "unavailable", 503),
        (Code::Forward, "forward", 409),
        (Code::Declined, "declined", 409),
    ] {
        assert_eq!(serde_json::to_string(&code).unwrap(), format!("\"{name}\""));
        assert_eq!(code.status(), status);
    }
    // The unlinking codes are gone: a hub of an older build says them, and
    // they read as a refusal of a later version.
    for gone in ["unlinked", "expired"] {
        let code: Code = serde_json::from_str(&format!("\"{gone}\"")).unwrap();
        assert_eq!(code, Code::Unknown);
    }
    assert_eq!(licash_api::OFFER, "/v1/offer");
    let id = ProposalId::from_bytes([0xab; 32]);
    let path = licash_api::lock_state(&id);
    assert_eq!(path, format!("/v1/lock/{}", "ab".repeat(32)));
    assert_eq!(licash_api::lock_id(&path[9..]).unwrap(), id);
    assert_eq!(licash_api::lock_id("ab").unwrap_err().code, Code::Invalid);
    assert_eq!(licash_api::lock_id("zz").unwrap_err().code, Code::Invalid);
    // Info and fees of a hub that predates locks.
    let fees: Fees = serde_json::from_str(r#"{"spend":{"base_msat":1}}"#).unwrap();
    assert_eq!(
        (fees.lock, fees.refund),
        (SpendFee::default(), SpendFee::default())
    );
    // A fee of a hub counting whole satoshis is not read as millisatoshis.
    assert!(serde_json::from_str::<Fees>(r#"{"spend":{"base":1}}"#).is_err());
    assert_eq!(format!("{:?}", Hex(vec![1, 2])), "Hex(2 bytes)");
}

#[test]
fn fees_compare_and_combine_each_with_its_like() {
    let fee = |base| SpendFee {
        base: Msat::from_msat(base),
    };
    let m = Msat::from_msat;
    let agreed = Fees {
        spend: fee(1),
        lock: fee(1),
        refund: fee(1),
        output_msat: m(100),
    };
    assert!(!agreed.above(&agreed));
    assert!(!Fees::default().above(&agreed));
    // One raised is above, whatever else went down.
    for raised in [
        Fees {
            spend: fee(2),
            ..Fees::default()
        },
        Fees {
            lock: fee(2),
            ..Fees::default()
        },
        Fees {
            refund: fee(2),
            ..Fees::default()
        },
        Fees {
            output_msat: m(101),
            ..Fees::default()
        },
    ] {
        assert!(raised.above(&agreed), "{raised:?}");
        assert!(!raised.most(&agreed).above(&raised.most(&agreed)));
        assert!(!agreed.above(&raised.most(&agreed)));
        assert!(!raised.above(&raised.most(&agreed)));
        assert!(!raised.least(&agreed).above(&agreed));
        assert!(!raised.least(&agreed).above(&raised));
    }
    let other = Fees {
        spend: fee(0),
        lock: fee(3),
        refund: fee(1),
        output_msat: Msat::ZERO,
    };
    assert_eq!(
        agreed.least(&other),
        Fees {
            spend: fee(0),
            lock: fee(1),
            refund: fee(1),
            output_msat: Msat::ZERO,
        }
    );
    assert_eq!(
        agreed.most(&other),
        Fees {
            spend: fee(1),
            lock: fee(3),
            refund: fee(1),
            output_msat: m(100),
        }
    );
}

#[test]
fn a_fee_is_flat_in_millisatoshis_and_on_the_outputs_made() {
    let m = Msat::from_msat;
    let fee = |base| SpendFee { base: m(base) };
    let fees = Fees {
        spend: fee(100),
        lock: fee(200),
        refund: fee(300),
        output_msat: m(100),
    };
    let spend = fees.spending();
    // The base, and each output a branch makes adds its own: nothing of
    // what the notes are worth, which the hub never sees.
    assert_eq!(spend.due(0), m(100));
    assert_eq!(spend.due(4), m(500));
    // Each branch of a lock its own base, the same on outputs.
    assert_eq!(fees.locking().due(5), m(700));
    assert_eq!(fees.refunding().due(5), m(800));
    // No part on the outputs made is the base alone.
    let plain = Fees {
        output_msat: Msat::ZERO,
        ..fees
    };
    assert_eq!(plain.spending().due(64), m(100));
    assert_eq!(
        Fees {
            output_msat: Msat::MAX,
            ..fees
        }
        .spending()
        .due(usize::MAX),
        Msat::MAX
    );
    // At least what a hub asks to keep a payment.
    assert_eq!(spend.at_least(m(1_000)).due(1), m(1_000));
    assert_eq!(spend.at_least(m(10)).due(1), m(200));

    // One that charges none on outputs says nothing of it.
    let old: Fees = serde_json::from_str(r#"{"spend":{"base_msat":1}}"#).unwrap();
    assert_eq!(old.output_msat, Msat::ZERO);
    assert!(!serde_json::to_string(&plain).unwrap().contains("output"));
    let said = serde_json::to_string(&fees).unwrap();
    assert!(said.contains(r#""output_msat":100"#), "{said}");
    assert!(said.contains(r#""base_msat":100"#), "{said}");
    assert!(!said.contains("ppm"), "{said}");
    assert_eq!(serde_json::from_str::<Fees>(&said).unwrap(), fees);
}

/// What a swap provider, a Lightning gateway or a deposit charges is on an
/// amount its charger sees: a base and parts per million, unlike the hub's
/// flat fee on a spend ([`SpendFee`]).
#[test]
fn a_fee_on_an_amount_its_charger_sees_is_a_base_and_parts_per_million() {
    let m = Msat::from_msat;
    let fee = Fee {
        base: m(100),
        ppm: 100,
    };
    // 100 ppm of 10 sat is 1 msat, rounded up to the millisatoshi.
    assert_eq!(fee.due(Msat::sats(10)), m(101));
    assert_eq!(fee.due(m(10_001)), m(102));
    assert_eq!(fee.due(m(1)), m(101));
    assert_eq!(fee.due_sat(10_000), Some(2));
    assert_eq!(fee.due_sat(u64::MAX), None);
    let total = m(1_000_000);
    let most = fee.most_within(total).unwrap();
    assert!(most + fee.due(most) <= total);
    assert!(most + m(1) + fee.due(most + m(1)) > total);
    assert_eq!(fee.most_within(m(99)), None);
    assert_eq!(
        serde_json::to_value(fee).unwrap(),
        serde_json::json!({"base_msat": 100, "ppm": 100})
    );
}

#[test]
fn a_hubs_locks_tell_the_least_depth_of_a_transaction_lock_only_if_it_has_one() {
    let old = r#"{"checkpoint":"00","height":10,"window":50,"reaction":2,"min_depth":3,"max_headers":1000}"#;
    let locks: Locks = serde_json::from_str(old).unwrap();
    assert_eq!(locks.tx_min_depth, None);
    assert_eq!(locks.tx_depth(), 3);
    assert_eq!(json(&locks), locks);
    assert!(!serde_json::to_string(&locks)
        .unwrap()
        .contains("tx_min_depth"));
    let told = Locks {
        tx_min_depth: Some(6),
        ..locks.clone()
    };
    assert_eq!(json(&told), told);
    assert!(serde_json::to_string(&told)
        .unwrap()
        .contains(r#""tx_min_depth":6"#));
    assert_eq!(told.tx_depth(), 6);
    let none = Locks {
        min_depth: 0,
        ..locks
    };
    assert_eq!(none.tx_depth(), 1);
}

#[test]
fn lock_bodies_carry_a_lock_and_its_settlement() {
    let f = fixture();
    let lookup = |id: &[u8; 32]| (id == f.keyset.id()).then_some(&f.keyset);
    let preimage = [7; 32];
    let terms = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [3; 32],
        100,
        1,
        lock_hash(&preimage),
    )
    .unwrap();
    let secret = f
        .input
        .1
        .ownership()
        .owner_secret(f.owner.spend_secret())
        .unwrap();
    // A lock of the fixture's outputs, refunding to a fresh output, each
    // branch paying the public fee.
    let lock = || {
        let back = Ephemeral::random()
            .derive(
                &f.owner.address(),
                Msat::from_msat(7_800),
                Branch::Refund,
                0,
            )
            .unwrap();
        let refund = vec![Output::from_derivation(&f.keyset, &back).unwrap()];
        let proposal = Proposal::new(
            &f.keyset,
            vec![f.input.0.message().clone()],
            f.proposal.ephemeral(),
            f.proposal.outputs().to_vec(),
            FEE,
            Some(TimedLock::new(terms.clone(), refund, FEE).unwrap()),
        )
        .unwrap();
        let openings: Vec<_> = (f.outputs.iter().chain([&back]))
            .map(|d| d.opening().clone())
            .collect();
        let witness = SpendWitness::prove(
            &f.keyset,
            &proposal,
            &[f.input.0.to_value().unwrap()],
            &openings,
        )
        .unwrap();
        let signed =
            SignedProposal::sign(&f.keyset, proposal, Authorization::Plain, &[secret]).unwrap();
        (signed, witness)
    };
    let (signed, witness) = lock();
    // A plain spend pays no one through a payment.
    let plain = Payment::new("h", &signed, &[0; 32]);
    assert_eq!(plain.decode(lookup).unwrap_err().code, Code::Invalid);
    let (decoded, decoded_witness) = json(&Lock::new(&signed, &witness)).decode(lookup).unwrap();
    assert_eq!(decoded.to_bytes(), signed.to_bytes());
    assert_eq!(decoded_witness, witness);
    // Both of its branches are witnessed.
    decoded_witness
        .verify(f.keys.value(), decoded.proposal())
        .unwrap();
    // A witness of another proposal's shape is refused.
    let mut short = Lock::new(&signed, &witness);
    short.witness.0.truncate(short.witness.0.len() - 96);
    assert_eq!(short.decode(lookup).unwrap_err().code, Code::Invalid);

    let certificate = Certificate::attest(&f.keys, &signed).unwrap();
    let locked = json(&Locked::new(&certificate));
    let checked = locked.decode(&f.keyset, &signed).unwrap();
    assert_eq!(checked.to_bytes(), certificate.to_bytes());
    // Another lock's certificate is refused.
    let foreign = Certificate::attest(&f.keys, &lock().0).unwrap();
    let wrong = Locked::new(&foreign).decode(&f.keyset, &signed);
    assert_eq!(wrong.unwrap_err().code, Code::Invalid);

    let id = signed.proposal().id();
    let open = LockState::new(signed.proposal(), &certificate, None, None);
    let view = json(&open).decode(lookup).unwrap();
    assert_eq!(view.proposal.id(), id);
    assert_eq!((view.settled, view.preimage), (None, None));
    // Its payer's signatures, as its hub kept them, prove it with its
    // certificate; none from an older hub, and others are refused.
    assert!(view.signatures.is_none());
    assert!(serde_json::to_value(&open)
        .unwrap()
        .get("signatures")
        .is_none());
    let kept = licash::authorization::SignedProposal::plain_signatures(&signed.to_bytes()).unwrap();
    assert_eq!(kept, signed.signatures());
    let proven = open.clone().with_signatures(&kept);
    let view = json(&proven).decode(lookup).unwrap();
    assert_eq!(view.signatures.as_deref(), Some(signed.signatures()));
    let forged = open
        .clone()
        .with_signatures(&[licash::crypto::Signature([1; 64])]);
    assert_eq!(forged.decode(lookup).unwrap_err().code, Code::Invalid);
    let paid = LockState::new(
        signed.proposal(),
        &certificate,
        Some(Settled::Pay),
        Some(preimage),
    );
    let view = json(&paid).decode(lookup).unwrap();
    assert_eq!(
        (view.settled, view.preimage),
        (Some(Settled::Pay), Some(preimage))
    );
    let lying = LockState::new(signed.proposal(), &certificate, None, Some([8; 32]));
    assert_eq!(lying.decode(lookup).unwrap_err().code, Code::Invalid);
    let swapped = LockState::new(signed.proposal(), &foreign, None, None);
    assert_eq!(swapped.decode(lookup).unwrap_err().code, Code::Invalid);
    let plain = LockState::new(&f.proposal, &foreign, None, None);
    assert_eq!(plain.decode(lookup).unwrap_err().code, Code::Invalid);
    let none = |_: &[u8; 32]| None;
    assert_eq!(open.decode(none).unwrap_err().code, Code::UnknownKeyset);
    assert_eq!(
        serde_json::to_value(&paid).unwrap()["settled"],
        serde_json::json!("pay")
    );

    assert_eq!(
        json(&Settle::new(&id, &preimage)).decode().unwrap(),
        (id, preimage)
    );
    assert_eq!(json(&Refund::new(&id)).decode().unwrap(), id);
    let short = Settle {
        lock: Hex(vec![0; 32]),
        preimage: Hex(vec![0; 31]),
    };
    assert_eq!(short.decode().unwrap_err().code, Code::Invalid);

    // The hub issues each output of a branch under the lock's id, at the
    // index its position has; a payee makes a note of its opening.
    let id = *signed.proposal().id().as_bytes();
    let issuances: Vec<_> = signed
        .proposal()
        .outputs()
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let at = index(Branch::Pay, i).unwrap();
            f.keys.value().issue(&id, at, &o.commitment()).unwrap()
        })
        .collect();
    let decoded = json(&Issued::new(&issuances)).decode().unwrap();
    assert_eq!(decoded, issuances);
    for (i, (issuance, d)) in decoded.iter().zip(&f.outputs).enumerate() {
        let at = index(Branch::Pay, i).unwrap();
        Note::new(&f.keyset, d.opening(), id, at, *issuance).unwrap();
    }
    let mut broken = Issued::new(&issuances);
    broken.issuances[0].0.pop();
    assert_eq!(broken.decode().unwrap_err().code, Code::Invalid);
}

#[test]
fn swap_bodies_name_hubs_by_address_and_locks_by_id() {
    use licash_api::swaps::{self, Hub, Request, State, Swap};

    let (hub_a, hub_b) = (
        OwnerKeys::from_seed(&[1; 32]).unwrap(),
        OwnerKeys::from_seed(&[2; 32]).unwrap(),
    );
    let (provider, client) = (
        OwnerKeys::from_seed(&[3; 32]).unwrap(),
        OwnerKeys::from_seed(&[4; 32]).unwrap(),
    );
    let info = swaps::Info {
        address: provider.address(),
        fee: Fee {
            base: Msat::sats(1),
            ppm: 1000,
        },
        min: Msat::sats(100),
        max: Msat::sats(50_000),
        margin: 12,
        hubs: vec![
            Hub {
                address: hub_a.address(),
                max: Msat::sats(20_000),
                margin: Some(40),
                takes: None,
                pinned: None,
            },
            Hub {
                address: hub_b.address(),
                max: Msat::ZERO,
                margin: None,
                takes: None,
                pinned: None,
            },
        ],
        nostr: None,
        chain: None,
        lightning: None,
        donations: None,
        receive: None,
        deposits: None,
        features: Vec::new(),
    };
    assert_eq!(json(&info), info);
    let at_a = info.hub(&hub_a.address()).unwrap();
    assert_eq!((at_a.max, info.margin_at(at_a)), (Msat::sats(20_000), 40));
    // A hub with no margin of its own, as an older provider lists it.
    assert_eq!(info.margin_at(info.hub(&hub_b.address()).unwrap()), 12);
    assert!(info.hub(&client.address()).is_none());
    let text = serde_json::to_string(&info).unwrap();
    assert!(!text.contains("nostr"), "{text}");
    assert_eq!(text.matches("margin").count(), 2, "{text}");

    let id = ProposalId::from_bytes([0xcd; 32]);
    let request = Request::new(
        &hub_a.address(),
        &id,
        &hub_b.address(),
        &client.address(),
        Msat::sats(5000),
    );
    assert_eq!(json(&request), request);
    assert_eq!(request.lock().unwrap(), id);
    let short = Request {
        lock: Hex(vec![1; 31]),
        ..request
    };
    assert_eq!(short.lock().unwrap_err().code, Code::Invalid);

    // A hash swap names no tweak, as a request of a build before them; a
    // point swap names a nonzero scalar.
    let plain = Request::new(
        &hub_a.address(),
        &id,
        &hub_b.address(),
        &client.address(),
        Msat::sats(5000),
    );
    assert_eq!(plain.tweak().unwrap(), None);
    assert!(!serde_json::to_string(&plain).unwrap().contains("tweak"));
    let old: Request = serde_json::from_str(&serde_json::to_string(&plain).unwrap()).unwrap();
    assert_eq!(old, plain);
    let scalar = licash::crypto::ScalarBytes([7; 32]);
    let tweaked = plain.clone().tweaked(&scalar);
    assert_eq!(json(&tweaked), tweaked);
    assert_eq!(tweaked.tweak().unwrap(), Some(scalar));
    for bad in [vec![0; 32], vec![0xff; 32], vec![7; 31]] {
        let bad = Request {
            tweak: Some(Hex(bad)),
            ..plain.clone()
        };
        assert_eq!(bad.tweak().unwrap_err().code, Code::Invalid);
    }
    assert_eq!(swaps::FEATURE_POINT_SWAPS, licash_api::FEATURE_POINT_LOCKS);

    // A swap paid by one lock names no parts, as a request of a build
    // before them; one paid by several lists the others, a point lock's
    // part with the scalar it exceeds the first's by.
    assert!(plain.parts.is_empty());
    assert!(!serde_json::to_string(&plain).unwrap().contains("parts"));
    let second = ProposalId::from_bytes([0xce; 32]);
    let third = ProposalId::from_bytes([0xcf; 32]);
    let split = plain
        .clone()
        .with_part(swaps::Part::new(&hub_b.address(), &second))
        .with_part(swaps::Part::new(&client.address(), &third).tweaked(&scalar));
    assert_eq!(json(&split), split);
    let all = split.all_parts().unwrap();
    let locks: Vec<_> = all.iter().map(|p| p.lock().unwrap()).collect();
    assert_eq!(locks, [id, second, third]);
    assert_eq!(all[0].from, hub_a.address());
    assert_eq!(all[2].tweak().unwrap(), Some(scalar));
    assert_eq!(all[1].tweak().unwrap(), None);
    assert_eq!(plain.all_parts().unwrap().len(), 1);
    let mut bad = split.clone();
    bad.parts[0].lock = Hex(vec![1; 31]);
    assert_eq!(bad.all_parts().unwrap_err().code, Code::Invalid);
    let mut bad = split.clone();
    bad.parts[1].tweak = Some(Hex(vec![0; 32]));
    assert_eq!(bad.all_parts().unwrap_err().code, Code::Invalid);
    let many = Request {
        parts: vec![swaps::Part::new(&hub_b.address(), &second); swaps::MAX_PARTS],
        ..plain.clone()
    };
    assert_eq!(many.all_parts().unwrap_err().code, Code::Invalid);
    assert_eq!(swaps::FEATURE_PARTS, "parts");

    let swap = Swap {
        id: Hex(id.as_bytes().to_vec()),
        state: State::Locked,
        amount: Msat::sats(5000),
        lock: Some(Hex(vec![0xef; 32])),
        expiry: 140,
        reason: None,
    };
    assert_eq!(json(&swap), swap);
    assert_eq!(
        swap.lock().unwrap(),
        Some(ProposalId::from_bytes([0xef; 32]))
    );
    assert!(serde_json::to_string(&swap)
        .unwrap()
        .contains(r#""state":"locked""#));
    let path = swaps::swap_state(&id);
    assert_eq!(path, format!("/v1/swaps/{}", "cd".repeat(32)));
    assert_eq!(licash_api::lock_id(&path[10..]).unwrap(), id);
    assert_eq!(
        (swaps::SWAPS, swaps::SWAPS_INFO),
        ("/v1/swaps", "/v1/swaps/info")
    );
}

#[test]
fn payout_bodies_name_their_fields_on_the_wire() {
    use licash_api::{
        swaps::{self, Chain, ChainRequest, ChainSwap, State},
        Funding,
    };
    use serde_json::json;

    let terms = Chain {
        fee: Fee {
            base: Msat::sats(1),
            ppm: 2000,
        },
        miner: 300,
        rate: 1500,
        min: 10_000,
        max: 1_000_000,
        margin: 36,
    };
    assert_eq!(json(&terms), terms);
    assert_eq!(
        serde_json::to_value(terms).unwrap(),
        json!({"fee": {"base_msat": 1_000, "ppm": 2000}, "miner": 300, "rate": 1500,
               "min": 10_000, "max": 1_000_000, "margin": 36})
    );
    assert_eq!(terms.pays(100_000), Msat::sats(100_000 + 201 + 300));

    let hub = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let id = ProposalId::from_bytes([0xcd; 32]);
    let request = ChainRequest::new(&hub.address(), &id, [0xab; 32], 20_000);
    assert_eq!(json(&request), request);
    assert_eq!(
        (request.lock().unwrap(), request.claim().unwrap()),
        (id, [0xab; 32])
    );
    let value = serde_json::to_value(&request).unwrap();
    let mut names: Vec<&String> = value.as_object().unwrap().keys().collect();
    names.sort();
    assert_eq!(names, ["claim", "from", "lock", "value"]);
    assert_eq!(value["claim"], json!("ab".repeat(32)));
    // Paid by several locks: the request's own first, the others listed.
    let second = ProposalId::from_bytes([0xce; 32]);
    let other = OwnerKeys::from_seed(&[2; 32]).unwrap();
    let split = request
        .clone()
        .with_part(swaps::Part::new(&other.address(), &second));
    assert_eq!(json(&split), split);
    let locks: Vec<_> = split
        .all_parts()
        .unwrap()
        .iter()
        .map(|p| p.lock().unwrap())
        .collect();
    assert_eq!(locks, [id, second]);
    assert_eq!(request.all_parts().unwrap().len(), 1);
    let many = ChainRequest {
        parts: vec![swaps::Part::new(&other.address(), &second); swaps::MAX_PARTS],
        ..request.clone()
    };
    assert_eq!(many.all_parts().unwrap_err().code, Code::Invalid);
    // Paying a silent payment address: its scan key blinded, 33 bytes.
    let silent = request.clone().with_scan([0x02; 33]);
    assert_eq!(json(&silent), silent);
    assert_eq!(silent.scan().unwrap(), Some([0x02; 33]));
    assert_eq!(
        serde_json::to_value(&silent).unwrap()["scan"],
        json!("02".repeat(33))
    );
    assert_eq!(request.scan().unwrap(), None);
    let short = ChainRequest {
        scan: Some(Hex(vec![2; 32])),
        ..request.clone()
    };
    assert!(short.scan().is_err());

    let answer = ChainSwap {
        id: Hex(id.as_bytes().to_vec()),
        state: State::Locked,
        value: 20_000,
        refund: Hex(vec![0xef; 32]),
        timeout: 400,
        funding: Some(Funding {
            txid: "11".repeat(32),
            vout: 1,
            height: 350,
        }),
        txid: None,
        reason: None,
        share: None,
    };
    assert_eq!(json(&answer), answer);
    assert_eq!(answer.refund().unwrap(), [0xef; 32]);
    assert_eq!(
        serde_json::to_value(&answer).unwrap(),
        json!({"id": "cd".repeat(32), "state": "locked", "value": 20_000,
               "refund": "ef".repeat(32), "timeout": 400,
               "funding": {"txid": "11".repeat(32), "vout": 1, "height": 350}})
    );
    // Not funded yet: no funding at all, which reads back as none.
    let waiting = ChainSwap {
        funding: None,
        state: State::Accepted,
        ..answer
    };
    let text = serde_json::to_string(&waiting).unwrap();
    assert!(
        !text.contains("funding") && !text.contains("reason"),
        "{text}"
    );
    assert_eq!(json(&waiting), waiting);
    // Broadcast, not confirmed: its transaction alone, which a provider
    // before it never says.
    let broadcast = ChainSwap {
        txid: Some("22".repeat(32)),
        ..waiting.clone()
    };
    let value = serde_json::to_value(&broadcast).unwrap();
    assert_eq!(value["txid"], json!("22".repeat(32)));
    assert_eq!(json(&broadcast), broadcast);
    let shared = ChainSwap {
        share: Some(swaps::Share {
            point: Hex(vec![3; 33]),
            e: Hex(vec![4; 32]),
            s: Hex(vec![5; 32]),
        }),
        ..broadcast.clone()
    };
    assert_eq!(
        serde_json::to_value(&shared).unwrap()["share"],
        json!({"point": "03".repeat(33), "e": "04".repeat(32), "s": "05".repeat(32)})
    );
    assert_eq!(json(&shared), shared);
    let mut old = value;
    old.as_object_mut().unwrap().remove("txid");
    let old: ChainSwap = serde_json::from_value(old).unwrap();
    assert_eq!(old, waiting);
    assert_eq!(
        (swaps::CHAIN_SWAPS, swaps::chain_swap_state(&id)),
        (
            "/v1/swaps/chain",
            format!("/v1/swaps/chain/{}", "cd".repeat(32))
        )
    );
    // A provider paying out nothing on Bitcoin says nothing of it, and an
    // old one's info reads as such.
    let info: swaps::Info = serde_json::from_value(json!({
        "address": hub.address(), "fee": {"base_msat": 0, "ppm": 0}, "min_msat": 1,
        "max_msat": 2, "margin": 12, "hubs": []
    }))
    .unwrap();
    assert_eq!(info.chain, None);
    assert!(!serde_json::to_string(&info).unwrap().contains("chain"));
}

#[test]
fn lightning_payment_bodies_name_their_fields_on_the_wire() {
    use licash_api::swaps::{self, Lightning, LightningRequest, LightningSwap, State};
    use serde_json::json;

    let hub = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let id = ProposalId::from_bytes([0xcd; 32]);
    let request = LightningRequest::new(&hub.address(), &id, "lnbcrt1...");
    assert_eq!(json(&request), request);
    assert_eq!(request.lock().unwrap(), id);
    let value = serde_json::to_value(&request).unwrap();
    let mut names: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    names.sort();
    assert_eq!(names, ["from", "lock", "request"]);
    let second = ProposalId::from_bytes([0xce; 32]);
    let other = OwnerKeys::from_seed(&[2; 32]).unwrap();
    let split = request
        .clone()
        .with_part(swaps::Part::new(&other.address(), &second));
    assert_eq!(json(&split), split);
    assert_eq!(split.all_parts().unwrap().len(), 2);
    assert_eq!(request.all_parts().unwrap().len(), 1);
    let mut bad = split.clone();
    bad.parts[0].lock = Hex(vec![1; 31]);
    assert_eq!(bad.all_parts().unwrap_err().code, Code::Invalid);

    // Paying: no preimage yet, and nothing said of one.
    let paying = LightningSwap {
        id: Hex(id.as_bytes().to_vec()),
        state: State::Accepted,
        amount: Msat::sats(10_001),
        preimage: None,
        reason: None,
    };
    assert_eq!(
        serde_json::to_value(&paying).unwrap(),
        json!({"id": "cd".repeat(32), "state": "accepted", "amount_msat": 10_001_000})
    );
    assert_eq!(json(&paying), paying);
    assert_eq!(paying.preimage().unwrap(), None);
    let paid = LightningSwap {
        state: State::Paid,
        preimage: Some(Hex(vec![0xef; 32])),
        ..paying
    };
    assert_eq!(
        serde_json::to_value(&paid).unwrap()["preimage"],
        json!("ef".repeat(32))
    );
    assert_eq!(json(&paid), paid);
    assert_eq!(paid.preimage().unwrap(), Some([0xef; 32]));
    assert_eq!(
        (swaps::LIGHTNING_SWAPS, swaps::lightning_swap_state(&id)),
        (
            "/v1/swaps/lightning",
            format!("/v1/swaps/lightning/{}", "cd".repeat(32))
        )
    );

    // The lock pays the invoice in whole satoshis, rounded up, and the fee
    // on them.
    let terms = Lightning {
        node: "02".repeat(33),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 5000,
        },
        max: Msat::sats(100_000),
        slack: 12,
        notes: Vec::new(),
    };
    // Exact to the millisatoshi: the invoice's amount, 2 sat and 5,000 ppm.
    let m = Msat::from_msat;
    assert_eq!(terms.pays(m(10_000_000)), Msat::sats(10_000 + 2 + 50));
    assert_eq!(terms.pays(m(10_000_001)), m(10_000_001 + 2_000 + 50_001));

    // A provider paying nothing over Lightning says nothing of it, and an
    // older one's info reads as such.
    let info: swaps::Info = serde_json::from_value(json!({
        "address": hub.address(), "fee": {"base_msat": 0, "ppm": 0}, "min_msat": 1,
        "max_msat": 2, "margin": 12, "hubs": []
    }))
    .unwrap();
    assert_eq!(info.lightning, None);
    assert!(!serde_json::to_string(&info).unwrap().contains("lightning"));
    let offering = swaps::Info {
        lightning: Some(terms.clone()),
        ..info
    };
    let value = serde_json::to_value(&offering).unwrap();
    assert_eq!(
        value["lightning"],
        json!({"node": "02".repeat(33), "fee": {"base_msat": 2_000, "ppm": 5000},
               "max_msat": 100_000_000, "slack": 12})
    );
    assert_eq!(json(&offering), offering);

    // The nodes it pays in notes, named only if any: an older wallet reads
    // the rest as before.
    let notes = swaps::Notes {
        node: "03".repeat(33),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 5000,
        },
        blocks: 65,
        hubs: vec![hub.address()],
    };
    let invoice = Msat::from_msat(10_000_500);
    assert_eq!(notes.pays(invoice), terms.pays(invoice));
    let paying = Lightning {
        notes: vec![notes],
        ..terms
    };
    let value = serde_json::to_value(&paying).unwrap();
    assert_eq!(
        value["notes"],
        json!([{"node": "03".repeat(33), "fee": {"base_msat": 2_000, "ppm": 5000}, "blocks": 65,
                "hubs": [hub.address()]}])
    );
    assert_eq!(json(&paying), paying);
    assert_eq!(swaps::LIGHTNING_QUOTE, "/v1/swaps/lightning-quote");
    let quoted = swaps::LightningQuoted {
        amount: Msat::from_msat(10_052_503),
        fee: Msat::from_msat(52_003),
        notes: true,
    };
    assert_eq!(
        serde_json::to_value(&quoted).unwrap(),
        json!({"amount_msat": 10_052_503, "fee_msat": 52_003, "notes": true})
    );
}

#[test]
fn a_provider_taking_donations_says_where_payers_reach_it() {
    use licash_api::swaps;
    use serde_json::json;

    let hub = OwnerKeys::from_seed(&[1; 32]).unwrap();
    // As a provider taking none answers: none.
    let info: swaps::Info = serde_json::from_value(json!({
        "address": hub.address(), "fee": {"base_msat": 0, "ppm": 0}, "min_msat": 1,
        "max_msat": 2, "margin": 12, "hubs": []
    }))
    .unwrap();
    assert_eq!(info.donations, None);
    assert!(!serde_json::to_string(&info).unwrap().contains("donations"));
    let donating = swaps::Info {
        donations: Some(swaps::Donations {
            url: "https://swaps.example".into(),
            fee: Fee {
                base: Msat::sats(2),
                ppm: 5000,
            },
            min: Msat::sats(100),
            max: Msat::sats(1_000_000),
            names: None,
            name_fee: Msat::ZERO,
        }),
        ..info
    };
    let value = serde_json::to_value(&donating).unwrap();
    assert_eq!(
        value["donations"],
        json!({"url": "https://swaps.example", "fee": {"base_msat": 2_000, "ppm": 5000},
               "min_msat": 100_000, "max_msat": 1_000_000_000})
    );
    assert_eq!(json(&donating), donating);
    assert_eq!(
        swaps::donation_url("https://swaps.example/", "licash1abc"),
        "https://swaps.example/v1/lnurlp/licash1abc"
    );
    assert_eq!(
        (swaps::DONATE, swaps::DONATE_CALLBACK),
        ("/v1/lnurlp/{code}", "/v1/lnurlp/{code}/callback")
    );
}

#[test]
fn a_provider_says_the_domain_of_the_lightning_addresses_it_serves() {
    use licash_api::swaps;
    use serde_json::json;

    let donations = json!({"url": "https://swaps.example",
                           "fee": {"base_msat": 2_000, "ppm": 5000},
                           "min_msat": 100_000, "max_msat": 1_000_000_000});
    // As a provider of an older version answers: none.
    let older: swaps::Donations = serde_json::from_value(donations.clone()).unwrap();
    assert_eq!(older.names, None);
    assert_eq!(older.name_fee, Msat::ZERO);
    let serving = swaps::Donations {
        names: Some("swaps.example".into()),
        ..older.clone()
    };
    let mut expected = donations;
    expected["names"] = json!("swaps.example");
    assert_eq!(serde_json::to_value(&serving).unwrap(), expected);
    assert_eq!(
        serde_json::from_value::<swaps::Donations>(expected).unwrap(),
        serving
    );
    assert_eq!(
        (swaps::NAMES, swaps::NAMED, swaps::NAMED_CALLBACK),
        (
            "/v1/names",
            "/.well-known/lnurlp/{name}",
            "/.well-known/lnurlp/{name}/callback"
        )
    );
    // Names for a fee: said, and none where free, as before.
    let paid = swaps::Donations {
        name_fee: Msat::sats(1_000),
        ..serving.clone()
    };
    let value = serde_json::to_value(&paid).unwrap();
    assert_eq!(value["name_fee_msat"], json!(1_000_000));
    assert_eq!(json(&paid), paid);
    let asked = swaps::NameRequest {
        code: "licash1abc".into(),
        payment: None,
    };
    assert_eq!(
        serde_json::to_value(&asked).unwrap(),
        json!({"code": "licash1abc"})
    );
    let older: swaps::NameRequest = serde_json::from_value(json!({"code": "licash1abc"})).unwrap();
    assert_eq!(older.code, asked.code);
    assert!(older.payment.is_none());
    let named: swaps::Named = serde_json::from_value(json!({"name": "0123456789abcdef"})).unwrap();
    assert_eq!(named.name, "0123456789abcdef");
}

#[test]
fn a_provider_says_the_receipts_over_lightning_it_takes() {
    use licash_api::swaps;
    use serde_json::json;

    let hub = OwnerKeys::from_seed(&[1; 32]).unwrap();
    // As an older provider answers: none.
    let info: swaps::Info = serde_json::from_value(json!({
        "address": hub.address(), "fee": {"base_msat": 0, "ppm": 0}, "min_msat": 1,
        "max_msat": 2, "margin": 12, "hubs": []
    }))
    .unwrap();
    assert_eq!(info.receive, None);
    assert!(!serde_json::to_string(&info).unwrap().contains("receive"));
    let receives = swaps::Receives {
        fee: Fee {
            base: Msat::sats(2),
            ppm: 5000,
        },
        min: Msat::sats(100),
        max: Msat::sats(1_000_000),
    };
    let receiving = swaps::Info {
        receive: Some(receives),
        ..info
    };
    let value = serde_json::to_value(&receiving).unwrap();
    assert_eq!(
        value["receive"],
        json!({"fee": {"base_msat": 2_000, "ppm": 5000}, "min_msat": 100_000,
               "max_msat": 1_000_000_000})
    );
    assert_eq!(json(&receiving), receiving);
    // The invoice asks the amount and the fee on it.
    assert_eq!(receives.asks(Msat::sats(1_000)), Msat::sats(1_007));
    let request = swaps::ReceiveRequest {
        hub: hub.address(),
        address: hub.address(),
        amount: Msat::sats(1_000),
        hash: Hex(vec![7; 32]),
        memo: None,
        asks: None,
        description_hash: None,
    };
    assert_eq!(json(&request), request);
    let text = serde_json::to_string(&request).unwrap();
    assert!(!text.contains("memo") && !text.contains("asks") && !text.contains("description"));
    // Asking what the amount and the fee come to, or more, of a provider
    // naming the feature; committing to a description's hash, never with
    // a memo.
    assert_eq!(swaps::FEATURE_RECEIVE_EXACT, "receive-exact");
    assert_eq!(request.asks_under(&receives).unwrap(), Msat::sats(1_007));
    let asking = |asks| swaps::ReceiveRequest {
        asks: Some(asks),
        ..request.clone()
    };
    assert_eq!(
        asking(Msat::sats(1_009)).asks_under(&receives).unwrap(),
        Msat::sats(1_009)
    );
    assert!(asking(Msat::sats(1_006)).asks_under(&receives).is_err());
    let committing = swaps::ReceiveRequest {
        description_hash: Some(Hex(vec![9; 32])),
        ..asking(Msat::sats(1_009))
    };
    assert_eq!(json(&committing), committing);
    assert_eq!(
        committing.checked_description_hash().unwrap(),
        Some([9; 32])
    );
    assert_eq!(request.checked_description_hash().unwrap(), None);
    let both = swaps::ReceiveRequest {
        memo: Some("Lunch".into()),
        ..committing.clone()
    };
    assert!(both.checked_description_hash().is_err());
    assert_eq!(request.hash().unwrap(), [7; 32]);
    assert_eq!(request.checked_memo().unwrap(), None);
    let saying = |memo: &str| swaps::ReceiveRequest {
        memo: Some(memo.into()),
        ..request.clone()
    };
    assert_eq!(
        saying("Lunch").checked_memo().unwrap(),
        Some("Lunch".into())
    );
    assert!(saying(" Lunch").checked_memo().is_err());
    assert_eq!(
        swaps::receive_state(&[0xab; 32]),
        format!("/v1/swaps/receive/{}", "ab".repeat(32))
    );
    assert_eq!(
        (swaps::RECEIVES, swaps::RECEIVE_STATE),
        ("/v1/swaps/receive", "/v1/swaps/receive/{hash}")
    );
}

#[test]
fn a_provider_says_the_deposits_on_bitcoin_it_takes() {
    use licash_api::swaps;
    use serde_json::json;

    let hub = OwnerKeys::from_seed(&[1; 32]).unwrap();
    // As an older provider answers: none.
    let info: swaps::Info = serde_json::from_value(json!({
        "address": hub.address(), "fee": {"base_msat": 0, "ppm": 0}, "min_msat": 1,
        "max_msat": 10, "margin": 12, "hubs": []
    }))
    .unwrap();
    assert_eq!(info.deposits, None);
    assert!(!serde_json::to_string(&info).unwrap().contains("deposits"));
    let deposits = swaps::Deposits {
        fee: Fee {
            base: Msat::sats(2),
            ppm: 5000,
        },
        miner: 300,
        min: 10_000,
        max: 1_000_000,
        depth: 3,
        window: 12,
        timeout: 400,
    };
    let taking = swaps::Info {
        deposits: Some(deposits),
        ..info
    };
    let value = serde_json::to_value(&taking).unwrap();
    assert_eq!(
        value["deposits"],
        json!({"fee": {"base_msat": 2_000, "ppm": 5000}, "miner": 300, "min": 10_000,
               "max": 1_000_000, "depth": 3, "window": 12, "timeout": 400})
    );
    assert_eq!(json(&taking), taking);
    // The coin pays the amount, the fee on it and the claim's miners.
    assert_eq!(deposits.pays(20_000), 20_000 + 102 + 300);
    let request = swaps::DepositRequest {
        hub: hub.address(),
        address: hub.address(),
        amount: 20_000,
        hash: Hex(vec![7; 32]),
        refund: Hex(vec![8; 32]),
    };
    assert_eq!(json(&request), request);
    assert_eq!(
        (request.hash().unwrap(), request.refund().unwrap()),
        ([7; 32], [8; 32])
    );
    let short = swaps::DepositRequest {
        refund: Hex(vec![8; 31]),
        ..request
    };
    assert!(short.refund().is_err());
    assert_eq!(
        swaps::deposit_state(&[0xab; 32]),
        format!("/v1/swaps/deposit/{}", "ab".repeat(32))
    );
    assert_eq!(
        (swaps::DEPOSITS, swaps::DEPOSIT_STATE),
        ("/v1/swaps/deposit", "/v1/swaps/deposit/{hash}")
    );
}

#[test]
fn a_memo_is_its_words_one_space_apart_short_and_printable() {
    use licash_api::{memo, MAX_MEMO};
    assert_eq!(memo("  Lunch\n on\tFriday ").unwrap(), "Lunch on Friday");
    assert_eq!(memo("café ☕").unwrap(), "café ☕");
    let longest = "é".repeat(MAX_MEMO);
    assert_eq!(memo(&longest).unwrap(), longest);
    for refused in ["", " \n ", &"x".repeat(MAX_MEMO + 1), "a\u{7}b", "a\u{9f}b"] {
        assert_eq!(
            memo(refused).unwrap_err().code,
            Code::Invalid,
            "{refused:?}"
        );
    }
}

/// The fixture's outputs as a receipt asks for them: each with its public
/// amount and the proof that its commitment opens to it, under `FUNDED_CTX`.
const FUNDED_CTX: [u8; 32] = [5; 32];

fn funded(f: &Fixture) -> Vec<(FundedOutput, u64, PublicProof)> {
    (f.outputs.iter().enumerate())
        .map(|(i, d)| {
            let output = FundedOutput::from_opening(&f.keyset, d.opening()).unwrap();
            let proof = public_prove(f.keyset.value(), &FUNDED_CTX, i as u32, d.opening());
            (output, d.masked_amount(), proof)
        })
        .collect()
}

#[test]
fn a_receipts_outputs_name_their_amounts_with_the_proof_they_open_to_them() {
    use licash_api::{LockOutput, Receive};
    let f = fixture();
    let outputs = funded(&f);
    let receive = json(&Receive::new(
        f.keyset.id(),
        &Ephemeral::random().public(),
        &outputs,
        &[5; 32],
    ));
    let wire = serde_json::to_value(&receive).unwrap();
    let first = &wire["outputs"][0];
    assert_eq!(first["amount_msat"], 3_900);
    let mut fields: Vec<_> = first.as_object().unwrap().keys().cloned().collect();
    fields.sort();
    assert_eq!(fields, ["amount_msat", "commitment", "masked", "proof"]);
    assert!(!wire.to_string().contains("denomination"));
    let decoded = receive.outputs().unwrap();
    assert_eq!(decoded.len(), 2);
    for (i, ((output, masked, proof), (made, mask, _))) in decoded.iter().zip(&outputs).enumerate()
    {
        assert_eq!((output, masked), (made, mask));
        // What the hub checks before it issues the output in public.
        public_verify(
            f.keyset.value(),
            &FUNDED_CTX,
            i as u32,
            output.amount().msat(),
            &output.commitment(),
            proof,
        )
        .unwrap();
        // Not at another amount.
        assert!(public_verify(
            f.keyset.value(),
            &FUNDED_CTX,
            i as u32,
            output.amount().msat() + 1,
            &output.commitment(),
            proof,
        )
        .is_err());
    }
    // An amount past a note's range, a short proof or a bad point are
    // problems.
    let mut huge = receive.clone();
    huge.outputs[0].amount = Msat::MAX;
    assert_eq!(huge.outputs().unwrap_err().code, Code::Invalid);
    let mut short = receive.clone();
    short.outputs[1].proof.0.pop();
    assert_eq!(short.outputs().unwrap_err().code, Code::Invalid);
    let mut bad: LockOutput = receive.outputs[0].clone();
    bad.commitment = Hex(vec![0; 33]);
    assert_eq!(bad.decode().unwrap_err().code, Code::Invalid);
    // As many as a lock has inputs, at most.
    let mut many = receive.clone();
    many.outputs = vec![receive.outputs[0].clone(); licash::spend::MAX_INPUTS + 1];
    assert_eq!(many.outputs().unwrap_err().code, Code::Invalid);
}

#[test]
fn a_receipt_says_a_memo_only_if_asked_and_only_as_a_memo_is_made() {
    use licash_api::Receive;
    let f = fixture();
    let outputs = funded(&f);
    let ephemeral = Ephemeral::random().public();
    let receive = Receive::new(f.keyset.id(), &ephemeral, &outputs, &[5; 32]);
    // Without, the same bytes as before memos: a hub's stored receipts stay its own.
    let wire = serde_json::to_value(&receive).unwrap();
    assert!(wire.get("memo").is_none());
    let older: Receive = serde_json::from_value(wire).unwrap();
    assert_eq!(
        (older.memo.clone(), older.checked_memo().unwrap()),
        (None, None)
    );
    let said = receive.clone().with_memo(Some("Rent".into()));
    assert_eq!(json(&said).memo.as_deref(), Some("Rent"));
    assert_eq!(said.checked_memo().unwrap().as_deref(), Some("Rent"));
    for unmade in ["", " Rent", "Rent  due", "a\u{7}b"] {
        let unmade = receive.clone().with_memo(Some(unmade.into()));
        assert_eq!(unmade.checked_memo().unwrap_err().code, Code::Invalid);
    }
}

#[test]
fn an_exact_receipt_asks_its_total_and_commits_to_a_description_hash() {
    use licash_api::{receivable, Fee, Receive, MAX_RECEIVE_SURPLUS};
    let f = fixture();
    let outputs = funded(&f);
    let ephemeral = Ephemeral::random().public();
    let receive = Receive::new(f.keyset.id(), &ephemeral, &outputs, &[5; 32]);
    // Without, the same bytes as before: a hub's stored receipts stay its own.
    let wire = serde_json::to_value(&receive).unwrap();
    assert!(wire.get("msat").is_none() && wire.get("description_hash").is_none());
    let m = Msat::from_msat;
    let fee = Fee {
        base: Msat::sats(1),
        ppm: 100,
    };
    assert_eq!(receive.asks(Msat::sats(1_000), &fee).unwrap(), m(1_001_100));
    assert_eq!(receive.checked_description_hash().unwrap(), None);

    let exact = receive
        .clone()
        .with_lnurl(Some(m(1_002_999)), Some([9; 32]));
    assert_eq!(json(&exact), exact);
    assert_eq!(exact.asks(Msat::sats(1_000), &fee).unwrap(), m(1_002_999));
    assert_eq!(exact.checked_description_hash().unwrap(), Some([9; 32]));
    // Less than the notes and the fee, or more than a surplus beyond.
    for msat in [m(1_001_099), m(1_001_100) + MAX_RECEIVE_SURPLUS + m(1)] {
        let asked = receive.clone().with_lnurl(Some(msat), None);
        assert_eq!(
            asked.asks(Msat::sats(1_000), &fee).unwrap_err().code,
            Code::Invalid
        );
    }
    // A memo or a description hash, never both.
    let both = exact.with_memo(Some("Rent".into()));
    assert_eq!(
        both.checked_description_hash().unwrap_err().code,
        Code::Invalid
    );

    // The most notes a total pays: what is left is within a millisatoshi
    // or so, the fee rounding up.
    for msat in [3_000, 21_000, 21_999, 1_002_000, 1_002_999, 100_000_000_123] {
        let total = m(msat);
        let notes = receivable(total, &fee).unwrap();
        let least = notes + fee.due(notes);
        assert!(least <= total && total - least <= m(1), "{msat}");
        let more = notes + m(1);
        assert!(more + fee.due(more) > total, "{msat}");
    }
    // The fee takes it all.
    assert_eq!(receivable(Msat::sats(1), &fee), None);
    assert_eq!(receivable(m(999), &fee), None);
    assert_eq!(receivable(Msat::ZERO, &fee), None);
    assert_eq!(receivable(m(1_002), &fee), Some(m(1)));
}

#[test]
fn deposit_bodies_are_receipts_with_a_refund_key_and_a_payment() {
    use licash_api::{
        Deposit, DepositStatus, Depositing, Deposits, Funding, Receive, ReceiveState, ReceiveStatus,
    };
    let f = fixture();
    let outputs = funded(&f);
    let ephemeral = Ephemeral::random().public();
    let receive = Receive::new(f.keyset.id(), &ephemeral, &outputs, &[5; 32]);
    let deposit = Deposit {
        receive: receive.clone(),
        refund: Hex(vec![2; 32]),
        close: None,
    };
    // The receipt's fields, and the refund key beside them.
    let wire = serde_json::to_value(&deposit).unwrap();
    let mut fields: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    fields.sort();
    assert_eq!(fields, ["ephemeral", "hash", "keyset", "outputs", "refund"]);
    let back = json(&deposit);
    assert_eq!(back.receive.terms().unwrap(), receive.terms().unwrap());
    assert_eq!(back.receive.outputs().unwrap(), outputs);
    assert_eq!(back.refund, deposit.refund);

    let depositing = Depositing {
        address: "bcrt1p".into(),
        amount: 1_000,
        claim: Hex(vec![3; 32]),
        timeout: 300,
        fund_by: 150,
    };
    assert_eq!(json(&depositing), depositing);
    // Open and unpaid: no lock, no payment, on the wire too.
    let open = DepositStatus {
        status: ReceiveStatus {
            state: ReceiveState::Open,
            lock: None,
        },
        funding: None,
        request: None,
        terms: None,
    };
    assert_eq!(serde_json::to_string(&open).unwrap(), r#"{"state":"open"}"#);
    let locked = DepositStatus {
        status: ReceiveStatus {
            state: ReceiveState::Locked,
            lock: Some(Hex(vec![4; 32])),
        },
        funding: Some(Funding {
            txid: "ab".repeat(32),
            vout: 1,
            height: 120,
        }),
        request: None,
        terms: None,
    };
    assert_eq!(json(&locked), locked);
    // What was asked and answered, for a wallet finding it again.
    let found = DepositStatus {
        terms: Some(depositing.clone()),
        ..open.clone()
    };
    assert_eq!(json(&found), found);
    let deposits = Deposits {
        fee: Fee {
            base: Msat::sats(500),
            ppm: 1_000,
        },
        min: 10_000,
        max: 1_000_000,
        depth: 3,
        window: 144,
        timeout: 288,
        close_root: None,
    };
    assert_eq!(deposits.pays(100_000), Some(100_600));
    assert_eq!(deposits.pays(u64::MAX), None);
    // A hub's deposit root is hex in its info, and none is left out.
    assert!(serde_json::to_value(deposits)
        .unwrap()
        .get("close_root")
        .is_none());
    let rooted = Deposits {
        close_root: Some(licash_api::XOnly([7; 32])),
        ..deposits
    };
    assert_eq!(
        serde_json::to_value(rooted).unwrap()["close_root"],
        serde_json::json!("07".repeat(32))
    );
    assert_eq!(json(&rooted), rooted);
    let short: Result<Deposits, _> = serde_json::from_value(
        serde_json::json!({"fee": {"base_msat": 0, "ppm": 0}, "min": 1, "max": 2, "depth": 1,
                           "window": 1, "timeout": 1, "close_root": "0707"}),
    );
    assert!(short.is_err());
    let mut info = Info::new(
        std::slice::from_ref(&f.keyset),
        f.owner.address(),
        Fees::default(),
        None,
    );
    info.deposits = Some(deposits);
    assert_eq!(json(&info).deposits, Some(deposits));
}

/// A hub's info as one following signet would advertise it: two keysets,
/// a Nostr key, proved by `signer`'s spend key.
fn proved_info(owner: &OwnerKeys, signer: &OwnerKeys) -> Info {
    let keysets: Vec<Keyset> = (0..2)
        .map(|i| IssuerKeys::from_seed(&[7; 32], i).keyset().clone())
        .collect();
    let mut info = Info::new(&keysets, owner.address(), Fees::default(), None);
    info.nostr = Some(hex::encode([9; 32]));
    let identity = info.identity(ChainProfile::Core30Signet).unwrap();
    let signature = schnorr_sign(signer.spend_secret(), &identity).unwrap();
    info.proof = Some(Hex(signature.0.to_vec()));
    info
}

#[test]
fn a_hub_proves_its_identity_and_nothing_else() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let other = OwnerKeys::from_seed(&[2; 32]).unwrap();
    let signet = ChainProfile::Core30Signet;
    let info = json(&proved_info(&owner, &owner));
    assert_eq!(info.proved(signet), Ok(true));

    // What it signs, field by field, in fixed widths.
    let keysets = info.keysets().unwrap();
    let mut parts: Vec<&[u8]> = Vec::new();
    let address = owner.address().to_bytes();
    let count = 2u32.to_be_bytes();
    parts.extend([&[3u8][..], &address, &[1], &[9; 32], &count]);
    parts.extend(keysets.iter().map(|k| k.id().as_slice()));
    let restated = tagged_hash("licash/hub/identity/v1", &parts);
    assert_eq!(info.identity(signet).unwrap(), restated);
    let mut anonymous = info.clone();
    anonymous.nostr = None;
    let mut parts: Vec<&[u8]> = Vec::new();
    parts.extend([&[3u8][..], &address, &[0], &[0; 32], &count]);
    parts.extend(keysets.iter().map(|k| k.id().as_slice()));
    let restated = tagged_hash("licash/hub/identity/v1", &parts);
    assert_eq!(anonymous.identity(signet).unwrap(), restated);

    // None: proves nothing, refuses nothing.
    let mut unproved = info.clone();
    unproved.proof = None;
    assert_eq!(unproved.proved(signet), Ok(false));
    assert!(!serde_json::to_string(&unproved).unwrap().contains("proof"));

    let refused = |changed: Info, what: &str| {
        let problem = changed.proved(signet).expect_err(what);
        assert_eq!(problem.code, Code::Invalid, "{what}");
    };
    refused(proved_info(&owner, &other), "signed by another key");
    for network in [ChainProfile::Core30DefaultRegtest, ChainProfile::Mutinynet] {
        let problem = info.proved(network).expect_err("another network");
        assert_eq!(problem.code, Code::Invalid);
    }
    let mut changed = info.clone();
    changed.address = other.address();
    refused(changed, "another address");
    let mut changed = info.clone();
    changed.nostr = Some(hex::encode([8; 32]));
    refused(changed, "another Nostr key");
    refused(anonymous, "no Nostr key");
    let mut changed = info.clone();
    changed.keysets.pop();
    refused(changed, "a keyset removed");
    let mut changed = info.clone();
    changed.keysets.reverse();
    refused(changed, "the keysets reordered");
    let mut changed = info.clone();
    let third = IssuerKeys::from_seed(&[7; 32], 2);
    changed.keysets.push(Hex(third.keyset().to_bytes()));
    refused(changed, "a keyset added");
    let mut changed = info.clone();
    changed.proof.as_mut().unwrap().0[10] ^= 1;
    refused(changed, "a byte of the signature");
    let mut changed = info.clone();
    changed.proof.as_mut().unwrap().0.pop();
    refused(changed, "63 bytes");
    let mut changed = info.clone();
    changed.nostr = Some("not hex".into());
    refused(changed, "a Nostr key not in hex");

    // What it does not sign may change.
    let mut changed = info.clone();
    changed.relays = vec!["wss://relay.example".into()];
    changed.fees.spend = SpendFee {
        base: Msat::sats(5),
    };
    assert_eq!(changed.proved(signet), Ok(true));
}

/// What a provider relays of a hub's keysets is the hub's own word: it
/// verifies under the hub's key as the hub's info does, and not once
/// anything it signs is changed, whoever changed it.
#[test]
fn a_hubs_pinned_keysets_carry_its_proof_whoever_relays_them() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let other = OwnerKeys::from_seed(&[2; 32]).unwrap();
    let signet = ChainProfile::Core30Signet;
    let info = proved_info(&owner, &owner);
    let pinned = Pinned::of(&info).unwrap().expect("a proof");
    let ids: Vec<[u8; 32]> = info.keysets().unwrap().iter().map(|k| *k.id()).collect();
    assert_eq!(pinned.ids().unwrap(), ids);
    assert_eq!(pinned.nostr, info.nostr);
    assert_eq!(json(&pinned), pinned);
    assert_eq!(pinned.verify(&owner.address(), signet), Ok(()));

    // An info without a proof pins nothing.
    let mut unproved = info.clone();
    unproved.proof = None;
    assert_eq!(Pinned::of(&unproved).unwrap(), None);

    let refused = |changed: &Pinned, address: &licash::address::Address, what: &str| {
        let problem = changed.verify(address, signet).expect_err(what);
        assert_eq!(problem.code, Code::Invalid, "{what}");
    };
    refused(&pinned, &other.address(), "another hub's address");
    assert!(pinned
        .verify(&owner.address(), ChainProfile::Mutinynet)
        .is_err());
    let mut changed = pinned.clone();
    changed.keysets.pop();
    refused(&changed, &owner.address(), "a keyset left out");
    let mut changed = pinned.clone();
    changed.keysets.push(Hex(vec![5; 32]));
    refused(&changed, &owner.address(), "a keyset added");
    let mut changed = pinned.clone();
    changed.nostr = None;
    refused(&changed, &owner.address(), "the Nostr key left out");
    let mut changed = pinned.clone();
    changed.keysets[0].0.pop();
    refused(&changed, &owner.address(), "an id of 31 bytes");
    let mut changed = pinned.clone();
    changed.keysets = vec![Hex(vec![5; 32]); licash_api::MAX_PINNED + 1];
    refused(&changed, &owner.address(), "too many keysets");
}

/// A provider's hub names the keysets it pinned only if it says so: an
/// older provider's, without them, reads, and one without sends none.
#[test]
fn a_providers_hub_without_pinned_keysets_reads_and_sends_none() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let older = serde_json::json!({"address": owner.address(), "max_msat": 0});
    let hub: licash_api::swaps::Hub = serde_json::from_value(older).unwrap();
    assert_eq!(hub.pinned, None);
    assert!(serde_json::to_value(&hub).unwrap().get("pinned").is_none());

    let info = proved_info(&owner, &owner);
    let pinning = licash_api::swaps::Hub {
        pinned: Pinned::of(&info).unwrap(),
        ..hub
    };
    assert_eq!(json(&pinning), pinning);
}

#[test]
fn a_hubs_urls_are_left_out_when_none_and_are_not_its_identity() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let signet = ChainProfile::Core30Signet;
    let info = proved_info(&owner, &owner);
    assert!(info.urls.is_empty());
    // None: not sent, and an older hub's info, without them, reads.
    let sent = serde_json::to_value(&info).unwrap();
    assert!(sent.get("urls").is_none(), "{sent}");
    assert!(json(&info).urls.is_empty());

    let mut named = info.clone();
    named.urls = vec![
        "https://hub.example".into(),
        format!("http://{}.onion", "a".repeat(56)),
    ];
    assert_eq!(json(&named).urls, named.urls);
    // Changing them leaves its proof standing: they prove nothing.
    assert_eq!(named.identity(signet), info.identity(signet));
    assert_eq!(named.proved(signet), Ok(true));
}

/// The range a hub's info sends to choose a contract's terms in.
const RANGE: &str = r#"{"min_cap":131071,"max_cap":134217727,"min_blocks":432,"max_blocks":26280,"per_coin":4294967295,"reserve":20000,"fee":3000,"ppm_year":10000,"ppm_year_funded":0}"#;

/// What a hub says of its room for a new contract: one saying nothing of
/// it reads as having room. It is full, whatever it lends; it lends none
/// but what rounds a holder's part up to a cap (below 512 sat), and only
/// a contract its holder funds opens there.
#[test]
fn a_hubs_room_for_a_contract_is_unknown_and_open_unless_it_says() {
    use licash_api::Room;
    let sent = format!(r#"{{"mock":false,"range":{RANGE}}}"#);
    let read: Contracts = serde_json::from_str(&sent).unwrap();
    assert_eq!((read.funds, read.full), (None, false));
    assert_eq!(read.room(), Room::Open);
    // Nothing of it sent while unknown and not full.
    assert_eq!(serde_json::to_string(&read).unwrap(), sent);

    let full = Contracts { full: true, ..read };
    assert_eq!(json(&full), full);
    assert_eq!(full.room(), Room::Full);
    // Full, whatever it lends.
    let both = Contracts {
        funds: Some(131_071),
        ..full
    };
    assert_eq!(both.room(), Room::Full);

    let lends = |funds| Contracts {
        funds: Some(funds),
        ..read
    };
    assert_eq!(json(&lends(0)), lends(0));
    assert_eq!(lends(0).room(), Room::Unfunded);
    assert_eq!(lends(511).room(), Room::Unfunded);
    // Any more is room: a holder funds the rest of her cap.
    assert_eq!(lends(512).room(), Room::Open);
    assert_eq!(lends(131_071).room(), Room::Open);
    assert_eq!(Room::of(false, None), Room::Open);
}

/// A hub says the windows of a recovery without it, which each hub
/// chooses; one before they chose them says none, and its info reads.
#[test]
fn a_hubs_recovery_windows_are_said_or_unknown() {
    let sent = format!(r#"{{"mock":false,"range":{RANGE}}}"#);
    let read: Contracts = serde_json::from_str(&sent).unwrap();
    assert_eq!(read.windows, None);
    assert_eq!(serde_json::to_string(&read).unwrap(), sent);
    // Bitcoin's network's by default: a day to respond, contest, assert
    // and answer in, two to challenge in, six days in all.
    let windows = licash_api::ContractWindows {
        response: 144,
        contest: 144,
        assert: 144,
        challenge: 288,
        answer: 144,
    };
    assert_eq!(windows.exit_blocks(), 864);
    let said = Contracts {
        windows: Some(windows),
        ..read
    };
    assert_eq!(json(&said), said);
    let sent = serde_json::to_value(said).unwrap();
    assert_eq!(sent["windows"]["challenge"], 288, "{sent}");
    let most = licash_api::ContractWindows {
        response: u32::MAX,
        ..windows
    };
    assert_eq!(most.exit_blocks(), u32::MAX);
}

#[test]
fn a_hubs_contract_range_is_required_and_prices_the_hubs_part_by_the_year() {
    // Without one, a hub's contracts unread: it offers no terms.
    let fixed = r#"{"cap":131071,"price":23000,"reserve":20000,"blocks":1000,"mock":false}"#;
    assert!(serde_json::from_str::<Contracts>(fixed).is_err());

    let range = ContractRange {
        min_cap: 131_071,
        max_cap: 134_217_727,
        min_blocks: 432,
        max_blocks: 26_280,
        per_coin: 2,
        reserve: 20_000,
        fee: 3_000,
        ppm_year: 10_000,
        ppm_year_funded: 0,
        year_blocks: licash_api::YEAR_BLOCKS,
        own_setup_fee: None,
    };
    let offered = Contracts {
        mock: false,
        range,
        funds: Some(0),
        full: false,
        windows: None,
    };
    assert_eq!(json(&offered), offered);

    // 1% a year: 16 777 215 sat for half a year, 83 886 sat of interest
    // over her reserve and the fixed fee, rounded down.
    let fee = range.fee(16_777_215, 26_280, 0);
    assert_eq!(
        (fee.opening, fee.interest, fee.interest_funded),
        (3_000, 83_886, 0)
    );
    assert_eq!(range.price(16_777_215, 26_280, 0), 106_886);
    // Half of it hers: interest on the hub's half only, none on hers.
    let fee = range.fee(16_777_215, 26_280, 8_388_607);
    assert_eq!((fee.interest, fee.interest_funded), (41_943, 0));
    assert_eq!(range.price(16_777_215, 26_280, 8_388_607), 64_943);
    // Unless the hub charges for hers too; never more than the cap hers.
    let funded = ContractRange {
        ppm_year_funded: 2_000,
        ..range
    };
    assert_eq!(
        funded.fee(16_777_215, 26_280, 8_388_607).interest_funded,
        8_388
    );
    assert_eq!(funded.fee(131_071, 1_000, u32::MAX).interest, 0);
    assert_eq!(
        rate(10_000, u32::MAX, u32::MAX, licash_api::YEAR_BLOCKS),
        3_509_654_502_496
    );

    // Its caps: any within its bounds, 131 071 the least, whose payout's
    // rest is none or an output of 512 sat at least.
    assert!(range.allows_cap(131_071) && range.allows_cap(134_217_727));
    assert!(range.allows_cap(200_000) && range.allows_cap(131_071 + 512));
    assert!(!range.allows_cap(131_072) && !range.allows_cap(131_071 + 511));
    assert!(!range.allows_cap(131_070) && !range.allows_cap(134_217_728));
    assert_eq!(range.cap_at_least(0), Some(131_071));
    assert_eq!(range.cap_at_least(131_100), Some(131_071 + 512));
    assert_eq!(range.cap_at_least(10_000_000), Some(10_000_000));
    assert_eq!(range.cap_at_least(134_217_728), None);
    // The largest cap twice her coin covers, within the hub's bounds.
    assert_eq!(range.max_cap_for(10_000_000), Some(20_000_000));
    assert_eq!(range.max_cap_for(90_000_000), Some(134_217_727));
    assert_eq!(range.max_cap_for(65_536), Some(131_071));
    assert_eq!(range.max_cap_for(65_600), Some(131_071));
    assert_eq!(range.max_cap_for(65_535), None);
    assert_eq!(range.max_cap_for(u64::MAX), Some(134_217_727));
}

#[test]
fn a_deposit_paying_an_amount_exactly_locks_what_its_fee_leaves() {
    use licash_api::Deposits;
    let deposits = |base, ppm| Deposits {
        fee: Fee { base, ppm },
        min: 10_000,
        max: 1_000_000,
        depth: 3,
        window: 144,
        timeout: 288,
        close_root: None,
    };
    let flat = deposits(Msat::sats(1_000), 0);
    assert_eq!(flat.paid_by(9_981_000), Some(9_980_000));
    assert_eq!(flat.paid_by(1_000), Some(0));
    assert_eq!(flat.paid_by(999), None);
    let both = deposits(Msat::sats(500), 1_000);
    assert_eq!(both.paid_by(100_600), Some(100_000));
    // Its fee rounded up: no amount comes to some, each gap a sat wide.
    let rate = deposits(Msat::ZERO, 10);
    assert_eq!(rate.paid_by(100_001), Some(100_000));
    assert_eq!(rate.paid_by(100_002), None);
    assert_eq!(rate.paid_by(100_003), Some(100_001));
    for pays in [0, 1, 499, 500, 501, 10_510, 1_000_000, 21_000_000_000_000] {
        match both.paid_by(pays) {
            Some(amount) => assert_eq!(both.pays(amount), Some(pays)),
            None => assert!(pays > 2_000_000 || (0..=pays).all(|a| both.pays(a) != Some(pays))),
        }
    }
    // Fees count millisatoshis: no more satoshis than a u64 of them holds.
    let most = u64::MAX / 1_000;
    assert_eq!(deposits(Msat::ZERO, 0).paid_by(most), Some(most));
    assert_eq!(deposits(Msat::ZERO, 0).paid_by(most + 1), None);
}

/// A payment fixed beforehand, a contract's reserve, locks the most notes
/// it covers; the gap to it is the hub's.
#[test]
fn a_fixed_payment_locks_the_most_notes_it_covers() {
    use licash_api::Deposits;
    let deposits = |base, ppm| Deposits {
        fee: Fee { base, ppm },
        min: 10_000,
        max: 1_000_000,
        depth: 3,
        window: 144,
        timeout: 288,
        close_root: None,
    };
    let flat = deposits(Msat::sats(1_000), 0);
    assert_eq!(flat.most_for(20_000), Some(19_000));
    assert_eq!(flat.most_for(1_000), Some(0));
    assert_eq!(flat.most_for(999), None);
    // Its fee rounded up leaves gaps that `paid_by` refuses, never this.
    let rate = deposits(Msat::ZERO, 10);
    assert_eq!(rate.paid_by(100_002), None);
    assert_eq!(rate.most_for(100_002), Some(100_000));
    let both = deposits(Msat::sats(500), 1_000);
    for pays in [500, 501, 10_510, 20_000, 1_000_000] {
        let notes = both.most_for(pays).unwrap();
        assert!(both.pays(notes).unwrap() <= pays, "{pays}");
        assert!(both.pays(notes + 1).unwrap() > pays, "{pays}");
        if let Some(exact) = both.paid_by(pays) {
            assert_eq!(exact, notes, "{pays}");
        }
    }
    assert_eq!(both.most_for(499), None);
    assert_eq!(
        deposits(Msat::ZERO, 0).most_for(u64::MAX),
        Some(u64::MAX / 1_000)
    );
}

/// A deposit that returns a contract's reserve says so, and the hub reads
/// the terms back; an ordinary one's wire has no trace of it.
#[test]
fn a_close_deposit_names_its_payment_and_the_block_it_is_watched_until() {
    use licash_api::{CloseTerms, Deposit, Receive};
    let f = fixture();
    let outputs = funded(&f);
    let ephemeral = Ephemeral::random().public();
    let receive = Receive::new(f.keyset.id(), &ephemeral, &outputs, &[5; 32]);
    let close = Deposit {
        receive,
        refund: Hex(vec![2; 32]),
        close: Some(CloseTerms {
            pays: 20_000,
            until: 5_000,
        }),
    };
    let wire = serde_json::to_value(&close).unwrap();
    assert_eq!(
        wire["close"],
        serde_json::json!({"pays": 20_000, "until": 5_000})
    );
    assert_eq!(json(&close), close);
    let ordinary = Deposit {
        close: None,
        ..close
    };
    assert!(serde_json::to_value(&ordinary)
        .unwrap()
        .get("close")
        .is_none());
    assert_eq!(json(&ordinary), ordinary);
}

#[test]
fn a_later_versions_codes_states_and_features_read_as_unknown_or_ignored() {
    use licash_api::swaps;

    // A refusal by a code this version does not know: still a refusal.
    let problem: Problem =
        serde_json::from_str(r#"{"code":"prepay_required","message":"pay first"}"#).unwrap();
    assert_eq!((problem.code, problem.code.status()), (Code::Unknown, 409));
    // A swap state this version does not know.
    let state: swaps::State = serde_json::from_str(r#""prepaid""#).unwrap();
    assert_eq!(state, swaps::State::Unknown);
    // Features named, and none by older hubs and providers.
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let mut info = Info::new(&[], owner.address(), Fees::default(), None);
    assert!(!serde_json::to_string(&info).unwrap().contains("features"));
    info.features = vec!["prepay".into()];
    let read: Info = serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
    assert_eq!(read.features, ["prepay"]);
}

/// A hub tells the protocol it speaks and the software it runs, neither
/// of them part of its identity; an older hub telling neither is read as
/// one whose protocol is not known, rather than refused.
#[test]
fn a_hubs_protocol_and_software_are_told_beside_its_identity() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let network = ChainProfile::Core30DefaultRegtest;
    let mut info = Info::new(&[], owner.address(), Fees::default(), None);
    assert_eq!(info.protocol, Some(licash_api::PROTOCOL));
    let identity = info.identity(network).unwrap();
    info.software = Some(licash_api::Software {
        name: "licash-hub".into(),
        version: "0".into(),
        revision: None,
    });
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["protocol"], 2);
    assert_eq!(
        json["software"],
        serde_json::json!({"name": "licash-hub", "version": "0"})
    );
    let read: Info = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(read.software, info.software);
    info.protocol = Some(licash_api::PROTOCOL + 1);
    info.software.as_mut().unwrap().revision = Some("abc".into());
    assert_eq!(info.identity(network).unwrap(), identity);
    // An older hub's info.
    let mut older = json;
    let fields = older.as_object_mut().unwrap();
    fields.remove("protocol");
    fields.remove("software");
    let read: Info = serde_json::from_value(older).unwrap();
    assert_eq!(read.identity(network).unwrap(), identity);
    assert_eq!((read.protocol, read.software), (None, None));
}

/// A hub's info is read with its first [`licash_api::MAX_RELAYS`] mailbox
/// relays only: a hub naming more has its wallets and their payers reach
/// no more than so many. Its identity does not cover them.
#[test]
fn a_hubs_info_names_so_many_mailbox_relays_at_most() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let mut info = Info::new(&[], owner.address(), Fees::default(), None);
    let all: Vec<String> = (0..100)
        .map(|i| format!("wss://relay{i}.example"))
        .collect();
    info.relays = all.clone();
    let read: Info = serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
    assert_eq!(read.relays, all[..licash_api::MAX_RELAYS]);
    let network = ChainProfile::Core30DefaultRegtest;
    assert_eq!(
        read.identity(network).unwrap(),
        info.identity(network).unwrap()
    );
    // As many as that, or none: read as they are.
    info.relays.truncate(licash_api::MAX_RELAYS);
    let read: Info = serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
    assert_eq!(read.relays, info.relays);
    info.relays.clear();
    let read: Info = serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
    assert!(read.relays.is_empty());
}

/// The most outputs a hub accepts is optional in its info: a hub older than
/// its telling says none, which is 16, and one telling more is read to the
/// protocol's most. Its identity does not cover it.
#[test]
fn a_hubs_info_tells_the_most_outputs_it_accepts_and_old_info_parses() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let mut info = Info::new(&[], owner.address(), Fees::default(), None);
    let old = serde_json::to_string(&info).unwrap();
    assert!(!old.contains("max_outputs"));
    let read: Info = serde_json::from_str(&old).unwrap();
    assert_eq!(read.max_outputs, None);
    assert_eq!(read.outputs_allowed(), licash::spend::LEGACY_MAX_OUTPUTS);
    assert_eq!(read.outputs_allowed(), 16);

    info.max_outputs = Some(64);
    let text = serde_json::to_string(&info).unwrap();
    assert!(text.contains(r#""max_outputs":64"#));
    let read: Info = serde_json::from_str(&text).unwrap();
    assert_eq!((read.max_outputs, read.outputs_allowed()), (Some(64), 64));
    info.max_outputs = Some(1_000);
    assert_eq!(info.outputs_allowed(), licash::spend::MAX_OUTPUTS);
    let network = ChainProfile::Core30DefaultRegtest;
    assert_eq!(
        info.identity(network).unwrap(),
        Info::new(&[], owner.address(), Fees::default(), None)
            .identity(network)
            .unwrap()
    );
}

/// A hub's mailbox relays a wallet reaches are those over TLS to a public
/// host, or onion services: any on regtest, whose relays are local.
#[test]
fn a_hubs_mailbox_relays_are_reached_encrypted_on_the_internet_but_on_regtest() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let mut info = Info::new(&[], owner.address(), Fees::default(), None);
    let onion = "ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion";
    info.relays = [
        "wss://relay.example",
        "ws://relay.example",
        "ws://127.0.0.1:7777",
        "wss://192.168.1.2",
        onion,
    ]
    .map(String::from)
    .to_vec();
    for network in [
        ChainProfile::Core30Mainnet,
        ChainProfile::Core30Signet,
        ChainProfile::Mutinynet,
    ] {
        let reached = info.mailbox_relays(network);
        assert_eq!(reached, ["wss://relay.example", onion], "{network:?}");
    }
    assert_eq!(
        info.mailbox_relays(ChainProfile::Core30DefaultRegtest),
        info.relays
    );
}

#[test]
fn a_contracts_interest_counts_the_year_its_hub_says() {
    // Bitcoin's year (144 blocks a day) is left out of the info, as hubs
    // before it said none, and read as it when absent.
    let bitcoin = ContractRange {
        min_cap: 131_071,
        max_cap: 134_217_727,
        min_blocks: 432,
        max_blocks: 26_280,
        per_coin: 2,
        reserve: 20_000,
        fee: 3_000,
        ppm_year: 10_000,
        ppm_year_funded: 0,
        year_blocks: licash_api::YEAR_BLOCKS,
        own_setup_fee: None,
    };
    let sent = serde_json::to_value(bitcoin).unwrap();
    assert!(sent.get("year_blocks").is_none(), "{sent}");
    let read: ContractRange = serde_json::from_value(sent).unwrap();
    assert_eq!(read, bitcoin);
    assert_eq!(read.year_blocks, 144 * 365);

    // Mutinynet's, 2 880 blocks a day: said, and read back.
    let quick = ContractRange {
        year_blocks: ChainProfile::Mutinynet.blocks_a_year(),
        ..bitcoin
    };
    assert_eq!(quick.year_blocks, 2_880 * 365);
    let sent = serde_json::to_value(quick).unwrap();
    assert_eq!(sent["year_blocks"], 1_051_200);
    assert_eq!(json(&quick), quick);
    // The same half year costs the same interest in 20 times the blocks,
    // and the same blocks a twentieth.
    let fee = |range: &ContractRange, blocks| range.fee(16_777_215, blocks, 0);
    assert_eq!(fee(&bitcoin, 26_280).interest, 83_886);
    assert_eq!(fee(&quick, 26_280 * 20), fee(&bitcoin, 26_280));
    assert_eq!(fee(&quick, 26_280).interest, 4_194);
    assert_eq!(quick.price(16_777_215, 26_280, 0), 20_000 + 3_000 + 4_194);
    // A year said as none cannot divide by zero.
    let none = ContractRange {
        year_blocks: 0,
        ..bitcoin
    };
    assert_eq!(rate(1, 1, 1, none.year_blocks), 0);
}

#[test]
fn a_contract_lasts_half_a_year_unless_the_hub_range_says_otherwise() {
    let bitcoin = ContractRange {
        min_cap: 131_071,
        max_cap: 134_217_727,
        min_blocks: 432,
        max_blocks: 52_560,
        per_coin: 2,
        reserve: 20_000,
        fee: 3_000,
        ppm_year: 10_000,
        ppm_year_funded: 0,
        year_blocks: licash_api::YEAR_BLOCKS,
        own_setup_fee: None,
    };
    assert_eq!(bitcoin.suggested_blocks(), 26_280);
    // Half a year of a quicker network's blocks.
    let quick = ContractRange {
        year_blocks: ChainProfile::Mutinynet.blocks_a_year(),
        max_blocks: 2_000_000,
        ..bitcoin
    };
    assert_eq!(quick.suggested_blocks(), 525_600);
    // Clamped to what the hub allows, either way.
    let short = ContractRange {
        max_blocks: 4_000,
        ..bitcoin
    };
    assert_eq!(short.suggested_blocks(), 4_000);
    let long = ContractRange {
        min_blocks: 30_000,
        ..bitcoin
    };
    assert_eq!(long.suggested_blocks(), 30_000);
}

#[test]
fn a_contract_under_her_own_setup_costs_the_fee_its_hub_says_more() {
    let range = ContractRange {
        min_cap: 131_071,
        max_cap: 134_217_727,
        min_blocks: 432,
        max_blocks: 26_280,
        per_coin: 2,
        reserve: 20_000,
        fee: 3_000,
        ppm_year: 10_000,
        ppm_year_funded: 0,
        year_blocks: licash_api::YEAR_BLOCKS,
        own_setup_fee: None,
    };
    // A hub that opens none says none, as hubs before it did.
    let sent = serde_json::to_value(range).unwrap();
    assert!(sent.get("own_setup_fee").is_none(), "{sent}");
    assert_eq!(range.own_setup(), None);
    let whale = ContractRange {
        own_setup_fee: Some(50_000),
        ..range
    };
    assert_eq!(
        serde_json::to_value(whale).unwrap()["own_setup_fee"],
        50_000
    );
    assert_eq!(json(&whale), whale);
    let own = whale.own_setup().unwrap();
    assert_eq!(own.fee, 53_000);
    assert_eq!(own.own_setup_fee, None);
    assert_eq!(
        own.price(131_071, 26_280, 0),
        range.price(131_071, 26_280, 0) + 50_000
    );
}

#[test]
fn a_signed_bridge_request_verifies_for_its_bridge_path_and_time_only() {
    use licash_api::bridge::{Signed, ACCOUNT, MAX_SKEW, REGISTER};
    let here = vec!["https://pay.test".to_owned()];
    let signed = Signed::sign(
        &[3; 32],
        "https://pay.test/",
        REGISTER,
        1_000,
        r#"{"pairing":"ab"}"#.into(),
    )
    .unwrap();
    // Signed for the URL as normalized.
    assert_eq!(signed.audience, "https://pay.test");
    let signed = json(&signed);
    let key = signed.verify(&here, REGISTER, 1_000 + MAX_SKEW).unwrap();
    assert_eq!(key.to_vec(), signed.key.0);
    // Another path, too late or ahead, or another request: refused.
    assert!(signed.verify(&here, ACCOUNT, 1_000).is_err());
    assert!(signed.verify(&here, REGISTER, 1_001 + MAX_SKEW).is_err());
    assert!(signed.verify(&here, REGISTER, 999 - MAX_SKEW).is_err());
    let mut forged = signed.clone();
    forged.request = r#"{"pairing":"cd"}"#.into();
    assert_eq!(
        forged.verify(&here, REGISTER, 1_000).unwrap_err().code,
        Code::Invalid
    );
    // For another bridge, or none this verifier is: refused, whoever's
    // other URL it is, and before the signature is looked at.
    for other in [vec!["https://evil.test".to_owned()], Vec::new()] {
        let refused = signed.verify(&other, REGISTER, 1_000).unwrap_err();
        assert_eq!(refused.code, Code::Invalid);
        assert!(refused.message.contains("another bridge"), "{refused:?}");
    }
    let also = vec!["http://x.onion".to_owned(), "https://pay.test".to_owned()];
    assert!(signed.verify(&also, REGISTER, 1_000).is_ok());
    // The audience is signed: named another bridge's, with the signature
    // kept, it is refused for that bridge too.
    let mut readdressed = signed.clone();
    readdressed.audience = "https://evil.test".into();
    let evil = vec!["https://evil.test".to_owned()];
    assert_eq!(
        readdressed
            .verify(&evil, REGISTER, 1_000)
            .unwrap_err()
            .message,
        "a request not signed by its key"
    );
    assert_ne!(
        Signed::digest("https://a.test", REGISTER, 0, ""),
        Signed::digest("https://b.test", REGISTER, 0, "")
    );
    let mut moved = signed;
    moved.at += 1;
    assert!(moved.verify(&here, REGISTER, 1_000).is_err());
    // Of a time at the ends of what it holds: refused, never overflowed.
    for at in [i64::MIN, i64::MAX] {
        moved.at = at;
        assert!(moved.verify(&here, REGISTER, 1_000).is_err());
        assert!(moved.verify(&here, REGISTER, -1_000).is_err());
    }
    assert!(Signed::sign(&[0; 32], "https://pay.test", REGISTER, 0, String::new()).is_err());
    assert!(Signed::sign(&[3; 32], "not a url", REGISTER, 0, String::new()).is_err());
}

#[test]
fn a_bridge_is_named_by_its_url_one_way() {
    use licash_api::bridge::audience;
    for (url, named) in [
        ("https://pay.test", "https://pay.test"),
        (" HTTPS://Pay.Test/ ", "https://pay.test"),
        ("http://127.0.0.1:8090//", "http://127.0.0.1:8090"),
        ("https://pay.test/bridge/", "https://pay.test/bridge"),
        ("http://abc.onion", "http://abc.onion"),
    ] {
        assert_eq!(audience(url).as_deref(), Some(named), "{url}");
    }
    for url in [
        "",
        "pay.test",
        "ftp://pay.test",
        "https://",
        "https:///x",
        "https://pay .test",
        "https://pay.test?x=1",
        "https://pay.test/#a",
        "https://user@pay.test",
    ] {
        assert_eq!(audience(url), None, "{url}");
    }
}

/// A contract's cap is any number of sat from 2^17 - 1 to 2^31 - 1 whose
/// payout's rest, past its binary outputs, is none or an output of 512
/// sat at least; rounded to one up or down by less than 512 sat.
#[test]
fn a_cap_is_any_size_its_payout_pays_exactly() {
    use licash_api::{
        cap_at_least, cap_at_most, is_cap, payout_bits, payout_rest, MAX_CAP, MIN_CAP, MIN_REST,
    };
    assert_eq!((MIN_CAP, MAX_CAP, MIN_REST), (131_071, 2_147_483_647, 512));
    assert_eq!((payout_bits(131_071), payout_rest(131_071)), (17, 0));
    assert_eq!((payout_bits(262_142), payout_rest(262_142)), (17, 131_071));
    assert_eq!((payout_bits(262_143), payout_rest(262_143)), (18, 0));
    assert_eq!(
        (payout_bits(1_000_000), payout_rest(1_000_000)),
        (19, 475_713)
    );
    for cap in [
        131_071, 131_583, 200_000, 262_142, 262_143, 1_000_000, MAX_CAP,
    ] {
        assert!(is_cap(cap), "{cap}");
        assert_eq!(
            (cap_at_least(cap.into()), cap_at_most(cap.into())),
            (Some(cap), Some(cap))
        );
        let rest = payout_rest(cap);
        assert!(rest < 1 << payout_bits(cap) && payout_bits(cap) <= 31);
    }
    for cap in [
        0,
        131_070,
        131_072,
        131_582,
        262_144,
        262_143 + 511,
        MAX_CAP + 1,
        u32::MAX,
    ] {
        assert!(!is_cap(cap), "{cap}");
    }
    assert_eq!(cap_at_least(131_072), Some(131_583));
    assert_eq!(cap_at_least(262_144), Some(262_143 + 512));
    assert_eq!(cap_at_least(0), Some(MIN_CAP));
    assert_eq!(cap_at_least(u64::from(MAX_CAP) + 1), None);
    assert_eq!(cap_at_most(131_582), Some(131_071));
    assert_eq!(cap_at_most(262_200), Some(262_143));
    assert_eq!(cap_at_most(u64::MAX), Some(MAX_CAP));
    assert_eq!(cap_at_most(131_070), None);
    // Every cap rounded is one, within MIN_REST.
    for sat in (MIN_CAP as u64..600_000).step_by(37) {
        let (up, down) = (cap_at_least(sat).unwrap(), cap_at_most(sat).unwrap());
        assert!(is_cap(up) && is_cap(down));
        assert!(u64::from(up) >= sat && u64::from(up) - sat < u64::from(MIN_REST));
        assert!(u64::from(down) <= sat && sat - u64::from(down) < u64::from(MIN_REST));
    }
}

/// What signs a coin's claim by its key path with its other key's holder:
/// nonces, partial signatures and transactions as hex, at paths of the
/// payout and of the deposit, at a hub or a provider naming the feature.
#[test]
fn claims_by_the_key_path_are_cosigned_in_nonces_and_partial_signatures() {
    use licash_api::{
        deposit_cosign, deposit_sweep, swaps, CosignOffer, CosignPart, CosignStart, Cosigned,
        DEPOSIT_COSIGN, DEPOSIT_SWEEP, FEATURE_COSIGN,
    };
    assert_eq!(FEATURE_COSIGN, "cosign");
    assert_eq!(swaps::FEATURE_COSIGN, "cosign");
    let start = CosignStart::new([2; 66]);
    assert_eq!(
        serde_json::to_value(&start).unwrap(),
        serde_json::json!({"nonce": "02".repeat(66)})
    );
    assert_eq!(json(&start).nonce().unwrap(), [2; 66]);
    let part = CosignPart::new([3; 66], [4; 32]);
    let offer = CosignOffer {
        tx: Hex(vec![5; 10]),
        part: part.clone(),
    };
    assert_eq!(
        serde_json::to_value(&offer).unwrap(),
        serde_json::json!({"tx": "05".repeat(10), "nonce": "03".repeat(66), "partial": "04".repeat(32)})
    );
    assert_eq!(json(&offer), offer);
    assert_eq!(json(&part).partial().unwrap(), [4; 32]);
    let short = CosignPart {
        nonce: Hex(vec![3; 65]),
        partial: Hex(vec![4; 31]),
    };
    assert!(short.nonce().is_err() && short.partial().is_err());
    let signed = Cosigned {
        tx: Hex(vec![6; 3]),
    };
    assert_eq!(
        serde_json::to_value(&signed).unwrap(),
        serde_json::json!({"tx": "060606"})
    );
    let payout = swaps::PayoutCosign {
        preimage: Hex(vec![7; 32]),
        tx: Hex(vec![5; 10]),
        nonce: Hex(vec![2; 66]),
    };
    assert_eq!(json(&payout), payout);
    assert_eq!(payout.preimage().unwrap(), [7; 32]);
    assert_eq!(payout.nonce().unwrap(), [2; 66]);

    let id = ProposalId::from_bytes([1; 32]);
    let ones = "01".repeat(32);
    assert_eq!(
        swaps::chain_swap_cosign(&id),
        format!("/v1/swaps/chain/{ones}/cosign")
    );
    assert_eq!(swaps::CHAIN_SWAP_COSIGN, "/v1/swaps/chain/{id}/cosign");
    assert_eq!(
        swaps::deposit_cosign(&[1; 32]),
        format!("/v1/swaps/deposit/{ones}/cosign")
    );
    assert_eq!(
        swaps::deposit_sweep(&[1; 32]),
        format!("/v1/swaps/deposit/{ones}/sweep")
    );
    assert_eq!(swaps::DEPOSIT_COSIGN, "/v1/swaps/deposit/{hash}/cosign");
    assert_eq!(swaps::DEPOSIT_SWEEP, "/v1/swaps/deposit/{hash}/sweep");
    assert_eq!(
        deposit_cosign(&[1; 32]),
        format!("/v1/deposit/{ones}/cosign")
    );
    assert_eq!(deposit_sweep(&[1; 32]), format!("/v1/deposit/{ones}/sweep"));
    assert_eq!(DEPOSIT_COSIGN, "/v1/deposit/{refund}/cosign");
    assert_eq!(DEPOSIT_SWEEP, "/v1/deposit/{refund}/sweep");
}

#[test]
fn a_point_lock_is_stated_by_its_kind_and_read_by_the_scalar_of_its_point() {
    use licash::crypto::{generator_mul, Point, ScalarBytes};
    use licash_api::{LockKind, FEATURE_POINT_LOCKS};

    assert_eq!(FEATURE_POINT_LOCKS, "point-locks");
    let f = fixture();
    let lookup = |id: &[u8; 32]| (id == f.keyset.id()).then_some(&f.keyset);
    let scalar = [7; 32];
    let point = Point::from_projective(&generator_mul(&ScalarBytes(scalar).to_nonzero().unwrap()));
    let terms =
        licash::spend::PointTerms::new(ChainProfile::Core30DefaultRegtest, [3; 32], 100, 1, point)
            .unwrap();
    let secret = f
        .input
        .1
        .ownership()
        .owner_secret(f.owner.spend_secret())
        .unwrap();
    let back = Ephemeral::random()
        .derive(
            &f.owner.address(),
            Msat::from_msat(7_800),
            Branch::Refund,
            0,
        )
        .unwrap();
    let refund = vec![Output::from_derivation(&f.keyset, &back).unwrap()];
    let proposal = Proposal::new(
        &f.keyset,
        vec![f.input.0.message().clone()],
        f.proposal.ephemeral(),
        f.proposal.outputs().to_vec(),
        FEE,
        Some(TimedLock::new(terms, refund, FEE).unwrap()),
    )
    .unwrap();
    let signed =
        SignedProposal::sign(&f.keyset, proposal, Authorization::Plain, &[secret]).unwrap();
    let certificate = Certificate::attest(&f.keys, &signed).unwrap();

    let open = LockState::new(signed.proposal(), &certificate, None, None);
    assert!(serde_json::to_value(&open).unwrap().get("kind").is_none());
    let state = open.clone().of_point();
    assert_eq!(state.kind, Some(LockKind::Point));
    assert_eq!(serde_json::to_value(&state).unwrap()["kind"], "point");
    assert_eq!(json(&state).decode(lookup).unwrap().preimage, None);

    // Paid by the scalar of its point, and by nothing else.
    let paid = LockState::new(
        signed.proposal(),
        &certificate,
        Some(Settled::Pay),
        Some(scalar),
    );
    let view = json(&paid.of_point()).decode(lookup).unwrap();
    assert_eq!(
        (view.settled, view.preimage),
        (Some(Settled::Pay), Some(scalar))
    );
    for wrong in [[8; 32], licash::spend::lock_hash(&scalar), [0; 32]] {
        let lying = LockState::new(signed.proposal(), &certificate, None, Some(wrong));
        assert_eq!(lying.decode(lookup).unwrap_err().code, Code::Invalid);
    }
}

#[test]
fn a_transaction_lock_adds_only_optional_fields_to_the_lock_bodies() {
    use licash_api::{Decided, Hex, Lock, LockKind, LockState, Settled};

    // A body of before names none of them, and they are left out when none.
    let old = serde_json::json!({"keyset": "01", "signed": "02", "witness": "03"});
    let lock: Lock = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(lock.transaction(), None);
    assert_eq!(serde_json::to_value(&lock).unwrap(), old);
    let with = lock.with_transaction(&[4, 5]);
    assert_eq!(with.transaction(), Some(&[4u8, 5][..]));
    assert_eq!(json(&with).transaction(), Some(&[4u8, 5][..]));
    assert_eq!(serde_json::to_value(&with).unwrap()["transaction"], "0405");

    let state: LockState = serde_json::from_value(serde_json::json!({
        "proposal": "01", "certificate": "02", "settled": null, "preimage": null
    }))
    .unwrap();
    assert_eq!((state.kind, state.decision), (None, None));
    let value = serde_json::to_value(&state).unwrap();
    assert!(value.get("kind").is_none() && value.get("decision").is_none());
    let mut tx = state.clone();
    tx.kind = Some(LockKind::Tx);
    tx.decision = Some(Settled::Pay);
    let value = serde_json::to_value(&tx).unwrap();
    assert_eq!(
        (&value["kind"], &value["decision"]),
        (&"tx".into(), &"pay".into())
    );

    let decided = Decided {
        branch: Settled::Refund,
        issuances: vec![Hex(vec![1])],
    };
    assert_eq!(
        serde_json::to_value(&decided).unwrap(),
        serde_json::json!({"branch": "refund", "issuances": ["01"]})
    );
    assert_eq!(licash_api::LOCK_DECIDE, "/v1/lock/{id}/decide");
}

#[test]
fn a_refund_on_releases_names_its_lock_and_reads_each_release_or_refuses() {
    assert_eq!(licash_api::REFUND_RELEASED, "/v1/refund/released");
    assert_eq!(licash_api::FEATURE_REFUND_RELEASED, "refund-released");
    let id = ProposalId::from_bytes([3; 32]);
    let (read, releases) = json(&RefundReleased::new(&id, &[])).decode().unwrap();
    assert_eq!((read, releases.len()), (id, 0));
    let refused = |lock: Vec<u8>, releases: Vec<Vec<u8>>| {
        RefundReleased {
            lock: Hex(lock),
            releases: releases.into_iter().map(Hex).collect(),
        }
        .decode()
        .unwrap_err()
        .code
    };
    assert_eq!(refused(vec![3; 31], vec![]), Code::Invalid);
    assert_eq!(refused(vec![3; 32], vec![vec![0; 40]]), Code::Invalid);
    let many = vec![vec![0; 40]; licash::spend::MAX_OUTPUTS + 1];
    assert_eq!(refused(vec![3; 32], many), Code::Invalid);
}

#[test]
fn a_provider_release_names_its_lock_and_reads_its_answer_or_refuses() {
    use licash_api::swaps::{self, ReleaseRequest, Released};

    assert_eq!(swaps::RELEASE, "/v1/swaps/release");
    assert_eq!(swaps::FEATURE_RELEASE, "release");
    let hub = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let id = ProposalId::from_bytes([3; 32]);
    let request = ReleaseRequest::new(&hub.address(), &id);
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"from": hub.address(), "lock": "03".repeat(32)})
    );
    assert_eq!(json(&request).lock().unwrap(), id);
    let short = ReleaseRequest {
        lock: Hex(vec![3; 31]),
        ..request
    };
    assert_eq!(short.lock().unwrap_err().code, Code::Invalid);
    let garbled = Released {
        release: Hex(vec![0; 40]),
    };
    assert_eq!(garbled.decode().unwrap_err().code, Code::Invalid);
}
