//! `18-chain-data.json`: chapter 18, `docs/spec/18-chain-data.md`.

use crate::harness::File;
use bitcoin::{
    absolute,
    bip158::BlockFilter,
    bip32::{DerivationPath, Xpriv},
    block::{Header, Version as BlockVersion},
    blockdata::constants::genesis_block,
    consensus,
    hashes::{sha256, sha256d, Hash, HashEngine},
    key::{Secp256k1, TweakedPublicKey},
    secp256k1::{All, Parity, PublicKey, Scalar, SecretKey, XOnlyPublicKey},
    transaction, Amount, Block, BlockHash, CompactTarget, CompressedPublicKey, Network,
    NetworkKind, OutPoint, PubkeyHash, Script, ScriptBuf, Sequence, Transaction, TxIn,
    TxMerkleNode, TxOut, Txid, Witness,
};
use hex::encode as h;
use licash_api::{BlockTweaks, Hex, MAX_TWEAK_BLOCKS, TWEAKS};
use licash_onchain::silent::{self, Keys, Scanner, CHANGE, K_MAX};
use serde_json::{json, Value};
use std::{collections::HashMap, str::FromStr, sync::OnceLock};

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const NUMS: &str = "50929b74c1a04954b78b4b6035e97a5e078a5a0f28ec96d547bfee9ace803ac0";
const KEYS: &str = "How a block's tweaks are computed";
const CANDIDATES: &str = "From a tweak to candidate output scripts";
const FALLBACK: &str = "Fallback outputs";
const ON_CHAIN: &str = "Finding the outputs on chain";
const WALLET: &str = "What a wallet MUST check";
const SCAN: &str = "Finding silent payments with tweaks";

fn secp() -> &'static Secp256k1<All> {
    static SECP: OnceLock<Secp256k1<All>> = OnceLock::new();
    SECP.get_or_init(Secp256k1::new)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn tagged(tag: &str, parts: &[&[u8]]) -> [u8; 32] {
    let tag = sha256::Hash::hash(tag.as_bytes());
    let mut engine = sha256::Hash::engine();
    engine.input(tag.as_ref());
    engine.input(tag.as_ref());
    for part in parts {
        engine.input(part);
    }
    sha256::Hash::from_engine(engine).to_byte_array()
}

fn scalar(bytes: [u8; 32]) -> SecretKey {
    SecretKey::from_slice(&bytes).expect("a hash in range")
}

fn secret(n: u8) -> SecretKey {
    SecretKey::from_slice(&[n; 32]).unwrap()
}

fn odd(secret: &SecretKey) -> bool {
    secret.x_only_public_key(secp()).1 == Parity::Odd
}

fn pk(secret: &SecretKey) -> PublicKey {
    secret.public_key(secp())
}

fn x_only(secret: &SecretKey) -> XOnlyPublicKey {
    secret.x_only_public_key(secp()).0
}

fn even(secret: &SecretKey) -> PublicKey {
    PublicKey::from_x_only_public_key(x_only(secret), Parity::Even)
}

fn p2tr(key: XOnlyPublicKey) -> ScriptBuf {
    ScriptBuf::new_p2tr_tweaked(TweakedPublicKey::dangerous_assume_tweaked(key))
}

fn not_a_point() -> [u8; 32] {
    let n = (1u8..)
        .find(|n| XOnlyPublicKey::from_slice(&[*n; 32]).is_err())
        .unwrap();
    [n; 32]
}

fn outpoint(n: u8, vout: u32) -> OutPoint {
    OutPoint::new(
        Txid::from_byte_array(sha256::Hash::hash(&[n]).to_byte_array()),
        vout,
    )
}

fn txin(op: OutPoint, script_sig: Vec<u8>, witness: &[Vec<u8>]) -> TxIn {
    TxIn {
        previous_output: op,
        script_sig: ScriptBuf::from_bytes(script_sig),
        sequence: Sequence::MAX,
        witness: Witness::from_slice(witness),
    }
}

fn hexes<T: AsRef<[u8]>>(items: &[T]) -> Vec<String> {
    items.iter().map(h).collect()
}

fn sig() -> Vec<u8> {
    vec![0x30; 71]
}

struct Spend {
    prevout: ScriptBuf,
    input: TxIn,
}

fn p2wpkh(secret: &SecretKey, op: OutPoint) -> Spend {
    let key = CompressedPublicKey(pk(secret));
    Spend {
        prevout: ScriptBuf::new_p2wpkh(&key.wpubkey_hash()),
        input: txin(op, vec![], &[sig(), key.to_bytes().to_vec()]),
    }
}

fn p2pkh(secret: &SecretKey, op: OutPoint) -> Spend {
    let key = CompressedPublicKey(pk(secret));
    let mut script_sig = [&[71u8][..], &sig(), &[33]].concat();
    script_sig.extend(key.to_bytes());
    Spend {
        prevout: ScriptBuf::new_p2pkh(&key.pubkey_hash()),
        input: txin(op, script_sig, &[]),
    }
}

fn redeem(secret: &SecretKey) -> ScriptBuf {
    ScriptBuf::new_p2wpkh(&CompressedPublicKey(pk(secret)).wpubkey_hash())
}

