//! `05-payments.json`: chapter 05, `docs/spec/05-payments.md`.

use crate::harness::File;
use hex::encode as h;
use k256::Scalar;
use licash::{
    address::{Ephemeral, OwnerKeys},
    authorization::{
        granted_digest, plain_digest, Authorization, Grant, GrantHead, PreparedGrant,
        SignedProposal, Unlock,
    },
    claim::Branch,
    crypto::{
        generator_mul, schnorr_sign, schnorr_verify, tagged_hash, x_only_pub, Point, ScalarBytes,
        Signature,
    },
    inquiry,
    note::{Derivation, IssuerKeys, Keyset, Message, Note},
    offer,
    spend::{body_id, Output, Proposal, ProposalId, SpendWitness},
    Error, Msat,
};
use serde_json::{json, Value};

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const CAROL: [u8; 32] = [3; 32];
const HUB_WALLET: [u8; 32] = [0x48; 32];
const SEED_B: [u8; 32] = [0xa5; 32];
const FUNDING: [u8; 32] = [0x41; 32];
const MAIN_EPH: [u8; 32] = [0x61; 32];
const ONE_EPH: [u8; 32] = [0x62; 32];
const DUST_EPH: [u8; 32] = [0x63; 32];
const OTHER_EPH: [u8; 32] = [0x64; 32];
const UNLOCK: Unlock = [0x7a; 32];
const OTHER_UNLOCK: Unlock = [0x7b; 32];
const NOT_ON_CURVE_X: &str = "0000000000000000000000000000000000000000000000000000000000000005";
const AT: u64 = 1_800_000_000;
const NOTE_AMOUNTS: [u64; 3] = [30_000, 20_000, 3_000];

fn seed_a() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn owner(seed: [u8; 32]) -> OwnerKeys {
    OwnerKeys::from_seed(&seed).unwrap()
}

fn ephemeral(a: [u8; 32]) -> Ephemeral {
    Ephemeral::from_scalar(ScalarBytes(a).to_scalar().unwrap()).unwrap()
}

fn point(n: u64) -> Point {
    Point::from_projective(&generator_mul(&Scalar::from(n)))
}

fn with(bytes: &[u8], at: usize, replacement: &[u8]) -> Vec<u8> {
    let mut b = bytes.to_vec();
    b[at..at + replacement.len()].copy_from_slice(replacement);
    b
}

fn flip(bytes: &[u8], at: usize) -> Vec<u8> {
    with(bytes, at, &[bytes[at] ^ 1])
}

fn ks(keys: &IssuerKeys) -> String {
    h(keys.keyset().to_bytes())
}

fn with_hub(mut input: Value, seed: [u8; 32]) -> Value {
    input["hub_index"] = json!(0);
    input["hub_seed"] = json!(h(seed));
    input
}

#[derive(Clone)]
struct Spec {
    keyset: Keyset,
    eph: Point,
    inputs: Vec<Message>,
    outputs: Vec<Output>,
    fee: u64,
}

impl Spec {
    fn build(&self) -> Result<Proposal, Error> {
        Proposal::new(
            &self.keyset,
            self.inputs.clone(),
            self.eph,
            self.outputs.clone(),
            Msat::from_msat(self.fee),
            None,
        )
    }

    fn input(&self) -> Value {
        let inputs: Vec<String> = self.inputs.iter().map(|m| h(m.to_bytes())).collect();
        let outputs: Vec<Value> = self
            .outputs
            .iter()
            .map(|o| json!({ "C": h(o.commitment().0), "masked": dec(o.masked_amount()) }))
            .collect();
        json!({
            "eph": h(self.eph.0), "fee": dec(self.fee), "inputs": inputs,
            "keyset": h(self.keyset.id()), "outputs": outputs,
        })
    }
}

struct Built {
    spec: Spec,
    proposal: Proposal,
    openings: Vec<Derivation>,
    notes: Vec<usize>,
}

fn build_spend(
    keys: &IssuerKeys,
    eph: [u8; 32],
    notes: &[usize],
    funding: &[Derivation],
    pays: &[(&OwnerKeys, u64)],
    fee: u64,
) -> Built {
    let e = ephemeral(eph);
    let openings: Vec<Derivation> = pays
        .iter()
        .enumerate()
        .map(|(position, (to, amount))| {
            e.derive(
                &to.address(),
                Msat::from_msat(*amount),
                Branch::Pay,
                position,
            )
            .unwrap()
        })
        .collect();
    let spec = Spec {
        keyset: keys.keyset().clone(),
        eph: e.public(),
        inputs: notes
            .iter()
            .map(|&i| funding[i].message().clone())
            .collect(),
        outputs: openings
            .iter()
            .map(|d| Output::from_derivation(keys.keyset(), d).unwrap())
            .collect(),
        fee,
    };
    let proposal = spec.build().unwrap();
    Built {
        spec,
        proposal,
        openings,
        notes: notes.to_vec(),
    }
}

fn issued_note(f: &File, name: &str, keys: &IssuerKeys, d: &Derivation, k: usize) -> Note {
    let keyset = keys.keyset();
    let ctx = [0x10 + k as u8; 32];
    f.kept(name, "note")
        .and_then(|b| Note::from_bytes(keyset, &b).ok())
        .filter(|n| {
            n.message() == d.message()
                && n.amount() == d.amount()
                && n.blinding() == &d.blinding()
                && n.ctx() == &ctx
        })
        .unwrap_or_else(|| {
            let issued = keys.value().issue(&ctx, 0, &d.commitment(keyset)).unwrap();
            Note::new(keyset, d.opening(), ctx, 0, issued).unwrap()
        })
}

