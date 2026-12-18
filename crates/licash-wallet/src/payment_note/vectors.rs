//! The vectors of the payment note of `docs/spec/15-delivery.md`: built
//! from `seal`, `open`, `key` and `proof`, compared with
//! `docs/spec/vectors/15-delivery-note.json`.

use super::*;
use crate::code::HubId;
use licash::{
    address::{Ephemeral, OwnerKeys},
    crypto::ScalarBytes,
    spend::ChainProfile,
};
use serde_json::{json, Value};

#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../../../licash/tests/vectors/harness.rs"]
mod harness;
use harness::File;

const SECRET: &str = "The receipt secret";
const PLAINTEXT: &str = "The plaintext";
const PROOF: &str = "The proof of the payer's code";
const SEALING: &str = "Sealing";
const CHECKS: &str = "What a payee checks and shows";

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
const MAINNET: ChainProfile = ChainProfile::Core30Mainnet;
const SHARED: [u8; 32] = [9; 32];
const ID: [u8; 32] = [5; 32];
const ALICE: u8 = 1;
const BOB: u8 = 2;
const CAROL: u8 = 3;

fn h(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(bytes)
}

fn owner(seed: u8) -> OwnerKeys {
    OwnerKeys::from_seed(&[seed; 32]).unwrap()
}

fn id(bytes: [u8; 32]) -> ProposalId {
    ProposalId::from_bytes(bytes)
}

fn code(seed: u8, network: ChainProfile) -> LicashCode {
    LicashCode {
        network,
        address: owner(seed).address(),
        mailbox: Some([7; 32]),
        hubs: Vec::new(),
        locations: Vec::new(),
    }
}

fn bare_code(seed: u8) -> LicashCode {
    LicashCode {
        mailbox: None,
        ..code(seed, REGTEST)
    }
}

fn hub_code(seed: u8) -> LicashCode {
    let hubs = vec![HubId([0x11; 16]), HubId([0x22; 16])];
    LicashCode {
        locations: vec![(hubs[0], "https://hub.example.com".into())],
        hubs,
        ..code(seed, REGTEST)
    }
}

fn many_hubs(seed: u8, count: u8) -> LicashCode {
    LicashCode {
        hubs: (0..count).map(|i| HubId([0x30 + i; 16])).collect(),
        ..code(seed, REGTEST)
    }
}

fn say(text: Option<&str>, from: Option<&LicashCode>) -> PaymentNote {
    PaymentNote {
        text: text.map(str::to_string),
        from: from.cloned(),
    }
}

fn text_json(text: Option<&str>) -> Value {
    text.map_or(Value::Null, |t| json!(t))
}

fn cipher(shared: &[u8; 32], id: &ProposalId) -> ChaCha20Poly1305 {
    ChaCha20Poly1305::new(&Key::from(key(shared, id)))
}

fn plain_of(shared: &[u8; 32], id: &ProposalId, sealed: &[u8]) -> Vec<u8> {
    let payload = Payload {
        msg: sealed,
        aad: id.as_bytes(),
    };
    cipher(shared, id)
        .decrypt(&Nonce::default(), payload)
        .unwrap()
}

fn sealed_plain(shared: &[u8; 32], id: &ProposalId, plain: &[u8]) -> Vec<u8> {
    let payload = Payload {
        msg: plain,
        aad: id.as_bytes(),
    };
    cipher(shared, id)
        .encrypt(&Nonce::default(), payload)
        .unwrap()
}

fn made(payer: u8, payee: u8, note: &PaymentNote) -> Vec<u8> {
    let to = owner(payee).address();
    seal(&SHARED, &id(ID), &to, note, owner(payer).scan_key()).unwrap()
}

