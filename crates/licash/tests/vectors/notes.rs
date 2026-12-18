//! `02-notes.json`: chapter 02, `docs/spec/02-notes.md`.

use crate::harness::File;
use hex::encode as h;
use k256::{ProjectivePoint, Scalar};
use licash::{
    address::{index, Address, Ephemeral, OwnerKeys},
    claim::Branch,
    crypto::{generator_mul, scalar_from_hash, tagged_hash, x_only_pub, Point, ScalarBytes},
    ec::Pt,
    note::{derive_output, mask_amount, Derivation, IssuerKeys, Keyset, Message, Note},
    spend::Output,
    value::{self, Issued, Opening, H_BYTES},
    Error, Msat,
};
use serde_json::{json, Value};

const SEED_B: [u8; 32] = [0xa5; 32];
const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const EPHEMERAL_1: [u8; 32] = [0x31; 32];
const EPHEMERAL_2: [u8; 32] = [0x5a; 32];
const CTX: [u8; 32] = [0x77; 32];
const NOT_ON_CURVE_X: &str = "0000000000000000000000000000000000000000000000000000000000000005";

fn bytes32(hex: &str) -> [u8; 32] {
    hex::decode(hex).unwrap().try_into().unwrap()
}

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

fn point(p: &ProjectivePoint) -> Point {
    Point::from_projective(p)
}

fn scalar_hex(s: &Scalar) -> String {
    h(ScalarBytes::from_scalar(s).0)
}

fn owner(seed: [u8; 32]) -> OwnerKeys {
    OwnerKeys::from_seed(&seed).unwrap()
}

fn branch(name: &str) -> Branch {
    if name == "pay" {
        Branch::Pay
    } else {
        Branch::Refund
    }
}

fn ephemeral(a: [u8; 32]) -> Ephemeral {
    Ephemeral::from_scalar(ScalarBytes(a).to_scalar().unwrap()).unwrap()
}

