//! `03-note-proofs.json`: chapter 03, `docs/spec/03-note-proofs.md`.

#![allow(clippy::type_complexity)]

use crate::harness::File;
use hex::encode as h;
use k256::{ProjectivePoint, Scalar};
use licash::{
    address::index as branch_index,
    claim::Branch,
    crypto::{generator_mul, scalar_from_hash, tagged_hash, x_only_pub, Point, ScalarBytes},
    note::IssuerKeys,
    value::{
        self, balance_prove, balance_verify, note_m, own_lock_context, public_context,
        public_prove, public_verify, range_prove, range_verify, show, BalanceProof, IssueProof,
        Issued, Keyset, Opening, PublicProof, RangeProof, Sealed, Shown, H_BYTES,
        ISSUED_PLAIN_BYTES, ISSUED_SEALED_BYTES, LEGACY_MAX_OUTPUTS, MAX_INPUTS, MAX_OUTPUTS,
        RANGE_BITS, RANGE_PROOF_BYTES, SEALED_BYTES, SHOWN_BYTES,
    },
};
use serde_json::{json, Value};

const SEED_B: [u8; 32] = [0xa5; 32];
const CTX: [u8; 32] = [0x77; 32];
const OTHER_CTX: [u8; 32] = [0x66; 32];
const INDEX: u32 = 3;
const NOT_BELOW_N: [u8; 32] = [0xff; 32];
const LOCK_HASH: [u8; 32] = [0x42; 32];
const PUBLIC_INDEX: u32 = 2;

