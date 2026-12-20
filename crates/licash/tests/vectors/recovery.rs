//! `10-recovery.json`: chapter 10, `docs/spec/10-recovery.md`.

use crate::harness::File;
use hex::encode as h;
use k256::Scalar;
use licash::{
    address::{Ephemeral, OwnerKeys},
    authorization::{Authorization, GrantHead, SignedProposal},
    base::{Base, ChainTerms, Close, Fees, GraphTerms, Limits, Parts, Party, Recipe},
    chain::{Chain, Checkpoint, Conflict, Inclusion, TxReference},
    claim::{self, Branch, Item, UnsignedClaim},
    crypto::{generator_mul, schnorr_verify, tagged_hash, Point, ScalarBytes, Signature},
    hold::Record,
    note::{Derivation, IssuerKeys, Keyset, Message, Note},
    recovery::{
        self, disclosed_in_time, disclosures, evidence_from_bytes, evidence_to_bytes, Evidence,
        Filing, Format, Publication, Witness,
    },
    request::Request,
    spend::{ChainProfile, Output, Proposal, ProposalId},
    Msat,
};
use serde_json::{json, Value};

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const EPHEMERAL: [u8; 32] = [0x31; 32];
const SPEND_EPHEMERAL: [u8; 32] = [0x32; 32];
const NOTE_CTX: [u8; 32] = [0x77; 32];
const OTHER_BASE: [u8; 32] = [0x99; 32];
const LIMIT: usize = 128;
const CAP: u32 = 4 * claim::MAX_ITEMS as u32;
const GRAPH: u32 = 21;
const AMOUNTS: [u64; 5] = [60_000, 30_000, 10_000, 1_500, 1_500];

fn seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn point(n: u64) -> Point {
    Point::from_projective(&generator_mul(&Scalar::from(n)))
}

fn party(value: u64) -> Party {
    let mut script = vec![0x51, 0x20];
    script.extend(point(value + 3).x_only());
    Party {
        funding: point(value).x_only(),
        payment: point(value + 1).x_only(),
        delayed: point(value + 2).x_only(),
        payout_script: script,
    }
}

#[derive(Clone, Copy)]
struct Windows {
    to_self_delay: u16,
    deadline_margin: u32,
    request_height: u32,
    close_height: u32,
    response: u16,
    publication: u16,
    contest: u16,
    assert: u16,
    challenge: u16,
    answer: u16,
    work_depth: u32,
    max_headers: u32,
}

const WINDOWS: Windows = Windows {
    to_self_delay: 6,
    deadline_margin: 8,
    request_height: 800,
    close_height: 1_000,
    response: 12,
    publication: 3,
    contest: 12,
    assert: 12,
    challenge: 24,
    answer: 12,
    work_depth: 6,
    max_headers: 1_000,
};

impl Windows {
    fn input(&self) -> Value {
        json!({
            "answer_window": self.answer, "assert_window": self.assert,
            "checkpoint_height": 0, "close_height": self.close_height,
            "contest_window": self.contest, "deadline_margin": self.deadline_margin,
            "max_headers": self.max_headers, "publication_window": self.publication,
            "request_height": self.request_height, "response_window": self.response,
            "to_self_delay": self.to_self_delay, "work_depth": self.work_depth,
            "challenge_window": self.challenge,
        })
    }
}

fn parts(id: u32, keyset: Keyset, w: &Windows) -> Parts {
    let mut deposit = [31; 36];
    deposit[32..].copy_from_slice(&7u32.to_le_bytes());
    let slim = recovery::reserve_free(id);
    Parts {
        nonce: [53; 32],
        holder_wots: [5; 32],
        funded: [1; 32],
        claim_key: point(19).x_only(),
        keyset,
        deposit,
        cap: CAP,
        parties: [party(23), party(29)],
        graph: GraphTerms {
            id,
            unit_sats: 1,
            bits: 21,
            low_bits: 9,
            deposit_units: 4,
            close_height: w.close_height,
            reserve_alice: if slim { 0 } else { 20_000 },
            reserve_hub: 100_000,
            to_self_delay: w.to_self_delay,
            commit_fee: 1_000,
            presign_fee: 1_000,
            dust: 330,
            delta: 6,
            delta_prime: 6,
            deadline_margin: w.deadline_margin,
            request_height: w.request_height,
            response_window: w.response,
            publication_window: w.publication,
            contest_window: w.contest,
            assert_window: w.assert,
            challenge_window: w.challenge,
            answer_window: w.answer,
        },
        recipe: Recipe {
            graph_version: 3,
            program: [11; 32],
            setup: [13; 32],
            instances: 4,
            kept: 2,
        },
        chain: ChainTerms {
            checkpoint: genesis(),
            funding_depth: 1,
            work_depth: w.work_depth,
            max_headers: w.max_headers,
        },
        limits: Limits {
            max_transaction_bytes: 100_000,
            max_publication_bytes: 64_000,
            max_authorizations: LIMIT as u32,
            max_source_inputs: 128,
        },
        fees: Fees {
            max_rate_sat_per_kvb: 10_000,
            opening_fee_quote: 3_000,
        },
        close: match slim {
            true => Close {
                script: vec![],
                fee: 0,
            },
            false => Close {
                script: vec![0x51, 0x20, 3, 3, 3],
                fee: 1_000,
            },
        },
    }
}

