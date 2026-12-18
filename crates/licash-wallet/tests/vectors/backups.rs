//! `17-backups.json`: chapter 17, `docs/spec/17-backups.md`.

use crate::harness::File;
use bitcoin::hashes::{sha256, Hash};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    Key, XChaCha20Poly1305, XNonce,
};
use hex::encode as h;
use licash::{
    address::{Address, OwnerKeys},
    crypto::tagged_hash,
    spend::ChainProfile,
};
use licash_api::{
    backups::{self, Kept, Payment, Put, Stored, Terms, OBJECT},
    Hex, Release,
};
use licash_wallet::{open_backup, BackupOutcome, BackupRecord, BackupView, HubId, Msat, Wallet};
use minicbor::Encoder;
use serde_json::{json, Value};
use std::collections::HashSet;

#[path = "../net/mod.rs"]
#[allow(dead_code, unused_imports)]
mod net;
use net::{Link, Net, HUB};

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const DAY: u64 = 86_400;
const D: u64 = 20_000;
const MADE_AT: u64 = 1_800_000_000;
const CHUNK: usize = 32_710;
const PLAIN: usize = 32_728;
const MAGIC: [u8; 4] = *b"LCK1";

fn seed_a() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn profile(name: &str) -> ChainProfile {
    ChainProfile::ALL
        .into_iter()
        .find(|n| n.name() == name)
        .unwrap()
}

fn hub_address() -> Address {
    OwnerKeys::from_seed(&seed_a()).unwrap().address()
}

struct Keys {
    seal: [u8; 32],
    id: [u8; 32],
}

fn keys(seed: &[u8; 32], network: &str) -> Keys {
    let parts: [&[u8]; 2] = [seed, network.as_bytes()];
    Keys {
        seal: tagged_hash("licash/checkpoint/key", &parts),
        id: tagged_hash("licash/checkpoint/id", &parts),
    }
}

fn id_of(tag: &str, keys: &Keys, hub: &HubId, at: (u32, u8, u8)) -> [u8; 32] {
    let (day, slot, part) = at;
    tagged_hash(
        tag,
        &[&keys.id, &hub.0, &day.to_be_bytes(), &[slot], &[part]],
    )
}

fn object_id(keys: &Keys, hub: &HubId, at: (u32, u8, u8)) -> [u8; 32] {
    id_of("licash/checkpoint/object", keys, hub, at)
}

fn record_id(keys: &Keys, hub: &HubId, at: (u32, u8, u8)) -> [u8; 32] {
    id_of("licash/checkpoint/record", keys, hub, at)
}

fn cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(Key::from_slice(key))
}

/// The plaintext of `object` sealed under `key` for `id`, if it opens.
fn decrypt(key: &[u8; 32], id: &[u8; 32], object: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = object.split_at(24);
    cipher(key)
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: sealed,
                aad: id,
            },
        )
        .ok()
}

/// An object made by the chapter's layout, with the faults a refusal needs.
#[derive(Clone)]
struct Recipe {
    seed: [u8; 32],
    network: &'static str,
    id: [u8; 32],
    sealed_id: Option<[u8; 32]>,
    sealed_seed: Option<[u8; 32]>,
    nonce: [u8; 24],
    magic: [u8; 4],
    made_at: u64,
    part: u8,
    parts: u8,
    length: Option<u32>,
    chunk: Vec<u8>,
    padding: u8,
    xor_at: Option<usize>,
    drop_last: bool,
    append: bool,
}

impl Recipe {
    fn new(chunk: Vec<u8>) -> Self {
        let hub = HubId::of(&hub_address());
        Recipe {
            seed: ALICE,
            network: "bitcoin",
            id: object_id(&keys(&ALICE, "bitcoin"), &hub, (20_833, 0, 0)),
            sealed_id: None,
            sealed_seed: None,
            nonce: [0x24; 24],
            magic: MAGIC,
            made_at: MADE_AT,
            part: 0,
            parts: 1,
            length: None,
            chunk,
            padding: 0,
            xor_at: None,
            drop_last: false,
            append: false,
        }
    }

    fn length(&self) -> u32 {
        self.length.unwrap_or(self.chunk.len() as u32)
    }

    fn input(&self) -> Value {
        let mut v = json!({
            "chunk": h(&self.chunk), "id": h(self.id), "length": self.length(),
            "made_at": self.made_at, "magic": h(self.magic), "network": self.network,
            "nonce": h(self.nonce), "padding_byte": h([self.padding]),
            "part": self.part, "parts": self.parts, "seed": h(self.seed),
        });
        if let Some(id) = self.sealed_id {
            v["sealed_id"] = json!(h(id));
        }
        if let Some(seed) = self.sealed_seed {
            v["sealed_seed"] = json!(h(seed));
        }
        if let Some(at) = self.xor_at {
            v["xor_at"] = json!(at);
        }
        if self.drop_last {
            v["drop_last_byte"] = json!(true);
        }
        if self.append {
            v["append_zero_byte"] = json!(true);
        }
        v
    }