fn hubs() -> [(&'static str, [u8; 32], u32); 3] {
    [
        ("seed-a-index-0", seed_a(), 0),
        ("seed-a-index-1", seed_a(), 1),
        ("seed-b-index-0", SEED_B, 0),
    ]
}

#[test]
fn notes() {
    let mut f = File::new("02-notes", "02-notes.md");
    hub_secrets(&mut f);
    keysets(&mut f);
    wallets(&mut f);
    let outputs = paying(&mut f);
    receiving(&mut f, &outputs);
    commitments(&mut f);
    notes_and_their_bytes(&mut f);
    f.check();
}

fn hub_secrets(f: &mut File) {
    let section = "How a hub derives its secrets";
    let h_point = Pt::from_point(&Point(H_BYTES)).unwrap().to_projective();
    for (name, seed, idx) in hubs() {
        let keys = IssuerKeys::from_seed(&seed, idx);
        let value = keys.keyset().value();
        let path = idx.to_be_bytes();
        let value_seed = tagged_hash("licash/issuer/value/v4", &[&seed, &path]);
        let admission =
            scalar_from_hash(&tagged_hash("licash/issuer/admission/v4", &[&seed, &path]));
        let secret = |label: &str| {
            let counter = [0u8];
            scalar_from_hash(&tagged_hash(
                "licash/value/key",
                &[&value_seed, label.as_bytes(), &counter],
            ))
        };
        let (x0, xr, xv, xm) = (secret("x0"), secret("xr"), secret("xv"), secret("xm"));
        assert_eq!(value.x0(), point(&(h_point * x0)));
        assert_eq!(value.xr(), point(&generator_mul(&xr)));
        assert_eq!(value.xv(), point(&generator_mul(&xv)));
        assert_eq!(value.xm(), point(&generator_mul(&xm)));
        assert_eq!(keys.keyset().issuer(), &x_only_pub(&admission));
        assert_eq!(value::IssuerKey::from_seed(&value_seed).keyset(), value);
        f.vector(
            &format!("hub/{name}"),
            section,
            json!({ "index": idx, "seed": h(seed) }),
            json!({
                "X0": h(value.x0().0), "Xm": h(value.xm().0), "Xr": h(value.xr().0), "Xv": h(value.xv().0),
                "admission_secret": scalar_hex(&admission),
                "issuer": h(keys.keyset().issuer()),
                "path": h(path),
                "value_seed": h(value_seed),
                "x0": scalar_hex(&x0), "xm": scalar_hex(&xm), "xr": scalar_hex(&xr), "xv": scalar_hex(&xv),
            }),
        );
    }

    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let value_seed = tagged_hash("licash/issuer/value/v4", &[&seed_a(), &0u32.to_be_bytes()]);
    let u_key = tagged_hash("licash/value/u-key", &[&value_seed]);
    let c = point(&generator_mul(&Scalar::from(5u64)));
    for issuance_index in [0u32, 1] {
        let id = keys.keyset().value().id();
        let le = issuance_index.to_le_bytes();
        let u = scalar_from_hash(&tagged_hash(
            "licash/value/u",
            &[&u_key, &id, &CTX, &le, &c.0],
        ));
        let issued = keys.value().issue(&CTX, issuance_index, &c).unwrap();
        let big_u = point(&generator_mul(&u));
        assert_eq!(issued.u(), &big_u);
        f.vector(
            &format!("hub/nonce-at-index-{issuance_index}"),
            section,
            json!({
                "C": h(c.0), "ctx": h(CTX), "hub_index": 0, "hub_seed": h(seed_a()),
                "index": issuance_index,
            }),
            json!({ "U": h(big_u.0), "u": scalar_hex(&u), "u_key": h(u_key) }),
        );
    }
}

fn keysets(f: &mut File) {
    for (name, seed, idx) in hubs() {
        let keys = IssuerKeys::from_seed(&seed, idx);
        let value = keys.keyset().value();
        let rebuilt = value::Keyset::new(&value.x0(), &value.xr(), &value.xv(), &value.xm());
        assert!(rebuilt.unwrap() == *value);
        if idx == 0 {
            f.vector(
                &format!("value-keyset/{name}"),
                "The value keyset",
                json!({
                    "X0": h(value.x0().0), "Xm": h(value.xm().0), "Xr": h(value.xr().0), "Xv": h(value.xv().0),
                }),
                json!({ "id": h(value.id()), "keyset": h(value.to_bytes()), "valid": true }),
            );
        }
        let issuer = *keys.keyset().issuer();
        let note_keyset = Keyset::new(*value, issuer).unwrap();
        assert_eq!(&note_keyset, keys.keyset());
        f.vector(
            &format!("note-keyset/{name}"),
            "The note keyset",
            json!({ "issuer": h(issuer), "value_keyset": h(value.to_bytes()) }),
            json!({ "id": h(note_keyset.id()), "keyset": h(note_keyset.to_bytes()), "valid": true }),
        );
    }

    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let value_bytes = keys.keyset().value().to_bytes();
    let with = |bytes: &[u8], at: usize, replacement: &[u8]| {
        let mut b = bytes.to_vec();
        b[at..at + replacement.len()].copy_from_slice(replacement);
        b
    };
    let not_on_curve = [&[2u8][..], &hex::decode(NOT_ON_CURVE_X).unwrap()].concat();
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("identity-x0", with(&value_bytes, 0, &[0; 33])),
        ("identity-xm", with(&value_bytes, 99, &[0; 33])),
        ("point-not-on-curve", with(&value_bytes, 33, &not_on_curve)),
        ("one-byte-short", value_bytes[..131].to_vec()),
        ("one-byte-long", [&value_bytes[..], &[0]].concat()),
    ];
    for (name, bytes) in refused {
        let ok = value::Keyset::from_bytes(&bytes).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("value-keyset/refuse-{name}"),
            "The value keyset",
            json!({ "keyset": h(bytes) }),
            valid(ok),
        );
    }

    let issuer = *keys.keyset().issuer();
    for (name, issuer) in [
        ("valid", issuer),
        ("not-on-curve", bytes32(NOT_ON_CURVE_X)),
        ("above-the-field-prime", [0xff; 32]),
    ] {
        let ok = Keyset::new(*keys.keyset().value(), issuer).is_ok();
        f.vector(
            &format!("issuer-key/{name}"),
            "The issuer key",
            json!({ "issuer": h(issuer), "value_keyset": h(value_bytes.clone()) }),
            valid(ok),
        );
    }

    let note_bytes = keys.keyset().to_bytes();
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("tag-version", with(&note_bytes, 9, &[0x08])),
        ("one-byte-short", note_bytes[..205].to_vec()),
        (
            "id-is-not-the-computed-one",
            with(&note_bytes, 10, &[note_bytes[10] ^ 1]),
        ),
        ("invalid-value-keyset", with(&note_bytes, 74, &[0; 33])),
    ];
    for (name, bytes) in refused {
        let ok = Keyset::from_bytes(&bytes).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("note-keyset/refuse-{name}"),
            "The note keyset",
            json!({ "keyset": h(bytes) }),
            valid(ok),
        );
    }
}

