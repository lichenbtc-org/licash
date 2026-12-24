//! `04-hub-api.json`: chapter 4, `docs/spec/04-hub-api.md`.

use crate::harness::File;
use bitcoin::{consensus, Network};
use hex::encode as h;
use licash::{
    address::{Address, OwnerKeys},
    amount::Msat,
    chain::Checkpoint,
    crypto::{schnorr_sign, tagged_hash},
    note::{IssuerKeys, Keyset},
    spend::ChainProfile,
};
use licash_api::{
    backups, host, inbox, text, Code, ContractRange, ContractWindows, Contracts, Fee, Fees, Hex,
    Info, LockKind, Locks, Pinned, Problem, Settled, Software, SpendFee, DUST_DONATION_MOST,
    FEATURE_DUST_DONATIONS, FEATURE_FORCED_DISPUTES, FEATURE_LOCK_VOID, FEATURE_POINT_LOCKS,
    FEATURE_REFUND_RELEASED, FEATURE_TX_LOCKS, MAX_PINNED, MAX_RELAYS, PROTOCOL,
};
use licash_hub::{Hub, Policy, Reads, Timing};
use serde_json::{json, Value};
use std::sync::Arc;

const HUB_SEED: [u8; 32] = {
    let mut seed = [0; 32];
    let mut i = 0;
    while i < 32 {
        seed[i] = i as u8;
        i += 1;
    }
    seed
};

const BODY: &str = "Bytes and numbers in JSON";
const PROBLEMS: &str = "Problems";
const PEER: &str = "Showing a peer's message";
const IDENTITY: &str = "The hub identity";
const INFO: &str = "The info document";
const FEES_INFO: &str = "`fees` in the info";
const BRANCH: &str = "What a branch must pay";
const SHAPE: &str = "The other fee shape";

const PROBLEM_CODES: [(Code, &str, &str); 24] = [
    (Code::Invalid, "invalid", "the request does not decode"),
    (Code::UnknownKeyset, "unknown_keyset", "no such keyset"),
    (Code::UnknownOffer, "unknown_offer", "no offer was made"),
    (Code::NotIssued, "not_issued", "not issued"),
    (Code::UnknownLock, "unknown_lock", "no such lock"),
    (Code::UnknownObject, "unknown_object", "no such object"),
    (Code::Unpaid, "unpaid", "the spend pays too little"),
    (Code::Timed, "timed", "a timed spend"),
    (Code::Spent, "spent", "an input is already spent"),
    (Code::Reissued, "reissued", "an output is already issued"),
    (Code::Fee, "fee", "the fee is below the hub's"),
    (Code::NotALock, "not_a_lock", "not a plain timed lock"),
    (Code::Checkpoint, "checkpoint", "an unknown checkpoint"),
    (Code::Timing, "timing", "outside the hub's window"),
    (Code::Preimage, "preimage", "not the preimage"),
    (Code::Settled, "settled", "settled the other way"),
    (Code::Admitted, "admitted", "no longer voidable"),
    (Code::LockExpired, "lock_expired", "the lock expired"),
    (Code::Unexpired, "unexpired", "the lock has not expired"),
    (Code::Activated, "activated", "activated in time"),
    (Code::Declined, "declined", "no such swap"),
    (Code::Taken, "taken", "the id holds another object"),
    (Code::Full, "full", "no room for backups"),
    (Code::Unavailable, "unavailable", "the hub cannot serve now"),
];

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn msat(m: Msat) -> Value {
    dec(m.msat())
}

fn refuse(f: &mut File, name: &str, section: &str, input: Value, refused: bool) {
    assert!(refused, "{name}");
    f.vector(name, section, input, json!({ "valid": false }));
}

fn fees_of(spend: u64, lock: u64, refund: u64, output: u64) -> Fees {
    let fee = |n| SpendFee {
        base: Msat::from_msat(n),
    };
    Fees {
        spend: fee(spend),
        lock: fee(lock),
        refund: fee(refund),
        output_msat: Msat::from_msat(output),
    }
}

fn fees_in(fees: &Fees) -> Value {
    json!({
        "spend": msat(fees.spend.base),
        "lock": msat(fees.lock.base),
        "refund": msat(fees.refund.base),
        "output_msat": msat(fees.output_msat),
    })
}

fn genesis() -> Checkpoint {
    let header = bitcoin::constants::genesis_block(Network::Regtest).header;
    let bytes = consensus::serialize(&header).try_into().unwrap();
    Checkpoint::new(
        ChainProfile::Core30DefaultRegtest,
        0,
        bytes,
        vec![header.time],
        None,
    )
    .unwrap()
}

fn policy() -> Policy {
    Policy {
        spend: SpendFee {
            base: Msat::from_msat(100),
        },
        lock: SpendFee {
            base: Msat::from_msat(200),
        },
        refund: SpendFee {
            base: Msat::from_msat(300),
        },
        output_msat: Msat::from_msat(100),
        timing: Timing::default(),
    }
}

/// The hub of the fixed seed at index 0, following the regtest genesis
/// when `follow` is set.
fn hub(follow: bool, reads: Option<Reads>) -> (tempfile::TempDir, Hub) {
    let dir = tempfile::tempdir().unwrap();
    let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
    Hub::init(&dir.path().join("random-seed"), &db).unwrap();
    std::fs::write(&seed, format!("{}\n", h(HUB_SEED))).unwrap();
    let id = *IssuerKeys::from_seed(&HUB_SEED, 0).id();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("UPDATE keysets SET id = ?1 WHERE idx = 0", [id])
        .unwrap();
    drop(conn);
    let hub = Hub::open(&seed, &db, policy()).unwrap();
    if let Some(reads) = reads {
        hub.read_with(Arc::new(move || reads));
    }
    if follow {
        hub.add_checkpoint(&genesis()).unwrap();
    }
    (dir, hub)
}