fn seed_a() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn largest() -> u64 {
    (1 << 48) - 1
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn sc(s: &Scalar) -> String {
    h(ScalarBytes::from_scalar(s).0)
}

fn dp(p: &Point) -> ProjectivePoint {
    p.to_projective().unwrap()
}

fn enc(p: &ProjectivePoint) -> Point {
    Point::from_projective(p)
}

fn g(s: &Scalar) -> ProjectivePoint {
    generator_mul(s)
}

fn big_h() -> ProjectivePoint {
    dp(&Point(H_BYTES))
}

fn scalar_at(bytes: &[u8], at: usize) -> Scalar {
    ScalarBytes(bytes[at..at + 32].try_into().unwrap())
        .to_scalar()
        .unwrap()
}

fn point_at(bytes: &[u8], at: usize) -> Point {
    Point(bytes[at..at + 33].try_into().unwrap())
}

fn keys_a() -> IssuerKeys {
    IssuerKeys::from_seed(&seed_a(), 0)
}

fn keys_b() -> IssuerKeys {
    IssuerKeys::from_seed(&SEED_B, 0)
}

fn keyset(keys: &IssuerKeys) -> Keyset {
    *keys.keyset().value()
}

fn opening(v: u64) -> Opening {
    Opening {
        v,
        owner: x_only_pub(&Scalar::from(3u64)),
        hold: x_only_pub(&Scalar::from(5u64)),
        s: Scalar::from(7u64),
    }
}

fn put(bytes: &[u8], at: usize, replacement: &[u8]) -> Vec<u8> {
    let mut b = bytes.to_vec();
    b[at..at + replacement.len()].copy_from_slice(replacement);
    b
}

fn flip(bytes: &[u8], at: usize) -> Vec<u8> {
    put(bytes, at, &[bytes[at] ^ 1])
}

fn merged(mut base: Value, extra: Value) -> Value {
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

fn refused(f: &mut File, name: &str, section: &str, input: Value, ok: bool) {
    assert!(!ok, "{name}");
    f.vector(name, section, input, valid(false));
}

fn prefix(ks: &Keyset, ctx: &[u8; 32], index: u32) -> Vec<u8> {
    [&ks.id()[..], ctx, &index.to_le_bytes()].concat()
}

fn ths(tag: &str, prefix: &[u8], body: &[u8]) -> Scalar {
    scalar_from_hash(&tagged_hash(tag, &[prefix, body]))
}

fn point_bytes(points: &[Point]) -> Vec<u8> {
    points.iter().flat_map(|p| p.0).collect()
}

struct Secrets {
    value_seed: [u8; 32],
    x0: Scalar,
    xr: Scalar,
    xv: Scalar,
    xm: Scalar,
}

impl Secrets {
    fn of(seed: &[u8; 32], hub_index: u32) -> Secrets {
        let value_seed = tagged_hash("licash/issuer/value/v4", &[seed, &hub_index.to_be_bytes()]);
        let secret = |label: &str| {
            scalar_from_hash(&tagged_hash(
                "licash/value/key",
                &[&value_seed, label.as_bytes(), &[0u8]],
            ))
        };
        Secrets {
            value_seed,
            x0: secret("x0"),
            xr: secret("xr"),
            xv: secret("xv"),
            xm: secret("xm"),
        }
    }

    fn u_key(&self) -> [u8; 32] {
        tagged_hash("licash/value/u-key", &[&self.value_seed])
    }
}

#[test]
fn proofs() {
    let mut f = File::new("03-note-proofs", "03-note-proofs.md");
    transcript(&mut f);
    contexts(&mut f);
    public_contexts(&mut f);
    let plain = issuance(&mut f);
    let sealed = sealed_issuance(&mut f, &plain);
    let public = public_amount(&mut f);
    let range = range_proofs(&mut f);
    let shown = showing(&mut f, &plain);
    let balance = balancing(&mut f);
    sizes_and_json(&mut f, &plain, &sealed, &public, &range, &shown, &balance);
    f.check();
}

fn transcript(f: &mut File) {
    let section = "The transcript";
    for (name, keys, index) in [
        ("hub-a-index-0", keys_a(), 0u32),
        ("hub-a-index-3", keys_a(), INDEX),
        ("hub-a-index-16909060", keys_a(), 0x0102_0304),
        ("hub-b-index-3", keys_b(), INDEX),
    ] {
        let ks = keyset(&keys);
        f.vector(
            &format!("transcript/prefix-{name}"),
            section,
            json!({ "ctx": h(CTX), "index": index, "keyset": h(ks.to_bytes()) }),
            json!({ "id": h(ks.id()), "prefix": h(prefix(&ks, &CTX, index)) }),
        );
    }
}

fn contexts(f: &mut File) {
    let section = "Contexts and indexes";
    for (name, branch, branch_name, position) in [
        ("payment-3", Branch::Pay, "pay", 3usize),
        ("refund-3", Branch::Refund, "refund", 3),
        ("refund-0", Branch::Refund, "refund", 0),
    ] {
        f.vector(
            &format!("index/{name}"),
            section,
            json!({ "branch": branch_name, "position": position }),
            json!({ "index": branch_index(branch, position).unwrap() }),
        );
    }
    for (name, branch, branch_name) in [
        ("payment", Branch::Pay, "pay"),
        ("refund", Branch::Refund, "refund"),
    ] {
        refused(
            f,
            &format!("index/refuse-{name}-position-2-31"),
            section,
            json!({ "branch": branch_name, "position": 1u64 << 31 }),
            branch_index(branch, 1 << 31).is_ok(),
        );
    }
}

fn public_contexts(f: &mut File) {
    let section = "The public context";
    let cases: [(&str, &str, &[u8]); 3] = [
        ("deposit-one", "deposit", b"one"),
        ("empty-id", "lock", b""),
        ("lock-hash", "lock", &LOCK_HASH),
    ];
    for (name, purpose, id) in cases {
        let ctx = public_context(purpose, id);
        assert_eq!(
            ctx,
            tagged_hash("licash/value/public", &[purpose.as_bytes(), &[0], id])
        );
        if name == "lock-hash" {
            assert_eq!(ctx, own_lock_context(&LOCK_HASH));
        }
        f.vector(
            &format!("public-context/{name}"),
            section,
            json!({ "id": h(id), "purpose": purpose }),
            json!({ "ctx": h(ctx) }),
        );
    }
}

fn issued_input(ks: &Keyset, ctx: &[u8; 32], index: u32, op: &Opening, issued: &[u8]) -> Value {
    json!({
        "P": h(op.owner), "Q": h(op.hold), "amount": dec(op.v), "ctx": h(ctx),
        "index": index, "issued": h(issued), "keyset": h(ks.to_bytes()), "s": sc(&op.s),
    })
}

fn issued_ok(bytes: &[u8], ks: &Keyset, ctx: &[u8; 32], index: u32, op: &Opening) -> bool {
    Issued::from_bytes(bytes)
        .and_then(|i| i.verify(ks, ctx, index, op))
        .is_ok()
}

fn issuance_transcript(ks: &Keyset, ctx: &[u8; 32], index: u32, c: &Point, i: &Issued) -> Value {
    let Issued::Plain { u, v_prime, proof } = i else {
        panic!("a plain issuance")
    };
    let (e, s_x, s_u) = (
        proof.e.to_scalar().unwrap(),
        proof.s_x.to_scalar().unwrap(),
        proof.s_u.to_scalar().unwrap(),
    );
    let (up, vp) = (dp(u), dp(v_prime));
    let c2 = dp(c) + dp(&ks.xr());
    let a = [
        g(&s_u) - up * e,
        big_h() * s_x - dp(&ks.x0()) * e,
        up * s_x + c2 * s_u - vp * e,
    ]
    .map(|p| enc(&p));
    let body = [&c.0[..], &u.0, &v_prime.0, &point_bytes(&a)].concat();
    let challenge = ths("licash/value/is", &prefix(ks, ctx, index), &body);
    assert_eq!(challenge, e);
    json!({
        "A1": h(a[0].0), "A2": h(a[1].0), "A3": h(a[2].0),
        "body": h(body), "challenge": sc(&challenge),
    })
}

fn issuance(f: &mut File) -> Issued {
    let section = "Issuance";
    let keys = keys_a();
    let ks = keyset(&keys);
    let secrets = Secrets::of(&seed_a(), 0);
    let u_key = secrets.u_key();
    let cases = [
        ("index-3", CTX, INDEX, 21_000u64),
        ("index-4", CTX, INDEX + 1, 21_000),
        ("another-ctx", OTHER_CTX, INDEX, 21_000),
        ("another-commitment", CTX, INDEX, 21_001),
    ];
    let mut nonces = vec![];
    for (name, ctx, index, amount) in cases {
        let c = opening(amount).commitment(&ks);
        let a = keys.value().issue(&ctx, index, &c).unwrap();
        let b = keys.value().issue(&ctx, index, &c).unwrap();
        assert_eq!(a.u(), b.u());
        assert_eq!(a.v_prime().unwrap(), b.v_prime().unwrap());
        let u = ths(
            "licash/value/u",
            &u_key,
            &[&ks.id()[..], &ctx, &index.to_le_bytes(), &c.0].concat(),
        );
        assert_eq!(enc(&g(&u)), *a.u());
        let v_prime = enc(&(g(&u) * secrets.x0 + (dp(&c) + dp(&ks.xr())) * u));
        assert_eq!(v_prime, a.v_prime().unwrap());
        nonces.push(*a.u());
        f.vector(
            &format!("issuance/derived-{name}"),
            section,
            json!({
                "C": h(c.0), "ctx": h(ctx), "hub_index": 0, "hub_seed": h(seed_a()),
                "index": index,
            }),
            json!({ "U": h(a.u().0), "V_prime": h(v_prime.0), "u": sc(&u) }),
        );
    }
    for (i, u) in nonces.iter().enumerate() {
        assert!(nonces[i + 1..].iter().all(|w| w != u));
    }

    let op = opening(21_000);
    let c = op.commitment(&ks);
    let fresh = keys.value().issue(&CTX, INDEX, &c).unwrap();
    let plain = f
        .kept("issuance/plain", "issued")
        .and_then(|b| Issued::from_bytes(&b).ok())
        .filter(|i| {
            i.u() == fresh.u()
                && i.v_prime().ok() == fresh.v_prime().ok()
                && i.verify(&ks, &CTX, INDEX, &op).is_ok()
        })
        .unwrap_or(fresh);
    let bytes = plain.to_bytes();
    let mac = value::Note {
        opening: op.clone(),
        issued: plain,
    }
    .mac()
    .unwrap();
    let v_prime = plain.v_prime().unwrap();
    assert_eq!(
        dp(&mac.v),
        dp(&v_prime) - dp(plain.u()) * op.s,
        "V = V' - s*U"
    );
    f.vector(
        "issuance/plain",
        section,
        issued_input(&ks, &CTX, INDEX, &op, &bytes),
        merged(
            json!({
                "C": h(c.0), "U": h(plain.u().0), "V": h(mac.v.0), "V_prime": h(v_prime.0),
                "valid": true,
            }),
            issuance_transcript(&ks, &CTX, INDEX, &c, &plain),
        ),
    );

    let ok = |bytes: &[u8], ks: &Keyset, ctx: &[u8; 32], index: u32, op: &Opening| {
        issued_ok(bytes, ks, ctx, index, op)
    };
    let ks_b = keyset(&keys_b());
    let cases: Vec<(&str, Vec<u8>, Keyset, [u8; 32], u32, Opening)> = vec![
        (
            "proof-byte-flipped",
            flip(&bytes, 140),
            ks,
            CTX,
            INDEX,
            op.clone(),
        ),
        (
            "another-keyset",
            bytes.clone(),
            ks_b,
            CTX,
            INDEX,
            op.clone(),
        ),
        (
            "another-ctx",
            bytes.clone(),
            ks,
            OTHER_CTX,
            INDEX,
            op.clone(),
        ),
        (
            "another-commitment",
            bytes.clone(),
            ks,
            CTX,
            INDEX,
            opening(21_001),
        ),
        (
            "scalar-not-below-n",
            put(&bytes, 67, &NOT_BELOW_N),
            ks,
            CTX,
            INDEX,
            op.clone(),
        ),
        (
            "u-is-the-identity",
            put(&bytes, 1, &[0; 33]),
            ks,
            CTX,
            INDEX,
            op.clone(),
        ),
    ];
    for (name, b, ks, ctx, index, o) in cases {
        let accepted = ok(&b, &ks, &ctx, index, &o);
        refused(
            f,
            &format!("issuance/refuse-{name}"),
            section,
            issued_input(&ks, &ctx, index, &o, &b),
            accepted,
        );
    }

    let section = "The credential the owner keeps";
    let Issued::Plain { u, v_prime, proof } = Issued::from_bytes(&bytes).unwrap() else {
        panic!("plain")
    };
    assert_eq!(bytes.len(), 163);
    f.vector(
        "credential/plain",
        section,
        json!({ "issued": h(&bytes) }),
        json!({
            "U": h(u.0), "V_prime": h(v_prime.0), "e": h(proof.e.0),
            "kind": bytes[0], "length": bytes.len(), "s_u": h(proof.s_u.0),
            "s_x": h(proof.s_x.0), "valid": true,
        }),
    );
    let sealed_length = put(&bytes, 0, &[1]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("kind-2", put(&bytes, 0, &[2])),
        ("kind-1-at-plain-length", sealed_length),
        ("one-byte-short", bytes[..bytes.len() - 1].to_vec()),
    ];
    for (name, b) in cases {
        refused(
            f,
            &format!("credential/refuse-{name}"),
            section,
            json!({ "issued": h(&b) }),
            Issued::from_bytes(&b).is_ok(),
        );
    }
    plain
}

fn sealed_input(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    t_pt: &Point,
    sealed: &[u8],
) -> Value {
    json!({
        "C": h(c.0), "T": h(t_pt.0), "ctx": h(ctx), "index": index,
        "keyset": h(ks.to_bytes()), "sealed": h(sealed),
    })
}

fn seal_transcript(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    t_pt: &Point,
    s: &Sealed,
) -> Value {
    let p = &s.proof;
    let (e, s_x, s_u, s_t) = (
        p.e.to_scalar().unwrap(),
        p.s_x.to_scalar().unwrap(),
        p.s_u.to_scalar().unwrap(),
        p.s_t.to_scalar().unwrap(),
    );
    let (up, vt, tp) = (dp(&s.u), dp(&s.v_tilde), dp(t_pt));
    let c2 = dp(c) + dp(&ks.xr());
    let a = [
        g(&s_u) - up * e,
        big_h() * s_x - dp(&ks.x0()) * e,
        g(&s_t) - tp * e,
        up * (s_x + s_t) + c2 * s_u - vt * e,
    ]
    .map(|p| enc(&p));
    let body = [&c.0[..], &s.u.0, &s.v_tilde.0, &t_pt.0, &point_bytes(&a)].concat();
    let challenge = ths("licash/value/seal", &prefix(ks, ctx, index), &body);
    assert_eq!(challenge, e);
    json!({
        "A1": h(a[0].0), "A2": h(a[1].0), "A3": h(a[2].0), "A4": h(a[3].0),
        "body": h(body), "challenge": sc(&challenge),
    })
}

fn sealed_issuance(f: &mut File, plain: &Issued) -> (Sealed, Issued) {
    let keys = keys_a();
    let ks = keyset(&keys);
    let op = opening(21_000);
    let c = op.commitment(&ks);
    let t = Scalar::from(9u64);
    let t_pt = enc(&g(&t));
    let fresh = keys.value().seal(&CTX, INDEX, &c, &t).unwrap();

    let section = "Sealed issuance";
    assert_eq!(&fresh.u, plain.u());
    let v_tilde = enc(&(dp(&plain.v_prime().unwrap()) + dp(plain.u()) * t));
    assert_eq!(v_tilde, fresh.v_tilde);
    f.vector(
        "seal/derived",
        section,
        json!({
            "C": h(c.0), "ctx": h(CTX), "hub_index": 0, "hub_seed": h(seed_a()),
            "index": INDEX, "t": sc(&t),
        }),
        json!({ "T": h(t_pt.0), "U": h(fresh.u.0), "V_prime": h(plain.v_prime().unwrap().0), "V_tilde": h(v_tilde.0) }),
    );
    let sealed = f
        .kept("seal/answer", "sealed")
        .and_then(|b| Sealed::from_bytes(&b).ok())
        .filter(|s| {
            s.u == fresh.u
                && s.v_tilde == fresh.v_tilde
                && s.verify(&ks, &CTX, INDEX, &c, &t_pt).is_ok()
        })
        .unwrap_or(fresh);
    let bytes = sealed.to_bytes();
    assert_eq!(bytes.len(), 194);

    let section = "The sealed answer";
    f.vector(
        "seal/answer",
        section,
        sealed_input(&ks, &CTX, INDEX, &c, &t_pt, &bytes),
        merged(
            json!({
                "U": h(sealed.u.0), "V_tilde": h(sealed.v_tilde.0), "e": h(sealed.proof.e.0),
                "length": bytes.len(), "s_t": h(sealed.proof.s_t.0),
                "s_u": h(sealed.proof.s_u.0), "s_x": h(sealed.proof.s_x.0), "valid": true,
            }),
            seal_transcript(&ks, &CTX, INDEX, &c, &t_pt, &sealed),
        ),
    );
    let ks_b = keyset(&keys_b());
    let other_t = enc(&g(&Scalar::from(10u64)));
    let cases: Vec<(&str, Vec<u8>, Keyset, [u8; 32], Point)> = vec![
        ("byte-flipped", flip(&bytes, 100), ks, CTX, t_pt),
        ("another-unlock-key", bytes.clone(), ks, CTX, other_t),
        (
            "unlock-key-is-the-identity",
            bytes.clone(),
            ks,
            CTX,
            Point([0; 33]),
        ),
        ("another-keyset", bytes.clone(), ks_b, CTX, t_pt),
        (
            "scalar-not-below-n",
            put(&bytes, 66, &NOT_BELOW_N),
            ks,
            CTX,
            t_pt,
        ),
        ("one-byte-short", bytes[..193].to_vec(), ks, CTX, t_pt),
    ];
    for (name, b, ks, ctx, t_pt) in cases {
        let accepted = Sealed::from_bytes(&b)
            .and_then(|s| s.verify(&ks, &ctx, INDEX, &c, &t_pt))
            .is_ok();
        refused(
            f,
            &format!("seal/refuse-{name}"),
            section,
            sealed_input(&ks, &ctx, INDEX, &c, &t_pt, &b),
            accepted,
        );
    }

    let section = "Before `t` is known";
    let as_plain = Issued::Plain {
        u: sealed.u,
        v_prime: sealed.v_tilde,
        proof: IssueProof {
            e: sealed.proof.e,
            s_x: sealed.proof.s_x,
            s_u: sealed.proof.s_u,
        },
    }
    .to_bytes();
    refused(
        f,
        "seal/refuse-as-an-issuance",
        section,
        issued_input(&ks, &CTX, INDEX, &op, &as_plain),
        issued_ok(&as_plain, &ks, &CTX, INDEX, &op),
    );

    let section = "The opened seal";
    let opened = sealed.open(&t);
    let ob = opened.to_bytes();
    assert_eq!(ob.len(), 227);
    let v_prime = opened.v_prime().unwrap();
    assert_eq!(
        dp(&v_prime),
        dp(&sealed.v_tilde) - dp(&sealed.u) * t,
        "V' = V~ - t*U"
    );
    let mac = value::Note {
        opening: op.clone(),
        issued: opened,
    }
    .mac()
    .unwrap();
    assert_eq!(mac.v, enc(&(dp(&v_prime) - dp(&sealed.u) * op.s)));
    assert!(issued_ok(&ob, &ks, &CTX, INDEX, &op));
    f.vector(
        "opened/seal",
        section,
        issued_input(&ks, &CTX, INDEX, &op, &ob),
        merged(
            json!({
                "C": h(c.0), "T": h(t_pt.0), "U": h(sealed.u.0), "V": h(mac.v.0),
                "V_prime": h(v_prime.0), "V_tilde": h(sealed.v_tilde.0),
                "kind": ob[0], "length": ob.len(), "t": sc(&t), "valid": true,
            }),
            seal_transcript(&ks, &CTX, INDEX, &c, &t_pt, &sealed),
        ),
    );
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "another-t",
            put(&ob, 67, &ScalarBytes::from_scalar(&Scalar::from(10u64)).0),
        ),
        ("t-is-zero", put(&ob, 67, &[0; 32])),
        ("t-not-below-n", put(&ob, 67, &NOT_BELOW_N)),
        ("one-byte-short", ob[..ob.len() - 1].to_vec()),
    ];
    for (name, b) in cases {
        refused(
            f,
            &format!("opened/refuse-{name}"),
            section,
            issued_input(&ks, &CTX, INDEX, &op, &b),
            issued_ok(&b, &ks, &CTX, INDEX, &op),
        );
    }
    (sealed, opened)
}