/// The plaintext of the note `payer` seals to `payee`, whose sealing the
/// reference makes, with the rules of the layout checked on it.
fn plain_made(payer: u8, payee: u8, note: &PaymentNote) -> (Vec<u8>, Vec<u8>) {
    let sealed = made(payer, payee, note);
    assert_eq!(sealed.len(), NOTE_SEALED);
    let plain = plain_of(&SHARED, &id(ID), &sealed);
    assert_eq!(sealed_plain(&SHARED, &id(ID), &plain), sealed);
    assert_eq!(plain.len(), 512);
    assert_eq!(plain[0], 1);
    let text = note
        .text
        .as_deref()
        .map(|t| note_text(t).unwrap())
        .unwrap_or_default();
    assert_eq!(usize::from(plain[1]), text.len());
    assert_eq!(&plain[TEXT_AT..TEXT_AT + text.len()], text.as_bytes());
    assert!(plain[TEXT_AT + text.len()..CODE_LEN_AT]
        .iter()
        .all(|b| *b == 0));
    let code = note.from.as_ref().map(LicashCode::to_bytes);
    let len = code.as_ref().map_or(0, Vec::len);
    assert_eq!(&plain[CODE_LEN_AT..CODE_AT], &(len as u16).to_be_bytes());
    assert_eq!(
        &plain[CODE_AT..CODE_AT + len],
        code.as_deref().unwrap_or(&[])
    );
    assert!(plain[CODE_AT + len..TAG_AT].iter().all(|b| *b == 0));
    if code.is_none() {
        assert!(plain[TAG_AT..].iter().all(|b| *b == 0));
    }
    (sealed, plain)
}

fn reproved(plain: &mut [u8], payer: u8, payee: u8) {
    let (payer, to) = (owner(payer), owner(payee).address());
    let dh = payer.scan_key().shared(&to.scan()).unwrap();
    let tag = proof(&dh, &payer.address(), &to, &id(ID), plain);
    plain[TAG_AT..].copy_from_slice(&tag);
}

fn set_text(plain: &mut [u8], text: &[u8], len: u8) {
    plain[TEXT_AT..CODE_LEN_AT].fill(0);
    plain[TEXT_AT..TEXT_AT + text.len()].copy_from_slice(text);
    plain[1] = len;
}

fn set_code_len(plain: &mut [u8], len: u16) {
    plain[CODE_LEN_AT..CODE_AT].copy_from_slice(&len.to_be_bytes());
}

#[derive(Clone, Copy)]
struct Reader {
    shared: [u8; 32],
    id: [u8; 32],
    payee: u8,
    network: ChainProfile,
}

const READER: Reader = Reader {
    shared: SHARED,
    id: ID,
    payee: BOB,
    network: REGTEST,
};

fn opened(f: &mut File, name: &str, r: Reader, sealed: &[u8], valid: bool) {
    let payee = owner(r.payee);
    let said = open(
        sealed,
        &r.shared,
        &id(r.id),
        &payee.address(),
        payee.scan_key(),
        r.network,
    );
    assert_eq!(said.is_some(), valid, "{name}");
    let output = match said {
        Some(note) => json!({
            "valid": true,
            "text": note.text,
            "code": note.from.as_ref().map(|c| h(c.to_bytes())),
        }),
        None => json!({"valid": false}),
    };
    f.vector(
        name,
        CHECKS,
        json!({
            "payee_wallet_seed": h([r.payee; 32]),
            "network": r.network.name(),
            "shared": h(r.shared),
            "id": h(r.id),
            "sealed": h(sealed),
        }),
        output,
    );
}

fn keys(f: &mut File) {
    let ephemeral = Ephemeral::from_scalar(ScalarBytes([0x31; 32]).to_scalar().unwrap()).unwrap();
    let receipt = ephemeral.shared(&owner(BOB).address()).unwrap();
    for (name, shared, ident) in [
        ("key/shared-9-id-5", SHARED, ID),
        ("key/other-id", SHARED, [6; 32]),
        ("key/other-shared", [8; 32], ID),
        ("key/receipt-of-a-payment", receipt, [0x51; 32]),
    ] {
        let derived = tagged_hash("licash/note/key", &[&shared, &ident]);
        assert_eq!(key(&shared, &id(ident)), derived);
        let input = json!({"shared": h(shared), "id": h(ident)});
        f.vector(name, SECRET, input, json!({"key": h(derived)}));
    }
}