fn hub_owner() -> OwnerKeys {
    OwnerKeys::from_seed(&tagged_hash("licash-hub/owner", &[&HUB_SEED])).unwrap()
}

fn keyset(index: u32) -> Keyset {
    IssuerKeys::from_seed(&HUB_SEED, index).keyset().clone()
}

fn ids(info: &Info) -> Vec<[u8; 32]> {
    info.keysets().unwrap().iter().map(|k| *k.id()).collect()
}

/// The bytes after the tag that the identity hashes.
fn identity_fields(
    network: ChainProfile,
    address: &Address,
    nostr: Option<&str>,
    ids: &[[u8; 32]],
) -> Vec<u8> {
    let mut fields = vec![network.tag()];
    fields.extend(address.to_bytes());
    fields.push(u8::from(nostr.is_some()));
    fields.extend(nostr.map_or(vec![0; 32], |key| hex::decode(key).unwrap()));
    fields.extend((ids.len() as u32).to_be_bytes());
    fields.extend(ids.iter().flatten());
    fields
}

fn identity_input(network: ChainProfile, info: &Info) -> Value {
    let mut input = json!({
        "network": network.tag(),
        "address": h(info.address.to_bytes()),
        "keysets": ids(info).iter().map(h).collect::<Vec<_>>(),
    });
    if let Some(nostr) = &info.nostr {
        input["nostr"] = json!(nostr);
    }
    if let Some(proof) = &info.proof {
        input["proof"] = json!(h(&proof.0));
    }
    input
}

/// An info of the fixed hub's address that its owner proved on `network`:
/// the proof kept from the committed file while it still verifies.
fn proved_info(
    f: &File,
    name: &str,
    network: ChainProfile,
    nostr: Option<&str>,
    keysets: &[Keyset],
) -> (Info, [u8; 32]) {
    let mut info = Info::new(keysets, hub_owner().address(), Fees::default(), None);
    info.nostr = nostr.map(str::to_owned);
    let identity = info.identity(network).unwrap();
    info.proof = f.kept(name, "proof").map(Hex);
    if !matches!(info.proved(network), Ok(true)) {
        let signature = schnorr_sign(hub_owner().spend_secret(), &identity).unwrap();
        info.proof = Some(Hex(signature.0.to_vec()));
    }
    assert!(info.proved(network).unwrap());
    (info, identity)
}

fn identity_vector(
    f: &mut File,
    name: &str,
    network: ChainProfile,
    nostr: Option<&str>,
    keysets: &[Keyset],
) -> Info {
    let (info, identity) = proved_info(f, name, network, nostr, keysets);
    let fields = identity_fields(network, &info.address, nostr, &ids(&info));
    assert_eq!(
        tagged_hash("licash/hub/identity/v1", &[&fields]),
        identity,
        "{name}"
    );
    assert_eq!(fields.len(), 137 + 32 * keysets.len(), "{name}");
    f.vector(
        name,
        IDENTITY,
        identity_input(network, &info),
        json!({
            "valid": true,
            "fields": h(&fields),
            "identity": h(identity),
        }),
    );
    info
}

fn read_info(value: Value) -> Info {
    serde_json::from_value(value).unwrap()
}

fn minimal_info() -> Info {
    Info::new(&[], hub_owner().address(), Fees::default(), None)
}

fn flipped(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes[0] ^= 1;
    bytes
}

fn contract_range() -> ContractRange {
    ContractRange {
        min_cap: 131_071,
        max_cap: 134_217_727,
        min_blocks: 432,
        max_blocks: 26_280,
        per_coin: u32::MAX,
        reserve: 20_000,
        fee: 3_000,
        ppm_year: 10_000,
        ppm_year_funded: 0,
        year_blocks: 52_560,
        own_setup_fee: None,
        own_setup_bls12_381: false,
    }
}

fn windows() -> ContractWindows {
    ContractWindows {
        response: 144,
        contest: 288,
        assert: 72,
        challenge: 144,
        answer: 72,
    }
}

#[test]
fn hub_api() {
    let mut f = File::new("04-hub-api", "04-hub-api.md");
    json_forms(&mut f);
    problems(&mut f);
    peer_text(&mut f);
    identity(&mut f);
    info_document(&mut f);
    parts_of_info(&mut f);
    versions(&mut f);
    fees(&mut f);
    f.check();
}