    fn object(&self) -> Vec<u8> {
        let mut plain = vec![self.padding; PLAIN];
        plain[..4].copy_from_slice(&self.magic);
        plain[4..12].copy_from_slice(&self.made_at.to_be_bytes());
        plain[12] = self.part;
        plain[13] = self.parts;
        plain[14..18].copy_from_slice(&self.length().to_be_bytes());
        plain[18..18 + self.chunk.len()].copy_from_slice(&self.chunk);
        let sealed_id = self.sealed_id.unwrap_or(self.id);
        let sealed_seed = self.sealed_seed.unwrap_or(self.seed);
        let sealed = cipher(&keys(&sealed_seed, self.network).seal)
            .encrypt(
                XNonce::from_slice(&self.nonce),
                Payload {
                    msg: &plain,
                    aad: &sealed_id,
                },
            )
            .unwrap();
        let mut object = self.nonce.to_vec();
        object.extend(sealed);
        if let Some(at) = self.xor_at {
            object[at] ^= 1;
        }
        if self.drop_last {
            object.pop();
        }
        if self.append {
            object.push(0);
        }
        object
    }

    fn opened(&self, object: &[u8]) -> Result<BackupView, licash_wallet::Error> {
        open_backup(
            &self.seed,
            profile(self.network),
            &[(self.id, object.to_vec())],
        )
    }
}

struct HubDoc {
    urls: Vec<String>,
    address: Vec<u8>,
    trusted: bool,
    inbox_after: Option<u64>,
    deposit_next: Option<u64>,
}

#[derive(Clone)]
struct NoteDoc {
    items: u64,
    keyset: u64,
    id: Vec<u8>,
    amount: u64,
    blinding: Vec<u8>,
    issuance: Vec<u8>,
    proposal: Vec<u8>,
    ephemeral: Vec<u8>,
    branch: u64,
    position: u64,
    known: bool,
    owner: Option<u64>,
    claim: Option<Vec<u8>>,
}

#[derive(Clone)]
struct RecDoc {
    key: Vec<u8>,
    digest: Vec<u8>,
    len: u64,
    parts: u64,
    status: Vec<u8>,
    locations: Vec<(Vec<u8>, u64, u64, i64)>,
}

struct Doc {
    format: u64,
    declared: u64,
    indefinite: bool,
    trailing: bool,
    network: &'static str,
    made_at: u64,
    hubs: Vec<HubDoc>,
    keysets: Vec<(u64, Vec<u8>)>,
    notes: Vec<NoteDoc>,
    owners_next: u64,
    codes: Vec<(u64, String)>,
    records: Vec<RecDoc>,
}

fn fill(n: usize, b: u8) -> Vec<u8> {
    (0..n).map(|i| b.wrapping_add(i as u8)).collect()
}

fn note(keyset: u64) -> NoteDoc {
    NoteDoc {
        items: 12,
        keyset,
        id: fill(64, 0x10),
        amount: 21_000,
        blinding: fill(32, 0x50),
        issuance: fill(40, 0x70),
        proposal: fill(32, 0x90),
        ephemeral: fill(33, 0xb0),
        branch: 0,
        position: 0,
        known: true,
        owner: None,
        claim: None,
    }
}

fn record() -> RecDoc {
    RecDoc {
        key: vec![5; 32],
        digest: fill(32, 0xd0),
        len: 40_000,
        parts: 2,
        status: b"open".to_vec(),
        locations: vec![(hub_address().to_bytes().to_vec(), 20_833, 0, 1_807_776_000)],
    }
}

fn hub_doc() -> HubDoc {
    HubDoc {
        urls: vec!["https://hub.example.com".into()],
        address: hub_address().to_bytes().to_vec(),
        trusted: true,
        inbox_after: Some(42),
        deposit_next: Some(3),
    }
}

fn minimal() -> Doc {
    Doc {
        format: 2,
        declared: 9,
        indefinite: false,
        trailing: false,
        network: "bitcoin",
        made_at: MADE_AT,
        hubs: Vec::new(),
        keysets: Vec::new(),
        notes: Vec::new(),
        owners_next: 0,
        codes: Vec::new(),
        records: Vec::new(),
    }
}

fn with_note() -> Doc {
    Doc {
        hubs: vec![hub_doc()],
        keysets: vec![(0, fill(206, 0x30))],
        notes: vec![note(0)],
        ..minimal()
    }
}

fn full() -> Doc {
    let second = HubDoc {
        urls: Vec::new(),
        address: fill(99, 0x40),
        trusted: false,
        inbox_after: None,
        deposit_next: None,
    };
    let claimed = NoteDoc {
        keyset: 1,
        amount: 5_000_000,
        branch: 1,
        position: 3,
        known: false,
        owner: Some(7),
        claim: Some(fill(32, 0xc0)),
        ..note(1)
    };
    Doc {
        hubs: vec![hub_doc(), second],
        keysets: vec![(0, fill(206, 0x30)), (1, fill(206, 0x31))],
        notes: vec![note(0), claimed],
        owners_next: 8,
        codes: vec![(1, "Shop".into()), (2, "Tips".into())],
        records: vec![record()],
        ..minimal()
    }
}