fn p2sh_p2wpkh(secret: &SecretKey, op: OutPoint) -> Spend {
    let key = CompressedPublicKey(pk(secret));
    let redeem = redeem(secret);
    let script_sig = [&[0x16u8][..], redeem.as_bytes()].concat();
    Spend {
        prevout: ScriptBuf::new_p2sh(&redeem.script_hash()),
        input: txin(op, script_sig, &[sig(), key.to_bytes().to_vec()]),
    }
}

fn p2tr_key_path(secret: &SecretKey, op: OutPoint) -> Spend {
    Spend {
        prevout: p2tr(x_only(secret)),
        input: txin(op, vec![], &[vec![0x11; 64]]),
    }
}

fn p2wsh(op: OutPoint) -> Spend {
    let script = ScriptBuf::from_bytes(vec![0x51]);
    Spend {
        prevout: ScriptBuf::new_p2wsh(&script.wscript_hash()),
        input: txin(op, vec![], &[script.to_bytes()]),
    }
}

fn bare(prevout: Vec<u8>, op: OutPoint) -> Spend {
    Spend {
        prevout: ScriptBuf::from_bytes(prevout),
        input: txin(op, vec![], &[]),
    }
}

fn build(spends: &[&Spend], outputs: Vec<ScriptBuf>) -> (Transaction, Vec<ScriptBuf>) {
    let tx = Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: spends.iter().map(|s| s.input.clone()).collect(),
        output: outputs
            .into_iter()
            .map(|script_pubkey| TxOut {
                value: Amount::from_sat(1_000),
                script_pubkey,
            })
            .collect(),
    };
    (tx, spends.iter().map(|s| s.prevout.clone()).collect())
}

fn some_output() -> ScriptBuf {
    p2tr(x_only(&secret(20)))
}

fn input_keys(f: &mut File) {
    let key = |f: &mut File, name: &str, s: &Spend, expect: Option<PublicKey>| {
        let got = silent::input_key(&s.input, &s.prevout);
        assert_eq!(got, expect, "{name}");
        f.vector(
            &format!("input-key/{name}"),
            KEYS,
            json!({
                "prevout": h(s.prevout.as_bytes()),
                "script_sig": h(s.input.script_sig.as_bytes()),
                "witness": hexes(&s.input.witness.to_vec()),
            }),
            json!({ "key": got.map(|k| h(k.serialize())) }),
        );
    };
    let op = outpoint(1, 0);
    let a = secret(3);
    let witness =
        |s: &mut Spend, items: Vec<Vec<u8>>| s.input.witness = Witness::from_slice(&items);

    let ok = p2wpkh(&a, op);
    key(f, "p2wpkh", &ok, Some(pk(&a)));
    let mut s = p2wpkh(&a, op);
    witness(&mut s, vec![]);
    key(f, "p2wpkh-no-witness", &s, None);
    let mut s = p2wpkh(&a, op);
    witness(
        &mut s,
        vec![sig(), pk(&a).serialize_uncompressed().to_vec()],
    );
    key(f, "p2wpkh-uncompressed-key", &s, None);
    let mut s = p2wpkh(&a, op);
    witness(&mut s, vec![sig(), [&[2u8][..], &not_a_point()].concat()]);
    key(f, "p2wpkh-not-a-point", &s, None);
    let mut s = p2wpkh(&secret(4), op);
    witness(&mut s, vec![sig(), pk(&a).serialize().to_vec()]);
    key(
        f,
        "p2wpkh-key-not-checked-against-the-script",
        &s,
        Some(pk(&a)),
    );

    let ok = p2pkh(&a, op);
    key(f, "p2pkh", &ok, Some(pk(&a)));
    let mut s = p2pkh(&a, op);
    s.input.script_sig =
        ScriptBuf::from_bytes([s.input.script_sig.as_bytes(), &[0x75; 4]].concat());
    key(f, "p2pkh-key-before-trailing-bytes", &s, Some(pk(&a)));
    let mut s = p2pkh(&secret(4), op);
    s.input = p2pkh(&a, op).input;
    key(f, "p2pkh-wrong-key", &s, None);
    let wide = pk(&a).serialize_uncompressed();
    let mut script_sig = [&[71u8][..], &sig(), &[65]].concat();
    script_sig.extend(wide);
    let s = Spend {
        prevout: ScriptBuf::new_p2pkh(&PubkeyHash::hash(&wide)),
        input: txin(op, script_sig, &[]),
    };
    key(f, "p2pkh-uncompressed-key", &s, None);

    let ok = p2sh_p2wpkh(&a, op);
    key(f, "p2sh-p2wpkh", &ok, Some(pk(&a)));
    let mut s = p2sh_p2wpkh(&a, op);
    let mut script_sig = s.input.script_sig.to_bytes();
    script_sig[0] = 0x00;
    s.input.script_sig = ScriptBuf::from_bytes(script_sig);
    key(f, "p2sh-p2wpkh-first-byte-not-checked", &s, Some(pk(&a)));
    let mut s = p2sh_p2wpkh(&a, op);
    witness(&mut s, vec![]);
    key(f, "p2sh-p2wpkh-no-witness", &s, None);
    let mut s = p2sh_p2wpkh(&a, op);
    let mut script_sig = s.input.script_sig.to_bytes();
    script_sig[1] = 0x51;
    s.input.script_sig = ScriptBuf::from_bytes(script_sig);
    key(f, "p2sh-other-redeem-script", &s, None);
    let mut s = p2sh_p2wpkh(&a, op);
    s.input.script_sig = ScriptBuf::from_bytes([s.input.script_sig.as_bytes(), &[0x75]].concat());
    key(f, "p2sh-script-sig-not-23-bytes", &s, None);

    let tr = secret(5);
    let odd_secret = (60u8..).map(secret).find(odd).unwrap();
    let key_path = p2tr_key_path(&tr, op);
    key(f, "p2tr-key-path", &key_path, Some(even(&tr)));
    let key_path = p2tr_key_path(&odd_secret, op);
    key(
        f,
        "p2tr-key-path-odd-secret",
        &key_path,
        Some(even(&odd_secret)),
    );
    let mut s = p2tr_key_path(&tr, op);
    witness(&mut s, vec![vec![0x11; 64], vec![0x50, 1, 2, 3]]);
    key(f, "p2tr-key-path-with-annex", &s, Some(even(&tr)));
    let mut s = p2tr_key_path(&tr, op);
    witness(&mut s, vec![]);
    key(f, "p2tr-empty-witness", &s, None);
    let internal = x_only(&secret(9)).serialize();
    let control = |tail: usize| [&[0xc0u8][..], &internal, &vec![0x77; tail]].concat();
    let script_path = |control: Vec<u8>| {
        let mut s = p2tr_key_path(&tr, op);
        witness(&mut s, vec![vec![1, 2, 3, 4], vec![0x51], control]);
        s
    };
    key(
        f,
        "p2tr-script-path",
        &script_path(control(0)),
        Some(even(&tr)),
    );
    key(
        f,
        "p2tr-script-path-one-step",
        &script_path(control(32)),
        Some(even(&tr)),
    );
    key(
        f,
        "p2tr-script-path-deepest",
        &script_path(control(32 * 128)),
        Some(even(&tr)),
    );
    key(
        f,
        "p2tr-control-too-deep",
        &script_path(control(32 * 129)),
        None,
    );
    key(
        f,
        "p2tr-control-not-a-multiple-of-32",
        &script_path(control(1)),
        None,
    );
    key(
        f,
        "p2tr-control-too-short",
        &script_path(internal.to_vec()),
        None,
    );
    let nums = hex::decode(NUMS).unwrap();
    let nums_control = [&[0xc0u8][..], &nums].concat();
    key(
        f,
        "p2tr-control-with-nums-point",
        &script_path(nums_control.clone()),
        None,
    );
    let mut s = script_path(control(0));
    let mut items = s.input.witness.to_vec();
    items.push(vec![0x50, 9]);
    witness(&mut s, items);
    key(f, "p2tr-script-path-with-annex", &s, Some(even(&tr)));
    let bad = Spend {
        prevout: ScriptBuf::from_bytes([&[0x51u8, 0x20][..], &not_a_point()].concat()),
        input: txin(op, vec![], &[vec![0x11; 64]]),
    };
    key(f, "p2tr-script-key-not-a-point", &bad, None);

    key(f, "p2wsh-adds-no-key", &p2wsh(op), None);
}

