//! `01-primitives.json`: chapter 01, `docs/spec/01-primitives.md`.

use crate::{codec, harness::File};
use hex::encode as h;
use k256::{
    elliptic_curve::hash2curve::{ExpandMsgXmd, GroupDigest},
    Scalar, Secp256k1,
};
use licash::{
    amount::Msat,
    crypto::{
        generator_mul, scalar_from_hash, schnorr_sign, schnorr_verify, tagged_hash, x_only_pub,
        Point, ScalarBytes, Signature,
    },
    ec::Pt,
    spend::ChainProfile,
    value::{H_BYTES, H_DST, H_MESSAGE},
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;

const N: &str = "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141";
const N_MINUS_1: &str = "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364140";
const N_PLUS_1: &str = "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364142";
const P: &str = "fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f";
const BIP340_SECRET: &str = "b7e151628aed2a6abf7158809cf4f3c762e7160f38b4da56a784d9045190cfef";
const BIP340_DIGEST: &str = "243f6a8885a308d313198a2e03707344a4093822299f31d0082efa98ec4e6c89";
const NOTE_TAG: &[u8] = b"LICASH-NT\x07";

fn bytes<const L: usize>(hex: &str) -> [u8; L] {
    hex::decode(hex).unwrap().try_into().unwrap()
}

fn scalar(k: u64) -> ScalarBytes {
    ScalarBytes::from_scalar(&Scalar::from(k))
}

fn point_of(k: &ScalarBytes) -> Point {
    Point::from_projective(&generator_mul(&k.to_scalar().unwrap()))
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

#[test]
fn primitives() {
    let mut f = File::new("01-primitives", "01-primitives.md");
    group_and_points(&mut f);
    scalars(&mut f);
    x_only_keys(&mut f);
    hashes(&mut f);
    second_generator(&mut f);
    signatures(&mut f);
    framing(&mut f);
    bytes_in_json(&mut f);
    amounts(&mut f);
    networks(&mut f);
    f.check();
}

fn group_and_points(f: &mut File) {
    for k in [1, 2, 3, 7].map(scalar) {
        let k_int = u64::from_be_bytes(k.0[24..].try_into().unwrap());
        let name = format!("point/g-times-{k_int}");
        let point = point_of(&k);
        f.vector(
            &name,
            "Points",
            json!({ "k": h(k.0) }),
            json!({ "point": h(point.0) }),
        );
    }
    let minus_one = ScalarBytes(bytes(N_MINUS_1));
    let point = point_of(&minus_one);
    assert_eq!(point.0[0], 3);
    f.vector(
        "point/g-times-n-minus-1",
        "Points",
        json!({ "k": N_MINUS_1 }),
        json!({ "point": h(point.0) }),
    );

    let g = point_of(&scalar(1));
    let odd = point;
    let sum = |a: &Point, b: &Point| {
        Pt::from_point(a)
            .unwrap()
            .add(&Pt::from_point(b).unwrap())
            .to_point()
    };
    let g2 = point_of(&scalar(2));
    for (name, a, b) in [
        ("g-plus-g", g, g),
        ("g-plus-2g", g, g2),
        ("g-plus-minus-g", g, odd),
    ] {
        f.vector(
            &format!("point/sum-{name}"),
            "The group",
            json!({ "P": h(a.0), "Q": h(b.0) }),
            json!({ "sum": h(sum(&a, &b).0) }),
        );
    }
    assert_eq!(sum(&g, &odd).0, [0; 33]);

    let mut identity_tail = [0u8; 33];
    identity_tail[32] = 1;
    let mut candidates: Vec<(&str, [u8; 33])> = vec![
        ("even-y", g.0),
        ("odd-y", odd.0),
        ("identity", [0; 33]),
        ("identity-with-nonzero-tail", identity_tail),
    ];
    for (name, tag) in [("tag-04-uncompressed", 0x04u8), ("tag-05-compact", 0x05)] {
        let mut other = g.0;
        other[0] = tag;
        candidates.push((name, other));
    }
    let with_x = |x: [u8; 32]| {
        let mut p = [2u8; 33];
        p[1..].copy_from_slice(&x);
        p
    };
    candidates.push(("x-is-the-field-prime", with_x(bytes(P))));
    candidates.push(("x-not-on-curve", with_x(bytes(&format!("{:0>64}", "5")))));
    for (name, encoded) in candidates {
        let output = match Pt::from_point(&Point(encoded)) {
            Ok(pt) => json!({ "valid": true, "identity": pt.is_identity() }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("point/decode-{name}"),
            "Points",
            json!({ "point": h(encoded) }),
            output,
        );
    }
}

fn scalars(f: &mut File) {
    let cases = [
        ("zero", h([0u8; 32])),
        ("n-minus-1", N_MINUS_1.to_string()),
        ("n", N.to_string()),
        ("all-ones", h([0xffu8; 32])),
    ];
    for (name, text) in cases {
        let s = ScalarBytes(bytes(&text));
        let output = match s.to_scalar() {
            Ok(_) => json!({ "valid": true, "nonzero": s.to_nonzero().is_ok() }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("scalar/{name}"),
            "Scalars",
            json!({ "scalar": text }),
            output,
        );
    }
}

fn x_only_keys(f: &mut File) {
    let s = "X-only keys";
    let point = point_of(&ScalarBytes(bytes(N_MINUS_1)));
    f.vector(
        "x-only/of-minus-g",
        s,
        json!({ "point": h(point.0) }),
        json!({ "x_only": h(point.x_only()) }),
    );
    let minus_three = ScalarBytes::from_scalar(&-Scalar::from(3u64));
    for (name, k) in [("3", scalar(3)), ("minus-3", minus_three)] {
        let point = point_of(&k);
        f.vector(
            &format!("x-only/of-secret-{name}"),
            s,
            json!({ "secret": h(k.0) }),
            json!({ "point": h(point.0), "x_only": h(x_only_pub(&k.to_scalar().unwrap())) }),
        );
    }
    for (name, x) in [
        ("g", h(point_of(&scalar(1)).x_only())),
        ("prime", P.to_string()),
        ("not-on-curve", format!("{:0>64}", "5")),
    ] {
        let mut encoded = [2u8; 33];
        encoded[1..].copy_from_slice(&bytes::<32>(&x));
        let output = match Pt::from_point(&Point(encoded)) {
            Ok(pt) => json!({ "valid": true, "point": h(pt.to_point().0) }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("x-only/decode-{name}"),
            s,
            json!({ "x_only": x }),
            output,
        );
    }
}

fn th(f: &mut File, name: &str, tag: &str, parts: &[Vec<u8>]) {
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let digest = tagged_hash(tag, &refs);
    let ths = ScalarBytes::from_scalar(&scalar_from_hash(&digest));
    f.vector(
        &format!("th/{name}"),
        "Hashes",
        json!({ "tag": tag, "parts": parts.iter().map(h).collect::<Vec<_>>() }),
        json!({ "th": h(digest), "ths": h(ths.0) }),
    );
}

fn hashes(f: &mut File) {
    let key = |k: u64| h(point_of(&scalar(k)).x_only());
    let (p, q) = (hex::decode(key(1)).unwrap(), hex::decode(key(2)).unwrap());
    th(f, "sha256-of-the-tag-alone", "abc", &[]);
    th(f, "two-parts-the-note-attribute", "licash/value/m", &[p, q]);
    th(
        f,
        "shared-secret-and-index",
        "licash/seed",
        &[vec![0x07; 32], 1u32.to_be_bytes().to_vec()],
    );
    th(
        f,
        "tag-and-parts-join-1",
        "ab",
        &[b"c".to_vec(), b"d".to_vec()],
    );
    th(f, "tag-and-parts-join-3", "abcd", &[]);
    for (name, hash) in [
        ("n-minus-1", N_MINUS_1.to_string()),
        ("n", N.to_string()),
        ("n-plus-1", N_PLUS_1.to_string()),
        ("all-ones", h([0xffu8; 32])),
    ] {
        let reduced = ScalarBytes::from_scalar(&scalar_from_hash(&bytes(&hash)));
        f.vector(
            &format!("ths/reduce-{name}"),
            "Hashes",
            json!({ "hash": hash }),
            json!({ "scalar": h(reduced.0) }),
        );
    }
}

fn second_generator(f: &mut File) {
    let point = Secp256k1::hash_from_bytes::<ExpandMsgXmd<Sha256>>(&[H_MESSAGE], &[H_DST]).unwrap();
    let point = Point::from_projective(&point);
    assert_eq!(point.0, H_BYTES);
    f.vector(
        "h/hash-to-curve",
        "The second generator H",
        json!({
            "dst": h(H_DST),
            "message": std::str::from_utf8(H_MESSAGE).unwrap(),
            "suite": "secp256k1_XMD:SHA-256_SSWU_RO_",
        }),
        json!({ "H": h(point.0) }),
    );
}

fn signed(f: &File, name: &str, secret: &Scalar, digest: &[u8; 32]) -> Signature {
    let x_only = x_only_pub(secret);
    f.kept(name, "signature")
        .and_then(|kept| <[u8; 64]>::try_from(kept).ok())
        .map(Signature)
        .filter(|signature| schnorr_verify(&x_only, digest, signature).is_ok())
        .unwrap_or_else(|| schnorr_sign(secret, digest).unwrap())
}

fn valid_signature(
    f: &mut File,
    name: &str,
    section: &str,
    secret: &str,
    digest: &str,
) -> Signature {
    let (secret, digest) = (ScalarBytes(bytes(secret)), bytes::<32>(digest));
    let name = format!("signature/{name}");
    let signature = signed(f, &name, &secret.to_scalar().unwrap(), &digest);
    let point = point_of(&secret);
    let ok = schnorr_verify(&point.x_only(), &digest, &signature).is_ok();
    assert!(ok);
    f.vector(
        &name,
        section,
        json!({ "digest": h(digest), "secret": h(secret.0), "signature": h(signature.0) }),
        json!({ "point": h(point.0), "valid": ok, "x_only": h(point.x_only()) }),
    );
    signature
}

fn refused_signature(
    f: &mut File,
    name: &str,
    x_only: [u8; 32],
    digest: [u8; 32],
    signature: [u8; 64],
) {
    let ok = schnorr_verify(&x_only, &digest, &Signature(signature)).is_ok();
    assert!(!ok, "{name}");
    f.vector(
        &format!("signature/{name}"),
        "Verification",
        json!({ "digest": h(digest), "signature": h(signature), "x_only": h(x_only) }),
        valid(ok),
    );
}

fn signatures(f: &mut File) {
    let signature = valid_signature(
        f,
        "valid-even-y-key",
        "Signatures",
        BIP340_SECRET,
        BIP340_DIGEST,
    );
    valid_signature(f, "valid-odd-y-key", "Signing", N_MINUS_1, BIP340_DIGEST);

    let x_only = point_of(&ScalarBytes(bytes(BIP340_SECRET))).x_only();
    let digest = bytes::<32>(BIP340_DIGEST);
    let good = signature.0;
    let with = |at: usize, value: &[u8]| {
        let mut s = good;
        s[at..at + value.len()].copy_from_slice(value);
        s
    };
    let flipped = |at: usize| with(at, &[good[at] ^ 1]);
    refused_signature(f, "bad-s", x_only, digest, flipped(63));
    refused_signature(f, "bad-r", x_only, digest, flipped(0));
    let mut other = digest;
    other[0] ^= 1;
    refused_signature(f, "wrong-digest", x_only, other, good);
    let other_key = point_of(&scalar(1)).x_only();
    refused_signature(f, "wrong-key", other_key, digest, good);
    refused_signature(f, "s-is-n", x_only, digest, with(32, &bytes::<32>(N)));
    refused_signature(
        f,
        "r-is-the-field-prime",
        x_only,
        digest,
        with(0, &bytes::<32>(P)),
    );
    refused_signature(
        f,
        "key-not-on-curve",
        bytes(&format!("{:0>64}", "5")),
        digest,
        good,
    );
}

/// Reads `bytes` after `prefix` as the `read` operations say.
fn read(prefix: &[u8], input: &[u8], read: &[&str]) -> Value {
    let run = || -> Result<Vec<Value>, licash::Error> {
        let mut reader = codec::Reader::new(input, "vector", prefix)?;
        let mut values = vec![];
        for op in read {
            match *op {
                "u8" => values.push(json!(reader.byte()?)),
                "u32" => values.push(json!(reader.u32()?)),
                "u64" => values.push(dec(reader.u64()?)),
                "blob" => values.push(json!(h(reader.blob()?))),
                "end" => return reader.finish().map(|()| values),
                _ => {
                    let width = op.strip_prefix("count:").unwrap().parse().unwrap();
                    values.push(json!(reader.count(width)?));
                }
            }
        }
        Ok(values)
    };
    match run() {
        Ok(values) => json!({ "valid": true, "values": values }),
        Err(_) => valid(false),
    }
}

/// A reader vector: name, prefix, bytes, what to read.
type ReadCase<'a> = (&'a str, &'a [u8], Vec<u8>, Vec<&'a str>);

fn framing(f: &mut File) {
    let s = "Canonical byte encoding";
    for n in [0usize, 258, u32::MAX as usize] {
        let mut out = vec![];
        codec::put_u32(&mut out, n).unwrap();
        f.vector(
            &format!("writer/u32-{n}"),
            s,
            json!({ "value": n }),
            json!({ "bytes": h(out) }),
        );
    }
    for blob in [vec![], b"abc".to_vec()] {
        let mut out = vec![];
        codec::put_blob(&mut out, &blob).unwrap();
        f.vector(
            &format!("writer/blob-of-{}-bytes", blob.len()),
            s,
            json!({ "blob": h(&blob) }),
            json!({ "bytes": h(out) }),
        );
    }
    let ok = codec::put_u32(&mut vec![], 1usize << 32).is_ok();
    f.vector(
        "writer/length-above-u32",
        s,
        json!({ "length": dec(1 << 32) }),
        valid(ok),
    );

    let cat = |parts: &[&[u8]]| parts.concat();
    let tagged = |parts: &[&[u8]]| cat(&[NOTE_TAG, &cat(parts)]);
    let (one, two, three) = (1u32.to_be_bytes(), 2u32.to_be_bytes(), 3u32.to_be_bytes());
    let accepted: Vec<ReadCase> = vec![
        (
            "reader/fields-in-order",
            NOTE_TAG,
            tagged(&[&[1], &two, &3u64.to_be_bytes(), &three, b"abc"]),
            vec!["u8", "u32", "u64", "blob", "end"],
        ),
        (
            "reader/count-at-the-limit",
            &[],
            cat(&[&two, &[7; 66]]),
            vec!["count:33"],
        ),
        (
            "reader/count-width-zero-counts-as-one",
            &[],
            cat(&[&one, &[7]]),
            vec!["count:0"],
        ),
    ];
    let refused: Vec<ReadCase> = vec![
        (
            "reader/tag-differs",
            NOTE_TAG,
            cat(&[b"LICASH-NT\x08", &[1]]),
            vec!["u8", "end"],
        ),
        (
            "reader/shorter-than-the-tag",
            NOTE_TAG,
            NOTE_TAG[..5].to_vec(),
            vec![],
        ),
        ("reader/truncated-u32", &[], vec![0, 0, 1], vec!["u32"]),
        (
            "reader/blob-longer-than-the-bytes-after-it",
            &[],
            cat(&[&5u32.to_be_bytes(), b"aa"]),
            vec!["blob"],
        ),
        (
            "reader/count-above-the-bytes-remaining",
            &[],
            cat(&[&three, &[7; 66]]),
            vec!["count:33"],
        ),
        (
            "reader/count-hostile",
            &[],
            u32::MAX.to_be_bytes().to_vec(),
            vec!["count:1"],
        ),
        (
            "reader/trailing-byte",
            &[],
            vec![1, 0xff],
            vec!["u8", "end"],
        ),
    ];
    for (section, cases, expected) in [
        (s, accepted, true),
        ("What a reader MUST refuse", refused, false),
    ] {
        for (name, prefix, input, ops) in cases {
            let output = read(prefix, &input, &ops);
            assert_eq!(output["valid"], expected, "{name}");
            let input = json!({ "bytes": h(&input), "prefix": h(prefix), "read": ops });
            f.vector(name, section, input, output);
        }
    }
}

fn json_read<T: DeserializeOwned + Serialize>(text: &str) -> Value {
    let json_text = Value::String(text.to_string()).to_string();
    match serde_json::from_str::<T>(&json_text) {
        Ok(value) => json!({ "valid": true, "written": serde_json::to_value(value).unwrap() }),
        Err(_) => valid(false),
    }
}

fn bytes_in_json(f: &mut File) {
    let g = h(point_of(&scalar(1)).0);
    let mut not_a_point = g.clone();
    not_a_point.replace_range(..2, "04");
    let signature = h([0xab; 64]);
    let strings: Vec<(&str, &str, String)> = vec![
        ("point", "lowercase", g.clone()),
        ("point", "uppercase", g.to_uppercase()),
        ("point", "with-0x-prefix", format!("0x{g}")),
        ("point", "odd-number-of-digits", format!("{g}0")),
        ("point", "one-byte-too-long", format!("{g}00")),
        ("point", "not-hex", format!("zz{}", &g[2..])),
        ("point", "bytes-not-checked-when-read", not_a_point),
        ("scalar", "not-below-n-not-checked-when-read", N.to_string()),
        ("signature", "lowercase", signature.clone()),
    ];
    for (kind, name, string) in strings {
        let output = match kind {
            "point" => json_read::<Point>(&string),
            "scalar" => json_read::<ScalarBytes>(&string),
            _ => json_read::<Signature>(&string),
        };
        f.vector(
            &format!("json/{kind}-{name}"),
            "Bytes in JSON",
            json!({ "kind": kind, "string": string }),
            output,
        );
    }
}

fn amounts(f: &mut File) {
    for (name, text) in [
        ("integer", "21000"),
        ("largest", "18446744073709551615"),
        ("string", "\"21000\""),
        ("negative-zero", "-0"),
        ("fraction", "1.5"),
        ("whole-fraction", "5.0"),
        ("exponent", "1e3"),
        ("above-largest", "18446744073709551616"),
    ] {
        let output = match serde_json::from_str::<Msat>(text) {
            Ok(msat) => json!({ "msat": dec(msat.msat()), "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("amount-json/read-{name}"),
            "Amounts",
            json!({ "json": text }),
            output,
        );
    }
    for msat in [0u64, 21_000, u64::MAX] {
        let text = serde_json::to_string(&Msat::from_msat(msat)).unwrap();
        f.vector(
            &format!("amount-json/write-{msat}"),
            "Amounts",
            json!({ "msat": dec(msat) }),
            json!({ "json": text }),
        );
    }

    for msat in [999, 1000, 1001, 1999, u64::MAX] {
        let amount = Msat::from_msat(msat);
        f.vector(
            &format!("sat/from-{msat}-msat"),
            "Whole satoshis",
            json!({ "msat": dec(msat) }),
            json!({
                "ceil_sat": dec(amount.sat_ceil()),
                "floor_sat": dec(amount.sat_floor()),
                "sub_sat": dec(amount.sub_sat().msat()),
                "whole": amount.is_whole_sat(),
            }),
        );
    }
    for sat in [
        0u64,
        1,
        21,
        18_446_744_073_709_551,
        18_446_744_073_709_552,
        u64::MAX,
    ] {
        let output = match Msat::from_sat(sat) {
            Some(msat) => json!({ "msat": dec(msat.msat()), "valid": true }),
            None => valid(false),
        };
        f.vector(
            &format!("sat/to-msat-{sat}-sat"),
            "Whole satoshis",
            json!({ "sat": dec(sat) }),
            output,
        );
    }

    for msat in [1u64, 1_500, 2_000, 21_000_005, u64::MAX] {
        f.vector(
            &format!("text/print-{msat}-msat"),
            "Text",
            json!({ "msat": dec(msat) }),
            json!({ "display": Msat::from_msat(msat).to_string() }),
        );
    }
    let texts = [
        ("whole", "2"),
        ("one-decimal", "1.5"),
        ("three-decimals", "0.001"),
        ("no-whole", ".5"),
        ("leading-zeros", "0007.50"),
        ("largest", "18446744073709551.615"),
        ("whole-above-u64", "18446744073709551616"),
        ("above-largest", "18446744073709551.616"),
        ("empty", ""),
        ("dot-alone", "."),
        ("no-digit-after-dot", "1."),
        ("four-decimals", "1.0001"),
        ("sign-minus", "-1"),
        ("space-before", " 1"),
        ("exponent", "1e3"),
        ("comma", "1,5"),
        ("two-dots", "1.2.3"),
        ("non-ascii-digit", "\u{0663}"),
    ];
    for (name, text) in texts {
        let output = match text.parse::<Msat>() {
            Ok(msat) => json!({ "msat": dec(msat.msat()), "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("text/read-{name}"),
            "Text",
            json!({ "text": text }),
            output,
        );
    }
}

fn networks(f: &mut File) {
    for profile in ChainProfile::ALL {
        let mut output = json!({
            "block_seconds": profile.block_seconds(),
            "blocks_a_day": profile.blocks_a_day(),
            "blocks_a_year": profile.blocks_a_year(),
            "tag": profile.tag(),
            "test": profile.is_test(),
        });
        if let Some(interval) = profile.retarget_interval() {
            output["retarget_interval"] = json!(interval);
        }
        f.vector(
            &format!("network/{}", profile.name()),
            "Networks",
            json!({ "name": profile.name() }),
            output,
        );
    }
    for (label, name) in [
        ("capitalized", "Bitcoin"),
        ("mainnet", "mainnet"),
        ("testnet", "testnet"),
        ("trailing-space", "signet "),
        ("empty", ""),
        ("uppercase", "MUTINYNET"),
    ] {
        let output = valid(name.parse::<ChainProfile>().is_ok());
        f.vector(
            &format!("network/refuse-{label}"),
            "Networks",
            json!({ "name": name }),
            output,
        );
    }
}