type EncError = minicbor::encode::Error<std::convert::Infallible>;

fn opt(e: &mut Encoder<Vec<u8>>, v: Option<u64>) -> Result<(), EncError> {
    match v {
        Some(v) => e.u64(v)?,
        None => e.null()?,
    };
    Ok(())
}

fn encode(d: &Doc) -> Result<Vec<u8>, EncError> {
    let mut e = Encoder::new(Vec::new());
    if d.indefinite {
        e.begin_array()?;
    } else {
        e.array(d.declared)?;
    }
    e.u64(d.format)?.str(d.network)?.u64(d.made_at)?;
    e.array(d.hubs.len() as u64)?;
    for hub in &d.hubs {
        e.array(5)?.array(hub.urls.len() as u64)?;
        for url in &hub.urls {
            e.str(url)?;
        }
        e.bytes(&hub.address)?.bool(hub.trusted)?;
        opt(&mut e, hub.inbox_after)?;
        opt(&mut e, hub.deposit_next)?;
    }
    e.array(d.keysets.len() as u64)?;
    for (hub, bytes) in &d.keysets {
        e.array(2)?.u64(*hub)?.bytes(bytes)?;
    }
    e.array(d.notes.len() as u64)?;
    for n in &d.notes {
        e.array(n.items)?
            .u64(n.keyset)?
            .bytes(&n.id)?
            .u64(n.amount)?
            .bytes(&n.blinding)?
            .bytes(&n.issuance)?
            .bytes(&n.proposal)?
            .bytes(&n.ephemeral)?
            .u64(n.branch)?
            .u64(n.position)?
            .bool(n.known)?;
        opt(&mut e, n.owner)?;
        if n.items == 12 {
            match &n.claim {
                Some(by) => e.bytes(by)?,
                None => e.null()?,
            };
        }
    }
    e.u64(d.owners_next)?;
    e.array(d.codes.len() as u64)?;
    for (index, label) in &d.codes {
        e.array(2)?.u64(*index)?.str(label)?;
    }
    if d.format >= 2 {
        e.array(d.records.len() as u64)?;
        for r in &d.records {
            e.array(6)?
                .bytes(&r.key)?
                .bytes(&r.digest)?
                .u64(r.len)?
                .u64(r.parts)?
                .bytes(&r.status)?;
            e.array(r.locations.len() as u64)?;
            for (address, day, slot, until) in &r.locations {
                e.array(4)?
                    .bytes(address)?
                    .u64(*day)?
                    .u64(*slot)?
                    .i64(*until)?;
            }
        }
    }
    if d.indefinite {
        e.end()?;
    }
    Ok(e.into_writer())
}

fn document(d: &Doc) -> Vec<u8> {
    let mut bytes = encode(d).unwrap();
    if d.trailing {
        bytes.push(0);
    }
    bytes
}

fn view_json(view: &BackupView) -> Value {
    json!({
        "bytes": view.bytes,
        "claimed": view.claimed.iter().map(h).collect::<Vec<_>>(),
        "hubs": view.hubs,
        "inbox_after": view.inbox_after,
        "keysets": view.keysets,
        "notes": view.notes,
        "records": view.records.iter().map(|(key, status, locations)| json!({
            "key": h(key), "locations": locations, "status": h(status),
        })).collect::<Vec<_>>(),
        "valid": true,
    })
}

fn sha(bytes: &[u8]) -> String {
    h(sha256::Hash::hash(bytes).to_byte_array())
}

#[tokio::test]
async fn backups() {
    let mut f = File::new("17-backups", "17-backups.md");
    terms(&mut f);
    routes(&mut f);
    written_by_the_wallet().await;
    key_vectors(&mut f);
    sealed_objects(&mut f);
    let object = sealed_object_0(&mut f);
    bodies(&mut f, &object);
    checkpoints(&mut f);
    joining(&mut f);
    f.check();
}

fn terms(f: &mut File) {
    let section = "Terms";
    let cases = [
        ("default", 2_000u64, 7_776_000i64),
        ("custom", 5_000, 86_400),
        ("free-and-short", 0, 1),
    ];
    for (name, price, kept_for) in cases {
        let terms = Terms {
            price: Msat::from_msat(price),
            kept_for,
        };
        let body = serde_json::to_value(terms).unwrap();
        assert_eq!(
            serde_json::from_value::<Terms>(body.clone()).unwrap(),
            terms
        );
        f.vector(
            &format!("terms/{name}"),
            section,
            json!({ "kept_for_secs": kept_for, "price_msat": price.to_string() }),
            json!({ "body": body }),
        );
    }
    assert_eq!(
        serde_json::to_value(Terms::default()).unwrap(),
        json!({ "kept_for_secs": 7_776_000, "price_msat": 2_000 })
    );
    let refused = [
        ("missing-price", json!({ "kept_for_secs": 7_776_000 })),
        ("missing-kept-for", json!({ "price_msat": 2_000 })),
        (
            "negative-price",
            json!({ "kept_for_secs": 1, "price_msat": -1 }),
        ),
        (
            "price-as-text",
            json!({ "kept_for_secs": 1, "price_msat": "2000" }),
        ),
        (
            "kept-for-as-text",
            json!({ "kept_for_secs": "1", "price_msat": 2_000 }),
        ),
    ];
    for (name, body) in refused {
        assert!(
            serde_json::from_value::<Terms>(body.clone()).is_err(),
            "{name}"
        );
        f.vector(
            &format!("terms/refuse-{name}"),
            section,
            json!({ "body": body }),
            valid(false),
        );
    }
}