fn json_forms(f: &mut File) {
    f.vector("hex/read-uppercase", BODY, json!({ "json": "ABCD01" }), {
        let bytes: Hex = serde_json::from_value(json!("ABCD01")).unwrap();
        let written = serde_json::to_value(&bytes).unwrap();
        json!({ "valid": true, "bytes": h(&bytes.0), "written": written })
    });
    for (name, body) in [
        ("odd-length", json!("abc")),
        ("not-hex", json!("zz")),
        ("prefix", json!("0xab")),
        ("space", json!("ab ")),
        ("number", json!(12)),
    ] {
        refuse(
            f,
            &format!("hex/refuse-{name}"),
            BODY,
            json!({ "json": body }),
            serde_json::from_value::<Hex>(body).is_err(),
        );
    }

    let address = hub_owner().address().to_bytes();
    let read = |bytes: &[u8]| serde_json::from_value::<Address>(json!(h(bytes)));
    let upper = h(address).to_uppercase();
    assert_eq!(
        serde_json::from_value::<Address>(json!(upper))
            .unwrap()
            .to_bytes(),
        address
    );
    f.vector(
        "address/read",
        BODY,
        json!({ "json": h(address) }),
        json!({ "valid": true, "address": h(read(&address).unwrap().to_bytes()) }),
    );
    f.vector(
        "address/read-uppercase",
        BODY,
        json!({ "json": upper }),
        json!({ "valid": true, "address": h(address) }),
    );
    refuse(
        f,
        "address/refuse-98-bytes",
        BODY,
        json!({ "json": h(&address[..98]) }),
        read(&address[..98]).is_err(),
    );
    let long = [address.to_vec(), vec![1]].concat();
    refuse(
        f,
        "address/refuse-100-bytes",
        BODY,
        json!({ "json": h(&long) }),
        read(&long).is_err(),
    );
    let identity_spend = [vec![0; 33], address[33..].to_vec()].concat();
    refuse(
        f,
        "address/refuse-identity-point",
        BODY,
        json!({ "json": h(&identity_spend) }),
        read(&identity_spend).is_err(),
    );

    let spend_body = |n: &str| format!("{{\"spend\":{{\"base_msat\":{n}}}}}");
    for (name, number) in [
        ("zero", "0"),
        ("u64-max", "18446744073709551615"),
        ("above-2-53", "9007199254740993"),
    ] {
        let body = spend_body(number);
        let fees: Fees = serde_json::from_str(&body).unwrap();
        assert_eq!(fees.spend.base.msat().to_string(), number);
        f.vector(
            &format!("amount/{name}"),
            BODY,
            json!({ "body": body }),
            json!({ "valid": true, "spend": msat(fees.spend.base) }),
        );
    }
    for (name, number) in [
        ("u64-overflow", "18446744073709551616"),
        ("negative", "-1"),
        ("fraction", "100.5"),
        ("whole-fraction", "100.0"),
        ("exponent", "1e2"),
        ("string", "\"100\""),
        ("null", "null"),
    ] {
        let body = spend_body(number);
        refuse(
            f,
            &format!("amount/refuse-{name}"),
            BODY,
            json!({ "body": body }),
            serde_json::from_str::<Fees>(&body).is_err(),
        );
    }
    for (name, number, ok) in [
        ("i64-max", "9223372036854775807", true),
        ("refuse-i64-overflow", "9223372036854775808", false),
        ("refuse-fraction", "86400.0", false),
    ] {
        let body = format!("{{\"price_msat\":2000,\"kept_for_secs\":{number}}}");
        let read = serde_json::from_str::<backups::Terms>(&body);
        match read {
            Ok(terms) if ok => f.vector(
                &format!("amount/kept-for-{name}"),
                BODY,
                json!({ "body": body }),
                json!({ "valid": true, "kept_for_secs": terms.kept_for.to_string() }),
            ),
            read => refuse(
                f,
                &format!("amount/kept-for-{name}"),
                BODY,
                json!({ "body": body }),
                read.is_err() && !ok,
            ),
        }
    }

    let unknown = r#"{"spend":{"base_msat":5,"extra":true},"other":[1,2]}"#;
    let fees: Fees = serde_json::from_str(unknown).unwrap();
    f.vector(
        "fields/ignore-unknown",
        BODY,
        json!({ "body": unknown }),
        json!({ "valid": true, "spend": msat(fees.spend.base) }),
    );

    let mut with_nulls = serde_json::to_value(minimal_info()).unwrap();
    with_nulls["nostr"] = Value::Null;
    with_nulls["tweaks"] = Value::Null;
    with_nulls["proof"] = Value::Null;
    with_nulls["max_outputs"] = Value::Null;
    let mut without = with_nulls.clone();
    for key in ["nostr", "tweaks", "proof", "max_outputs", "locks"] {
        without.as_object_mut().unwrap().remove(key);
    }
    let (nulls, absent) = (read_info(with_nulls.clone()), read_info(without));
    let (nulls, absent) = (
        serde_json::to_value(&nulls).unwrap(),
        serde_json::to_value(&absent).unwrap(),
    );
    assert_eq!(nulls, absent);
    f.vector(
        "fields/null-reads-as-absent",
        BODY,
        json!({ "info": with_nulls }),
        json!({ "valid": true, "info": nulls }),
    );

    let locks_json = json!({
        "checkpoint": "00",
        "height": 1,
        "window": 2,
        "reaction": 3,
        "min_depth": 4,
        "max_headers": 5,
    });
    let mut null_depth = locks_json.clone();
    null_depth["tx_min_depth"] = Value::Null;
    let (a, b) = (
        serde_json::from_value::<Locks>(null_depth.clone()).unwrap(),
        serde_json::from_value::<Locks>(locks_json).unwrap(),
    );
    assert_eq!(a, b);
    f.vector(
        "fields/null-optional-in-locks",
        BODY,
        json!({ "locks": null_depth }),
        json!({ "valid": true, "locks": serde_json::to_value(&a).unwrap() }),
    );

    let kinds = [LockKind::Hash, LockKind::Tx, LockKind::Point];
    f.vector(
        "enum/lock-kind",
        BODY,
        json!({ "kinds": ["hash", "tx", "point"] }),
        json!({ "json": serde_json::to_value(kinds).unwrap() }),
    );
    f.vector(
        "enum/settled",
        BODY,
        json!({ "branches": ["pay", "refund"] }),
        json!({ "json": serde_json::to_value([Settled::Pay, Settled::Refund]).unwrap() }),
    );
    refuse(
        f,
        "enum/refuse-capitalized",
        BODY,
        json!({ "json": "Hash" }),
        serde_json::from_value::<LockKind>(json!("Hash")).is_err(),
    );

    for (name, text) in [
        ("lowercase", "00".repeat(32)),
        ("uppercase", "AB".repeat(32)),
    ] {
        let id = licash_api::lock_id(&text).unwrap();
        f.vector(
            &format!("path/lock-id-{name}"),
            "Requests and answers",
            json!({ "id": text }),
            json!({
                "valid": true,
                "id": h(id.as_bytes()),
                "state": licash_api::lock_state(&id),
                "decide": licash_api::lock_decide(&id),
            }),
        );
    }
    for (name, text) in [
        ("63-digits", "0".repeat(63)),
        ("62-digits", "00".repeat(31)),
        ("66-digits", "00".repeat(33)),
        ("not-hex", "g".repeat(64)),
        ("prefix", format!("0x{}", "0".repeat(62))),
        ("empty", String::new()),
    ] {
        refuse(
            f,
            &format!("path/refuse-lock-id-{name}"),
            "Requests and answers",
            json!({ "id": text }),
            licash_api::lock_id(&text).is_err(),
        );
    }
}

