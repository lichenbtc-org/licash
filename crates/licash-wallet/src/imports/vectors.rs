//! The vectors of the sealed export of `docs/spec/19-bridge.md`: built from
//! the export's key, its notes' claim bytes and the reader
//! (`Wallet::import_notes`), compared with
//! `docs/spec/vectors/19-bridge-export.json`.

use super::*;
use crate::Response;
use licash::{
    address::{Ephemeral, OwnerKeys},
    claim::Branch,
    crypto::generator_mul,
    note::IssuerKeys,
};
use serde_json::{json, Value};

#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../../../licash/tests/vectors/harness.rs"]
mod harness;
use harness::File;

const SECTION: &str = "The sealed export";
const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const SOURCE: [u8; 32] = [0x42; 32];

struct Offline;

impl Transport for Offline {
    async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
        Err("offline".to_string())
    }
}

fn h(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(bytes)
}

fn dec(msat: Msat) -> Value {
    json!(msat.msat().to_string())
}

fn hub_seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn scalar(bytes: [u8; 32]) -> k256::Scalar {
    ScalarBytes(bytes).to_scalar().unwrap()
}

struct Wallets(tempfile::TempDir, usize);

impl Wallets {
    /// A wallet of `seed` holding the note keysets `holds`, no hub, no
    /// notes.
    fn make(&mut self, seed: [u8; 32], holds: &[&Keyset]) -> Wallet<Offline> {
        self.1 += 1;
        let path = self.0.path().join(format!("w{}.sqlite", self.1));
        let regtest = licash::spend::ChainProfile::Core30DefaultRegtest;
        let wallet = Wallet::create(&path, &seed, regtest, Offline).unwrap();
        wallet
            .store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO hubs (info, updated_at, trusted) VALUES ('{}', 0, 1)",
                    [],
                )?;
                let hub = tx.last_insert_rowid();
                for keyset in holds {
                    tx.execute(
                        "INSERT INTO keysets (id, hub, bytes) VALUES (?1, ?2, ?3)",
                        params![keyset.id(), hub, keyset.to_bytes()],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        wallet
    }

    fn account_key(&mut self, seed: [u8; 32]) -> [u8; 32] {
        let secret = self.make(seed, &[]).bridge_secret(&SOURCE);
        x_only_pub(&scalar(secret))
    }
}

struct Sealed {
    bytes: Vec<u8>,
    public: Point,
    shared: [u8; 32],
    key: [u8; 32],
}

/// The sealed message of `format`, `plain` from `source` to `to`, of the
/// ephemeral secret `e`: as `Wallet::seal_notes` writes it, but for the
/// ephemeral secret, which it draws at random.
fn sealed(format: u8, source: &[u8; 32], to: &[u8; 32], e: [u8; 32], plain: &[u8]) -> Sealed {
    let e = scalar(e);
    let public = Point::from_projective(&generator_mul(&e));
    let shared = Point::from_projective(&(lifted(to).unwrap() * e)).x_only();
    let key = tagged_hash("licash/notes/export", &[&shared, &public.0, to, source]);
    let mut bytes = vec![format];
    bytes.extend(source);
    bytes.extend(to);
    bytes.extend(public.0);
    let payload = Payload {
        msg: plain,
        aad: &bytes[..HEADER],
    };
    let body = ChaCha20Poly1305::new(&Key::from(key))
        .encrypt(&Nonce::default(), payload)
        .unwrap();
    bytes.extend(body);
    Sealed {
        bytes,
        public,
        shared,
        key,
    }
}

/// What `sealed` holds, opened with the account secret `secret`.
fn opened(secret: &k256::Scalar, sealed: &[u8]) -> Vec<u8> {
    let public = Point(sealed[65..HEADER].try_into().unwrap());
    let product = public.to_projective().unwrap() * *secret;
    let shared = Point::from_projective(&product).x_only();
    let source: [u8; 32] = sealed[1..33].try_into().unwrap();
    let to: [u8; 32] = sealed[33..65].try_into().unwrap();
    let key = export_key(&shared, &public, &to, &source);
    let payload = Payload {
        msg: &sealed[HEADER..],
        aad: &sealed[..HEADER],
    };
    ChaCha20Poly1305::new(&key)
        .decrypt(&Nonce::default(), payload)
        .unwrap()
}

struct Made {
    claim: Vec<u8>,
    hold: [u8; 32],
}

/// A note of `amount` of the keyset of `keys` to Bob, whose claim bytes are
/// kept across rewrites for the issuance proof inside is random.
fn made(
    f: &File,
    name: &str,
    keys: &IssuerKeys,
    ephemeral: u8,
    amount: Msat,
    branch: Branch,
    position: u32,
) -> Made {
    let bob = OwnerKeys::from_seed(&BOB).unwrap();
    let eph = Ephemeral::from_scalar(scalar([ephemeral; 32])).unwrap();
    let derivation = (bob.scan_key())
        .derive(&eph.public(), amount, branch, position as usize)
        .unwrap();
    let hold = derivation.hold_key(bob.hold_root()).unwrap().0;
    assert_eq!(x_only_pub(&scalar(hold)), *derivation.message().hold());
    let claim = |bytes: &[u8]| ClaimNote::from_bytes(keys.keyset(), bytes).ok();
    let kept = f.kept(name, "claim_note").and_then(|bytes| {
        let read = claim(&bytes)?;
        let same = read.ephemeral == eph.public().0
            && read.position == position
            && read.note.message().to_bytes() == derivation.message().to_bytes();
        same.then_some(bytes)
    });
    let bytes = kept.unwrap_or_else(|| {
        let ctx = tagged_hash("licash/vectors/export", &[&[ephemeral]]);
        let c = derivation.commitment(keys.keyset());
        let issued = keys.value().issue(&ctx, 0, &c).unwrap();
        let note = Note::new(keys.keyset(), derivation.opening(), ctx, 0, issued).unwrap();
        ClaimNote {
            note,
            ephemeral: eph.public().0,
            branch,
            position,
        }
        .to_bytes()
    });
    let read = claim(&bytes).unwrap();
    assert_eq!(read.to_bytes(), bytes);
    assert_eq!(read.note.amount(), amount);
    Made { claim: bytes, hold }
}

fn exported(keyset: usize, made: &Made) -> Exported {
    Exported {
        keyset,
        note: h(&made.claim),
        hold_key: h(made.hold),
    }
}

fn plain_json(plain: &Plain) -> String {
    String::from_utf8(serde_json::to_vec(plain).unwrap()).unwrap()
}

/// What an accepted export adds to a wallet holding `holds`.
fn accepted(wallets: &mut Wallets, holds: &[&Keyset], sealed: &[u8]) -> Imported {
    wallets.make(ALICE, holds).import_notes(sealed).unwrap()
}

fn refused(wallets: &mut Wallets, holds: &[&Keyset], sealed: &[u8]) {
    assert!(wallets.make(ALICE, holds).import_notes(sealed).is_err());
}

fn held_json(holds: &[&Keyset]) -> Value {
    json!(holds.iter().map(|k| h(k.to_bytes())).collect::<Vec<_>>())
}

struct Fixture {
    a: IssuerKeys,
    b: IssuerKeys,
    to: [u8; 32],
    notes: [Made; 3],
}

fn keys_vectors(f: &mut File, wallets: &mut Wallets) {
    let alice = wallets.make(ALICE, &[]);
    let odd = (0x44u8..=0xff)
        .map(|n| [n; 32])
        .find(|nostr| {
            let secret = scalar(alice.bridge_secret(nostr));
            Point::from_projective(&generator_mul(&secret)).0[0] == 3
        })
        .unwrap();
    for (name, nostr, e) in [
        ("key/alice-bridge-1", SOURCE, [0x11; 32]),
        ("key/other-ephemeral", SOURCE, [0x12; 32]),
        ("key/account-key-of-odd-y", odd, [0x11; 32]),
    ] {
        let secret = scalar(alice.bridge_secret(&nostr));
        let to = x_only_pub(&secret);
        let made = sealed(3, &nostr, &to, e, b"{}");
        let reader = Point::from_projective(&(made.public.to_projective().unwrap() * secret));
        assert_eq!(reader.x_only(), made.shared);
        assert_eq!(h(opened(&secret, &made.bytes)), h(b"{}"));
        assert_eq!(
            export_key(&made.shared, &made.public, &to, &nostr).as_slice(),
            &made.key[..]
        );
        f.vector(
            name,
            SECTION,
            json!({"wallet_seed": h(ALICE), "nostr": h(nostr), "ephemeral_secret": h(e)}),
            json!({
                "to": h(to),
                "ephemeral": h(made.public.0),
                "shared": h(made.shared),
                "key": h(made.key),
            }),
        );
    }
}

fn fixture(f: &File) -> Fixture {
    let (a, b) = (
        IssuerKeys::from_seed(&hub_seed(), 0),
        IssuerKeys::from_seed(&hub_seed(), 1),
    );
    let notes = [
        made(f, "claim/pay", &a, 0x21, Msat::sats(4), Branch::Pay, 0),
        made(
            f,
            "claim/refund",
            &a,
            0x22,
            Msat::sats(100),
            Branch::Refund,
            2,
        ),
        made(
            f,
            "claim/other-keyset",
            &b,
            0x23,
            Msat::sats(8),
            Branch::Pay,
            0,
        ),
    ];
    let mut wallets = Wallets(tempfile::tempdir().unwrap(), 0);
    let to = wallets.account_key(ALICE);
    Fixture { a, b, to, notes }
}

fn claims(f: &mut File, fx: &Fixture) {
    let names = ["claim/pay", "claim/refund", "claim/other-keyset"];
    let bob = OwnerKeys::from_seed(&BOB).unwrap();
    for (name, (made, keys)) in names.iter().zip([
        (&fx.notes[0], &fx.a),
        (&fx.notes[1], &fx.a),
        (&fx.notes[2], &fx.b),
    ]) {
        let read = ClaimNote::from_bytes(keys.keyset(), &made.claim).unwrap();
        let note = read.note.to_bytes();
        let mut layout = (note.len() as u32).to_be_bytes().to_vec();
        layout.extend(&note);
        layout.extend(read.ephemeral);
        layout.push(match read.branch {
            Branch::Pay => 0,
            Branch::Refund => 1,
        });
        layout.extend(read.position.to_be_bytes());
        assert_eq!(layout, made.claim);
        let derivation = (bob.scan_key())
            .derive(
                &Point(read.ephemeral),
                read.note.amount(),
                read.branch,
                read.position as usize,
            )
            .unwrap();
        assert_eq!(
            derivation.message().to_bytes(),
            read.note.message().to_bytes()
        );
        f.vector(
            name,
            SECTION,
            json!({
                "note_keyset": h(keys.keyset().to_bytes()),
                "wallet_seed": h(BOB),
                "claim_note": h(&made.claim),
            }),
            json!({
                "valid": true,
                "note": h(&note),
                "ephemeral": h(read.ephemeral),
                "branch": layout[layout.len() - 5],
                "position": read.position,
                "amount_msat": dec(read.note.amount()),
                "hold_key": h(made.hold),
            }),
        );
    }

    let (keys, base) = (&fx.a, &fx.notes[0].claim);
    let note_len = base.len() - 4 - 33 - 1 - 4;
    let edit = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = base.clone();
        change(&mut bytes);
        bytes
    };
    let cases: Vec<(&str, Vec<u8>, &IssuerKeys)> = vec![
        (
            "length-one-more",
            edit(&|b| b[3] = b[3].wrapping_add(1)),
            keys,
        ),
        (
            "length-one-less",
            edit(&|b| b[3] = b[3].wrapping_sub(1)),
            keys,
        ),
        ("branch-2", edit(&|b| b[4 + note_len + 33] = 2), keys),
        ("trailing-byte", edit(&|b| b.push(0)), keys),
        ("cut-short", base[..3].to_vec(), keys),
        ("note-changed", edit(&|b| b[4 + note_len / 2] ^= 1), keys),
        ("under-another-keyset", base.clone(), &fx.b),
    ];
    for (name, bytes, keys) in cases {
        assert!(
            ClaimNote::from_bytes(keys.keyset(), &bytes).is_err(),
            "{name}"
        );
        f.vector(
            &format!("claim/refused-{name}"),
            SECTION,
            json!({
                "note_keyset": h(keys.keyset().to_bytes()),
                "claim_note": h(&bytes),
            }),
            json!({"valid": false}),
        );
    }
}