fn tweak_vector(f: &mut File, name: &str, spends: &[&Spend], outputs: Vec<ScriptBuf>, some: bool) {
    let (tx, prevouts) = build(spends, outputs);
    let refs: Vec<&Script> = prevouts.iter().map(|s| s.as_script()).collect();
    let got = silent::tweak(&tx, &refs);
    let input = json!({
        "tx": h(consensus::serialize(&tx)),
        "prevouts": hexes(&prevouts.iter().map(|s| s.as_bytes()).collect::<Vec<_>>()),
    });
    let name = format!("tweak/{name}");
    if !some {
        assert_eq!(got, None, "{name}");
        return f.vector(&name, KEYS, input, json!({ "tweak": null }));
    }
    let keys: Vec<PublicKey> = tx
        .input
        .iter()
        .zip(&refs)
        .filter_map(|(i, p)| silent::input_key(i, p))
        .collect();
    let a = PublicKey::combine_keys(&keys.iter().collect::<Vec<_>>()).unwrap();
    let smallest = tx
        .input
        .iter()
        .map(|i| consensus::serialize(&i.previous_output))
        .min()
        .unwrap();
    let hash = scalar(tagged("BIP0352/Inputs", &[&smallest, &a.serialize()]));
    let tweak = a.mul_tweak(secp(), &Scalar::from(hash)).unwrap();
    assert_eq!(got, Some(tweak), "{name}");
    f.vector(
        &name,
        KEYS,
        input,
        json!({
            "A": h(a.serialize()),
            "input_hash": h(hash.secret_bytes()),
            "outpoint_l": h(&smallest),
            "tweak": h(tweak.serialize()),
        }),
    );
}

