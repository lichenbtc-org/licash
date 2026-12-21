//! `06-locks.json`: chapter 06, `docs/spec/06-locks.md`.

use crate::harness::File;
use hex::encode as h;
use k256::{ProjectivePoint, Scalar};
use licash::{
    address::{Ephemeral, OwnerKeys, Received},
    authorization::{plain_digest, Authorization, SignedProposal},
    base::GraphTerms,
    chain::{activation_script, activation_secret, Checkpoint},
    claim::Branch,
    crypto::{
        generator_mul, scalar_from_hash, schnorr_sign, schnorr_verify, tagged_hash, x_only_pub,
        Point, ScalarBytes, Signature,
    },
    ec::Pt,
    note::{Derivation, IssuerKeys, Message},
    release::{covers_pay, Release},
    route::{admissible, expiries, forced_span, Hop},
    source::{input_root, Certificate},
    spend::{
        body_id, lock_hash, ChainProfile, LockTerms, Output, PointTerms, Proposal, ProposalId,
        SignatureTerms, TimedLock, TimedTerms, TxTerms,
    },
    value::{note_m, own_lock_context, public_prove, public_verify, PublicProof},
    Msat,
};
use serde_json::{json, Value};

const SEED_B: [u8; 32] = [0xa5; 32];
const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const EPHEMERAL_IN: [u8; 32] = [0x61; 32];
const EPHEMERAL_LOCK: [u8; 32] = [0x31; 32];
const PREIMAGE: [u8; 32] = [0x17; 32];
const POINT_SECRET: [u8; 32] = [0x2a; 32];
const TXID: [u8; 32] = [0x43; 32];
const NOT_ON_CURVE_X: &str = "0000000000000000000000000000000000000000000000000000000000000005";
const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
const HASH_DOMAIN: &str = "licash/timed-lock-admission/v1";
const TX_DOMAIN: &str = "licash/tx-lock-admission/v1";
const POINT_DOMAIN: &str = "licash/point-lock-admission/v1";
const SIGNATURE_DOMAIN: &str = "licash/signature-lock-admission/v1";
const SIGNER: [u8; 32] = [0x3c; 32];
const OTHER_SIGNER: [u8; 32] = [0x3d; 32];
const COMMITMENT: [u8; 32] = [0x71; 32];
const OTHER_COMMITMENT: [u8; 32] = [0x72; 32];
const RELEASE_HEAD: usize = 15 + 32 + 32 + 4;
const RELEASE_ENTRY: usize = 64 + 4 + 64 + 96;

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

fn hub() -> IssuerKeys {
    IssuerKeys::from_seed(&seed_a(), 0)
}

fn checkpoint(profile: ChainProfile) -> [u8; 32] {
    Checkpoint::genesis(profile).unwrap().commitment()
}

fn point_of(secret: &[u8; 32]) -> Point {
    Point::from_projective(&generator_mul(&ScalarBytes(*secret).to_scalar().unwrap()))
}

fn with(bytes: &[u8], at: usize, replacement: &[u8]) -> Vec<u8> {
    let mut b = bytes.to_vec();
    b[at..at + replacement.len()].copy_from_slice(replacement);
    b
}

fn flip(bytes: &[u8], at: usize) -> Vec<u8> {
    with(bytes, at, &[bytes[at] ^ 1])
}

fn hash_terms() -> TimedTerms {
    TimedTerms::new(REGTEST, checkpoint(REGTEST), 1000, 3, lock_hash(&PREIMAGE)).unwrap()
}

fn point_terms() -> PointTerms {
    PointTerms::new(
        REGTEST,
        checkpoint(REGTEST),
        1000,
        3,
        point_of(&POINT_SECRET),
    )
    .unwrap()
}

fn tx_terms() -> TxTerms {
    TxTerms::new(REGTEST, checkpoint(REGTEST), 900, 1000, 3, TXID).unwrap()
}

fn kind_name(terms: &LockTerms) -> &'static str {
    match terms {
        LockTerms::Hash(_) => "hash",
        LockTerms::Point(_) => "point",
        LockTerms::Signature(_) => "signature",
        LockTerms::Tx(_) => "tx",
    }
}

fn terms_decode(kind: &str, bytes: &[u8]) -> bool {
    match kind {
        "hash" => TimedTerms::from_bytes(bytes).is_ok(),
        "point" => PointTerms::from_bytes(bytes).is_ok(),
        "signature" => SignatureTerms::from_bytes(bytes).is_ok(),
        _ => TxTerms::from_bytes(bytes).is_ok(),
    }
}

#[test]
fn locks() {
    let mut f = File::new("06-locks", "06-locks.md");
    term_vectors(&mut f);
    pays(&mut f);
    validity(&mut f);
    digests(&mut f);
    let spec = Spec::new();
    proposals(&mut f, &spec);
    signature_locks(&mut f, &spec);
    let certificates = certificates(&mut f, &spec);
    activation(&mut f);
    own_locks(&mut f);
    releases(&mut f, &spec);
    verifying_certificates(&mut f, &spec, &certificates);
    timing(&mut f);
    f.check();
}

fn term_vectors(f: &mut File) {
    for (hash_name, preimage) in [
        ("preimage", PREIMAGE),
        ("zeros", [0; 32]),
        ("ones", [0xff; 32]),
    ] {
        f.vector(
            &format!("lock-hash/{hash_name}"),
            "Hash terms",
            json!({ "preimage": h(preimage) }),
            json!({ "hash": h(lock_hash(&preimage)) }),
        );
    }
    let hash_cases = [
        ("regtest", ChainProfile::Core30DefaultRegtest, 1000, 3),
        ("mainnet", ChainProfile::Core30Mainnet, 840_000, 6),
        (
            "signet-sum-at-the-limit",
            ChainProfile::Core30Signet,
            u32::MAX - 3,
            3,
        ),
        ("mutinynet-smallest", ChainProfile::Mutinynet, 1, 1),
    ];
    for (name, profile, expiry, depth) in hash_cases {
        let (cp, hash) = (checkpoint(profile), lock_hash(&PREIMAGE));
        let terms = TimedTerms::new(profile, cp, expiry, depth, hash).unwrap();
        let bytes = terms.to_bytes();
        assert!(TimedTerms::from_bytes(&bytes).unwrap() == terms);
        f.vector(
            &format!("terms/hash/{name}"),
            "Hash terms",
            json!({
                "checkpoint": h(cp), "depth": depth, "expiry": expiry, "hash": h(hash),
                "profile": profile.tag(),
            }),
            json!({ "length": bytes.len(), "terms": h(bytes), "valid": true }),
        );
    }

    let point_cases = [
        (
            "regtest",
            ChainProfile::Core30DefaultRegtest,
            1000,
            3,
            POINT_SECRET,
        ),
        (
            "mainnet",
            ChainProfile::Core30Mainnet,
            840_000,
            6,
            [0x11; 32],
        ),
        (
            "signet-sum-at-the-limit",
            ChainProfile::Core30Signet,
            u32::MAX - 3,
            3,
            [0x05; 32],
        ),
    ];
    for (name, profile, expiry, depth, secret) in point_cases {
        let (cp, t) = (checkpoint(profile), point_of(&secret));
        let terms = PointTerms::new(profile, cp, expiry, depth, t).unwrap();
        let bytes = terms.to_bytes();
        assert!(PointTerms::from_bytes(&bytes).unwrap() == terms);
        f.vector(
            &format!("terms/point/{name}"),
            "Point terms",
            json!({
                "T": h(t.0), "checkpoint": h(cp), "depth": depth, "expiry": expiry,
                "profile": profile.tag(),
            }),
            json!({ "length": bytes.len(), "terms": h(bytes), "valid": true }),
        );
    }

    let tx_cases = [
        ("regtest", ChainProfile::Core30DefaultRegtest, 900, 1000, 3),
        ("mainnet", ChainProfile::Core30Mainnet, 839_990, 840_000, 6),
        (
            "signet-sum-at-the-limit",
            ChainProfile::Core30Signet,
            0,
            u32::MAX - 3,
            3,
        ),
        (
            "mutinynet-start-below-expiry-by-one",
            ChainProfile::Mutinynet,
            4,
            5,
            1,
        ),
    ];
    for (name, profile, start, expiry, depth) in tx_cases {
        let cp = checkpoint(profile);
        let terms = TxTerms::new(profile, cp, start, expiry, depth, TXID).unwrap();
        let bytes = terms.to_bytes();
        assert!(TxTerms::from_bytes(&bytes).unwrap() == terms);
        f.vector(
            &format!("terms/tx/{name}"),
            "Transaction terms",
            json!({
                "checkpoint": h(cp), "depth": depth, "expiry": expiry,
                "profile": profile.tag(), "start": start, "txid": h(TXID),
            }),
            json!({ "length": bytes.len(), "terms": h(bytes), "valid": true }),
        );
    }
}

