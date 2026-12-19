mod common;

use common::{credential, point};
use k256::Scalar;
use licash::{
    authorization::{Authorization, Grant, PreparedGrant, SignedProposal, MAX_SIGNED_BYTES},
    crypto::{self, Point, Signature},
    note::{Derivation, HoldRoot, IssuerKeys, Note},
    spend::{
        ChainProfile, Output, Proposal, SpendWitness, TimedLock, TimedTerms, TxTerms,
        MAX_BODY_BYTES, MAX_INPUTS, MAX_OUTPUTS,
    },
    value::Issued,
    Msat,
};

fn derive_amount(msat: u64, index: u32) -> Derivation {
    Derivation::derive(
        Msat::from_msat(msat),
        point(17),
        HoldRoot::from_seed(&[7; 32]).unwrap().public(),
        &[23; 32],
        index,
    )
    .unwrap()
}

/// Notes of 4,000 msat: the inputs 0 and 1, the outputs 10 and 11.
fn derive(index: u32) -> Derivation {
    derive_amount(4_000, index)
}

fn owner(index: u32) -> Scalar {
    Scalar::from(17u64)
        + licash::note::derive_output(&point(17), &[23; 32], index)
            .unwrap()
            .tweak
            .to_scalar()
            .unwrap()
}

fn out(keys: &IssuerKeys, d: &Derivation) -> Output {
    Output::from_derivation(keys.keyset(), d).unwrap()
}

fn fixture() -> (IssuerKeys, Proposal) {
    let keys = IssuerKeys::random();
    let proposal = Proposal::new(
        keys.keyset(),
        vec![derive(0).message().clone(), derive(1).message().clone()],
        point(19),
        vec![out(&keys, &derive(10)), out(&keys, &derive(11))],
        Msat::ZERO,
        None,
    )
    .unwrap();
    (keys, proposal)
}

fn owners() -> [Scalar; 2] {
    [owner(0), owner(1)]
}

#[test]
fn plain_owner_authorization_checks_every_input_and_a_distinct_domain() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let signed =
        SignedProposal::sign(keyset, proposal.clone(), Authorization::Plain, &owners()).unwrap();
    signed.verify(keyset).unwrap();
    let digest = crypto::tagged_hash("licash/authorize-plain/v2", &[proposal.id().as_bytes()]);
    for (message, sig) in proposal.inputs().iter().zip(signed.signatures()) {
        crypto::schnorr_verify(message.owner(), &digest, sig).unwrap();
        assert!(crypto::schnorr_verify(message.owner(), proposal.id().as_bytes(), sig).is_err());
    }
    assert!(SignedProposal::sign(keyset, proposal.clone(), Authorization::Plain, &[]).is_err());
    assert!(SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Plain,
        &[owner(1), owner(0)]
    )
    .is_err());
    assert!(SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Plain,
        &[Scalar::ZERO, owner(1)]
    )
    .is_err());
    let hold = HoldRoot::from_seed(&[7; 32]).unwrap();
    let hold_keys = [
        derive(0).hold_key(&hold).unwrap().to_scalar().unwrap(),
        derive(1).hold_key(&hold).unwrap().to_scalar().unwrap(),
    ];
    assert!(
        SignedProposal::sign(keyset, proposal.clone(), Authorization::Plain, &hold_keys).is_err()
    );
    for sigs in [
        vec![],
        vec![signed.signatures()[0]],
        vec![Signature([0; 64]); 2],
        vec![signed.signatures()[1], signed.signatures()[0]],
    ] {
        assert!(
            SignedProposal::from_parts(keyset, proposal.clone(), Authorization::Plain, sigs)
                .is_err()
        );
    }
    assert_eq!(format!("{signed:?}"), "SignedProposal(..)");
    // Another keyset's id is another spend's.
    assert!(signed.verify(IssuerKeys::random().keyset()).is_err());
}