struct PublicCase {
    ks: Keyset,
    ctx: [u8; 32],
    index: u32,
    v: u64,
    c: Point,
}

fn public_input(case: &PublicCase, proof: &[u8]) -> Value {
    json!({
        "C": h(case.c.0), "amount": dec(case.v), "ctx": h(case.ctx), "index": case.index,
        "keyset": h(case.ks.to_bytes()), "proof": h(proof),
    })
}

fn public_ok(case: &PublicCase, bytes: &[u8]) -> bool {
    PublicProof::from_bytes(bytes)
        .and_then(|p| public_verify(&case.ks, &case.ctx, case.index, case.v, &case.c, &p))
        .is_ok()
}

fn public_transcript(case: &PublicCase, p: &PublicProof) -> Value {
    let (e, s_m, s_s) = (
        p.e.to_scalar().unwrap(),
        p.s_m.to_scalar().unwrap(),
        p.s_s.to_scalar().unwrap(),
    );
    let y = dp(&case.c) - dp(&case.ks.xv()) * Scalar::from(case.v);
    let a = enc(&(dp(&case.ks.xm()) * s_m + g(&s_s) - y * e));
    let body = [&case.v.to_le_bytes()[..], &case.c.0, &a.0].concat();
    let challenge = ths(
        "licash/value/public",
        &prefix(&case.ks, &case.ctx, case.index),
        &body,
    );
    assert_eq!(challenge, e);
    json!({ "A": h(a.0), "body": h(body), "challenge": sc(&challenge) })
}