fn genesis() -> Checkpoint {
    Checkpoint::genesis(ChainProfile::Core30DefaultRegtest).unwrap()
}

fn graph_terms(id: u32, publication_window: u16) -> GraphTerms {
    let mut graph = parts(
        id,
        IssuerKeys::from_seed(&seed(), 0).keyset().clone(),
        &WINDOWS,
    )
    .graph;
    graph.publication_window = publication_window;
    graph
}

struct Env {
    hub: IssuerKeys,
    alice: OwnerKeys,
    bob: OwnerKeys,
    ds: Vec<Derivation>,
    base: Base,
}

impl Env {
    fn new() -> Env {
        let hub = IssuerKeys::from_seed(&seed(), 0);
        let alice = OwnerKeys::from_seed(&ALICE).unwrap();
        let bob = OwnerKeys::from_seed(&BOB).unwrap();
        let payer = ephemeral(EPHEMERAL);
        let ds = AMOUNTS
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let amount = Msat::from_msat(*v);
                payer
                    .derive(&alice.address(), amount, Branch::Pay, i)
                    .unwrap()
            })
            .collect();
        let base = Base::new(parts(GRAPH, hub.keyset().clone(), &WINDOWS)).unwrap();
        Env {
            hub,
            alice,
            bob,
            ds,
            base,
        }
    }

    fn keyset(&self) -> &Keyset {
        self.hub.keyset()
    }

    fn message(&self, n: usize) -> Message {
        self.ds[n].message().clone()
    }

    fn settled(&self, n: usize) -> Item {
        let d = &self.ds[n];
        Item::Settled {
            message: d.message().clone(),
            amount: d.amount(),
            blinding: d.blinding(),
        }
    }

    fn context(&self, base: [u8; 32]) -> claim::Context {
        claim::Context {
            base,
            deposit: self.base.parts().deposit,
            cap: CAP,
        }
    }

    fn claim(&self, base: [u8; 32], notes: &[usize], amount: u32) -> UnsignedClaim {
        let mut items: Vec<Item> = notes.iter().map(|&n| self.settled(n)).collect();
        items.sort_by(|a, b| a.message().cmp(b.message()));
        let mut authorizations: Vec<Message> = items.iter().map(|i| i.message().clone()).collect();
        authorizations.sort();
        UnsignedClaim::new(
            self.context(base),
            self.keyset(),
            amount,
            claim::Parts {
                items,
                sources: vec![],
                activations: vec![],
                authorizations,
            },
            LIMIT,
        )
        .unwrap()
    }

    fn hold_keys(&self, notes: &[usize]) -> Vec<(Message, ScalarBytes)> {
        notes
            .iter()
            .map(|&n| {
                let key = self.ds[n].hold_key(self.alice.hold_root()).unwrap();
                (self.message(n), key)
            })
            .collect()
    }

    fn position(&self, claim: &UnsignedClaim, n: usize) -> u32 {
        let at = claim
            .parts()
            .items
            .iter()
            .position(|i| i.message() == self.ds[n].message())
            .unwrap();
        at as u32
    }

    fn request(&self, claim: &UnsignedClaim) -> Request {
        Request {
            amount: claim.amount(),
            claim_digest: *claim.digest(),
        }
    }

    fn note(&self, n: usize) -> Note {
        let d = &self.ds[n];
        let issued = (self.hub.value())
            .issue(&NOTE_CTX, 0, &d.commitment(self.keyset()))
            .unwrap();
        Note::new(self.keyset(), d.opening(), NOTE_CTX, 0, issued).unwrap()
    }

    fn chain(&self) -> Chain {
        let cp = genesis();
        Chain::verify(cp.clone(), &cp.commitment(), vec![], 100).unwrap()
    }

    /// The filing of `notes` claiming `amount`, the committed bytes of
    /// `vector` while they still decode, verify and are the same claim.
    fn filing(&self, f: &File, vector: &str, notes: &[usize], amount: u32) -> (Vec<u8>, Request) {
        let claim = self.claim(self.base.digest(), notes, amount);
        let request = self.request(&claim);
        let sound = |bytes: &[u8]| {
            let Ok(filing) = Filing::from_bytes(Format::Tx, self.keyset(), LIMIT, bytes) else {
                return false;
            };
            let owed = recovery::owed(&self.base, &request, bytes, &[], &self.chain());
            filing.publication().claim().digest() == claim.digest()
                && owed.is_ok_and(|o| o.invalid == 0 && o.ineligible.is_none())
        };
        if let Some(kept) = f.kept(vector, "filing").filter(|b| sound(b)) {
            return (kept, request);
        }
        let publication = Publication::sign(claim.clone(), &self.hold_keys(notes), LIMIT).unwrap();
        let witness = Witness {
            notes: claim
                .parts()
                .items
                .iter()
                .map(|item| {
                    let n = (0..AMOUNTS.len())
                        .find(|&n| self.ds[n].message() == item.message())
                        .unwrap();
                    self.note(n)
                })
                .collect(),
            sources: vec![],
            activations: vec![],
            funded: vec![],
        };
        let bytes = Filing::new(publication, witness)
            .unwrap()
            .to_bytes(Format::Tx);
        assert!(sound(&bytes));
        (bytes, request)
    }

    /// A spend of the one note `n` to Bob, signed by Alice, the committed
    /// bytes of `vector` while they decode and are the same spend.
    fn spend(&self, f: &File, vector: &str, n: usize) -> SignedProposal {
        let keyset = self.keyset();
        let to = ephemeral(SPEND_EPHEMERAL)
            .derive(&self.bob.address(), self.ds[n].amount(), Branch::Pay, n)
            .unwrap();
        let proposal = Proposal::new(
            keyset,
            vec![self.message(n)],
            ephemeral(SPEND_EPHEMERAL).public(),
            vec![Output::from_derivation(keyset, &to).unwrap()],
            Msat::ZERO,
            None,
        )
        .unwrap();
        f.kept(vector, "signed")
            .and_then(|b| SignedProposal::from_bytes(keyset, &b).ok())
            .filter(|s| s.proposal() == &proposal && s.authorization() == &Authorization::Plain)
            .unwrap_or_else(|| {
                let owner = (self.ds[n].ownership())
                    .owner_secret(self.alice.spend_secret())
                    .unwrap();
                SignedProposal::sign(keyset, proposal, Authorization::Plain, &[owner]).unwrap()
            })
    }

    /// The hold signature of note `n` for the claim of `notes` under another
    /// `base`, the committed one of `vector` while it verifies.
    fn second_claim(&self, f: &File, vector: &str, base: [u8; 32], n: usize) -> Evidence {
        let amount = (self.ds[n].amount().msat() / 1000) as u32;
        let claim = self.claim(base, &[n], amount);
        let context = claim.hold_context();
        let message = self.message(n);
        let digest = context.signing_digest(&message);
        let kept = f
            .kept(vector, "signature")
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
            .map(Signature)
            .filter(|s| schnorr_verify(message.hold(), &digest, s).is_ok());
        let sig = kept.unwrap_or_else(|| {
            let publication = Publication::sign(claim, &self.hold_keys(&[n]), LIMIT).unwrap();
            publication.held().records()[0].sig
        });
        Evidence::SecondClaim {
            context,
            record: Record { message, sig },
        }
    }
}