/// A grant seals every output's issuance under one unlock: it verifies
/// before the payer signs, the unlock is released against her signature, and
/// each opened note verifies as issued.
#[test]
fn a_grant_seals_verifies_unlocks_and_the_opened_note_verifies_as_issued() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
    let grant = prepared.offer();
    grant.verify(keyset, &proposal).unwrap();
    assert_eq!(prepared.clone().offer(), grant);
    let signed = SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Granted(Box::new(grant.clone())),
        &owners(),
    )
    .unwrap();
    assert_eq!(signed.proposal().id(), proposal.id());
    let unlock = prepared.release(keyset, &signed).unwrap();
    assert_eq!(prepared.clone().release(keyset, &signed).unwrap(), unlock);
    let digest = licash::authorization::granted_digest(&proposal.id(), &grant.head().unwrap());
    for (message, sig) in proposal.inputs().iter().zip(signed.signatures()) {
        crypto::schnorr_verify(message.owner(), &digest, sig).unwrap();
    }
    for (index, derived) in [derive(10), derive(11)].iter().enumerate() {
        let note = signed
            .open_granted_output(keyset, index, derived, &unlock)
            .unwrap();
        note.verify(keyset).unwrap();
        assert_eq!(note.message(), derived.message());
        assert_eq!(note.amount(), Msat::from_msat(4_000));
        // It is issued in this spend, at the output's position.
        assert_eq!(note.ctx(), proposal.id().as_bytes());
        assert_eq!(
            note.index(),
            licash::address::index(licash::claim::Branch::Pay, index).unwrap()
        );
        // Opened, its issuance is anyone's to check from the opening.
        assert!(matches!(note.issued(), Issued::Sealed { .. }));
        note.issued()
            .verify(keyset.value(), note.ctx(), note.index(), derived.opening())
            .unwrap();
        // And it is the credential a later spend shows.
        let credential = note.to_value().unwrap();
        assert_eq!(credential.opening.v, 4_000);
    }
    grant.verify_unlock(keyset, &unlock).unwrap();
    // The unlock is the secret of the key the grant names.
    assert_eq!(
        grant.unlock_key,
        Point::from_projective(&crypto::generator_mul(
            &licash::crypto::ScalarBytes(unlock).to_scalar().unwrap()
        ))
    );
    for wrong in [[0; 32], [0xff; 32], [83; 32]] {
        assert!(grant.verify_unlock(keyset, &wrong).is_err());
        assert!(signed
            .open_granted_output(keyset, 0, &derive(10), &wrong)
            .is_err());
    }
    // An output that is not the proposal's, or one past the last.
    assert!(signed
        .open_granted_output(keyset, 0, &derive(11), &unlock)
        .is_err());
    assert!(signed
        .open_granted_output(keyset, 2, &derive(10), &unlock)
        .is_err());
    assert!(signed
        .open_granted_output(keyset, 0, &derive_amount(4_001, 10), &unlock)
        .is_err());
    assert_eq!(format!("{prepared:?}"), "PreparedGrant(..)");
    assert_eq!(format!("{grant:?}"), "Grant(..)");
}

/// The unlock of a derived grant is the issuer's to rebuild: it keeps the
/// offer it sent and derives the unlock again.
#[test]
fn a_derived_grant_rebuilds_from_its_unlock_and_releases_against_the_stored_offer() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let unlock = [41; 32];
    let prepared = PreparedGrant::derive(&keys, &proposal, unlock).unwrap();
    let grant = prepared.offer();
    grant.verify(keyset, &proposal).unwrap();
    // The unlock fixes the key and the sealed points; proofs are fresh, so
    // an issuer keeps the offer it sent.
    let again = PreparedGrant::derive(&keys, &proposal, unlock)
        .unwrap()
        .offer();
    assert_eq!(again.unlock_key, grant.unlock_key);
    for (a, b) in again.packets.iter().zip(&grant.packets) {
        assert_eq!((a.u, a.v_tilde), (b.u, b.v_tilde));
    }
    assert_ne!(again, grant);
    let signed = SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Granted(Box::new(grant.clone())),
        &owners(),
    )
    .unwrap();
    grant.verify_release(keyset, &signed, &unlock).unwrap();
    assert_eq!(prepared.release(keyset, &signed).unwrap(), unlock);
    signed
        .open_granted_output(keyset, 0, &derive(10), &unlock)
        .unwrap()
        .verify(keyset)
        .unwrap();
    assert!(grant.verify_release(keyset, &signed, &[42; 32]).is_err());
    assert!(again.verify_release(keyset, &signed, &unlock).is_err());
    let plain =
        SignedProposal::sign(keyset, proposal.clone(), Authorization::Plain, &owners()).unwrap();
    assert!(grant.verify_release(keyset, &plain, &unlock).is_err());
    let foreign = IssuerKeys::random();
    assert!(PreparedGrant::derive(&foreign, &proposal, unlock).is_err());
    assert!(PreparedGrant::derive(&keys, &proposal, [0; 32]).is_err());
}

