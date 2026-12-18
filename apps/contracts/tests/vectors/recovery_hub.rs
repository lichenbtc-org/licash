//! `10-recovery-hub.json`: chapter 10, `docs/spec/10-recovery.md`, what the
//! contracts service computes.

use crate::harness::File;
use bitcoin::{hashes::Hash, Txid};
use hex::encode as h;
use licash::crypto::{schnorr_sign, schnorr_verify, x_only_pub, ScalarBytes, Signature};
use licash_contracts::{dispute_digest, evidence_digest, proof_digest};
use serde_json::{json, Value};
use std::str::FromStr;

const CLAIM_KEY: [u8; 32] = [0x19; 32];
const SECTION: &str = "Asking the hub off chain";

fn contract_id() -> [u8; 32] {
    std::array::from_fn(|i| 0xa0 + i as u8)
}

fn txid(text: &str) -> Txid {
    Txid::from_str(text).unwrap()
}

const RESPONSE: &str = "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
const ASSERTION: &str = "f0e1d2c3b4a5968778695a4b3c2d1e0f00112233445566778899aabbccddeeff";

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn route_digest(route: &str, id: &[u8; 32], txid: &Txid) -> [u8; 32] {
    match route {
        "evidence" => evidence_digest(id, txid),
        "proof" => proof_digest(id, txid),
        _ => dispute_digest(id),
    }
}

#[test]
fn recovery_hub() {
    let mut f = File::new("10-recovery-hub", "10-recovery.md");
    let id = contract_id();
    let secret = ScalarBytes(CLAIM_KEY).to_nonzero().unwrap();
    let claim_key = x_only_pub(&secret);

    for (route, text) in [
        ("evidence", RESPONSE),
        ("proof", ASSERTION),
        ("dispute", RESPONSE),
    ] {
        let t = txid(text);
        let digest = route_digest(route, &id, &t);
        let mut input = json!({ "id": h(id) });
        if route != "dispute" {
            input["txid"] = json!(text);
        }
        let mut output = json!({ "digest": h(digest) });
        if route != "dispute" {
            output["txid_bytes"] = json!(h(t.to_byte_array()));
        }
        f.vector(&format!("digest/{route}"), SECTION, input, output);
    }
    assert_ne!(
        evidence_digest(&id, &txid(RESPONSE)),
        proof_digest(&id, &txid(RESPONSE))
    );

    let mut evidence_signature = None;
    for (route, text, section) in [
        ("evidence", RESPONSE, "The evidence route"),
        ("proof", ASSERTION, "The proof route"),
        ("dispute", RESPONSE, "The dispute route (test feature)"),
    ] {
        let name = format!("signature/{route}");
        let t = txid(text);
        let digest = route_digest(route, &id, &t);
        let kept = f
            .kept(&name, "signature")
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
            .map(Signature)
            .filter(|s| schnorr_verify(&claim_key, &digest, s).is_ok());
        let sig = kept.unwrap_or_else(|| schnorr_sign(&secret, &digest).unwrap());
        if route == "evidence" {
            evidence_signature = Some(sig);
        }
        let mut input = json!({
            "claim_key": h(claim_key), "id": h(id), "route": route, "signature": h(sig.0),
        });
        if route != "dispute" {
            input["txid"] = json!(text);
        }
        f.vector(
            &name,
            section,
            input,
            json!({ "digest": h(digest), "valid": true }),
        );

        let other = match route {
            "evidence" => "proof",
            "proof" => "dispute",
            _ => "evidence",
        };
        let wrong = route_digest(other, &id, &t);
        assert!(schnorr_verify(&claim_key, &wrong, &sig).is_err());
        let mut input = json!({
            "claim_key": h(claim_key), "id": h(id), "route": other, "signature": h(sig.0),
        });
        if other != "dispute" {
            input["txid"] = json!(text);
        }
        f.vector(
            &format!("signature/refuse-{route}-signature-on-the-{other}-route"),
            section,
            input,
            valid(false),
        );
    }

    let t = txid(RESPONSE);
    let digest = evidence_digest(&id, &t);
    let kept = evidence_signature.unwrap();
    let mut other_id = id;
    other_id[0] ^= 1;
    assert!(schnorr_verify(&claim_key, &evidence_digest(&other_id, &t), &kept).is_err());
    assert!(schnorr_verify(&claim_key, &digest, &kept).is_ok());
    f.vector(
        "signature/refuse-another-contract",
        "The evidence route",
        json!({
            "claim_key": h(claim_key), "id": h(other_id), "route": "evidence",
            "signature": h(kept.0), "txid": RESPONSE,
        }),
        valid(false),
    );
    f.check();
}