fn refuse(f: &mut File, name: &str, section: &str, kind: &str, bytes: Vec<u8>) {
    let ok = terms_decode(kind, &bytes);
    assert!(!ok, "{name}");
    f.vector(
        &format!("refuse/{kind}/{name}"),
        section,
        json!({ "kind": kind, "terms": h(&bytes) }),
        valid(ok),
    );
}

fn validity(f: &mut File) {
    let hash = hash_terms().to_bytes().to_vec();
    let point = point_terms().to_bytes().to_vec();
    let tx = tx_terms().to_bytes().to_vec();
    assert!(TimedTerms::new(REGTEST, [0; 32], 0, 3, [0; 32]).is_err());
    assert!(TimedTerms::new(REGTEST, [0; 32], 1000, 0, [0; 32]).is_err());
    assert!(TimedTerms::new(REGTEST, [0; 32], u32::MAX, 1, [0; 32]).is_err());
    assert!(TxTerms::new(REGTEST, [0; 32], 1000, 1000, 3, TXID).is_err());

    let section = "Validity";
    for (kind, bytes, expiry_at, depth_at) in [
        ("hash", &hash, 33, 37),
        ("point", &point, 33, 37),
        ("tx", &tx, 37, 41),
    ] {
        let mut zero_expiry = with(bytes, expiry_at, &[0; 4]);
        if kind == "tx" {
            zero_expiry = with(&zero_expiry, 33, &[0; 4]);
        }
        refuse(f, "expiry-zero", section, kind, zero_expiry);
        refuse(
            f,
            "depth-zero",
            section,
            kind,
            with(bytes, depth_at, &[0; 4]),
        );
        let overflow = with(bytes, expiry_at, &u32::MAX.to_be_bytes());
        refuse(
            f,
            "sum-overflows-u32",
            section,
            kind,
            with(&overflow, depth_at, &1u32.to_be_bytes()),
        );
        refuse(
            f,
            "profile-2-unassigned",
            section,
            kind,
            with(bytes, 0, &[2]),
        );
        refuse(f, "profile-255", section, kind, with(bytes, 0, &[0xff]));
    }
    refuse(
        f,
        "start-equals-expiry",
        section,
        "tx",
        with(&tx, 33, &1000u32.to_be_bytes()),
    );
    refuse(
        f,
        "start-above-expiry",
        section,
        "tx",
        with(&tx, 33, &1001u32.to_be_bytes()),
    );

    let identity = with(&point, 41, &[0; 33]);
    let not_on_curve = [&[2u8][..], &hex::decode(NOT_ON_CURVE_X).unwrap()].concat();
    refuse(f, "point-identity", section, "point", identity);
    refuse(
        f,
        "point-not-on-curve",
        section,
        "point",
        with(&point, 41, &not_on_curve),
    );
    refuse(
        f,
        "point-uncompressed-prefix",
        section,
        "point",
        with(&point, 41, &[4]),
    );
    refuse(
        f,
        "point-prefix-5",
        section,
        "point",
        with(&point, 41, &[5]),
    );
    assert!(PointTerms::new(REGTEST, [0; 32], 1000, 3, Point([0; 33])).is_err());

    let section = "Terms";
    for (kind, bytes) in [("hash", &hash), ("point", &point), ("tx", &tx)] {
        refuse(
            f,
            "one-byte-short",
            section,
            kind,
            bytes[..bytes.len() - 1].to_vec(),
        );
        refuse(
            f,
            "one-byte-long",
            section,
            kind,
            [&bytes[..], &[0]].concat(),
        );
    }
    refuse(
        f,
        "the-length-of-point-terms",
        section,
        "hash",
        point.clone(),
    );
    refuse(f, "the-length-of-tx-terms", section, "hash", tx.clone());
}

fn pays(f: &mut File) {
    let hash = hash_terms();
    let hash_bytes = h(hash.to_bytes());
    let mut another = PREIMAGE;
    another[31] ^= 1;
    let hash_cases = [
        ("preimage", PREIMAGE),
        ("another-preimage", another),
        ("the-hash-itself", *hash.hash()),
        ("zeros", [0; 32]),
    ];
    for (name, secret) in hash_cases {
        let ok = hash.pays(&secret);
        assert_eq!(ok, LockTerms::from(hash.clone()).pays(&secret));
        assert_eq!(ok, name == "preimage");
        f.vector(
            &format!("pays/hash/{name}"),
            "Hash terms",
            json!({ "kind": "hash", "secret": h(secret), "terms": hash_bytes }),
            valid(ok),
        );
    }

    let point = point_terms();
    let point_bytes = h(point.to_bytes());
    let order =
        hex::decode("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141").unwrap();
    let negated = {
        let t = ScalarBytes(POINT_SECRET).to_scalar().unwrap();
        ScalarBytes::from_scalar(&-t).0
    };
    let order_plus_one: [u8; 32] = {
        let mut b: [u8; 32] = order.clone().try_into().unwrap();
        b[31] += 1;
        b
    };
    let point_cases: Vec<(&str, [u8; 32])> = vec![
        ("scalar-of-the-point", POINT_SECRET),
        ("another-scalar", [0x2b; 32]),
        ("negated-scalar", negated),
        ("zero", [0; 32]),
        ("the-group-order", order.clone().try_into().unwrap()),
        ("the-group-order-plus-one", order_plus_one),
        ("all-ones", [0xff; 32]),
        ("a-hash-preimage", PREIMAGE),
    ];
    for (name, secret) in point_cases {
        let ok = point.pays(&secret);
        assert_eq!(ok, LockTerms::from(point.clone()).pays(&secret));
        assert_eq!(ok, name == "scalar-of-the-point", "{name}");
        f.vector(
            &format!("pays/point/{name}"),
            "Point terms",
            json!({ "kind": "point", "secret": h(secret), "terms": point_bytes }),
            valid(ok),
        );
    }

    let (secret, trap) = (1u8..=255)
        .find_map(|i| {
            let secret = [i; 32];
            let candidate = Point(
                [&[2u8][..], &lock_hash(&secret)]
                    .concat()
                    .try_into()
                    .unwrap(),
            );
            candidate.to_projective().ok().map(|_| (secret, candidate))
        })
        .unwrap();
    assert_eq!(&trap.0[1..], &lock_hash(&secret));
    let trap_terms = PointTerms::new(REGTEST, checkpoint(REGTEST), 1000, 3, trap).unwrap();
    assert!(!trap_terms.pays(&secret));
    assert!(!LockTerms::from(trap_terms.clone()).pays(&lock_hash(&secret)));
    for (name, probe) in [
        ("x-is-sha256-of-the-secret", secret),
        ("x-itself-as-the-secret", lock_hash(&secret)),
    ] {
        let ok = trap_terms.pays(&probe);
        assert!(!ok);
        f.vector(
            &format!("pays/point/{name}"),
            "Point terms",
            json!({ "kind": "point", "secret": h(probe), "terms": h(trap_terms.to_bytes()) }),
            valid(ok),
        );
    }

    let tx = tx_terms();
    for (name, secret) in [("the-txid", TXID), ("a-preimage", PREIMAGE)] {
        let ok = LockTerms::from(tx.clone()).pays(&secret);
        assert!(!ok);
        f.vector(
            &format!("pays/tx/{name}"),
            "Transaction terms",
            json!({ "kind": "tx", "secret": h(secret), "terms": h(tx.to_bytes()) }),
            valid(ok),
        );
    }
}