fn ephemeral(a: [u8; 32]) -> Ephemeral {
    Ephemeral::from_scalar(ScalarBytes(a).to_scalar().unwrap()).unwrap()
}

fn list(evidence: &[Evidence]) -> Vec<u8> {
    evidence_to_bytes(evidence)
}

fn bytes32(n: u8) -> [u8; 32] {
    [n; 32]
}

fn source_id(n: u8) -> ProposalId {
    ProposalId::from_bytes(bytes32(n))
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Legacy => "legacy",
        Format::Compact => "compact",
        Format::Lean => "lean",
        Format::Tx => "tx",
    }
}

#[test]
fn recovery_vectors() {
    let mut f = File::new("10-recovery", "10-recovery.md");
    let env = Env::new();
    bands(&mut f);
    windows(&mut f);
    disclosure_window(&mut f);
    evidence_pieces(&mut f, &env);
    evidence_readers(&mut f, &env);
    disclosure_bytes(&mut f, &env);
    owed(&mut f, &env);
    f.check();
}

fn bands(f: &mut File) {
    for id in 8..=23u32 {
        f.vector(
            &format!("band/graph-{id}"),
            "Where the rules change",
            json!({ "graph_id": id }),
            json!({
                "chained": recovery::chained(id), "disclose_by": recovery::disclose_by(id),
                "format": format_name(Format::at(id)),
                "leaf_carried": recovery::leaf_carried(id),
                "max_body_bytes": recovery::max_body_bytes(id),
                "max_outputs": recovery::max_outputs(id),
                "no_equiv": recovery::no_equiv(id),
                "own_claims_void": recovery::own_claims_void(id),
                "pi1_wots": recovery::pi1_wots(id),
                "point_locks": recovery::point_locks(id),
                "reserve_free": recovery::reserve_free(id),
                "supported": recovery::supported(id),
                "tx_locks": recovery::tx_locks(id),
                "two_claims_void": recovery::two_claims_void(id),
                "wide": recovery::wide(id),
            }),
        );
    }
    for id in [8, 9, 10, 19, 20, 21] {
        f.vector(
            &format!("format/graph-{id}"),
            "The format of a filing",
            json!({ "graph_id": id }),
            json!({ "format": format_name(Format::at(id)) }),
        );
    }
}