fn tweaks(f: &mut File) {
    let (a, b, c, d) = (secret(3), secret(5), secret(7), secret(8));
    let out = || vec![some_output()];
    let (w, tr, pkh, sh) = (
        p2wpkh(&a, outpoint(1, 0)),
        p2tr_key_path(&b, outpoint(2, 1)),
        p2pkh(&c, outpoint(3, 2)),
        p2sh_p2wpkh(&d, outpoint(4, 0)),
    );
    tweak_vector(f, "p2wpkh", &[&w], out(), true);
    tweak_vector(f, "p2tr", &[&tr], out(), true);
    tweak_vector(f, "p2pkh", &[&pkh], out(), true);
    tweak_vector(f, "p2sh-p2wpkh", &[&sh], out(), true);

    let mut ops: Vec<OutPoint> = (10..15).map(|n| outpoint(n, 0)).collect();
    ops.sort_by_key(consensus::serialize);
    let keyless = p2wsh(ops[0]);
    let mixed = [
        p2wpkh(&a, ops[4]),
        p2tr_key_path(&b, ops[3]),
        p2pkh(&c, ops[2]),
        p2sh_p2wpkh(&d, ops[1]),
    ];
    let all = [&mixed[0], &mixed[1], &mixed[2], &mixed[3], &keyless];
    tweak_vector(
        f,
        "four-keys-and-the-smallest-outpoint-keyless",
        &all,
        out(),
        true,
    );

    let txid = outpoint(20, 0).txid;
    let low = p2wpkh(&a, OutPoint::new(txid, 256));
    let high = p2wpkh(&c, OutPoint::new(txid, 1));
    tweak_vector(
        f,
        "outpoint-index-compared-as-little-endian-bytes",
        &[&high, &low],
        out(),
        true,
    );

    let v0 = p2wsh(outpoint(21, 0));
    let v1 = bare(vec![0x51, 0x02, 0xaa, 0xbb], outpoint(22, 0));
    tweak_vector(
        f,
        "witness-versions-0-and-1-do-not-exclude",
        &[&w, &v0, &v1],
        out(),
        true,
    );

    let shape = ScriptBuf::from_bytes([&[0x51u8, 0x20][..], &not_a_point()].concat());
    tweak_vector(
        f,
        "taproot-output-checked-by-shape-only",
        &[&w],
        vec![shape],
        true,
    );

    let plain = ScriptBuf::new_p2wpkh(&CompressedPublicKey(pk(&a)).wpubkey_hash());
    let short = ScriptBuf::from_bytes([&[0x51u8, 0x1f][..], &[0x22; 31]].concat());
    tweak_vector(
        f,
        "none-without-a-taproot-output",
        &[&w],
        vec![plain, short],
        false,
    );

    let v2 = bare(vec![0x52, 0x02, 0xaa, 0xbb], outpoint(23, 0));
    tweak_vector(
        f,
        "none-input-spends-witness-version-2",
        &[&w, &v2],
        out(),
        false,
    );
    let mut program = vec![0x60, 40];
    program.extend([0x33; 40]);
    let v16 = bare(program, outpoint(24, 0));
    tweak_vector(
        f,
        "none-input-spends-witness-version-16",
        &[&v16, &w],
        out(),
        false,
    );

    tweak_vector(f, "none-without-a-key", &[&keyless, &v1], out(), false);

    let negated = p2wpkh(&a.negate(), outpoint(25, 0));
    tweak_vector(f, "none-keys-cancel", &[&w, &negated], out(), false);
}

struct Party {
    seed: [u8; 32],
    network: &'static str,
    keys: Keys,
    scan: SecretKey,
    spend: SecretKey,
}

fn party(seed: [u8; 32], network: &'static str) -> Party {
    let (kind, coin) = match network {
        "bitcoin" => (NetworkKind::Main, 0),
        "signet" => (NetworkKind::Test, 1),
        _ => panic!("{network}"),
    };
    let master = Xpriv::new_master(kind, &seed).unwrap();
    let at = |branch: u32| {
        let path = DerivationPath::from_str(&format!("m/352'/{coin}'/0'/{branch}'/0")).unwrap();
        master.derive_priv(secp(), &path).unwrap().private_key
    };
    let keys = Keys::from_seed(&seed, kind).unwrap();
    let (scan, spend) = (at(1), at(0));
    let address = keys.address();
    assert_eq!((address.scan, address.spend), (pk(&scan), pk(&spend)));
    Party {
        seed,
        network,
        keys,
        scan,
        spend,
    }
}

impl Party {
    fn scanner(&self, labels: &[u32]) -> Scanner {
        self.keys.scanner(labels.iter().copied())
    }
}

fn keys(f: &mut File, parties: &[(&str, &Party)]) {
    for (name, p) in parties {
        let address = p.keys.address();
        f.vector(
            &format!("keys/{name}"),
            SCAN,
            json!({ "seed": h(p.seed), "network": p.network }),
            json!({
                "b_scan": h(p.scan.secret_bytes()),
                "B_scan": h(address.scan.serialize()),
                "b_spend": h(p.spend.secret_bytes()),
                "B_spend": h(address.spend.serialize()),
                "address": address.to_string(),
            }),
        );
    }
}