fn digests(f: &mut File) {
    let (hash, point, tx) = (hash_terms(), point_terms(), tx_terms());
    let cases: [(&str, Vec<u8>, [u8; 32]); 3] = [
        ("hash", hash.to_bytes().to_vec(), hash.root()),
        ("point", point.to_bytes().to_vec(), point.root()),
        ("tx", tx.to_bytes().to_vec(), tx.root()),
    ];
    for (kind, bytes, root) in cases {
        let tag = match kind {
            "hash" => "licash/timed-lock-terms/v1",
            "point" => "licash/point-lock-terms/v1",
            _ => "licash/tx-lock-terms/v1",
        };
        assert_eq!(root, tagged_hash(tag, &[&bytes]));
        f.vector(
            &format!("root/{kind}"),
            "Digests",
            json!({ "kind": kind, "terms": h(&bytes) }),
            json!({ "root": h(root) }),
        );
    }
    f.vector(
        "root/hash-terms-of-another-expiry",
        "Digests",
        json!({
            "kind": "hash",
            "terms": h(with(&hash.to_bytes(), 36, &[0xe9])),
        }),
        json!({
            "root": h(TimedTerms::from_bytes(&with(&hash.to_bytes(), 36, &[0xe9])).unwrap().root()),
        }),
    );
}

struct Spec {
    keys: IssuerKeys,
    inputs: Vec<(Message, Scalar)>,
    eph: Point,
    pay: Vec<Output>,
    refund: Vec<Output>,
}

impl Spec {
    fn new() -> Spec {
        let keys = hub();
        let (alice, bob) = (owner(ALICE), owner(BOB));
        let e_in = ephemeral(EPHEMERAL_IN);
        let mut inputs: Vec<(Message, Scalar)> = [(20_000, 0), (5_100, 1)]
            .into_iter()
            .map(|(amount, position)| {
                let d = e_in
                    .derive(
                        &alice.address(),
                        Msat::from_msat(amount),
                        Branch::Pay,
                        position,
                    )
                    .unwrap();
                let secret = d.ownership().owner_secret(alice.spend_secret()).unwrap();
                (d.message().clone(), secret)
            })
            .collect();
        inputs.sort_by(|a, b| b.0.cmp(&a.0));
        let e = ephemeral(EPHEMERAL_LOCK);
        let out = |to: &OwnerKeys, amount: u64, branch: Branch, position: usize| -> Output {
            let d: Derivation = e
                .derive(&to.address(), Msat::from_msat(amount), branch, position)
                .unwrap();
            Output::from_derivation(keys.keyset(), &d).unwrap()
        };
        Spec {
            inputs,
            eph: e.public(),
            pay: vec![
                out(&bob, 21_000, Branch::Pay, 0),
                out(&alice, 4_000, Branch::Pay, 1),
            ],
            refund: vec![out(&alice, 25_000, Branch::Refund, 0)],
            keys,
        }
    }

    fn refund_output(&self, position: usize) -> Output {
        let d = ephemeral(EPHEMERAL_LOCK)
            .derive(
                &owner(ALICE).address(),
                Msat::from_msat(25_000),
                Branch::Refund,
                position,
            )
            .unwrap();
        Output::from_derivation(self.keys.keyset(), &d).unwrap()
    }

    fn proposal(&self, terms: impl Into<LockTerms>) -> Proposal {
        self.assemble(
            self.pay.clone(),
            self.refund.clone(),
            Msat::from_msat(100),
            terms,
        )
    }

    fn assemble(
        &self,
        pay: Vec<Output>,
        refund: Vec<Output>,
        refund_fee: Msat,
        terms: impl Into<LockTerms>,
    ) -> Proposal {
        Proposal::new(
            self.keys.keyset(),
            self.inputs.iter().map(|(m, _)| m.clone()).collect(),
            self.eph,
            pay,
            Msat::from_msat(100),
            Some(TimedLock::new(terms, refund, refund_fee).unwrap()),
        )
        .unwrap()
    }

    fn secrets(&self) -> Vec<Scalar> {
        self.inputs.iter().map(|(_, s)| *s).collect()
    }
}

fn outputs_json(outputs: &[Output]) -> Vec<Value> {
    outputs
        .iter()
        .map(|o| json!({ "C": h(o.commitment().0), "masked_amount": dec(o.masked_amount()) }))
        .collect()
}

fn proposal_input(p: &Proposal) -> Value {
    let lock = p.lock().map(|l| {
        json!({
            "kind": kind_name(l.terms()),
            "refund_fee": dec(l.fee().msat()),
            "refund_outputs": outputs_json(l.refund()),
            "terms": h(l.terms().to_bytes()),
        })
    });
    json!({
        "eph": h(p.ephemeral().0),
        "fee": dec(p.fee().msat()),
        "inputs": p.inputs().iter().map(|m| h(m.to_bytes())).collect::<Vec<_>>(),
        "keyset": h(p.keyset_id()),
        "lock": lock,
        "outputs": outputs_json(p.outputs()),
    })
}

fn proposal_vector(f: &mut File, name: &str, p: &Proposal) -> Vec<u8> {
    let bytes = p.commitment_bytes();
    assert!(&Proposal::from_commitment_bytes(&bytes).unwrap() == p);
    assert_eq!(p.id(), body_id(&bytes));
    f.vector(
        name,
        "The lock proposal",
        proposal_input(p),
        json!({
            "commitment_bytes": h(&bytes), "id": h(p.id().as_bytes()), "length": bytes.len(),
            "valid": true,
        }),
    );
    bytes
}

fn proposals(f: &mut File, spec: &Spec) {
    let base = spec.proposal(hash_terms());
    let bytes = proposal_vector(f, "proposal/hash", &base);
    let point = spec.proposal(point_terms());
    proposal_vector(f, "proposal/point", &point);
    let tx = spec.proposal(tx_terms());
    proposal_vector(f, "proposal/tx", &tx);
    let no_lock = Proposal::new(
        spec.keys.keyset(),
        base.inputs().to_vec(),
        spec.eph,
        spec.pay.clone(),
        Msat::from_msat(100),
        None,
    )
    .unwrap();
    let plain = proposal_vector(f, "proposal/no-lock-part", &no_lock);
    assert_eq!(&bytes[..plain.len() - 1], &plain[..plain.len() - 1]);
    assert_eq!(plain.last(), Some(&0));

    let hash = hash_terms();
    let other_expiry = TimedTerms::new(REGTEST, *hash.checkpoint(), 1001, 3, *hash.hash()).unwrap();
    let other_hash =
        TimedTerms::new(REGTEST, *hash.checkpoint(), 1000, 3, lock_hash(&[0x18; 32])).unwrap();
    let other_depth = TimedTerms::new(REGTEST, *hash.checkpoint(), 1000, 4, *hash.hash()).unwrap();
    let swapped_pay: Vec<Output> = spec.pay.iter().rev().cloned().collect();
    let variants = [
        ("expiry-plus-one", spec.proposal(other_expiry)),
        ("another-hash", spec.proposal(other_hash)),
        ("another-depth", spec.proposal(other_depth)),
        (
            "refund-fee-plus-one",
            spec.assemble(
                spec.pay.clone(),
                spec.refund.clone(),
                Msat::from_msat(101),
                hash.clone(),
            ),
        ),
        (
            "another-refund-output",
            spec.assemble(
                spec.pay.clone(),
                vec![spec.refund_output(1)],
                Msat::from_msat(100),
                hash.clone(),
            ),
        ),
        (
            "pay-outputs-swapped",
            spec.assemble(
                swapped_pay,
                spec.refund.clone(),
                Msat::from_msat(100),
                hash.clone(),
            ),
        ),
    ];
    let mut ids = vec![base.id()];
    for (name, p) in &variants {
        proposal_vector(f, &format!("proposal/hash-{name}"), p);
        assert!(!ids.contains(&p.id()), "{name}");
        ids.push(p.id());
    }
    for id in [point.id(), tx.id(), no_lock.id()] {
        assert!(!ids.contains(&id));
        ids.push(id);
    }

    let refund_at = bytes.len() - 8 - 41 - 4;
    let terms_at = refund_at - 73;
    let pay_output_at = 10 + 32 + 33 + 4 + 2 * 64 + 4;
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("lock-kind-4", with(&bytes, terms_at - 1, &[4])),
        ("lock-kind-255", with(&bytes, terms_at - 1, &[255])),
        ("terms-cut-short", bytes[..terms_at + 72].to_vec()),
        ("terms-expiry-zero", with(&bytes, terms_at + 33, &[0; 4])),
        ("terms-profile-2", with(&bytes, terms_at, &[2])),
        (
            "refund-count-zero",
            with(&bytes, refund_at, &0u32.to_be_bytes()),
        ),
        (
            "refund-count-beyond-the-bytes",
            with(&bytes, refund_at, &2u32.to_be_bytes()),
        ),
        (
            "refund-fee-2-48",
            with(&bytes, bytes.len() - 8, &(1u64 << 48).to_be_bytes()),
        ),
        (
            "refund-output-is-identity",
            with(&bytes, refund_at + 4, &[0; 33]),
        ),
        (
            "refund-output-equals-pay-output",
            with(
                &bytes,
                refund_at + 4,
                &bytes[pay_output_at..pay_output_at + 41],
            ),
        ),
        ("trailing-byte", [&bytes[..], &[0]].concat()),
        ("one-byte-short", bytes[..bytes.len() - 1].to_vec()),
    ];
    for (name, b) in refused {
        let ok = Proposal::from_commitment_bytes(&b).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("proposal/refuse-{name}"),
            "The lock proposal",
            json!({ "commitment_bytes": h(&b) }),
            valid(ok),
        );
    }
    let duplicate_pay = with(
        &bytes,
        pay_output_at + 41,
        &bytes[pay_output_at..pay_output_at + 41],
    );
    assert!(Proposal::from_commitment_bytes(&duplicate_pay).is_err());
    f.vector(
        "proposal/refuse-pay-outputs-equal",
        "The lock proposal",
        json!({ "commitment_bytes": h(&duplicate_pay) }),
        valid(false),
    );
}