fn plaintexts(f: &mut File) {
    let long = format!("{} {}", "a".repeat(100), "b".repeat(99));
    let accents = "\u{e9}".repeat(100);
    let (alice, hubs, bare) = (code(ALICE, REGTEST), hub_code(ALICE), bare_code(ALICE));
    for code in [&alice, &hubs, &bare] {
        assert_eq!(LicashCode::from_bytes(&code.to_bytes()).unwrap(), *code);
    }
    let seven = many_hubs(ALICE, 7);
    assert_eq!(seven.to_bytes().len(), 260);
    let cases: [(&str, Option<&str>, Option<&LicashCode>); 10] = [
        ("text-and-code", Some("thanks"), Some(&alice)),
        ("text-only", Some("thanks"), None),
        ("code-only", None, Some(&alice)),
        ("code-without-mailbox", Some("thanks"), Some(&bare)),
        ("code-with-hubs", Some("pizza"), Some(&hubs)),
        ("code-260-bytes", Some("pizza"), Some(&seven)),
        ("empty", None, None),
        ("text-200-bytes", Some(&long), None),
        ("text-multi-byte-200", Some(&accents), None),
        ("text-spaces-collapsed", Some("  for   the\tpizza "), None),
    ];
    for (name, text, from) in cases {
        let (sealed, plain) = plain_made(ALICE, BOB, &say(text, from));
        f.vector(
            &format!("plaintext/{name}"),
            PLAINTEXT,
            json!({
                "shared": h(SHARED),
                "id": h(ID),
                "payer_wallet_seed": h([ALICE; 32]),
                "payee_wallet_seed": h([BOB; 32]),
                "text": text_json(text),
                "code": from.map(|c| h(c.to_bytes())),
            }),
            json!({
                "valid": true,
                "plaintext": h(&plain),
                "proof": h(&plain[TAG_AT..]),
                "sealed": h(&sealed),
            }),
        );
    }
    let to = owner(BOB).address();
    let eight = many_hubs(ALICE, 8);
    assert_eq!(eight.to_bytes().len(), 278);
    let refused = [
        ("text-201-bytes", Some("a".repeat(201)), None),
        ("text-control", Some("a\u{7}b".to_string()), None),
        ("code-278-bytes", None, Some(&eight)),
    ];
    for (name, text, from) in refused {
        let note = say(text.as_deref(), from);
        assert!(seal(&SHARED, &id(ID), &to, &note, owner(ALICE).scan_key()).is_err());
        f.vector(
            &format!("plaintext/refused-{name}"),
            PLAINTEXT,
            json!({
                "shared": h(SHARED),
                "id": h(ID),
                "payer_wallet_seed": h([ALICE; 32]),
                "payee_wallet_seed": h([BOB; 32]),
                "text": text_json(text.as_deref()),
                "code": from.map(|c| h(c.to_bytes())),
            }),
            json!({"valid": false}),
        );
    }
}

fn proofs(f: &mut File) {
    let (alice, bob, carol) = (owner(ALICE), owner(BOB), owner(CAROL));
    let both = plain_made(
        ALICE,
        BOB,
        &say(Some("thanks"), Some(&code(ALICE, REGTEST))),
    );
    let only = plain_made(ALICE, BOB, &say(None, Some(&code(ALICE, REGTEST))));
    let hubs = plain_made(ALICE, BOB, &say(Some("pizza"), Some(&hub_code(ALICE))));
    let cases = [
        ("text-and-code", ALICE, BOB, ID, &both),
        ("code-only", ALICE, BOB, ID, &only),
        ("code-with-hubs", ALICE, BOB, ID, &hubs),
        ("other-id", ALICE, BOB, [6; 32], &both),
        ("other-payee", ALICE, CAROL, ID, &both),
        ("other-payer", CAROL, BOB, ID, &both),
    ];
    for (name, payer, payee, ident, (_, plain)) in cases {
        let (payer_keys, payee_keys) = (owner(payer), owner(payee));
        let (p, q) = (payer_keys.address(), payee_keys.address());
        let dh = payer_keys.scan_key().shared(&q.scan()).unwrap();
        assert_eq!(payee_keys.scan_key().shared(&p.scan()).unwrap(), dh);
        let secret = tagged_hash("licash/note/dh", &[&dh, &p.to_bytes(), &q.to_bytes()]);
        let tag = tagged_hash("licash/note/from", &[&secret, &ident, &plain[..TAG_AT]]);
        assert_eq!(proof(&dh, &p, &q, &id(ident), plain), tag);
        if (payer, payee, ident) == (ALICE, BOB, ID) {
            assert_eq!(&plain[TAG_AT..], &tag);
        }
        f.vector(
            &format!("proof/{name}"),
            PROOF,
            json!({
                "payer_wallet_seed": h([payer; 32]),
                "payee_wallet_seed": h([payee; 32]),
                "id": h(ident),
                "plain": h(&plain[..TAG_AT]),
            }),
            json!({
                "P": h(p.to_bytes()),
                "Q": h(q.to_bytes()),
                "dh": h(dh),
                "secret": h(secret),
                "proof": h(tag),
            }),
        );
    }
    assert_ne!(alice.address(), bob.address());
    assert_ne!(carol.address(), bob.address());
}