fn candidates(f: &mut File, name: &str, p: &Party, labels: &[u32], t: &PublicKey) {
    let scanner = p.scanner(labels);
    let ecdh = t.mul_tweak(secp(), &Scalar::from(p.scan)).unwrap();
    let t0 = scalar(tagged(
        "BIP0352/SharedSecret",
        &[&ecdh.serialize(), &0u32.to_be_bytes()],
    ));
    let p0 = pk(&p.spend)
        .add_exp_tweak(secp(), &Scalar::from(t0))
        .unwrap();
    let mut ms: Vec<u32> = labels.iter().copied().chain([CHANGE]).collect();
    ms.sort();
    ms.dedup();
    let mut expected = vec![p0.x_only_public_key().0];
    let mut described = Vec::new();
    for m in &ms {
        let label = scalar(tagged(
            "BIP0352/Label",
            &[&p.scan.secret_bytes(), &m.to_be_bytes()],
        ));
        let b_m = pk(&p.spend)
            .add_exp_tweak(secp(), &Scalar::from(label))
            .unwrap();
        assert_eq!(scanner.labeled(*m).spend, b_m);
        let labeled = p0.add_exp_tweak(secp(), &Scalar::from(label)).unwrap();
        expected.push(labeled.x_only_public_key().0);
        described.push(json!({
            "m": m, "label": h(label.secret_bytes()), "B_m": h(b_m.serialize()),
            "address": scanner.labeled(*m).to_string(),
        }));
    }
    let got = scanner.candidates(t);
    assert_eq!(got, expected, "{name}");
    f.vector(
        &format!("candidates/{name}"),
        CANDIDATES,
        json!({ "seed": h(p.seed), "network": p.network, "labels": labels, "tweak": h(t.serialize()) }),
        json!({
            "ecdh": h(ecdh.serialize()),
            "t_0": h(t0.secret_bytes()),
            "labels": described,
            "candidates": got.iter().map(|k| h(k.serialize())).collect::<Vec<_>>(),
            "scripts": got.iter().map(|k| h(p2tr(*k).as_bytes())).collect::<Vec<_>>(),
        }),
    );
}

fn sent(
    inputs: &[(&SecretKey, bool, u8)],
    recipients: &[silent::SpAddress],
) -> (Transaction, Vec<ScriptBuf>) {
    let spends: Vec<Spend> = inputs
        .iter()
        .map(|(s, taproot, n)| match taproot {
            true => p2tr_key_path(s, outpoint(*n, 0)),
            false => p2wpkh(s, outpoint(*n, 0)),
        })
        .collect();
    let ops: Vec<OutPoint> = spends.iter().map(|s| s.input.previous_output).collect();
    let keys: Vec<(SecretKey, bool)> = inputs.iter().map(|(s, t, _)| (**s, *t)).collect();
    let paid = silent::outputs(&keys, &ops, recipients).unwrap();
    build(
        &spends.iter().collect::<Vec<_>>(),
        paid.into_iter().map(p2tr).collect(),
    )
}

fn scanned(
    f: &mut File,
    name: &str,
    p: &Party,
    labels: &[u32],
    sent: &(Transaction, Vec<ScriptBuf>),
    expect: &[Option<u32>],
) {
    let (tx, prevouts) = sent;
    let refs: Vec<&Script> = prevouts.iter().map(|s| s.as_script()).collect();
    let tweak = silent::tweak(tx, &refs).unwrap();
    let outputs = silent::taproot_outputs(tx);
    let found = p.scanner(labels).scan(&tweak, &outputs);
    let got: Vec<Option<u32>> = found.iter().map(|x| x.label).collect();
    assert_eq!(got, expect, "{name}");
    let finds: Vec<Value> = found
        .iter()
        .map(|x| {
            let spend = p.keys.spend_secret(x).unwrap();
            assert_eq!(x_only(&spend), x.output);
            assert_eq!(
                spend,
                p.spend.add_tweak(&Scalar::from(x.tweak)).unwrap(),
                "{name}"
            );
            json!({
                "output": h(x.output.serialize()), "label": x.label,
                "addend": h(x.tweak.secret_bytes()), "spend_secret": h(spend.secret_bytes()),
            })
        })
        .collect();
    f.vector(
        &format!("scan/{name}"),
        ON_CHAIN,
        json!({
            "seed": h(p.seed), "network": p.network, "labels": labels,
            "tx": h(consensus::serialize(tx)),
            "prevouts": hexes(&prevouts.iter().map(|s| s.as_bytes()).collect::<Vec<_>>()),
        }),
        json!({
            "tweak": h(tweak.serialize()),
            "outputs": outputs.iter().map(|k| h(k.serialize())).collect::<Vec<_>>(),
            "found": finds,
        }),
    );
}

struct Chain {
    block: Block,
    prevouts: Vec<ScriptBuf>,
    held: ScriptBuf,
    tweak: PublicKey,
}