struct Certified {
    name: &'static str,
    proposal: Proposal,
    signed: SignedProposal,
    certificate: Certificate,
}

fn domain_of(terms: &LockTerms) -> &'static str {
    match terms {
        LockTerms::Hash(_) => HASH_DOMAIN,
        LockTerms::Tx(_) => TX_DOMAIN,
        LockTerms::Point(_) => POINT_DOMAIN,
        LockTerms::Signature(_) => SIGNATURE_DOMAIN,
    }
}

fn message_of(cert: &Certificate, domain: &str) -> [u8; 32] {
    let m = cert.metadata();
    tagged_hash(
        domain,
        &[
            m.keyset_id(),
            m.source_id().as_bytes(),
            &input_root(m.inputs()).unwrap(),
            &m.terms().root(),
        ],
    )
}

fn certificates(f: &mut File, spec: &Spec) -> Vec<Certified> {
    let keyset = spec.keys.keyset();
    let mut made = vec![];
    let cases: [(&'static str, LockTerms, usize); 3] = [
        ("hash", hash_terms().into(), 216),
        ("point", point_terms().into(), 217),
        ("tx", tx_terms().into(), 220),
    ];
    for (name, terms, fixed) in cases {
        let proposal = spec.proposal(terms.clone());
        let vector = format!("certificate/{name}");
        let kept_signed = f
            .kept(&vector, "signed")
            .and_then(|b| SignedProposal::from_bytes(keyset, &b).ok())
            .filter(|s| s.proposal() == &proposal);
        let signed = kept_signed.unwrap_or_else(|| {
            SignedProposal::sign(
                keyset,
                proposal.clone(),
                Authorization::Plain,
                &spec.secrets(),
            )
            .unwrap()
        });
        let kept_certificate = f
            .kept(&vector, "certificate")
            .and_then(|b| Certificate::from_bytes(keyset, &b).ok())
            .filter(|c| c.verify_source(keyset, &signed).is_ok());
        let certificate =
            kept_certificate.unwrap_or_else(|| Certificate::attest(&spec.keys, &signed).unwrap());
        let bytes = certificate.to_bytes();
        let n = proposal.inputs().len();
        assert_eq!(bytes.len(), fixed + 64 * n);
        let m = certificate.metadata();
        let mut sorted: Vec<Message> = proposal.inputs().to_vec();
        sorted.sort_unstable();
        assert_eq!(m.inputs(), &sorted[..]);
        assert_eq!(m.terms(), &terms);
        f.vector(
            &vector,
            "Bytes",
            json!({
                "certificate": h(&bytes), "note_keyset": h(keyset.to_bytes()),
                "signed": h(signed.to_bytes()),
            }),
            json!({
                "inputs": m.inputs().iter().map(|i| h(i.to_bytes())).collect::<Vec<_>>(),
                "keyset": h(m.keyset_id()),
                "length": bytes.len(),
                "signature": h(certificate.signature().0),
                "source": h(m.source_id().as_bytes()),
                "tag": h(&bytes[..11]),
                "terms": h(m.terms().to_bytes()),
                "valid": true,
            }),
        );
        let domain = domain_of(&terms);
        let message = message_of(&certificate, domain);
        schnorr_verify(keyset.issuer(), &message, &certificate.signature()).unwrap();
        f.vector(
            &format!("message/{name}"),
            "What the hub signs",
            json!({
                "domain": domain, "inputs": m.inputs().iter().map(|i| h(i.to_bytes())).collect::<Vec<_>>(),
                "issuer": h(keyset.issuer()), "keyset": h(m.keyset_id()),
                "signature": h(certificate.signature().0), "source": h(m.source_id().as_bytes()),
                "terms": h(m.terms().to_bytes()),
            }),
            json!({
                "input_root": h(input_root(m.inputs()).unwrap()),
                "message": h(message),
                "terms_root": h(m.terms().root()),
                "valid": true,
            }),
        );
        made.push(Certified {
            name,
            proposal,
            signed,
            certificate,
        });
    }

    let hash = &made[0];
    let other = domain_of(made[1].proposal.lock().unwrap().terms());
    let message = message_of(&hash.certificate, other);
    let ok = schnorr_verify(keyset.issuer(), &message, &hash.certificate.signature()).is_ok();
    assert!(!ok);
    let m = hash.certificate.metadata();
    f.vector(
        "message/hash-signature-under-the-point-domain",
        "What the hub signs",
        json!({
            "domain": other, "inputs": m.inputs().iter().map(|i| h(i.to_bytes())).collect::<Vec<_>>(),
            "issuer": h(keyset.issuer()), "keyset": h(m.keyset_id()),
            "signature": h(hash.certificate.signature().0), "source": h(m.source_id().as_bytes()),
            "terms": h(m.terms().to_bytes()),
        }),
        valid(ok),
    );
    let reversed = [m.inputs()[1].clone(), m.inputs()[0].clone()];
    assert!(input_root(&reversed).is_err());
    assert!(input_root(&[]).is_err());
    assert!(input_root(&[reversed[0].clone(), reversed[0].clone()]).is_err());
    f.vector(
        "input-root/sorted",
        "What the hub signs",
        json!({ "inputs": m.inputs().iter().map(|i| h(i.to_bytes())).collect::<Vec<_>>() }),
        json!({ "input_root": h(input_root(m.inputs()).unwrap()), "valid": true }),
    );
    for (name, inputs) in [
        ("not-increasing", reversed.to_vec()),
        ("repeated", vec![reversed[0].clone(), reversed[0].clone()]),
        ("none", vec![]),
    ] {
        f.vector(
            &format!("input-root/refuse-{name}"),
            "What the hub signs",
            json!({ "inputs": inputs.iter().map(|i| h(i.to_bytes())).collect::<Vec<_>>() }),
            valid(false),
        );
    }
    made
}

fn verifying_certificates(f: &mut File, spec: &Spec, made: &[Certified]) {
    let keyset = spec.keys.keyset();
    let section = "Verifying";
    let other_keys = IssuerKeys::from_seed(&SEED_B, 0);
    let hash = &made[0];
    let bytes = hash.certificate.to_bytes();
    let n = hash.proposal.inputs().len();
    let terms_at = 79 + 64 * n;
    let sig_at = bytes.len() - 64;
    let not_on_curve = hex::decode(NOT_ON_CURVE_X).unwrap();
    let swapped = {
        let mut b = bytes.clone();
        let (first, second) = (b[79..143].to_vec(), b[143..207].to_vec());
        b[79..143].copy_from_slice(&second);
        b[143..207].copy_from_slice(&first);
        b
    };
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("tag-version-6", with(&bytes, 10, &[6])),
        ("tag-of-another-kind", with(&bytes, 10, &[4])),
        ("keyset-byte-flipped", flip(&bytes, 11)),
        ("source-byte-flipped", flip(&bytes, 43)),
        ("count-zero", with(&bytes, 75, &0u32.to_be_bytes())),
        (
            "count-one-more-than-the-bytes-hold",
            with(&bytes, 75, &3u32.to_be_bytes()),
        ),
        (
            "input-not-a-valid-identity",
            with(&bytes, 79, &not_on_curve),
        ),
        ("inputs-not-increasing", swapped),
        ("terms-expiry-zero", with(&bytes, terms_at + 33, &[0; 4])),
        ("terms-hash-byte-flipped", flip(&bytes, terms_at + 50)),
        ("signature-byte-flipped", flip(&bytes, sig_at + 10)),
        ("one-byte-short", bytes[..bytes.len() - 1].to_vec()),
        ("trailing-byte", [&bytes[..], &[0]].concat()),
    ];
    for (name, b) in refused {
        let ok = Certificate::from_bytes(keyset, &b).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("verify/refuse-{name}"),
            section,
            json!({ "certificate": h(&b), "note_keyset": h(keyset.to_bytes()) }),
            valid(ok),
        );
    }
    let ok = Certificate::from_bytes(other_keys.keyset(), &bytes).is_ok();
    assert!(!ok);
    f.vector(
        "verify/refuse-another-hubs-keyset",
        section,
        json!({ "certificate": h(&bytes), "note_keyset": h(other_keys.keyset().to_bytes()) }),
        valid(ok),
    );
    for c in made {
        let ok = Certificate::from_bytes(keyset, &c.certificate.to_bytes()).is_ok();
        assert!(ok);
        let matched = c
            .certificate
            .authenticate_source(keyset, &c.proposal, c.signed.signatures())
            .is_ok();
        assert!(matched);
        f.vector(
            &format!("verify/matches-its-proposal-{}", c.name),
            section,
            json!({
                "certificate": h(c.certificate.to_bytes()), "note_keyset": h(keyset.to_bytes()),
                "signed": h(c.signed.to_bytes()),
            }),
            valid(matched),
        );
    }
    let (point, tx) = (&made[1], &made[2]);
    for (name, other) in [("point-lock", point), ("tx-lock", tx)] {
        let ok = hash
            .certificate
            .verify_source(keyset, &other.signed)
            .is_ok();
        assert!(!ok);
        f.vector(
            &format!("verify/refuse-another-lock-{name}"),
            section,
            json!({
                "certificate": h(hash.certificate.to_bytes()), "note_keyset": h(keyset.to_bytes()),
                "signed": h(other.signed.to_bytes()),
            }),
            valid(ok),
        );
    }
    let mut wrong_signatures = hash.signed.signatures().to_vec();
    wrong_signatures.reverse();
    let ok = hash
        .certificate
        .authenticate_source(keyset, &hash.proposal, &wrong_signatures)
        .is_ok();
    assert!(!ok);
    f.vector(
        "verify/refuse-owner-signatures-in-another-order",
        section,
        json!({
            "certificate": h(hash.certificate.to_bytes()), "note_keyset": h(keyset.to_bytes()),
            "proposal": h(hash.proposal.commitment_bytes()),
            "signatures": wrong_signatures.iter().map(|s| h(s.0)).collect::<Vec<_>>(),
        }),
        valid(ok),
    );
}