fn witness_verifies(keys: &IssuerKeys, proposal: &Proposal, bytes: &[u8]) -> bool {
    SpendWitness::from_bytes(proposal, bytes)
        .and_then(|w| w.verify(keys.value(), proposal))
        .is_ok()
}

fn kept_witness(f: &File, name: &str, keys: &IssuerKeys, built: &Built, notes: &[Note]) -> Vec<u8> {
    f.kept(name, "witness")
        .filter(|b| witness_verifies(keys, &built.proposal, b))
        .unwrap_or_else(|| {
            let values: Vec<_> = built
                .notes
                .iter()
                .map(|&i| notes[i].to_value().unwrap())
                .collect();
            let openings: Vec<_> = built.openings.iter().map(|d| d.opening().clone()).collect();
            SpendWitness::prove(keys.keyset(), &built.proposal, &values, &openings)
                .unwrap()
                .to_bytes()
        })
}

fn kept_grant(
    f: &File,
    name: &str,
    field: &str,
    keys: &IssuerKeys,
    proposal: &Proposal,
    unlock: Unlock,
    not: Option<&Grant>,
) -> Grant {
    let t = ScalarBytes(unlock).to_scalar().unwrap();
    let key = Point::from_projective(&generator_mul(&t));
    f.kept(name, field)
        .and_then(|b| Grant::from_bytes(&b).ok())
        .filter(|g| g.verify(keys.keyset(), proposal).is_ok() && g.unlock_key == key)
        .filter(|g| not.is_none_or(|n| n != g))
        .unwrap_or_else(|| loop {
            let g = PreparedGrant::derive(keys, proposal, unlock)
                .unwrap()
                .offer();
            if not.is_none_or(|n| n != &g) {
                return g;
            }
        })
}

fn kept_signature(
    f: &File,
    name: &str,
    valid: impl Fn(&Signature) -> bool,
    make: impl FnOnce() -> Signature,
) -> Signature {
    f.kept(name, "signature")
        .and_then(|b| <[u8; 64]>::try_from(b).ok())
        .map(Signature)
        .filter(valid)
        .unwrap_or_else(make)
}

struct Scene {
    keys: IssuerKeys,
    other: IssuerKeys,
    alice: OwnerKeys,
    bob: OwnerKeys,
    funding: Vec<Derivation>,
    notes: Vec<Note>,
    main: Built,
    one: Built,
    dust: Built,
    variant: Proposal,
    witness: Vec<u8>,
    dust_witness: Vec<u8>,
    grant: Grant,
    other_grant: Grant,
    variant_grant: Grant,
    signed: SignedProposal,
    signed_plain: SignedProposal,
    hold: Vec<Signature>,
    hold_by_owner: Signature,
    inquiry: Signature,
}

impl Scene {
    fn new(f: &File) -> Scene {
        let keys = IssuerKeys::from_seed(&seed_a(), 0);
        let other = IssuerKeys::from_seed(&SEED_B, 0);
        let (alice, bob, hub_wallet) = (owner(ALICE), owner(BOB), owner(HUB_WALLET));
        let funding: Vec<Derivation> = NOTE_AMOUNTS
            .iter()
            .enumerate()
            .map(|(k, a)| {
                ephemeral(FUNDING)
                    .derive(&alice.address(), Msat::from_msat(*a), Branch::Pay, k)
                    .unwrap()
            })
            .collect();
        let notes: Vec<Note> = funding
            .iter()
            .enumerate()
            .map(|(k, d)| issued_note(f, &format!("inputs/alice-note-{k}"), &keys, d, k))
            .collect();
        let main = build_spend(
            &keys,
            MAIN_EPH,
            &[0, 1],
            &funding,
            &[(&bob, 21_000), (&alice, 27_000)],
            2_000,
        );
        let one = build_spend(
            &keys,
            ONE_EPH,
            &[0],
            &funding,
            &[(&bob, 20_000), (&alice, 9_000)],
            1_000,
        );
        let dust = build_spend(
            &keys,
            DUST_EPH,
            &[2],
            &funding,
            &[(&hub_wallet, 0)],
            NOTE_AMOUNTS[2],
        );
        let variant = Spec {
            fee: main.spec.fee + 1,
            ..main.spec.clone()
        }
        .build()
        .unwrap();
        let witness = kept_witness(f, "witness/two-inputs", &keys, &main, &notes);
        let dust_witness = kept_witness(f, "witness/dust-donation", &keys, &dust, &notes);
        let grant = kept_grant(
            f,
            "grant/two-outputs",
            "grant",
            &keys,
            &main.proposal,
            UNLOCK,
            None,
        );
        let other_grant = kept_grant(
            f,
            "head/same-spend-other-proofs",
            "grant",
            &keys,
            &main.proposal,
            UNLOCK,
            Some(&grant),
        );
        let variant_grant = kept_grant(
            f,
            "payer/refuse-grant-of-another-proposal",
            "grant",
            &keys,
            &variant,
            UNLOCK,
            None,
        );
        let owners: Vec<Scalar> = main
            .notes
            .iter()
            .map(|&i| {
                funding[i]
                    .ownership()
                    .owner_secret(alice.spend_secret())
                    .unwrap()
            })
            .collect();
        let sign = |name: &str, auth: Authorization| {
            f.kept(name, "signed")
                .and_then(|b| SignedProposal::from_bytes(keys.keyset(), &b).ok())
                .filter(|s| s.proposal() == &main.proposal && s.authorization() == &auth)
                .unwrap_or_else(|| {
                    SignedProposal::sign(
                        keys.keyset(),
                        main.proposal.clone(),
                        auth.clone(),
                        &owners,
                    )
                    .unwrap()
                })
        };
        let signed = sign(
            "signed/granted",
            Authorization::Granted(Box::new(grant.clone())),
        );
        let signed_plain = sign("signed/plain", Authorization::Plain);

        let id = main.proposal.id();
        let hold: Vec<Signature> = main
            .notes
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let message = funding[i].message();
                let key = funding[i].hold_key(alice.hold_root()).unwrap();
                kept_signature(
                    f,
                    &format!("hold/input-{k}"),
                    |s| offer::verify(&id, message, s).is_ok(),
                    || offer::sign(&id, message, &key).unwrap(),
                )
            })
            .collect();
        let m0 = funding[main.notes[0]].message();
        let hold_by_owner = kept_signature(
            f,
            "hold/refuse-signed-by-the-owner-key",
            |s| schnorr_verify(m0.owner(), &offer::digest(&id, m0), s).is_ok(),
            || schnorr_sign(&owners[0], &offer::digest(&id, m0)).unwrap(),
        );
        let hold0_key = funding[main.notes[0]].hold_key(alice.hold_root()).unwrap();
        let inquiry_message = funding[main.notes[0]].message();
        let inquiry = kept_signature(
            f,
            "inquiry/valid",
            |s| inquiry::verify(keys.keyset().id(), AT, inquiry_message, s, AT).is_ok(),
            || inquiry::sign(keys.keyset().id(), AT, inquiry_message, &hold0_key).unwrap(),
        );
        Scene {
            keys,
            other,
            alice,
            bob,
            funding,
            notes,
            main,
            one,
            dust,
            variant,
            witness,
            dust_witness,
            grant,
            other_grant,
            variant_grant,
            signed,
            signed_plain,
            hold,
            hold_by_owner,
            inquiry,
        }
    }

    fn message(&self, input: usize) -> &Message {
        self.funding[self.main.notes[input]].message()
    }
}

