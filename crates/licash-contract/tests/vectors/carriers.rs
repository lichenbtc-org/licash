//! `09-claim-carriers.json`: chapter 09, `docs/spec/09-claim.md`, the carriers of a claim on Bitcoin.

use crate::harness::File;
use hex::encode as h;
use licash_contract::dispute::envelope_tree;
use licash_statement::{
    btc::{self, merkle_root, parse_witness_tx, sha256d},
    carried, carried_in_leaves, claim_script, envelope_script, enveloped, pushes, SlotSpend,
    CARRIER_BUDGET, CARRIER_PUSH, SLOT_VOUT,
};
use lichen_btc::bitcoin::{
    absolute::LockTime,
    consensus::encode::serialize,
    hashes::{sha256, Hash, HashEngine},
    key::Keypair,
    secp256k1::{Scalar, SECP256K1},
    taproot::{LeafVersion, TapLeafHash},
    transaction::Version,
    Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid, Witness,
};
use serde_json::{json, Value};

const KEY_SECRET: [u8; 32] = [7; 32];
const OTHER_KEY: [u8; 32] = [0x33; 32];
const SLOT_TXID: [u8; 32] = [0x51; 32];
const PUSHES: &str = "Pushes";
const LEAF: &str = "The leaf carrier (graph id 15 and above)";
const NULLDATA: &str = "The nulldata carrier (below graph id 15)";

fn keypair() -> Keypair {
    Keypair::from_seckey_slice(SECP256K1, &KEY_SECRET).unwrap()
}

fn key() -> [u8; 32] {
    keypair().x_only_public_key().0.serialize()
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn tagged(tag: &str, parts: &[&[u8]]) -> [u8; 32] {
    let tag = sha256::Hash::hash(tag.as_bytes()).to_byte_array();
    let mut engine = sha256::Hash::engine();
    engine.input(&tag);
    engine.input(&tag);
    parts.iter().for_each(|p| engine.input(p));
    sha256::Hash::from_engine(engine).to_byte_array()
}

fn compact_size(n: usize) -> Vec<u8> {
    match n {
        0..=0xfc => vec![n as u8],
        0xfd..=0xffff => [&[0xfd][..], &(n as u16).to_le_bytes()].concat(),
        _ => [&[0xfe][..], &(n as u32).to_le_bytes()].concat(),
    }
}

fn slot() -> OutPoint {
    OutPoint {
        txid: Txid::from_byte_array(SLOT_TXID),
        vout: SLOT_VOUT,
    }
}

fn spending(inputs: Vec<(OutPoint, Vec<Vec<u8>>)>, outputs: Vec<Vec<u8>>) -> Transaction {
    Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: inputs
            .into_iter()
            .map(|(previous_output, stack)| TxIn {
                previous_output,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::from_slice(&stack),
            })
            .collect(),
        output: outputs
            .into_iter()
            .map(|script| TxOut {
                value: Amount::ZERO,
                script_pubkey: ScriptBuf::from_bytes(script),
            })
            .collect(),
    }
}

fn bare(tx: &Transaction) -> Vec<u8> {
    let mut bare = tx.clone();
    bare.input
        .iter_mut()
        .for_each(|i| i.witness = Witness::new());
    serialize(&bare)
}

fn control(first: u8, siblings: usize) -> Vec<u8> {
    let mut c = vec![first];
    c.extend([0x5a; 32]);
    c.extend(vec![0x6b; 32 * siblings]);
    c
}

fn leaf_input(script: Vec<u8>, control: Vec<u8>, annex: bool) -> (OutPoint, Vec<Vec<u8>>) {
    let mut stack = vec![vec![1; 64], script, control];
    if annex {
        stack.push(vec![0x50, 1, 2, 3]);
    }
    (
        OutPoint {
            txid: Txid::from_byte_array([0x77; 32]),
            vout: 0,
        },
        stack,
    )
}

fn publish_input() -> (OutPoint, Vec<Vec<u8>>) {
    (slot(), vec![vec![1; 64], vec![0x51], control(0xc0, 1)])
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + 3) as u8).collect()
}

#[test]
fn claim_carriers() {
    let mut f = File::new("09-claim-carriers", "09-claim.md");
    pushes_vectors(&mut f);
    budget(&mut f);
    reader(&mut f);
    envelope_vectors(&mut f);
    leaves(&mut f);
    nulldata(&mut f);
    slots(&mut f);
    f.check();
}

