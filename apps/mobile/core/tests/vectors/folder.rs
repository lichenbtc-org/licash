//! `17-backups-folder.json`: the folder backup of chapter 17,
//! `docs/spec/17-backups.md`.

use crate::harness::File;
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use licash_mobile::snapshot::{
    allowed, pack, parse_snapshot, snapshot_name, tagged, unpack, Detached, Keys, Manifest, BLOB,
    HEADER, MOST, MOST_GENERATION, NONCE, SNAPSHOT, TAG,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
};

const KEYS: &str = "Folder keys and names";
const FILE: &str = "The sealed file";
const ARCHIVE: &str = "The snapshot archive";
const MANIFEST: &str = "The manifest";
const DETACHED: &str = "Detached states and blobs";
const RESTORE: &str = "Restoring a folder backup";

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const MOST_UNPACKED: u64 = 1 << 30;
const WRITER: [u8; 4] = [1, 2, 3, 4];

fn h(b: &[u8]) -> String {
    hex::encode(b)
}

fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

fn hub_seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn nonce(n: u8) -> [u8; NONCE] {
    [n; NONCE]
}

fn seal_key(seed: &[u8; 32], network: &str) -> [u8; 32] {
    tagged("licash/backup/key", &[seed, network.as_bytes()])
}

fn folder_id(seed: &[u8; 32], network: &str) -> [u8; 8] {
    tagged("licash/backup/folder", &[seed, network.as_bytes()])[..8]
        .try_into()
        .unwrap()
}

fn gz(tar: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), Compression::default());
    e.write_all(tar).unwrap();
    e.finish().unwrap()
}

fn gunzip(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut out).ok()?;
    Some(out)
}

/// A file sealed by hand under `header`, whatever its version byte says.
fn sealed_by_hand(seed: &[u8; 32], network: &str, header: &[u8], n: u8, plain: &[u8]) -> Vec<u8> {
    let key = seal_key(seed, network);
    let sealed = XChaCha20Poly1305::new((&key).into())
        .encrypt(
            &XNonce::from(nonce(n)),
            Payload {
                msg: plain,
                aad: header,
            },
        )
        .unwrap();
    [header, &nonce(n)[..], &sealed].concat()
}

/// `tar` gzipped and sealed as a snapshot of `generation`: the committed bytes
/// while they still hold this archive, because a compressor may change.
fn sealed_tar(
    f: &File,
    vector: &str,
    keys: &Keys,
    kind: u8,
    generation: u64,
    tar: &[u8],
) -> Vec<u8> {
    if let Some(old) = f.kept(vector, "sealed") {
        let same = keys.open(&old).is_ok_and(|o| {
            o.kind == kind && o.generation == generation && gunzip(&o.plain).as_deref() == Some(tar)
        });
        if same && keys.peek(&old).is_some_and(|p| p.2 == WRITER) {
            return old;
        }
    }
    keys.seal_with(kind, generation, WRITER, nonce(7), &gz(tar))
        .unwrap()
}

fn files_json(files: &[(String, Vec<u8>)]) -> Value {
    Value::Array(
        files
            .iter()
            .map(|(name, bytes)| json!({"name": name, "content": h(bytes)}))
            .collect(),
    )
}

fn file(name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    (name.to_owned(), bytes.to_vec())
}

fn tar_names(tar: &[u8]) -> Vec<String> {
    tar::Archive::new(tar)
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_str().unwrap().to_owned())
        .collect()
}

fn tar_entry_bytes(tar: &[u8], wanted: &str) -> Vec<u8> {
    for e in tar::Archive::new(tar).entries().unwrap() {
        let mut e = e.unwrap();
        if e.path().unwrap() == Path::new(wanted) {
            let mut out = Vec::new();
            e.read_to_end(&mut out).unwrap();
            return out;
        }
    }
    panic!("no {wanted}")
}

type Entry = (String, u8, Vec<u8>);

fn reg(name: &str, data: &[u8]) -> Entry {
    (name.to_owned(), b'0', data.to_vec())
}