fn candidates_and_scans(f: &mut File, alice: &Party, bob: &Party, signet: &Party) -> Chain {
    let (a, b) = (secret(3), secret(5));
    let ((tx_a, prev_a), tweak) = {
        let s = sent(
            &[(&a, false, 40)],
            &[alice.keys.address(), alice.keys.address()],
        );
        let refs: Vec<&Script> = s.1.iter().map(|p| p.as_script()).collect();
        let t = silent::tweak(&s.0, &refs).unwrap();
        (s, t)
    };
    let elsewhere = pk(&secret(11));
    candidates(f, "unlabeled-and-change", alice, &[], &tweak);
    candidates(f, "labels-in-increasing-order", alice, &[7, 1], &tweak);
    candidates(f, "other-receiver", bob, &[], &tweak);
    candidates(f, "signet-keys", signet, &[2], &elsewhere);

    scanned(
        f,
        "two-outputs-at-k-0-and-1",
        alice,
        &[],
        &(tx_a.clone(), prev_a.clone()),
        &[None, None],
    );
    let alice_scan = alice.scanner(&[5]);
    let to_labels = sent(
        &[(&a, false, 41)],
        &[
            alice_scan.labeled(5),
            alice.keys.address(),
            alice_scan.labeled(CHANGE),
        ],
    );
    scanned(
        f,
        "labels-and-change",
        alice,
        &[5],
        &to_labels,
        &[Some(5), None, Some(CHANGE)],
    );
    scanned(f, "label-not-looked-for", alice, &[], &to_labels, &[]);
    scanned(
        f,
        "labels-5-and-9",
        alice,
        &[5, 9],
        &to_labels,
        &[Some(5), None, Some(CHANGE)],
    );

    let mut gap = sent(&[(&a, false, 42)], &[alice.keys.address(); 3]);
    gap.0.output.remove(1);
    scanned(
        f,
        "stops-at-the-first-k-without-an-output",
        alice,
        &[],
        &gap,
        &[None],
    );

    let two = sent(
        &[(&a, false, 43)],
        &[
            alice.keys.address(),
            bob.keys.address(),
            alice.keys.address(),
        ],
    );
    scanned(f, "two-receivers-first", alice, &[], &two, &[None, None]);
    scanned(f, "two-receivers-second", bob, &[], &two, &[None]);

    let odd_secret = (60u8..).map(secret).find(odd).unwrap();
    let even_secret = (60u8..).map(secret).find(|s| !odd(s)).unwrap();
    let taproot = sent(
        &[
            (&odd_secret, true, 44),
            (&even_secret, true, 45),
            (&b, false, 46),
        ],
        &[alice.keys.address(), alice_scan.labeled(5)],
    );
    scanned(
        f,
        "taproot-inputs-odd-and-even",
        alice,
        &[5],
        &taproot,
        &[None, Some(5)],
    );

    let test = sent(&[(&a, false, 47)], &[signet.keys.address()]);
    scanned(f, "signet-keys", signet, &[], &test, &[None]);

    chain_of(alice, tx_a, prev_a, tweak)
}

/// A block holding the silent payment `tx_a`, a payment to the fallback
/// output 0 beside outputs the filter leaves out, and the spend of a coin.
fn chain_of(alice: &Party, tx_a: Transaction, prev_a: Vec<ScriptBuf>, tweak: PublicKey) -> Chain {
    let fallback = p2tr(alice.scanner(&[]).fallback(0).unwrap().output);
    let spend_b = p2wpkh(&secret(31), outpoint(60, 0));
    let (tx_b, prev_b) = build(
        &[&spend_b],
        vec![
            fallback,
            ScriptBuf::new_op_return([0xab; 8]),
            ScriptBuf::new(),
        ],
    );
    let held = p2tr(x_only(&secret(40)));
    let spend_c = Spend {
        prevout: held.clone(),
        input: txin(outpoint(61, 0), vec![], &[vec![0x11; 64]]),
    };
    let (tx_c, prev_c) = build(&[&spend_c], vec![redeem(&secret(32))]);
    let coinbase = Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::null(),
            script_sig: ScriptBuf::from_bytes(vec![0x03, 0x01, 0x00, 0x00]),
            sequence: Sequence::MAX,
            witness: Witness::from_slice(&[vec![0u8; 32]]),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(5_000_000_000),
            script_pubkey: redeem(&secret(30)),
        }],
    };
    Chain {
        block: block_of(vec![coinbase, tx_a, tx_b, tx_c]),
        prevouts: [prev_a, prev_b, prev_c].concat(),
        held,
        tweak,
    }
}

fn block_of(txdata: Vec<Transaction>) -> Block {
    let mut block = Block {
        header: Header {
            version: BlockVersion::from_consensus(0x2000_0000),
            prev_blockhash: BlockHash::from_byte_array([0x11; 32]),
            merkle_root: TxMerkleNode::all_zeros(),
            time: 1_700_000_000,
            bits: CompactTarget::from_consensus(0x207f_ffff),
            nonce: 7,
        },
        txdata,
    };
    if let Some(root) = block.compute_merkle_root() {
        block.header.merkle_root = root;
    }
    block
}

fn fallbacks(f: &mut File, p: &Party, name: &str, indexes: &[u32]) {
    let scanner = p.scanner(&[]);
    for index in indexes {
        let found = scanner.fallback(*index).unwrap();
        let tweak = scalar(tagged(
            "licash/silent/fallback",
            &[&p.scan.secret_bytes(), &index.to_be_bytes()],
        ));
        assert_eq!(found.tweak, tweak);
        let output = pk(&p.spend)
            .add_exp_tweak(secp(), &Scalar::from(tweak))
            .unwrap();
        assert_eq!(found.output, output.x_only_public_key().0);
        let spend = p.keys.spend_secret(&found).unwrap();
        assert_eq!(spend, p.spend.add_tweak(&Scalar::from(tweak)).unwrap());
        assert_eq!(x_only(&spend), found.output);
        f.vector(
            &format!("fallback/{name}-{index}"),
            FALLBACK,
            json!({ "seed": h(p.seed), "network": p.network, "index": index }),
            json!({
                "tweak": h(tweak.secret_bytes()),
                "output": h(found.output.serialize()),
                "script": h(p2tr(found.output).as_bytes()),
                "spend_secret": h(spend.secret_bytes()),
            }),
        );
    }
}