fn sealings(f: &mut File) {
    let both = plain_made(
        ALICE,
        BOB,
        &say(Some("thanks"), Some(&code(ALICE, REGTEST))),
    );
    let empty = plain_made(ALICE, BOB, &PaymentNote::default());
    let zeros = vec![0u8; PLAIN];
    let cases = [
        ("text-and-code", SHARED, ID, both.1),
        ("empty-note", SHARED, ID, empty.1),
        (
            "other-id",
            SHARED,
            [6; 32],
            plain_of(&SHARED, &id(ID), &both.0),
        ),
        (
            "other-shared",
            [8; 32],
            ID,
            plain_of(&SHARED, &id(ID), &both.0),
        ),
        ("all-zero-plaintext", SHARED, ID, zeros),
    ];
    for (name, shared, ident, plain) in cases {
        let sealed = sealed_plain(&shared, &id(ident), &plain);
        assert_eq!(sealed.len(), NOTE_SEALED);
        if name == "text-and-code" {
            assert_eq!(sealed, both.0);
        }
        assert_eq!(plain_of(&shared, &id(ident), &sealed), plain);
        f.vector(
            &format!("seal/{name}"),
            SEALING,
            json!({"shared": h(shared), "id": h(ident), "plaintext": h(&plain)}),
            json!({
                "key": h(key(&shared, &id(ident))),
                "ciphertext": h(&sealed[..PLAIN]),
                "tag": h(&sealed[PLAIN..]),
                "sealed": h(&sealed),
            }),
        );
    }
}