fn routes(f: &mut File) {
    let section = "Writing an object";
    let id: [u8; 32] = std::array::from_fn(|i| 0xa0 + i as u8);
    let path = backups::path(&id);
    assert_eq!(backups::id(&h(id)).unwrap(), id);
    f.vector(
        "route/path",
        section,
        json!({ "id": h(id) }),
        json!({ "path": path }),
    );
    let upper = h(id).to_uppercase();
    assert_eq!(backups::id(&upper).unwrap(), id);
    f.vector(
        "route/id-read-in-upper-case",
        section,
        json!({ "text": upper }),
        json!({ "id": h(id), "valid": true }),
    );
    let refused = [
        ("31-bytes", h(&id[..31])),
        ("33-bytes", format!("{}00", h(id))),
        ("empty", String::new()),
        ("odd-digit-count", h(id)[1..].to_string()),
        ("not-hexadecimal", format!("zz{}", &h(id)[2..])),
        ("0x-prefix", format!("0x{}", h(&id[..31]))),
    ];
    for (name, text) in refused {
        assert!(backups::id(&text).is_err(), "{name}");
        f.vector(
            &format!("route/refuse-id-{name}"),
            section,
            json!({ "text": text }),
            valid(false),
        );
    }
}

fn key_vectors(f: &mut File) {
    let hub = HubId::of(&hub_address());
    let section = "Keys and identifiers";
    let cases = [
        ("alice-bitcoin", ALICE, "bitcoin"),
        ("alice-regtest", ALICE, "regtest"),
        ("alice-signet", ALICE, "signet"),
        ("alice-mutinynet", ALICE, "mutinynet"),
        ("bob-bitcoin", BOB, "bitcoin"),
    ];
    for (name, seed, network) in cases {
        let k = keys(&seed, network);
        let mut r = Recipe::new(document(&minimal()));
        (r.seed, r.network) = (seed, network);
        r.opened(&r.object()).unwrap();
        f.vector(
            &format!("keys/{name}"),
            section,
            json!({ "network": network, "seed": h(seed) }),
            json!({ "id_key": h(k.id), "seal_key": h(k.seal) }),
        );
    }
    let k = keys(&ALICE, "bitcoin");
    let ids = [
        ("first", 20_833u32, 0u8, 0u8),
        ("next-day", 20_834, 0, 0),
        ("slot-1", 20_833, 1, 0),
        ("part-1", 20_833, 0, 1),
        ("part-15", 20_833, 0, 15),
        ("slot-31-part-255", 20_833, 31, 255),
        ("day-0", 0, 0, 0),
        ("day-largest", u32::MAX, 0, 0),
    ];
    for (name, day, slot, part) in ids {
        let at = (day, slot, part);
        f.vector(
            &format!("id/{name}"),
            section,
            json!({
                "day": day, "hub_address": h(hub_address().to_bytes()),
                "network": "bitcoin", "part": part, "seed": h(ALICE), "slot": slot,
            }),
            json!({
                "hub": h(hub.0), "id": h(object_id(&k, &hub, at)),
                "record_id": h(record_id(&k, &hub, at)),
            }),
        );
    }
    let other = HubId::of(&OwnerKeys::from_seed(&[0x11; 32]).unwrap().address());
    let at = (20_833, 0, 0);
    f.vector(
        "id/other-hub",
        section,
        json!({
            "day": at.0, "hub_address": h(OwnerKeys::from_seed(&[0x11; 32]).unwrap().address().to_bytes()),
            "network": "bitcoin", "part": at.2, "seed": h(ALICE), "slot": at.1,
        }),
        json!({
            "hub": h(other.0), "id": h(object_id(&k, &other, at)),
            "record_id": h(record_id(&k, &other, at)),
        }),
    );
    let signet = keys(&ALICE, "signet");
    f.vector(
        "id/other-network",
        section,
        json!({
            "day": at.0, "hub_address": h(hub_address().to_bytes()),
            "network": "signet", "part": at.2, "seed": h(ALICE), "slot": at.1,
        }),
        json!({
            "hub": h(hub.0), "id": h(object_id(&signet, &hub, at)),
            "record_id": h(record_id(&signet, &hub, at)),
        }),
    );
    for (name, secs) in [
        ("late-in-day-20000", D * DAY + DAY - 1),
        ("late-in-day-20001", (D + 1) * DAY + DAY - 1),
    ] {
        f.vector(
            &format!("day/{name}"),
            section,
            json!({ "unix_seconds": secs }),
            json!({ "day": secs / DAY }),
        );
    }
}

