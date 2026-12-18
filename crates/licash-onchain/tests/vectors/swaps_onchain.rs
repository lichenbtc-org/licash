//! `13-swaps-onchain.json`: chapter 13, `docs/spec/13-swaps-onchain.md`.

use crate::harness::File;
use bitcoin::{
    consensus,
    hashes::{sha256, Hash, HashEngine},
    key::{Secp256k1, TweakedPublicKey},
    secp256k1::{schnorr, All, Message, Parity, PublicKey, Scalar, SecretKey, XOnlyPublicKey},
    sighash::{Prevouts, SighashCache},
    taproot::LeafVersion,
    Amount, FeeRate, NetworkKind, OutPoint, ScriptBuf, TapLeafHash, TapSighashType, Transaction,
    TxIn, TxOut, Txid, Witness,
};
use hex::encode as h;
use licash::spend::ChainProfile;
use licash_onchain::{
    cosign::{sign_last, Nonce},
    deadline,
    deposit::{Error, Htlc},
    network,
    silent::{taproot_outputs, tweak, Keys, SpAddress},
    silent_claim::{blind, claim_output, Share},
};
use musig2::{
    aggregate_partial_signatures,
    secp::{MaybeScalar, Point, Scalar as MScalar},
    sign_partial, verify_partial, AggNonce, KeyAggContext, LiftedSignature, PartialSignature,
    PubNonce, SecNonce,
};
use serde_json::{json, Value};
use std::sync::OnceLock;

const PREIMAGE: [u8; 32] = [0x42; 32];
const OTHER_PREIMAGE: [u8; 32] = [0x43; 32];
const TIMEOUT: u32 = 800_000;
const VALUE: Amount = Amount::from_sat(100_000);
const PAID: Amount = Amount::from_sat(90_000);
const RATE: FeeRate = FeeRate::from_sat_per_kwu(1_250);
const NONCE_SECRETS: [[u8; 32]; 2] = [[0x11; 32], [0x22; 32]];