fn problems(f: &mut File) {
    for (code, wire, message) in PROBLEM_CODES {
        let problem = Problem::new(code, message);
        let json = serde_json::to_value(&problem).unwrap();
        assert_eq!(json["code"], wire);
        let back: Problem = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, problem);
        f.vector(
            &format!("problem/{}", wire.replace('_', "-")),
            PROBLEMS,
            json!({ "code": wire, "message": message }),
            json!({ "status": code.status(), "json": json }),
        );
    }
    let unknown = Problem::new(Code::Unknown, "a code no service writes");
    f.vector(
        "problem/unknown",
        "Unknown codes",
        json!({ "code": "unknown", "message": "a code no service writes" }),
        json!({
            "status": Code::Unknown.status(),
            "json": serde_json::to_value(unknown).unwrap(),
        }),
    );
    for old in ["unlinked", "expired", "a_later_code"] {
        let body = json!({ "code": old, "message": "refused" });
        let read: Problem = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(read.code, Code::Unknown);
        f.vector(
            &format!("problem/read-{}", old.replace('_', "-")),
            "Unknown codes",
            json!({ "body": body }),
            json!({
                "valid": true,
                "code": "unknown",
                "message": read.message,
            }),
        );
    }
    let hostile = json!({ "code": "spent", "message": "paid\u{1b}[2J\u{202e}tas\u{7}" });
    let read: Problem = serde_json::from_value(hostile.clone()).unwrap();
    f.vector(
        "problem/read-message-cleaned",
        PEER,
        json!({ "body": hostile }),
        json!({ "valid": true, "code": "spent", "message": read.message }),
    );
    for (name, body) in [
        ("no-message", json!({ "code": "spent" })),
        ("no-code", json!({ "message": "an input is already spent" })),
        ("code-number", json!({ "code": 409, "message": "x" })),
        ("message-number", json!({ "code": "spent", "message": 1 })),
    ] {
        refuse(
            f,
            &format!("problem/refuse-{name}"),
            PROBLEMS,
            json!({ "body": body }),
            serde_json::from_value::<Problem>(body).is_err(),
        );
    }
}

fn peer_text(f: &mut File) {
    let unseen = "\u{61c}\u{200b}\u{200f}\u{202a}\u{202e}\u{2060}\u{2064}\u{2066}\u{2069}\u{feff}";
    let cases: [(&str, String); 6] = [
        ("controls", "a\u{1b}[2J\r\n\t\u{7}\u{9b}\u{7f}b".into()),
        ("hidden-order", format!("pay {unseen} 1")),
        ("keeps-text", "José paid 1 000 sat, שלום مرحبا".into()),
        (
            "range-edges",
            "\u{200a}\u{200b}\u{2065}\u{2066}\u{206a}".into(),
        ),
        ("exactly-512", "a".repeat(512)),
        ("cut-by-characters", "é".repeat(513)),
    ];
    for (name, input) in cases {
        let out = text::remote(&input);
        f.vector(
            &format!("text/remote-{name}"),
            PEER,
            json!({ "text": input }),
            json!({ "text": out }),
        );
    }
    let cut = text::remote(&"a".repeat(513));
    assert_eq!(cut.chars().count(), 512);
    f.vector(
        "text/remote-cut",
        PEER,
        json!({ "text": "a".repeat(513) }),
        json!({ "text": cut }),
    );
    for (name, input) in [
        ("escapes", "\u{1b}[2J\r\u{7}\u{9b}x\n\ty"),
        ("hidden-order", "a\u{202e}b\u{200b}c\u{feff}d\u{2067}e"),
        ("keeps-text", "José\n\tpaid שלום"),
    ] {
        f.vector(
            &format!("text/terminal-{name}"),
            PEER,
            json!({ "text": input }),
            json!({ "text": text::terminal(input) }),
        );
    }
}