fn activation(f: &mut File) {
    let section = "The activation output";
    for (name, secret) in [
        ("preimage", PREIMAGE),
        ("point-secret", POINT_SECRET),
        ("zeros", [0; 32]),
    ] {
        let script = activation_script(&secret);
        assert_eq!(activation_secret(&script), Some(secret));
        f.vector(
            &format!("activation/script-of-{name}"),
            section,
            json!({ "secret": h(secret) }),
            json!({ "length": script.len(), "script": h(&script), "valid": true }),
        );
    }
    let script = activation_script(&PREIMAGE);
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("magic-version-2", with(&script, 12, &[2])),
        ("magic-byte-flipped", flip(&script, 5)),
        ("op-return-missing", with(&script, 0, &[0x6b])),
        ("push-opcode-pushdata1", with(&script, 1, &[0x4c])),
        ("push-length-44", with(&script, 1, &[0x2c])),
        ("secret-one-byte-short", script[..script.len() - 1].to_vec()),
        ("trailing-byte", [&script[..], &[0]].concat()),
        ("empty", vec![]),
    ];
    for (name, b) in refused {
        let ok = activation_secret(&b).is_some();
        assert!(!ok, "{name}");
        f.vector(
            &format!("activation/refuse-{name}"),
            section,
            json!({ "script": h(&b) }),
            valid(ok),
        );
    }

    let section = "What an activation decides";
    let cases: Vec<(&str, LockTerms, [u8; 32])> = vec![
        ("hash-lock-by-its-preimage", hash_terms().into(), PREIMAGE),
        (
            "hash-lock-by-another-secret",
            hash_terms().into(),
            POINT_SECRET,
        ),
        (
            "point-lock-by-its-scalar",
            point_terms().into(),
            POINT_SECRET,
        ),
        (
            "point-lock-by-a-hash-preimage",
            point_terms().into(),
            PREIMAGE,
        ),
        ("point-lock-by-zero", point_terms().into(), [0; 32]),
    ];
    for (name, terms, secret) in cases {
        let script = activation_script(&secret);
        let read = activation_secret(&script).unwrap();
        let ok = terms.pays(&read);
        f.vector(
            &format!("activation/of-{name}"),
            section,
            json!({ "kind": kind_name(&terms), "script": h(&script), "terms": h(terms.to_bytes()) }),
            valid(ok),
        );
    }
}

fn own_locks(f: &mut File) {
    let section = "The hub's own locks";
    let keys = hub();
    let ks = keys.keyset().value();
    let hash = lock_hash(&PREIMAGE);
    let context = own_lock_context(&hash);
    assert_eq!(
        context,
        tagged_hash("licash/value/public", &[b"lock", &[0], &hash])
    );
    f.vector(
        "own-lock/context",
        section,
        json!({ "hash": h(hash) }),
        json!({ "context": h(context) }),
    );
    let other = own_lock_context(&lock_hash(&[0x18; 32]));
    assert_ne!(other, context);

    let bob = owner(BOB);
    let e = ephemeral(EPHEMERAL_LOCK);
    let (amount, position) = (21_000u64, 0u32);
    let d = e
        .derive(
            &bob.address(),
            Msat::from_msat(amount),
            Branch::Pay,
            position as usize,
        )
        .unwrap();
    let c = d.commitment(keys.keyset());
    let vector = "own-lock/public-proof";
    let kept = f
        .kept(vector, "proof")
        .and_then(|b| PublicProof::from_bytes(&b).ok())
        .filter(|p| public_verify(ks, &context, position, amount, &c, p).is_ok());
    let proof = kept.unwrap_or_else(|| public_prove(ks, &context, position, d.opening()));
    public_verify(ks, &context, position, amount, &c, &proof).unwrap();
    let input = |hash: [u8; 32], position: u32, amount: u64, c: &Point| {
        json!({
            "C": h(c.0), "amount": dec(amount), "hash": h(hash), "position": position,
            "proof": h(proof.to_bytes()), "value_keyset": h(ks.to_bytes()),
        })
    };
    f.vector(
        vector,
        section,
        input(hash, position, amount, &c),
        valid(true),
    );
    let wrong_hash = lock_hash(&[0x18; 32]);
    let cases: Vec<(&str, [u8; 32], u32, u64)> = vec![
        ("another-hash", wrong_hash, position, amount),
        ("another-position", hash, position + 1, amount),
        ("another-amount", hash, position, amount + 1),
    ];
    for (name, hash, position, amount) in cases {
        let ok = public_verify(ks, &own_lock_context(&hash), position, amount, &c, &proof).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("own-lock/refuse-{name}"),
            section,
            input(hash, position, amount, &c),
            valid(ok),
        );
    }
}

fn release_entry(bytes: &[u8], at: usize) -> &[u8] {
    &bytes[RELEASE_HEAD + at * RELEASE_ENTRY..RELEASE_HEAD + (at + 1) * RELEASE_ENTRY]
}