#[test]
fn payments() {
    let mut f = File::new("05-payments", "05-payments.md");
    let sc = Scene::new(&f);
    inputs(&mut f, &sc);
    proposals(&mut f, &sc);
    limits(&mut f, &sc);
    proposal_bytes(&mut f, &sc);
    witnesses(&mut f, &sc);
    hold_signatures(&mut f, &sc);
    grants(&mut f, &sc);
    authorizations(&mut f, &sc);
    releases(&mut f, &sc);
    payees(&mut f, &sc);
    inquiries(&mut f, &sc);
    dust(&mut f, &sc);
    f.check();
}

fn inputs(f: &mut File, sc: &Scene) {
    for (k, note) in sc.notes.iter().enumerate() {
        let bytes = note.to_bytes();
        assert_eq!(
            Note::from_bytes(sc.keys.keyset(), &bytes)
                .unwrap()
                .to_bytes(),
            bytes
        );
        f.vector(
            &format!("inputs/alice-note-{k}"),
            "Inputs",
            json!({ "keyset": ks(&sc.keys), "note": h(&bytes) }),
            json!({
                "amount": dec(note.amount().msat()),
                "identity": h(note.message().to_bytes()),
                "valid": true,
            }),
        );
    }
}

fn accepted(f: &mut File, name: &str, section: &str, spec: &Spec, with_bytes: bool) {
    let proposal = spec.build().unwrap();
    let bytes = proposal.commitment_bytes();
    assert_eq!(Proposal::from_commitment_bytes(&bytes).unwrap(), proposal);
    assert_eq!(
        bytes.len(),
        92 + 64 * spec.inputs.len() + 41 * spec.outputs.len()
    );
    assert_eq!(body_id(&bytes), proposal.id());
    let mut output =
        json!({ "id": h(proposal.id().as_bytes()), "length": bytes.len(), "valid": true });
    if with_bytes {
        output["bytes"] = json!(h(&bytes));
    }
    f.vector(name, section, spec.input(), output);
}

fn refused(f: &mut File, name: &str, section: &str, spec: &Spec) {
    assert!(spec.build().is_err(), "{name}");
    f.vector(name, section, spec.input(), valid(false));
}

fn proposals(f: &mut File, sc: &Scene) {
    accepted(f, "proposal/two-inputs", "Bytes", &sc.main.spec, true);
    accepted(f, "proposal/one-input", "Bytes", &sc.one.spec, true);

    let section = "Proposal id";
    for (name, built) in [("two-inputs", &sc.main), ("one-input", &sc.one)] {
        let bytes = built.proposal.commitment_bytes();
        f.vector(
            &format!("id/{name}"),
            section,
            json!({ "body": h(&bytes) }),
            json!({ "id": h(body_id(&bytes).as_bytes()) }),
        );
    }

    let section = "Binding";
    let main = &sc.main.spec;
    let mut swapped_inputs = main.clone();
    swapped_inputs.inputs.reverse();
    let mut swapped_outputs = main.clone();
    swapped_outputs.outputs.reverse();
    let variants = [
        (
            "fee-plus-one",
            Spec {
                fee: main.fee + 1,
                ..main.clone()
            },
        ),
        ("inputs-swapped", swapped_inputs),
        ("outputs-swapped", swapped_outputs),
        (
            "another-ephemeral",
            Spec {
                eph: ephemeral(OTHER_EPH).public(),
                ..main.clone()
            },
        ),
        (
            "another-keyset",
            Spec {
                keyset: sc.other.keyset().clone(),
                ..main.clone()
            },
        ),
    ];
    for (name, spec) in variants {
        assert_ne!(spec.build().unwrap().id(), sc.main.proposal.id(), "{name}");
        accepted(f, &format!("binding/{name}"), section, &spec, false);
    }
}