fn sealed_objects(f: &mut File) {
    let section = "The sealed object";
    let mut cases: Vec<(String, Recipe, bool)> = Vec::new();
    let mut add = |name: &str, r: Recipe, ok: bool| cases.push((name.to_string(), r, ok));
    let doc = document(&with_note());
    add("minimal", Recipe::new(document(&minimal())), true);
    add("with-a-note", Recipe::new(doc.clone()), true);
    add(
        "made-at-another-time",
        Recipe {
            made_at: 1_800_086_400,
            ..Recipe::new(doc.clone())
        },
        true,
    );
    add(
        "other-seed-and-network",
        Recipe {
            seed: BOB,
            network: "signet",
            id: [0x99; 32],
            ..Recipe::new(doc.clone())
        },
        true,
    );
    add(
        "padding-not-zero-is-not-checked",
        Recipe {
            padding: 1,
            ..Recipe::new(doc.clone())
        },
        true,
    );
    add(
        "refuse-sealed-for-another-id",
        Recipe {
            sealed_id: Some([0x55; 32]),
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-sealed-under-another-seed",
        Recipe {
            sealed_seed: Some(BOB),
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-magic-lck2",
        Recipe {
            magic: *b"LCK2",
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-length-32711",
        Recipe {
            length: Some(32_711),
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-nonce-altered",
        Recipe {
            xor_at: Some(0),
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-ciphertext-altered",
        Recipe {
            xor_at: Some(100),
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-tag-altered",
        Recipe {
            xor_at: Some(32_767),
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-one-byte-short",
        Recipe {
            drop_last: true,
            ..Recipe::new(doc.clone())
        },
        false,
    );
    add(
        "refuse-one-byte-long",
        Recipe {
            append: true,
            ..Recipe::new(doc.clone())
        },
        false,
    );
    for (name, r, ok) in cases {
        let object = r.object();
        assert_eq!(r.opened(&object).is_ok(), ok, "{name}");
        let output = match ok {
            false => valid(false),
            true => {
                let plain = decrypt(&keys(&r.seed, r.network).seal, &r.id, &object).unwrap();
                assert_eq!((object.len(), plain.len()), (OBJECT, PLAIN));
                let length = u32::from_be_bytes(plain[14..18].try_into().unwrap()) as usize;
                assert_eq!(r.opened(&object).unwrap().bytes, length);
                json!({
                    "chunk": h(&plain[18..18 + length]), "length": length,
                    "made_at": u64::from_be_bytes(plain[4..12].try_into().unwrap()),
                    "object_sha256": sha(&object), "part": plain[12], "parts": plain[13],
                    "tag": h(&object[OBJECT - 16..]), "valid": true,
                })
            }
        };
        f.vector(&format!("open/{name}"), section, r.input(), output);
    }
}

/// The object a reader opens in the bodies' vectors, given whole.
fn sealed_object_0(f: &mut File) -> Vec<u8> {
    let r = Recipe::new(document(&with_note()));
    let object = r.object();
    let plain = decrypt(&keys(&r.seed, r.network).seal, &r.id, &object).unwrap();
    let length = r.chunk.len();
    assert!(r.opened(&object).is_ok());
    f.vector(
        "object/object-0",
        "The sealed object",
        json!({
            "id": h(r.id), "network": r.network, "object": h(&object), "seed": h(r.seed),
        }),
        json!({
            "chunk": h(&plain[18..18 + length]), "length": length, "made_at": r.made_at,
            "part": 0, "parts": 1, "valid": true,
        }),
    );
    object
}

fn bodies(f: &mut File, object: &[u8]) {
    let release = Release {
        keyset: Hex(vec![0x11; 32]),
        signed: Hex(vec![0x22; 48]),
        witness: Hex(vec![0x33; 24]),
    };
    let put = Put {
        payment: Payment::Spend(release),
        object: Hex(object.to_vec()),
    };
    assert_eq!(put.object().unwrap(), object);
    let body = serde_json::to_value(&put).unwrap();
    assert_eq!(body["payment"]["spend"]["keyset"], h([0x11; 32]));
    f.vector(
        "put/body",
        "Writing an object",
        json!({
            "keyset": h([0x11; 32]), "object_of": "object/object-0",
            "signed": h([0x22; 48]), "witness": h([0x33; 24]),
        }),
        json!({ "body": body }),
    );
    let kept = Kept {
        kept_until: 1_807_776_000,
    };
    f.vector(
        "put/answer",
        "Writing an object",
        json!({ "kept_until": kept.kept_until }),
        json!({ "body": serde_json::to_value(kept).unwrap() }),
    );
    let stored = Stored {
        object: Hex(object.to_vec()),
        kept_until: 1_807_776_000,
    };
    f.vector(
        "get/answer",
        "Reading an object",
        json!({ "kept_until": stored.kept_until, "object_of": "object/object-0" }),
        json!({ "body": serde_json::to_value(&stored).unwrap() }),
    );

    let release =
        json!({ "keyset": h([0x11; 32]), "signed": h([0x22; 48]), "witness": h([0x33; 24]) });
    let one = h([0x44]);
    let refused = [
        (
            "payment-with-two-keys",
            json!({ "object": one, "payment": { "other": {}, "spend": release } }),
        ),
        (
            "payment-with-no-key",
            json!({ "object": one, "payment": {} }),
        ),
        (
            "payment-of-another-kind",
            json!({ "object": one, "payment": { "lightning": release } }),
        ),
        ("missing-payment", json!({ "object": one })),
        ("missing-object", json!({ "payment": { "spend": release } })),
        (
            "object-not-hexadecimal",
            json!({ "object": "zz", "payment": { "spend": release } }),
        ),
        (
            "release-without-witness",
            json!({ "object": one, "payment": { "spend": { "keyset": h([0x11; 32]), "signed": h([0x22; 48]) } } }),
        ),
        (
            "object-of-one-byte",
            json!({ "object": one, "payment": { "spend": release } }),
        ),
        (
            "object-empty",
            json!({ "object": "", "payment": { "spend": release } }),
        ),
    ];
    for (name, body) in refused {
        let refuses =
            serde_json::from_value::<Put>(body.clone()).map_or(true, |p| p.object().is_err());
        assert!(refuses, "{name}");
        f.vector(
            &format!("put/refuse-{name}"),
            "Writing an object",
            json!({ "body": body }),
            valid(false),
        );
    }
    for (name, body) in [
        ("missing-kept-until", json!({})),
        ("kept-until-as-text", json!({ "kept_until": "1" })),
    ] {
        assert!(
            serde_json::from_value::<Kept>(body.clone()).is_err(),
            "{name}"
        );
        f.vector(
            &format!("put/refuse-answer-{name}"),
            "Writing an object",
            json!({ "body": body }),
            valid(false),
        );
    }
}

fn view_of(bytes: &[u8]) -> Result<BackupView, licash_wallet::Error> {
    Recipe::new(bytes.to_vec()).opened(&Recipe::new(bytes.to_vec()).object())
}

fn checkpoints(f: &mut File) {
    let section = "What is backed up";
    let mut cases: Vec<(String, Doc, bool)> = Vec::new();
    let mut add = |name: &str, d: Doc, ok: bool| cases.push((name.to_string(), d, ok));
    add("minimal", minimal(), true);
    add("one-hub-one-note", with_note(), true);
    add("full", full(), true);
    add(
        "format-1-header-says-7",
        Doc {
            format: 1,
            declared: 7,
            notes: vec![NoteDoc {
                items: 11,
                ..note(0)
            }],
            hubs: vec![hub_doc()],
            keysets: vec![(0, fill(206, 0x30))],
            ..minimal()
        },
        true,
    );
    add(
        "owner-largest-u32",
        Doc {
            notes: vec![NoteDoc {
                owner: Some(u64::from(u32::MAX)),
                ..note(0)
            }],
            ..with_note()
        },
        true,
    );
    add(
        "record-of-64-parts-and-4096-status",
        Doc {
            records: vec![RecDoc {
                parts: 64,
                status: vec![7; 4096],
                locations: Vec::new(),
                ..record()
            }],
            ..minimal()
        },
        true,
    );
    add(
        "record-with-two-locations",
        Doc {
            records: vec![RecDoc {
                locations: vec![
                    (fill(99, 0x40), 20_833, 0, 1_807_776_000),
                    (fill(99, 0x41), 20_834, 3, -1),
                ],
                ..record()
            }],
            ..minimal()
        },
        true,
    );
    add(
        "refuse-format-3",
        Doc {
            format: 3,
            ..minimal()
        },
        false,
    );
    add(
        "refuse-format-1-with-9-items",
        Doc {
            format: 1,
            ..minimal()
        },
        false,
    );
    add(
        "refuse-array-of-8",
        Doc {
            declared: 8,
            ..minimal()
        },
        false,
    );
    add(
        "refuse-array-of-10",
        Doc {
            declared: 10,
            ..minimal()
        },
        false,
    );
    add(
        "refuse-indefinite-length-array",
        Doc {
            indefinite: true,
            ..minimal()
        },
        false,
    );
    add(
        "refuse-bytes-after-the-document",
        Doc {
            trailing: true,
            ..minimal()
        },
        false,
    );
    add(
        "refuse-note-keyset-not-listed",
        Doc {
            notes: vec![note(1)],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-keyset-hub-not-listed",
        Doc {
            keysets: vec![(1, fill(206, 0x30))],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-note-of-11-items-in-format-2",
        Doc {
            notes: vec![NoteDoc {
                items: 11,
                ..note(0)
            }],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-claim-of-31-bytes",
        Doc {
            notes: vec![NoteDoc {
                claim: Some(vec![9; 31]),
                ..note(0)
            }],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-owner-above-u32",
        Doc {
            notes: vec![NoteDoc {
                owner: Some(1 << 32),
                ..note(0)
            }],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-branch-above-u8",
        Doc {
            notes: vec![NoteDoc {
                branch: 256,
                ..note(0)
            }],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-position-above-u32",
        Doc {
            notes: vec![NoteDoc {
                position: 1 << 32,
                ..note(0)
            }],
            ..with_note()
        },
        false,
    );
    add(
        "refuse-record-key-of-31-bytes",
        Doc {
            records: vec![RecDoc {
                key: vec![5; 31],
                ..record()
            }],
            ..minimal()
        },
        false,
    );
    add(
        "refuse-record-digest-of-31-bytes",
        Doc {
            records: vec![RecDoc {
                digest: vec![5; 31],
                ..record()
            }],
            ..minimal()
        },
        false,
    );
    add(
        "refuse-record-of-0-parts",
        Doc {
            records: vec![RecDoc {
                parts: 0,
                ..record()
            }],
            ..minimal()
        },
        false,
    );
    add(
        "refuse-record-of-65-parts",
        Doc {
            records: vec![RecDoc {
                parts: 65,
                ..record()
            }],
            ..minimal()
        },
        false,
    );
    add(
        "refuse-record-status-of-4097-bytes",
        Doc {
            records: vec![RecDoc {
                status: vec![7; 4097],
                ..record()
            }],
            ..minimal()
        },
        false,
    );
    add(
        "refuse-location-slot-above-u8",
        Doc {
            records: vec![RecDoc {
                locations: vec![(fill(99, 0x40), 20_833, 256, 0)],
                ..record()
            }],
            ..minimal()
        },
        false,
    );
    for (name, d, ok) in cases {
        let bytes = document(&d);
        let result = view_of(&bytes);
        assert_eq!(result.is_ok(), ok, "{name}");
        let output = match &result {
            Ok(view) => {
                assert_eq!(view.bytes, bytes.len());
                view_json(view)
            }
            Err(_) => valid(false),
        };
        f.vector(
            &format!("checkpoint/{name}"),
            section,
            json!({ "document": h(&bytes) }),
            output,
        );
    }
    let empty = view_of(&[]);
    assert!(empty.is_err());
    f.vector(
        "checkpoint/refuse-empty-document",
        section,
        json!({ "document": "" }),
        valid(false),
    );
}

fn joining(f: &mut File) {
    let section = "Restoring";
    let bytes = document(&full());
    let hub = HubId::of(&hub_address());
    let k = keys(&ALICE, "bitcoin");
    let (a, rest) = bytes.split_at(100);
    let (b, c) = rest.split_at(200);
    let part = |i: u8, parts: u8, made_at: u64, chunk: &[u8]| {
        let mut r = Recipe::new(chunk.to_vec());
        r.id = object_id(&k, &hub, (20_833, 0, i));
        r.nonce = [0x30 + i; 24];
        (r.part, r.parts, r.made_at) = (i, parts, made_at);
        r
    };
    let two = [part(0, 2, MADE_AT, a), part(1, 2, MADE_AT, &bytes[100..])];
    let three = [
        part(0, 3, MADE_AT, a),
        part(1, 3, MADE_AT, b),
        part(2, 3, MADE_AT, c),
    ];
    let with_empty = [
        part(0, 3, MADE_AT, a),
        part(1, 3, MADE_AT, &[]),
        part(2, 3, MADE_AT, &bytes[100..]),
    ];
    let mut cases: Vec<(&str, Vec<Recipe>, bool)> = vec![
        ("two-parts", two.to_vec(), true),
        (
            "two-parts-given-in-reverse-order",
            vec![two[1].clone(), two[0].clone()],
            true,
        ),
        (
            "three-parts-given-out-of-order",
            vec![three[2].clone(), three[0].clone(), three[1].clone()],
            true,
        ),
        ("part-with-no-bytes", with_empty.to_vec(), true),
        (
            "refuse-made-at-differs",
            vec![two[0].clone(), part(1, 2, MADE_AT + 1, &bytes[100..])],
            false,
        ),
        (
            "refuse-parts-differs",
            vec![two[0].clone(), part(1, 3, MADE_AT, &bytes[100..])],
            false,
        ),
        ("refuse-part-missing", vec![two[0].clone()], false),
        ("refuse-first-part-missing", vec![two[1].clone()], false),
        (
            "refuse-same-part-twice",
            vec![two[0].clone(), part(0, 2, MADE_AT, &bytes[100..])],
            false,
        ),
        (
            "refuse-part-index-skipped",
            vec![three[0].clone(), three[2].clone()],
            false,
        ),
        (
            "refuse-more-objects-than-parts",
            vec![two[0].clone(), two[1].clone(), part(2, 2, MADE_AT, &[])],
            false,
        ),
        ("refuse-parts-0", vec![part(0, 0, MADE_AT, &bytes)], false),
    ];
    cases.push(("one-part", vec![part(0, 1, MADE_AT, &bytes)], true));
    for (name, rs, ok) in cases {
        let pairs: Vec<([u8; 32], Vec<u8>)> = rs.iter().map(|r| (r.id, r.object())).collect();
        let result = open_backup(&ALICE, profile("bitcoin"), &pairs);
        assert_eq!(result.is_ok(), ok, "{name}");
        let output = match &result {
            Ok(view) => {
                assert_eq!(view.bytes, bytes.len());
                view_json(view)
            }
            Err(_) => valid(false),
        };
        let objects: Vec<Value> = rs
            .iter()
            .map(|r| {
                json!({
                    "chunk": h(&r.chunk), "id": h(r.id), "made_at": r.made_at,
                    "nonce": h(r.nonce), "part": r.part, "parts": r.parts,
                })
            })
            .collect();
        f.vector(
            &format!("join/{name}"),
            section,
            json!({ "network": "bitcoin", "objects": objects, "seed": h(ALICE) }),
            output,
        );
    }
}

const FEE: licash_api::SpendFee = licash_api::SpendFee {
    base: Msat::sats(2),
};

fn late(day: u64) -> u64 {
    day * DAY + DAY - 1
}

fn content(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(1))
        .collect()
}

/// A real wallet's objects at a hub are what the chapter's formulas give: the
/// ids, the seal key and the layout, the checkpoint's record, and each part of
/// a record's body.
async fn written_by_the_wallet() {
    let net = Net::new();
    net.start(HUB, FEE);
    let terms = Terms {
        price: Msat::sats(2),
        ..Terms::default()
    };
    net.keep_backups(HUB, terms, (D * DAY) as i64);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &ALICE,
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    for i in 0..3 {
        let payment = net.pay(HUB, &wallet.address(), 3000 + i);
        wallet.receive(&payment).unwrap();
    }
    let body = content(40_000);
    wallet
        .set_backup_records(vec![BackupRecord {
            key: [5; 32],
            body: body.clone(),
            status: b"open".to_vec(),
            urgent: false,
        }])
        .unwrap();
    let round = wallet.backup_round(late(D)).await.unwrap();
    assert!(
        matches!(round.hubs[0].1, BackupOutcome::Wrote { .. }),
        "{round:?}"
    );

    let info = wallet.hubs().unwrap()[0].1.clone();
    let hub = HubId::of(&info.address);
    let k = keys(&ALICE, "regtest");
    let stored = |net: &Net| -> Vec<([u8; 32], Vec<u8>)> {
        net.backups(HUB)
            .lock()
            .unwrap()
            .objects
            .iter()
            .map(|(id, o)| (*id, o.body.clone()))
            .collect()
    };
    let objects = stored(&net);
    let day = D as u32;
    let expected: HashSet<[u8; 32]> = [
        object_id(&k, &hub, (day, 0, 0)),
        record_id(&k, &hub, (day, 0, 0)),
        record_id(&k, &hub, (day, 0, 1)),
    ]
    .into();
    assert_eq!(
        objects.iter().map(|(id, _)| *id).collect::<HashSet<_>>(),
        expected
    );
    let plain_of = |id: &[u8; 32]| {
        let object = &objects.iter().find(|(i, _)| i == id).unwrap().1;
        assert_eq!(object.len(), OBJECT);
        let plain = decrypt(&k.seal, id, object).expect("opens under the seal key");
        assert_eq!(plain.len(), PLAIN);
        assert_eq!(plain[..4], MAGIC);
        let length = u32::from_be_bytes(plain[14..18].try_into().unwrap()) as usize;
        assert!(plain[18 + length..].iter().all(|b| *b == 0));
        (plain.clone(), plain[18..18 + length].to_vec())
    };
    let (plain, chunk) = plain_of(&object_id(&k, &hub, (day, 0, 0)));
    assert_eq!(
        u64::from_be_bytes(plain[4..12].try_into().unwrap()),
        late(D)
    );
    assert_eq!((plain[12], plain[13]), (0, 1));
    assert_eq!(
        chunk[..10],
        [&[0x89, 0x02, 0x67][..], b"regtest"].concat()[..]
    );
    let digest = tagged_hash("licash/checkpoint/body", &[&body]);
    assert!(chunk.windows(32).any(|w| w == digest));
    assert!(chunk.windows(99).any(|w| w == info.address.to_bytes()));
    for part in 0..2u8 {
        let (plain, chunk) = plain_of(&record_id(&k, &hub, (day, 0, part)));
        assert_eq!((plain[12], plain[13]), (part, 2));
        let from = usize::from(part) * CHUNK;
        assert_eq!(chunk, body[from..(from + CHUNK).min(body.len())]);
    }
    let id = object_id(&k, &hub, (day, 0, 0));
    let object = objects.iter().find(|(i, _)| *i == id).unwrap().1.clone();
    assert!(open_backup(&ALICE, ChainProfile::Core30DefaultRegtest, &[(id, object)]).is_ok());

    net.backups(HUB).lock().unwrap().now = late(D + 1) as i64;
    let payment = net.pay(HUB, &wallet.address(), 4000);
    wallet.receive(&payment).unwrap();
    let round = wallet.backup_round(late(D + 1)).await.unwrap();
    assert!(
        matches!(round.hubs[0].1, BackupOutcome::Wrote { .. }),
        "{round:?}"
    );
    let next = object_id(&k, &hub, (day + 1, 0, 0));
    assert!(stored(&net).iter().any(|(id, _)| *id == next));
}