fn public_amount(f: &mut File) -> PublicProof {
    let section = "The public amount proof";
    let keys = keys_a();
    let ks = keyset(&keys);
    let ctx = own_lock_context(&LOCK_HASH);
    let mut first = None;
    for (name, v) in [
        ("amount-21000", 21_000u64),
        ("amount-0", 0),
        ("amount-2-48", 1 << 48),
    ] {
        let op = opening(v);
        let case = PublicCase {
            ks,
            ctx,
            index: PUBLIC_INDEX,
            v,
            c: op.commitment(&ks),
        };
        let vector = format!("public/{name}");
        let proof = f
            .kept(&vector, "proof")
            .filter(|b| public_ok(&case, b))
            .map(|b| PublicProof::from_bytes(&b).unwrap())
            .unwrap_or_else(|| public_prove(&ks, &ctx, PUBLIC_INDEX, &op));
        let bytes = proof.to_bytes();
        assert!(public_ok(&case, &bytes));
        f.vector(
            &vector,
            section,
            public_input(&case, &bytes),
            merged(
                json!({
                    "e": h(proof.e.0), "length": bytes.len(), "s_m": h(proof.s_m.0),
                    "s_s": h(proof.s_s.0), "valid": true,
                }),
                public_transcript(&case, &proof),
            ),
        );
        if first.is_none() {
            first = Some((proof, case));
        }
    }
    let (proof, case) = first.unwrap();
    let bytes = proof.to_bytes();
    let other_ctx = public_context("lock", &[0x43; 32]);
    let variants = [
        (
            "another-amount",
            PublicCase {
                v: case.v + 1,
                ..case_copy(&case)
            },
            bytes.clone(),
        ),
        (
            "another-ctx",
            PublicCase {
                ctx: other_ctx,
                ..case_copy(&case)
            },
            bytes.clone(),
        ),
        ("byte-flipped", case_copy(&case), flip(&bytes, 40)),
        (
            "scalar-not-below-n",
            case_copy(&case),
            put(&bytes, 0, &NOT_BELOW_N),
        ),
    ];
    for (name, c, b) in variants {
        refused(
            f,
            &format!("public/refuse-{name}"),
            section,
            public_input(&c, &b),
            public_ok(&c, &b),
        );
    }
    proof
}