fn openings(f: &mut File) {
    let (alice, hubs, bare) = (code(ALICE, REGTEST), hub_code(ALICE), bare_code(ALICE));
    let both = plain_made(ALICE, BOB, &say(Some("thanks"), Some(&alice)));
    let edited = |reprove: bool, change: &dyn Fn(&mut Vec<u8>)| {
        let mut plain = both.1.clone();
        change(&mut plain);
        if reprove {
            reproved(&mut plain, ALICE, BOB);
        }
        sealed_plain(&SHARED, &id(ID), &plain)
    };
    let seal_to_bob =
        |text: Option<&str>, from: Option<&LicashCode>| made(ALICE, BOB, &say(text, from));
    let len_276 = |p: &mut Vec<u8>| {
        let len = alice.to_bytes().len();
        p[CODE_AT + len] = 0xf0;
        p[CODE_AT + len + 1] = 140;
        set_code_len(p, 276);
    };
    let padded = |p: &mut Vec<u8>| {
        p[100] = 0xaa;
        p[CODE_AT + 200] = 0xbb;
    };

    let cases: Vec<(&str, Vec<u8>, bool)> = vec![
        ("text-and-code", both.0.clone(), true),
        ("text-only", seal_to_bob(Some("thanks"), None), true),
        ("code-only", seal_to_bob(None, Some(&alice)), true),
        (
            "code-without-mailbox",
            seal_to_bob(Some("hi"), Some(&bare)),
            true,
        ),
        (
            "code-with-hubs",
            seal_to_bob(Some("pizza"), Some(&hubs)),
            true,
        ),
        (
            "code-not-proved",
            seal_to_bob(Some("from carol"), Some(&code(CAROL, REGTEST))),
            true,
        ),
        (
            "code-of-another-network",
            seal_to_bob(Some("hello"), Some(&code(ALICE, MAINNET))),
            true,
        ),
        (
            "code-of-another-network-only",
            seal_to_bob(None, Some(&code(ALICE, MAINNET))),
            false,
        ),
        ("empty", seal_to_bob(None, None), false),
        (
            "text-spaces-collapsed",
            edited(true, &|p| set_text(p, b"a   b\n c", 8)),
            true,
        ),
        ("text-len-over-limit", edited(true, &|p| p[1] = 201), true),
        (
            "text-len-over-limit-without-code",
            {
                let mut plain = plain_made(ALICE, BOB, &say(Some("thanks"), None)).1;
                plain[1] = 201;
                sealed_plain(&SHARED, &id(ID), &plain)
            },
            false,
        ),
        (
            "text-not-utf8",
            edited(true, &|p| set_text(p, &[0xff, 0xfe], 2)),
            true,
        ),
        (
            "text-with-control",
            edited(true, &|p| set_text(p, b"a\x07b", 3)),
            true,
        ),
        (
            "text-with-reordering",
            edited(true, &|p| set_text(p, "a\u{202e}b".as_bytes(), 5)),
            true,
        ),
        (
            "text-white-space-only",
            edited(true, &|p| set_text(p, b"   ", 3)),
            true,
        ),
        ("text-len-0", edited(true, &|p| p[1] = 0), true),
        ("padding-not-checked", edited(true, &padded), true),
        ("code-len-0", edited(true, &|p| set_code_len(p, 0)), true),
        (
            "code-len-277",
            edited(true, &|p| set_code_len(p, 277)),
            true,
        ),
        (
            "code-len-cut",
            edited(true, &|p| set_code_len(p, 133)),
            true,
        ),
        ("code-len-276", edited(true, &len_276), true),
        ("proof-bit-flipped", edited(false, &|p| p[511] ^= 1), true),
        ("proof-zero", edited(false, &|p| p[TAG_AT..].fill(0)), true),
        ("format-0", edited(true, &|p| p[0] = 0), false),
        ("format-2", edited(true, &|p| p[0] = 2), false),
        (
            "text-changed-after-proof",
            edited(false, &|p| p[2] ^= 1),
            true,
        ),
    ];
    for (name, sealed, valid) in &cases {
        opened(f, &format!("open/{name}"), READER, sealed, *valid);
    }

    let flipped = |at: usize| {
        let mut bytes = both.0.clone();
        bytes[at] ^= 1;
        bytes
    };
    let mut longer = both.0.clone();
    longer.push(0);
    let refused: Vec<(&str, Reader, Vec<u8>)> = vec![
        (
            "wrong-shared",
            Reader {
                shared: [8; 32],
                ..READER
            },
            both.0.clone(),
        ),
        (
            "wrong-id",
            Reader {
                id: [6; 32],
                ..READER
            },
            both.0.clone(),
        ),
        ("ciphertext-bit-flipped", READER, flipped(0)),
        ("tag-bit-flipped", READER, flipped(NOTE_SEALED - 1)),
        ("527-bytes", READER, both.0[..NOTE_SEALED - 1].to_vec()),
        ("529-bytes", READER, longer),
        ("empty-sealed", READER, Vec::new()),
    ];
    for (name, reader, sealed) in &refused {
        opened(f, &format!("open/{name}"), *reader, sealed, false);
    }
    let carol = Reader {
        payee: CAROL,
        ..READER
    };
    opened(f, "open/other-payee", carol, &both.0, true);
}

#[test]
fn the_payment_note_is_as_the_vectors_of_the_chapter_hold_it() {
    let mut f = File::new("15-delivery-note", "15-delivery.md");
    keys(&mut f);
    plaintexts(&mut f);
    proofs(&mut f);
    sealings(&mut f);
    openings(&mut f);
    f.check();
}
