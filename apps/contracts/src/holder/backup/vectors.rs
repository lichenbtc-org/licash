//! The vectors of the contract records of `docs/spec/17-backups.md`: built
//! from the record codecs and the holder's compact state, compared with
//! `docs/spec/vectors/17-backups-contracts.json`.

use super::*;
use crate::testing::opened_slim;
use licash::amount::Msat;
use licash::spend::ChainProfile;
use licash_contract::opening::Trust;
use licash_contract::wire::{self, Reader as WireReader};
use serde_json::{json, Value};

#[allow(dead_code)]
#[path = "../../../../../crates/licash/tests/vectors/harness.rs"]
mod harness;
use harness::File;

const KEYS: &str = "The record keys";
const BODY: &str = "The contract body";
const STATUS: &str = "The status";
const COMPACT: &str = "The compact holder state";
const RECOVERY: &str = "The recovery body";

const HUB: &str = "http://hub.example";
const CREATED_AT: i64 = 1_700_000_000;
const SEED: [u8; 32] = [7; 32];

fn h(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(bytes)
}

fn ids() -> Vec<(&'static str, [u8; 32])> {
    let mut sequence = [0u8; 32];
    for (i, b) in sequence.iter_mut().enumerate() {
        *b = i as u8;
    }
    vec![
        ("zero", [0; 32]),
        ("sequence", sequence),
        ("ones", [0xff; 32]),
        ("seven", [7; 32]),
    ]
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    sha256::Hash::hash(bytes).to_byte_array()
}

fn outpoint(txid: [u8; 32], vout: u32) -> OutPoint {
    OutPoint {
        txid: Txid::from_byte_array(txid),
        vout,
    }
}

fn body_json(b: &Body) -> Value {
    json!({
        "hub": b.hub,
        "mock": b.mock,
        "deposit": h(serialize(&b.deposit)),
        "value": b.value.to_string(),
        "price": b.price.to_string(),
        "cap": b.cap,
        "assert_height": b.assert_height,
        "close_height": b.close_height,
        "since": b.since,
        "created_at": b.created_at.to_string(),
        "compact": h(&b.compact),
    })
}

fn sample_body() -> Body {
    Body {
        hub: HUB.into(),
        mock: true,
        deposit: outpoint([4; 32], 1),
        value: 60_000,
        price: 23_000,
        cap: 131_071,
        assert_height: 360,
        close_height: 504,
        since: 7,
        created_at: CREATED_AT,
        compact: b"LCOC placeholder".to_vec(),
    }
}

fn fees(spend: u64, lock: u64, refund: u64, output: u64) -> Fees {
    let mut fees = Fees::default();
    fees.spend.base = Msat::from_msat(spend);
    fees.lock.base = Msat::from_msat(lock);
    fees.refund.base = Msat::from_msat(refund);
    fees.output_msat = Msat::from_msat(output);
    fees
}

fn status_json(s: &Status) -> Value {
    json!({
        "funded": s.funded.map(|(amount, received)| json!({
            "amount": amount.to_string(),
            "received": received.map(|at| at.to_string()),
        })),
        "fold": s.fold.map(|txid| h(serialize(&txid))),
        "fees": serde_json::to_value(s.fees).unwrap(),
        "recovery": s.recovery,
    })
}

fn fees_text(s: &Status) -> String {
    String::from_utf8(serde_json::to_vec(&s.fees).unwrap()).unwrap()
}

fn status_with_fees(text: &str, tail: u8) -> Vec<u8> {
    let mut w = Writer(vec![STATUS_VERSION, 1]);
    w.0.extend(5_000u64.to_be_bytes());
    w.0.push(1);
    w.0.extend(CREATED_AT.to_be_bytes());
    w.0.push(0);
    w.blob(text.as_bytes());
    w.0.push(tail);
    w.0
}

fn recovery_row(id: [u8; 32], format: i64, stage: &str, state: &[u8]) -> RecoveryRow {
    RecoveryRow {
        id,
        format,
        stage: stage.into(),
        irrevocable: true,
        created_at: CREATED_AT,
        state: state.to_vec(),
        error: None,
    }
}

fn recovery_json(r: &RecoveryRow) -> Value {
    json!({
        "id": h(r.id),
        "format": r.format.to_string(),
        "stage": r.stage,
        "created_at": r.created_at.to_string(),
        "state": h(&r.state),
    })
}