fn limits(f: &mut File, sc: &Scene) {
    let main = &sc.main.spec;
    let identity = |i: u64| {
        Message::new(
            x_only_pub(&Scalar::from(i)),
            x_only_pub(&Scalar::from(1_000 + i)),
        )
        .unwrap()
    };
    let output = |i: u64| Output::new(point(i), i).unwrap();

    let section = "Fee and limits";
    accepted(
        f,
        "fee/largest",
        section,
        &Spec {
            fee: (1 << 48) - 1,
            ..main.clone()
        },
        false,
    );
    refused(
        f,
        "fee/refuse-2-48",
        section,
        &Spec {
            fee: 1 << 48,
            ..main.clone()
        },
    );
    accepted(
        f,
        "limits/64-inputs",
        section,
        &Spec {
            inputs: (1..=64).map(identity).collect(),
            ..main.clone()
        },
        false,
    );
    refused(
        f,
        "limits/refuse-65-inputs",
        section,
        &Spec {
            inputs: (1..=65).map(identity).collect(),
            ..main.clone()
        },
    );
    accepted(
        f,
        "limits/64-outputs",
        section,
        &Spec {
            outputs: (1..=64).map(output).collect(),
            ..main.clone()
        },
        false,
    );
    refused(
        f,
        "limits/refuse-65-outputs",
        section,
        &Spec {
            outputs: (1..=65).map(output).collect(),
            ..main.clone()
        },
    );
    refused(
        f,
        "limits/refuse-no-inputs",
        section,
        &Spec {
            inputs: vec![],
            ..main.clone()
        },
    );
    refused(
        f,
        "limits/refuse-no-outputs",
        section,
        &Spec {
            outputs: vec![],
            ..main.clone()
        },
    );

    let mut twice = main.clone();
    twice.inputs[1] = twice.inputs[0].clone();
    refused(f, "inputs/refuse-duplicate", "Inputs", &twice);
    let mut twice = main.clone();
    twice.outputs[1] = twice.outputs[0];
    refused(f, "outputs/refuse-duplicate-commitment", "Outputs", &twice);
}

fn proposal_bytes(f: &mut File, sc: &Scene) {
    let body = sc.main.proposal.commitment_bytes();
    let inputs_at = 79;
    let outputs_at = inputs_at + 64 * 2 + 4;
    let fee_at = outputs_at + 41 * 2;
    let lock_at = fee_at + 8;
    assert_eq!(body.len(), lock_at + 1);
    let not_on_curve = hex::decode(NOT_ON_CURVE_X).unwrap();
    let cases: Vec<(&str, &str, Vec<u8>)> = vec![
        ("tag-version", "Bytes", flip(&body, 9)),
        ("one-byte-short", "Bytes", body[..body.len() - 1].to_vec()),
        ("trailing-byte", "Bytes", [&body[..], &[0]].concat()),
        ("input-count-zero", "Bytes", with(&body, 75, &[0; 4])),
        (
            "output-count-zero",
            "Bytes",
            with(&body, outputs_at - 4, &[0; 4]),
        ),
        ("ephemeral-identity", "Bytes", with(&body, 42, &[0; 33])),
        (
            "fee-2-48",
            "Fee and limits",
            with(&body, fee_at, &(1u64 << 48).to_be_bytes()),
        ),
        ("lock-kind-4", "Bytes", with(&body, lock_at, &[4])),
        (
            "lock-kind-1-without-terms",
            "Bytes",
            with(&body, lock_at, &[1]),
        ),
        (
            "input-owner-not-on-curve",
            "Inputs",
            with(&body, inputs_at, &not_on_curve),
        ),
        (
            "input-twice",
            "Inputs",
            with(&body, inputs_at + 64, &body[inputs_at..inputs_at + 64]),
        ),
        (
            "output-commitment-identity",
            "Outputs",
            with(&body, outputs_at, &[0; 33]),
        ),
        (
            "output-twice",
            "Outputs",
            with(&body, outputs_at + 41, &body[outputs_at..outputs_at + 41]),
        ),
    ];
    for (name, section, bytes) in cases {
        assert!(Proposal::from_commitment_bytes(&bytes).is_err(), "{name}");
        f.vector(
            &format!("bytes/refuse-{name}"),
            section,
            json!({ "proposal": h(bytes) }),
            valid(false),
        );
    }
}