fn case_copy(c: &PublicCase) -> PublicCase {
    PublicCase {
        ks: c.ks,
        ctx: c.ctx,
        index: c.index,
        v: c.v,
        c: c.c,
    }
}

fn range_input(
    ks: &Keyset,
    ctx: &[u8; 32],
    index: u32,
    c: &Point,
    op: &Opening,
    proof: &[u8],
) -> Value {
    json!({
        "C": h(c.0), "P": h(op.owner), "Q": h(op.hold), "amount": dec(op.v),
        "ctx": h(ctx), "index": index, "keyset": h(ks.to_bytes()), "proof": h(proof),
        "s": sc(&op.s),
    })
}

fn range_ok(bytes: &[u8], ks: &Keyset, ctx: &[u8; 32], index: u32, c: &Point) -> bool {
    RangeProof::from_bytes(bytes)
        .and_then(|p| range_verify(ks, ctx, index, c, &p))
        .is_ok()
}

fn range_transcript(ks: &Keyset, ctx: &[u8; 32], index: u32, c: &Point, bytes: &[u8]) -> Value {
    let e = scalar_at(bytes, 1);
    let (s_m, s_s) = (scalar_at(bytes, 33), scalar_at(bytes, 65));
    let xv = dp(&ks.xv());
    let (mut bits, mut commits) = (vec![], vec![]);
    let mut weighted = ProjectivePoint::IDENTITY;
    for i in 0..RANGE_BITS {
        let at = 97 + 129 * i;
        let b = point_at(bytes, at);
        let (e0, s0, s1) = (
            scalar_at(bytes, at + 33),
            scalar_at(bytes, at + 65),
            scalar_at(bytes, at + 97),
        );
        let bp = dp(&b);
        commits.push(enc(&(g(&s0) - bp * e0)));
        commits.push(enc(&(g(&s1) - (bp - xv) * (e - e0))));
        weighted += bp * Scalar::from(1u64 << i);
        bits.push(b);
    }
    let y = dp(c) - weighted;
    let link = enc(&(g(&s_s) + dp(&ks.xm()) * s_m - y * e));
    let body = [
        &c.0[..],
        &point_bytes(&bits),
        &point_bytes(&commits),
        &link.0,
    ]
    .concat();
    let challenge = ths("licash/value/range", &prefix(ks, ctx, index), &body);
    assert_eq!(challenge, e);
    let last = RANGE_BITS - 1;
    json!({
        "A_47_0": h(commits[2 * last].0), "A_47_1": h(commits[2 * last + 1].0),
        "A_0_0": h(commits[0].0), "A_0_1": h(commits[1].0), "A_link": h(link.0),
        "B_0": h(bits[0].0), "B_47": h(bits[last].0), "challenge": sc(&challenge),
        "e": sc(&e), "s_m": sc(&s_m), "s_s": sc(&s_s),
    })
}