fn pushes_vectors(f: &mut File) {
    let x = key();
    let mut cases: Vec<(String, Vec<u8>)> = vec![("empty".into(), vec![])];
    for byte in [0x01, 0x10, 0x11, 0x00, 0x81, 0x80] {
        cases.push((format!("one-byte-{byte:02x}"), vec![byte]));
    }
    cases.push(("two-bytes-0x81-0x01".into(), vec![0x81, 1]));
    for n in [2, 75, 76, 255, 256, 520, 521, 1040, 1041] {
        cases.push((format!("{n}-bytes"), pattern(n)));
    }
    cases.push(("last-chunk-one-byte-0x05".into(), {
        let mut b = pattern(520);
        b.push(5);
        b
    }));
    cases.push(("last-chunk-one-byte-0x81".into(), {
        let mut b = pattern(520);
        b.push(0x81);
        b
    }));
    for (name, bytes) in cases {
        let nulldata = claim_script(&bytes).unwrap();
        let envelope = envelope_script(&x, &bytes).unwrap();
        assert_eq!(nulldata[0], 0x6a);
        assert_eq!(pushes(&nulldata).unwrap().concat(), bytes);
        assert_eq!(enveloped(&envelope).unwrap(), bytes);
        assert!(pushes(&nulldata)
            .unwrap()
            .iter()
            .all(|p| p.len() <= CARRIER_PUSH));
        f.vector(
            &format!("push/{name}"),
            PUSHES,
            json!({ "bytes": h(&bytes), "key": h(x) }),
            json!({ "envelope": h(&envelope), "nulldata": h(&nulldata) }),
        );
    }
}

fn budget(f: &mut File) {
    let x = key();
    let fill = |n: usize| vec![0xab; n];
    let largest = |script: &dyn Fn(&[u8]) -> Option<Vec<u8>>| {
        (0..CARRIER_BUDGET)
            .rev()
            .find(|n| script(&fill(*n)).is_some())
            .unwrap()
    };
    let nulldata = largest(&claim_script);
    let envelope = largest(&|b| envelope_script(&x, b));
    let input = |n: usize| json!({ "fill": "ab", "key": h(x), "length": n });
    for (name, n, script) in [
        (
            "nulldata-largest",
            nulldata,
            claim_script(&fill(nulldata)).unwrap(),
        ),
        (
            "envelope-largest",
            envelope,
            envelope_script(&x, &fill(envelope)).unwrap(),
        ),
    ] {
        assert!(script.len() <= CARRIER_BUDGET);
        f.vector(
            &format!("budget/{name}"),
            PUSHES,
            input(n),
            json!({
                "script_length": script.len(),
                "script_sha256": h(sha256::Hash::hash(&script).to_byte_array()),
                "valid": true,
            }),
        );
    }
    for (name, n, nulldata_ok, envelope_ok) in [
        ("nulldata-script-above", nulldata + 1, false, false),
        ("envelope-script-above", envelope + 1, true, false),
        ("filing-of-100000-bytes", CARRIER_BUDGET, false, false),
    ] {
        assert_eq!(claim_script(&fill(n)).is_some(), nulldata_ok);
        assert_eq!(envelope_script(&x, &fill(n)).is_some(), envelope_ok);
        let carrier = if name.starts_with("envelope") {
            "envelope"
        } else {
            "nulldata"
        };
        let mut input = input(n);
        input["carrier"] = json!(carrier);
        if name.starts_with("filing") {
            assert!(claim_script(&fill(n)).is_none());
            assert!(envelope_script(&x, &fill(n)).is_none());
        }
        f.vector(
            &format!("budget/refuse-{name}"),
            PUSHES,
            input,
            valid(false),
        );
    }
}