fn witnesses(f: &mut File, sc: &Scene) {
    let section = "The witness";
    let body = sc.main.proposal.commitment_bytes();
    let hub = |proposal: &[u8], witness: &[u8]| {
        with_hub(
            json!({ "proposal": h(proposal), "witness": h(witness) }),
            seed_a(),
        )
    };
    assert_eq!(sc.witness.len(), 292 * 2 + 6289 * 2 + 96);
    assert!(witness_verifies(&sc.keys, &sc.main.proposal, &sc.witness));
    f.vector(
        "witness/two-inputs",
        section,
        hub(&body, &sc.witness),
        json!({ "length": sc.witness.len(), "valid": true }),
    );

    let dust_body = sc.dust.proposal.commitment_bytes();
    assert_eq!(sc.dust_witness.len(), 292 + 6289 + 96);
    assert!(witness_verifies(
        &sc.keys,
        &sc.dust.proposal,
        &sc.dust_witness
    ));
    f.vector(
        "witness/dust-donation",
        section,
        hub(&dust_body, &sc.dust_witness),
        json!({ "length": sc.dust_witness.len(), "valid": true }),
    );

    let mut swapped = sc.main.spec.clone();
    swapped.inputs.reverse();
    let swapped = swapped.build().unwrap();
    let bytes = &sc.witness;
    let cases: Vec<(&str, Proposal, Vec<u8>)> = vec![
        ("another-proposal", sc.variant.clone(), bytes.clone()),
        ("inputs-swapped", swapped, bytes.clone()),
        (
            "one-byte-short",
            sc.main.proposal.clone(),
            bytes[..bytes.len() - 1].to_vec(),
        ),
        (
            "shown-byte-flipped",
            sc.main.proposal.clone(),
            flip(bytes, 100),
        ),
    ];
    for (name, proposal, witness) in cases {
        assert!(!witness_verifies(&sc.keys, &proposal, &witness), "{name}");
        f.vector(
            &format!("witness/refuse-{name}"),
            section,
            hub(&proposal.commitment_bytes(), &witness),
            valid(false),
        );
    }
}

fn hold_signatures(f: &mut File, sc: &Scene) {
    let section = "Hold signatures";
    let id = sc.main.proposal.id();
    let input = |id: &[u8], note: &Message, sig: &Signature| json!({ "id": h(id), "note": h(note.to_bytes()), "signature": h(sig.0) });
    for (k, sig) in sc.hold.iter().enumerate() {
        let message = sc.message(k);
        let digest = tagged_hash("licash/offer/v1", &[id.as_bytes(), &message.to_bytes()]);
        assert_eq!(digest, offer::digest(&id, message));
        offer::verify(&id, message, sig).unwrap();
        f.vector(
            &format!("hold/input-{k}"),
            section,
            input(id.as_bytes(), message, sig),
            json!({ "digest": h(digest), "valid": true }),
        );
    }
    let owner_key = sc.funding[sc.main.notes[0]]
        .ownership()
        .owner_secret(sc.alice.spend_secret())
        .unwrap();
    assert!(offer::sign(&id, sc.message(0), &ScalarBytes::from_scalar(&owner_key)).is_err());

    let variant_id = sc.variant.id();
    let cases: Vec<(&str, [u8; 32], &Message, Signature)> = vec![
        (
            "another-proposal",
            *variant_id.as_bytes(),
            sc.message(0),
            sc.hold[0],
        ),
        ("another-note", *id.as_bytes(), sc.message(1), sc.hold[0]),
        (
            "flipped-signature",
            *id.as_bytes(),
            sc.message(0),
            Signature(
                with(&sc.hold[0].0, 10, &[sc.hold[0].0[10] ^ 1])
                    .try_into()
                    .unwrap(),
            ),
        ),
        (
            "signed-by-the-owner-key",
            *id.as_bytes(),
            sc.message(0),
            sc.hold_by_owner,
        ),
    ];
    for (name, id, message, sig) in cases {
        assert!(
            offer::verify(&ProposalId::from_bytes(id), message, &sig).is_err(),
            "{name}"
        );
        f.vector(
            &format!("hold/refuse-{name}"),
            section,
            input(&id, message, &sig),
            valid(false),
        );
    }
}

fn grant_input(grant: &Grant, proposal: &Proposal, keys: &IssuerKeys) -> Value {
    json!({
        "grant": h(grant.to_bytes().unwrap()), "keyset": ks(keys),
        "proposal": h(proposal.commitment_bytes()), "unlock": h(UNLOCK),
    })
}