fn ctx() -> Context {
    Context {
        tip: 0,
        trust: crate::trust(ChainProfile::Core30DefaultRegtest).unwrap(),
    }
}

/// A snapshot of the given header and `tail`, its checksum made.
fn crafted(
    magic: &[u8; 4],
    format: u16,
    derivation: u8,
    side: u8,
    phase: u8,
    tail: &[u8],
) -> Vec<u8> {
    let mut bytes = magic.to_vec();
    bytes.extend(format.to_be_bytes());
    bytes.extend([derivation, side, phase]);
    bytes.extend(tail);
    bytes.extend(sha(&bytes));
    bytes
}

fn refused_compact(bytes: &[u8]) -> String {
    match Holder::load_compact(bytes, &SEED, &ctx()) {
        Ok(_) => panic!("a snapshot that must be refused was read"),
        Err(e) => format!("{e:#}"),
    }
}

/// The record of a real funded contract, as the kept vector holds it.
struct Real {
    status: Vec<u8>,
    prefix: Vec<u8>,
    body_sha256: [u8; 32],
    compact_sha256: [u8; 32],
}

/// Where a body's compact state begins, and its length, read from `prefix`.
fn compact_at(prefix: &[u8]) -> Option<(usize, usize)> {
    let mut r = Reader(prefix);
    (r.u8().ok()? == CONTRACT_BODY).then_some(())?;
    r.blob().ok()?;
    r.flag().ok()?;
    r.take(36 + 16 + 16 + 8).ok()?;
    let length = r.u32().ok()? as usize;
    Some((prefix.len() - r.0.len(), length))
}

/// What a real record's prefix says: its body's fields before the compact
/// state, the compact's header and its id. None if it does not read so.
fn read_prefix(prefix: &[u8]) -> Option<(Value, Value, [u8; 32])> {
    let (at, _) = compact_at(prefix)?;
    let mut r = Reader(prefix);
    r.u8().ok()?;
    let hub = String::from_utf8(r.blob().ok()?.to_vec()).ok()?;
    let mock = r.flag().ok()?;
    let deposit = h(r.take(36).ok()?);
    let value = r.u64().ok()?;
    let price = r.u64().ok()?;
    let heights: Vec<u32> = (0..4).map(|_| r.u32().ok()).collect::<Option<_>>()?;
    let created_at = r.i64().ok()?;
    r.u32().ok()?;
    assert_eq!(prefix.len() - r.0.len(), at);
    let magic = r.take(4).ok()?;
    let format = u16::from_be_bytes(r.take(2).ok()?.try_into().ok()?);
    let (derivation, side, phase) = (r.u8().ok()?, r.u8().ok()?, r.u8().ok()?);
    let id: [u8; 32] = r.take(32).ok()?.try_into().ok()?;
    (magic == b"LCOC" && r.0.is_empty()).then_some(())?;
    let body = json!({
        "hub": hub, "mock": mock, "deposit": deposit,
        "value": value.to_string(), "price": price.to_string(),
        "cap": heights[0], "assert_height": heights[1],
        "close_height": heights[2], "since": heights[3],
        "created_at": created_at.to_string(),
    });
    let header = json!({
        "magic": "LCOC", "format": format, "derivation": derivation,
        "side": side, "phase": phase,
    });
    Some((body, header, id))
}

fn real_status() -> Status {
    Status {
        funded: Some((5_000, None)),
        fold: None,
        fees: Fees::default(),
        recovery: false,
    }
}

/// A real record from the shared opening, its holder funded.
fn fresh_real() -> Real {
    let saved = opened_slim();
    let ctx = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let holder = Holder::load(&saved.holder, &saved.seed, &ctx).unwrap();
    let signed = holder.signed().unwrap();
    let parts = signed.base.parts();
    let deposit = signed.base.deposit_outpoint();
    let compact = holder.to_compact_bytes();
    let body = Body {
        hub: HUB.into(),
        mock: true,
        deposit: outpoint(deposit.txid, deposit.index),
        value: 60_000,
        price: 23_000,
        cap: parts.cap,
        assert_height: parts.graph.request_height,
        close_height: parts.graph.close_height,
        since: 7,
        created_at: CREATED_AT,
        compact: compact.clone(),
    }
    .encode();
    let (at, length) = compact_at(&body).unwrap();
    assert_eq!(at + length, body.len());
    Real {
        status: real_status().encode().unwrap(),
        prefix: body[..at + 9 + 32].to_vec(),
        body_sha256: sha(&body),
        compact_sha256: sha(&compact),
    }
}