fn exports(f: &mut File, wallets: &mut Wallets, fx: &Fixture) {
    let (ka, kb) = (fx.a.keyset(), fx.b.keyset());
    let [pay, refund, other] = &fx.notes;
    let keysets = |ks: &[&Keyset]| ks.iter().map(|k| h(k.to_bytes())).collect::<Vec<_>>();
    let empty = Plain {
        keysets: vec![],
        notes: vec![],
    };
    let one = Plain {
        keysets: keysets(&[ka]),
        notes: vec![exported(0, pay)],
    };
    let three = Plain {
        keysets: keysets(&[ka, kb]),
        notes: vec![exported(0, pay), exported(0, refund), exported(1, other)],
    };
    let unknown_garbage = json!({
        "keysets": keysets(&[kb]),
        "notes": [{"keyset": 0, "note": "zz", "hold_key": "zz"}],
    })
    .to_string();
    let lock = |keyset: &str, certificate: Option<&Value>| {
        let mut lock = json!({
            "keyset": keyset,
            "signed": "00",
            "notes": [],
            "outputs": [{
                "index": 0,
                "message": h([0x55; 64]),
                "amount": 1000,
                "blinding": h([0x66; 32]),
                "hold_key": h([0x77; 32]),
            }],
            "inputs": [],
        });
        if let Some(c) = certificate {
            lock["certificate"] = c.clone();
        }
        lock
    };
    let foreign = h([0x77; 32]);
    let locked = |locks: Vec<Value>| {
        let mut plain: Value = serde_json::from_str(&plain_json(&one)).unwrap();
        plain["locks"] = json!(locks);
        plain.to_string()
    };

    let cases: Vec<(&str, u8, String, Vec<&Keyset>)> = vec![
        ("empty", 3, plain_json(&empty), vec![]),
        ("one-note", 3, plain_json(&one), vec![ka]),
        (
            "three-notes-two-keysets",
            3,
            plain_json(&three),
            vec![ka, kb],
        ),
        ("note-of-a-keyset-not-held", 3, plain_json(&three), vec![ka]),
        ("notes-of-no-keyset-held", 3, plain_json(&three), vec![]),
        (
            "garbage-note-of-a-keyset-not-held",
            3,
            unknown_garbage,
            vec![],
        ),
        ("format-4-without-locks", 4, locked(vec![]), vec![ka]),
        (
            "format-4-lock-of-a-keyset-not-held",
            4,
            locked(vec![lock(&foreign, Some(&Value::Null))]),
            vec![ka],
        ),
        (
            "format-4-lock-without-certificate-field",
            4,
            locked(vec![lock(&foreign, None)]),
            vec![ka],
        ),
    ];
    let mut first: Option<Sealed> = None;
    for (n, (name, format, plain, holds)) in cases.into_iter().enumerate() {
        let e = [0x30 + n as u8; 32];
        let made = sealed(format, &SOURCE, &fx.to, e, plain.as_bytes());
        let imported = accepted(wallets, &holds, &made.bytes);
        assert_eq!(imported.source, h(SOURCE));
        assert_eq!(made.bytes.len(), HEADER + plain.len() + 16);
        f.vector(
            &format!("export/{name}"),
            SECTION,
            json!({
                "wallet_seed": h(ALICE),
                "nostr": h(SOURCE),
                "ephemeral_secret": h(e),
                "format": format,
                "plaintext": plain,
                "reader_keysets": held_json(&holds),
            }),
            json!({
                "valid": true,
                "to": h(fx.to),
                "ephemeral": h(made.public.0),
                "shared": h(made.shared),
                "key": h(made.key),
                "sealed": h(&made.bytes),
                "added": imported.added,
                "unknown": imported.unknown,
                "locks": imported.locks,
                "amount": dec(imported.amount),
                "locked": dec(imported.locked),
            }),
        );
        if name == "one-note" {
            first = Some(made);
        }
    }
    let one_note = first.unwrap();

    let refuse =
        |f: &mut File, wallets: &mut Wallets, name: &str, holds: &[&Keyset], bytes: &[u8]| {
            refused(wallets, holds, bytes);
            f.vector(
                &format!("read/{name}"),
                SECTION,
                json!({
                    "wallet_seed": h(ALICE),
                    "nostr": h(SOURCE),
                    "reader_keysets": held_json(holds),
                    "sealed": h(bytes),
                }),
                json!({"valid": false}),
            );
        };

    let bob_to = wallets.account_key(BOB);
    let edit = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = one_note.bytes.clone();
        change(&mut bytes);
        bytes
    };
    let headers: Vec<(&str, Vec<u8>)> = vec![
        (
            "to-another-key",
            edit(&|b| b[33..65].copy_from_slice(&bob_to)),
        ),
        (
            "source-changed",
            edit(&|b| b[1..33].copy_from_slice(&[0x43; 32])),
        ),
        ("ephemeral-identity", edit(&|b| b[65..HEADER].fill(0))),
        (
            "ephemeral-off-curve",
            edit(&|b| {
                b[65] = 2;
                b[66..HEADER].fill(0xff)
            }),
        ),
        ("body-bit-flipped", edit(&|b| b[HEADER] ^= 1)),
        ("tag-bit-flipped", edit(&|b| *b.last_mut().unwrap() ^= 1)),
        ("header-bit-flipped", edit(&|b| b[40] ^= 1)),
        ("113-bytes", edit(&|b| b.truncate(HEADER + 15))),
        ("zero-bytes", Vec::new()),
    ];
    for (name, bytes) in headers {
        refuse(f, wallets, name, &[ka], &bytes);
    }
    for format in [0u8, 1, 2, 5, 255] {
        let plain = plain_json(&empty);
        let made = sealed(format, &SOURCE, &fx.to, [0x50; 32], plain.as_bytes());
        refuse(f, wallets, &format!("format-{format}"), &[], &made.bytes);
    }

    let of = |format: u8, plain: &str| {
        sealed(format, &SOURCE, &fx.to, [0x51; 32], plain.as_bytes()).bytes
    };
    let (a, b) = (h(ka.to_bytes()), h(kb.to_bytes()));
    let (pay_hex, pay_hold) = (h(&pay.claim), h(pay.hold));
    let entry = |note: &str, hold: &str| json!({"keyset": 0, "note": note, "hold_key": hold});
    let one_with =
        |notes: Value, keysets: Value| json!({"keysets": keysets, "notes": notes}).to_string();
    let note_edit = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = pay.claim.clone();
        change(&mut bytes);
        h(bytes)
    };
    let note_len = pay.claim.len() - 4 - 33 - 1 - 4;
    let with_note = |note: &str| one_with(json!([entry(note, &pay_hold)]), json!([a]));
    let with_hold = |hold: &str| one_with(json!([entry(&pay_hex, hold)]), json!([a]));

    let plains: Vec<(&str, u8, String, Vec<&Keyset>)> = vec![
        ("plaintext-not-json", 3, "not json".into(), vec![]),
        ("plaintext-no-fields", 3, "{}".into(), vec![]),
        ("plaintext-no-notes", 3, r#"{"keysets":[]}"#.into(), vec![]),
        ("plaintext-no-keysets", 3, r#"{"notes":[]}"#.into(), vec![]),
        (
            "plaintext-unknown-field",
            3,
            r#"{"keysets":[],"notes":[],"memo":"x"}"#.into(),
            vec![],
        ),
        (
            "locks-in-format-3",
            3,
            r#"{"keysets":[],"notes":[],"locks":[]}"#.into(),
            vec![],
        ),
        (
            "no-locks-in-format-4",
            4,
            r#"{"keysets":[],"notes":[]}"#.into(),
            vec![],
        ),
        ("keyset-not-hex", 3, r#"{"keysets":["zz"],"notes":[]}"#.into(), vec![]),
        (
            "keyset-205-bytes",
            3,
            json!({"keysets": [h(&ka.to_bytes()[..205])], "notes": []}).to_string(),
            vec![],
        ),
        (
            "keyset-not-a-keyset",
            3,
            json!({"keysets": [h([0u8; 206])], "notes": []}).to_string(),
            vec![],
        ),
        (
            "keyset-index-out-of-range",
            3,
            json!({"keysets": [a], "notes": [{"keyset": 1, "note": pay_hex, "hold_key": pay_hold}]})
                .to_string(),
            vec![ka],
        ),
        (
            "keyset-index-negative",
            3,
            json!({"keysets": [a], "notes": [{"keyset": -1, "note": pay_hex, "hold_key": pay_hold}]})
                .to_string(),
            vec![ka],
        ),
        (
            "note-unknown-field",
            3,
            json!({"keysets": [a], "notes": [{"keyset": 0, "note": pay_hex, "hold_key": pay_hold, "memo": 1}]})
                .to_string(),
            vec![ka],
        ),
        (
            "note-no-hold-key",
            3,
            json!({"keysets": [a], "notes": [{"keyset": 0, "note": pay_hex}]}).to_string(),
            vec![ka],
        ),
        ("note-not-hex", 3, with_note("zz"), vec![ka]),
        (
            "note-length-one-more",
            3,
            with_note(&note_edit(&|b| b[3] = b[3].wrapping_add(1))),
            vec![ka],
        ),
        (
            "note-branch-2",
            3,
            with_note(&note_edit(&|b| b[4 + note_len + 33] = 2)),
            vec![ka],
        ),
        (
            "note-changed",
            3,
            with_note(&note_edit(&|b| b[4 + note_len / 2] ^= 1)),
            vec![ka],
        ),
        (
            "note-under-another-keyset",
            3,
            one_with(json!([entry(&pay_hex, &pay_hold)]), json!([b])),
            vec![ka, kb],
        ),
        ("hold-key-zero", 3, with_hold(&h([0u8; 32])), vec![ka]),
        ("hold-key-of-another-note", 3, with_hold(&h(refund.hold)), vec![ka]),
        ("hold-key-31-bytes", 3, with_hold(&h([1u8; 31])), vec![ka]),
        ("hold-key-not-below-n", 3, with_hold(&h([0xff; 32])), vec![ka]),
        ("hold-key-not-hex", 3, with_hold("zz"), vec![ka]),
        (
            "lock-keyset-31-bytes",
            4,
            locked(vec![lock(&h([0x77; 31]), None)]),
            vec![ka],
        ),
        (
            "lock-keyset-not-hex",
            4,
            locked(vec![lock("zz", None)]),
            vec![ka],
        ),
        (
            "lock-unknown-field",
            4,
            {
                let mut entry = lock(&foreign, None);
                entry["memo"] = json!(1);
                locked(vec![entry])
            },
            vec![ka],
        ),
        (
            "lock-signed-not-a-proposal",
            4,
            locked(vec![lock(&h(ka.id()), Some(&Value::Null))]),
            vec![ka],
        ),
    ];
    for (name, format, plain, holds) in plains {
        refuse(f, wallets, name, &holds, &of(format, &plain));
    }

    let empty_plain = sealed(3, &SOURCE, &fx.to, [0x52; 32], b"");
    assert_eq!(empty_plain.bytes.len(), HEADER + 16);
    refuse(
        f,
        wallets,
        "114-bytes-of-empty-plaintext",
        &[],
        &empty_plain.bytes,
    );
}

fn real_empty(f: &mut File, wallets: &mut Wallets, fx: &Fixture) {
    let name = "real/empty";
    let secret = scalar(wallets.make(ALICE, &[]).bridge_secret(&SOURCE));
    let reusable = f.kept(name, "sealed").filter(|kept| {
        kept.get(1..33) == Some(&SOURCE[..])
            && kept.get(33..65) == Some(&fx.to[..])
            && wallets.make(ALICE, &[]).import_notes(kept).is_ok()
    });
    let bytes = reusable.unwrap_or_else(|| {
        let bob = wallets.make(BOB, &[]);
        bob.export_notes(&SOURCE, &fx.to).unwrap().sealed
    });
    let counts = wallets
        .make(BOB, &[])
        .export_notes(&SOURCE, &fx.to)
        .unwrap();
    assert_eq!((counts.notes, counts.locks), (0, 0));
    assert_eq!(counts.sealed.len(), bytes.len());
    let plain = opened(&secret, &bytes);
    let expected = plain_json(&Plain {
        keysets: vec![],
        notes: vec![],
    });
    assert_eq!(plain, expected.as_bytes());
    assert_eq!(opened(&secret, &counts.sealed), expected.as_bytes());
    assert_eq!(bytes[0], 3);
    let imported = accepted(wallets, &[], &bytes);
    f.vector(
        name,
        SECTION,
        json!({
            "wallet_seed": h(ALICE),
            "nostr": h(SOURCE),
            "reader_keysets": [],
            "sealed": h(&bytes),
        }),
        json!({
            "valid": true,
            "format": bytes[0],
            "source": h(&bytes[1..33]),
            "to": h(&bytes[33..65]),
            "ephemeral": h(&bytes[65..HEADER]),
            "plaintext": expected,
            "added": imported.added,
            "unknown": imported.unknown,
        }),
    );
}

#[test]
fn the_sealed_export_is_as_the_vectors_of_the_chapter_hold_it() {
    let mut f = File::new("19-bridge-export", "19-bridge.md");
    let mut wallets = Wallets(tempfile::tempdir().unwrap(), 0);
    let fx = fixture(&f);
    keys_vectors(&mut f, &mut wallets);
    claims(&mut f, &fx);
    real_empty(&mut f, &mut wallets, &fx);
    exports(&mut f, &mut wallets, &fx);
    f.check();
}