fn grants(f: &mut File, sc: &Scene) {
    let keyset = sc.keys.keyset();
    let proposal = &sc.main.proposal;
    let grant = &sc.grant;
    let bytes = grant.to_bytes().unwrap();
    assert_eq!(bytes.len(), 111 + 194 * 2);
    assert_eq!(&Grant::from_bytes(&bytes).unwrap(), grant);
    grant.verify(keyset, proposal).unwrap();
    let t = ScalarBytes(UNLOCK).to_scalar().unwrap();
    let unlock_key = Point::from_projective(&generator_mul(&t));
    assert_eq!(grant.unlock_key, unlock_key);

    let packets: Vec<String> = (0..2)
        .map(|i| h(&bytes[111 + 194 * i..111 + 194 * (i + 1)]))
        .collect();
    f.vector(
        "grant/two-outputs",
        "The grant",
        grant_input(grant, proposal, &sc.keys),
        json!({
            "keyset": h(grant.keyset), "length": bytes.len(), "packets": packets,
            "proposal": h(grant.proposal.as_bytes()), "unlock_key": h(unlock_key.0),
            "valid": true,
        }),
    );

    f.vector(
        "sealing/unlock-key",
        "Sealing",
        json!({ "unlock": h(UNLOCK) }),
        json!({ "unlock_key": h(unlock_key.0) }),
    );

    let section = "The head and its commitment";
    for (name, g) in [
        ("two-outputs", grant),
        ("same-spend-other-proofs", &sc.other_grant),
    ] {
        let head = g.head().unwrap();
        let rest = tagged_hash("licash/grant/v3", &[&g.to_bytes().unwrap()]);
        assert_eq!(head.rest, rest);
        assert_eq!(head.to_bytes().len(), 65);
        assert_eq!(
            g.commitment().unwrap(),
            tagged_hash("licash/grant-commitment/v3", &[&head.to_bytes()])
        );
        f.vector(
            &format!("head/{name}"),
            section,
            json!({ "grant": h(g.to_bytes().unwrap()) }),
            json!({
                "commitment": h(g.commitment().unwrap()), "head": h(head.to_bytes()),
                "rest": h(head.rest), "unlock_key": h(head.unlock_key.0),
            }),
        );
    }
    assert_eq!(sc.other_grant.unlock_key, grant.unlock_key);
    assert_ne!(
        sc.other_grant.head().unwrap().rest,
        grant.head().unwrap().rest
    );

    let section = "What the payer verifies";
    f.vector(
        "payer/valid",
        section,
        grant_input(grant, proposal, &sc.keys),
        json!({ "valid": true }),
    );
    let mut one_packet = grant.clone();
    one_packet.packets.truncate(1);
    let mut identity_key = grant.clone();
    identity_key.unlock_key = Point([0; 33]);
    let cases: Vec<(&str, Vec<u8>, &IssuerKeys)> = vec![
        (
            "grant-of-another-proposal",
            sc.variant_grant.to_bytes().unwrap(),
            &sc.keys,
        ),
        ("another-keyset", bytes.clone(), &sc.other),
        (
            "packet-proof-flipped",
            flip(&bytes, bytes.len() - 1),
            &sc.keys,
        ),
        ("packet-point-flipped", flip(&bytes, 111 + 40), &sc.keys),
        (
            "one-packet-for-two-outputs",
            one_packet.to_bytes().unwrap(),
            &sc.keys,
        ),
        (
            "unlock-key-identity",
            identity_key.to_bytes().unwrap(),
            &sc.keys,
        ),
    ];
    for (name, grant_bytes, keys) in cases {
        let ok = Grant::from_bytes(&grant_bytes)
            .and_then(|g| g.verify(keys.keyset(), proposal))
            .is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("payer/refuse-{name}"),
            section,
            json!({
                "grant": h(grant_bytes), "keyset": ks(keys),
                "proposal": h(proposal.commitment_bytes()),
            }),
            valid(false),
        );
    }

    let section = "The grant";
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("tag-version", flip(&bytes, 9)),
        ("one-byte-short", bytes[..bytes.len() - 1].to_vec()),
        ("trailing-byte", [&bytes[..], &[0]].concat()),
        ("packet-count-zero", with(&bytes, 107, &[0; 4])),
    ];
    for (name, grant_bytes) in cases {
        assert!(Grant::from_bytes(&grant_bytes).is_err(), "{name}");
        f.vector(
            &format!("grant/refuse-{name}"),
            section,
            json!({ "grant": h(grant_bytes) }),
            valid(false),
        );
    }

    let zero = [0u8; 32];
    let above = [0xff; 32];
    for (name, unlock, ok) in [
        ("valid", UNLOCK, true),
        ("another-scalar", OTHER_UNLOCK, false),
        ("zero", zero, false),
        ("not-below-the-group-order", above, false),
    ] {
        let result = grant.verify_unlock(keyset, &unlock).is_ok();
        assert_eq!(result, ok, "{name}");
        f.vector(
            &format!("unlock/{name}"),
            section,
            json!({ "keyset": ks(&sc.keys), "unlock": h(unlock), "unlock_key": h(grant.unlock_key.0) }),
            valid(ok),
        );
    }
}

fn authorizations(f: &mut File, sc: &Scene) {
    let id = sc.main.proposal.id();
    let head = sc.grant.head().unwrap();
    let plain = plain_digest(&id);
    assert_eq!(
        plain,
        tagged_hash("licash/authorize-plain/v2", &[id.as_bytes()])
    );
    f.vector(
        "authorization/plain",
        "Authorization",
        json!({ "id": h(id.as_bytes()) }),
        json!({ "digest": h(plain) }),
    );
    let granted = granted_digest(&id, &head);
    assert_eq!(
        granted,
        tagged_hash(
            "licash/authorize-grant/v3",
            &[id.as_bytes(), &head.commitment()]
        )
    );
    assert_eq!(GrantHead::from_bytes(&head.to_bytes()), head);
    f.vector(
        "authorization/granted",
        "Authorization",
        json!({ "head": h(head.to_bytes()), "id": h(id.as_bytes()) }),
        json!({ "commitment": h(head.commitment()), "digest": h(granted) }),
    );

    let section = "Signed proposal";
    let keyset = sc.keys.keyset();
    let plen = sc.main.proposal.commitment_bytes().len();
    let glen = sc.grant.to_bytes().unwrap().len();
    for (name, signed, digest) in [
        ("granted", &sc.signed, granted),
        ("plain", &sc.signed_plain, plain),
    ] {
        let bytes = signed.to_bytes();
        let expected = if name == "granted" {
            23 + plen + glen + 64 * 2
        } else {
            19 + plen + 64 * 2
        };
        assert_eq!(bytes.len(), expected);
        let decoded = SignedProposal::from_bytes(keyset, &bytes).unwrap();
        assert_eq!(decoded.to_bytes(), bytes);
        for (message, sig) in signed.proposal().inputs().iter().zip(signed.signatures()) {
            schnorr_verify(message.owner(), &digest, sig).unwrap();
        }
        let signatures: Vec<String> = signed.signatures().iter().map(|s| h(s.0)).collect();
        let mut output = json!({
            "authorization": u8::from(name == "granted"), "digest": h(digest),
            "id": h(id.as_bytes()), "length": bytes.len(),
            "proposal": h(signed.proposal().commitment_bytes()),
            "signatures": signatures, "valid": true,
        });
        if name == "granted" {
            output["grant"] = json!(h(sc.grant.to_bytes().unwrap()));
        }
        f.vector(
            &format!("signed/{name}"),
            section,
            json!({ "keyset": ks(&sc.keys), "signed": h(&bytes) }),
            output,
        );
    }

    let bytes = sc.signed.to_bytes();
    let grant_at = 10 + 4 + plen + 1 + 4;
    let count_at = bytes.len() - 128 - 4;
    let (s0, s1) = (bytes.len() - 128, bytes.len() - 64);
    let swapped = [&bytes[..s0], &bytes[s1..], &bytes[s0..s1]].concat();
    let fee_at = 14 + 79 + 64 * 2 + 4 + 41 * 2;
    let cases: Vec<(&str, Vec<u8>, &IssuerKeys)> = vec![
        ("tag-version", flip(&bytes, 9), &sc.keys),
        (
            "one-byte-short",
            bytes[..bytes.len() - 1].to_vec(),
            &sc.keys,
        ),
        ("trailing-byte", [&bytes[..], &[0]].concat(), &sc.keys),
        (
            "authorization-2",
            with(&bytes, 10 + 4 + plen, &[2]),
            &sc.keys,
        ),
        (
            "one-signature-counted",
            with(&bytes, count_at, &1u32.to_be_bytes()),
            &sc.keys,
        ),
        ("signature-flipped", flip(&bytes, bytes.len() - 1), &sc.keys),
        ("signatures-swapped", swapped, &sc.keys),
        (
            "grant-of-another-proposal",
            with(&bytes, grant_at, &sc.variant_grant.to_bytes().unwrap()),
            &sc.keys,
        ),
        ("proposal-fee-changed", flip(&bytes, fee_at + 7), &sc.keys),
        ("another-keyset", bytes.clone(), &sc.other),
    ];
    for (name, signed_bytes, keys) in cases {
        assert!(
            SignedProposal::from_bytes(keys.keyset(), &signed_bytes).is_err(),
            "{name}"
        );
        f.vector(
            &format!("signed/refuse-{name}"),
            section,
            json!({ "keyset": ks(keys), "signed": h(signed_bytes) }),
            valid(false),
        );
    }
}