fn range_proofs(f: &mut File) -> RangeProof {
    let section = "The range proof";
    let keys = keys_a();
    let ks = keyset(&keys);
    let index = PUBLIC_INDEX;
    let mut one = None;
    for (name, v) in [
        ("amount-0", 0u64),
        ("amount-1", 1),
        ("amount-largest", largest()),
    ] {
        let op = opening(v);
        let c = op.commitment(&ks);
        let vector = format!("range/{name}");
        let proof = f
            .kept(&vector, "proof")
            .filter(|b| range_ok(b, &ks, &CTX, index, &c))
            .map(|b| RangeProof::from_bytes(&b).unwrap())
            .unwrap_or_else(|| range_prove(&ks, &CTX, index, &op).unwrap());
        let bytes = proof.to_bytes();
        assert_eq!(bytes.len(), 6289);
        assert!(range_ok(&bytes, &ks, &CTX, index, &c));
        f.vector(
            &vector,
            section,
            range_input(&ks, &CTX, index, &c, &op, &bytes),
            merged(
                json!({ "length": bytes.len(), "valid": true, "version": bytes[0] }),
                range_transcript(&ks, &CTX, index, &c, &bytes),
            ),
        );
        if v == 1 {
            one = Some((proof, op, c));
        }
    }
    let (proof, op, c) = one.unwrap();
    let bytes = proof.to_bytes();
    let op2 = opening(2);
    let c2 = op2.commitment(&ks);
    let cases: Vec<(&str, Vec<u8>, Keyset, [u8; 32], Point, Opening)> = vec![
        (
            "byte-flipped",
            flip(&bytes, 97 + 33 + 5),
            ks,
            CTX,
            c,
            op.clone(),
        ),
        ("another-commitment", bytes.clone(), ks, CTX, c2, op2),
        ("another-ctx", bytes.clone(), ks, OTHER_CTX, c, op.clone()),
        ("version-2", put(&bytes, 0, &[2]), ks, CTX, c, op.clone()),
        (
            "scalar-not-below-n",
            put(&bytes, 1, &NOT_BELOW_N),
            ks,
            CTX,
            c,
            op.clone(),
        ),
    ];
    for (name, b, ks, ctx, c, o) in cases {
        refused(
            f,
            &format!("range/refuse-{name}"),
            section,
            range_input(&ks, &ctx, index, &c, &o, &b),
            range_ok(&b, &ks, &ctx, index, &c),
        );
    }
    let big = opening(largest() + 1);
    f.vector(
        "range/refuse-prove-2-48",
        section,
        json!({
            "P": h(big.owner), "Q": h(big.hold), "amount": dec(big.v), "ctx": h(CTX),
            "index": index, "keyset": h(ks.to_bytes()), "s": sc(&big.s),
        }),
        valid(range_prove(&ks, &CTX, index, &big).is_ok()),
    );
    proof
}

struct ShowCase<'a> {
    keys: &'a IssuerKeys,
    seed: [u8; 32],
    ctx: [u8; 32],
    index: u32,
    owner: [u8; 32],
    hold: [u8; 32],
}

fn show_input(case: &ShowCase, shown: &[u8]) -> Value {
    json!({
        "P": h(case.owner), "Q": h(case.hold), "ctx": h(case.ctx), "hub_index": 0,
        "hub_seed": h(case.seed), "index": case.index, "shown": h(shown),
    })
}

fn show_ok(case: &ShowCase, bytes: &[u8]) -> bool {
    Shown::from_bytes(bytes)
        .and_then(|s| {
            s.verify(
                case.keys.value(),
                &case.ctx,
                case.index,
                &note_m(&case.owner, &case.hold),
            )
        })
        .is_ok()
}

fn show_transcript(case: &ShowCase, s: &Shown) -> Value {
    let ks = keyset(case.keys);
    let secrets = Secrets::of(&case.seed, 0);
    assert_eq!(enc(&g(&secrets.xv)), ks.xv());
    assert_eq!(enc(&(big_h() * secrets.x0)), ks.x0());
    let m = note_m(&case.owner, &case.hold);
    let p = &s.proof;
    let (e, s_v, s_rv, s_rp, s_rho) = (
        p.e.to_scalar().unwrap(),
        p.s_v.to_scalar().unwrap(),
        p.s_rv.to_scalar().unwrap(),
        p.s_rp.to_scalar().unwrap(),
        p.s_rho.to_scalar().unwrap(),
    );
    let (us, cvb, cv, d) = (dp(&s.u_star), dp(&s.c_v_big), dp(&s.c_v), dp(&s.d));
    let z = us * (secrets.x0 + secrets.xr + m * secrets.xm) + cv * secrets.xv - cvb;
    let (xv, hp) = (dp(&ks.xv()), big_h());
    let a = [
        xv * s_rv - hp * s_rp - z * e,
        us * s_v + g(&s_rv) - cv * e,
        xv * s_v + g(&s_rho) - d * e,
    ]
    .map(|p| enc(&p));
    let z = enc(&z);
    let body = [
        &ScalarBytes::from_scalar(&m).0[..],
        &z.0,
        &s.u_star.0,
        &s.c_v_big.0,
        &s.c_v.0,
        &s.d.0,
        &point_bytes(&a),
    ]
    .concat();
    let challenge = ths(
        "licash/value/show",
        &prefix(&ks, &case.ctx, case.index),
        &body,
    );
    assert_eq!(challenge, e);
    json!({
        "A1": h(a[0].0), "A2": h(a[1].0), "A3": h(a[2].0), "Z": h(z.0),
        "body": h(body), "challenge": sc(&challenge),
    })
}

fn showing(f: &mut File, plain: &Issued) -> Shown {
    let section = "Showing a credential";
    let keys = keys_a();
    let ks = keyset(&keys);
    let op = opening(21_000);
    let note = value::Note {
        opening: op.clone(),
        issued: *plain,
    };
    let case_at = |ctx: [u8; 32], index: u32| ShowCase {
        keys: &keys,
        seed: seed_a(),
        ctx,
        index,
        owner: op.owner,
        hold: op.hold,
    };
    let mut made = vec![];
    for (name, ctx, index) in [
        ("note-21000", CTX, 0u32),
        ("note-21000-again", OTHER_CTX, 1),
    ] {
        let case = case_at(ctx, index);
        let vector = format!("show/{name}");
        let shown = f
            .kept(&vector, "shown")
            .filter(|b| show_ok(&case, b))
            .map(|b| Shown::from_bytes(&b).unwrap())
            .unwrap_or_else(|| show(&ks, &ctx, index, &note).unwrap().0);
        let bytes = shown.to_bytes();
        assert_eq!(bytes.len(), 292);
        let d = shown
            .verify(keys.value(), &ctx, index, &note_m(&op.owner, &op.hold))
            .unwrap();
        assert_eq!(d, shown.d);
        f.vector(
            &vector,
            section,
            show_input(&case, &bytes),
            merged(
                json!({
                    "C_V": h(shown.c_v_big.0), "C_v": h(shown.c_v.0), "D": h(d.0),
                    "U_star": h(shown.u_star.0), "e": h(shown.proof.e.0),
                    "identity": h(op.identity()), "length": bytes.len(),
                    "m": sc(&note_m(&op.owner, &op.hold)),
                    "s_rho": h(shown.proof.s_rho.0), "s_rp": h(shown.proof.s_rp.0),
                    "s_rv": h(shown.proof.s_rv.0), "s_v": h(shown.proof.s_v.0), "valid": true,
                }),
                show_transcript(&case, &shown),
            ),
        );
        made.push(shown);
    }
    assert_ne!(made[0].u_star, made[1].u_star);

    let first = made[0].to_bytes();
    let keys_other = keys_b();
    let cases: Vec<(&str, Vec<u8>, ShowCase)> = vec![
        ("byte-flipped", flip(&first, 164), case_at(CTX, 0)),
        (
            "another-identity",
            first.clone(),
            ShowCase {
                owner: x_only_pub(&Scalar::from(4u64)),
                ..case_at(CTX, 0)
            },
        ),
        (
            "another-keyset",
            first.clone(),
            ShowCase {
                keys: &keys_other,
                seed: SEED_B,
                ..case_at(CTX, 0)
            },
        ),
        ("another-ctx", first.clone(), case_at(OTHER_CTX, 0)),
        (
            "u-star-is-the-identity",
            put(&first, 0, &[0; 33]),
            case_at(CTX, 0),
        ),
        (
            "scalar-not-below-n",
            put(&first, 132, &NOT_BELOW_N),
            case_at(CTX, 0),
        ),
    ];
    for (name, b, case) in cases {
        refused(
            f,
            &format!("show/refuse-{name}"),
            section,
            show_input(&case, &b),
            show_ok(&case, &b),
        );
    }

    let section = "What identifies a note as spent";
    f.vector(
        "spent/identity",
        section,
        json!({ "P": h(op.owner), "Q": h(op.hold) }),
        json!({ "identity": h(op.identity()), "m": sc(&note_m(&op.owner, &op.hold)) }),
    );
    made[0]
}