fn accepts(block: &Block, hash: &BlockHash) -> bool {
    block.block_hash() == *hash && block.check_merkle_root()
}

fn matches(filter: &[u8], hash: &BlockHash, scripts: &[ScriptBuf]) -> bool {
    BlockFilter::new(filter)
        .match_any(hash, scripts.iter().map(|s| s.as_bytes()))
        .unwrap()
}

fn filters(f: &mut File, chain: &Chain, alice: &Party, bob: &Party) {
    let Chain {
        block,
        prevouts,
        held,
        tweak,
    } = chain;
    let hash = block.block_hash();
    let mut by_outpoint: HashMap<OutPoint, &ScriptBuf> = HashMap::new();
    let inputs = block.txdata.iter().skip(1).flat_map(|t| &t.input);
    for (input, script) in inputs.zip(prevouts) {
        by_outpoint.insert(input.previous_output, script);
    }
    let filter = BlockFilter::new_script_filter(block, |op| Ok(by_outpoint[op].clone()))
        .unwrap()
        .content;
    f.vector(
        "filter/of-block",
        ON_CHAIN,
        json!({
            "block": h(consensus::serialize(block)),
            "prevouts": hexes(&prevouts.iter().map(|s| s.as_bytes()).collect::<Vec<_>>()),
        }),
        json!({ "block_hash": hash.to_string(), "filter": h(&filter) }),
    );

    let case = |f: &mut File, name: &str, scripts: Vec<ScriptBuf>, expect: bool| {
        let got = matches(&filter, &hash, &scripts);
        assert_eq!(got, expect, "{name}");
        f.vector(
            &format!("filter/{name}"),
            ON_CHAIN,
            json!({
                "block_hash": hash.to_string(), "filter": h(&filter),
                "scripts": hexes(&scripts.iter().map(|s| s.as_bytes()).collect::<Vec<_>>()),
            }),
            json!({ "match_any": got }),
        );
    };
    let candidate_scripts = |p: &Party| -> Vec<ScriptBuf> {
        p.scanner(&[])
            .candidates(tweak)
            .into_iter()
            .map(p2tr)
            .collect()
    };
    let fallback = |p: &Party, from: u32, to: u32| -> Vec<ScriptBuf> {
        (from..to)
            .map(|i| p2tr(p.scanner(&[]).fallback(i).unwrap().output))
            .collect()
    };
    case(
        f,
        "match-candidates-of-the-receiver",
        candidate_scripts(alice),
        true,
    );
    case(
        f,
        "no-match-candidates-of-another-receiver",
        candidate_scripts(bob),
        false,
    );
    case(
        f,
        "match-fallback-scripts-with-index-0",
        fallback(alice, 0, 21),
        true,
    );
    case(
        f,
        "no-match-fallback-scripts-without-index-0",
        fallback(alice, 1, 21),
        false,
    );
    case(
        f,
        "match-script-of-a-coin-the-block-spends",
        vec![held.clone()],
        true,
    );
    case(
        f,
        "no-match-unrelated-script",
        vec![p2tr(x_only(&secret(50)))],
        false,
    );

    let section = ON_CHAIN;
    let block_input = |block: &Block, expected: &BlockHash| json!({ "block": h(consensus::serialize(block)), "hash": expected.to_string() });
    assert!(accepts(block, &hash));
    f.vector(
        "block/matches-its-hash-and-header",
        section,
        block_input(block, &hash),
        json!({ "valid": true, "merkle_root": block.header.merkle_root.to_string() }),
    );
    let mut tampered = block.clone();
    tampered.txdata[1].output[0].value = Amount::from_sat(1_001);
    assert!(!accepts(&tampered, &hash));
    f.vector(
        "block/refused-transactions-not-its-merkle-root",
        section,
        block_input(&tampered, &hash),
        valid(false),
    );
    let other = BlockHash::from_byte_array([0x22; 32]);
    assert!(!accepts(block, &other));
    f.vector(
        "block/refused-other-hash",
        section,
        block_input(block, &other),
        valid(false),
    );
}

fn hashes(f: &mut File, chain: &Chain) {
    let genesis = genesis_block(Network::Bitcoin).header;
    for (name, header) in [("genesis", genesis), ("synthetic", chain.block.header)] {
        let raw = consensus::serialize(&header);
        assert_eq!(raw.len(), 80);
        let mut reversed = sha256d::Hash::hash(&raw).to_byte_array();
        reversed.reverse();
        let text = header.block_hash().to_string();
        assert_eq!(text, h(reversed));
        f.vector(
            &format!("hash/{name}-header"),
            "The route",
            json!({ "header": h(&raw) }),
            json!({ "hash": text }),
        );
    }
    assert_eq!(
        genesis.block_hash().to_string(),
        "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"
    );
}