#[test]
fn one_unlock_opens_outputs_of_every_amount() {
    let keys = IssuerKeys::random();
    let keyset = keys.keyset();
    let outputs = [
        derive_amount(4_000, 10),
        derive_amount(2_000, 11),
        derive_amount(1, 12),
    ];
    let proposal = Proposal::new(
        keyset,
        vec![derive(0).message().clone()],
        point(19),
        outputs.iter().map(|d| out(&keys, d)).collect(),
        Msat::ZERO,
        None,
    )
    .unwrap();
    let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
    let signed = SignedProposal::sign(
        keyset,
        proposal,
        Authorization::Granted(Box::new(prepared.offer())),
        &[owner(0)],
    )
    .unwrap();
    let unlock = prepared.release(keyset, &signed).unwrap();
    for (index, derived) in outputs.iter().enumerate() {
        let note = signed
            .open_granted_output(keyset, index, derived, &unlock)
            .unwrap();
        note.verify(keyset).unwrap();
        assert_eq!(note.message(), derived.message());
        assert_eq!(note.amount(), derived.amount());
    }
    assert!(signed
        .open_granted_output(keyset, 0, &derive_amount(2_000, 10), &unlock)
        .is_err());
}

#[test]
fn grant_stripping_replacement_and_cross_mode_signatures_are_rejected() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
    let grant = prepared.offer();
    let auth = Authorization::Granted(Box::new(grant.clone()));
    let granted = SignedProposal::sign(keyset, proposal.clone(), auth.clone(), &owners()).unwrap();
    let plain =
        SignedProposal::sign(keyset, proposal.clone(), Authorization::Plain, &owners()).unwrap();
    assert!(prepared.release(keyset, &plain).is_err());
    assert!(SignedProposal::from_parts(
        keyset,
        proposal.clone(),
        Authorization::Plain,
        granted.signatures().to_vec()
    )
    .is_err());
    assert!(SignedProposal::from_parts(
        keyset,
        proposal.clone(),
        auth,
        plain.signatures().to_vec()
    )
    .is_err());
    let second = PreparedGrant::new(&keys, &proposal).unwrap();
    let other = second.offer();
    assert!(second.release(keyset, &granted).is_err());
    let other_signed = SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Granted(Box::new(other.clone())),
        &owners(),
    )
    .unwrap();
    let other_unlock = second.release(keyset, &other_signed).unwrap();
    assert!(granted
        .open_granted_output(keyset, 0, &derive(10), &other_unlock)
        .is_err());
    assert!(SignedProposal::from_parts(
        keyset,
        proposal.clone(),
        Authorization::Granted(Box::new(other)),
        granted.signatures().to_vec()
    )
    .is_err());
    assert!(plain
        .open_granted_output(keyset, 0, &derive(10), &other_unlock)
        .is_err());
}