struct Branches {
    ks: Keyset,
    ds: Vec<Point>,
    pay: Vec<Opening>,
    refund: Vec<Opening>,
    rhos: Vec<Scalar>,
}

fn balance_fixture() -> Branches {
    let ks = keyset(&keys_a());
    let inputs = [(700u64, 11u64), (300, 12)];
    let ds = inputs
        .iter()
        .map(|(v, rho)| enc(&(dp(&ks.xv()) * Scalar::from(*v) + g(&Scalar::from(*rho)))))
        .collect();
    let rhos = inputs.iter().map(|(_, r)| Scalar::from(*r)).collect();
    let second = Opening {
        v: 390,
        owner: x_only_pub(&Scalar::from(4u64)),
        hold: x_only_pub(&Scalar::from(6u64)),
        s: Scalar::from(8u64),
    };
    Branches {
        ks,
        ds,
        pay: vec![opening(600), second],
        refund: vec![opening(990)],
        rhos,
    }
}

struct BalanceCase {
    ks: Keyset,
    ctx: [u8; 32],
    branch: u32,
    ds: Vec<Point>,
    cs: Vec<Point>,
    fee: u64,
}

impl BalanceCase {
    fn input(&self, proof: &[u8]) -> Value {
        let list = |ps: &[Point]| ps.iter().map(|p| json!(h(p.0))).collect::<Vec<_>>();
        json!({
            "C": list(&self.cs), "D": list(&self.ds), "branch": self.branch,
            "ctx": h(self.ctx), "fee": dec(self.fee), "keyset": h(self.ks.to_bytes()),
            "proof": h(proof),
        })
    }

    fn ok(&self, bytes: &[u8]) -> bool {
        BalanceProof::from_bytes(bytes)
            .and_then(|p| {
                balance_verify(
                    &self.ks,
                    &self.ctx,
                    self.branch,
                    &self.ds,
                    &self.cs,
                    self.fee,
                    &p,
                )
            })
            .is_ok()
    }

    fn transcript(&self, p: &BalanceProof) -> Value {
        let (e, s_a, s_b) = (
            p.e.to_scalar().unwrap(),
            p.s_a.to_scalar().unwrap(),
            p.s_b.to_scalar().unwrap(),
        );
        let mut y = -(dp(&self.ks.xv()) * Scalar::from(self.fee));
        for d in &self.ds {
            y += dp(d);
        }
        for c in &self.cs {
            y -= dp(c);
        }
        let a = enc(&(g(&s_a) + dp(&self.ks.xm()) * s_b - y * e));
        let body = [
            &(self.ds.len() as u64).to_le_bytes()[..],
            &point_bytes(&self.ds),
            &(self.cs.len() as u64).to_le_bytes(),
            &point_bytes(&self.cs),
            &self.fee.to_le_bytes(),
            &a.0,
        ]
        .concat();
        let challenge = ths(
            "licash/value/balance",
            &prefix(&self.ks, &self.ctx, self.branch),
            &body,
        );
        assert_eq!(challenge, e);
        json!({ "A": h(a.0), "body": h(body), "challenge": sc(&challenge) })
    }

    fn with(&self, f: impl FnOnce(&mut BalanceCase)) -> BalanceCase {
        let mut c = BalanceCase {
            ks: self.ks,
            ctx: self.ctx,
            branch: self.branch,
            ds: self.ds.clone(),
            cs: self.cs.clone(),
            fee: self.fee,
        };
        f(&mut c);
        c
    }
}