fn wallets(f: &mut File) {
    let section = "Owner keys and the address";
    for (name, seed) in [("alice", ALICE), ("bob", BOB), ("seed-a", seed_a())] {
        let keys = owner(seed);
        let address = keys.address();
        let b_v = scalar_from_hash(&tagged_hash("licash/root/scan/v2", &[&seed]));
        assert_eq!(point(&generator_mul(&b_v)), address.scan());
        f.vector(
            &format!("wallet/{name}"),
            section,
            json!({ "seed": h(seed) }),
            json!({
                "B_h": h(address.hold().0), "B_s": h(address.spend().0), "B_v": h(address.scan().0),
                "address": h(address.to_bytes()),
                "b_h": h(keys.hold_root().to_bytes()),
                "b_s": scalar_hex(keys.spend_secret()),
                "b_v": scalar_hex(&b_v),
            }),
        );
    }
    let address = owner(ALICE).address().to_bytes();
    let parsed = Address::from_bytes(&address).unwrap();
    f.vector(
        "address/alice",
        section,
        json!({ "address": h(address) }),
        json!({
            "B_h": h(parsed.hold().0), "B_s": h(parsed.spend().0), "B_v": h(parsed.scan().0),
            "valid": true,
        }),
    );
    let not_on_curve = [&[2u8][..], &hex::decode(NOT_ON_CURVE_X).unwrap()].concat();
    let with = |at: usize, replacement: &[u8]| {
        let mut b = address.to_vec();
        b[at..at + replacement.len()].copy_from_slice(replacement);
        b
    };
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("one-byte-short", address[..98].to_vec()),
        ("one-byte-long", [&address[..], &[0]].concat()),
        ("identity-scan-key", with(33, &[0; 33])),
        ("uncompressed-hold-root", with(66, &[4])),
        ("spend-root-not-on-curve", with(0, &not_on_curve)),
    ];
    for (name, bytes) in refused {
        let ok = Address::from_bytes(&bytes).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("address/refuse-{name}"),
            section,
            json!({ "address": h(bytes) }),
            valid(ok),
        );
    }
}

#[derive(Clone)]
struct Payment {
    name: &'static str,
    to: [u8; 32],
    branch: &'static str,
    position: usize,
}

struct Paid {
    a_pub: Point,
    c: Point,
    masked: u64,
}