fn identity(f: &mut File) {
    let (k0, k1) = (keyset(0), keyset(1));
    let nostr = {
        let (_dir, hub) = hub(false, None);
        hub.advertise().unwrap().nostr.unwrap()
    };
    let named = identity_vector(
        f,
        "identity/regtest",
        ChainProfile::Core30DefaultRegtest,
        Some(&nostr),
        std::slice::from_ref(&k0),
    );
    for (name, network) in [
        ("bitcoin", ChainProfile::Core30Mainnet),
        ("signet", ChainProfile::Core30Signet),
        ("mutinynet", ChainProfile::Mutinynet),
    ] {
        identity_vector(
            f,
            &format!("identity/{name}"),
            network,
            Some(&nostr),
            std::slice::from_ref(&k0),
        );
    }
    identity_vector(
        f,
        "identity/no-nostr",
        ChainProfile::Core30DefaultRegtest,
        None,
        std::slice::from_ref(&k0),
    );
    identity_vector(
        f,
        "identity/two-keysets",
        ChainProfile::Core30DefaultRegtest,
        Some(&nostr),
        &[k0.clone(), k1.clone()],
    );
    identity_vector(
        f,
        "identity/two-keysets-swapped",
        ChainProfile::Core30DefaultRegtest,
        Some(&nostr),
        &[k1.clone(), k0.clone()],
    );

    let regtest = ChainProfile::Core30DefaultRegtest;
    for (name, bad) in [("short", "00".repeat(31)), ("not-hex", "zz".repeat(32))] {
        let mut info = Info::new(
            std::slice::from_ref(&k0),
            hub_owner().address(),
            Fees::default(),
            None,
        );
        info.nostr = Some(bad.clone());
        refuse(
            f,
            &format!("identity/refuse-nostr-{name}"),
            IDENTITY,
            json!({
                "network": regtest.tag(),
                "address": h(info.address.to_bytes()),
                "nostr": bad,
                "keysets": [h(k0.id())],
            }),
            info.identity(regtest).is_err(),
        );
    }

    let proof = named.proof.clone().unwrap().0;
    let with_proof = |proof: Option<Vec<u8>>| Info {
        proof: proof.map(Hex),
        ..named.clone()
    };
    let check = |network: ChainProfile, proof: Option<Vec<u8>>| {
        let info = with_proof(proof);
        let outcome = info.proved(network);
        (identity_input(network, &info), outcome)
    };
    let (input, outcome) = check(regtest, None);
    assert!(!outcome.unwrap());
    f.vector("proof/absent", IDENTITY, input, json!({ "valid": false }));
    for (name, network, proof) in [
        ("wrong-network", ChainProfile::Core30Signet, proof.clone()),
        ("bit-flipped", regtest, flipped(&proof)),
        ("63-bytes", regtest, proof[..63].to_vec()),
        ("65-bytes", regtest, [proof.clone(), vec![0]].concat()),
    ] {
        let (input, outcome) = check(network, Some(proof));
        refuse(
            f,
            &format!("proof/refuse-{name}"),
            IDENTITY,
            input,
            outcome.is_err(),
        );
    }

    let pinned = Pinned::of(&named).unwrap().unwrap();
    pinned.verify(&named.address, regtest).unwrap();
    f.vector(
        "pinned/of-info",
        IDENTITY,
        identity_input(regtest, &named),
        json!({ "valid": true, "pinned": serde_json::to_value(&pinned).unwrap() }),
    );
    assert!(pinned
        .verify(&named.address, ChainProfile::Core30Signet)
        .is_err());
    let id = h(k0.id());
    for (name, count) in [("64", MAX_PINNED), ("65", MAX_PINNED + 1)] {
        let wire = Pinned {
            keysets: vec![Hex(k0.id().to_vec()); count],
            nostr: None,
            proof: Hex(proof.clone()),
        };
        let input = json!({ "keysets": vec![id.clone(); count] });
        match wire.ids() {
            Ok(ids) if count == MAX_PINNED => f.vector(
                &format!("pinned/ids-{name}"),
                IDENTITY,
                input,
                json!({ "valid": true, "count": ids.len() }),
            ),
            read => refuse(
                f,
                &format!("pinned/refuse-ids-{name}"),
                IDENTITY,
                input,
                read.is_err() && count > MAX_PINNED,
            ),
        }
    }
}

fn info_document(f: &mut File) {
    let regtest = ChainProfile::Core30DefaultRegtest;
    let timing = Timing::default();
    let terms = |checkpoint: Option<&Checkpoint>, reads: Option<Reads>| {
        let mut input = json!({
            "hub_seed": h(HUB_SEED),
            "hub_index": 0,
            "fees": fees_in(&policy().fees()),
            "timing": {
                "window": timing.window,
                "reaction": timing.reaction,
                "min_depth": timing.min_depth,
                "tx_min_depth": timing.tx_min_depth,
                "max_headers": timing.max_headers,
            },
        });
        if let Some(checkpoint) = checkpoint {
            input["network"] = json!(regtest.tag());
            input["checkpoint"] = json!(h(checkpoint.to_bytes()));
        }
        if let Some(reads) = reads {
            input["reads"] = json!({
                "outputs": reads.outputs,
                "tx_lock_bytes": reads.tx_lock_bytes,
                "point_locks": reads.point_locks,
            });
        }
        input
    };

    let (_dir, bare) = hub(false, None);
    let advertised = bare.advertise().unwrap();
    assert!(advertised.proof.is_none() && advertised.locks.is_none());
    f.vector(
        "info/no-chain",
        INFO,
        terms(None, None),
        json!({ "info": serde_json::to_value(&advertised).unwrap() }),
    );

    let wide = Reads::wide(100_000).with_point_locks();
    let mut proved = None;
    for (name, reads) in [("regtest", None), ("wide", Some(wide))] {
        let (_dir, hub) = hub(true, reads);
        let mut info = hub.advertise().unwrap();
        let identity = info.identity(regtest).unwrap();
        let name = format!("info/{name}");
        if let Some(kept) = f.kept(&name, "proof") {
            let mut with_kept = info.clone();
            with_kept.proof = Some(Hex(kept));
            if with_kept.proved(regtest).unwrap_or(false) {
                info = with_kept;
            }
        }
        assert!(info.proved(regtest).unwrap());
        let mut input = terms(Some(&genesis()), reads);
        input["proof"] = json!(h(&info.proof.as_ref().unwrap().0));
        f.vector(
            &name,
            INFO,
            input,
            json!({
                "valid": true,
                "identity": h(identity),
                "info": serde_json::to_value(&info).unwrap(),
            }),
        );
        proved.get_or_insert(info);
    }
    let base = proved.unwrap();
    let identity = base.identity(regtest).unwrap();

    let mut full = base.clone();
    full.software = Some(Software {
        name: "licash-hub".into(),
        version: "0".into(),
        revision: Some("0123abc".into()),
    });
    full.tweaks = Some(800_000);
    full.relays = vec![
        "wss://relay.example".into(),
        "wss://relay.example/two".into(),
    ];
    full.urls = vec![
        "https://hub.example".into(),
        "http://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion".into(),
    ];
    full.keeping = Some(inbox::Terms {
        min_fee: Msat::from_msat(1_000),
        kept_for: 126_230_400,
    });
    full.backups = Some(backups::Terms {
        price: Msat::from_msat(2_000),
        kept_for: 7_776_000,
    });
    full.contracts = Some(Contracts {
        mock: false,
        range: contract_range(),
        funds: Some(1_000_000),
        full: false,
        windows: Some(windows()),
    });
    full.max_outputs = Some(32);
    full.features.push(inbox::FEATURE_NOTE.into());
    assert_eq!(full.identity(regtest).unwrap(), identity);
    assert!(full.proved(regtest).unwrap());
    let fields = serde_json::to_value(&full).unwrap();
    let mut extra = fields.clone();
    for key in [
        "keysets", "address", "fees", "locks", "nostr", "proof", "protocol",
    ] {
        extra.as_object_mut().unwrap().remove(key);
    }
    f.vector(
        "info/optional-fields-leave-identity",
        INFO,
        json!({
            "info": serde_json::to_value(&base).unwrap(),
            "added": extra,
        }),
        json!({
            "valid": true,
            "identity": h(identity),
            "info": fields,
        }),
    );
}