#[test]
fn the_issuer_proofs_and_owner_commitments_bind_every_packet_field_order_and_count() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let original = PreparedGrant::new(&keys, &proposal).unwrap().offer();
    let signed = SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Granted(Box::new(original.clone())),
        &owners(),
    )
    .unwrap();
    for field in 0..9 {
        let mut grant = original.clone();
        match field {
            0 => grant.keyset[0] ^= 1,
            1 => grant.unlock_key = point(79),
            2 => {
                grant.packets.pop();
            }
            3 => grant.packets.swap(0, 1),
            4 => grant.packets[0].u = point(79),
            5 => grant.packets[0].v_tilde = point(79),
            6 => grant.packets[0].proof.s_t.0[31] ^= 1,
            7 => grant.packets[0].proof.e.0[31] ^= 1,
            _ => {
                grant.proposal = Proposal::new(
                    keyset,
                    proposal.inputs().to_vec(),
                    point(89),
                    proposal.outputs().to_vec(),
                    Msat::ZERO,
                    None,
                )
                .unwrap()
                .id()
            }
        }
        assert_ne!(grant.commitment().unwrap(), original.commitment().unwrap());
        assert!(grant.verify(keyset, &proposal).is_err(), "field {field}");
        assert!(SignedProposal::from_parts(
            keyset,
            proposal.clone(),
            Authorization::Granted(Box::new(grant)),
            signed.signatures().to_vec()
        )
        .is_err());
    }
}

#[test]
fn authenticated_keysets_and_the_exact_source_are_checked_again() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
    let signed = SignedProposal::sign(
        keyset,
        proposal.clone(),
        Authorization::Granted(Box::new(prepared.offer())),
        &owners(),
    )
    .unwrap();
    let other_keys = IssuerKeys::random();
    let other_set = other_keys.keyset();
    assert!(PreparedGrant::new(&other_keys, &proposal).is_err());
    assert!(prepared.offer().verify(other_set, &proposal).is_err());
    assert!(signed.verify(other_set).is_err());
    assert!(prepared.release(other_set, &signed).is_err());
    let changed = Proposal::new(
        keyset,
        proposal.inputs().to_vec(),
        point(97),
        proposal.outputs().to_vec(),
        Msat::ZERO,
        None,
    )
    .unwrap();
    assert!(SignedProposal::from_parts(
        keyset,
        changed,
        signed.authorization().clone(),
        signed.signatures().to_vec()
    )
    .is_err());
}

#[test]
fn a_packet_is_of_the_commitment_the_note_is_opened_with() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
    let signed = SignedProposal::sign(
        keyset,
        proposal,
        Authorization::Granted(Box::new(prepared.offer())),
        &owners(),
    )
    .unwrap();
    let unlock = prepared.release(keyset, &signed).unwrap();
    // The same keys and amount at another index commit to another `C`.
    assert!(signed
        .open_granted_output(keyset, 0, &derive(12), &unlock)
        .is_err());
}

#[test]
fn timed_intents_allow_plain_owner_authorization_but_not_untimed_grants() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let terms = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        [41; 32],
    )
    .unwrap();
    let lock = TimedLock::new(
        terms,
        vec![out(&keys, &derive(12)), out(&keys, &derive(13))],
        Msat::ZERO,
    )
    .unwrap();
    let timed = Proposal::new(
        keyset,
        proposal.inputs().to_vec(),
        point(19),
        proposal.outputs().to_vec(),
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    assert!(PreparedGrant::new(&keys, &timed).is_err());
    let signed =
        SignedProposal::sign(keyset, timed.clone(), Authorization::Plain, &owners()).unwrap();
    signed.verify(keyset).unwrap();
    let grant = PreparedGrant::new(&keys, &proposal).unwrap().offer();
    assert!(SignedProposal::sign(
        keyset,
        timed,
        Authorization::Granted(Box::new(grant)),
        &owners()
    )
    .is_err());
}