fn paying(f: &mut File) -> Vec<(Payment, Paid)> {
    let section = "Paying an address";
    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let keyset = keys.keyset();
    for (name, branch, position) in [
        ("pay-0", Branch::Pay, 0),
        ("pay-5", Branch::Pay, 5),
        ("refund-0", Branch::Refund, 0),
    ] {
        f.vector(
            &format!("index/{name}"),
            section,
            json!({ "branch": if branch == Branch::Pay { "pay" } else { "refund" }, "position": position }),
            json!({ "index": index(branch, position).unwrap() }),
        );
    }
    let position = 1usize << 31;
    f.vector(
        "index/position-2-31",
        section,
        json!({ "branch": "pay", "position": position }),
        valid(index(Branch::Pay, position).is_ok()),
    );

    let cases = [
        ("bob-pay-0", BOB, EPHEMERAL_1, "pay", 0, 21_000),
        ("bob-pay-1-zero-amount", BOB, EPHEMERAL_1, "pay", 1, 0),
        (
            "bob-pay-2-largest-amount",
            BOB,
            EPHEMERAL_1,
            "pay",
            2,
            largest(),
        ),
        ("bob-refund-0", BOB, EPHEMERAL_1, "refund", 0, 1_000),
        ("alice-pay-0", ALICE, EPHEMERAL_2, "pay", 0, 1),
    ];
    let mut made = vec![];
    for (name, to, a, branch_name, position, amount) in cases {
        let (b, e) = (branch(branch_name), ephemeral(a));
        let to_address = owner(to).address();
        let d = e
            .derive(&to_address, Msat::from_msat(amount), b, position)
            .unwrap();
        let (shared, j) = (e.shared(&to_address).unwrap(), index(b, position).unwrap());
        let derived = derive_output(&to_address.spend(), &shared, j).unwrap();
        let output = Output::from_derivation(keyset, &d).unwrap();
        assert_eq!(derived.owner_point.x_only(), *d.message().owner());
        assert_eq!(mask_amount(&shared, j, d.masked_amount()), amount);
        f.vector(
            &format!("pay/{name}"),
            section,
            json!({
                "a": h(a), "address": h(to_address.to_bytes()), "amount": dec(amount),
                "branch": branch_name, "keyset": h(keyset.to_bytes()), "position": position,
            }),
            json!({
                "A": h(e.public().0), "C": h(d.commitment(keyset).0),
                "P": h(d.message().owner()), "Q": h(d.message().hold()),
                "index": j,
                "m": scalar_hex(&d.opening().m()),
                "masked_amount": dec(d.masked_amount()),
                "output": h(output.to_bytes()),
                "s": h(d.blinding().0),
                "seed": h(derived.seed),
                "shared": h(shared),
                "tweak": h(derived.tweak.0),
            }),
        );
        let payment = Payment {
            name,
            to,
            branch: branch_name,
            position,
        };
        let paid = Paid {
            a_pub: e.public(),
            c: d.commitment(keyset),
            masked: d.masked_amount(),
        };
        made.push((payment, paid));
    }

    let address = owner(BOB).address();
    let too_large =
        ephemeral(EPHEMERAL_1).derive(&address, Msat::from_msat(largest() + 1), Branch::Pay, 0);
    f.vector(
        "pay/amount-2-48",
        section,
        json!({
            "a": h(EPHEMERAL_1), "address": h(address.to_bytes()), "amount": dec(largest() + 1),
            "branch": "pay", "keyset": h(keyset.to_bytes()), "position": 0,
        }),
        valid(too_large.is_ok()),
    );
    f.vector(
        "pay/ephemeral-zero",
        section,
        json!({ "a": h([0u8; 32]) }),
        valid(Ephemeral::from_scalar(Scalar::ZERO).is_ok()),
    );
    made
}

fn receive(
    wallet: [u8; 32],
    keyset: &Keyset,
    p: &Payment,
    a_pub: &Point,
    masked: u64,
    c: &Point,
) -> Value {
    let keys = owner(wallet);
    let scan = keys.scan_key();
    let b = branch(p.branch);
    let run = || -> Result<Value, Error> {
        let shared = scan.shared(a_pub)?;
        let j = index(b, p.position)?;
        let amount = mask_amount(&shared, j, masked);
        let d: Derivation = scan.derive(a_pub, Msat::from_msat(amount), b, p.position)?;
        if d.commitment(keyset) != *c {
            return Err(Error::Protocol("not the payee's".into()));
        }
        let spend = keys.address().spend();
        let owner_secret = d.ownership().owner_secret(keys.spend_secret())?;
        let hold_secret = d.hold_key(keys.hold_root())?;
        assert_eq!(x_only_pub(&owner_secret), *d.message().owner());
        assert_eq!(x_only_pub(&hold_secret.to_scalar()?), *d.message().hold());
        d.ownership().verify(&spend, d.message())?;
        Ok(json!({
            "P": h(d.message().owner()), "Q": h(d.message().hold()),
            "amount": dec(amount),
            "hold_secret": h(hold_secret.0),
            "owner_secret": scalar_hex(&owner_secret),
            "s": h(d.blinding().0),
            "seed": h(derive_output(&spend, &shared, j)?.seed),
            "shared": h(shared),
            "valid": true,
        }))
    };
    run().unwrap_or_else(|_| valid(false))
}