fn reader(f: &mut File) {
    let x = key();
    let pushes_case = |f: &mut File, name: &str, script: Vec<u8>| {
        let read = pushes(&script);
        let output = match &read {
            Some(list) => json!({
                "pushes": list.iter().map(h).collect::<Vec<_>>(), "valid": true,
            }),
            None => valid(false),
        };
        f.vector(
            &format!("reader/{name}"),
            PUSHES,
            json!({ "script": h(&script) }),
            output,
        );
        read.is_some()
    };
    let accepted = [
        ("op-0-is-empty", vec![0x6a, 0x00]),
        ("op-1negate", vec![0x6a, 0x4f]),
        ("op-1-and-op-16", vec![0x6a, 0x51, 0x60]),
        ("direct-push", vec![0x6a, 0x02, 0xaa, 0xbb]),
        ("nothing-after-op-return", vec![0x6a]),
        ("pushdata1-not-minimal", vec![0x6a, 0x4c, 0x02, 0xaa, 0xbb]),
        (
            "pushdata2-not-minimal",
            vec![0x6a, 0x4d, 0x02, 0x00, 0xaa, 0xbb],
        ),
        (
            "pushdata4-not-minimal",
            vec![0x6a, 0x4e, 0x02, 0x00, 0x00, 0x00, 0xaa, 0xbb],
        ),
        ("pushdata-of-one-byte-not-minimal", vec![0x6a, 0x01, 0x05]),
        (
            "pushes-of-the-largest-size",
            [&[0x6a, 0x4d, 0x08, 0x02][..], &[0x11; 520]].concat(),
        ),
    ];
    for (name, script) in accepted {
        assert!(pushes_case(f, name, script), "{name}");
    }
    let refused = [
        (
            "push-above-520",
            [&[0x6a, 0x4d, 0x09, 0x02][..], &[0x11; 521]].concat(),
        ),
        (
            "pushdata4-above-520",
            [&[0x6a, 0x4e, 0x09, 0x02, 0x00, 0x00][..], &[0x11; 521]].concat(),
        ),
        ("other-opcode", vec![0x6a, 0x02, 0xaa, 0xbb, 0x76]),
        ("op-checksig", vec![0x6a, 0xac]),
        ("truncated-push", vec![0x6a, 0x03, 0xaa, 0xbb]),
        ("truncated-pushdata1", vec![0x6a, 0x4c]),
        ("truncated-pushdata2", vec![0x6a, 0x4d, 0x01]),
        ("truncated-pushdata4", vec![0x6a, 0x4e, 0x01, 0x00, 0x00]),
        ("not-op-return", vec![0x51, 0x02, 0xaa, 0xbb]),
        ("empty-script", vec![]),
    ];
    for (name, script) in refused {
        assert!(!pushes_case(f, &format!("refuse-{name}"), script), "{name}");
    }

    let envelope_case = |f: &mut File, name: &str, script: Vec<u8>, ok: bool| {
        let read = enveloped(&script);
        assert_eq!(read.is_some(), ok, "{name}");
        let output = match read {
            Some(bytes) => json!({ "bytes": h(bytes), "valid": true }),
            None => valid(false),
        };
        f.vector(
            &format!("envelope-reader/{name}"),
            LEAF,
            json!({ "script": h(&script) }),
            output,
        );
    };
    let open: [u8; 3] = [0xac, 0x00, 0x63];
    let leaf = |key: &[u8], open: &[u8], pushes: &[u8], close: &[u8]| {
        [&[0x20][..], key, open, pushes, close].concat()
    };
    let other = Keypair::from_seckey_slice(SECP256K1, &OTHER_KEY)
        .unwrap()
        .x_only_public_key()
        .0
        .serialize();
    let body = [0x03, 0xaa, 0xbb, 0xcc, 0x00, 0x51, 0x4c, 0x01, 0x09];
    envelope_case(f, "reference-key", leaf(&x, &open, &body, &[0x68]), true);
    envelope_case(f, "any-key", leaf(&other, &open, &body, &[0x68]), true);
    envelope_case(f, "no-pushes", leaf(&x, &open, &[], &[0x68]), true);
    envelope_case(
        f,
        "refuse-wrong-open",
        leaf(&x, &[0xac, 0x00, 0x64], &body, &[0x68]),
        false,
    );
    envelope_case(
        f,
        "refuse-wrong-close",
        leaf(&x, &open, &body, &[0x69]),
        false,
    );
    envelope_case(f, "refuse-no-close", leaf(&x, &open, &body, &[]), false);
    envelope_case(
        f,
        "refuse-opcode-in-pushes",
        leaf(&x, &open, &[0x03, 0xaa, 0xbb, 0xcc, 0x76], &[0x68]),
        false,
    );
    envelope_case(
        f,
        "refuse-push-above-520",
        leaf(
            &x,
            &open,
            &[&[0x4d, 0x09, 0x02][..], &[0x11; 521]].concat(),
            &[0x68],
        ),
        false,
    );
    envelope_case(
        f,
        "refuse-key-push-of-31-bytes",
        [&[0x1f][..], &x[..31], &open, &body, &[0x68]].concat(),
        false,
    );
    envelope_case(
        f,
        "refuse-trailing-byte",
        leaf(&x, &open, &body, &[0x68, 0x68]),
        false,
    );
}