/// A ustar archive written by hand, for entries the reference never writes.
fn raw_tar(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, kind, data) in entries {
        assert!(name.len() <= 100);
        let mut head = [0u8; 512];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[100..108].copy_from_slice(b"0000600\0");
        head[108..116].copy_from_slice(b"0000000\0");
        head[116..124].copy_from_slice(b"0000000\0");
        head[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        head[136..148].copy_from_slice(b"00000000000\0");
        head[156] = *kind;
        if matches!(kind, b'1' | b'2') {
            head[157..163].copy_from_slice(b"target");
        }
        head[257..265].copy_from_slice(b"ustar  \0");
        head[148..156].copy_from_slice(b"        ");
        let sum: u32 = head.iter().map(|b| u32::from(*b)).sum();
        head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend_from_slice(&head);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

fn manifest_of(files: &[(&str, &[u8])], network: &str, generation: u64) -> Value {
    let listed: serde_json::Map<String, Value> = files
        .iter()
        .map(|(n, b)| {
            (
                (*n).to_owned(),
                json!({"bytes": b.len(), "sha256": h(&sha(b))}),
            )
        })
        .collect();
    json!({
        "kind": "licash-auto-backup", "format": 1, "network": network,
        "generation": generation, "made_at": 1_700_000_000u64,
        "files": listed, "detached": [],
    })
}

fn man(v: &Value) -> Entry {
    reg("manifest.json", &serde_json::to_vec(v).unwrap())
}

#[test]
fn folder() {
    let mut f = File::new("17-backups-folder", "17-backups.md");
    keys(&mut f);
    names(&mut f);
    sealed_file(&mut f);
    opening(&mut f);
    archive(&mut f);
    manifest(&mut f);
    detached(&mut f);
    restoring(&mut f);
    f.check();
}

fn keys(f: &mut File) {
    let hub = hub_seed();
    let cases: [(&str, &[u8; 32], &str); 6] = [
        ("keys/alice-regtest", &ALICE, "regtest"),
        ("keys/alice-bitcoin", &ALICE, "bitcoin"),
        ("keys/alice-signet", &ALICE, "signet"),
        ("keys/alice-mutinynet", &ALICE, "mutinynet"),
        ("keys/bob-bitcoin", &BOB, "bitcoin"),
        ("keys/hub-seed-regtest", &hub, "regtest"),
    ];
    for (name, seed, network) in cases {
        let keys = Keys::of(seed, network);
        let (key, id) = (seal_key(seed, network), folder_id(seed, network));
        assert_eq!(keys.folder(), format!("Licash-{}", h(&id)));
        let sealed = keys.seal_with(SNAPSHOT, 1, [0; 4], nonce(1), b"x").unwrap();
        assert_eq!(sealed[6..14], id);
        let plain = XChaCha20Poly1305::new((&key).into())
            .decrypt(
                &XNonce::from(nonce(1)),
                Payload {
                    msg: &sealed[HEADER + NONCE..],
                    aad: &sealed[..HEADER],
                },
            )
            .unwrap();
        assert_eq!(plain, b"x");
        f.vector(
            name,
            KEYS,
            json!({"seed": h(seed), "network": network}),
            json!({"seal_key": h(&key), "folder_id": h(&id), "folder": keys.folder()}),
        );
    }
}

#[allow(clippy::type_complexity)]
fn names(f: &mut File) {
    let cases: [(&str, &[u8; 32], &str, &[u8]); 5] = [
        ("blob-name/alice-short", &ALICE, "regtest", b"state"),
        ("blob-name/alice-empty", &ALICE, "regtest", b""),
        ("blob-name/bob-short", &BOB, "regtest", b"state"),
        ("blob-name/alice-signet-short", &ALICE, "signet", b"state"),
        (
            "blob-name/alice-bitcoin-long",
            &ALICE,
            "bitcoin",
            &[0xab; 70_000],
        ),
    ];
    for (name, seed, network, state) in cases {
        let keys = Keys::of(seed, network);
        let digest = sha(state);
        let blob = keys.blob_name(&digest);
        let by_formula = tagged("licash/backup/blob", &[&seal_key(seed, network), &digest]);
        assert_eq!(blob, format!("b-{}.lcb", h(&by_formula[..16])));
        let input = if state.len() > 100 {
            json!({"seed": h(seed), "network": network,
                "state": {"fill": h(&state[..1]), "length": state.len()}})
        } else {
            json!({"seed": h(seed), "network": network, "state": h(state)})
        };
        f.vector(
            name,
            KEYS,
            input,
            json!({"state_sha256": h(&digest), "name": blob}),
        );
    }

    let snapshots: [(&str, u64, [u8; 4]); 4] = [
        ("snapshot-name/zero", 0, [0; 4]),
        ("snapshot-name/one", 1, WRITER),
        (
            "snapshot-name/milliseconds",
            1_700_000_000_000,
            [0x0a, 0x0b, 0x0c, 0x0d],
        ),
        ("snapshot-name/most", MOST_GENERATION, [0xff; 4]),
    ];
    for (name, generation, writer) in snapshots {
        let text = snapshot_name(generation, &writer);
        assert_eq!(
            parse_snapshot(&text),
            Some((generation, h(&writer).as_str()))
        );
        f.vector(
            name,
            KEYS,
            json!({"generation": generation.to_string(), "writer": h(&writer)}),
            json!({"name": text}),
        );
    }

    let over = format!("s-{:020}-01020304.lcb", MOST_GENERATION + 1);
    let max = format!("s-{}-01020304.lcb", u64::MAX);
    let cases: Vec<(&str, String, Option<(&str, &str)>)> = vec![
        (
            "parse-name/written",
            snapshot_name(42, &WRITER),
            Some(("42", "01020304")),
        ),
        (
            "parse-name/most",
            snapshot_name(MOST_GENERATION, &WRITER),
            Some(("9007199254740992", "01020304")),
        ),
        (
            "parse-name/short-generation",
            "s-5-01020304.lcb".into(),
            Some(("5", "01020304")),
        ),
        (
            "parse-name/writer-any-eight",
            "s-00000000000000000001-0A0B0C0D.lcb".into(),
            Some(("1", "0A0B0C0D")),
        ),
        ("parse-name/refuse-over-most", over, None),
        ("parse-name/refuse-u64-max", max, None),
        (
            "parse-name/refuse-over-u64",
            "s-18446744073709551616-01020304.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-writer-short",
            "s-00000000000000000001-0102030.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-writer-long",
            "s-00000000000000000001-010203040.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-no-prefix",
            "00000000000000000001-01020304.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-no-suffix",
            "s-00000000000000000001-01020304".into(),
            None,
        ),
        (
            "parse-name/refuse-other-suffix",
            "s-00000000000000000001-01020304.lcb.tmp".into(),
            None,
        ),
        (
            "parse-name/refuse-no-writer",
            "s-00000000000000000001.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-not-a-number",
            "s-abc-01020304.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-negative",
            "s--1-01020304.lcb".into(),
            None,
        ),
        (
            "parse-name/refuse-blob",
            Keys::of(&ALICE, "regtest").blob_name(&sha(b"state")),
            None,
        ),
    ];
    for (name, text, want) in cases {
        let got = parse_snapshot(&text);
        let output = match (got, want) {
            (Some((g, w)), Some((wg, ww))) => {
                assert_eq!((g.to_string().as_str(), w), (wg, ww));
                json!({"valid": true, "generation": g.to_string(), "writer": w})
            }
            (None, None) => json!({"valid": false}),
            other => panic!("{name}: {other:?}"),
        };
        f.vector(name, KEYS, json!({"name": text}), output);
    }
}

#[allow(clippy::type_complexity)]
fn sealed_file(f: &mut File) {
    for (name, seed, network, kind, generation, writer) in [
        (
            "header/snapshot",
            &ALICE,
            "regtest",
            SNAPSHOT,
            1_700_000_000_000u64,
            [0x0a, 0x0b, 0x0c, 0x0d],
        ),
        ("header/blob", &ALICE, "regtest", BLOB, 0, [0; 4]),
        ("header/bob-bitcoin", &BOB, "bitcoin", SNAPSHOT, 1, WRITER),
        (
            "header/max-generation",
            &ALICE,
            "signet",
            SNAPSHOT,
            u64::MAX,
            [0xff; 4],
        ),
    ] {
        let keys = Keys::of(seed, network);
        let head = keys.header(kind, generation, writer);
        let by_hand = [
            b"LCAB".as_slice(),
            &[1, kind],
            &folder_id(seed, network),
            &generation.to_be_bytes(),
            &writer,
        ]
        .concat();
        assert_eq!(head, by_hand);
        f.vector(
            name,
            FILE,
            json!({"seed": h(seed), "network": network, "kind": kind,
                "generation": generation.to_string(), "writer": h(&writer)}),
            json!({"header": h(&head)}),
        );
    }

    let blob_plain = vec![0x5a; 40];
    let cases: [(&str, &[u8; 32], &str, u8, u64, [u8; 4], u8, &[u8]); 5] = [
        (
            "seal/snapshot",
            &ALICE,
            "regtest",
            SNAPSHOT,
            7,
            WRITER,
            1,
            b"licash backup",
        ),
        (
            "seal/blob",
            &ALICE,
            "regtest",
            BLOB,
            0,
            [0; 4],
            2,
            &blob_plain,
        ),
        (
            "seal/empty-plaintext",
            &ALICE,
            "regtest",
            BLOB,
            0,
            [0; 4],
            3,
            b"",
        ),
        (
            "seal/bob-bitcoin",
            &BOB,
            "bitcoin",
            SNAPSHOT,
            1_700_000_000_000,
            [9; 4],
            4,
            b"x",
        ),
        (
            "seal/one-byte-plaintext",
            &ALICE,
            "mutinynet",
            SNAPSHOT,
            3,
            WRITER,
            5,
            &[0],
        ),
    ];
    for (name, seed, network, kind, generation, writer, n, plain) in cases {
        let keys = Keys::of(seed, network);
        let sealed = keys
            .seal_with(kind, generation, writer, nonce(n), plain)
            .unwrap();
        assert_eq!(sealed.len(), 66 + plain.len());
        let by_hand = sealed_by_hand(
            seed,
            network,
            &keys.header(kind, generation, writer),
            n,
            plain,
        );
        assert_eq!(sealed, by_hand);
        let opened = keys.open(&sealed).unwrap();
        assert_eq!(
            (opened.kind, opened.generation, &opened.plain[..]),
            (kind, generation, plain)
        );
        f.vector(
            name,
            FILE,
            json!({"seed": h(seed), "network": network, "kind": kind,
                "generation": generation.to_string(), "writer": h(&writer),
                "nonce": h(&nonce(n)), "plain": h(plain)}),
            json!({"sealed": h(&sealed), "length": sealed.len(),
                "tag": h(&sealed[sealed.len() - TAG..])}),
        );
    }

    let keys = Keys::of(&ALICE, "regtest");
    let most = vec![0u8; MOST];
    let sealed = keys.seal_with(BLOB, 0, [0; 4], nonce(6), &most).unwrap();
    assert_eq!(sealed.len(), 67_108_864 + 66);
    f.vector(
        "seal/most",
        FILE,
        json!({"seed": h(&ALICE), "network": "regtest", "kind": BLOB, "generation": "0",
            "writer": "00000000", "nonce": h(&nonce(6)), "plain": {"fill": "00", "length": MOST}}),
        json!({"length": sealed.len(), "sealed_sha256": h(&sha(&sealed))}),
    );
    let over = vec![0u8; MOST + 1];
    assert!(keys.seal_with(BLOB, 0, [0; 4], nonce(6), &over).is_err());
    f.vector(
        "seal/refuse-over-most",
        FILE,
        json!({"seed": h(&ALICE), "network": "regtest", "kind": BLOB, "generation": "0",
            "writer": "00000000", "nonce": h(&nonce(6)),
            "plain": {"fill": "00", "length": MOST + 1}}),
        json!({"valid": false}),
    );
}

fn open_case(f: &mut File, name: &str, seed: &[u8; 32], network: &str, sealed: &[u8], ok: bool) {
    let result = Keys::of(seed, network).open(sealed);
    let output = match result {
        Ok(o) => {
            assert!(ok, "{name} opened");
            json!({"valid": true, "kind": o.kind, "generation": o.generation.to_string(),
                "plain": h(&o.plain)})
        }
        Err(_) => {
            assert!(!ok, "{name} refused");
            json!({"valid": false})
        }
    };
    f.vector(
        name,
        FILE,
        json!({"seed": h(seed), "network": network, "sealed": h(sealed)}),
        output,
    );
}

fn peek_case(f: &mut File, name: &str, seed: &[u8; 32], network: &str, head: &[u8]) {
    let output = match Keys::of(seed, network).peek(head) {
        Some((kind, generation, writer)) => {
            json!({"valid": true, "kind": kind, "generation": generation.to_string(),
                "writer": h(&writer)})
        }
        None => json!({"valid": false}),
    };
    f.vector(
        name,
        FILE,
        json!({"seed": h(seed), "network": network, "head": h(head)}),
        output,
    );
}

fn opening(f: &mut File) {
    let keys = Keys::of(&ALICE, "regtest");
    let base = keys
        .seal_with(SNAPSHOT, 7, WRITER, nonce(3), b"licash backup")
        .unwrap();
    let blob = keys
        .seal_with(BLOB, 0, [0; 4], nonce(4), b"a contract state")
        .unwrap();
    let flipped = |at: usize| {
        let mut b = base.clone();
        b[at] ^= 1;
        b
    };
    open_case(f, "open/snapshot", &ALICE, "regtest", &base, true);
    open_case(f, "open/blob", &ALICE, "regtest", &blob, true);
    let empty = keys.seal_with(BLOB, 0, [0; 4], nonce(5), b"").unwrap();
    open_case(f, "open/empty-plaintext", &ALICE, "regtest", &empty, true);
    let length = base.len();
    open_case(
        f,
        "open/refuse-another-wallet",
        &BOB,
        "regtest",
        &base,
        false,
    );
    open_case(
        f,
        "open/refuse-another-network",
        &ALICE,
        "signet",
        &base,
        false,
    );
    open_case(f, "open/refuse-empty", &ALICE, "regtest", &[], false);
    open_case(
        f,
        "open/refuse-65-bytes",
        &ALICE,
        "regtest",
        &base[..65],
        false,
    );
    open_case(
        f,
        "open/refuse-66-bytes-cut",
        &ALICE,
        "regtest",
        &base[..66],
        false,
    );
    open_case(
        f,
        "open/refuse-cut-one-byte",
        &ALICE,
        "regtest",
        &base[..length - 1],
        false,
    );
    open_case(
        f,
        "open/refuse-appended-byte",
        &ALICE,
        "regtest",
        &[&base[..], &[0]].concat(),
        false,
    );
    open_case(
        f,
        "open/refuse-magic",
        &ALICE,
        "regtest",
        &flipped(0),
        false,
    );
    open_case(
        f,
        "open/refuse-kind-flipped",
        &ALICE,
        "regtest",
        &flipped(5),
        false,
    );
    open_case(
        f,
        "open/refuse-folder-id",
        &ALICE,
        "regtest",
        &flipped(6),
        false,
    );
    open_case(
        f,
        "open/refuse-generation-flipped",
        &ALICE,
        "regtest",
        &flipped(21),
        false,
    );
    open_case(
        f,
        "open/refuse-writer-flipped",
        &ALICE,
        "regtest",
        &flipped(25),
        false,
    );
    open_case(
        f,
        "open/refuse-nonce-flipped",
        &ALICE,
        "regtest",
        &flipped(26),
        false,
    );
    open_case(
        f,
        "open/refuse-ciphertext-flipped",
        &ALICE,
        "regtest",
        &flipped(50),
        false,
    );
    open_case(
        f,
        "open/refuse-tag-flipped",
        &ALICE,
        "regtest",
        &flipped(length - 1),
        false,
    );

    for (name, version, ok) in [
        ("open/version-1-by-hand", 1u8, true),
        ("open/refuse-version-2", 2, false),
        ("open/refuse-version-0", 0, false),
        ("open/refuse-version-255", 255, false),
    ] {
        let mut head = keys.header(SNAPSHOT, 7, WRITER);
        head[4] = version;
        let sealed = sealed_by_hand(&ALICE, "regtest", &head, 3, b"licash backup");
        open_case(f, name, &ALICE, "regtest", &sealed, ok);
    }

    peek_case(f, "peek/snapshot", &ALICE, "regtest", &base[..66]);
    peek_case(f, "peek/blob", &ALICE, "regtest", &blob[..66]);
    peek_case(
        f,
        "peek/refuse-another-wallet",
        &BOB,
        "regtest",
        &base[..66],
    );
    peek_case(
        f,
        "peek/refuse-another-network",
        &ALICE,
        "bitcoin",
        &base[..66],
    );
    peek_case(f, "peek/refuse-65-bytes", &ALICE, "regtest", &base[..65]);
    peek_case(f, "peek/refuse-magic", &ALICE, "regtest", &flipped(1)[..66]);
}

fn allowed_case(f: &mut File, name: &str, path: &str, want: bool) {
    assert_eq!(allowed(Path::new(path)), want, "{name}");
    f.vector(name, ARCHIVE, json!({"path": path}), json!({"valid": want}));
}

#[allow(clippy::type_complexity)]
fn archive(f: &mut File) {
    let id = "ab".repeat(32);
    let database = b"SQLite format 3\0licash";
    let cases: [(&str, Vec<(String, Vec<u8>)>, Vec<Detached>); 3] = [
        (
            "archive/database-only",
            vec![file("wallet.sqlite", database)],
            Vec::new(),
        ),
        (
            "archive/every-file",
            vec![
                file("wallet.sqlite", database),
                file("app.json", br#"{"birthday":1700000000}"#),
                file("contacts.json", b"[]"),
                file("contracts-change", b"1"),
                file(&format!("contracts/{id}/state"), b"state"),
                file(&format!("contracts/{id}/meta.json"), b"{}"),
            ],
            Vec::new(),
        ),
        (
            "archive/detached",
            vec![file("wallet.sqlite", database)],
            vec![Detached {
                table: "contracts".into(),
                id: id.clone(),
                sha256: h(&sha(b"large state")),
                bytes: 11,
            }],
        ),
    ];
    for (name, files, detached) in cases {
        let (network, generation, made_at) = ("regtest", 1_700_000_000_000u64, 1_700_000_000u64);
        let packed = pack(&files, network, generation, made_at, detached.clone()).unwrap();
        assert_eq!(
            packed,
            pack(&files, network, generation, made_at, detached.clone()).unwrap()
        );
        let tar = gunzip(&packed).unwrap();
        let mut want: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        want.push("manifest.json".into());
        let entries = tar_names(&tar);
        assert_eq!(entries, want);
        for (n, bytes) in &files {
            assert_eq!(&tar_entry_bytes(&tar, n), bytes);
        }
        let manifest: Manifest =
            serde_json::from_slice(&tar_entry_bytes(&tar, "manifest.json")).unwrap();
        let mut output = json!({"entries": entries, "tar_sha256": h(&sha(&tar)),
            "tar_length": tar.len(), "manifest": serde_json::to_value(&manifest).unwrap()});
        if tar.len() <= 4096 {
            output["tar"] = json!(h(&tar));
        }
        f.vector(
            name,
            ARCHIVE,
            json!({"files": files_json(&files), "network": network,
                "generation": generation.to_string(), "made_at": made_at.to_string(),
                "detached": serde_json::to_value(&detached).unwrap()}),
            output,
        );
    }

    let long = "f".repeat(128);
    let paths: Vec<(&str, String, bool)> = vec![
        ("allowed/database", "wallet.sqlite".into(), true),
        ("allowed/app", "app.json".into(), true),
        ("allowed/contacts", "contacts.json".into(), true),
        ("allowed/contracts-change", "contracts-change".into(), true),
        (
            "allowed/contract-file",
            format!("contracts/{id}/state"),
            true,
        ),
        (
            "allowed/contract-id-uppercase",
            format!("contracts/{}/state", id.to_uppercase()),
            true,
        ),
        (
            "allowed/contract-file-128",
            format!("contracts/{id}/{long}"),
            true,
        ),
        (
            "allowed/refuse-contract-file-129",
            format!("contracts/{id}/{long}f"),
            false,
        ),
        (
            "allowed/refuse-contract-new",
            format!("contracts/{id}/state.new"),
            false,
        ),
        (
            "allowed/refuse-contract-id-63",
            format!("contracts/{}/state", &id[..63]),
            false,
        ),
        (
            "allowed/refuse-contract-id-not-hex",
            format!("contracts/{}/state", "zz".repeat(32)),
            false,
        ),
        (
            "allowed/refuse-contract-no-file",
            format!("contracts/{id}"),
            false,
        ),
        (
            "allowed/refuse-contract-deep",
            format!("contracts/{id}/a/b"),
            false,
        ),
        ("allowed/refuse-manifest", "manifest.json".into(), false),
        ("allowed/refuse-wal", "wallet.sqlite-wal".into(), false),
        ("allowed/refuse-unknown", "notes.txt".into(), false),
        ("allowed/refuse-parent", "../wallet.sqlite".into(), false),
        ("allowed/refuse-absolute", "/wallet.sqlite".into(), false),
        ("allowed/refuse-current", "./wallet.sqlite".into(), false),
        ("allowed/refuse-folder", "dir/wallet.sqlite".into(), false),
        (
            "allowed/refuse-contract-parent",
            format!("contracts/{id}/.."),
            false,
        ),
    ];
    for (name, path, want) in paths {
        allowed_case(f, name, &path, want);
    }
}

fn manifest(f: &mut File) {
    let id = "cd".repeat(32);
    let files = [file("wallet.sqlite", b"database"), file("app.json", b"{}")];
    let detached = vec![
        Detached {
            table: "contracts".into(),
            id: id.clone(),
            sha256: h(&sha(b"one")),
            bytes: 3,
        },
        Detached {
            table: "contract_recoveries".into(),
            id,
            sha256: h(&sha(b"two")),
            bytes: 3,
        },
    ];
    let cases = [
        ("manifest/database-only", &files[..1], Vec::new()),
        ("manifest/two-files", &files[..], Vec::new()),
        ("manifest/detached", &files[..1], detached),
    ];
    for (name, files, detached) in cases {
        let (network, generation, made_at) = ("regtest", 1_700_000_000_000u64, 1_700_000_000u64);
        let packed = pack(files, network, generation, made_at, detached.clone()).unwrap();
        let tar = gunzip(&packed).unwrap();
        let text = tar_entry_bytes(&tar, "manifest.json");
        let parsed: Manifest = serde_json::from_slice(&text).unwrap();
        assert_eq!(serde_json::to_vec(&parsed).unwrap(), text);
        f.vector(
            name,
            MANIFEST,
            json!({"files": files_json(files), "network": network,
                "generation": generation.to_string(), "made_at": made_at.to_string(),
                "detached": serde_json::to_value(&detached).unwrap()}),
            json!({"text": String::from_utf8(text).unwrap(),
                "json": serde_json::to_value(&parsed).unwrap()}),
        );
    }

    let good = manifest_of(&[("wallet.sqlite", b"database")], "regtest", 5);
    let mut cases: Vec<(&str, Value, bool)> = vec![("manifest-read/valid", good.clone(), true)];
    let mut variant = |name: &'static str, ok: bool, edit: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        edit(&mut v);
        cases.push((name, v, ok));
    };
    variant("manifest-read/empty-files", true, &|v| {
        v["files"] = json!({})
    });
    variant("manifest-read/detached-listed", true, &|v| {
        v["detached"] = json!([{"table": "contracts", "id": "aa", "sha256": "bb", "bytes": 1}]);
    });
    variant("manifest-read/refuse-unknown-field", false, &|v| {
        v["extra"] = json!(1)
    });
    variant("manifest-read/refuse-unknown-file-field", false, &|v| {
        v["files"]["wallet.sqlite"]["extra"] = json!(1);
    });
    variant("manifest-read/refuse-unknown-detached-field", false, &|v| {
        v["detached"] =
            json!([{"table": "contracts", "id": "aa", "sha256": "bb", "bytes": 1, "extra": 1}]);
    });
    variant("manifest-read/refuse-missing-detached", false, &|v| {
        v.as_object_mut().unwrap().remove("detached");
    });
    variant("manifest-read/refuse-missing-made-at", false, &|v| {
        v.as_object_mut().unwrap().remove("made_at");
    });
    variant("manifest-read/refuse-missing-files", false, &|v| {
        v.as_object_mut().unwrap().remove("files");
    });
    variant("manifest-read/refuse-generation-string", false, &|v| {
        v["generation"] = json!("5")
    });
    variant("manifest-read/refuse-negative-generation", false, &|v| {
        v["generation"] = json!(-5)
    });
    variant("manifest-read/refuse-format-string", false, &|v| {
        v["format"] = json!("1")
    });
    variant("manifest-read/refuse-file-bytes-string", false, &|v| {
        v["files"]["wallet.sqlite"]["bytes"] = json!("8");
    });
    for (name, body, ok) in cases {
        let got = serde_json::from_value::<Manifest>(body.clone());
        let output = match got {
            Ok(m) => {
                assert!(ok, "{name}");
                json!({"valid": true, "json": serde_json::to_value(&m).unwrap()})
            }
            Err(_) => {
                assert!(!ok, "{name}");
                json!({"valid": false})
            }
        };
        f.vector(name, MANIFEST, json!({"body": body}), output);
    }
}

#[allow(clippy::type_complexity)]
fn detached(f: &mut File) {
    let id = "ef".repeat(32);
    let cases: [(&str, &str, &[u8; 32], &str, u8, usize); 3] = [
        (
            "detached/contract-64k",
            "contracts",
            &ALICE,
            "regtest",
            0xab,
            65_536,
        ),
        (
            "detached/recovery-100000",
            "contract_recoveries",
            &ALICE,
            "regtest",
            0x01,
            100_000,
        ),
        (
            "detached/bob-bitcoin-64k",
            "contracts",
            &BOB,
            "bitcoin",
            0xcd,
            65_536,
        ),
    ];
    for (name, table, seed, network, fill, length) in cases {
        let keys = Keys::of(seed, network);
        let state = vec![fill; length];
        let d = Detached {
            table: table.into(),
            id: id.clone(),
            sha256: h(&sha(&state)),
            bytes: length as u64,
        };
        let sealed = keys.seal_with(BLOB, 0, [0; 4], nonce(8), &state).unwrap();
        let opened = keys.open(&sealed).unwrap();
        assert_eq!((opened.kind, opened.plain), (BLOB, state));
        f.vector(
            name,
            DETACHED,
            json!({"seed": h(seed), "network": network, "table": table, "id": id,
                "nonce": h(&nonce(8)), "state": {"fill": h(&[fill]), "length": length}}),
            json!({"entry": serde_json::to_value(&d).unwrap(),
                "blob": keys.blob_name(&sha(&vec![fill; length])),
                "sealed_length": sealed.len(), "sealed_sha256": h(&sha(&sealed))}),
        );
    }
}

fn unpack_case(
    f: &mut File,
    name: &str,
    (seed, network): (&[u8; 32], &str),
    sealed: &[u8],
    most: u64,
    ok: bool,
) {
    let output = match unpack(&Keys::of(seed, network), sealed, network, most) {
        Ok(u) => {
            assert!(ok, "{name} unpacked");
            let files: serde_json::Map<String, Value> = u
                .files
                .iter()
                .map(|(n, b)| (n.clone(), json!(h(b))))
                .collect();
            json!({"valid": true, "manifest": serde_json::to_value(&u.manifest).unwrap(),
                "files": files})
        }
        Err(e) => {
            assert!(!ok, "{name} refused: {e:#}");
            json!({"valid": false})
        }
    };
    f.vector(
        name,
        RESTORE,
        json!({"seed": h(seed), "network": network, "sealed": h(sealed),
            "most_unpacked": most.to_string()}),
        output,
    );
}

/// A snapshot made of `entries` as they are, sealed under generation 5.
fn hand(f: &mut File, name: &str, entries: &[Entry], generation: u64, ok: bool) {
    let keys = Keys::of(&ALICE, "regtest");
    let sealed = sealed_tar(f, name, &keys, SNAPSHOT, generation, &raw_tar(entries));
    unpack_case(f, name, (&ALICE, "regtest"), &sealed, MOST_UNPACKED, ok);
}

fn restoring(f: &mut File) {
    let id = "ab".repeat(32);
    let keys = Keys::of(&ALICE, "regtest");
    let database = b"SQLite format 3\0licash".to_vec();

    let packed = |f: &File, name: &str, files: &[(String, Vec<u8>)], detached: Vec<Detached>| {
        let plain = pack(files, "regtest", 5, 1_700_000_000, detached).unwrap();
        sealed_tar(f, name, &keys, SNAPSHOT, 5, &gunzip(&plain).unwrap())
    };

    let minimal = vec![file("wallet.sqlite", &database)];
    let sealed = packed(f, "unpack/minimal", &minimal, Vec::new());
    unpack_case(
        f,
        "unpack/minimal",
        (&ALICE, "regtest"),
        &sealed,
        MOST_UNPACKED,
        true,
    );
    let minimal_sealed = sealed;

    let every = vec![
        file("wallet.sqlite", &database),
        file("app.json", br#"{"birthday":1700000000}"#),
        file("contacts.json", b"[]"),
        file("contracts-change", b"1"),
        file(&format!("contracts/{id}/state"), b"state"),
        file(&format!("contracts/{id}/meta.json"), b"{}"),
    ];
    let sealed = packed(f, "unpack/every-file", &every, Vec::new());
    unpack_case(
        f,
        "unpack/every-file",
        (&ALICE, "regtest"),
        &sealed,
        MOST_UNPACKED,
        true,
    );

    let empty_database = vec![file("wallet.sqlite", b"")];
    let sealed = packed(f, "unpack/empty-database", &empty_database, Vec::new());
    unpack_case(
        f,
        "unpack/empty-database",
        (&ALICE, "regtest"),
        &sealed,
        MOST_UNPACKED,
        true,
    );

    let detached = vec![Detached {
        table: "contracts".into(),
        id: id.clone(),
        sha256: h(&sha(b"large state")),
        bytes: 11,
    }];
    let sealed = packed(f, "unpack/detached-not-restored", &minimal, detached);
    unpack_case(
        f,
        "unpack/detached-not-restored",
        (&ALICE, "regtest"),
        &sealed,
        MOST_UNPACKED,
        true,
    );

    let db: &[u8] = &database;
    let good = manifest_of(&[("wallet.sqlite", db)], "regtest", 5);
    hand(
        f,
        "unpack/manifest-first",
        &[man(&good), reg("wallet.sqlite", db)],
        5,
        true,
    );
    let padded = |len: usize| {
        let mut text = serde_json::to_vec(&good).unwrap();
        text.resize(len, b' ');
        reg("manifest.json", &text)
    };
    hand(
        f,
        "unpack/manifest-4-mib",
        &[reg("wallet.sqlite", db), padded(4 << 20)],
        5,
        true,
    );
    hand(
        f,
        "unpack/refuse-manifest-over-4-mib",
        &[reg("wallet.sqlite", db), padded((4 << 20) + 1)],
        5,
        false,
    );

    let base = || vec![reg("wallet.sqlite", db)];
    let with = |extra: Entry, manifest: &Value| {
        let mut e = base();
        e.push(extra);
        e.push(man(manifest));
        e
    };
    let listing = |names: &[(&str, &[u8])]| manifest_of(names, "regtest", 5);

    unpack_case(
        f,
        "unpack/refuse-another-wallet",
        (&BOB, "regtest"),
        &minimal_sealed,
        MOST_UNPACKED,
        false,
    );
    unpack_case(
        f,
        "unpack/refuse-another-network",
        (&ALICE, "signet"),
        &minimal_sealed,
        MOST_UNPACKED,
        false,
    );
    unpack_case(
        f,
        "unpack/refuse-over-most",
        (&ALICE, "regtest"),
        &minimal_sealed,
        4,
        false,
    );
    let mut flipped = minimal_sealed.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    unpack_case(
        f,
        "unpack/refuse-tag-flipped",
        (&ALICE, "regtest"),
        &flipped,
        MOST_UNPACKED,
        false,
    );
    let cut = &minimal_sealed[..minimal_sealed.len() - 1];
    unpack_case(
        f,
        "unpack/refuse-cut-one-byte",
        (&ALICE, "regtest"),
        cut,
        MOST_UNPACKED,
        false,
    );

    let blob_sealed = sealed_tar(
        f,
        "unpack/refuse-blob-kind",
        &keys,
        BLOB,
        5,
        &raw_tar(&[reg("wallet.sqlite", db), man(&good)]),
    );
    unpack_case(
        f,
        "unpack/refuse-blob-kind",
        (&ALICE, "regtest"),
        &blob_sealed,
        MOST_UNPACKED,
        false,
    );
    let not_gzip = keys
        .seal_with(SNAPSHOT, 5, WRITER, nonce(7), b"not a gzip")
        .unwrap();
    unpack_case(
        f,
        "unpack/refuse-not-gzip",
        (&ALICE, "regtest"),
        &not_gzip,
        MOST_UNPACKED,
        false,
    );

    hand(f, "unpack/refuse-empty-archive", &[], 5, false);
    hand(f, "unpack/refuse-no-manifest", &base(), 5, false);
    hand(
        f,
        "unpack/refuse-two-manifests",
        &[reg("wallet.sqlite", db), man(&good), man(&good)],
        5,
        false,
    );
    let no_db = listing(&[("contacts.json", b"[]")]);
    hand(
        f,
        "unpack/refuse-no-database",
        &[reg("contacts.json", b"[]"), man(&no_db)],
        5,
        false,
    );
    hand(
        f,
        "unpack/refuse-generation-differs",
        &[reg("wallet.sqlite", db), man(&good)],
        6,
        false,
    );

    let mut link = reg("wallet.sqlite", b"");
    link.1 = b'2';
    hand(
        f,
        "unpack/refuse-symlink",
        &[link, man(&listing(&[("wallet.sqlite", b"")]))],
        5,
        false,
    );
    let mut folder = reg("contracts/", b"");
    folder.1 = b'5';
    hand(
        f,
        "unpack/refuse-directory",
        &[reg("wallet.sqlite", db), folder, man(&good)],
        5,
        false,
    );

    let unlisted = reg("app.json", b"{}");
    hand(
        f,
        "unpack/refuse-unlisted-file",
        &with(unlisted, &good),
        5,
        false,
    );
    let missing = listing(&[("wallet.sqlite", db), ("contacts.json", b"[]")]);
    hand(
        f,
        "unpack/refuse-listed-missing",
        &[reg("wallet.sqlite", db), man(&missing)],
        5,
        false,
    );
    let mut wrong_sha = good.clone();
    wrong_sha["files"]["wallet.sqlite"]["sha256"] = json!("00".repeat(32));
    hand(
        f,
        "unpack/refuse-listed-sha256",
        &[reg("wallet.sqlite", db), man(&wrong_sha)],
        5,
        false,
    );
    let mut wrong_bytes = good.clone();
    wrong_bytes["files"]["wallet.sqlite"]["bytes"] = json!(db.len() + 1);
    hand(
        f,
        "unpack/refuse-listed-bytes",
        &[reg("wallet.sqlite", db), man(&wrong_bytes)],
        5,
        false,
    );
    hand(
        f,
        "unpack/refuse-duplicate-file",
        &[
            reg("wallet.sqlite", db),
            reg("wallet.sqlite", db),
            man(&good),
        ],
        5,
        false,
    );

    let both = listing(&[("wallet.sqlite", db), ("app.json", b"{")]);
    hand(
        f,
        "unpack/refuse-app-json-unreadable",
        &[reg("wallet.sqlite", db), reg("app.json", b"{"), man(&both)],
        5,
        false,
    );
    let both = listing(&[("wallet.sqlite", db), ("contacts.json", b"[1,")]);
    hand(
        f,
        "unpack/refuse-contacts-json-unreadable",
        &[
            reg("wallet.sqlite", db),
            reg("contacts.json", b"[1,"),
            man(&both),
        ],
        5,
        false,
    );

    let odd: [(&str, String); 6] = [
        ("unpack/refuse-path-unknown", "notes.txt".into()),
        ("unpack/refuse-path-parent", "../wallet.sqlite".into()),
        ("unpack/refuse-path-absolute", "/app.json".into()),
        (
            "unpack/refuse-path-contract-id-short",
            format!("contracts/{}/state", &id[..62]),
        ),
        (
            "unpack/refuse-path-contract-new",
            format!("contracts/{id}/state.new"),
        ),
        (
            "unpack/refuse-path-contract-deep",
            format!("contracts/{id}/a/b"),
        ),
    ];
    for (name, path) in odd {
        let named = listing(&[("wallet.sqlite", db), (path.as_str(), b"x")]);
        hand(
            f,
            name,
            &[reg("wallet.sqlite", db), reg(&path, b"x"), man(&named)],
            5,
            false,
        );
    }

    let mut unknown = good.clone();
    unknown["extra"] = json!(true);
    hand(
        f,
        "unpack/refuse-manifest-unknown-field",
        &[reg("wallet.sqlite", db), man(&unknown)],
        5,
        false,
    );
    for (name, key, value) in [
        (
            "unpack/refuse-manifest-kind",
            "kind",
            json!("licash-state-bundle"),
        ),
        ("unpack/refuse-manifest-format", "format", json!(2)),
        ("unpack/refuse-manifest-network", "network", json!("signet")),
    ] {
        let mut m = good.clone();
        m[key] = value;
        hand(f, name, &[reg("wallet.sqlite", db), man(&m)], 5, false);
    }
}