/// The committed record, if it still reads as a record of this format.
fn kept_real(f: &File) -> Option<Real> {
    let real = Real {
        status: f.kept("real/funded", "status")?,
        prefix: f.kept("real/funded", "body_prefix")?,
        body_sha256: f.kept("real/funded", "body_sha256")?.try_into().ok()?,
        compact_sha256: f.kept("real/funded", "compact_sha256")?.try_into().ok()?,
    };
    let (_, header, id) = read_prefix(&real.prefix)?;
    (header["format"] == 10 && Status::decode(&real.status).is_ok() && id != [0; 32])
        .then_some(real)
}

fn real_vector(f: &mut File, real: &Real) {
    let (body, header, id) = read_prefix(&real.prefix).unwrap();
    let status = Status::decode(&real.status).unwrap();
    let (at, length) = compact_at(&real.prefix).unwrap();
    f.vector(
        "real/funded",
        BODY,
        json!({
            "status": h(&real.status),
            "body_prefix": h(&real.prefix),
            "body_sha256": h(real.body_sha256),
            "compact_sha256": h(real.compact_sha256),
        }),
        json!({
            "valid": true,
            "id": h(id),
            "key": h(key_of(&id)),
            "body": body,
            "compact_header": header,
            "body_length": at + length,
            "compact_length": length,
            "status": status_json(&status),
            "urgent": status.urgent(),
        }),
    );
}

#[test]
fn the_contract_records_are_as_the_vectors_of_the_chapter_hold_them() {
    let mut f = File::new("17-backups-contracts", "17-backups.md");
    keys(&mut f);
    bodies(&mut f);
    statuses(&mut f);
    recoveries(&mut f);
    compacts(&mut f);
    let real = kept_real(&f).unwrap_or_else(fresh_real);
    real_vector(&mut f, &real);
    f.check();
}

fn keys(f: &mut File) {
    for (name, id) in ids() {
        assert_eq!(
            key_of(&id),
            sha(&[b"licash/contract-backup/v1".as_slice(), &id].concat())
        );
        assert_eq!(
            recovery_key_of(&id),
            sha(&[b"licash/contract-backup/recovery/v1".as_slice(), &id].concat())
        );
        f.vector(
            &format!("key/{name}"),
            KEYS,
            json!({ "id": h(id) }),
            json!({ "key": h(key_of(&id)), "recovery_key": h(recovery_key_of(&id)) }),
        );
    }
}

fn bodies(f: &mut File) {
    let compact = b"LCOC placeholder".to_vec();
    let all = [
        ("mock", sample_body()),
        (
            "genuine",
            Body {
                mock: false,
                hub: "https://hub.example:8443/licash".into(),
                ..sample_body()
            },
        ),
        (
            "utf8-hub",
            Body {
                hub: "http://h\u{fc}b.example".into(),
                ..sample_body()
            },
        ),
        (
            "largest",
            Body {
                deposit: outpoint([0xff; 32], u32::MAX),
                value: u64::MAX,
                price: u64::MAX,
                cap: u32::MAX,
                assert_height: u32::MAX,
                close_height: u32::MAX,
                since: u32::MAX,
                created_at: i64::MIN,
                compact: vec![0xab; 300],
                ..sample_body()
            },
        ),
        (
            "empty",
            Body {
                hub: String::new(),
                compact: Vec::new(),
                ..sample_body()
            },
        ),
    ];
    for (name, body) in &all {
        let bytes = body.encode();
        let back = Body::decode(&bytes).unwrap();
        assert_eq!(body_json(&back), body_json(body));
        f.vector(
            &format!("body/{name}"),
            BODY,
            body_json(body),
            json!({ "bytes": h(&bytes) }),
        );
    }

    let ok = sample_body().encode();
    let mock_at = 1 + 4 + HUB.len();
    let flip = |at: usize, to: u8| {
        let mut bytes = ok.clone();
        bytes[at] = to;
        bytes
    };
    let mut hub_over = ok.clone();
    hub_over[1..5].copy_from_slice(&(ok.len() as u32).to_be_bytes());
    let mut hub_text = ok.clone();
    hub_text[5] = 0xff;
    let blob_at = ok.len() - compact.len() - 4;
    let mut compact_over = ok.clone();
    compact_over[blob_at..blob_at + 4].copy_from_slice(&(compact.len() as u32 + 1).to_be_bytes());
    let mut compact_huge = ok.clone();
    compact_huge[blob_at..blob_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    let refusals: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("kind-0", flip(0, 0)),
        ("kind-2", flip(0, RECOVERY_BODY)),
        ("kind-3", flip(0, 3)),
        ("mock-flag-2", flip(mock_at, 2)),
        ("hub-not-text", hub_text),
        ("hub-length-over", hub_over),
        ("compact-length-over", compact_over),
        ("compact-length-huge", compact_huge),
        ("cut-in-deposit", ok[..mock_at + 1 + 20].to_vec()),
        ("cut-in-created-at", ok[..blob_at - 3].to_vec()),
        ("cut-compact", ok[..ok.len() - 1].to_vec()),
        ("trailing-byte", [ok.clone(), vec![0]].concat()),
    ];
    for (name, bytes) in refusals {
        assert!(Body::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("body/refuse-{name}"),
            BODY,
            json!({ "bytes": h(&bytes) }),
            json!({ "valid": false }),
        );
    }
}