fn read(body: &Value) -> Result<Vec<PublicKey>, String> {
    let served: BlockTweaks = serde_json::from_value(body.clone()).map_err(|e| e.to_string())?;
    let read = served.tweaks.iter().map(|t| PublicKey::from_slice(&t.0));
    read.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn route(f: &mut File, chain: &Chain) {
    let hash = chain.block.block_hash().to_string();
    let t = |s: &SecretKey| Hex(pk(s).serialize().to_vec());
    let full = BlockTweaks {
        height: 800_000,
        hash: hash.clone(),
        tweaks: vec![Hex(chain.tweak.serialize().to_vec()), t(&secret(12))],
    };
    let empty = BlockTweaks {
        height: 800_001,
        hash: BlockHash::from_byte_array([0x33; 32]).to_string(),
        tweaks: vec![],
    };
    for (name, block) in [("block-tweaks", &full), ("block-tweaks-empty", &empty)] {
        let json = serde_json::to_value(block).unwrap();
        assert_eq!(
            serde_json::from_value::<BlockTweaks>(json.clone()).unwrap(),
            *block
        );
        f.vector(
            &format!("json/{name}"),
            "The route",
            json!({
                "height": block.height, "hash": block.hash,
                "tweaks": hexes(&block.tweaks.iter().map(|t| &t.0[..]).collect::<Vec<_>>()),
            }),
            json!({ "json": json }),
        );
    }
    let both = vec![full.clone(), empty.clone()];
    let json = serde_json::to_value(&both).unwrap();
    assert_eq!(
        serde_json::from_value::<Vec<BlockTweaks>>(json.clone()).unwrap(),
        both
    );
    f.vector(
        "json/answer-of-two-blocks",
        "The route",
        json!({ "blocks": [
            { "height": full.height, "hash": full.hash,
              "tweaks": hexes(&full.tweaks.iter().map(|t| &t.0[..]).collect::<Vec<_>>()) },
            { "height": empty.height, "hash": empty.hash, "tweaks": [] },
        ] }),
        json!({ "json": json }),
    );

    let body = |tweak: String| json!({ "height": 800_000, "hash": hash, "tweaks": [tweak] });
    let good = body(h(pk(&secret(12)).serialize()));
    let points = read(&good).unwrap();
    f.vector(
        "tweak-read/point",
        WALLET,
        json!({ "json": good }),
        json!({ "valid": true, "points": points.iter().map(|p| h(p.serialize())).collect::<Vec<_>>() }),
    );
    let bad = [
        ("refuse-32-bytes", h(x_only(&secret(12)).serialize())),
        ("refuse-identity", h([0u8; 33])),
        (
            "refuse-prefix-05",
            h([&[5u8][..], &x_only(&secret(12)).serialize()].concat()),
        ),
        (
            "refuse-x-not-on-the-curve",
            h([&[2u8][..], &not_a_point()].concat()),
        ),
        ("refuse-not-hex", "zz".to_string()),
    ];
    for (name, tweak) in bad {
        let json = body(tweak);
        assert!(read(&json).is_err(), "{name}");
        f.vector(
            &format!("tweak-read/{name}"),
            WALLET,
            json!({ "json": json }),
            valid(false),
        );
    }
}

fn sending(f: &mut File, alice: &Party) {
    let (sender, op) = (secret(3), outpoint(70, 0));
    let address = alice.keys.address();
    let send = |count: usize| silent::outputs(&[(sender, false)], &[op], &vec![address; count]);
    let input = |count: u32| {
        json!({
            "secret": h(sender.secret_bytes()), "taproot": false,
            "outpoint": h(consensus::serialize(&op)),
            "address": address.to_string(), "count": count,
        })
    };
    let all = send(K_MAX as usize).unwrap();
    let spend = p2wpkh(&sender, op);
    let (tx, _) = build(&[&spend], all.iter().map(|k| p2tr(*k)).collect());
    let tweak = silent::tweak(&tx, &[spend.prevout.as_script()]).unwrap();
    let found = alice.scanner(&[]).scan(&tweak, &all);
    assert_eq!(found.len(), K_MAX as usize);
    f.vector(
        "k-max/last-output",
        ON_CHAIN,
        input(K_MAX),
        json!({
            "valid": true, "found": found.len(), "first": h(all[0].serialize()),
            "last": h(all[K_MAX as usize - 1].serialize()),
        }),
    );
    assert!(send(K_MAX as usize + 1).is_err());
    f.vector(
        "k-max/refused-one-more",
        ON_CHAIN,
        input(K_MAX + 1),
        valid(false),
    );
}

#[test]
fn chain_data_file() {
    let mut f = File::new("18-chain-data", "18-chain-data.md");
    let alice = party(ALICE, "bitcoin");
    let bob = party(BOB, "bitcoin");
    let signet = party(ALICE, "signet");

    input_keys(&mut f);
    tweaks(&mut f);
    keys(
        &mut f,
        &[
            ("alice-bitcoin", &alice),
            ("bob-bitcoin", &bob),
            ("alice-signet", &signet),
        ],
    );
    let chain = candidates_and_scans(&mut f, &alice, &bob, &signet);
    fallbacks(&mut f, &alice, "alice", &[0, 1, 19, 20, u32::MAX]);
    fallbacks(&mut f, &bob, "bob", &[0]);
    fallbacks(&mut f, &signet, "signet", &[0]);
    filters(&mut f, &chain, &alice, &bob);
    hashes(&mut f, &chain);
    route(&mut f, &chain);
    sending(&mut f, &alice);
    f.vector(
        "depths/public-constants",
        "Depths and reorganizations",
        json!({}),
        json!({
            "max_tweak_blocks": MAX_TWEAK_BLOCKS, "k_max": K_MAX,
            "change_label": CHANGE, "route": TWEAKS,
        }),
    );
    f.check();
}