fn point_proj(p: &Point) -> ProjectivePoint {
    Pt::from_point(p).unwrap().to_projective()
}

fn releases(f: &mut File, spec: &Spec) {
    let keyset = spec.keys.keyset();
    let lock = spec.proposal(hash_terms());
    let other_lock = spec.proposal(
        TimedTerms::new(REGTEST, checkpoint(REGTEST), 1001, 3, lock_hash(&PREIMAGE)).unwrap(),
    );
    let other_keys = IssuerKeys::from_seed(&SEED_B, 0);
    let lock_bytes = lock.commitment_bytes();
    let mut made: Vec<(&str, Release)> = vec![];
    for (name, seed) in [("bob", BOB), ("alice", ALICE)] {
        let wallet = owner(seed);
        let received: Vec<Received> = wallet
            .scan_key()
            .receive(keyset, &lock)
            .unwrap()
            .into_iter()
            .filter(|r| r.branch == Branch::Pay)
            .collect();
        assert_eq!(received.len(), 1);
        let vector = format!("release/{name}");
        let kept = f
            .kept(&vector, "release")
            .and_then(|b| Release::from_bytes(&b).ok())
            .filter(|r| r.verify(keyset, &lock).is_ok());
        let release = kept.unwrap_or_else(|| {
            Release::sign(keyset, &lock, wallet.spend_secret(), &received).unwrap()
        });
        release.verify(keyset, &lock).unwrap();
        let bytes = release.to_bytes();
        assert_eq!(Release::from_bytes(&bytes).unwrap(), release);
        assert_eq!(bytes.len(), 83 + 228);
        f.vector(
            &vector,
            "The release",
            json!({
                "lock": h(&lock_bytes), "note_keyset": h(keyset.to_bytes()), "release": h(&bytes),
            }),
            json!({
                "count": 1,
                "identities": release.identities().map(|i| h(i.to_bytes())).collect::<Vec<_>>(),
                "length": bytes.len(),
                "lock_id": h(release.lock_id().as_bytes()),
                "positions": release.positions().collect::<Vec<_>>(),
                "valid": true,
            }),
        );
        made.push((name, release));
    }
    let (bob, alice) = (made[0].1.clone(), made[1].1.clone());

    let identities: Vec<Message> = bob.identities().cloned().collect();
    let mut expected = b"LICASH-SP\x03".to_vec();
    expected.extend(keyset.id());
    expected.extend([0u8; 33]);
    expected.extend((identities.len() as u32).to_be_bytes());
    for i in &identities {
        expected.extend(i.to_bytes());
    }
    expected.extend(lock.id().as_bytes());
    assert_eq!(bob.body(), expected);
    assert_eq!(bob.id(), body_id(&expected));
    assert!(Proposal::from_commitment_bytes(&expected).is_err());
    let digest = plain_digest(&bob.id());
    let sig_at = RELEASE_HEAD + 64 + 4;
    let signature = Signature(bob.to_bytes()[sig_at..sig_at + 64].try_into().unwrap());
    schnorr_verify(identities[0].owner(), &digest, &signature).unwrap();
    f.vector(
        "release/signed-digest",
        "What is signed",
        json!({
            "identities": identities.iter().map(|i| h(i.to_bytes())).collect::<Vec<_>>(),
            "keyset": h(keyset.id()), "lock": h(lock.id().as_bytes()),
            "signature": h(signature.0),
        }),
        json!({
            "body": h(&expected), "digest": h(digest), "id": h(bob.id().as_bytes()),
            "valid": true,
        }),
    );

    let bytes = bob.to_bytes();
    let entry = release_entry(&bytes, 0);
    let identity = Message::from_bytes(&entry[..64]).unwrap();
    let position = u32::from_be_bytes(entry[64..68].try_into().unwrap());
    let scalar = |at: usize| {
        ScalarBytes(entry[at..at + 32].try_into().unwrap())
            .to_scalar()
            .unwrap()
    };
    let (e, s_v, s_s) = (scalar(132), scalar(164), scalar(196));
    let vks = keyset.value();
    let c = lock.outputs()[position as usize].commitment();
    let m = note_m(identity.owner(), identity.hold());
    let y = point_proj(&c) - point_proj(&vks.xm()) * m;
    let challenge = |position: u32, r: &Point| {
        scalar_from_hash(&tagged_hash(
            "licash/value/release",
            &[
                &vks.id(),
                lock.id().as_bytes(),
                &position.to_le_bytes(),
                &identity.to_bytes(),
                &c.0,
                &r.0,
            ],
        ))
    };
    let r = Point::from_projective(&(point_proj(&vks.xv()) * s_v + generator_mul(&s_s) - y * e));
    assert_eq!(challenge(position, &r), e);
    assert_ne!(challenge(position + 1, &r), e);
    let proof_input = |position: u32| {
        json!({
            "C": h(c.0), "e": h(&entry[132..164]), "identity": h(identity.to_bytes()),
            "lock": h(lock.id().as_bytes()), "position": position,
            "s_s": h(&entry[196..228]), "s_v": h(&entry[164..196]),
            "value_keyset": h(vks.to_bytes()),
        })
    };
    f.vector(
        "release/opening-proof",
        "What shows the output is the lock's",
        proof_input(position),
        json!({
            "R": h(r.0), "Y": h(Point::from_projective(&y).0),
            "m": h(ScalarBytes::from_scalar(&m).0), "valid": true,
        }),
    );
    f.vector(
        "release/opening-proof-at-another-position",
        "What shows the output is the lock's",
        proof_input(position + 1),
        valid(false),
    );

    let covers = |releases: &[&Release]| {
        let owned: Vec<Release> = releases.iter().map(|r| (*r).clone()).collect();
        covers_pay(keyset, &lock, &owned).is_ok()
    };
    let covering: Vec<(&str, Vec<&Release>, bool)> = vec![
        ("bob-and-alice", vec![&bob, &alice], true),
        ("alice-and-bob", vec![&alice, &bob], true),
        ("bob-alone", vec![&bob], false),
        ("none", vec![], false),
        ("bob-twice-and-alice", vec![&bob, &bob, &alice], false),
    ];
    for (name, set, expect) in covering {
        let ok = covers(&set);
        assert_eq!(ok, expect, "{name}");
        f.vector(
            &format!("release/covers-{name}"),
            "Verifying a release",
            json!({
                "lock": h(&lock_bytes), "note_keyset": h(keyset.to_bytes()),
                "releases": set.iter().map(|r| h(r.to_bytes())).collect::<Vec<_>>(),
            }),
            valid(ok),
        );
    }

    let section = "Verifying a release";
    let verify_case =
        |f: &mut File, name: &str, bytes: &[u8], lock: &Proposal, keyset_bytes: Vec<u8>| {
            let accepted = Release::from_bytes(bytes).is_ok_and(|r| r.verify(keyset, lock).is_ok());
            assert!(!accepted, "{name}");
            f.vector(
                &format!("release/refuse-{name}"),
                section,
                json!({
                    "lock": h(lock.commitment_bytes()), "note_keyset": h(keyset_bytes),
                    "release": h(bytes),
                }),
                valid(accepted),
            );
        };
    let ks_bytes = keyset.to_bytes();
    verify_case(f, "another-lock", &bytes, &other_lock, ks_bytes.clone());
    let ok = bob.verify(other_keys.keyset(), &lock).is_ok();
    assert!(!ok);
    f.vector(
        "release/refuse-another-hubs-keyset",
        section,
        json!({
            "lock": h(&lock_bytes), "note_keyset": h(other_keys.keyset().to_bytes()),
            "release": h(&bytes),
        }),
        valid(ok),
    );
    let at = |offset: usize| RELEASE_HEAD + offset;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("lock-id-byte-flipped", flip(&bytes, 15 + 32 + 3)),
        (
            "signature-byte-flipped",
            flip(&bytes, at(sig_at - RELEASE_HEAD + 20)),
        ),
        ("opening-proof-e-flipped", flip(&bytes, at(132 + 5))),
        ("opening-proof-s-v-flipped", flip(&bytes, at(164 + 5))),
        ("opening-proof-s-s-flipped", flip(&bytes, at(196 + 5))),
        ("identity-owner-key-flipped", flip(&bytes, at(3))),
        (
            "position-1-of-another-owner",
            with(&bytes, at(64), &1u32.to_be_bytes()),
        ),
        (
            "position-beyond-the-pay-outputs",
            with(&bytes, at(64), &9u32.to_be_bytes()),
        ),
        ("tag-version-2", with(&bytes, 14, &[2])),
        ("count-zero", {
            let mut b = bytes[..RELEASE_HEAD].to_vec();
            b[RELEASE_HEAD - 4..].copy_from_slice(&0u32.to_be_bytes());
            b
        }),
        (
            "count-65",
            with(&bytes, RELEASE_HEAD - 4, &65u32.to_be_bytes()),
        ),
        (
            "count-beyond-the-bytes",
            with(&bytes, RELEASE_HEAD - 4, &2u32.to_be_bytes()),
        ),
        (
            "positions-repeated",
            [&bytes[..], release_entry(&bytes, 0)].concat(),
        ),
        ("e-not-a-scalar", with(&bytes, at(132), &[0xff; 32])),
        ("s-v-not-a-scalar", with(&bytes, at(164), &[0xff; 32])),
        (
            "identity-hold-key-not-on-curve",
            with(&bytes, at(32), &hex::decode(NOT_ON_CURVE_X).unwrap()),
        ),
        ("trailing-byte", [&bytes[..], &[0]].concat()),
        ("one-byte-short", bytes[..bytes.len() - 1].to_vec()),
    ];
    for (name, b) in cases {
        verify_case(f, name, &b, &lock, ks_bytes.clone());
    }
}