fn receiving(f: &mut File, made: &[(Payment, Paid)]) {
    let section = "Receiving";
    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let keyset = keys.keyset();
    let attempt = |f: &mut File,
                   name: &str,
                   wallet: [u8; 32],
                   p: &Payment,
                   a_pub: &Point,
                   masked: u64,
                   c: &Point,
                   expected: bool| {
        let output = receive(wallet, keyset, p, a_pub, masked, c);
        assert_eq!(output["valid"], expected, "{name}");
        f.vector(
            &format!("receive/{name}"),
            section,
            json!({
                "A": h(a_pub.0), "C": h(c.0), "branch": p.branch, "keyset": h(keyset.to_bytes()),
                "masked_amount": dec(masked), "position": p.position, "wallet_seed": h(wallet),
            }),
            output,
        );
    };
    for (p, paid) in made.iter() {
        attempt(f, p.name, p.to, p, &paid.a_pub, paid.masked, &paid.c, true);
    }
    let (p, paid) = &made[0];
    attempt(
        f,
        "refused-wrong-mask",
        p.to,
        p,
        &paid.a_pub,
        paid.masked ^ 1,
        &paid.c,
        false,
    );
    let elsewhere = Payment {
        position: 1,
        ..p.clone()
    };
    attempt(
        f,
        "refused-wrong-index",
        p.to,
        &elsewhere,
        &paid.a_pub,
        paid.masked,
        &paid.c,
        false,
    );
    let refund = Payment {
        branch: "refund",
        ..p.clone()
    };
    attempt(
        f,
        "refused-wrong-branch",
        p.to,
        &refund,
        &paid.a_pub,
        paid.masked,
        &paid.c,
        false,
    );
    let other_payer = ephemeral(EPHEMERAL_2).public();
    attempt(
        f,
        "refused-another-payers-key",
        p.to,
        p,
        &other_payer,
        paid.masked,
        &paid.c,
        false,
    );
    attempt(
        f,
        "refused-another-wallet",
        ALICE,
        p,
        &paid.a_pub,
        paid.masked,
        &paid.c,
        false,
    );

    let d = ephemeral(EPHEMERAL_1)
        .derive(
            &owner(BOB).address(),
            Msat::from_msat(21_000),
            Branch::Pay,
            0,
        )
        .unwrap();
    let shared = ephemeral(EPHEMERAL_1)
        .shared(&owner(BOB).address())
        .unwrap();
    let spend = owner(BOB).address().spend();
    let seed = derive_output(&spend, &shared, 0).unwrap().seed;
    let alices = owner(ALICE).address().spend();
    for (name, root) in [("spend-root", spend), ("another-root", alices)] {
        let message = Message::new(*d.message().owner(), *d.message().hold()).unwrap();
        let ok = licash::note::Ownership::from_seed(seed)
            .verify(&root, &message)
            .is_ok();
        f.vector(
            &format!("owner-bound/{name}"),
            section,
            json!({ "B_s": h(root.0), "P": h(d.message().owner()), "Q": h(d.message().hold()), "seed": h(seed) }),
            valid(ok),
        );
    }
}