fn envelope_vectors(f: &mut File) {
    let pair = keypair();
    let internal = key();
    let cases = [
        ("empty", vec![]),
        ("one-byte", vec![9]),
        ("520-bytes", pattern(520)),
        ("1041-bytes", pattern(1041)),
    ];
    for (name, bytes) in cases {
        let tree = envelope_tree(&pair, &bytes).unwrap();
        let script = envelope_script(&internal, &bytes).unwrap();
        assert_eq!(tree.leaf("envelope").unwrap().script.as_bytes(), script);
        let leaf = tagged("TapLeaf", &[&[0xc0], &compact_size(script.len()), &script]);
        assert_eq!(
            leaf,
            TapLeafHash::from_script(
                &ScriptBuf::from_bytes(script.clone()),
                LeafVersion::TapScript
            )
            .to_byte_array()
        );
        let tweak = tagged("TapTweak", &[&internal, &leaf]);
        let (output, parity) = pair
            .x_only_public_key()
            .0
            .add_tweak(SECP256K1, &Scalar::from_be_bytes(tweak).unwrap())
            .unwrap();
        let script_pubkey = tree.script_pubkey();
        assert_eq!(script_pubkey.as_bytes()[..2], [0x51, 0x20]);
        assert_eq!(script_pubkey.as_bytes()[2..], output.serialize());
        let control = tree.control_block("envelope").unwrap().serialize();
        assert_eq!(control.len(), 33);
        assert_eq!(
            control[0],
            0xc0 | u8::from(parity == lichen_btc::bitcoin::secp256k1::Parity::Odd)
        );
        assert_eq!(control[1..], internal);
        f.vector(
            &format!("leaf/tree-{name}"),
            LEAF,
            json!({ "bytes": h(&bytes), "key": h(internal) }),
            json!({
                "control_block": h(&control), "leaf_hash": h(leaf), "output_key": h(output.serialize()),
                "script": h(&script), "script_pubkey": h(script_pubkey.as_bytes()),
                "tweak": h(tweak),
            }),
        );
    }
}

fn envelope(bytes: &[u8]) -> Vec<u8> {
    envelope_script(&key(), bytes).unwrap()
}

fn tx_vector(f: &mut File, name: &str, section: &str, tx: &Transaction) {
    let wire = serialize(tx);
    let parsed = parse_witness_tx(&wire).unwrap();
    let filing = carried_in_leaves(&parsed);
    f.vector(
        name,
        section,
        json!({ "tx": h(&wire) }),
        json!({ "filing": h(filing) }),
    );
}