fn windows(f: &mut File) {
    let keyset = IssuerKeys::from_seed(&seed(), 0).keyset().clone();
    let accepts = |w: &Windows| Base::new(parts(GRAPH, keyset.clone(), w)).is_ok();
    let sum = |w: &Windows| {
        u32::from(w.response)
            + u32::from(w.contest)
            + u32::from(w.assert)
            + u32::from(w.challenge)
            + u32::from(w.answer)
    };
    let tight = Windows {
        close_height: WINDOWS.request_height + sum(&WINDOWS),
        ..WINDOWS
    };
    let cases: Vec<(&str, bool, Windows)> = vec![
        ("accepted", true, WINDOWS),
        ("close-height-exactly-at-the-last-step", true, tight),
        (
            "close-height-one-short",
            false,
            Windows {
                close_height: tight.close_height - 1,
                ..tight
            },
        ),
        (
            "to-self-delay-zero",
            false,
            Windows {
                to_self_delay: 0,
                ..WINDOWS
            },
        ),
        (
            "deadline-margin-zero",
            false,
            Windows {
                deadline_margin: 0,
                ..WINDOWS
            },
        ),
        (
            "publication-window-one",
            false,
            Windows {
                publication: 1,
                ..WINDOWS
            },
        ),
        (
            "publication-window-two",
            true,
            Windows {
                publication: 2,
                response: 4,
                ..WINDOWS
            },
        ),
        (
            "response-window-publication-plus-one",
            false,
            Windows {
                response: WINDOWS.publication + 1,
                ..WINDOWS
            },
        ),
        (
            "response-window-publication-plus-two",
            true,
            Windows {
                response: WINDOWS.publication + 2,
                ..WINDOWS
            },
        ),
        (
            "assert-window-work-depth-plus-one",
            false,
            Windows {
                assert: WINDOWS.work_depth as u16 + 1,
                ..WINDOWS
            },
        ),
        (
            "assert-window-work-depth-plus-two",
            true,
            Windows {
                assert: WINDOWS.work_depth as u16 + 2,
                ..WINDOWS
            },
        ),
        (
            "contest-window-one",
            false,
            Windows {
                contest: 1,
                ..WINDOWS
            },
        ),
        (
            "challenge-window-one",
            false,
            Windows {
                challenge: 1,
                ..WINDOWS
            },
        ),
        (
            "answer-window-one",
            false,
            Windows {
                answer: 1,
                ..WINDOWS
            },
        ),
        (
            "request-height-at-the-checkpoint",
            false,
            Windows {
                request_height: 0,
                ..WINDOWS
            },
        ),
        (
            "max-headers-one-short",
            false,
            Windows {
                max_headers: WINDOWS.request_height
                    + u32::from(WINDOWS.response)
                    + WINDOWS.work_depth
                    - 1,
                ..WINDOWS
            },
        ),
        (
            "max-headers-just-enough",
            true,
            Windows {
                max_headers: WINDOWS.request_height
                    + u32::from(WINDOWS.response)
                    + WINDOWS.work_depth,
                ..WINDOWS
            },
        ),
    ];
    for (name, ok, w) in cases {
        assert_eq!(accepts(&w), ok, "{name}");
        f.vector(
            &format!("windows/{name}"),
            "Deadlines",
            w.input(),
            valid(ok),
        );
    }

    let base = Base::new(parts(GRAPH, keyset, &WINDOWS)).unwrap();
    let by = WINDOWS.request_height;
    let last = by - u32::from(WINDOWS.to_self_delay) - WINDOWS.deadline_margin - 1;
    for (name, tip) in [
        ("last-tip", last),
        ("one-past", last + 1),
        ("far-past", by),
        ("overflow", u32::MAX),
    ] {
        f.vector(
            &format!("fundable/{name}"),
            "Before a recovery",
            json!({
                "deadline_margin": WINDOWS.deadline_margin, "funding_depth": 1,
                "request_height": by, "tip": tip, "to_self_delay": WINDOWS.to_self_delay,
            }),
            valid(base.fundable_at(tip)),
        );
    }
    assert!(base.fundable_at(last) && !base.fundable_at(last + 1));
}

fn disclosure_window(f: &mut File) {
    let cases = [
        (16, 100, 103),
        (16, 100, 5_000),
        (17, 100, 100),
        (17, 100, 103),
        (17, 100, 104),
        (17, 100, 5_000),
        (21, 100, 104),
        (17, u32::MAX, u32::MAX),
    ];
    for (id, respond, disclosure) in cases {
        let graph = graph_terms(id, 3);
        f.vector(
            &format!("disclosure-window/graph-{id}-x-{respond}-d-{disclosure}"),
            "The rule that ties it to the evidence",
            json!({
                "disclosure_block": disclosure, "graph_id": id,
                "publication_window": 3, "response_block": respond,
            }),
            valid(disclosed_in_time(&graph, respond, disclosure)),
        );
    }
}

fn second_input(env: &Env, e: &Evidence) -> Value {
    let mut input = evidence_json(e);
    input["keyset"] = json!(h(env.keyset().to_bytes()));
    input
}

fn evidence_json(e: &Evidence) -> Value {
    match e {
        Evidence::Spend { signed, unlock } => json!({
            "kind": "spend", "signed": h(signed.to_bytes()), "unlock": unlock.map(h),
        }),
        Evidence::SecondClaim { context, record } => json!({
            "context": h(context.to_bytes()), "kind": "second_claim",
            "note": h(record.message.to_bytes()), "signature": h(record.sig.0),
        }),
        Evidence::PayPreimage { source, preimage } => json!({
            "kind": "pay_preimage", "secret": h(preimage), "source": h(source.as_bytes()),
        }),
        Evidence::PaySignature { source, signature } => json!({
            "kind": "pay_signature", "signature": h(signature.0), "source": h(source.as_bytes()),
        }),
        Evidence::Expired { source } => {
            json!({ "kind": "expired", "source": h(source.as_bytes()) })
        }
        Evidence::Signed {
            body,
            signers,
            grant,
        } => json!({
            "body": h(body), "kind": "signed",
            "grant": grant.as_ref().map(|(head, unlock)| json!({ "head": h(head.to_bytes()), "unlock": h(unlock) })),
            "signers": signers.iter().map(|(i, s)| json!({ "index": i, "signature": h(s.0) })).collect::<Vec<_>>(),
        }),
        Evidence::Conflict {
            source,
            conflict,
            anchor,
        } => json!({
            "anchor": h(anchor.to_bytes()), "kind": "conflict", "source": h(source.as_bytes()),
            "reference": h(conflict.reference.to_bytes()), "unsigned": h(&conflict.unsigned),
            "inclusion": {
                "coinbase": h(&conflict.inclusion.coinbase),
                "coinbase_siblings": conflict.inclusion.coinbase_siblings.iter().map(h).collect::<Vec<_>>(),
                "index": conflict.inclusion.index,
                "siblings": conflict.inclusion.siblings.iter().map(h).collect::<Vec<_>>(),
                "transaction": h(&conflict.inclusion.transaction),
            },
        }),
    }
}