fn commitments(f: &mut File) {
    let section = "The commitment";
    let (p, q) = (
        x_only_pub(&Scalar::from(3u64)),
        x_only_pub(&Scalar::from(5u64)),
    );
    let s = Scalar::from(7u64);
    let hubs = [
        IssuerKeys::from_seed(&seed_a(), 0),
        IssuerKeys::from_seed(&SEED_B, 0),
    ];
    let cases = [
        ("amount-0", 0, 0u64),
        ("amount-1", 0, 1),
        ("amount-21000", 0, 21_000),
        ("amount-largest", 0, largest()),
        ("another-keyset", 1, 21_000),
    ];
    for (name, hub, amount) in cases {
        let keys = &hubs[hub];
        let opening = Opening {
            v: amount,
            owner: p,
            hold: q,
            s,
        };
        f.vector(
            &format!("commitment/{name}"),
            section,
            json!({
                "P": h(p), "Q": h(q), "amount": dec(amount),
                "keyset": h(keys.keyset().value().to_bytes()), "s": scalar_hex(&s),
            }),
            json!({
                "C": h(opening.commitment(keys.keyset().value()).0),
                "m": scalar_hex(&opening.m()),
            }),
        );
    }
    let keys = &hubs[0];
    let opening = Opening {
        v: largest() + 1,
        owner: p,
        hold: q,
        s,
    };
    let issued = keys
        .value()
        .issue(&CTX, 0, &opening.commitment(keys.keyset().value()))
        .unwrap();
    let ok = Note::new(keys.keyset(), &opening, CTX, 0, issued).is_ok();
    f.vector(
        "commitment/amount-2-48",
        section,
        json!({
            "P": h(p), "Q": h(q), "amount": dec(largest() + 1),
            "keyset": h(keys.keyset().value().to_bytes()), "s": scalar_hex(&s),
        }),
        valid(ok),
    );
}

fn issued_note(
    f: &File,
    name: &str,
    keys: &IssuerKeys,
    d: &Derivation,
    index: u32,
    seal: Option<Scalar>,
) -> Note {
    let keyset = keys.keyset();
    let kept = f
        .kept(name, "note")
        .and_then(|b| Note::from_bytes(keyset, &b).ok());
    let same = |n: &Note| {
        n.message() == d.message()
            && n.amount() == d.amount()
            && n.blinding() == &d.blinding()
            && n.ctx() == &CTX
            && n.index() == index
            && matches!(n.issued(), Issued::Sealed { .. }) == seal.is_some()
    };
    kept.filter(same).unwrap_or_else(|| {
        let c = d.commitment(keyset);
        let issued = match seal {
            None => keys.value().issue(&CTX, index, &c).unwrap(),
            Some(t) => keys.value().seal(&CTX, index, &c, &t).unwrap().open(&t),
        };
        Note::new(keyset, d.opening(), CTX, index, issued).unwrap()
    })
}