fn leaves(f: &mut File) {
    let (a, b) = (pattern(40), pattern(700));
    let one = |script: Vec<u8>, control: Vec<u8>, annex: bool| {
        spending(
            vec![publish_input(), leaf_input(script, control, annex)],
            vec![vec![0x6a]],
        )
    };
    let carries = |tx: &Transaction, expect: &[u8]| {
        let wire = serialize(tx);
        assert_eq!(carried_in_leaves(&parse_witness_tx(&wire).unwrap()), expect);
    };
    let cases: Vec<(&str, Transaction, Vec<u8>)> = vec![
        (
            "one-envelope",
            one(envelope(&a), control(0xc0, 0), false),
            a.clone(),
        ),
        (
            "odd-parity-control-block",
            one(envelope(&a), control(0xc1, 0), false),
            a.clone(),
        ),
        (
            "control-block-with-a-path",
            one(envelope(&a), control(0xc0, 2), false),
            a.clone(),
        ),
        (
            "annex-left-out",
            one(envelope(&a), control(0xc0, 0), true),
            a.clone(),
        ),
        (
            "two-envelopes-in-input-order",
            spending(
                vec![
                    publish_input(),
                    leaf_input(envelope(&a), control(0xc0, 0), false),
                    leaf_input(envelope(&b), control(0xc1, 0), false),
                ],
                vec![vec![0x6a]],
            ),
            [a.clone(), b.clone()].concat(),
        ),
        (
            "another-key",
            one(
                envelope_script(
                    &Keypair::from_seckey_slice(SECP256K1, &OTHER_KEY)
                        .unwrap()
                        .x_only_public_key()
                        .0
                        .serialize(),
                    &a,
                )
                .unwrap(),
                control(0xc0, 0),
                false,
            ),
            a.clone(),
        ),
        (
            "script-that-is-not-an-envelope",
            one(vec![0x51], control(0xc0, 0), false),
            vec![],
        ),
        (
            "refuse-leaf-version",
            one(envelope(&a), control(0xc2, 0), false),
            vec![],
        ),
        (
            "refuse-control-block-of-34-bytes",
            one(envelope(&a), [control(0xc0, 0), vec![0]].concat(), false),
            vec![],
        ),
        (
            "refuse-control-block-of-32-bytes",
            one(envelope(&a), control(0xc0, 0)[..32].to_vec(), false),
            vec![],
        ),
        (
            "refuse-push-above-520",
            one(
                [
                    &[0x20][..],
                    &key(),
                    &[0xac, 0x00, 0x63, 0x4d, 0x09, 0x02],
                    &[0x11; 521],
                    &[0x68],
                ]
                .concat(),
                control(0xc0, 0),
                false,
            ),
            vec![],
        ),
        (
            "key-path-spend",
            spending(
                vec![(
                    OutPoint {
                        txid: Txid::from_byte_array([0x77; 32]),
                        vout: 0,
                    },
                    vec![vec![1; 64]],
                )],
                vec![vec![0x6a]],
            ),
            vec![],
        ),
        (
            "two-items-are-no-annex",
            spending(
                vec![(
                    OutPoint {
                        txid: Txid::from_byte_array([0x77; 32]),
                        vout: 0,
                    },
                    vec![envelope(&a), control(0xc0, 0)],
                )],
                vec![vec![0x6a]],
            ),
            a.clone(),
        ),
    ];
    for (name, tx, expect) in cases {
        carries(&tx, &expect);
        tx_vector(f, &format!("leaves/{name}"), LEAF, &tx);
    }
}

fn nulldata(f: &mut File) {
    let (a, b) = (pattern(90), pattern(600));
    let case = |f: &mut File, name: &str, outputs: Vec<Vec<u8>>| {
        let tx = spending(vec![publish_input()], outputs);
        let wire = bare(&tx);
        let parsed = btc::parse_tx(&wire).unwrap();
        let read = carried(&parsed);
        let output = match read {
            Some(filing) => json!({ "filing": h(filing), "valid": true }),
            None => valid(false),
        };
        f.vector(
            &format!("nulldata/{name}"),
            NULLDATA,
            json!({ "tx": h(&wire) }),
            output,
        );
        carried(&parsed).is_some()
    };
    assert!(case(f, "one-output", vec![claim_script(&a).unwrap()]));
    assert!(case(
        f,
        "outputs-in-order-skipping-change",
        vec![
            claim_script(&a).unwrap(),
            vec![0x51, 0x20, 1, 2, 3],
            claim_script(&b).unwrap(),
        ],
    ));
    assert!(case(f, "no-nulldata-output", vec![vec![0x51]]));
    assert!(!case(
        f,
        "refuse-output-not-pushes",
        vec![
            claim_script(&a).unwrap(),
            vec![0x6a, 0x02, 0xaa, 0xbb, 0x76]
        ],
    ));
    assert!(!case(
        f,
        "refuse-push-above-520",
        vec![[&[0x6a, 0x4d, 0x09, 0x02][..], &[0x11; 521]].concat()],
    ));
}

struct Block {
    header: [u8; 80],
    coinbase: Vec<u8>,
    path: Vec<[u8; 32]>,
    coinbase_path: Vec<[u8; 32]>,
    reserved: Option<[u8; 32]>,
    tx: Vec<u8>,
}