fn encoding(f: &mut File, name: &str, section: &str, env: &Env, evidence: Evidence) {
    let bytes = list(std::slice::from_ref(&evidence));
    let read = evidence_from_bytes(env.keyset(), GRAPH, &bytes).unwrap();
    assert_eq!(list(&read), bytes);
    f.vector(
        name,
        section,
        json!({ "keyset": h(env.keyset().to_bytes()), "piece": evidence_json(&evidence) }),
        json!({ "bytes": h(&bytes), "valid": true }),
    );
}

fn conflict() -> Evidence {
    Evidence::Conflict {
        source: source_id(0x56),
        anchor: Box::new(genesis()),
        conflict: Conflict {
            unsigned: vec![1, 2, 3, 4],
            reference: TxReference {
                height: 950,
                block_hash: bytes32(0x61),
                txid: bytes32(0x62),
            },
            inclusion: Inclusion {
                transaction: vec![5, 6, 7],
                index: 3,
                siblings: vec![bytes32(8), bytes32(9)],
                coinbase: vec![10, 11],
                coinbase_siblings: vec![bytes32(12)],
            },
        },
    }
}

fn preimage(source: u8, secret: u8) -> Evidence {
    Evidence::PayPreimage {
        source: source_id(source),
        preimage: bytes32(secret),
    }
}

fn evidence_pieces(f: &mut File, env: &Env) {
    let claim = env.claim(env.base.digest(), &[0, 1, 2], 100);
    f.vector(
        "list/empty",
        "The list",
        json!({ "pieces": [] }),
        json!({ "bytes": h(list(&[])), "valid": true }),
    );

    for n in [1, 3] {
        let name = format!("spend/note-{n}");
        let signed = env.spend(f, &name, n);
        let id = signed.proposal().id();
        let spend = Evidence::Spend {
            signed,
            unlock: None,
        };
        let bytes = list(std::slice::from_ref(&spend));
        let note = env.message(n);
        let voids = |m: &Message| recovery::voids_note(env.keyset(), m, &spend).unwrap();
        assert!(voids(&note) && !voids(&env.message(0)));
        f.vector(
            &name,
            "Spend (tag 0)",
            {
                let mut input = evidence_json(&spend);
                input["keyset"] = json!(h(env.keyset().to_bytes()));
                input
            },
            json!({
                "bytes": h(&bytes), "id": h(id.as_bytes()),
                "inputs": [h(note.to_bytes())], "valid": true,
            }),
        );
    }

    let spend = Evidence::Spend {
        signed: env.spend(f, "spend/note-1", 1),
        unlock: None,
    };
    let signed = recovery::cite(recovery::WIDE_FROM, &claim, spend.clone()).unwrap();
    let Evidence::Signed { body, .. } = &signed else {
        panic!("a spend is cited as signed");
    };
    let id = tagged_hash("licash/source-proposal/v3", &[body]);
    let Evidence::Spend { signed: s, .. } = &spend else {
        unreachable!()
    };
    assert_eq!(&id, s.proposal().id().as_bytes());
    assert!(recovery::voids_note(env.keyset(), &env.message(1), &signed).unwrap());
    let bytes = list(std::slice::from_ref(&signed));
    let read = evidence_from_bytes(env.keyset(), GRAPH, &bytes).unwrap();
    assert_eq!(list(&read), bytes);
    f.vector(
        "signed/note-1",
        "Signed (tag 4)",
        json!({ "keyset": h(env.keyset().to_bytes()), "piece": evidence_json(&signed) }),
        json!({ "bytes": h(&bytes), "id": h(id), "valid": true }),
    );

    let head = GrantHead {
        unlock_key: point(7),
        rest: bytes32(0x44),
    };
    let granted = Evidence::Signed {
        body: vec![0x51; 100],
        signers: vec![(0, Signature([0x52; 64])), (2, Signature([0x53; 64]))],
        grant: Some((head, bytes32(0x54))),
    };
    encoding(
        f,
        "signed/granted-two-signers",
        "Signed (tag 4)",
        env,
        granted,
    );

    let other = env.second_claim(f, "second-claim/other-contract", OTHER_BASE, 2);
    let Evidence::SecondClaim { context, record } = &other else {
        unreachable!()
    };
    assert!(recovery::voids_note(env.keyset(), &env.message(2), &other).unwrap());
    assert!(!recovery::voids_note(env.keyset(), &env.message(1), &other).unwrap());
    let bytes = list(std::slice::from_ref(&other));
    assert_eq!(bytes.len(), 4 + 233);
    let mut broken = record.sig;
    broken.0[0] ^= 1;
    let forged = Evidence::SecondClaim {
        context: *context,
        record: Record {
            message: record.message.clone(),
            sig: broken,
        },
    };
    assert!(recovery::voids_note(env.keyset(), &env.message(2), &forged).is_err());
    f.vector(
        "second-claim/other-contract",
        "Second claim (tag 1)",
        second_input(env, &other),
        json!({ "bytes": h(&bytes), "valid": true, "voids_note": true }),
    );
    f.vector(
        "second-claim/refuse-signature-flipped",
        "Second claim (tag 1)",
        second_input(env, &forged),
        valid(false),
    );

    let same = env.second_claim(f, "second-claim/same-contract", env.base.digest(), 2);
    f.vector(
        "second-claim/same-contract",
        "Second claim (tag 1)",
        second_input(env, &same),
        json!({ "bytes": h(list(std::slice::from_ref(&same))), "valid": true }),
    );

    encoding(
        f,
        "pay-preimage/example",
        "Pay preimage (tag 2)",
        env,
        preimage(0x30, 0x41),
    );
    encoding(
        f,
        "expired/example",
        "Expired (tag 3)",
        env,
        Evidence::Expired {
            source: source_id(0x30),
        },
    );
    encoding(f, "conflict/example", "Conflict (tag 5)", env, conflict());

    let pair = [
        preimage(0x30, 0x41),
        Evidence::Expired {
            source: source_id(0x31),
        },
    ];
    let bytes = list(&pair);
    f.vector(
        "list/two-pieces-in-order",
        "The list",
        json!({
            "keyset": h(env.keyset().to_bytes()),
            "pieces": pair.iter().map(evidence_json).collect::<Vec<_>>(),
        }),
        json!({ "bytes": h(bytes), "valid": true }),
    );
}