fn notes_and_their_bytes(f: &mut File) {
    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let other_keys = IssuerKeys::from_seed(&SEED_B, 0);
    let keyset = keys.keyset();
    let bob = owner(BOB).address();
    let e = ephemeral(EPHEMERAL_1);
    let cases = [
        ("plain", 21_000, 3, None),
        ("plain-largest-amount", largest(), 0, None),
        ("sealed", 4_000, 4, Some(Scalar::from(9u64))),
    ];
    let mut plain_bytes = vec![];
    for (name, amount, position, seal) in cases {
        let d = e
            .derive(&bob, Msat::from_msat(amount), Branch::Pay, position)
            .unwrap();
        let note_name = format!("note/{name}");
        let note = issued_note(f, &note_name, &keys, &d, position as u32, seal);
        let (bytes, compact) = (note.to_bytes(), note.to_compact_bytes());
        let kind = note.issued().to_bytes()[0];
        f.vector(
            &note_name,
            "The note",
            json!({ "keyset": h(keyset.to_bytes()), "note": h(&bytes) }),
            json!({
                "P": h(note.message().owner()), "Q": h(note.message().hold()),
                "compact": h(&compact),
                "ctx": h(note.ctx()),
                "identity": h(note.message().to_bytes()),
                "index": note.index(),
                "kind": kind,
                "length": bytes.len(),
                "s": h(note.blinding().0),
                "v": dec(note.amount().msat()),
                "valid": true,
            }),
        );
        if name != "plain-largest-amount" {
            let rebuilt = Note::from_compact_bytes(
                keyset,
                note.message(),
                note.amount(),
                note.blinding(),
                &compact,
            )
            .unwrap();
            assert_eq!(rebuilt.to_bytes(), bytes);
            f.vector(
                &format!("compact/{name}"),
                "The compact note",
                json!({
                    "compact": h(&compact), "identity": h(note.message().to_bytes()),
                    "keyset": h(keyset.to_bytes()), "s": h(note.blinding().0),
                    "v": dec(note.amount().msat()),
                }),
                json!({ "note": h(&bytes), "valid": true }),
            );
        }
        if name == "plain" {
            plain_bytes = bytes;
            let compact_refused = |f: &mut File, label: &str, amount: u64, compact: &[u8]| {
                let ok = Note::from_compact_bytes(
                    keyset,
                    note.message(),
                    Msat::from_msat(amount),
                    note.blinding(),
                    compact,
                )
                .is_ok();
                assert!(!ok, "{label}");
                f.vector(
                    &format!("compact/refuse-{label}"),
                    "The compact note",
                    json!({
                        "compact": h(compact), "identity": h(note.message().to_bytes()),
                        "keyset": h(keyset.to_bytes()), "s": h(note.blinding().0), "v": dec(amount),
                    }),
                    valid(ok),
                );
            };
            compact_refused(f, "shorter-than-36-bytes", amount, &compact[..35]);
            compact_refused(f, "another-amount", amount + 1, &compact);
            let mut flipped = compact.clone();
            flipped[60] ^= 1;
            compact_refused(f, "issuance-byte-flipped", amount, &flipped);
        }
    }

    let with = |at: usize, replacement: &[u8]| {
        let mut b = plain_bytes.clone();
        b[at..at + replacement.len()].copy_from_slice(replacement);
        b
    };
    let flip = |at: usize| with(at, &[plain_bytes[at] ^ 1]);
    let last = plain_bytes.len() - 1;
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("tag-version", flip(9)),
        ("owner-key", flip(10)),
        ("amount", flip(81)),
        ("amount-2-48", with(74, &(1u64 << 48).to_be_bytes())),
        ("blinding", flip(113)),
        ("context", flip(145)),
        ("index", flip(149)),
        ("issuance-kind-unknown", with(150, &[7])),
        ("issuance-kind-sealed-at-plain-length", with(150, &[1])),
        ("issuance-proof", flip(200)),
        ("one-byte-short", plain_bytes[..last].to_vec()),
        ("trailing-byte", [&plain_bytes[..], &[0]].concat()),
    ];
    for (name, bytes) in refused {
        let ok = Note::from_bytes(keyset, &bytes).is_ok();
        assert!(!ok, "{name}");
        f.vector(
            &format!("note/refuse-{name}"),
            "The note",
            json!({ "keyset": h(keyset.to_bytes()), "note": h(bytes) }),
            valid(ok),
        );
    }
    let ok = Note::from_bytes(other_keys.keyset(), &plain_bytes).is_ok();
    f.vector(
        "note/refuse-under-another-keyset",
        "The note",
        json!({ "keyset": h(other_keys.keyset().to_bytes()), "note": h(&plain_bytes) }),
        valid(ok),
    );

    let identity = Message::new(
        x_only_pub(&Scalar::from(3u64)),
        x_only_pub(&Scalar::from(5u64)),
    )
    .unwrap();
    let bytes = identity.to_bytes();
    let not_on_curve = [&hex::decode(NOT_ON_CURVE_X).unwrap()[..], &bytes[32..]].concat();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("p-then-q", bytes.to_vec()),
        ("one-byte-short", bytes[..63].to_vec()),
        ("one-byte-long", [&bytes[..], &[0]].concat()),
        ("owner-not-on-curve", not_on_curve),
    ];
    for (name, input) in cases {
        let output = match Message::from_bytes(&input) {
            Ok(m) => json!({ "P": h(m.owner()), "Q": h(m.hold()), "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("identity/{name}"),
            "The note identity",
            json!({ "identity": h(input) }),
            output,
        );
    }
}