fn balancing(f: &mut File) -> BalanceProof {
    let section = "The balance proof";
    let fx = balance_fixture();
    let ks = fx.ks;
    let commitments = |ops: &[Opening]| ops.iter().map(|o| o.commitment(&ks)).collect::<Vec<_>>();
    let pay = BalanceCase {
        ks,
        ctx: CTX,
        branch: 0,
        ds: fx.ds.clone(),
        cs: commitments(&fx.pay),
        fee: 10,
    };
    let refund = BalanceCase {
        branch: 1,
        cs: commitments(&fx.refund),
        ..pay.with(|_| {})
    };
    let empty = BalanceCase {
        ds: vec![],
        cs: vec![],
        fee: 0,
        ..pay.with(|_| {})
    };
    let mut proofs = vec![];
    let cases = [
        ("payment-branch", &pay, &fx.pay[..], &fx.rhos[..]),
        ("empty-branch", &empty, &[][..], &[][..]),
        ("refund-branch", &refund, &fx.refund[..], &fx.rhos[..]),
    ];
    for (name, case, outs, rhos) in cases {
        let vector = format!("balance/{name}");
        let proof = f
            .kept(&vector, "proof")
            .filter(|b| case.ok(b))
            .map(|b| BalanceProof::from_bytes(&b).unwrap())
            .unwrap_or_else(|| {
                balance_prove(&ks, &CTX, case.branch, &case.ds, rhos, outs, case.fee).unwrap()
            });
        let bytes = proof.to_bytes();
        assert!(case.ok(&bytes));
        let section = if name == "refund-branch" {
            "What the witness of a spend runs"
        } else {
            section
        };
        f.vector(
            &vector,
            section,
            case.input(&bytes),
            merged(
                json!({
                    "e": h(proof.e.0), "length": bytes.len(), "s_a": h(proof.s_a.0),
                    "s_b": h(proof.s_b.0), "valid": true,
                }),
                case.transcript(&proof),
            ),
        );
        proofs.push(proof);
    }

    let bytes = proofs[0].to_bytes();
    let big_d = fx.ds[0];
    let big_c = pay.cs[0];
    let cases: Vec<(&str, BalanceCase, Vec<u8>)> = vec![
        ("fee-differs", pay.with(|c| c.fee = 11), bytes.clone()),
        (
            "another-branch-number",
            pay.with(|c| c.branch = 1),
            bytes.clone(),
        ),
        (
            "outputs-reordered",
            pay.with(|c| c.cs.reverse()),
            bytes.clone(),
        ),
        ("byte-flipped", pay.with(|_| {}), flip(&bytes, 40)),
        (
            "scalar-not-below-n",
            pay.with(|_| {}),
            put(&bytes, 0, &NOT_BELOW_N),
        ),
        (
            "65-inputs",
            pay.with(|c| c.ds = vec![big_d; MAX_INPUTS + 1]),
            bytes.clone(),
        ),
        (
            "65-outputs",
            pay.with(|c| c.cs = vec![big_c; MAX_OUTPUTS + 1]),
            bytes.clone(),
        ),
    ];
    for (name, case, b) in cases {
        let vector_section = if name == "fee-differs" {
            "What the witness of a spend runs"
        } else {
            section
        };
        refused(
            f,
            &format!("balance/refuse-{name}"),
            vector_section,
            case.input(&b),
            case.ok(&b),
        );
    }
    proofs.swap_remove(0)
}

#[allow(clippy::too_many_arguments)]
fn sizes_and_json(
    f: &mut File,
    plain: &Issued,
    sealed: &(Sealed, Issued),
    public: &PublicProof,
    range: &RangeProof,
    shown: &Shown,
    balance: &BalanceProof,
) {
    let section = "Sizes and limits";
    let (answer, opened) = sealed;
    let Issued::Plain { proof: is, .. } = plain else {
        panic!("plain")
    };
    let rows: Vec<(&str, usize, usize)> = vec![
        ("scalar", ScalarBytes::from_scalar(&Scalar::ONE).0.len(), 32),
        (
            "point",
            Point::from_projective(&ProjectivePoint::GENERATOR).0.len(),
            33,
        ),
        ("issuance_proof", is.to_bytes().len(), 96),
        ("seal_proof", answer.proof.to_bytes().len(), 128),
        ("public_proof", public.to_bytes().len(), 96),
        ("show_proof", shown.proof.to_bytes().len(), 160),
        ("balance_proof", balance.to_bytes().len(), 96),
        ("range_proof", range.to_bytes().len(), 6289),
        ("plain_issuance", plain.to_bytes().len(), 163),
        ("opened_seal", opened.to_bytes().len(), 227),
        ("sealed_answer", answer.to_bytes().len(), 194),
        ("shown_credential", shown.to_bytes().len(), 292),
    ];
    let mut lengths = serde_json::Map::new();
    for (name, got, stated) in rows {
        assert_eq!(got, stated, "{name}");
        lengths.insert(name.to_string(), json!(got));
    }
    assert_eq!(RANGE_PROOF_BYTES, 6289);
    assert_eq!(SHOWN_BYTES, 292);
    assert_eq!(ISSUED_PLAIN_BYTES, 163);
    assert_eq!(ISSUED_SEALED_BYTES, 227);
    assert_eq!(SEALED_BYTES, 194);
    f.vector("sizes/bytes", section, json!({}), Value::Object(lengths));

    assert!(branch_index(Branch::Pay, (1 << 31) - 1).is_ok());
    assert!(branch_index(Branch::Pay, 1 << 31).is_err());
    f.vector(
        "limits/values",
        section,
        json!({}),
        json!({
            "legacy_max_outputs": LEGACY_MAX_OUTPUTS, "max_inputs": MAX_INPUTS,
            "max_outputs": MAX_OUTPUTS, "output_position_below": 1u64 << 31,
            "range_bits": RANGE_BITS, "range_version": range.to_bytes()[0],
        }),
    );

    let section = "JSON forms";
    let json_of = |f: &mut File, name: &str, bytes: Vec<u8>, json: Value| {
        f.vector(
            &format!("json/{name}"),
            section,
            json!({ "bytes": h(bytes) }),
            json!({ "json": json }),
        );
    };
    let ks = keyset(&keys_a());
    assert_eq!(
        serde_json::to_value(range).unwrap(),
        json!(h(range.to_bytes()))
    );
    json_of(
        f,
        "keyset",
        ks.to_bytes(),
        serde_json::to_value(ks).unwrap(),
    );
    json_of(
        f,
        "plain-issuance",
        plain.to_bytes(),
        serde_json::to_value(plain).unwrap(),
    );
    json_of(
        f,
        "opened-seal",
        opened.to_bytes(),
        serde_json::to_value(opened).unwrap(),
    );
    json_of(
        f,
        "sealed-answer",
        answer.to_bytes(),
        serde_json::to_value(answer).unwrap(),
    );
    json_of(
        f,
        "shown-credential",
        shown.to_bytes(),
        serde_json::to_value(shown).unwrap(),
    );
    json_of(
        f,
        "public-proof",
        public.to_bytes(),
        serde_json::to_value(public).unwrap(),
    );
    json_of(
        f,
        "balance-proof",
        balance.to_bytes(),
        serde_json::to_value(balance).unwrap(),
    );
}