fn releases(f: &mut File, sc: &Scene) {
    let keyset = sc.keys.keyset();
    let section = "Release";
    let input = |grant: &Grant, signed: &SignedProposal, unlock: Unlock| {
        json!({
            "grant": h(grant.to_bytes().unwrap()), "keyset": ks(&sc.keys),
            "signed": h(signed.to_bytes()), "unlock": h(unlock),
        })
    };
    sc.grant
        .verify_release(keyset, &sc.signed, &UNLOCK)
        .unwrap();
    f.vector(
        "release/valid",
        section,
        input(&sc.grant, &sc.signed, UNLOCK),
        json!({ "unlock": h(UNLOCK), "valid": true }),
    );
    let cases: Vec<(&str, &Grant, &SignedProposal, Unlock)> = vec![
        ("another-unlock", &sc.grant, &sc.signed, OTHER_UNLOCK),
        ("zero-unlock", &sc.grant, &sc.signed, [0; 32]),
        (
            "another-grant-of-the-spend",
            &sc.other_grant,
            &sc.signed,
            UNLOCK,
        ),
        ("plain-authorization", &sc.grant, &sc.signed_plain, UNLOCK),
    ];
    for (name, grant, signed, unlock) in cases {
        assert!(
            grant.verify_release(keyset, signed, &unlock).is_err(),
            "{name}"
        );
        f.vector(
            &format!("release/refuse-{name}"),
            "Checks of a release",
            input(grant, signed, unlock),
            valid(false),
        );
    }
}

fn payee(
    keys: &IssuerKeys,
    wallet: &OwnerKeys,
    signed_bytes: &[u8],
    unlock: &Unlock,
) -> Result<Vec<Value>, Error> {
    let keyset = keys.keyset();
    let signed = SignedProposal::from_bytes(keyset, signed_bytes)?;
    let Authorization::Granted(grant) = signed.authorization() else {
        return Err(Error::Protocol("not granted".into()));
    };
    grant.verify_unlock(keyset, unlock)?;
    let mut notes = vec![];
    for received in wallet.scan_key().receive(keyset, signed.proposal())? {
        if received.branch != Branch::Pay {
            continue;
        }
        let position = received.position as usize;
        let note = signed.open_granted_output(keyset, position, &received.derivation, unlock)?;
        note.verify(keyset)?;
        notes.push(json!({
            "amount": dec(received.derivation.amount().msat()),
            "identity": h(note.message().to_bytes()),
            "note": h(note.to_bytes()),
            "position": position,
        }));
    }
    if notes.is_empty() {
        return Err(Error::Protocol("pays the payee nothing".into()));
    }
    Ok(notes)
}