#[test]
fn the_largest_valid_signed_proposals_fit_the_bound() {
    let keys = IssuerKeys::random();
    let keyset = keys.keyset();
    let inputs: Vec<_> = (0..MAX_INPUTS as u32)
        .map(|i| derive(i).message().clone())
        .collect();
    let owners: Vec<_> = (0..MAX_INPUTS as u32).map(owner).collect();
    let outputs: Vec<_> = (0..MAX_OUTPUTS as u32)
        .map(|i| out(&keys, &derive(100 + i)))
        .collect();

    let open = Proposal::new(
        keyset,
        inputs.clone(),
        point(19),
        outputs.clone(),
        Msat::ZERO,
        None,
    )
    .unwrap();
    let grant = PreparedGrant::new(&keys, &open).unwrap().offer();
    let granted = SignedProposal::sign(
        keyset,
        open,
        Authorization::Granted(Box::new(grant)),
        &owners,
    )
    .unwrap();
    assert!(granted.to_bytes().len() <= MAX_SIGNED_BYTES);

    let lock = TimedLock::new(
        TxTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            900,
            1_000,
            3,
            [43; 32],
        )
        .unwrap(),
        (0..MAX_OUTPUTS as u32)
            .map(|i| out(&keys, &derive(200 + i)))
            .collect(),
        Msat::ZERO,
    )
    .unwrap();
    let locked = Proposal::new(keyset, inputs, point(19), outputs, Msat::ZERO, Some(lock)).unwrap();
    assert_eq!(locked.commitment_bytes().len(), MAX_BODY_BYTES);
    let plain = SignedProposal::sign(keyset, locked, Authorization::Plain, &owners).unwrap();
    assert!(plain.to_bytes().len() <= MAX_SIGNED_BYTES);

    for signed in [granted, plain] {
        let bytes = signed.to_bytes();
        let back = SignedProposal::from_bytes(keyset, &bytes).unwrap();
        assert_eq!(back.to_bytes(), bytes);
    }
}

#[test]
fn thirty_two_separate_grants_keep_independent_unlocks_and_valid_notes() {
    let (keys, base) = fixture();
    let keyset = keys.keyset();
    let mut unlocks = std::collections::BTreeSet::new();
    for i in 0..32 {
        let outputs = [derive(100 + 2 * i), derive(101 + 2 * i)];
        let proposal = Proposal::new(
            keyset,
            base.inputs().to_vec(),
            point(19),
            outputs.iter().map(|d| out(&keys, d)).collect(),
            Msat::ZERO,
            None,
        )
        .unwrap();
        let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
        assert!(unlocks.insert(prepared.offer().unlock_key));
        let signed = SignedProposal::sign(
            keyset,
            proposal,
            Authorization::Granted(Box::new(prepared.offer())),
            &owners(),
        )
        .unwrap();
        signed
            .open_granted_output(
                keyset,
                0,
                &outputs[0],
                &prepared.release(keyset, &signed).unwrap(),
            )
            .unwrap()
            .verify(keyset)
            .unwrap();
    }
    assert_eq!(unlocks.len(), 32);
    // Deliberately no admission/spent ledger: these are independent equation
    // cases, not acceptance of 32 payments consuming the same inputs.
}

#[test]
fn malformed_public_artifacts_are_not_owner_authorization() {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let original = PreparedGrant::new(&keys, &proposal).unwrap().offer();
    let mut empty = original.clone();
    empty.packets.clear();
    assert!(empty.commitment().is_err());
    assert!(empty.verify(keyset, &proposal).is_err());
    for field in 0..4 {
        let mut grant: Grant = original.clone();
        match field {
            0 => grant.unlock_key = Point([0; 33]),
            1 => grant.packets[0].u = Point([0; 33]),
            2 => grant.packets[0].v_tilde = Point([0; 33]),
            _ => grant.packets[0].v_tilde = Point([0xff; 33]),
        }
        assert!(SignedProposal::sign(
            keyset,
            proposal.clone(),
            Authorization::Granted(Box::new(grant)),
            &owners()
        )
        .is_err());
    }
}

/// A note opened from a grant, with the keyset it verifies under.
fn opened() -> (IssuerKeys, Note) {
    let (keys, proposal) = fixture();
    let keyset = keys.keyset();
    let prepared = PreparedGrant::new(&keys, &proposal).unwrap();
    let signed = SignedProposal::sign(
        keyset,
        proposal,
        Authorization::Granted(Box::new(prepared.offer())),
        &owners(),
    )
    .unwrap();
    let unlock = prepared.release(keyset, &signed).unwrap();
    let note = signed
        .open_granted_output(keyset, 0, &derive(10), &unlock)
        .unwrap();
    (keys, note)
}