fn secp() -> &'static Secp256k1<All> {
    static SECP: OnceLock<Secp256k1<All>> = OnceLock::new();
    SECP.get_or_init(Secp256k1::new)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn refuse(f: &mut File, name: &str, section: &str, input: Value, ok: bool) {
    assert!(!ok, "{name}");
    f.vector(name, section, input, valid(false));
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

fn reduce(bytes: [u8; 32]) -> [u8; 32] {
    MaybeScalar::reduce_from(&bytes).serialize()
}

fn secret(n: u8) -> SecretKey {
    SecretKey::from_slice(&[n; 32]).unwrap()
}

fn x_only(secret: &SecretKey) -> XOnlyPublicKey {
    secret.x_only_public_key(secp()).0
}

fn even(secret: &SecretKey) -> SecretKey {
    match secret.x_only_public_key(secp()).1 {
        Parity::Odd => secret.negate(),
        Parity::Even => *secret,
    }
}

fn lift(key: &XOnlyPublicKey) -> PublicKey {
    key.public_key(Parity::Even)
}

fn odd(parity: Parity) -> bool {
    parity == Parity::Odd
}

fn sign_of(parity: Parity) -> i32 {
    if odd(parity) {
        -1
    } else {
        1
    }
}

fn mul(point: &PublicKey, by: &Scalar) -> PublicKey {
    point.mul_tweak(secp(), by).unwrap()
}

fn funding() -> OutPoint {
    OutPoint {
        txid: Txid::from_byte_array(std::array::from_fn(|i| i as u8 + 1)),
        vout: 1,
    }
}

fn outpoint_bytes(outpoint: OutPoint) -> String {
    h(consensus::serialize(&outpoint))
}

fn p2tr(key: &XOnlyPublicKey) -> ScriptBuf {
    ScriptBuf::new_p2tr_tweaked(TweakedPublicKey::dangerous_assume_tweaked(*key))
}

fn payee() -> ScriptBuf {
    p2tr(&x_only(&secret(9)))
}

struct Coin {
    name: String,
    htlc: Htlc,
    claim_secret: SecretKey,
    refund_secret: SecretKey,
}

fn coin(
    name: &str,
    claim_secret: SecretKey,
    refund_secret: SecretKey,
    preimage: [u8; 32],
    timeout: u32,
    sized: bool,
) -> Coin {
    Coin {
        name: name.to_string(),
        htlc: Htlc {
            hash: sha256::Hash::hash(&preimage).to_byte_array(),
            claim: x_only(&claim_secret),
            refund: x_only(&refund_secret),
            timeout,
            wait: None,
            sized,
        },
        claim_secret,
        refund_secret,
    }
}

fn coins() -> Vec<Coin> {
    let (one, two) = (secret(1), secret(2));
    vec![
        coin("payout", one, two, PREIMAGE, TIMEOUT, true),
        coin("deposit", one, two, PREIMAGE, TIMEOUT, false),
        coin("other-timeout", one, two, PREIMAGE, TIMEOUT + 1, true),
        coin("other-claim-key", secret(3), two, PREIMAGE, TIMEOUT, true),
        coin("other-refund-key", one, secret(4), PREIMAGE, TIMEOUT, true),
        coin("other-hash", one, two, OTHER_PREIMAGE, TIMEOUT, true),
    ]
}

fn parity_of(htlc: &Htlc) -> (Parity, Parity) {
    (
        htlc.key_agg().point.x_only_public_key().1,
        htlc.spend_info().output_key_parity(),
    )
}

/// The first coin found for each parity of the aggregate `P` and the output key.
fn parity_coins() -> Vec<Coin> {
    let mut found: [Option<Coin>; 4] = [None, None, None, None];
    let mut n = 0u32;
    while found.iter().any(Option::is_none) {
        let derive =
            |label: &str| SecretKey::from_slice(&tagged(label, &[&n.to_be_bytes()])).unwrap();
        let candidate = coin(
            "",
            derive("licash/vectors/13/claim"),
            derive("licash/vectors/13/refund"),
            PREIMAGE,
            TIMEOUT,
            true,
        );
        let (p, q) = parity_of(&candidate.htlc);
        let slot = usize::from(odd(p)) * 2 + usize::from(odd(q));
        if found[slot].is_none() {
            found[slot] = Some(candidate);
        }
        n += 1;
    }
    let names = [
        "parity-p-even-q-even",
        "parity-p-even-q-odd",
        "parity-p-odd-q-even",
        "parity-p-odd-q-odd",
    ];
    found
        .into_iter()
        .zip(names)
        .map(|(c, name)| Coin {
            name: name.to_string(),
            ..c.unwrap()
        })
        .collect()
}

fn terms(htlc: &Htlc) -> Value {
    json!({
        "claim": h(htlc.claim.serialize()), "hash": h(htlc.hash),
        "refund": h(htlc.refund.serialize()), "sized": htlc.sized, "timeout": htlc.timeout,
    })
}

fn leaf_hash(script: &ScriptBuf) -> [u8; 32] {
    TapLeafHash::from_script(script, LeafVersion::TapScript).to_byte_array()
}

#[test]
fn swaps_onchain() {
    let mut f = File::new("13-swaps-onchain", "13-swaps-onchain.md");
    let coins = coins();
    let parities = parity_coins();
    claim_leaf(&mut f, &coins);
    refund_leaf(&mut f, &coins[0]);
    internal_key(&mut f, &coins[0], &parities);
    tree(&mut f, &coins, &parities);
    spending(&mut f, &coins);
    cosigned(&mut f, &coins, &parities);
    let payees = silent_addresses(&mut f);
    shares(&mut f);
    outputs(&mut f, &parities, &payees);
    scanning(&mut f, &coins[0], &payees);
    deadlines(&mut f, &coins[0]);
    f.check();
}

fn claim_leaf(f: &mut File, coins: &[Coin]) {
    for index in [0, 1, 3, 5] {
        let c = &coins[index];
        let script = c.htlc.claim_script();
        f.vector(
            &format!("claim-leaf/{}", c.name),
            "Claim leaf",
            json!({
                "claim": h(c.htlc.claim.serialize()), "hash": h(c.htlc.hash), "sized": c.htlc.sized,
            }),
            json!({
                "leaf_hash": h(leaf_hash(&script)), "length": script.len(), "script": h(script.as_bytes()),
            }),
        );
    }
}

fn refund_leaf(f: &mut File, base: &Coin) {
    for timeout in [
        0,
        1,
        16,
        17,
        128,
        32_767,
        32_768,
        8_388_607,
        8_388_608,
        499_999_999,
    ] {
        let htlc = Htlc {
            timeout,
            ..base.htlc
        };
        let script = htlc.refund_script();
        f.vector(
            &format!("refund-leaf/timeout-{timeout}"),
            "Refund leaf",
            json!({ "refund": h(htlc.refund.serialize()), "timeout": timeout }),
            json!({
                "leaf_hash": h(leaf_hash(&script)), "length": script.len(), "script": h(script.as_bytes()),
            }),
        );
    }
}

fn aggregation(htlc: &Htlc) -> Value {
    let agg = htlc.key_agg();
    let (c, r) = (
        lift(&htlc.claim).serialize(),
        lift(&htlc.refund).serialize(),
    );
    let list = tagged("KeyAgg list", &[&c, &r]);
    let hashed = |key: &[u8; 33]| reduce(tagged("KeyAgg coefficient", &[&list, key]));
    let a_c = hashed(&c);
    assert_eq!(a_c, agg.coefficients[0].to_be_bytes());
    let a_r = if c == r {
        hashed(&r)
    } else {
        Scalar::ONE.to_be_bytes()
    };
    assert_eq!(a_r, agg.coefficients[1].to_be_bytes());
    let (x, parity) = agg.point.x_only_public_key();
    assert_eq!(htlc.spend_info().internal_key(), x);
    json!({
        "L": h(list), "P": h(agg.point.serialize()), "a_c": h(a_c), "a_r": h(a_r),
        "g_P": sign_of(parity), "internal_key": h(x.serialize()),
    })
}

fn internal_key(f: &mut File, base: &Coin, parities: &[Coin]) {
    let section = "Internal key";
    let swapped = Htlc {
        claim: base.htlc.refund,
        refund: base.htlc.claim,
        ..base.htlc
    };
    let equal = Htlc {
        refund: base.htlc.claim,
        ..base.htlc
    };
    let mut cases = vec![
        ("payout", base.htlc),
        ("swapped-keys", swapped),
        ("equal-keys", equal),
    ];
    cases.extend(parities.iter().map(|c| (c.name.as_str(), c.htlc)));
    for (name, htlc) in cases {
        f.vector(
            &format!("internal-key/{name}"),
            section,
            json!({ "claim": h(htlc.claim.serialize()), "refund": h(htlc.refund.serialize()) }),
            aggregation(&htlc),
        );
    }
}

fn tree(f: &mut File, coins: &[Coin], parities: &[Coin]) {
    for c in coins.iter().chain(parities) {
        let htlc = c.htlc;
        let info = htlc.spend_info();
        let (claim_leaf, refund_leaf) = (
            leaf_hash(&htlc.claim_script()),
            leaf_hash(&htlc.refund_script()),
        );
        let root = info.merkle_root().unwrap().to_byte_array();
        let (low, high) = if claim_leaf < refund_leaf {
            (claim_leaf, refund_leaf)
        } else {
            (refund_leaf, claim_leaf)
        };
        assert_eq!(root, tagged("TapBranch", &[&low, &high]));
        let internal = info.internal_key().serialize();
        let t = tagged("TapTweak", &[&internal, &root]);
        assert_eq!(t, info.tap_tweak().to_scalar().to_be_bytes());
        let output = info.output_key();
        let q = info.output_key_parity();
        let script = htlc.script_pubkey();
        assert_eq!(script.as_bytes()[2..], output.serialize());
        let addresses = |profile| htlc.address(network(profile)).to_string();
        f.vector(
            &format!("tree/{}", c.name),
            "Tree, output key and address",
            terms(&htlc),
            json!({
                "address": {
                    "bitcoin": addresses(ChainProfile::Core30Mainnet),
                    "mutinynet": addresses(ChainProfile::Mutinynet),
                    "regtest": addresses(ChainProfile::Core30DefaultRegtest),
                    "signet": addresses(ChainProfile::Core30Signet),
                },
                "claim_leaf_hash": h(claim_leaf), "internal_key": h(internal),
                "merkle_root": h(root), "output_key": h(output.serialize()),
                "parity": u8::from(odd(q)), "refund_leaf_hash": h(refund_leaf),
                "script_pubkey": h(script.as_bytes()), "tweak": h(t),
            }),
        );
    }
}

fn leaf_sighash(tx: &Transaction, htlc: &Htlc, script: &ScriptBuf) -> [u8; 32] {
    let prevout = TxOut {
        value: VALUE,
        script_pubkey: htlc.script_pubkey(),
    };
    SighashCache::new(tx)
        .taproot_script_spend_signature_hash(
            0,
            &Prevouts::All(&[prevout]),
            TapLeafHash::from_script(script, LeafVersion::TapScript),
            TapSighashType::Default,
        )
        .unwrap()
        .to_byte_array()
}

fn verify(signature: &[u8], sighash: [u8; 32], key: &XOnlyPublicKey) {
    let signature = schnorr::Signature::from_slice(signature).unwrap();
    secp()
        .verify_schnorr(&signature, &Message::from_digest(sighash), key)
        .unwrap();
}

fn unsigned(tx: &Transaction) -> Transaction {
    let mut unsigned = tx.clone();
    unsigned.input[0].witness = Witness::new();
    unsigned
}

fn described(htlc: &Htlc, tx: &Transaction, sighash: [u8; 32], key: &XOnlyPublicKey) -> Value {
    let witness = &tx.input[0].witness;
    verify(witness.nth(0).unwrap(), sighash, key);
    let paid = tx.output[0].value.to_sat();
    json!({
        "claimed_by": htlc.claimed_by(tx, funding()),
        "control_block": (witness.len() > 1).then(|| h(witness.last().unwrap())),
        "fee": dec(VALUE.to_sat() - paid),
        "output_value": dec(paid),
        "preimage_in": htlc.preimage_in(tx, funding()).map(h),
        "sighash": h(sighash),
        "signature": h(witness.nth(0).unwrap()),
        "signed_tx": h(consensus::serialize(tx)),
        "spent_by_key": htlc.spent_by_key(tx, funding()),
        "txid": tx.compute_txid().to_string(),
        "unsigned_tx": h(consensus::serialize(&unsigned(tx))),
        "valid": true,
        "vsize": tx.vsize(),
        "weight": tx.weight().to_wu(),
        "witness": witness.iter().map(h).collect::<Vec<_>>(),
    })
}

fn spend_input(c: &Coin, who: &str, key: &SecretKey, extra: Value) -> Value {
    let mut input = json!({
        "funding": outpoint_bytes(funding()), "htlc": terms(&c.htlc),
        who: h(key.secret_bytes()), "to": h(payee().as_bytes()), "value": dec(VALUE.to_sat()),
    });
    for (k, v) in extra.as_object().unwrap() {
        input[k] = v.clone();
    }
    input
}

fn spending(f: &mut File, coins: &[Coin]) {
    let section = "Spending paths";
    let (payout, deposit) = (&coins[0], &coins[1]);
    let rate = json!({ "rate": dec(RATE.to_sat_per_kwu()) });
    let preimage = json!({ "preimage": h(PREIMAGE) });
    let claim_input = |c: &Coin, extra: Value| {
        let mut input = spend_input(c, "claim_secret", &c.claim_secret, extra);
        input["preimage"] = preimage["preimage"].clone();
        input
    };
    let claim_key = |c: &Coin| c.htlc.claim;

    let claims: Vec<(&str, &Coin, Transaction, Value)> = vec![
        (
            "claim-sized",
            payout,
            payout
                .htlc
                .claim_tx(
                    funding(),
                    VALUE,
                    payee(),
                    RATE,
                    &payout.claim_secret,
                    &PREIMAGE,
                )
                .unwrap(),
            claim_input(payout, rate.clone()),
        ),
        (
            "claim-unsized",
            deposit,
            deposit
                .htlc
                .claim_tx(
                    funding(),
                    VALUE,
                    payee(),
                    RATE,
                    &deposit.claim_secret,
                    &PREIMAGE,
                )
                .unwrap(),
            claim_input(deposit, rate.clone()),
        ),
        (
            "claim-capped-at-dust",
            payout,
            payout
                .htlc
                .claim_capped(
                    funding(),
                    VALUE,
                    payee(),
                    FeeRate::from_sat_per_kwu(1_000_000),
                    &payout.claim_secret,
                    &PREIMAGE,
                )
                .unwrap(),
            claim_input(payout, json!({ "rate": dec(1_000_000) })),
        ),
        (
            "claim-exact",
            payout,
            payout
                .htlc
                .claim_exact(
                    funding(),
                    VALUE,
                    payee(),
                    PAID,
                    &payout.claim_secret,
                    &PREIMAGE,
                )
                .unwrap(),
            claim_input(payout, json!({ "amount": dec(PAID.to_sat()) })),
        ),
    ];
    for (name, c, tx, input) in claims {
        let sighash = leaf_sighash(&tx, &c.htlc, &c.htlc.claim_script());
        let witness: Vec<&[u8]> = tx.input[0].witness.iter().collect();
        assert_eq!(witness.len(), 4);
        assert_eq!(witness[1], PREIMAGE);
        assert_eq!(witness[2], c.htlc.claim_script().as_bytes());
        assert_eq!(tx.version, bitcoin::transaction::Version::TWO);
        assert_eq!(tx.lock_time, bitcoin::absolute::LockTime::ZERO);
        assert_eq!(tx.input[0].sequence.to_consensus_u32(), 0xffff_fffd);
        assert!(c.htlc.claimed_by(&tx, funding()));
        assert!(!c.htlc.spent_by_key(&tx, funding()));
        f.vector(
            &format!("spend/{name}"),
            section,
            input,
            described(&c.htlc, &tx, sighash, &claim_key(c)),
        );
    }

    let refunds = [
        (
            "refund",
            payout
                .htlc
                .refund_tx(funding(), VALUE, payee(), RATE, &payout.refund_secret)
                .unwrap(),
            RATE.to_sat_per_kwu(),
        ),
        (
            "refund-capped-at-dust",
            payout
                .htlc
                .refund_capped(
                    funding(),
                    VALUE,
                    payee(),
                    FeeRate::from_sat_per_kwu(1_000_000),
                    &payout.refund_secret,
                )
                .unwrap(),
            1_000_000,
        ),
    ];
    for (name, tx, kwu) in refunds {
        let sighash = leaf_sighash(&tx, &payout.htlc, &payout.htlc.refund_script());
        assert_eq!(tx.lock_time.to_consensus_u32(), TIMEOUT);
        assert_eq!(tx.input[0].sequence.to_consensus_u32(), 0xffff_fffd);
        assert!(!payout.htlc.claimed_by(&tx, funding()));
        assert!(!payout.htlc.spent_by_key(&tx, funding()));
        f.vector(
            &format!("spend/{name}"),
            section,
            spend_input(
                payout,
                "refund_secret",
                &payout.refund_secret,
                json!({ "rate": dec(kwu) }),
            ),
            described(&payout.htlc, &tx, sighash, &payout.htlc.refund),
        );
    }

    let capped = payout
        .htlc
        .key_claim_capped(funding(), VALUE, payee(), RATE)
        .unwrap();
    f.vector(
        "spend/key-claim-capped",
        section,
        json!({
            "funding": outpoint_bytes(funding()), "htlc": terms(&payout.htlc),
            "rate": dec(RATE.to_sat_per_kwu()), "to": h(payee().as_bytes()),
            "value": dec(VALUE.to_sat()),
        }),
        json!({
            "sighash": h(payout.htlc.key_sighash(&capped, funding(), VALUE).unwrap()),
            "txid": capped.compute_txid().to_string(),
            "unsigned_tx": h(consensus::serialize(&capped)),
            "valid": true,
        }),
    );
    let exact = payout
        .htlc
        .key_claim_exact(funding(), VALUE, payee(), PAID)
        .unwrap();
    let leaf_exact = payout
        .htlc
        .claim_exact(
            funding(),
            VALUE,
            payee(),
            PAID,
            &payout.claim_secret,
            &PREIMAGE,
        )
        .unwrap();
    assert_eq!(exact, unsigned(&leaf_exact));
    let run = cosign_run(
        &payout.htlc,
        &exact,
        &payout.claim_secret,
        &payout.refund_secret,
    );
    let signed = payout
        .htlc
        .with_key_signature(exact.clone(), funding(), VALUE, &run.signature)
        .unwrap();
    assert!(!payout.htlc.claimed_by(&signed, funding()));
    assert!(payout.htlc.spent_by_key(&signed, funding()));
    assert_eq!(signed.compute_txid(), leaf_exact.compute_txid());
    let output_key = payout.htlc.spend_info().output_key().to_x_only_public_key();
    let mut described = described(&payout.htlc, &signed, run.sighash, &output_key);
    described["signature"] = json!(h(run.signature));
    f.vector(
        "spend/key-path-exact",
        section,
        json!({
            "amount": dec(PAID.to_sat()), "funding": outpoint_bytes(funding()),
            "htlc": terms(&payout.htlc), "signature": h(run.signature),
            "to": h(payee().as_bytes()), "value": dec(VALUE.to_sat()),
        }),
        described,
    );

    let base = claim_input(payout, rate.clone());
    let changed = |key: &str, value: Value| {
        let mut input = base.clone();
        input[key] = value;
        input
    };
    refuse(
        f,
        "spend/refuse-wrong-preimage",
        section,
        changed("preimage", json!(h([0x44; 32]))),
        payout
            .htlc
            .claim_tx(
                funding(),
                VALUE,
                payee(),
                RATE,
                &payout.claim_secret,
                &[0x44; 32],
            )
            .is_ok(),
    );
    refuse(
        f,
        "spend/refuse-claim-by-the-refund-key",
        section,
        changed(
            "claim_secret",
            json!(h(payout.refund_secret.secret_bytes())),
        ),
        payout
            .htlc
            .claim_tx(
                funding(),
                VALUE,
                payee(),
                RATE,
                &payout.refund_secret,
                &PREIMAGE,
            )
            .is_ok(),
    );
    refuse(
        f,
        "spend/refuse-fee-above-value",
        section,
        changed("rate", dec(1_000_000)),
        payout
            .htlc
            .claim_tx(
                funding(),
                VALUE,
                payee(),
                FeeRate::from_sat_per_kwu(1_000_000),
                &payout.claim_secret,
                &PREIMAGE,
            )
            .is_ok(),
    );
    for (name, amount) in [("exact-below-dust", 329), ("exact-above-value", 100_001)] {
        let mut input = base.clone();
        input.as_object_mut().unwrap().remove("rate");
        input["amount"] = dec(amount);
        refuse(
            f,
            &format!("spend/refuse-{name}"),
            section,
            input,
            payout
                .htlc
                .claim_exact(
                    funding(),
                    VALUE,
                    payee(),
                    Amount::from_sat(amount),
                    &payout.claim_secret,
                    &PREIMAGE,
                )
                .is_ok(),
        );
    }
    let claim_as_refund =
        payout
            .htlc
            .refund_tx(funding(), VALUE, payee(), RATE, &payout.claim_secret);
    assert!(matches!(claim_as_refund, Err(Error::Key)));
    refuse(
        f,
        "spend/refuse-refund-by-the-claim-key",
        section,
        spend_input(payout, "refund_secret", &payout.claim_secret, rate),
        claim_as_refund.is_ok(),
    );
}

struct Run {
    starter_nonce: Nonce,
    nonce: Nonce,
    partial: [u8; 32],
    starter_partial: [u8; 32],
    signature: [u8; 64],
    sighash: [u8; 32],
}

fn contexts(htlc: &Htlc) -> (KeyAggContext, KeyAggContext) {
    let point = |k: &XOnlyPublicKey| Point::from_slice(&lift(k).serialize()).unwrap();
    let plain = KeyAggContext::new([point(&htlc.claim), point(&htlc.refund)]).unwrap();
    assert_eq!(
        plain.aggregated_pubkey::<Point>().serialize(),
        htlc.key_agg().point.serialize()
    );
    let root = htlc.spend_info().merkle_root().unwrap().to_byte_array();
    let tweaked = plain.clone().with_taproot_tweak(&root).unwrap();
    assert_eq!(
        tweaked.aggregated_pubkey::<Point>().serialize_xonly(),
        htlc.spend_info().output_key().serialize()
    );
    (plain, tweaked)
}

/// A whole cosigned claim: the starter's side by the `musig2` crate from fixed
/// nonce secrets, the signer that signs last by the library's `sign_last`,
/// the result accepted by the library's `with_key_signature`.
fn cosign_run(htlc: &Htlc, tx: &Transaction, starter: &SecretKey, last: &SecretKey) -> Run {
    let (_, context) = contexts(htlc);
    let sighash = htlc.key_sighash(tx, funding(), VALUE).unwrap();
    let d = MScalar::from_slice(&even(starter).secret_bytes()).unwrap();
    let k = NONCE_SECRETS.map(|b| MScalar::from_slice(&b).unwrap());
    let secnonce = SecNonce::new(k[0], k[1], d.base_point_mul());
    let public = secnonce.public_nonce();
    let starter_nonce = public.serialize();
    let (nonce, partial) = sign_last(htlc, tx, funding(), VALUE, last, &starter_nonce).unwrap();
    assert_eq!(
        sign_last(htlc, tx, funding(), VALUE, last, &starter_nonce).unwrap(),
        (nonce, partial)
    );
    let theirs = PubNonce::from_bytes(&nonce).unwrap();
    let aggregate = AggNonce::sum([&public, &theirs]);
    let last_point = Point::from_slice(&lift(&x_only(last)).serialize()).unwrap();
    let partial_scalar = MaybeScalar::from_slice(&partial).unwrap();
    verify_partial(
        &context,
        partial_scalar,
        &aggregate,
        last_point,
        &theirs,
        sighash,
    )
    .unwrap();
    let own: PartialSignature = sign_partial(&context, d, secnonce, &aggregate, sighash).unwrap();
    let signature: LiftedSignature =
        aggregate_partial_signatures(&context, &aggregate, [own, partial_scalar], sighash).unwrap();
    let signature = signature.serialize();
    htlc.with_key_signature(unsigned(tx), funding(), VALUE, &signature)
        .unwrap();
    let derived = |i: u8| {
        let secret = even(last);
        let digest = tagged(
            "MuSig/deterministic/nonce",
            &[
                &secret.secret_bytes(),
                &starter_nonce,
                &htlc.spend_info().output_key().serialize(),
                &32u64.to_be_bytes(),
                &sighash,
                &[i],
            ],
        );
        let MaybeScalar::Valid(k) = MaybeScalar::reduce_from(&digest) else {
            panic!("zero nonce")
        };
        k.base_point_mul().serialize()
    };
    assert_eq!(
        [derived(0).as_slice(), derived(1).as_slice()].concat(),
        nonce
    );
    Run {
        starter_nonce,
        nonce,
        partial,
        starter_partial: own.serialize(),
        signature,
        sighash,
    }
}

fn cosign_input(c: &Coin, tx: &Transaction, starter: &SecretKey, last: &SecretKey) -> Value {
    json!({
        "funding": outpoint_bytes(funding()), "htlc": terms(&c.htlc),
        "signer_secret": h(last.secret_bytes()),
        "starter_nonce_secrets": NONCE_SECRETS.map(h),
        "starter_secret": h(starter.secret_bytes()),
        "tx": h(consensus::serialize(tx)), "value": dec(VALUE.to_sat()),
    })
}

fn cosign_output(htlc: &Htlc, tx: &Transaction, run: &Run) -> Value {
    let signed = htlc
        .with_key_signature(tx.clone(), funding(), VALUE, &run.signature)
        .unwrap();
    assert_eq!(signed.compute_txid(), tx.compute_txid());
    json!({
        "nonce": h(run.nonce), "partial": h(run.partial), "sighash": h(run.sighash),
        "signature": h(run.signature), "signed_tx": h(consensus::serialize(&signed)),
        "starter_nonce": h(run.starter_nonce), "starter_partial": h(run.starter_partial),
        "valid": true,
    })
}

fn cosigned(f: &mut File, coins: &[Coin], parities: &[Coin]) {
    let section = "Key aggregation and signing";
    for c in [&coins[0], &parities[2], &parities[1]] {
        let (plain, tweaked) = contexts(&c.htlc);
        let info = c.htlc.spend_info();
        let internal = plain.aggregated_pubkey::<Point>().serialize_xonly();
        let root = info.merkle_root().unwrap().to_byte_array();
        f.vector(
            &format!("key-agg/{}", c.name),
            section,
            json!({ "claim": h(c.htlc.claim.serialize()), "merkle_root": h(root), "refund": h(c.htlc.refund.serialize()) }),
            json!({
                "internal_key": h(internal),
                "output_key": h(tweaked.aggregated_pubkey::<Point>().serialize_xonly()),
                "parity": u8::from(odd(info.output_key_parity())),
                "tweak": h(info.tap_tweak().to_scalar().to_be_bytes()),
            }),
        );
    }

    let payout = &coins[0];
    let tx = payout
        .htlc
        .key_claim_exact(funding(), VALUE, payee(), PAID)
        .unwrap();
    let run = cosign_run(
        &payout.htlc,
        &tx,
        &payout.claim_secret,
        &payout.refund_secret,
    );
    f.vector(
        "cosign/payout-claim",
        "Payout: POST /v1/swaps/chain/{id}/cosign",
        cosign_input(payout, &tx, &payout.claim_secret, &payout.refund_secret),
        cosign_output(&payout.htlc, &tx, &run),
    );
    let deposit = &coins[1];
    let tx = deposit
        .htlc
        .key_claim_capped(funding(), VALUE, payee(), RATE)
        .unwrap();
    let run = cosign_run(
        &deposit.htlc,
        &tx,
        &deposit.refund_secret,
        &deposit.claim_secret,
    );
    f.vector(
        "cosign/deposit-claim",
        "Deposit: POST /v1/swaps/deposit/{hash}/cosign and /sweep",
        cosign_input(deposit, &tx, &deposit.refund_secret, &deposit.claim_secret),
        cosign_output(&deposit.htlc, &tx, &run),
    );

    let tx = payout
        .htlc
        .key_claim_exact(funding(), VALUE, payee(), PAID)
        .unwrap();
    let nonce_of = |s: u8| {
        let k = |b: u8| MScalar::from_slice(&[b; 32]).unwrap();
        SecNonce::new(k(s), k(s + 1), k(s).base_point_mul())
            .public_nonce()
            .serialize()
    };
    let nonce = nonce_of(0x11);
    let refusal_input = |tx: &Transaction, funding: OutPoint, signer: &SecretKey, nonce: &Nonce| {
        json!({
            "funding": outpoint_bytes(funding), "htlc": terms(&payout.htlc),
            "signer_secret": h(signer.secret_bytes()), "starter_nonce": h(nonce),
            "tx": h(consensus::serialize(tx)), "value": dec(VALUE.to_sat()),
        })
    };
    let ok = |tx: &Transaction, funding: OutPoint, signer: &SecretKey, nonce: &Nonce| {
        sign_last(&payout.htlc, tx, funding, VALUE, signer, nonce).is_ok()
    };
    let mut two_inputs = tx.clone();
    two_inputs.input.push(TxIn {
        previous_output: OutPoint {
            vout: 2,
            ..funding()
        },
        ..Default::default()
    });
    let payout_section = "Payout: POST /v1/swaps/chain/{id}/cosign";
    refuse(
        f,
        "cosign/refuse-two-inputs",
        payout_section,
        refusal_input(&two_inputs, funding(), &payout.refund_secret, &nonce),
        ok(&two_inputs, funding(), &payout.refund_secret, &nonce),
    );
    let elsewhere = OutPoint {
        vout: 7,
        ..funding()
    };
    refuse(
        f,
        "cosign/refuse-another-outpoint",
        payout_section,
        refusal_input(&tx, elsewhere, &payout.refund_secret, &nonce),
        ok(&tx, elsewhere, &payout.refund_secret, &nonce),
    );
    refuse(
        f,
        "cosign/refuse-a-key-of-another-coin",
        section,
        refusal_input(&tx, funding(), &secret(77), &nonce),
        ok(&tx, funding(), &secret(77), &nonce),
    );
    let malformed = [0x05; 66];
    refuse(
        f,
        "cosign/refuse-malformed-nonce",
        section,
        refusal_input(&tx, funding(), &payout.refund_secret, &malformed),
        ok(&tx, funding(), &payout.refund_secret, &malformed),
    );
    let run = cosign_run(
        &payout.htlc,
        &tx,
        &payout.claim_secret,
        &payout.refund_secret,
    );
    let mut flipped = run.signature;
    flipped[63] ^= 1;
    let accepted = payout
        .htlc
        .with_key_signature(tx.clone(), funding(), VALUE, &flipped)
        .is_ok();
    refuse(
        f,
        "cosign/refuse-altered-signature",
        section,
        json!({
            "funding": outpoint_bytes(funding()), "htlc": terms(&payout.htlc),
            "signature": h(flipped), "tx": h(consensus::serialize(&tx)),
            "value": dec(VALUE.to_sat()),
        }),
        accepted,
    );
}

fn payee_keys(network: NetworkKind) -> Keys {
    Keys::new(secret(5), secret(6), network)
}

struct Payees {
    scan_secret: SecretKey,
    spend_secret: SecretKey,
}

fn silent_addresses(f: &mut File) -> Payees {
    let section = "Payouts to silent payment addresses";
    for (name, kind) in [("main", NetworkKind::Main), ("test", NetworkKind::Test)] {
        let address = payee_keys(kind).address();
        let text = address.to_string();
        assert_eq!(text.parse::<SpAddress>().unwrap(), address);
        f.vector(
            &format!("sp-address/{name}"),
            section,
            json!({
                "network": name, "scan": h(address.scan.serialize()),
                "spend": h(address.spend.serialize()),
            }),
            json!({ "address": text, "valid": true }),
        );
    }
    let text = payee_keys(NetworkKind::Test).address().to_string();
    let mut flipped = text.clone();
    let last = flipped.pop().unwrap();
    flipped.push(if last == 'q' { 'p' } else { 'q' });
    for (name, address) in [
        ("bad-checksum", flipped),
        ("truncated", text[..text.len() - 2].to_string()),
    ] {
        refuse(
            f,
            &format!("sp-address/refuse-{name}"),
            section,
            json!({ "address": address }),
            address.parse::<SpAddress>().is_ok(),
        );
    }
    Payees {
        scan_secret: secret(5),
        spend_secret: secret(6),
    }
}

fn share_vector(f: &mut File, name: &str, refund_secret: &SecretKey, payees: &Payees) {
    let b_scan = payees.scan_secret.public_key(secp());
    let rho = secret(7);
    let blinded = blind(&b_scan, &rho).unwrap();
    let x_r = even(refund_secret);
    let key = x_only(&x_r);
    let share = Share::new(refund_secret, &blinded).unwrap();
    assert!(share.verify(&key, &blinded));
    assert_eq!(share.point, mul(&blinded, &Scalar::from(x_r)));
    let r = SecretKey::from_slice(&tagged(
        "licash/payout-share-nonce",
        &[&x_r.secret_bytes(), &blinded.serialize()],
    ))
    .unwrap();
    let r1 = r.public_key(secp());
    let r2 = mul(&blinded, &Scalar::from(r));
    let e = tagged(
        "licash/payout-share",
        &[
            &r1.serialize(),
            &r2.serialize(),
            &key.serialize(),
            &blinded.serialize(),
            &share.point.serialize(),
        ],
    );
    assert_eq!(e, share.e);
    let s = SecretKey::from_slice(&e)
        .unwrap()
        .mul_tweak(&Scalar::from(x_r))
        .unwrap()
        .add_tweak(&Scalar::from(r))
        .unwrap();
    assert_eq!(s.secret_bytes(), share.s);
    let unblinded = share.unblind(&rho, &key).unwrap();
    assert_eq!(unblinded, mul(&b_scan, &Scalar::from(x_r)));
    f.vector(
        &format!("share/{name}"),
        "The share",
        json!({
            "B_scan": h(b_scan.serialize()), "refund_secret": h(refund_secret.secret_bytes()),
            "rho": h(rho.secret_bytes()),
        }),
        json!({
            "B_prime": h(blinded.serialize()), "R1": h(r1.serialize()), "R2": h(r2.serialize()),
            "S": h(unblinded.serialize()), "S_prime": h(share.point.serialize()),
            "X_r": h(key.serialize()), "e": h(share.e), "r": h(r.secret_bytes()),
            "s": h(share.s), "valid": true,
        }),
    );
}

fn shares(f: &mut File) {
    let payees = Payees {
        scan_secret: secret(5),
        spend_secret: secret(6),
    };
    let find = |parity: Parity| {
        (1u8..)
            .map(secret)
            .find(|s| s.x_only_public_key(secp()).1 == parity)
            .unwrap()
    };
    let (even_key, odd_key) = (find(Parity::Even), find(Parity::Odd));
    share_vector(f, "refund-key-even-y", &even_key, &payees);
    share_vector(f, "refund-key-odd-y", &odd_key, &payees);

    let b_scan = payees.scan_secret.public_key(secp());
    let blinded = blind(&b_scan, &secret(7)).unwrap();
    let share = Share::new(&even_key, &blinded).unwrap();
    let key = x_only(&even_key);
    let input = |key: &XOnlyPublicKey, blinded: &PublicKey, share: &Share| {
        json!({
            "B_prime": h(blinded.serialize()), "S_prime": h(share.point.serialize()),
            "X_r": h(key.serialize()), "e": h(share.e), "s": h(share.s),
        })
    };
    let section = "The share";
    let another = x_only(&odd_key);
    refuse(
        f,
        "share/refuse-another-refund-key",
        section,
        input(&another, &blinded, &share),
        share.verify(&another, &blinded),
    );
    let altered = Share {
        s: {
            let mut s = share.s;
            s[31] ^= 1;
            s
        },
        ..share
    };
    refuse(
        f,
        "share/refuse-altered-s",
        section,
        input(&key, &blinded, &altered),
        altered.verify(&key, &blinded),
    );
    let zero = Share {
        e: [0; 32],
        ..share
    };
    refuse(
        f,
        "share/refuse-zero-e",
        section,
        input(&key, &blinded, &zero),
        zero.verify(&key, &blinded),
    );
}

struct Derived {
    d: PublicKey,
    q: PublicKey,
    output_key: XOnlyPublicKey,
}

fn derive_output(c: &Coin, to: &SpAddress) -> (Derived, Value) {
    let htlc = &c.htlc;
    let b_scan = to.scan;
    let (x_c, x_r) = (even(&c.claim_secret), even(&c.refund_secret));
    let shared = mul(&b_scan, &Scalar::from(x_r));
    let rho = secret(7);
    let blinded = blind(&b_scan, &rho).unwrap();
    let share = Share::new(&c.refund_secret, &blinded).unwrap();
    assert_eq!(share.unblind(&rho, &htlc.refund).unwrap(), shared);

    let agg = htlc.key_agg();
    let info = htlc.spend_info();
    let (p_parity, q_parity) = parity_of(htlc);
    let a_c = agg.coefficients[0];
    let inner = mul(&mul(&b_scan, &Scalar::from(x_c)), &a_c)
        .combine(&shared)
        .unwrap();
    let inner = if odd(p_parity) {
        inner.negate(secp())
    } else {
        inner
    };
    let sum = inner
        .combine(&mul(&b_scan, &info.tap_tweak().to_scalar()))
        .unwrap();
    let d = if odd(q_parity) {
        sum.negate(secp())
    } else {
        sum
    };
    let q = lift(&info.output_key().to_x_only_public_key());
    let input_hash = tagged(
        "BIP0352/Inputs",
        &[&consensus::serialize(&funding()), &q.serialize()],
    );
    let input_hash_scalar = Scalar::from(SecretKey::from_slice(&input_hash).unwrap());
    let t_0 = tagged(
        "BIP0352/SharedSecret",
        &[
            &mul(&d, &input_hash_scalar).serialize(),
            &0u32.to_be_bytes(),
        ],
    );
    let output = to
        .spend
        .add_exp_tweak(secp(), &Scalar::from_be_bytes(t_0).unwrap())
        .unwrap()
        .x_only_public_key()
        .0;
    let claimed = claim_output(htlc, &c.claim_secret, &shared, funding(), to).unwrap();
    assert_eq!(claimed, output);
    (
        Derived {
            d,
            q,
            output_key: output,
        },
        json!({
            "D": h(d.serialize()), "Q": h(q.serialize()),
            "S": h(shared.serialize()), "g_P": sign_of(p_parity), "g_Q": sign_of(q_parity),
            "input_hash": h(input_hash), "output_key": h(output.serialize()),
            "output_script": h(p2tr(&output).as_bytes()), "t_0": h(t_0),
        }),
    )
}

fn outputs(f: &mut File, parities: &[Coin], payees: &Payees) {
    let to = Keys::new(payees.scan_secret, payees.spend_secret, NetworkKind::Test).address();
    for c in parities {
        let (derived, output) = derive_output(c, &to);
        assert_eq!(
            licash_onchain::silent::output_of_shared(&derived.d, &derived.q, funding(), &to)
                .unwrap(),
            derived.output_key
        );
        f.vector(
            &format!("output/{}", c.name),
            "The output",
            json!({
                "B_scan": h(to.scan.serialize()), "B_spend": h(to.spend.serialize()),
                "claim_secret": h(c.claim_secret.secret_bytes()),
                "funding": outpoint_bytes(funding()), "htlc": terms(&c.htlc),
                "refund_secret": h(c.refund_secret.secret_bytes()),
            }),
            output,
        );
    }
}

fn scan_vector(
    f: &mut File,
    name: &str,
    c: &Coin,
    tx: &Transaction,
    payees: &Payees,
    labels: &[u32],
) -> PublicKey {
    let keys = Keys::new(payees.scan_secret, payees.spend_secret, NetworkKind::Test);
    let scanner = keys.scanner(labels.iter().copied());
    let script = c.htlc.script_pubkey();
    let tweak = tweak(tx, &[script.as_script()]).unwrap();
    let q = lift(&c.htlc.spend_info().output_key().to_x_only_public_key());
    let input_hash = tagged(
        "BIP0352/Inputs",
        &[&consensus::serialize(&funding()), &q.serialize()],
    );
    assert_eq!(
        tweak,
        mul(
            &q,
            &Scalar::from(SecretKey::from_slice(&input_hash).unwrap())
        )
    );
    let candidates = scanner.candidates(&tweak);
    let found = scanner.scan(&tweak, &taproot_outputs(tx));
    assert_eq!(found.len(), 1);
    let spend_secret = keys.spend_secret(&found[0]).unwrap();
    assert_eq!(x_only(&spend_secret), found[0].output);
    assert!(candidates.contains(&found[0].output));
    f.vector(
        &format!("scan/{name}"),
        "What the payee's wallet scans for",
        json!({
            "labels": labels, "prevout_script": h(script.as_bytes()),
            "scan_secret": h(payees.scan_secret.secret_bytes()),
            "spend_secret": h(payees.spend_secret.secret_bytes()),
            "tx": h(consensus::serialize(tx)), "value": dec(VALUE.to_sat()),
        }),
        json!({
            "candidates": candidates.iter().map(|k| h(k.serialize())).collect::<Vec<_>>(),
            "found": [{
                "label": found[0].label, "output": h(found[0].output.serialize()),
                "spend_secret": h(spend_secret.secret_bytes()),
                "tweak": h(found[0].tweak.secret_bytes()),
            }],
            "input_hash": h(input_hash), "tweak": h(tweak.serialize()),
            "valid": true,
        }),
    );
    tweak
}

fn scanning(f: &mut File, c: &Coin, payees: &Payees) {
    let keys = Keys::new(payees.scan_secret, payees.spend_secret, NetworkKind::Test);
    let plain = keys.address();
    let (derived, _) = derive_output(c, &plain);
    let script = p2tr(&derived.output_key);
    let by_leaf = c
        .htlc
        .claim_exact(
            funding(),
            VALUE,
            script.clone(),
            PAID,
            &c.claim_secret,
            &PREIMAGE,
        )
        .unwrap();
    let tweak_leaf = scan_vector(f, "leaf-path", c, &by_leaf, payees, &[]);

    let unsigned_key = c
        .htlc
        .key_claim_exact(funding(), VALUE, script, PAID)
        .unwrap();
    let run = cosign_run(&c.htlc, &unsigned_key, &c.claim_secret, &c.refund_secret);
    let by_key = c
        .htlc
        .with_key_signature(unsigned_key, funding(), VALUE, &run.signature)
        .unwrap();
    let tweak_key = scan_vector(f, "key-path", c, &by_key, payees, &[]);
    assert_eq!(tweak_leaf, tweak_key);

    let labeled = keys.scanner([1]).labeled(1);
    let (derived, _) = derive_output(c, &labeled);
    let by_leaf = c
        .htlc
        .claim_exact(
            funding(),
            VALUE,
            p2tr(&derived.output_key),
            PAID,
            &c.claim_secret,
            &PREIMAGE,
        )
        .unwrap();
    scan_vector(f, "labeled-address", c, &by_leaf, payees, &[1]);
}

fn deadlines(f: &mut File, c: &Coin) {
    let section = "Fee rates against a deadline";
    for left in [0u32, 3, 4, 288, 289] {
        f.vector(
            &format!("deadline/target-{left}"),
            section,
            json!({ "left": left }),
            json!({ "target": deadline::target(left) }),
        );
    }
    let floor = FeeRate::from_sat_per_kwu(250);
    let estimate = FeeRate::from_sat_per_kwu(500);
    let kwu = |r: FeeRate| dec(r.to_sat_per_kwu());
    let rates = [
        ("100-left", Some(estimate), 100),
        ("12-left", Some(estimate), 12),
        ("11-left", Some(estimate), 11),
        ("9-left", Some(estimate), 9),
        ("8-left", Some(estimate), 8),
        ("3-left", Some(estimate), 3),
        ("2-left", Some(estimate), 2),
        ("0-left", Some(estimate), 0),
        ("no-estimate", None, 100),
        (
            "estimate-below-the-floor",
            Some(FeeRate::from_sat_per_kwu(100)),
            100,
        ),
        ("no-estimate-at-0-left", None, 0),
    ];
    for (name, estimate, left) in rates {
        f.vector(
            &format!("deadline/rate-{name}"),
            section,
            json!({ "estimate": estimate.map(kwu), "floor": kwu(floor), "left": left }),
            json!({ "rate": kwu(deadline::rate(estimate, floor, left)) }),
        );
    }

    for (name, fee, vsize, old) in [
        ("replaces/one-sat-a-vbyte-short", 1_100u64, 150u64, 1_000u64),
        ("replaces/exactly-one-sat-a-vbyte", 1_150, 150, 1_000),
        ("replaces/lower-fee", 1_000, 0, 1_001),
    ] {
        f.vector(
            &format!("deadline/{name}"),
            section,
            json!({ "fee": dec(fee), "old_fee": dec(old), "vsize": vsize }),
            json!({
                "replaces": deadline::replaces(Amount::from_sat(fee), vsize, Amount::from_sat(old)),
            }),
        );
    }

    let claim = |kwu: u64| {
        c.htlc
            .claim_tx(
                funding(),
                VALUE,
                payee(),
                FeeRate::from_sat_per_kwu(kwu),
                &c.claim_secret,
                &PREIMAGE,
            )
            .unwrap()
    };
    let key_claim = |kwu: u64| {
        let tx = c
            .htlc
            .key_claim_capped(funding(), VALUE, payee(), FeeRate::from_sat_per_kwu(kwu))
            .unwrap();
        let run = cosign_run(&c.htlc, &tx, &c.claim_secret, &c.refund_secret);
        c.htlc
            .with_key_signature(tx, funding(), VALUE, &run.signature)
            .unwrap()
    };
    let pairs = [
        ("higher-rate", claim(1_000), claim(2_000)),
        ("same-spend", claim(1_000), claim(1_000)),
        ("lower-rate", claim(2_000), claim(1_000)),
        ("fee-below-the-increment", claim(1_000), claim(1_100)),
        (
            "script-claim-over-key-claim-at-one-rate",
            key_claim(1_000),
            claim(1_000),
        ),
    ];
    for (name, old, new) in pairs {
        f.vector(
            &format!("deadline/takes-place/{name}"),
            section,
            json!({
                "new_tx": h(consensus::serialize(&new)), "old_tx": h(consensus::serialize(&old)),
                "value": dec(VALUE.to_sat()),
            }),
            json!({ "takes_place": deadline::takes_place(&old, &new, VALUE) }),
        );
    }
}