fn payees(f: &mut File, sc: &Scene) {
    let section = "What the payee checks";
    let signed = sc.signed.to_bytes();
    let cases = vec![
        ("bob", BOB, signed.clone(), UNLOCK, true),
        ("alice-change", ALICE, signed.clone(), UNLOCK, true),
        (
            "refuse-another-address",
            CAROL,
            signed.clone(),
            UNLOCK,
            false,
        ),
        (
            "refuse-another-unlock",
            BOB,
            signed.clone(),
            OTHER_UNLOCK,
            false,
        ),
        (
            "refuse-plain-authorization",
            BOB,
            sc.signed_plain.to_bytes(),
            UNLOCK,
            false,
        ),
        (
            "refuse-signature-flipped",
            BOB,
            flip(&signed, signed.len() - 1),
            UNLOCK,
            false,
        ),
    ];
    for (name, seed, bytes, unlock, ok) in cases {
        let result = payee(&sc.keys, &owner(seed), &bytes, &unlock);
        assert_eq!(result.is_ok(), ok, "{name}");
        let output = match result {
            Ok(notes) => json!({ "notes": notes, "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("payee/{name}"),
            section,
            json!({
                "keyset": ks(&sc.keys), "signed": h(bytes), "unlock": h(unlock),
                "wallet_seed": h(seed),
            }),
            output,
        );
    }
}

fn inquiries(f: &mut File, sc: &Scene) {
    let section = "Inquiries";
    let keyset = *sc.keys.keyset().id();
    let message = sc.message(0);
    let sig = sc.inquiry;
    let input = |keyset: &[u8; 32], at: u64, note: &Message, sig: &Signature, now: u64| {
        json!({
            "at": dec(at), "keyset": h(keyset), "note": h(note.to_bytes()),
            "now": dec(now), "signature": h(sig.0),
        })
    };
    let digest = tagged_hash(
        "licash/inquiry/v1",
        &[&keyset, &AT.to_be_bytes(), &message.to_bytes()],
    );
    assert_eq!(digest, inquiry::digest(&keyset, AT, message));
    inquiry::verify(&keyset, AT, message, &sig, AT).unwrap();
    f.vector(
        "inquiry/valid",
        section,
        input(&keyset, AT, message, &sig, AT),
        json!({ "digest": h(digest), "valid": true }),
    );
    inquiry::verify(&keyset, AT, message, &sig, AT + inquiry::WINDOW).unwrap();
    f.vector(
        "inquiry/at-the-edge-of-the-window",
        section,
        input(&keyset, AT, message, &sig, AT + inquiry::WINDOW),
        json!({ "digest": h(digest), "valid": true }),
    );
    let flipped = Signature(flip(&sig.0, 10).try_into().unwrap());
    let cases = vec![
        (
            "past-the-window",
            keyset,
            AT,
            message,
            sig,
            AT + inquiry::WINDOW + 1,
        ),
        (
            "before-the-window",
            keyset,
            AT,
            message,
            sig,
            AT - inquiry::WINDOW - 1,
        ),
        (
            "another-keyset",
            *sc.other.keyset().id(),
            AT,
            message,
            sig,
            AT,
        ),
        ("another-time", keyset, AT + 1, message, sig, AT),
        ("another-note", keyset, AT, sc.message(1), sig, AT),
        ("flipped-signature", keyset, AT, message, flipped, AT),
    ];
    for (name, keyset, at, note, sig, now) in cases {
        assert!(
            inquiry::verify(&keyset, at, note, &sig, now).is_err(),
            "{name}"
        );
        f.vector(
            &format!("inquiry/refuse-{name}"),
            section,
            input(&keyset, at, note, &sig, now),
            valid(false),
        );
    }
}

fn hub_takes(keys: &IssuerKeys, wallet: &OwnerKeys, proposal: &Proposal) -> Vec<Value> {
    let received = wallet.scan_key().receive(keys.keyset(), proposal).unwrap();
    let ours = proposal.lock().is_none()
        && proposal.outputs().len() == 1
        && received.len() == 1
        && received[0].position == 0
        && received[0].derivation.amount() == Msat::ZERO;
    if !ours {
        return vec![];
    }
    vec![json!({ "amount": dec(0), "position": 0 })]
}

fn dust(f: &mut File, sc: &Scene) {
    let section = "Dust donations";
    let hub_wallet = owner(HUB_WALLET);
    let spec = &sc.dust.spec;
    let proposal = &sc.dust.proposal;
    assert_eq!(
        Msat::from_msat(spec.fee),
        sc.notes[sc.dust.notes[0]].amount()
    );
    let taken = hub_takes(&sc.keys, &hub_wallet, proposal);
    assert_eq!(taken.len(), 1);
    let bytes = proposal.commitment_bytes();
    let mut input = spec.input();
    input["wallet_seed"] = json!(h(HUB_WALLET));
    f.vector(
        "dust/donation",
        section,
        input,
        json!({
            "bytes": h(&bytes), "id": h(proposal.id().as_bytes()),
            "length": bytes.len(), "received": taken, "valid": true,
        }),
    );

    let to_bob = ephemeral(DUST_EPH)
        .derive(&sc.bob.address(), Msat::ZERO, Branch::Pay, 0)
        .unwrap();
    let spec = Spec {
        outputs: vec![Output::from_derivation(sc.keys.keyset(), &to_bob).unwrap()],
        ..spec.clone()
    };
    let proposal = spec.build().unwrap();
    assert!(hub_takes(&sc.keys, &hub_wallet, &proposal).is_empty());
    let mut input = spec.input();
    input["wallet_seed"] = json!(h(HUB_WALLET));
    f.vector(
        "dust/refuse-output-not-the-hubs",
        section,
        input,
        valid(false),
    );

    let mut two = sc.dust.spec.clone();
    let second = ephemeral(DUST_EPH)
        .derive(&hub_wallet.address(), Msat::ZERO, Branch::Pay, 1)
        .unwrap();
    two.outputs
        .push(Output::from_derivation(sc.keys.keyset(), &second).unwrap());
    let proposal = two.build().unwrap();
    assert!(hub_takes(&sc.keys, &hub_wallet, &proposal).is_empty());
    let mut input = two.input();
    input["wallet_seed"] = json!(h(HUB_WALLET));
    f.vector("dust/refuse-two-outputs", section, input, valid(false));
}