fn block(tx: &Transaction, leaf: bool) -> Block {
    let reserved = [0x5e; 32];
    let mut outputs = vec![vec![0x51]];
    let wire = if leaf { serialize(tx) } else { bare(tx) };
    if leaf {
        let wtxid_root = sha256d(&[[0u8; 32], sha256d(&wire)].concat());
        let commitment = sha256d(&[wtxid_root, reserved].concat());
        outputs.push([&[0x6a, 0x24, 0xaa, 0x21, 0xa9, 0xed][..], &commitment].concat());
    }
    let coinbase = spending(vec![(OutPoint::null(), vec![])], outputs);
    let coinbase = bare(&coinbase);
    let txid = sha256d(&bare(tx));
    let root = merkle_root(&sha256d(&coinbase), 0, &[txid]);
    let mut header = [0x24; 80];
    header[36..68].copy_from_slice(&root);
    Block {
        header,
        coinbase: coinbase.clone(),
        path: vec![if leaf { [0; 32] } else { sha256d(&coinbase) }],
        coinbase_path: vec![txid],
        reserved: leaf.then_some(reserved),
        tx: wire,
    }
}

fn slots(f: &mut File) {
    let leaf_tx = |outpoint: OutPoint| {
        spending(
            vec![
                (outpoint, vec![vec![1; 64], vec![0x51], control(0xc0, 1)]),
                leaf_input(envelope(&pattern(300)), control(0xc0, 0), false),
            ],
            vec![vec![0x6a]],
        )
    };
    let null_tx = |outpoint: OutPoint| {
        spending(
            vec![(outpoint, vec![vec![1; 64], vec![0x51], control(0xc0, 1)])],
            vec![claim_script(&pattern(300)).unwrap()],
        )
    };
    let other = OutPoint {
        txid: Txid::from_byte_array(SLOT_TXID),
        vout: SLOT_VOUT + 1,
    };
    let case = |f: &mut File, name: &str, leaf: bool, outpoint: OutPoint, flip: bool| {
        let tx = if leaf {
            leaf_tx(outpoint)
        } else {
            null_tx(outpoint)
        };
        let mut b = block(&tx, leaf);
        if flip {
            b.header[40] ^= 1;
        }
        let spend = SlotSpend {
            tx: b.tx.clone(),
            header: b.header,
            index: 1,
            path: b.path.clone(),
            coinbase: b.coinbase.clone(),
            coinbase_path: b.coinbase_path.clone(),
            reserved: b.reserved,
        };
        let slot_bytes = btc::OutPoint::from_bytes(&slot_bytes());
        let read = spend.carrying(&slot_bytes);
        let mut input = json!({
            "carrier": if leaf { "leaf" } else { "nulldata" },
            "coinbase": h(&b.coinbase), "coinbase_path": b.coinbase_path.iter().map(h).collect::<Vec<_>>(),
            "header": h(b.header), "index": 1, "path": b.path.iter().map(h).collect::<Vec<_>>(),
            "slot": h(slot_bytes.to_bytes()), "tx": h(&b.tx),
        });
        if let Some(r) = b.reserved {
            input["reserved"] = json!(h(r));
        }
        let output = match &read {
            Some(filing) => json!({ "filing": h(filing), "valid": true }),
            None => valid(false),
        };
        f.vector(
            &format!("slot/{name}"),
            "The carrier on Bitcoin",
            input,
            output,
        );
        read
    };
    let ours = slot();
    assert_eq!(
        case(f, "leaf-spends-the-slot", true, ours, false),
        Some(pattern(300))
    );
    assert_eq!(
        case(f, "nulldata-spends-the-slot", false, ours, false),
        Some(pattern(300))
    );
    assert_eq!(
        case(f, "leaf-refuse-another-outpoint", true, other, false),
        None
    );
    assert_eq!(
        case(f, "nulldata-refuse-another-outpoint", false, other, false),
        None
    );
    assert_eq!(
        case(f, "leaf-refuse-not-in-the-block", true, ours, true),
        None
    );
    assert_eq!(
        case(f, "nulldata-refuse-not-in-the-block", false, ours, true),
        None
    );
}

fn slot_bytes() -> [u8; 36] {
    let mut b = [0u8; 36];
    b[..32].copy_from_slice(&SLOT_TXID);
    b[32..].copy_from_slice(&SLOT_VOUT.to_le_bytes());
    b
}