fn statuses(f: &mut File) {
    let at = Some(CREATED_AT);
    let cases = [
        (
            "unfunded",
            Status {
                funded: None,
                fold: None,
                fees: Fees::default(),
                recovery: false,
            },
        ),
        (
            "funded-not-received",
            Status {
                funded: Some((5_000, None)),
                fold: None,
                fees: Fees::default(),
                recovery: false,
            },
        ),
        (
            "funded-received",
            Status {
                funded: Some((5_000, at)),
                fold: None,
                fees: Fees::default(),
                recovery: false,
            },
        ),
        (
            "funded-received-before-epoch",
            Status {
                funded: Some((i64::MAX as u64, Some(-1))),
                fold: None,
                fees: Fees::default(),
                recovery: false,
            },
        ),
        (
            "fold",
            Status {
                funded: Some((5_000, at)),
                fold: Some(Txid::from_byte_array(core::array::from_fn(|i| i as u8))),
                fees: Fees::default(),
                recovery: false,
            },
        ),
        (
            "recovery",
            Status {
                funded: None,
                fold: None,
                fees: Fees::default(),
                recovery: true,
            },
        ),
        (
            "fees",
            Status {
                funded: Some((5_000, at)),
                fold: None,
                fees: fees(3_000, 1_000, 2_500, 0),
                recovery: false,
            },
        ),
        (
            "fees-with-output",
            Status {
                funded: Some((5_000, at)),
                fold: None,
                fees: fees(3_000, 1_000, 2_500, 50),
                recovery: false,
            },
        ),
        (
            "everything",
            Status {
                funded: Some((5_000, None)),
                fold: Some(Txid::from_byte_array([6; 32])),
                fees: fees(1, 2, 3, 4),
                recovery: true,
            },
        ),
    ];
    for (name, status) in &cases {
        let bytes = status.encode().unwrap();
        let back = Status::decode(&bytes).unwrap();
        assert_eq!(status_json(&back), status_json(status));
        f.vector(
            &format!("status/{name}"),
            STATUS,
            status_json(status),
            json!({
                "bytes": h(&bytes),
                "fees_json": fees_text(status),
                "urgent": status.urgent(),
            }),
        );
    }

    let largest = Status {
        funded: Some((i64::MAX as u64, Some(i64::MIN))),
        fold: Some(Txid::from_byte_array([0xff; 32])),
        fees: fees(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
        recovery: true,
    };
    assert_eq!(largest.encode().unwrap().len(), 222);

    let reads = [
        ("fees-empty-object", "{}"),
        ("fees-missing-members", r#"{"spend":{"base_msat":7}}"#),
        ("fees-white-space", r#"{ "spend" : { "base_msat" : 7 } }"#),
    ];
    for (name, text) in reads {
        let bytes = status_with_fees(text, 0);
        let status = Status::decode(&bytes).unwrap();
        f.vector(
            &format!("status/read-{name}"),
            STATUS,
            json!({ "bytes": h(&bytes) }),
            json!({
                "valid": true,
                "status": status_json(&status),
                "urgent": status.urgent(),
            }),
        );
    }

    let padded = |n: usize| {
        let mut text = "{}".to_string();
        text.extend(std::iter::repeat_n(' ', n - 25 - text.len()));
        status_with_fees(&text, 0)
    };
    let most = padded(4096);
    assert_eq!(most.len(), 4096);
    let status = Status::decode(&most).unwrap();
    f.vector(
        "status/read-4096-bytes",
        STATUS,
        json!({ "bytes": h(&most) }),
        json!({
            "valid": true,
            "status": status_json(&status),
            "urgent": status.urgent(),
        }),
    );

    let ok = Status {
        funded: Some((5_000, at)),
        fold: None,
        fees: Fees::default(),
        recovery: false,
    }
    .encode()
    .unwrap();
    let flip = |i: usize, to: u8| {
        let mut bytes = ok.clone();
        bytes[i] = to;
        bytes
    };
    let funded_at = 1;
    let received_at = 1 + 1 + 8;
    let fold_at = received_at + 1 + 8;
    let mut fees_over = ok.clone();
    fees_over[fold_at + 1..fold_at + 5].copy_from_slice(&u32::MAX.to_be_bytes());
    let refusals: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("version-0", flip(0, 0)),
        ("version-2", flip(0, 2)),
        ("funded-flag-2", flip(funded_at, 2)),
        ("received-flag-2", flip(received_at, 2)),
        ("fold-flag-2", flip(fold_at, 2)),
        ("recovery-flag-2", flip(ok.len() - 1, 2)),
        ("cut-short", ok[..ok.len() - 1].to_vec()),
        ("cut-in-amount", ok[..5].to_vec()),
        ("trailing-byte", [ok.clone(), vec![0]].concat()),
        ("fees-length-over", fees_over),
        ("fees-not-json", status_with_fees("[", 0)),
        ("fees-wrong-type", status_with_fees(r#"{"spend":5}"#, 0)),
        (
            "fees-negative",
            status_with_fees(r#"{"spend":{"base_msat":-1}}"#, 0),
        ),
        (
            "fees-not-text",
            [&ok[..fold_at + 1], &[0, 0, 0, 1, 0xff, 0][..]].concat(),
        ),
        ("over-4096", padded(4097)),
        ("fold-cut", {
            let mut bytes = ok[..fold_at].to_vec();
            bytes.extend([1, 7, 7, 7]);
            bytes
        }),
    ];
    for (name, bytes) in refusals {
        assert!(Status::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("status/refuse-{name}"),
            STATUS,
            json!({ "bytes": h(&bytes) }),
            json!({ "valid": false }),
        );
    }
}

fn recoveries(f: &mut File) {
    let id = ids()[1].1;
    let asserted = br#"{"amount":4,"r_height":10,"next_at":21}"#;
    let cases = [
        ("claimed", recovery_row(id, 2, "claimed", b"{}")),
        ("asserted", recovery_row(id, 2, "asserted", asserted)),
        (
            "timing-out",
            RecoveryRow {
                created_at: -5,
                ..recovery_row([9; 32], 2, "timing-out", b"{}")
            },
        ),
    ];
    for (name, row) in &cases {
        let bytes = RecoveryBody { row: row.clone() }.encode();
        let back = RecoveryBody::decode(&bytes).unwrap().row;
        assert_eq!(recovery_json(&back), recovery_json(row));
        recovery::check_row(&back).unwrap();
        f.vector(
            &format!("recovery/{name}"),
            RECOVERY,
            recovery_json(row),
            json!({ "bytes": h(&bytes), "key": h(recovery_key_of(&row.id)) }),
        );
    }

    let stages = [
        Stage::Claiming,
        Stage::Claimed,
        Stage::Irrevocable,
        Stage::Signing,
        Stage::Published,
        Stage::Requested,
        Stage::TimingOut,
        Stage::TimedOut,
        Stage::Sweeping,
        Stage::Done,
        Stage::Answered,
        Stage::Lost,
        Stage::GivingUp,
        Stage::Asserted,
        Stage::Succeeding,
        Stage::Challenging,
        Stage::Challenged,
        Stage::Paid,
        Stage::Folding,
        Stage::Contesting,
        Stage::Contested,
    ];
    let names: Vec<&str> = stages.iter().map(|s| s.as_str()).collect();
    for name in &names {
        let row = recovery_row(id, 2, name, b"{}");
        recovery::check_row(&row).unwrap();
    }
    f.vector(
        "recovery/stages",
        RECOVERY,
        json!({}),
        json!({ "stages": names }),
    );

    let ok = RecoveryBody {
        row: recovery_row(id, 2, "claimed", b"{}"),
    }
    .encode();
    let stage_at = 1 + 32 + 8;
    let mut stage_text = ok.clone();
    stage_text[stage_at + 4] = 0xff;
    let mut stage_over = ok.clone();
    stage_over[stage_at..stage_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut state_over = ok.clone();
    let state_at = ok.len() - 2 - 4;
    state_over[state_at..state_at + 4].copy_from_slice(&3u32.to_be_bytes());
    let as_row = |format, stage: &str, state: &[u8]| {
        RecoveryBody {
            row: recovery_row(id, format, stage, state),
        }
        .encode()
    };
    let in_body: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("kind-1", {
            let mut bytes = ok.clone();
            bytes[0] = CONTRACT_BODY;
            bytes
        }),
        ("cut-in-id", ok[..20].to_vec()),
        ("cut-in-format", ok[..37].to_vec()),
        ("stage-not-text", stage_text),
        ("stage-length-over", stage_over),
        ("state-length-over", state_over),
        ("trailing-byte", [ok.clone(), vec![0]].concat()),
    ];
    for (name, bytes) in in_body {
        assert!(RecoveryBody::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("recovery/refuse-{name}"),
            RECOVERY,
            json!({ "bytes": h(&bytes) }),
            json!({ "valid": false }),
        );
    }
    let in_row: Vec<(&str, Vec<u8>)> = vec![
        ("format-1", as_row(1, "claimed", b"{}")),
        ("format-3", as_row(3, "claimed", b"{}")),
        ("format-0", as_row(0, "claimed", b"{}")),
        ("stage-unknown", as_row(2, "bogus", b"{}")),
        ("stage-empty", as_row(2, "", b"{}")),
        ("stage-case", as_row(2, "Claimed", b"{}")),
        ("state-not-json", as_row(2, "claimed", b"not json")),
        ("state-empty", as_row(2, "claimed", b"")),
        (
            "state-unknown-member",
            as_row(2, "claimed", br#"{"nope":1}"#),
        ),
    ];
    for (name, bytes) in in_row {
        let body = RecoveryBody::decode(&bytes).unwrap();
        assert!(recovery::check_row(&body.row).is_err(), "{name}");
        f.vector(
            &format!("recovery/refuse-{name}"),
            RECOVERY,
            json!({ "bytes": h(&bytes) }),
            json!({ "valid": false }),
        );
    }
}

fn compacts(f: &mut File) {
    let id = [3u8; 32];
    let whole = *b"LCOS";
    let compact = *b"LCOC";
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("empty", Vec::new(), "state cut short"),
        ("under-41", vec![0; 40], "state cut short"),
        (
            "checksum",
            {
                let mut bytes = crafted(&compact, 10, 2, 0, 5, &id);
                *bytes.last_mut().unwrap() ^= 1;
                bytes
            },
            "state checksum mismatch",
        ),
        (
            "magic-whole",
            crafted(&whole, 10, 2, 0, 5, &id),
            "not opening state",
        ),
        (
            "magic-other",
            crafted(b"LCOP", 10, 2, 0, 5, &id),
            "not opening state",
        ),
        (
            "format-0",
            crafted(&compact, 0, 2, 0, 5, &id),
            "of notes in whole satoshis",
        ),
        (
            "format-6",
            crafted(&compact, 6, 2, 0, 5, &id),
            "of notes in whole satoshis",
        ),
        (
            "format-7",
            crafted(&compact, 7, 2, 0, 5, &id),
            "opened under RISC Zero",
        ),
        (
            "format-8",
            crafted(&compact, 8, 2, 0, 5, &id),
            "of notes in denominations",
        ),
        (
            "format-9",
            crafted(&compact, 9, 2, 0, 5, &id),
            "of notes in denominations",
        ),
        (
            "format-12",
            crafted(&compact, 12, 2, 0, 5, &id),
            "of a later release",
        ),
        (
            "derivation-1",
            crafted(&compact, 10, 1, 0, 5, &id),
            "another key derivation",
        ),
        (
            "derivation-3",
            crafted(&compact, 10, 3, 0, 5, &id),
            "another key derivation",
        ),
        (
            "side-1",
            crafted(&compact, 10, 2, 1, 5, &id),
            "another opening side",
        ),
        (
            "phase-6",
            crafted(&compact, 10, 2, 0, 6, &id),
            "unknown holder phase",
        ),
        (
            "phase-255",
            crafted(&compact, 10, 2, 0, 255, &id),
            "unknown holder phase",
        ),
        (
            "header-only-10",
            crafted(&compact, 10, 2, 0, 5, &[]),
            "message cut short",
        ),
        (
            "header-only-11",
            crafted(&compact, 11, 2, 0, 5, &[]),
            "message cut short",
        ),
    ];
    for (name, bytes, why) in cases {
        let said = refused_compact(&bytes);
        assert!(said.contains(why), "{name}: {said}");
        f.vector(
            &format!("compact/refuse-{name}"),
            COMPACT,
            json!({ "bytes": h(&bytes) }),
            json!({ "valid": false }),
        );
    }
}

/// The layout the chapter gives of a compact state, followed over a real
/// one with the readers of the messages each section holds.
#[test]
fn a_real_compact_state_has_the_sections_the_chapter_lists() {
    let saved = opened_slim();
    let mock = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let holder = Holder::load(&saved.holder, &saved.seed, &mock).unwrap();
    let compact = holder.to_compact_bytes();
    let (body, checksum) = compact.split_at(compact.len() - 32);
    assert_eq!(sha(body), checksum);

    let mut r = WireReader(body);
    assert_eq!(r.take(4).unwrap(), b"LCOC");
    assert_eq!(r.u16().unwrap(), 10);
    assert_eq!(r.u8().unwrap(), 2);
    assert_eq!(r.u8().unwrap(), 0);
    assert_eq!(r.u8().unwrap(), Phase::Funded as u8);
    assert_eq!(r.array::<32>().unwrap(), holder.id());
    let before = r.0.len();
    let quote = r.quote().unwrap();
    let mut quote_bytes = wire::Writer::default();
    quote_bytes.quote(&quote);
    assert_eq!(quote_bytes.0.len(), before - r.0.len());
    assert_eq!(
        quote_bytes.0.len(),
        422 + quote.chain.checkpoint.to_bytes().len()
    );
    assert!(r.blob().unwrap().starts_with(b"LICASH-CP\x02"));
    let open = wire::Open::decode(r.blob().unwrap(), lichen_babe::Suite::Bn254).unwrap();

    fn section<'a>(r: &mut WireReader<'a>) -> Option<&'a [u8]> {
        match r.u8().unwrap() {
            0 => None,
            1 => Some(r.blob().unwrap()),
            other => panic!("flag {other}"),
        }
    }
    let terms = wire::Terms::decode(section(&mut r).unwrap()).unwrap();
    let mut commit = WireReader(section(&mut r).unwrap());
    let before_keys = commit.0.len();
    commit.holder_pub().unwrap();
    assert_eq!(before_keys - commit.0.len(), 212 + 1352);
    let commitments = commit.hashes::<32>().unwrap();
    commit.end().unwrap();
    let hmsg = r.hashes::<32>().unwrap();
    let instances = terms.base.parts().recipe.instances as usize;
    assert_eq!((commitments.len(), hmsg.len()), (instances, instances));
    let kept = wire::Choose::decode(section(&mut r).unwrap()).unwrap();
    assert_eq!(kept.kept.len(), terms.base.parts().recipe.kept as usize);
    let offer = wire::Offer::decode(section(&mut r).unwrap(), lichen_babe::Suite::Bn254).unwrap();
    wire::Consent::decode(section(&mut r).unwrap()).unwrap();
    let signed = section(&mut r).map(|b| deserialize::<bitcoin::Transaction>(b).unwrap());
    let funded = section(&mut r).map(|b| deserialize::<bitcoin::Transaction>(b).unwrap());
    let signed_at = section(&mut r).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    r.end().unwrap();
    assert_eq!(funded.unwrap().compute_txid(), offer.funding.compute_txid());
    if let Some(signed) = signed {
        assert_eq!(signed.compute_txid(), offer.funding.compute_txid());
    }
    assert_eq!(signed_at, holder.signed_at());
    assert_eq!(open.deposit, holder.deposit());

    let loaded = Holder::load_compact(&compact, &saved.seed, &mock).unwrap();
    assert_eq!(loaded.to_compact_bytes(), compact);
    assert_eq!(loaded.to_bytes(), saved.holder, "the dealing regenerated");

    let real = fresh_real();
    let (_, header, id) = read_prefix(&real.prefix).unwrap();
    assert_eq!(id, holder.id());
    assert_eq!(header["phase"], Phase::Funded as u8);
    assert_eq!(real.compact_sha256, sha(&compact));
}