fn hop_json(hop: &Hop) -> Value {
    json!({
        "confirm": hop.confirm, "depth": hop.depth, "detect": hop.detect,
        "margin": hop.margin, "reaction": hop.reaction, "window": hop.window,
    })
}

fn graph(id: u32) -> GraphTerms {
    GraphTerms {
        id,
        unit_sats: 1,
        bits: 16,
        low_bits: 9,
        deposit_units: 0,
        close_height: 0,
        reserve_alice: 0,
        reserve_hub: 0,
        to_self_delay: 0,
        commit_fee: 0,
        presign_fee: 0,
        dust: 0,
        delta: 0,
        delta_prime: 0,
        deadline_margin: 0,
        request_height: 0,
        response_window: 144,
        publication_window: 6,
        contest_window: 12,
        assert_window: 144,
        challenge_window: 0,
        answer_window: 0,
    }
}

fn graph_json(g: &GraphTerms) -> Value {
    json!({
        "assert_window": g.assert_window, "contest_window": g.contest_window, "id": g.id,
        "publication_window": g.publication_window, "response_window": g.response_window,
    })
}

fn reference() -> Hop {
    Hop {
        window: 144,
        confirm: 33,
        detect: 1,
        margin: 12,
        depth: 3,
        reaction: 6,
    }
}

fn timing(f: &mut File) {
    let hop = reference();
    let expiry = 1000;
    for id in [16, 17, 21] {
        let g = graph(id);
        let span = forced_span(&g).unwrap();
        f.vector(
            &format!("span/graph-{id}"),
            "The terms of a hop",
            json!({ "graph": graph_json(&g) }),
            json!({ "span": span }),
        );
    }
    assert_eq!(forced_span(&graph(17)), Some(150));
    assert_eq!(forced_span(&graph(16)), Some(300));

    let section = "The inequality";
    let trusted = [(hop, expiry), (Hop { margin: 0, ..hop }, expiry), (hop, 5)];
    for (i, (hop, expiry)) in trusted.into_iter().enumerate() {
        let activated = hop.activated_by(expiry).unwrap();
        let upstream = hop.upstream_expiry(expiry).unwrap();
        let lead = hop.lead().unwrap();
        assert_eq!(upstream, expiry + lead);
        assert_eq!(lead, hop.detect + hop.confirm + hop.margin + 1);
        f.vector(
            &format!(
                "lead/trusted-{}",
                ["reference", "no-margin", "early-expiry"][i]
            ),
            section,
            json!({ "expiry": expiry, "hop": hop_json(&hop) }),
            json!({ "activated_by": activated, "lead": lead, "upstream_expiry": upstream }),
        );
    }
    let forced_cases: Vec<(String, Value, u32)> = vec![
        (
            "graph-16".into(),
            graph_json(&graph(16)),
            forced_span(&graph(16)).unwrap(),
        ),
        (
            "graph-17".into(),
            graph_json(&graph(17)),
            forced_span(&graph(17)).unwrap(),
        ),
        (
            "graph-21".into(),
            graph_json(&graph(21)),
            forced_span(&graph(21)).unwrap(),
        ),
        ("span-is-the-hubs-window".into(), Value::Null, hop.window),
    ];
    for (name, graph, span) in forced_cases {
        let by = hop.forced_by(expiry, span).unwrap();
        let upstream = hop.forced_upstream_expiry(expiry, span).unwrap();
        let tail = hop.forced_tail(span).unwrap();
        let lead = hop.forced_lead(span).unwrap();
        assert_eq!(upstream, expiry + lead);
        assert_eq!(
            by,
            expiry + hop.depth + hop.reaction + hop.confirm + span + hop.detect
        );
        assert_eq!(tail, span + hop.detect + hop.margin + 1);
        let mut input = json!({ "expiry": expiry, "hop": hop_json(&hop) });
        if graph.is_null() {
            input["span"] = json!(span);
        } else {
            input["graph"] = graph;
        }
        f.vector(
            &format!("forced/{name}"),
            section,
            input,
            json!({
                "forced_by": by, "forced_lead": lead, "forced_tail": tail,
                "forced_upstream_expiry": upstream, "span": span,
            }),
        );
    }
    assert_eq!(
        hop.forced_lead(hop.window),
        Some(3 + 6 + 144 + 33 + 1 + 12 + 1)
    );
    assert!(hop.forced_by(u32::MAX - 3, 144).is_none());
    f.vector(
        "forced/refuse-sum-overflows-u32",
        section,
        json!({ "expiry": u32::MAX - 3, "hop": hop_json(&hop), "span": 144 }),
        valid(false),
    );
    assert!(hop.upstream_expiry(u32::MAX - 40).is_none());
    f.vector(
        "lead/refuse-sum-overflows-u32",
        section,
        json!({ "expiry": u32::MAX - 40, "hop": hop_json(&hop) }),
        valid(false),
    );

    admission(f, &hop);
    routes(f, &hop);
}

fn admission(f: &mut File, hop: &Hop) {
    let section = "Acceptable expiry, depth and start";
    let now = 1000u32;
    let latest = now + hop.window - hop.depth - hop.reaction;
    let cases: Vec<(&str, u32, u32, Hop)> = vec![
        ("the-latest-expiry", now, latest, *hop),
        ("one-block-later", now, latest + 1, *hop),
        ("the-next-block", now, now + 1, *hop),
        ("expiry-is-now", now, now, *hop),
        ("expiry-below-now", now, now - 1, *hop),
        ("expiry-sum-overflows", now, u32::MAX - 5, *hop),
        ("window-sum-overflows", u32::MAX - 100, u32::MAX - 99, *hop),
        (
            "depth-and-reaction-beyond-the-window",
            now,
            now + 1,
            Hop { window: 8, ..*hop },
        ),
        (
            "window-just-fits-depth-and-reaction",
            now,
            now + 1,
            Hop { window: 10, ..*hop },
        ),
    ];
    for (name, now, expiry, hop) in cases {
        let ok = hop.admits(now, expiry);
        f.vector(
            &format!("admit/{name}"),
            section,
            json!({
                "depth": hop.depth, "expiry": expiry, "now": now, "reaction": hop.reaction,
                "window": hop.window,
            }),
            valid(ok),
        );
    }
    assert!(hop.admits(now, latest));
    assert!(!hop.admits(now, latest + 1));
    assert!(!hop.admits(now, now));
    assert!(!hop.admits(u32::MAX - 100, u32::MAX - 99));
    assert!(Hop { window: 10, ..*hop }.admits(now, now + 1));
    let narrow = Hop { window: 8, ..*hop };
    assert!((0..=now + 400).all(|e| !narrow.admits(now, e)));
    assert!(!narrow.admits(now, now + 1));
}