fn evidence_readers(f: &mut File, env: &Env) {
    let section = "The list";
    let one = list(&[preimage(0x30, 0x41)]);
    let spend = Evidence::Spend {
        signed: env.spend(f, "spend/note-1", 1),
        unlock: None,
    };
    let spend_bytes = list(&[spend]);
    let plain_signed = Evidence::Signed {
        body: vec![0x51; 100],
        signers: vec![(0, Signature([0x52; 64]))],
        grant: None,
    };
    let signed_bytes = list(std::slice::from_ref(&plain_signed));
    let with_last = |bytes: &[u8], last: u8| {
        let mut b = bytes.to_vec();
        *b.last_mut().unwrap() = last;
        b
    };
    let sized = |size: usize| {
        list(&[Evidence::Signed {
            body: vec![0; size],
            signers: vec![(0, Signature([0x52; 64]))],
            grant: None,
        }])
    };
    let expired: Vec<Evidence> = (0..129)
        .map(|_| Evidence::Expired {
            source: source_id(0x30),
        })
        .collect();
    let conflict_bytes = list(&[conflict()]);
    let cases: Vec<(&str, &str, u32, Vec<u8>, bool)> = vec![
        ("preimage", section, GRAPH, one.clone(), true),
        (
            "trailing-byte",
            section,
            GRAPH,
            [&one[..], &[0]].concat(),
            false,
        ),
        (
            "truncated",
            section,
            GRAPH,
            one[..one.len() - 1].to_vec(),
            false,
        ),
        (
            "unknown-tag",
            section,
            GRAPH,
            [&1u32.to_be_bytes()[..], &[6]].concat(),
            false,
        ),
        ("count-above-128", section, GRAPH, list(&expired), false),
        (
            "spend-unlock-flag-2",
            "Spend (tag 0)",
            GRAPH,
            with_last(&spend_bytes, 2),
            false,
        ),
        (
            "signed-grant-flag-2",
            "Signed (tag 4)",
            GRAPH,
            with_last(&signed_bytes, 2),
            false,
        ),
        (
            "conflict-graph-19",
            "Conflict (tag 5)",
            19,
            conflict_bytes.clone(),
            false,
        ),
        (
            "conflict-graph-20",
            "Conflict (tag 5)",
            20,
            conflict_bytes,
            true,
        ),
        (
            "signed-body-5586-graph-19",
            "Signed (tag 4)",
            19,
            sized(5_586),
            false,
        ),
        (
            "signed-body-5586-graph-20",
            "Signed (tag 4)",
            20,
            sized(5_586),
            true,
        ),
        (
            "signed-body-9525-graph-20",
            "Signed (tag 4)",
            20,
            sized(9_525),
            true,
        ),
        (
            "signed-body-9526-graph-20",
            "Signed (tag 4)",
            20,
            sized(9_526),
            false,
        ),
    ];
    for (name, section, graph, bytes, ok) in cases {
        let read = evidence_from_bytes(env.keyset(), graph, &bytes);
        assert_eq!(read.is_ok(), ok, "{name}");
        let output = match read {
            Ok(read) => json!({ "count": read.len(), "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("reader/{name}"),
            section,
            json!({ "evidence": h(bytes), "graph_id": graph, "keyset": h(env.keyset().to_bytes()) }),
            output,
        );
    }
}

fn disclosure_bytes(f: &mut File, env: &Env) {
    let section = "The bytes";
    let granted = Evidence::Signed {
        body: vec![0x51; 100],
        signers: vec![(0, Signature([0x52; 64]))],
        grant: Some((
            GrantHead {
                unlock_key: point(7),
                rest: bytes32(0x44),
            },
            bytes32(0x54),
        )),
    };
    let cases: Vec<(&str, Vec<Evidence>)> = vec![
        (
            "none",
            vec![Evidence::Expired {
                source: source_id(0x30),
            }],
        ),
        ("one-preimage", vec![preimage(0x30, 0x41)]),
        (
            "sorted-by-source",
            vec![
                preimage(0x30, 0xa3),
                preimage(0x10, 0xa1),
                preimage(0x20, 0xa2),
            ],
        ),
        ("zero-secret-counts", vec![preimage(0x30, 0)]),
        ("secret-above-the-group-order", vec![preimage(0x30, 0xff)]),
        (
            "shared-slot",
            vec![preimage(0x30, 0x41), preimage(0x30, 0x41)],
        ),
        ("signed-grant-unlock", vec![granted, preimage(0x30, 0x41)]),
    ];
    for (name, evidence) in cases {
        let found = disclosures(&evidence).unwrap();
        let bytes = found.encode(true);
        assert_eq!(bytes.len(), 32 * found.used);
        f.vector(
            &format!("disclosure/{name}"),
            section,
            json!({ "evidence": h(list(&evidence)) }),
            json!({ "lean": h(&bytes), "used": found.used, "valid": true }),
        );
    }

    let one = disclosures(&[preimage(0x30, 0x41)]).unwrap();
    let padded = one.encode(false);
    assert_eq!(padded.len(), 4_096);
    assert_eq!(&padded[..32], &[0x41; 32]);
    assert!(recovery::disclosures(&[preimage(0x30, 0x41)]).is_ok());
    f.vector(
        "disclosure/padded-form",
        section,
        json!({ "evidence": h(list(&[preimage(0x30, 0x41)])) }),
        json!({ "padded": h(&padded), "used": one.used, "valid": true }),
    );
    assert!(licash::disclosure::Disclosures::from_bytes(&[0; 64]).is_err());
    f.vector(
        "disclosure/refuse-padded-of-another-length",
        section,
        json!({ "bytes": h([0u8; 64]) }),
        valid(false),
    );

    let clash = [preimage(0x30, 0x41), preimage(0x30, 0x42)];
    assert!(disclosures(&clash).is_err());
    f.vector(
        "disclosure/refuse-two-secrets-for-one-source",
        section,
        json!({ "evidence": h(list(&clash)) }),
        valid(false),
    );
    let _ = env;
}

struct Judged<'a> {
    env: &'a Env,
    filing: &'a [u8],
    request: &'a Request,
}

impl Judged<'_> {
    fn run(
        &self,
        f: &mut File,
        name: &str,
        section: &str,
        evidence: &[Evidence],
        flags: Option<u64>,
        ok: bool,
    ) -> Option<recovery::Owed> {
        let env = self.env;
        let bytes = list(evidence);
        let read = evidence_from_bytes(env.keyset(), GRAPH, &bytes).unwrap();
        let chain = env.chain();
        let judged = match flags {
            None => recovery::owed(&env.base, self.request, self.filing, &read, &chain),
            Some(flags) => {
                recovery::owed_flagged(&env.base, self.request, self.filing, &read, &chain, flags)
            }
        };
        assert_eq!(judged.is_ok(), ok, "{name}");
        let mut input = json!({
            "E": h(self.request.claim_digest), "b": self.request.amount,
            "base": h(env.base.to_bytes()), "checkpoint": h(genesis().to_bytes()),
            "evidence": h(&bytes), "filing": h(self.filing), "headers": [],
        });
        if let Some(flags) = flags {
            input["flags"] = dec(flags);
        }
        let output = match &judged {
            Ok(o) => json!({
                "disclosure": h(o.disclosures.encode(true)), "ineligible": o.ineligible.is_some(),
                "invalid": dec(o.invalid), "mask": dec(o.mask), "owed": o.owed, "valid": true,
            }),
            Err(_) => valid(false),
        };
        f.vector(name, section, input, output);
        judged.ok()
    }
}