fn parts_of_info(f: &mut File) {
    for (name, revision) in [("with-revision", Some("0123abc")), ("without", None)] {
        let software = Software {
            name: "licash-hub".into(),
            version: "0".into(),
            revision: revision.map(str::to_owned),
        };
        f.vector(
            &format!("software/{name}"),
            "`software`",
            json!({ "name": "licash-hub", "version": "0", "revision": revision }),
            json!({ "json": serde_json::to_value(software).unwrap() }),
        );
    }

    let locks = |tx: Option<u32>, min_depth: u32| Locks {
        checkpoint: Hex(genesis().to_bytes()),
        height: 0,
        window: 144,
        reaction: 6,
        min_depth,
        max_headers: 4032,
        tx_min_depth: tx,
    };
    for (name, tx, min_depth) in [
        ("stated", Some(6), 3),
        ("absent", None, 3),
        ("absent-least-one", None, 0),
        ("stated-zero", Some(0), 3),
    ] {
        let locks = locks(tx, min_depth);
        f.vector(
            &format!("locks/tx-depth-{name}"),
            "`locks`",
            json!({ "min_depth": min_depth, "tx_min_depth": tx }),
            json!({ "tx_depth": locks.tx_depth(), "json": serde_json::to_value(&locks).unwrap() }),
        );
    }

    let own = ContractRange {
        year_blocks: 1_051_200,
        own_setup_fee: Some(500),
        ..contract_range()
    };
    let mut range_json = serde_json::to_value(contract_range()).unwrap();
    assert!(range_json.get("year_blocks").is_none() && range_json.get("own_setup_fee").is_none());
    f.vector(
        "contracts/range-example",
        "`contracts`",
        json!({
            "min_cap": 131071, "max_cap": 134217727, "min_blocks": 432, "max_blocks": 26280,
            "per_coin": 4294967295u32, "reserve": "20000", "fee": "3000",
            "ppm_year": 10000, "ppm_year_funded": 0,
        }),
        json!({ "json": range_json }),
    );
    range_json = serde_json::to_value(own).unwrap();
    f.vector(
        "contracts/range-year-blocks-and-own-setup",
        "`contracts`",
        json!({
            "min_cap": 131071, "max_cap": 134217727, "min_blocks": 432, "max_blocks": 26280,
            "per_coin": 4294967295u32, "reserve": "20000", "fee": "3000",
            "ppm_year": 10000, "ppm_year_funded": 0,
            "year_blocks": 1051200, "own_setup_fee": "500",
        }),
        json!({ "json": range_json }),
    );
    let mut absent = serde_json::to_value(contract_range()).unwrap();
    absent.as_object_mut().unwrap().remove("year_blocks");
    let read: ContractRange = serde_json::from_value(absent.clone()).unwrap();
    f.vector(
        "contracts/range-read-default-year",
        "`contracts`",
        json!({ "range": absent }),
        json!({ "valid": true, "year_blocks": read.year_blocks }),
    );
    let contracts = |full: bool, funds: Option<u32>, windows: Option<ContractWindows>| Contracts {
        mock: false,
        range: contract_range(),
        funds,
        full,
        windows,
    };
    for (name, value) in [
        ("minimal", contracts(false, None, None)),
        ("full", contracts(true, Some(0), Some(windows()))),
        (
            "funds-and-windows",
            contracts(false, Some(1_000_000), Some(windows())),
        ),
    ] {
        f.vector(
            &format!("contracts/info-{name}"),
            "`contracts`",
            json!({
                "mock": false,
                "full": value.full,
                "funds": value.funds,
                "windows": value.windows.map(|w| json!({
                    "response": w.response, "contest": w.contest, "assert": w.assert,
                    "challenge": w.challenge, "answer": w.answer,
                })),
            }),
            json!({ "json": serde_json::to_value(value).unwrap() }),
        );
    }
    let cases = [
        ("hub-part", contract_range(), 1_000_000, 26_280, 0),
        (
            "both-parts",
            ContractRange {
                ppm_year_funded: 4_000,
                ..contract_range()
            },
            1_000_000,
            10_000,
            250_000,
        ),
        ("rounded-down", contract_range(), 131_071, 432, 0),
        (
            "year-blocks",
            ContractRange {
                year_blocks: 1_051_200,
                ..contract_range()
            },
            1_000_000,
            26_280,
            0,
        ),
    ];
    for (name, range, cap, blocks, funded) in cases {
        let fee = range.fee(cap, blocks, funded);
        f.vector(
            &format!("contracts/fee-{name}"),
            "`contracts`",
            json!({
                "range": serde_json::to_value(range).unwrap(),
                "cap": cap, "blocks": blocks, "funded": funded,
            }),
            json!({
                "opening": dec(fee.opening),
                "interest": dec(fee.interest),
                "interest_funded": dec(fee.interest_funded),
                "total": dec(fee.total()),
                "price": dec(range.price(cap, blocks, funded)),
            }),
        );
    }

    let keeping = inbox::Terms {
        min_fee: Msat::from_msat(1_000),
        kept_for: 3_600,
    };
    f.vector(
        "keeping/terms",
        "`keeping`",
        json!({ "min_fee_msat": "1000", "kept_for_secs": 3600 }),
        json!({ "json": serde_json::to_value(keeping).unwrap() }),
    );
    let default: inbox::Terms = serde_json::from_str(r#"{"min_fee_msat":1000}"#).unwrap();
    f.vector(
        "keeping/kept-for-default",
        "`keeping`",
        json!({ "body": r#"{"min_fee_msat":1000}"# }),
        json!({ "valid": true, "kept_for_secs": default.kept_for.to_string() }),
    );
    refuse(
        f,
        "keeping/refuse-no-min-fee",
        "`keeping`",
        json!({ "body": r#"{"kept_for_secs":3600}"# }),
        serde_json::from_str::<inbox::Terms>(r#"{"kept_for_secs":3600}"#).is_err(),
    );
    let backup = backups::Terms {
        price: Msat::from_msat(2_000),
        kept_for: 7_776_000,
    };
    f.vector(
        "backups/terms",
        "`backups`",
        json!({ "price_msat": "2000", "kept_for_secs": 7776000 }),
        json!({ "json": serde_json::to_value(backup).unwrap() }),
    );
    refuse(
        f,
        "backups/refuse-no-kept-for",
        "`backups`",
        json!({ "body": r#"{"price_msat":2000}"# }),
        serde_json::from_str::<backups::Terms>(r#"{"price_msat":2000}"#).is_err(),
    );

    let urls = [
        "wss://relay.example",
        "wss://relay.example:443/nostr",
        "wss://1.1.1.1",
        "ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion",
        "wss://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion:8080",
        "ws://relay.example",
        "https://relay.example",
        "wss://127.0.0.1:7777",
        "wss://localhost",
        "wss://relay.local",
        "wss://10.0.0.5",
        "wss://[::1]",
        "wss://user:pass@relay.example",
        "not a url",
    ];
    for (i, url) in urls.iter().enumerate() {
        f.vector(
            &format!("relays/remote-{i}"),
            "`relays`",
            json!({ "url": url }),
            json!({ "valid": host::remote_relay(url) }),
        );
    }
    let mut info = minimal_info();
    info.relays = urls.iter().map(|u| u.to_string()).collect();
    for (name, network) in [
        ("bitcoin", ChainProfile::Core30Mainnet),
        ("regtest", ChainProfile::Core30DefaultRegtest),
    ] {
        f.vector(
            &format!("relays/mailbox-{name}"),
            "`relays`",
            json!({ "network": network.tag(), "relays": urls }),
            json!({ "relays": info.mailbox_relays(network) }),
        );
    }
    let many: Vec<String> = (0..MAX_RELAYS + 2)
        .map(|i| format!("wss://r{i}.example"))
        .collect();
    let read = read_info(json!({
        "keysets": [], "address": h(hub_owner().address().to_bytes()),
        "fees": {}, "relays": many,
    }));
    assert_eq!(read.relays, many[..MAX_RELAYS]);
    f.vector(
        "relays/first-eight",
        "`relays`",
        json!({ "relays": many }),
        json!({ "valid": true, "relays": read.relays }),
    );
}

fn versions(f: &mut File) {
    let told = serde_json::to_value(minimal_info()).unwrap()["protocol"].clone();
    assert_eq!(told, json!(PROTOCOL));
    f.vector(
        "protocol/stated",
        "Protocol version",
        json!({}),
        json!({ "protocol": told }),
    );
    let mut body = serde_json::to_value(minimal_info()).unwrap();
    body.as_object_mut().unwrap().remove("protocol");
    let read = read_info(body.clone());
    assert_eq!(read.protocol, None);
    f.vector(
        "protocol/absent",
        "Protocol version",
        json!({ "info": body }),
        json!({ "valid": true, "protocol": read.protocol }),
    );
    f.vector(
        "features/names",
        "Features",
        json!({}),
        json!({
            "refund_released": FEATURE_REFUND_RELEASED,
            "lock_void": FEATURE_LOCK_VOID,
            "tx_locks": FEATURE_TX_LOCKS,
            "point_locks": FEATURE_POINT_LOCKS,
            "dust_donations": FEATURE_DUST_DONATIONS,
            "note": inbox::FEATURE_NOTE,
            "forced_disputes": FEATURE_FORCED_DISPUTES,
        }),
    );
    for (name, told) in [
        ("absent", None),
        ("sixteen", Some(16)),
        ("thirty-two", Some(32)),
        ("sixty-four", Some(64)),
        ("past-the-most", Some(1_000)),
    ] {
        let info = Info {
            max_outputs: told,
            ..minimal_info()
        };
        f.vector(
            &format!("outputs/allowed-{name}"),
            "Limits the info states",
            json!({ "max_outputs": told }),
            json!({ "allowed": info.outputs_allowed() }),
        );
    }
    for (name, reads) in [
        ("legacy", Reads::outputs(16)),
        ("below-legacy", Reads::outputs(4)),
        ("wide", Reads::wide(100_000)),
    ] {
        let (_dir, hub) = hub(false, Some(reads));
        f.vector(
            &format!("outputs/hub-{name}"),
            "Limits the info states",
            json!({ "reads": { "outputs": reads.outputs } }),
            json!({
                "max_outputs": hub.max_outputs(),
                "advertised": serde_json::to_value(hub.advertise().unwrap().max_outputs).unwrap(),
            }),
        );
    }
}

fn fees(f: &mut File) {
    let example = fees_of(100, 200, 300, 100);
    let json = serde_json::to_value(example).unwrap();
    let read: Fees = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(read, example);
    f.vector(
        "fees/json-example",
        FEES_INFO,
        json!({ "fees": fees_in(&example) }),
        json!({ "json": json }),
    );
    let flat = fees_of(100, 200, 300, 0);
    let json = serde_json::to_value(flat).unwrap();
    assert!(json.get("output_msat").is_none());
    f.vector(
        "fees/output-left-out-when-zero",
        FEES_INFO,
        json!({ "fees": fees_in(&flat) }),
        json!({ "json": json }),
    );
    for (name, body) in [
        ("empty", "{}"),
        ("spend-only", r#"{"spend":{"base_msat":5}}"#),
    ] {
        let read: Fees = serde_json::from_str(body).unwrap();
        f.vector(
            &format!("fees/read-absent-{name}"),
            FEES_INFO,
            json!({ "body": body }),
            json!({ "valid": true, "fees": fees_in(&read) }),
        );
    }
    for (name, body) in [
        ("base", r#"{"spend":{"base":100}}"#),
        ("base-sat", r#"{"lock":{"base_sat":1}}"#),
        ("empty-spend", r#"{"spend":{}}"#),
    ] {
        refuse(
            f,
            &format!("fees/refuse-{name}"),
            FEES_INFO,
            json!({ "body": body }),
            serde_json::from_str::<Fees>(body).is_err(),
        );
    }

    let due = |fees: &Fees, branch: &str| match branch {
        "spend" => fees.spending(),
        "lock" => fees.locking(),
        _ => fees.refunding(),
    };
    let cases = [
        ("spend-4", example, "spend", 4, 0),
        ("pay-5", example, "lock", 5, 0),
        ("refund-5", example, "refund", 5, 0),
        ("spend-0", example, "spend", 0, 0),
        ("no-output-fee", flat, "lock", 7, 0),
        (
            "saturates-on-outputs",
            fees_of(1, 1, 1, u64::MAX),
            "spend",
            2,
            0,
        ),
        (
            "saturates-on-base",
            fees_of(u64::MAX, 1, 1, 1),
            "spend",
            1,
            0,
        ),
        ("keeping-raises", example, "spend", 1, 1_000),
        ("keeping-below-due", example, "spend", 4, 400),
    ];
    for (name, fees, branch, outputs, least) in cases {
        let note_fee = due(&fees, branch).at_least(Msat::from_msat(least));
        let owed = note_fee.due(outputs);
        let mut input = json!({ "fees": fees_in(&fees), "branch": branch, "outputs": outputs });
        if least > 0 {
            input["least"] = dec(least);
        }
        f.vector(
            &format!("branch/{name}"),
            BRANCH,
            input,
            json!({ "due": msat(owed) }),
        );
    }

    let ceiling = fees_of(1_000, 2_000, 3_000, 100);
    for (name, fees) in [
        ("equal", ceiling),
        ("below", fees_of(1, 2, 3, 0)),
        ("spend-above", fees_of(1_001, 2_000, 3_000, 100)),
        ("output-above", fees_of(1_000, 2_000, 3_000, 101)),
        ("sum-below-one-above", fees_of(1_001, 1, 1, 0)),
    ] {
        f.vector(
            &format!("ceiling/{name}"),
            "Fees that rise",
            json!({ "fees": fees_in(&fees), "ceiling": fees_in(&ceiling) }),
            json!({ "above": fees.above(&ceiling) }),
        );
    }
    let (a, b) = (fees_of(10, 20, 30, 4), fees_of(15, 5, 30, 1));
    f.vector(
        "ceiling/least-of-each",
        "Fees that rise",
        json!({ "a": fees_in(&a), "b": fees_in(&b) }),
        json!({ "fees": fees_in(&a.least(&b)) }),
    );

    f.vector(
        "dust/most",
        "Dust donations",
        json!({}),
        json!({ "most_msat": msat(DUST_DONATION_MOST) }),
    );

    let fee = |base: u64, ppm: u64| Fee {
        base: Msat::from_msat(base),
        ppm,
    };
    let json = serde_json::to_value(fee(100, 100)).unwrap();
    f.vector(
        "shape/json",
        SHAPE,
        json!({ "base_msat": "100", "ppm": "100" }),
        json!({ "json": json }),
    );
    refuse(
        f,
        "shape/refuse-no-ppm",
        SHAPE,
        json!({ "body": r#"{"base_msat":100}"# }),
        serde_json::from_str::<Fee>(r#"{"base_msat":100}"#).is_err(),
    );
    let amounts = [
        ("example-10-sat", fee(100, 100), 10_000),
        ("rounds-up", fee(0, 1), 1),
        ("exact", fee(5, 1_000_000), 7),
        ("zero-amount", fee(100, 100), 0),
        ("million-ppm", fee(0, 1_000_000), 123_456),
        ("quotient-past-u64", fee(0, u64::MAX), u64::MAX),
        ("sum-saturates", fee(u64::MAX, 1_000_000), 1),
        ("large-exact", fee(0, 1_000_000), u64::MAX),
    ];
    for (name, fee, amount) in amounts {
        f.vector(
            &format!("shape/msat-{name}"),
            SHAPE,
            json!({ "base_msat": dec(fee.base.msat()), "ppm": dec(fee.ppm), "amount_msat": dec(amount) }),
            json!({ "fee_msat": msat(fee.due(Msat::from_msat(amount))) }),
        );
    }
    let sats = [
        ("example-10000", fee(100, 100), 10_000),
        ("rounds-up-to-a-satoshi", fee(1, 0), 1),
        ("exact-satoshi", fee(1_000, 0), 1),
        ("zero", fee(0, 0), 0),
        ("saturated-fee", fee(u64::MAX, 0), 1),
        ("last-fitting", fee(0, 1_000_000), u64::MAX / 1_000),
        ("amount-past-u64", fee(0, 1_000_000), u64::MAX / 1_000 + 1),
    ];
    for (name, fee, sat) in sats {
        f.vector(
            &format!("shape/sat-{name}"),
            SHAPE,
            json!({ "base_msat": dec(fee.base.msat()), "ppm": dec(fee.ppm), "sat": dec(sat) }),
            json!({ "fee_sat": fee.due_sat(sat).map(dec) }),
        );
    }
}