fn routes(f: &mut File, hop: &Hop) {
    let section = "What each hop checks";
    let route = [*hop, *hop];
    let lead = hop.lead().unwrap();
    let terminal = 1010;
    let e = expiries(terminal, &route).unwrap();
    assert_eq!(e, vec![terminal, terminal + lead]);
    f.vector(
        "route/expiries-two-hops",
        section,
        json!({ "hops": route.iter().map(hop_json).collect::<Vec<_>>(), "terminal": terminal }),
        json!({ "expiries": e }),
    );
    let three = [*hop, *hop, *hop];
    let e3 = expiries(terminal, &three).unwrap();
    assert_eq!(e3, vec![terminal, terminal + lead, terminal + 2 * lead]);
    f.vector(
        "route/expiries-three-hops",
        section,
        json!({ "hops": three.iter().map(hop_json).collect::<Vec<_>>(), "terminal": terminal }),
        json!({ "expiries": e3 }),
    );
    let mixed = [
        Hop { margin: 2, ..*hop },
        Hop {
            confirm: 10,
            ..*hop
        },
        *hop,
    ];
    let em = expiries(terminal, &mixed).unwrap();
    f.vector(
        "route/expiries-hops-differ",
        section,
        json!({ "hops": mixed.iter().map(hop_json).collect::<Vec<_>>(), "terminal": terminal }),
        json!({ "expiries": em }),
    );
    let single = expiries(terminal, &route[..1]).unwrap();
    assert_eq!(single, vec![terminal]);
    f.vector(
        "route/expiries-one-hop",
        section,
        json!({ "hops": [hop_json(hop)], "terminal": terminal }),
        json!({ "expiries": single }),
    );
    assert!(expiries(u32::MAX - 3, &route).is_none());
    f.vector(
        "route/refuse-expiries-overflow",
        section,
        json!({ "hops": route.iter().map(hop_json).collect::<Vec<_>>(), "terminal": u32::MAX - 3 }),
        valid(false),
    );

    let now = 1000;
    let mut cases: Vec<(String, Vec<u32>, Vec<Hop>)> = vec![
        ("admissible-two-hops".into(), e.clone(), route.to_vec()),
        ("admissible-three-hops".into(), e3.clone(), three.to_vec()),
        (
            "upstream-expires-one-block-early".into(),
            vec![e[0], e[1] - 1],
            route.to_vec(),
        ),
        (
            "upstream-expires-one-block-late".into(),
            vec![e[0], e[1] + 1],
            route.to_vec(),
        ),
        ("one-expiry-too-few".into(), vec![e[0]], route.to_vec()),
        (
            "one-expiry-too-many".into(),
            vec![e[0], e[1], e[1] + 100],
            route.to_vec(),
        ),
        (
            "first-lock-already-expired".into(),
            vec![now, now + lead],
            route.to_vec(),
        ),
    ];
    let tight = Hop {
        window: 100,
        ..*hop
    };
    let long = [tight, tight, tight];
    let long_e = expiries(terminal, &long).unwrap();
    cases.push((
        "last-lock-beyond-its-hubs-window".into(),
        long_e,
        long.to_vec(),
    ));
    for (name, expiries, hops) in cases {
        let ok = admissible(now, &expiries, &hops);
        f.vector(
            &format!("route/{name}"),
            section,
            json!({
                "expiries": expiries, "hops": hops.iter().map(hop_json).collect::<Vec<_>>(),
                "now": now,
            }),
            valid(ok),
        );
    }
    assert!(admissible(now, &e, &route));
    assert!(admissible(now, &e3, &three));
    assert!(!admissible(now, &[e[0], e[1] - 1], &route));
    assert!(!admissible(now, &[e[0]], &route));
    assert!(!admissible(now, &[now, now + lead], &route));
    assert!(!admissible(now, &expiries(terminal, &long).unwrap(), &long));
    assert!((now + 1..=now + 300).all(|terminal| !admissible(
        now,
        &expiries(terminal, &long).unwrap(),
        &long
    )));
    let tight_json: Vec<Value> = long.iter().map(hop_json).collect();
    f.vector(
        "route/no-terminal-expiry-is-admissible",
        section,
        json!({ "hops": tight_json, "now": now, "terminals_from": now + 1, "terminals_to": now + 300 }),
        valid(false),
    );
}

fn signature_locks(f: &mut File, spec: &Spec) {
    let key = |secret: &[u8; 32]| x_only_pub(&ScalarBytes(*secret).to_scalar().unwrap());
    let terms_of = |profile, expiry, depth| {
        SignatureTerms::new(
            profile,
            checkpoint(profile),
            expiry,
            depth,
            key(&SIGNER),
            COMMITMENT,
        )
        .unwrap()
    };
    let cases = [
        ("regtest", REGTEST, 1000, 3),
        ("mainnet", ChainProfile::Core30Mainnet, 840_000, 6),
    ];
    for (name, profile, expiry, depth) in cases {
        let terms = terms_of(profile, expiry, depth);
        let bytes = terms.to_bytes();
        assert!(SignatureTerms::from_bytes(&bytes).unwrap() == terms);
        let root = tagged_hash("licash/signature-lock-terms/v1", &[&bytes]);
        assert_eq!(terms.root(), root);
        f.vector(
            &format!("terms/signature/{name}"),
            "Signature terms",
            json!({
                "checkpoint": h(checkpoint(profile)), "commitment": h(COMMITMENT), "depth": depth,
                "expiry": expiry, "key": h(key(&SIGNER)), "profile": profile.tag(),
            }),
            json!({ "length": bytes.len(), "root": h(root), "terms": h(bytes), "valid": true }),
        );
    }
    let terms = terms_of(REGTEST, 1000, 3);
    let bytes = terms.to_bytes().to_vec();
    let off_curve = hex::decode(NOT_ON_CURVE_X).unwrap();
    refuse(
        f,
        "key-not-on-curve",
        "Signature terms",
        "signature",
        with(&bytes, 41, &off_curve),
    );
    refuse(
        f,
        "one-byte-short",
        "Signature terms",
        "signature",
        bytes[..104].to_vec(),
    );

    let id = spec.proposal(terms.clone()).id();
    let other_id = spec.proposal(terms_of(REGTEST, 1000, 4)).id();
    assert_ne!(id, other_id);
    let digest = |id: &ProposalId, commitment: &[u8; 32]| {
        tagged_hash(
            "licash/signature-lock-accept/v1",
            &[id.as_bytes(), commitment],
        )
    };
    assert_eq!(terms.digest(&id), digest(&id, &COMMITMENT));
    for (name, id, commitment) in [
        ("lock", id, COMMITMENT),
        ("another-proposal", other_id, COMMITMENT),
        ("another-commitment", id, OTHER_COMMITMENT),
    ] {
        f.vector(
            &format!("digest/signature/{name}"),
            "Signature terms",
            json!({ "commitment": h(commitment), "source": h(id.as_bytes()) }),
            json!({ "digest": h(digest(&id, &commitment)) }),
        );
    }
    let cases = [
        ("signer", SIGNER, digest(&id, &COMMITMENT), true),
        (
            "another-proposal",
            SIGNER,
            digest(&other_id, &COMMITMENT),
            false,
        ),
        (
            "another-commitment",
            SIGNER,
            digest(&id, &OTHER_COMMITMENT),
            false,
        ),
        (
            "another-signer",
            OTHER_SIGNER,
            digest(&id, &COMMITMENT),
            false,
        ),
    ];
    for (name, secret, signed, expected) in cases {
        let vector = format!("pays/signature/{name}");
        let signature = f
            .kept(&vector, "signature")
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
            .map(Signature)
            .filter(|s| schnorr_verify(&key(&secret), &signed, s).is_ok())
            .unwrap_or_else(|| {
                schnorr_sign(&ScalarBytes(secret).to_scalar().unwrap(), &signed).unwrap()
            });
        let ok = terms.pays(&id, &signature);
        assert_eq!(ok, expected, "{name}");
        f.vector(
            &vector,
            "Signature terms",
            json!({
                "kind": "signature", "signature": h(signature.0),
                "source": h(id.as_bytes()), "terms": h(terms.to_bytes()),
            }),
            valid(ok),
        );
    }
}