#[test]
fn an_opened_notes_issuance_binds_each_of_its_fields() {
    let (keys, note) = opened();
    let keyset = keys.keyset();
    let opening = note.opening().unwrap();
    let Issued::Sealed {
        u,
        v_tilde,
        t,
        proof,
    } = *note.issued()
    else {
        panic!("a granted note is opened from its seal");
    };
    let check = |issued: Issued, opening: &licash::value::Opening, ctx, index| {
        Note::new(keyset, opening, ctx, index, issued).is_ok()
    };
    let (ctx, index) = (*note.ctx(), note.index());
    assert!(check(*note.issued(), &opening, ctx, index));
    // The released unlock, `U`, `Ṽ`, each proof scalar, the context and
    // the position are all bound.
    let mut released = t;
    released.0[31] ^= 1;
    for issued in [
        Issued::Sealed {
            u,
            v_tilde,
            t: released,
            proof,
        },
        Issued::Sealed {
            u: point(79),
            v_tilde,
            t,
            proof,
        },
        Issued::Sealed {
            u,
            v_tilde: point(79),
            t,
            proof,
        },
        Issued::Sealed {
            u,
            v_tilde,
            t,
            proof: {
                let mut p = proof;
                p.e.0[31] ^= 1;
                p
            },
        },
        Issued::Sealed {
            u,
            v_tilde,
            t,
            proof: {
                let mut p = proof;
                p.s_x.0[31] ^= 1;
                p
            },
        },
        Issued::Sealed {
            u,
            v_tilde,
            t,
            proof: {
                let mut p = proof;
                p.s_u.0[31] ^= 1;
                p
            },
        },
        Issued::Sealed {
            u,
            v_tilde,
            t,
            proof: {
                let mut p = proof;
                p.s_t.0[31] ^= 1;
                p
            },
        },
    ] {
        assert!(!check(issued, &opening, ctx, index));
    }
    assert!(!check(*note.issued(), &opening, [1; 32], index));
    assert!(!check(*note.issued(), &opening, ctx, index + 1));
    let mut wrong = opening.clone();
    wrong.v += 1;
    assert!(!check(*note.issued(), &wrong, ctx, index));
    let mut wrong = opening.clone();
    wrong.owner = point(31).x_only();
    assert!(!check(*note.issued(), &wrong, ctx, index));
    let mut wrong = opening;
    wrong.hold = point(31).x_only();
    assert!(!check(*note.issued(), &wrong, ctx, index));
}

#[test]
fn an_opened_note_roundtrips_whole_and_compact() {
    let (keys, note) = opened();
    let keyset = keys.keyset();
    assert_eq!(Note::from_bytes(keyset, &note.to_bytes()).unwrap(), note);
    let compact = note.to_compact_bytes();
    assert_eq!(
        Note::from_compact_bytes(
            keyset,
            note.message(),
            note.amount(),
            note.blinding(),
            &compact
        )
        .unwrap(),
        note
    );
    assert!(Note::from_bytes(IssuerKeys::random().keyset(), &note.to_bytes()).is_err());
}

/// The note an opened grant gives is spendable like any other: the payer of
/// the next spend shows it, and the hub that issued it verifies the show.
#[test]
fn an_opened_note_is_shown_in_the_next_spend() {
    let (keys, note) = opened();
    let keyset = keys.keyset();
    let next = Proposal::new(
        keyset,
        vec![note.message().clone()],
        point(23),
        vec![out(&keys, &derive(20))],
        Msat::ZERO,
        None,
    )
    .unwrap();
    let witness = SpendWitness::prove(
        keyset,
        &next,
        &[note.to_value().unwrap()],
        &[derive(20).opening().clone()],
    )
    .unwrap();
    witness.verify(keys.value(), &next).unwrap();
    // A note minted in public is shown the same way.
    let minted = credential(&keys, &derive(21));
    let again = Proposal::new(
        keyset,
        vec![derive(21).message().clone()],
        point(23),
        vec![out(&keys, &derive(22))],
        Msat::ZERO,
        None,
    )
    .unwrap();
    SpendWitness::prove(keyset, &again, &[minted], &[derive(22).opening().clone()])
        .unwrap()
        .verify(keys.value(), &again)
        .unwrap();
}