fn owed(f: &mut File, env: &Env) {
    let computation = "The computation";
    let voiding = "Voiding rules";
    let errors = "Errors and zero";
    let claim = env.claim(env.base.digest(), &[0, 1, 2], 100);
    let at = |n: usize| 1u64 << env.position(&claim, n);
    let (filing, request) = env.filing(f, "owed/no-evidence", &[0, 1, 2], 100);
    let big = Judged {
        env,
        filing: &filing,
        request: &request,
    };
    let spend = |f: &File, n: usize| Evidence::Spend {
        signed: env.spend(f, &format!("spend/note-{n}"), n),
        unlock: None,
    };
    let (spend1, spend3) = (spend(f, 1), spend(f, 3));
    let signed1 = recovery::cite(recovery::WIDE_FROM, &claim, spend1.clone()).unwrap();
    let second2 = env.second_claim(f, "second-claim/other-contract", OTHER_BASE, 2);
    let same = env.second_claim(f, "second-claim/same-contract", env.base.digest(), 2);

    let none = big
        .run(f, "owed/no-evidence", computation, &[], None, true)
        .unwrap();
    assert_eq!((none.owed, none.mask, none.invalid), (100, 0, 0));
    let o = big
        .run(
            f,
            "owed/spend-of-one-note",
            voiding,
            std::slice::from_ref(&spend1),
            None,
            true,
        )
        .unwrap();
    assert_eq!((o.owed, o.mask), (70, at(1)));
    let o = big
        .run(
            f,
            "owed/signed-of-one-note",
            voiding,
            std::slice::from_ref(&signed1),
            None,
            true,
        )
        .unwrap();
    assert_eq!((o.owed, o.mask), (70, at(1)));
    let o = big
        .run(
            f,
            "owed/second-claim-of-one-note",
            voiding,
            std::slice::from_ref(&second2),
            None,
            true,
        )
        .unwrap();
    assert_eq!((o.owed, o.mask), (90, at(2)));
    let o = big
        .run(
            f,
            "owed/two-pieces",
            voiding,
            &[spend1.clone(), second2.clone()],
            None,
            true,
        )
        .unwrap();
    assert_eq!((o.owed, o.mask), (60, at(1) | at(2)));

    let refusals: Vec<(&str, &str, Vec<Evidence>)> = vec![
        (
            "the-same-spend-twice",
            "Voiding",
            vec![spend1.clone(), spend1.clone()],
        ),
        (
            "a-spend-and-its-signed-citation",
            "Voiding",
            vec![spend1.clone(), signed1],
        ),
        (
            "a-spend-of-an-unclaimed-note",
            "Voiding",
            vec![spend3.clone()],
        ),
        (
            "expired",
            "Expired (tag 3)",
            vec![Evidence::Expired {
                source: source_id(0x30),
            }],
        ),
        (
            "preimage-of-an-unknown-source",
            "Pay preimage (tag 2)",
            vec![preimage(0x30, 0x41)],
        ),
        (
            "plain-spend-with-an-unlock",
            "Spend (tag 0)",
            vec![Evidence::Spend {
                signed: env.spend(f, "spend/note-1", 1),
                unlock: Some(bytes32(0x54)),
            }],
        ),
        (
            "second-claim-of-the-same-contract",
            "Second claim (tag 1)",
            vec![same],
        ),
    ];
    for (name, section, evidence) in refusals {
        big.run(
            f,
            &format!("owed/refuse-{name}"),
            section,
            &evidence,
            None,
            false,
        );
    }

    let wrong = Request {
        amount: request.amount - 1,
        ..request
    };
    let other = Judged {
        request: &wrong,
        ..big
    };
    let o = other
        .run(f, "owed/zero-for-another-request", errors, &[], None, true)
        .unwrap();
    assert_eq!(o.owed, 0);
    assert!(o.ineligible.is_some());
    other.run(
        f,
        "owed/refuse-evidence-against-an-ineligible-claim",
        errors,
        std::slice::from_ref(&spend1),
        None,
        false,
    );
    let short = &filing[..filing.len() - 1];
    let undecodable = Judged {
        filing: short,
        ..big
    };
    let o = undecodable
        .run(
            f,
            "owed/zero-for-an-undecodable-filing",
            errors,
            &[],
            None,
            true,
        )
        .unwrap();
    assert_eq!(o.owed, 0);
    assert!(o.ineligible.is_some());

    let end = 9 + 4 + u32::from_be_bytes(filing[9..13].try_into().unwrap()) as usize;
    let mut broken = filing.clone();
    broken[end - 1] ^= 1;
    let bad = Judged {
        filing: &broken,
        ..big
    };
    let o = bad
        .run(
            f,
            "owed/invalid-item-is-worth-nothing",
            "The computation",
            &[],
            None,
            true,
        )
        .unwrap();
    assert_eq!(o.invalid.count_ones(), 1);
    let item = o.invalid.trailing_zeros() as usize;
    let lost = claim.parts().items[item].amount().msat() / 1000;
    assert_eq!(u64::from(o.owed), 100 - lost);
    let flagged = bad
        .run(
            f,
            "owed/invalid-item-flagged",
            computation,
            &[],
            Some(o.invalid),
            true,
        )
        .unwrap();
    assert_eq!((flagged.owed, flagged.invalid), (o.owed, o.invalid));
    let unflagged = bad
        .run(
            f,
            "owed/invalid-item-not-flagged",
            computation,
            &[],
            Some(0),
            true,
        )
        .unwrap();
    assert_eq!((unflagged.owed, unflagged.invalid), (100, 0));
    let valid_item = (0..3)
        .map(|i| 1u64 << i)
        .find(|bit| bit != &o.invalid)
        .unwrap();
    big.run(
        f,
        "owed/refuse-flag-of-a-valid-item",
        errors,
        &[],
        Some(valid_item),
        false,
    );
    big.run(
        f,
        "owed/refuse-flag-beyond-the-items",
        errors,
        &[],
        Some(1 << 3),
        false,
    );

    let spend3_again = spend(f, 3);
    let (small, small_request) = env.filing(f, "owed/amount-is-the-cap", &[3, 4], 2);
    let tiny = Judged {
        env,
        filing: &small,
        request: &small_request,
    };
    let o = tiny
        .run(f, "owed/amount-is-the-cap", computation, &[], None, true)
        .unwrap();
    assert_eq!(o.owed, 2);
    let o = tiny
        .run(
            f,
            "owed/floor-to-whole-satoshis",
            computation,
            std::slice::from_ref(&spend3_again),
            None,
            true,
        )
        .unwrap();
    assert_eq!(o.owed, 1);
}
