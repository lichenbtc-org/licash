//! `12-swaps.json`: chapter 12, `docs/spec/12-swaps.md`.

use crate::harness::File;
use bitcoin::{
    hashes::Hash,
    secp256k1::{Secp256k1, SecretKey},
};
use hex::encode as h;
use licash::{
    address::{Address, OwnerKeys},
    amount::Msat,
    crypto::{generator_mul, schnorr_sign, tagged_hash, Point, ScalarBytes},
    spend::{ChainProfile, PointTerms, ProposalId},
};
use licash_api::{
    memo,
    swaps::{
        Chain, Deposits, Donations, Hub, Info, Lightning, LightningQuote, LightningQuoted,
        LightningRequest, LightningSwap, NameRequest, Named, Notes, Part, ReceiveRequest, Receives,
        ReleaseRequest, Released, Request, Swap, FEATURE_COSIGN, FEATURE_LIGHTNING_QUOTE,
        FEATURE_PARTS, FEATURE_POINT_SWAPS, FEATURE_RECEIVE_EXACT, FEATURE_RELEASE,
        FORGOTTEN_AFTER, MAX_PARTS,
    },
    Code, Fee, Locks, Pinned, Problem, ReceiveStatus, Receiving,
};
use licash_lightning::{cltv_limit, CLTV_MARGIN};
use licash_swaps::{
    named_metadata, names_domain, Config, INVOICE_CLTV, INVOICE_EXPIRY, MAX_NAMES, METADATA,
    PER_SOURCE, RECEIVE_BLOCKS, RECEIVE_EXPIRY, SETTLE_MARGIN, START_ROOM,
};
use licash_wallet::{SwapLimits, SWAP_CEILING, SWAP_SPARE};
use lightning_invoice::{Bolt11Invoice, Currency, InvoiceBuilder, PaymentSecret};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
const ORDER: &str = "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141";
const SECRET_T: [u8; 32] = [0x1a; 32];
const TWEAK_D: [u8; 32] = [0x2b; 32];
const TWEAK_E: [u8; 32] = [0x3c; 32];
const PREIMAGE: [u8; 32] = [0x99; 32];

fn seed_a() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn seed_b() -> [u8; 32] {
    std::array::from_fn(|i| 0x20 + i as u8)
}

fn owner(seed: [u8; 32]) -> OwnerKeys {
    OwnerKeys::from_seed(&seed).unwrap()
}

fn address(seed: [u8; 32]) -> Address {
    owner(seed).address()
}

fn addr_hex(seed: [u8; 32]) -> String {
    h(address(seed).to_bytes())
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn id_hex(n: u8) -> String {
    h([n; 32])
}

fn pid(n: u8) -> ProposalId {
    ProposalId::from_bytes([n; 32])
}

fn order() -> [u8; 32] {
    hex::decode(ORDER).unwrap().try_into().unwrap()
}

fn node_hex(n: u8) -> String {
    h(Point::from_projective(&generator_mul(&ScalarBytes([n; 32]).to_scalar().unwrap())).0)
}

fn point_terms(point: Point) -> Result<PointTerms, licash::Error> {
    PointTerms::new(REGTEST, [0x55; 32], 1000, 3, point)
}

fn pays(point: &Point, secret: &[u8; 32]) -> bool {
    point_terms(*point).unwrap().pays(secret)
}

fn fee_of(base: u64, ppm: u64) -> Fee {
    Fee {
        base: Msat::from_msat(base),
        ppm,
    }
}

fn fee_json(base: u64, ppm: u64) -> Value {
    json!({ "base_msat": base, "ppm": ppm })
}

fn read<T: DeserializeOwned + Serialize>(
    body: &Value,
    check: impl Fn(&T) -> bool,
) -> Option<Value> {
    let parsed: T = serde_json::from_value(body.clone()).ok()?;
    check(&parsed).then(|| serde_json::to_value(&parsed).unwrap())
}

fn form<T: DeserializeOwned + Serialize>(
    f: &mut File,
    name: &str,
    section: &str,
    body: Value,
    check: impl Fn(&T) -> bool,
) {
    let json = read::<T>(&body, check).unwrap_or_else(|| panic!("{name} is refused"));
    f.vector(
        name,
        section,
        json!({ "body": body }),
        json!({ "valid": true, "json": json }),
    );
}

fn refuse<T: DeserializeOwned + Serialize>(
    f: &mut File,
    name: &str,
    section: &str,
    body: Value,
    check: impl Fn(&T) -> bool,
) {
    assert!(read::<T>(&body, check).is_none(), "{name} is accepted");
    f.vector(name, section, json!({ "body": body }), valid(false));
}

fn any<T>(_: &T) -> bool {
    true
}

fn invoice(msat: u64, cltv: u64) -> String {
    let key = SecretKey::from_slice(&[2; 32]).unwrap();
    let secp = Secp256k1::new();
    let builder = InvoiceBuilder::new(Currency::Bitcoin)
        .description("a vector".to_string())
        .payment_hash(bitcoin::hashes::sha256::Hash::from_byte_array(
            licash::spend::lock_hash(&PREIMAGE),
        ))
        .payment_secret(PaymentSecret([42; 32]))
        .duration_since_epoch(Duration::from_secs(1_700_000_000))
        .amount_milli_satoshis(msat)
        .expiry_time(Duration::from_secs(3600));
    builder
        .min_final_cltv_expiry_delta(cltv)
        .build_signed(|m| secp.sign_ecdsa_recoverable(m, &key))
        .unwrap()
        .to_string()
}

fn swap_request(parts: usize, tweak: Option<&str>, lock: &str) -> Value {
    let mut body = json!({
        "from": addr_hex(seed_a()),
        "lock": lock,
        "to": addr_hex(seed_b()),
        "address": addr_hex([1; 32]),
        "amount_msat": 250_000_000u64,
    });
    if let Some(tweak) = tweak {
        body["tweak"] = json!(tweak);
    }
    if parts > 0 {
        let part = json!({
            "from": addr_hex([0x40; 32]),
            "lock": id_hex(0x12),
            "tweak": h(TWEAK_E),
        });
        body["parts"] = Value::Array(vec![part; parts]);
    }
    body
}

fn request_ok(r: &Request) -> bool {
    r.lock().is_ok() && r.tweak().is_ok() && r.all_parts().is_ok()
}

fn info_body() -> Value {
    json!({
        "address": addr_hex([0x70; 32]),
        "fee": fee_json(0, 2000),
        "min_msat": 1_000_000u64,
        "max_msat": 1_000_000_000u64,
        "margin": 60,
        "hubs": [hub_body(true)],
    })
}

fn hub_body(full: bool) -> Value {
    let mut hub = json!({ "address": addr_hex(seed_a()), "max_msat": 5_000_000_000u64 });
    if full {
        hub["margin"] = json!(72);
        hub["takes_msat"] = json!(2_000_000_000u64);
        hub["pinned"] = json!({
            "keysets": [id_hex(0xa1), id_hex(0xa2)],
            "nostr": id_hex(0xb1),
            "proof": h([0x0c; 64]),
        });
    }
    hub
}

fn chain_body() -> Value {
    json!({
        "fee": fee_json(1000, 3000),
        "miner": 300,
        "rate": 2000,
        "min": 10_000,
        "max": 5_000_000,
        "margin": 24,
    })
}

fn lightning_body() -> Value {
    json!({
        "node": node_hex(5),
        "fee": fee_json(1000, 5000),
        "max_msat": 400_000_000u64,
        "slack": 40,
        "notes": [{
            "node": node_hex(6),
            "fee": fee_json(0, 1000),
            "blocks": 50,
            "hubs": [addr_hex(seed_a())],
        }],
    })
}

fn donations_body() -> Value {
    json!({
        "url": "https://pay.example.com",
        "fee": fee_json(1000, 10000),
        "min_msat": 1_000_000u64,
        "max_msat": 100_000_000u64,
        "names": "pay.example.com",
        "bound_name_fee_msat": 5000,
    })
}

fn receive_body() -> Value {
    json!({ "fee": fee_json(1000, 2000), "min_msat": 1_000_000u64, "max_msat": 50_000_000u64 })
}

fn deposits_body() -> Value {
    json!({
        "fee": fee_json(1000, 2000),
        "miner": 250,
        "min": 20_000,
        "max": 2_000_000,
        "depth": 3,
        "window": 12,
        "timeout": 144,
    })
}

fn without(mut body: Value, key: &str) -> Value {
    body.as_object_mut().unwrap().remove(key);
    body
}

fn with(mut body: Value, key: &str, value: Value) -> Value {
    body[key] = value;
    body
}

#[test]
fn swaps() {
    let mut f = File::new("12-swaps", "12-swaps.md");
    problems(&mut f);
    info_document(&mut f);
    sections_of_info(&mut f);
    features(&mut f);
    fees(&mut f);
    points(&mut f);
    requests(&mut f);
    answers(&mut f);
    parts(&mut f);
    releases(&mut f);
    invoices(&mut f);
    receipts(&mut f);
    donations(&mut f);
    client_checks(&mut f);
    f.check();
}

fn problems(f: &mut File) {
    let section = "Codes a provider answers";
    for code in ["invalid", "unknown_lock", "declined", "unavailable"] {
        form::<Problem>(
            f,
            &format!("problem/{}", code.replace('_', "-")),
            section,
            json!({ "code": code, "message": "a message, for people" }),
            any,
        );
    }
    form::<Problem>(
        f,
        "problem/code-of-a-later-version",
        section,
        json!({ "code": "from_the_future", "message": "read by its message alone" }),
        |p| p.code == Code::Unknown,
    );
    refuse::<Problem>(
        f,
        "problem/refuse-no-message",
        section,
        json!({ "code": "declined" }),
        any,
    );
}

fn info_document(f: &mut File) {
    let section = "The info document";
    let info_ok = |i: &Info| {
        i.hubs
            .iter()
            .all(|hub| hub.pinned.as_ref().is_none_or(|p| p.ids().is_ok()))
    };
    form::<Info>(f, "info/minimal", section, info_body(), info_ok);
    let mut full = info_body();
    full["nostr"] = json!(id_hex(0xc1));
    full["chain"] = chain_body();
    full["lightning"] = lightning_body();
    full["donations"] = donations_body();
    full["receive"] = receive_body();
    full["deposits"] = deposits_body();
    full["features"] = json!(["point-locks", "parts", "release"]);
    form::<Info>(f, "info/full", section, full.clone(), info_ok);

    let mut extra = info_body();
    extra["future"] = json!({ "anything": 1 });
    extra["features"] = json!(["point-locks", "a-feature-of-a-later-version"]);
    form::<Info>(
        f,
        "info/unknown-field-and-feature-ignored",
        section,
        extra,
        info_ok,
    );
    form::<Info>(
        f,
        "info/empty-features-left-out",
        section,
        with(info_body(), "features", json!([])),
        info_ok,
    );

    for (name, body) in [
        ("missing-fee", without(info_body(), "fee")),
        ("missing-margin", without(info_body(), "margin")),
        ("missing-hubs", without(info_body(), "hubs")),
        ("missing-max", without(info_body(), "max_msat")),
        (
            "address-of-98-bytes",
            with(info_body(), "address", json!(h([1u8; 98]))),
        ),
        (
            "amount-as-text",
            with(info_body(), "min_msat", json!("1000000")),
        ),
        ("negative-margin", with(info_body(), "margin", json!(-1))),
        ("not-an-object", json!([])),
    ] {
        refuse::<Info>(f, &format!("info/refuse-{name}"), section, body, info_ok);
    }

    let mut many = info_body();
    many["hubs"][0]["pinned"] = json!({
        "keysets": vec![id_hex(0xa1); 65],
        "proof": h([0x0c; 64]),
    });
    refuse::<Info>(f, "info/refuse-pinned-65-keysets", section, many, info_ok);
    let mut short = info_body();
    short["hubs"][0]["pinned"] = json!({ "keysets": [h([0xa1; 31])], "proof": h([0x0c; 64]) });
    refuse::<Info>(
        f,
        "info/refuse-pinned-keyset-of-31-bytes",
        section,
        short,
        info_ok,
    );
    let mut sixty_four = info_body();
    sixty_four["hubs"][0]["pinned"] = json!({
        "keysets": vec![id_hex(0xa1); 64],
        "proof": h([0x0c; 64]),
    });
    form::<Info>(f, "info/pinned-64-keysets", section, sixty_four, info_ok);
}

fn sections_of_info(f: &mut File) {
    let hubs = "`hubs`";
    form::<Hub>(f, "hub/minimal", hubs, hub_body(false), any);
    form::<Hub>(f, "hub/full", hubs, hub_body(true), any);
    refuse::<Hub>(
        f,
        "hub/refuse-missing-max",
        hubs,
        without(hub_body(false), "max_msat"),
        any,
    );
    refuse::<Hub>(
        f,
        "hub/refuse-margin-as-text",
        hubs,
        with(hub_body(false), "margin", json!("72")),
        any,
    );
    let hub = |margin: Option<u32>| Hub {
        address: address(seed_a()),
        max: Msat::from_msat(1),
        margin,
        takes: None,
        pinned: None,
    };
    let info: Info = serde_json::from_value(info_body()).unwrap();
    for (name, margin) in [("hub-states-none", None), ("hub-states-one", Some(72))] {
        f.vector(
            &format!("margin/{name}"),
            hubs,
            json!({ "margin": info.margin, "hub_margin": margin }),
            json!({ "margin": info.margin_at(&hub(margin)) }),
        );
    }

    let pinned = "`hubs`";
    let keysets = [[0xa1; 32], [0xa2; 32]];
    let spend = owner(seed_a());
    let hub_address = address(seed_a());
    let identity = |network: ChainProfile, nostr: Option<&str>, ids: &[[u8; 32]]| {
        let (named, key) = match nostr {
            Some(key) => ([1u8], hex::decode(key).unwrap()),
            None => ([0u8], vec![0; 32]),
        };
        let count = (ids.len() as u32).to_be_bytes();
        let (tag, bytes) = ([network.tag()], hub_address.to_bytes());
        let mut parts: Vec<&[u8]> = vec![&tag, &bytes, &named, &key, &count];
        parts.extend(ids.iter().map(|id| id.as_slice()));
        tagged_hash("licash/hub/identity/v1", &parts)
    };
    let nostr = id_hex(0xb1);
    let case = |ids: &[[u8; 32]], nostr: Option<&str>| Pinned {
        keysets: ids.iter().map(|k| licash_api::Hex(k.to_vec())).collect(),
        nostr: nostr.map(str::to_string),
        proof: licash_api::Hex(vec![0; 64]),
    };
    let mut good = Vec::new();
    for (name, ids, key) in [
        ("with-nostr", keysets.to_vec(), Some(nostr.as_str())),
        ("without-nostr", keysets.to_vec(), None),
        ("no-keysets", vec![], None),
    ] {
        let id = identity(REGTEST, key, &ids);
        let vector = format!("pinned/proof-{name}");
        let kept = f
            .kept(&vector, "proof")
            .filter(|p| {
                let mut candidate = case(&ids, key);
                candidate.proof = licash_api::Hex(p.clone());
                candidate.verify(&hub_address, REGTEST).is_ok()
            })
            .unwrap_or_else(|| schnorr_sign(spend.spend_secret(), &id).unwrap().0.to_vec());
        let mut pinned_of = case(&ids, key);
        pinned_of.proof = licash_api::Hex(kept.clone());
        pinned_of.verify(&hub_address, REGTEST).unwrap();
        if good.is_empty() {
            good = kept.clone();
        }
        f.vector(
            &vector,
            pinned,
            json!({
                "network": REGTEST.name(),
                "address": h(hub_address.to_bytes()),
                "nostr": key,
                "keysets": ids.iter().map(h).collect::<Vec<_>>(),
                "proof": h(&kept),
            }),
            json!({ "valid": true, "identity": h(id) }),
        );
    }
    let ids = keysets.to_vec();
    let mut flipped = good.clone();
    flipped[0] ^= 1;
    let mut other = case(&ids, Some(nostr.as_str()));
    other.proof = licash_api::Hex(flipped.clone());
    assert!(other.verify(&hub_address, REGTEST).is_err());
    f.vector(
        "pinned/refuse-flipped-proof",
        pinned,
        json!({
            "network": REGTEST.name(),
            "address": h(hub_address.to_bytes()),
            "nostr": nostr,
            "keysets": ids.iter().map(h).collect::<Vec<_>>(),
            "proof": h(&flipped),
        }),
        valid(false),
    );
    let mut reordered = case(&[ids[1], ids[0]], Some(nostr.as_str()));
    reordered.proof = licash_api::Hex(good.clone());
    assert!(reordered.verify(&hub_address, REGTEST).is_err());
    f.vector(
        "pinned/refuse-keysets-in-another-order",
        pinned,
        json!({
            "network": REGTEST.name(),
            "address": h(hub_address.to_bytes()),
            "nostr": nostr,
            "keysets": [h(ids[1]), h(ids[0])],
            "proof": h(&good),
        }),
        valid(false),
    );
    let mut elsewhere = case(&ids, Some(nostr.as_str()));
    elsewhere.proof = licash_api::Hex(good.clone());
    assert!(elsewhere.verify(&address(seed_b()), REGTEST).is_err());
    f.vector(
        "pinned/refuse-proof-of-another-hub",
        pinned,
        json!({
            "network": REGTEST.name(),
            "address": addr_hex(seed_b()),
            "nostr": nostr,
            "keysets": ids.iter().map(h).collect::<Vec<_>>(),
            "proof": h(&good),
        }),
        valid(false),
    );

    let section = "`chain`";
    form::<Chain>(f, "chain/form", section, chain_body(), any);
    refuse::<Chain>(
        f,
        "chain/refuse-missing-margin",
        section,
        without(chain_body(), "margin"),
        any,
    );
    refuse::<Chain>(
        f,
        "chain/refuse-missing-fee",
        section,
        without(chain_body(), "fee"),
        any,
    );
    let chain: Chain = serde_json::from_value(chain_body()).unwrap();
    for (name, fee, miner, value) in [
        ("usual", (1000, 3000), 300, 100_000u64),
        ("fee-rounds-up", (0, 1), 0, 1_500),
        ("no-fee", (0, 0), 0, 21),
        ("value-past-msat", (0, 0), 7, u64::MAX / 1000 + 1),
    ] {
        let terms = Chain {
            fee: fee_of(fee.0, fee.1),
            miner,
            ..chain
        };
        f.vector(
            &format!("chain/pays-{name}"),
            section,
            json!({ "fee": fee_json(fee.0, fee.1), "miner": miner, "value": dec(value) }),
            json!({ "pays_msat": dec(terms.pays(value).msat()) }),
        );
    }

    let section = "`lightning`";
    form::<Lightning>(f, "lightning/form", section, lightning_body(), any);
    form::<Lightning>(
        f,
        "lightning/notes-left-out-when-empty",
        section,
        with(lightning_body(), "notes", json!([])),
        any,
    );
    refuse::<Lightning>(
        f,
        "lightning/refuse-missing-slack",
        section,
        without(lightning_body(), "slack"),
        any,
    );
    let mut no_blocks = lightning_body();
    no_blocks["notes"][0] = without(no_blocks["notes"][0].clone(), "blocks");
    refuse::<Lightning>(
        f,
        "lightning/refuse-notes-entry-missing-blocks",
        section,
        no_blocks,
        any,
    );
    let mut no_hubs = lightning_body();
    no_hubs["notes"][0] = without(no_hubs["notes"][0].clone(), "hubs");
    form::<Lightning>(
        f,
        "lightning/notes-entry-without-hubs",
        section,
        no_hubs,
        any,
    );

    let section = "`donations`";
    form::<Donations>(f, "donations/form", section, donations_body(), any);
    form::<Donations>(
        f,
        "donations/free-name-left-out",
        section,
        with(donations_body(), "bound_name_fee_msat", json!(0)),
        any,
    );
    form::<Donations>(
        f,
        "donations/without-names",
        section,
        without(donations_body(), "names"),
        any,
    );
    refuse::<Donations>(
        f,
        "donations/refuse-missing-url",
        section,
        without(donations_body(), "url"),
        any,
    );

    let section = "`receive`";
    form::<Receives>(f, "receive/form", section, receive_body(), any);
    refuse::<Receives>(
        f,
        "receive/refuse-missing-max",
        section,
        without(receive_body(), "max_msat"),
        any,
    );

    let section = "`deposits`";
    form::<Deposits>(f, "deposits/form", section, deposits_body(), any);
    refuse::<Deposits>(
        f,
        "deposits/refuse-missing-timeout",
        section,
        without(deposits_body(), "timeout"),
        any,
    );
    refuse::<Deposits>(
        f,
        "deposits/refuse-missing-depth",
        section,
        without(deposits_body(), "depth"),
        any,
    );
    for (name, fee, miner, amount) in [
        ("usual", (1000, 2000), 250, 100_000u64),
        ("fee-rounds-up-to-the-satoshi", (0, 1), 0, 1_500),
        ("base-below-a-satoshi", (1, 0), 0, 5),
        ("saturates", (0, 0), u64::MAX, 1),
    ] {
        let terms = Deposits {
            fee: fee_of(fee.0, fee.1),
            miner,
            ..serde_json::from_value(deposits_body()).unwrap()
        };
        f.vector(
            &format!("deposits/pays-{name}"),
            section,
            json!({ "fee": fee_json(fee.0, fee.1), "miner": dec(miner), "amount": dec(amount) }),
            json!({ "pays": dec(terms.pays(amount)) }),
        );
    }
}

fn features(f: &mut File) {
    f.vector(
        "features/names",
        "Features",
        json!({}),
        json!({
            "point_locks": FEATURE_POINT_SWAPS,
            "parts": FEATURE_PARTS,
            "release": FEATURE_RELEASE,
            "lightning_quote": FEATURE_LIGHTNING_QUOTE,
            "receive_exact": FEATURE_RECEIVE_EXACT,
            "cosign": FEATURE_COSIGN,
        }),
    );
}

fn fees(f: &mut File) {
    let section = "Fees";
    form::<Fee>(f, "fee/form", section, fee_json(100, 100), any);
    refuse::<Fee>(
        f,
        "fee/refuse-missing-ppm",
        section,
        json!({ "base_msat": 100 }),
        any,
    );
    refuse::<Fee>(
        f,
        "fee/refuse-missing-base",
        section,
        json!({ "ppm": 100 }),
        any,
    );
    refuse::<Fee>(
        f,
        "fee/refuse-negative-ppm",
        section,
        json!({ "base_msat": 100, "ppm": -1 }),
        any,
    );
    let max = u64::MAX;
    for (name, base, ppm, amount) in [
        ("the-example", 100, 100, 10_000),
        ("zero-amount", 100, 100, 0),
        ("zero-fee", 0, 0, 1_000_000),
        ("base-only", 5000, 0, 123_456_789),
        ("exact-division", 0, 1000, 1_000_000),
        ("one-over-rounds-up", 0, 1000, 1_000_001),
        ("one-part-in-a-million", 0, 1, 1),
        ("ppm-of-a-million-is-the-amount", 0, 1_000_000, 777_777),
        ("above-a-million-ppm", 10, 2_500_000, 1_001),
        ("sum-saturates", max, 1000, 1_000_000),
        ("quotient-past-u64", 0, max, max),
        ("quotient-past-u64-with-base", 7, max, 1_000_001),
        ("largest-quotient-that-fits", 0, 1_000_000, max),
    ] {
        let fee = fee_of(base, ppm);
        f.vector(
            &format!("fee/due-{name}"),
            section,
            json!({ "base_msat": dec(base), "ppm": dec(ppm), "amount_msat": dec(amount) }),
            json!({ "fee_msat": dec(fee.due(Msat::from_msat(amount)).msat()) }),
        );
    }
    for (name, amount) in [
        ("the-reference-limit", 10_000_000u64),
        ("a-small-swap", 1_000_000),
    ] {
        let usual = SwapLimits::usual(Msat::from_msat(amount));
        assert_eq!(usual.margin, SWAP_CEILING);
        assert_eq!(usual.spare, Some(SWAP_SPARE));
        f.vector(
            &format!("limits/usual-{name}"),
            section,
            json!({ "amount_msat": dec(amount) }),
            json!({
                "fee_msat": dec(usual.fee.msat()),
                "margin": usual.margin,
                "spare": usual.spare,
            }),
        );
    }
}

fn points(f: &mut File) {
    let section = "The secrets and the points";
    let sc = |b: &[u8; 32]| ScalarBytes(*b).to_scalar().unwrap();
    let wrap_t = {
        let mut t = order();
        t[31] -= 1;
        t
    };
    let wrap_d = {
        let mut d = [0u8; 32];
        d[31] = 5;
        d
    };
    for (name, t, d) in [
        ("usual", SECRET_T, TWEAK_D),
        ("sum-wraps-the-order", wrap_t, wrap_d),
        ("tweak-is-one", SECRET_T, {
            let mut d = [0u8; 32];
            d[31] = 1;
            d
        }),
    ] {
        let (ts, ds) = (sc(&t), sc(&d));
        let big_t = Point::from_projective(&generator_mul(&ts));
        let big_p = Point::from_projective(&(generator_mul(&ts) + generator_mul(&ds)));
        let s = ScalarBytes::from_scalar(&(ts + ds)).0;
        let back = ScalarBytes::from_scalar(&(sc(&s) - ds)).0;
        assert!(pays(&big_p, &s));
        assert!(pays(&big_t, &back));
        assert_eq!(back, t);
        assert!(!pays(&big_p, &t));
        assert!(!pays(&big_t, &s));
        f.vector(
            &format!("point/{name}"),
            section,
            json!({ "t": h(t), "d": h(d) }),
            json!({ "T": h(big_t.0), "P": h(big_p.0), "s": h(s), "t_from_s": h(back) }),
        );
        f.vector(
            &format!("point/{name}-pays"),
            section,
            json!({ "point": h(big_p.0), "secret": h(s) }),
            valid(true),
        );
        f.vector(
            &format!("point/{name}-t-does-not-pay-p"),
            section,
            json!({ "point": h(big_p.0), "secret": h(t) }),
            valid(false),
        );
    }
    let ts = sc(&SECRET_T);
    let negated = ScalarBytes::from_scalar(&-ts).0;
    assert_eq!(ScalarBytes::from_scalar(&(ts + sc(&negated))).0, [0; 32]);
    assert!(point_terms(Point([0; 33])).is_err());
    f.vector(
        "point/refuse-tweak-that-cancels-t",
        section,
        json!({ "t": h(SECRET_T), "d": h(negated) }),
        valid(false),
    );
    assert!(ScalarBytes([0; 32]).to_nonzero().is_err());
    f.vector(
        "point/refuse-zero-tweak",
        section,
        json!({ "t": h(SECRET_T), "d": h([0u8; 32]) }),
        valid(false),
    );
    assert!(ScalarBytes(order()).to_nonzero().is_err());
    f.vector(
        "point/refuse-tweak-not-below-the-order",
        section,
        json!({ "t": h(SECRET_T), "d": ORDER }),
        valid(false),
    );
    let bad_point = {
        let mut p = [0u8; 33];
        p[0] = 5;
        Point(p)
    };
    assert!(bad_point.to_projective().is_err());
    f.vector(
        "point/refuse-t-that-is-not-a-point",
        section,
        json!({ "T": h(bad_point.0), "d": h(TWEAK_D) }),
        valid(false),
    );

    let section = "Swaps paid by several locks";
    let (ts, ds, es) = (sc(&SECRET_T), sc(&TWEAK_D), sc(&TWEAK_E));
    let big_t = Point::from_projective(&generator_mul(&ts));
    let big_p = Point::from_projective(&(generator_mul(&ts) + generator_mul(&ds)));
    let part = Point::from_projective(&(generator_mul(&ts) + generator_mul(&es)));
    let s = ScalarBytes::from_scalar(&(ts + ds)).0;
    let scalar = ScalarBytes::from_scalar(&(ts + es)).0;
    let from_s = ScalarBytes::from_scalar(&((sc(&s) - ds) + es)).0;
    assert_eq!(scalar, from_s);
    assert!(pays(&part, &scalar));
    assert!(!pays(&big_p, &scalar));
    assert!(!pays(&part, &s));
    f.vector(
        "parts/point-of-a-part",
        section,
        json!({ "t": h(SECRET_T), "d": h(TWEAK_D), "e": h(TWEAK_E) }),
        json!({
            "T": h(big_t.0),
            "P": h(big_p.0),
            "part_point": h(part.0),
            "part_scalar": h(scalar),
            "part_scalar_from_s": h(from_s),
        }),
    );
    f.vector(
        "parts/part-scalar-pays-part-point",
        section,
        json!({ "point": h(part.0), "secret": h(scalar) }),
        valid(true),
    );
    f.vector(
        "parts/part-scalar-does-not-pay-p",
        section,
        json!({ "point": h(big_p.0), "secret": h(scalar) }),
        valid(false),
    );
}

fn requests(f: &mut File) {
    let section = "The request";
    let request = swap_request(0, Some(&h(TWEAK_D)), &id_hex(0x11));
    let built = Request::new(
        &address(seed_a()),
        &pid(0x11),
        &address(seed_b()),
        &address([1; 32]),
        Msat::from_msat(250_000_000),
    )
    .tweaked(&ScalarBytes(TWEAK_D));
    assert_eq!(
        serde_json::from_value::<Request>(request.clone()).unwrap(),
        built
    );
    form::<Request>(f, "request/with-tweak", section, request, request_ok);
    form::<Request>(
        f,
        "request/without-tweak-reads",
        section,
        swap_request(0, None, &id_hex(0x11)),
        request_ok,
    );
    let one_part = swap_request(1, Some(&h(TWEAK_D)), &id_hex(0x11));
    let built =
        built.with_part(Part::new(&address([0x40; 32]), &pid(0x12)).tweaked(&ScalarBytes(TWEAK_E)));
    assert_eq!(
        serde_json::from_value::<Request>(one_part.clone()).unwrap(),
        built
    );
    form::<Request>(f, "request/with-a-part", section, one_part, request_ok);

    let n_minus_1 = {
        let mut n = order();
        n[31] -= 1;
        h(n)
    };
    form::<Request>(
        f,
        "request/tweak-below-the-order",
        section,
        swap_request(0, Some(&n_minus_1), &id_hex(0x11)),
        request_ok,
    );
    for (name, body) in [
        (
            "lock-of-31-bytes",
            swap_request(0, Some(&h(TWEAK_D)), &h([0x11u8; 31])),
        ),
        (
            "lock-of-33-bytes",
            swap_request(0, Some(&h(TWEAK_D)), &h([0x11u8; 33])),
        ),
        (
            "lock-not-hex",
            swap_request(0, Some(&h(TWEAK_D)), &"zz".repeat(32)),
        ),
        (
            "zero-tweak",
            swap_request(0, Some(&h([0u8; 32])), &id_hex(0x11)),
        ),
        (
            "tweak-equal-to-the-order",
            swap_request(0, Some(ORDER), &id_hex(0x11)),
        ),
        (
            "tweak-of-31-bytes",
            swap_request(0, Some(&h([0x2bu8; 31])), &id_hex(0x11)),
        ),
        (
            "missing-to",
            without(swap_request(0, Some(&h(TWEAK_D)), &id_hex(0x11)), "to"),
        ),
        (
            "amount-as-text",
            with(
                swap_request(0, Some(&h(TWEAK_D)), &id_hex(0x11)),
                "amount_msat",
                json!("250000000"),
            ),
        ),
        (
            "eight-parts",
            swap_request(MAX_PARTS, Some(&h(TWEAK_D)), &id_hex(0x11)),
        ),
    ] {
        refuse::<Request>(
            f,
            &format!("request/refuse-{name}"),
            section,
            body,
            request_ok,
        );
    }
    form::<Request>(
        f,
        "request/seven-parts",
        section,
        swap_request(MAX_PARTS - 1, Some(&h(TWEAK_D)), &id_hex(0x11)),
        |r: &Request| request_ok(r) && r.all_parts().unwrap().len() == MAX_PARTS,
    );
    let mut part_zero = swap_request(1, Some(&h(TWEAK_D)), &id_hex(0x11));
    part_zero["parts"][0]["tweak"] = json!(h([0u8; 32]));
    refuse::<Request>(
        f,
        "request/refuse-part-with-zero-tweak",
        section,
        part_zero,
        request_ok,
    );
    let mut part_lock = swap_request(1, Some(&h(TWEAK_D)), &id_hex(0x11));
    part_lock["parts"][0]["lock"] = json!(h([0x12u8; 31]));
    refuse::<Request>(
        f,
        "request/refuse-part-with-lock-of-31-bytes",
        section,
        part_lock,
        request_ok,
    );
}

fn answers(f: &mut File) {
    let section = "The answer and its states";
    let answer = |state: &str| {
        json!({
            "id": id_hex(0x11),
            "state": state,
            "amount_msat": 250_000_000u64,
            "lock": id_hex(0x21),
            "expiry": 812_345,
        })
    };
    let check = |s: &Swap| s.lock().is_ok();
    for state in ["accepted", "locked", "paid", "done", "refunded", "failed"] {
        form::<Swap>(
            f,
            &format!("swap/state-{state}"),
            section,
            answer(state),
            check,
        );
    }
    form::<Swap>(
        f,
        "swap/state-of-a-later-version",
        section,
        answer("settling"),
        |s: &Swap| s.state == licash_api::swaps::State::Unknown,
    );
    form::<Swap>(
        f,
        "swap/failed-without-lock-with-reason",
        section,
        without(
            with(answer("failed"), "reason", json!("not locked: no route")),
            "lock",
        ),
        check,
    );
    refuse::<Swap>(
        f,
        "swap/refuse-missing-expiry",
        section,
        without(answer("locked"), "expiry"),
        check,
    );
    refuse::<Swap>(
        f,
        "swap/refuse-missing-state",
        section,
        without(answer("locked"), "state"),
        check,
    );
    refuse::<Swap>(
        f,
        "swap/refuse-lock-of-31-bytes",
        section,
        with(answer("locked"), "lock", json!(h([0x21u8; 31]))),
        check,
    );
}

fn parts(f: &mut File) {
    let section = "Swaps paid by several locks";
    f.vector(
        "parts/most-locks",
        section,
        json!({}),
        json!({ "max_parts": MAX_PARTS }),
    );
    let part = |tweak: Option<&str>, lock: &str| {
        let mut body = json!({ "from": addr_hex([0x40; 32]), "lock": lock });
        if let Some(tweak) = tweak {
            body["tweak"] = json!(tweak);
        }
        body
    };
    let check = |p: &Part| p.lock().is_ok() && p.tweak().is_ok();
    form::<Part>(
        f,
        "part/with-tweak",
        section,
        part(Some(&h(TWEAK_E)), &id_hex(0x12)),
        check,
    );
    form::<Part>(
        f,
        "part/without-tweak",
        section,
        part(None, &id_hex(0x12)),
        check,
    );
    refuse::<Part>(
        f,
        "part/refuse-zero-tweak",
        section,
        part(Some(&h([0u8; 32])), &id_hex(0x12)),
        check,
    );
    refuse::<Part>(
        f,
        "part/refuse-lock-of-31-bytes",
        section,
        part(None, &h([0x12u8; 31])),
        check,
    );
    refuse::<Part>(
        f,
        "part/refuse-missing-from",
        section,
        without(part(None, &id_hex(0x12)), "from"),
        check,
    );
}

fn releases(f: &mut File) {
    let section = "Giving up a lock";
    let body = json!({ "from": addr_hex(seed_a()), "lock": id_hex(0x11) });
    assert_eq!(
        serde_json::from_value::<ReleaseRequest>(body.clone()).unwrap(),
        ReleaseRequest::new(&address(seed_a()), &pid(0x11))
    );
    let check = |r: &ReleaseRequest| r.lock().is_ok();
    form::<ReleaseRequest>(f, "release/request", section, body.clone(), check);
    refuse::<ReleaseRequest>(
        f,
        "release/refuse-lock-of-31-bytes",
        section,
        with(body.clone(), "lock", json!(h([0x11u8; 31]))),
        check,
    );
    refuse::<ReleaseRequest>(
        f,
        "release/refuse-missing-from",
        section,
        without(body, "from"),
        check,
    );
    form::<Released>(
        f,
        "release/answer",
        section,
        json!({ "release": "00ff" }),
        any,
    );
    refuse::<Released>(f, "release/refuse-missing-release", section, json!({}), any);
    assert!(Released {
        release: licash_api::Hex(vec![0])
    }
    .decode()
    .is_err());
    f.vector(
        "release/refuse-bytes-that-are-no-release",
        section,
        json!({ "release": "00" }),
        valid(false),
    );
}

fn invoices(f: &mut File) {
    let section = "The request to pay an invoice";
    let text = invoice(100_000_000, 18);
    let body = json!({ "from": addr_hex(seed_a()), "lock": id_hex(0x11), "request": text });
    let built = LightningRequest::new(&address(seed_a()), &pid(0x11), &text);
    assert_eq!(
        serde_json::from_value::<LightningRequest>(body.clone()).unwrap(),
        built
    );
    let check = |r: &LightningRequest| r.lock().is_ok() && r.all_parts().is_ok();
    form::<LightningRequest>(f, "pay/request", section, body.clone(), check);
    let mut with_part = body.clone();
    with_part["parts"] = json!([{ "from": addr_hex([0x40; 32]), "lock": id_hex(0x12) }]);
    form::<LightningRequest>(f, "pay/request-with-a-part", section, with_part, check);
    refuse::<LightningRequest>(
        f,
        "pay/refuse-lock-of-31-bytes",
        section,
        with(body.clone(), "lock", json!(h([0x11u8; 31]))),
        check,
    );
    refuse::<LightningRequest>(
        f,
        "pay/refuse-missing-request",
        section,
        without(body.clone(), "request"),
        check,
    );
    let mut eight = body.clone();
    eight["parts"] = Value::Array(vec![
        json!({ "from": addr_hex([0x40; 32]), "lock": id_hex(0x12) });
        MAX_PARTS
    ]);
    refuse::<LightningRequest>(f, "pay/refuse-eight-parts", section, eight, check);

    let section = "The answer";
    let answer =
        |state: &str| json!({ "id": id_hex(0x11), "state": state, "amount_msat": 100_000_000u64 });
    let check = |s: &LightningSwap| s.preimage().is_ok();
    form::<LightningSwap>(f, "pay/answer-accepted", section, answer("accepted"), check);
    form::<LightningSwap>(
        f,
        "pay/answer-paid-with-preimage",
        section,
        with(answer("paid"), "preimage", json!(h(PREIMAGE))),
        check,
    );
    form::<LightningSwap>(
        f,
        "pay/answer-failed-with-reason",
        section,
        with(answer("failed"), "reason", json!("not paid: no route")),
        check,
    );
    refuse::<LightningSwap>(
        f,
        "pay/refuse-preimage-of-31-bytes",
        section,
        with(answer("paid"), "preimage", json!(h([0x99u8; 31]))),
        check,
    );
    refuse::<LightningSwap>(
        f,
        "pay/refuse-missing-amount",
        section,
        without(answer("done"), "amount_msat"),
        check,
    );

    let section = "Quoting an invoice";
    let quote = json!({ "from": addr_hex(seed_a()), "request": text });
    assert_eq!(
        serde_json::from_value::<LightningQuote>(quote.clone()).unwrap(),
        LightningQuote {
            from: address(seed_a()),
            request: text.clone()
        }
    );
    form::<LightningQuote>(f, "quote/request", section, quote.clone(), any);
    refuse::<LightningQuote>(
        f,
        "quote/refuse-missing-from",
        section,
        without(quote, "from"),
        any,
    );
    let quoted = json!({ "amount_msat": 100_500_000u64, "fee_msat": 500_000u64, "notes": false });
    assert_eq!(
        serde_json::from_value::<LightningQuoted>(quoted.clone()).unwrap(),
        LightningQuoted {
            amount: Msat::from_msat(100_500_000),
            fee: Msat::from_msat(500_000),
            notes: false
        }
    );
    form::<LightningQuoted>(f, "quote/answer", section, quoted.clone(), any);
    refuse::<LightningQuoted>(
        f,
        "quote/refuse-missing-notes",
        section,
        without(quoted, "notes"),
        any,
    );

    let section = "The client's lock for an invoice";
    let lightning: Lightning = serde_json::from_value(lightning_body()).unwrap();
    let section_checks = "What the provider checks of an invoice";
    for (name, amount) in [
        ("usual", 100_000_000u64),
        ("zero", 0),
        ("rounds-up", 1_000_001),
    ] {
        let msat = Msat::from_msat(amount);
        f.vector(
            &format!("pay/lock-pays-{name}"),
            section,
            json!({ "fee": lightning_body()["fee"], "amount_msat": dec(amount) }),
            json!({ "pays_msat": dec(lightning.pays(msat).msat()) }),
        );
        f.vector(
            &format!("pay/routing-budget-{name}"),
            section_checks,
            json!({ "fee": lightning_body()["fee"], "amount_msat": dec(amount) }),
            json!({
                "fee_msat": dec(lightning.fee.due(msat).msat()),
                "budget_sat": dec(lightning.fee.due(msat).sat_floor()),
            }),
        );
    }
    let notes: &Notes = &lightning.notes[0];
    for (name, amount) in [("usual", 100_000_000u64), ("rounds-up", 1_000_001)] {
        let msat = Msat::from_msat(amount);
        f.vector(
            &format!("pay/notes-lock-pays-{name}"),
            section,
            json!({ "fee": lightning_body()["notes"][0]["fee"], "amount_msat": dec(amount) }),
            json!({ "pays_msat": dec(notes.pays(msat).msat()) }),
        );
    }

    f.vector(
        "pay/final-delta-margin",
        section_checks,
        json!({}),
        json!({ "cltv_margin": CLTV_MARGIN }),
    );
    let default_invoice = invoice(100_000_000, 18);
    let long_invoice = invoice(100_000_000, 40);
    for (name, text, expiry, tip, slack) in [
        ("delta-of-18", &default_invoice, 1000u32, 800u32, 40u32),
        ("delta-of-40", &long_invoice, 1000, 800, 40),
        ("exactly-delta-and-margin", &default_invoice, 900, 800, 79),
        ("one-block-short", &default_invoice, 900, 800, 80),
        ("long-delta-exactly", &long_invoice, 943, 800, 100),
        ("long-delta-one-short", &long_invoice, 943, 800, 101),
        ("expiry-below-tip", &default_invoice, 700, 800, 0),
        ("slack-beyond-the-lock", &default_invoice, 850, 800, 51),
        ("no-slack", &default_invoice, 821, 800, 0),
        ("no-slack-one-short", &default_invoice, 820, 800, 0),
    ] {
        let parsed: Bolt11Invoice = text.parse().unwrap();
        let limit = cltv_limit(expiry, tip, slack, &parsed);
        f.vector(
            &format!("limit/{name}"),
            section_checks,
            json!({
                "invoice": text,
                "expiry": expiry,
                "tip": tip,
                "slack": slack,
            }),
            match limit {
                Some(limit) => json!({
                    "valid": true,
                    "final_delta": parsed.min_final_cltv_expiry_delta(),
                    "limit": limit,
                }),
                None => valid(false),
            },
        );
    }
    assert!("lnbc1notaninvoice".parse::<Bolt11Invoice>().is_err());
    f.vector(
        "invoice/refuse-not-bolt11",
        section_checks,
        json!({ "request": "lnbc1notaninvoice" }),
        valid(false),
    );
}

fn receipts(f: &mut File) {
    let section = "The request to receive";
    let request = || {
        json!({
            "hub": addr_hex(seed_a()),
            "address": addr_hex([1; 32]),
            "amount_msat": 100_000_000u64,
            "hash": id_hex(0x77),
        })
    };
    let built = ReceiveRequest {
        hub: address(seed_a()),
        address: address([1; 32]),
        amount: Msat::from_msat(100_000_000),
        hash: licash_api::Hex(vec![0x77; 32]),
        memo: None,
        asks: None,
        description_hash: None,
    };
    assert_eq!(
        serde_json::from_value::<ReceiveRequest>(request()).unwrap(),
        built
    );
    let check = |r: &ReceiveRequest| {
        r.hash().is_ok() && r.checked_description_hash().is_ok() && r.checked_memo().is_ok()
    };
    form::<ReceiveRequest>(f, "receive/request", section, request(), check);
    let mut exact = request();
    exact["asks_msat"] = json!(102_000_000u64);
    exact["description_hash"] = json!(id_hex(0x78));
    form::<ReceiveRequest>(
        f,
        "receive/request-asking-an-exact-total",
        section,
        exact,
        check,
    );
    form::<ReceiveRequest>(
        f,
        "receive/request-with-memo",
        section,
        with(request(), "memo", json!("coffee for Bob")),
        check,
    );
    form::<ReceiveRequest>(
        f,
        "receive/request-with-memo-of-100-characters",
        section,
        with(request(), "memo", json!("m".repeat(100))),
        check,
    );
    for (name, body) in [
        (
            "hash-of-31-bytes",
            with(request(), "hash", json!(h([0x77u8; 31]))),
        ),
        ("missing-hash", without(request(), "hash")),
        ("memo-and-description-hash", {
            let mut b = with(request(), "memo", json!("coffee"));
            b["description_hash"] = json!(id_hex(0x78));
            b
        }),
        (
            "description-hash-of-31-bytes",
            with(request(), "description_hash", json!(h([0x78u8; 31]))),
        ),
        (
            "memo-with-two-spaces",
            with(request(), "memo", json!("a  b")),
        ),
        (
            "memo-with-leading-space",
            with(request(), "memo", json!(" a")),
        ),
        ("empty-memo", with(request(), "memo", json!(""))),
        (
            "memo-of-101-characters",
            with(request(), "memo", json!("m".repeat(101))),
        ),
        (
            "memo-with-a-control-character",
            with(request(), "memo", json!("a\u{7}b")),
        ),
        ("memo-with-a-tab", with(request(), "memo", json!("a\tb"))),
        (
            "amount-as-text",
            with(request(), "amount_msat", json!("100000000")),
        ),
    ] {
        refuse::<ReceiveRequest>(f, &format!("receive/refuse-{name}"), section, body, check);
    }
    assert_eq!(memo("  a   b ").unwrap(), "a b");
    f.vector(
        "receive/memo-is-normalized-by-the-wallet",
        section,
        json!({ "text": "  a   b " }),
        json!({ "memo": memo("  a   b ").unwrap() }),
    );

    let terms: Receives = serde_json::from_value(receive_body()).unwrap();
    for (name, amount, asks) in [
        ("none", 100_000_000u64, None),
        (
            "exactly-the-least",
            100_000_000,
            Some(100_000_000 + 1000 + 200_000),
        ),
        ("more", 100_000_000, Some(150_000_000)),
        (
            "one-msat-less",
            100_000_000,
            Some(100_000_000 + 1000 + 200_000 - 1),
        ),
        ("below-the-amount", 100_000_000, Some(99_999_999)),
    ] {
        let mut req = built.clone();
        req.amount = Msat::from_msat(amount);
        req.asks = asks.map(Msat::from_msat);
        let result = req.asks_under(&terms);
        let least = terms.asks(Msat::from_msat(amount));
        f.vector(
            &format!("asks/{name}"),
            section,
            json!({
                "fee": receive_body()["fee"],
                "amount_msat": dec(amount),
                "asks_msat": asks.map(dec),
            }),
            match result {
                Ok(asks) => json!({
                    "valid": true,
                    "least_msat": dec(least.msat()),
                    "invoice_asks_msat": dec(asks.msat()),
                }),
                Err(_) => valid(false),
            },
        );
    }
    for (name, base, ppm, total) in [
        ("usual", 1000u64, 2000u64, 102_000_000u64),
        ("exact-fit", 0, 1_000_000, 1_000_000),
        ("below-the-base", 1000, 2000, 999),
        ("base-only", 1000, 0, 5_000),
    ] {
        let fee = fee_of(base, ppm);
        let most = fee.most_within(Msat::from_msat(total));
        if let Some(most) = most {
            assert!(most.checked_add(fee.due(most)).unwrap().msat() <= total);
            let more = Msat::from_msat(most.msat() + 1);
            assert!(more
                .checked_add(fee.due(more))
                .is_none_or(|sum| sum.msat() > total));
        }
        f.vector(
            &format!("total/{name}"),
            section,
            json!({ "base_msat": dec(base), "ppm": dec(ppm), "total_msat": dec(total) }),
            match most {
                Some(most) => json!({
                    "valid": true,
                    "amount_msat": dec(most.msat()),
                    "fee_msat": dec(fee.due(most).msat()),
                }),
                None => valid(false),
            },
        );
    }

    let text = invoice(102_000_000, 75);
    form::<Receiving>(
        f,
        "receive/answer",
        section,
        json!({ "request": text }),
        any,
    );
    refuse::<Receiving>(
        f,
        "receive/refuse-answer-without-request",
        section,
        json!({}),
        any,
    );

    f.vector(
        "receive/invoice-expiry",
        "What the provider checks of a receipt",
        json!({}),
        json!({ "receive_expiry": RECEIVE_EXPIRY, "receive_blocks": RECEIVE_BLOCKS }),
    );

    let section = "How the wallet claims";
    let status = |state: &str| json!({ "state": state });
    let check = |s: &ReceiveStatus| s.lock().is_ok();
    for state in ["open", "canceled"] {
        form::<ReceiveStatus>(f, &format!("status/{state}"), section, status(state), check);
    }
    for state in ["locked", "settled"] {
        form::<ReceiveStatus>(
            f,
            &format!("status/{state}"),
            section,
            with(status(state), "lock", json!(id_hex(0x21))),
            check,
        );
    }
    form::<ReceiveStatus>(
        f,
        "status/state-of-a-later-version",
        section,
        with(status("expiring"), "lock", json!(id_hex(0x21))),
        |s: &ReceiveStatus| s.state == licash_api::ReceiveState::Unknown,
    );
    refuse::<ReceiveStatus>(
        f,
        "status/refuse-lock-of-31-bytes",
        section,
        with(status("locked"), "lock", json!(h([0x21u8; 31]))),
        check,
    );
    refuse::<ReceiveStatus>(f, "status/refuse-missing-state", section, json!({}), check);
    f.vector(
        "status/forgotten-after",
        section,
        json!({}),
        json!({ "seconds": FORGOTTEN_AFTER }),
    );
}

fn donations(f: &mut File) {
    f.vector(
        "donate/metadata",
        "The pay request",
        json!({}),
        json!({ "metadata": METADATA }),
    );
    f.vector(
        "donate/invoice-terms",
        "The callback",
        json!({}),
        json!({ "invoice_expiry": INVOICE_EXPIRY, "invoice_cltv": INVOICE_CLTV }),
    );
    f.vector(
        "donate/settlement-terms",
        "After the invoice is paid",
        json!({}),
        json!({ "settle_margin": SETTLE_MARGIN, "start_room": START_ROOM }),
    );

    let section = "Lightning Addresses";
    for (name, address) in [
        ("usual", "0123456789abcdef@pay.example.com"),
        ("with-a-port", "0123456789abcdef@pay.example.com:8080"),
        ("with-a-quote", "a\"b@pay.example.com"),
    ] {
        f.vector(
            &format!("names/metadata-{name}"),
            section,
            json!({ "address": address }),
            json!({ "metadata": named_metadata(address) }),
        );
    }
    for (name, url, network) in [
        ("https", "https://pay.example.com", REGTEST),
        (
            "trailing-slash",
            "https://pay.example.com/",
            ChainProfile::Core30Mainnet,
        ),
        (
            "upper-case",
            "HTTPS://Pay.Example.COM",
            ChainProfile::Core30Mainnet,
        ),
        (
            "port",
            "https://pay.example.com:8443",
            ChainProfile::Core30Mainnet,
        ),
        (
            "plain-http-onion",
            "http://abcdefghij.onion",
            ChainProfile::Core30Mainnet,
        ),
        ("plain-http-on-regtest", "http://localhost:8080", REGTEST),
        (
            "refuse-plain-http",
            "http://pay.example.com",
            ChainProfile::Core30Mainnet,
        ),
        (
            "refuse-path",
            "https://pay.example.com/swaps",
            ChainProfile::Core30Mainnet,
        ),
        (
            "refuse-credentials",
            "https://user@pay.example.com",
            ChainProfile::Core30Mainnet,
        ),
        (
            "refuse-query",
            "https://pay.example.com?x=1",
            ChainProfile::Core30Mainnet,
        ),
        (
            "refuse-fragment",
            "https://pay.example.com#x",
            ChainProfile::Core30Mainnet,
        ),
        (
            "refuse-other-scheme",
            "ftp://pay.example.com",
            ChainProfile::Core30Mainnet,
        ),
        ("refuse-no-host", "https://", ChainProfile::Core30Mainnet),
        (
            "refuse-not-a-url",
            "pay.example.com",
            ChainProfile::Core30Mainnet,
        ),
    ] {
        f.vector(
            &format!("names/domain-{name}"),
            section,
            json!({ "url": url, "network": network.name() }),
            match names_domain(url, network) {
                Some(domain) => json!({ "valid": true, "domain": domain }),
                None => valid(false),
            },
        );
    }

    let section = "Registering a name";
    let code = "licash1qqqp2dls5urdea82m9rele66zaa4yd7yy33jhqqq25memdd4yqfd4hgcrqrph7dscsgtw6e735jx0uewe60y5l8qqe0dcdgn5evjfx3m0p29q99ehzht3sj5ddugltn5vjhwg43vegz429u03kh0heve0xqs6aad5qggy5xdzw9l5xyggxtxwl4jcqtajywz8mkz";
    form::<NameRequest>(f, "names/request", section, json!({ "code": code }), |_| {
        true
    });
    refuse::<NameRequest>(
        f,
        "names/refuse-request-without-code",
        section,
        json!({}),
        |_| true,
    );
    refuse::<NameRequest>(
        f,
        "names/refuse-code-as-number",
        section,
        json!({ "code": 1 }),
        |_| true,
    );
    form::<Named>(
        f,
        "names/answer",
        section,
        json!({ "name": "0123456789abcdef" }),
        any,
    );
    refuse::<Named>(
        f,
        "names/refuse-answer-without-name",
        section,
        json!({}),
        any,
    );
    f.vector(
        "names/limits",
        section,
        json!({}),
        json!({ "max_names": MAX_NAMES, "per_source": PER_SOURCE }),
    );
}

fn client_checks(f: &mut File) {
    let section = "The provider's lock";
    let locks = |min_depth: u32, reaction: u32, window: u32| Locks {
        checkpoint: licash_api::Hex(vec![0; 32]),
        height: 800_000,
        window,
        reaction,
        min_depth,
        max_headers: 2016,
        tx_min_depth: None,
    };
    let default = Config::default();
    for (name, min_depth, reaction, window, span, confirm, margin) in [
        ("reference", 3u32, 6u32, 144u32, 144u32, 33u32, 12u32),
        ("min-depth-zero-counts-one", 0, 6, 144, 144, 33, 12),
        ("other-settings", 1, 2, 100, 120, 20, 30),
        ("sum-overflows", u32::MAX, 1, 1, 1, 33, 12),
    ] {
        let config = Config {
            confirm,
            margin,
            ..default
        };
        let l = locks(min_depth, reaction, window);
        let input = json!({
            "min_depth": min_depth,
            "reaction": reaction,
            "window": window,
            "span": span,
            "confirm": confirm,
            "margin": margin,
        });
        let result = |lead: Option<u32>| match lead {
            Some(lead) => json!({ "valid": true, "lead": lead }),
            None => valid(false),
        };
        f.vector(
            &format!("lead/forced-{name}"),
            section,
            input.clone(),
            result(config.lead(&l, span)),
        );
        f.vector(
            &format!("lead/trusted-{name}"),
            section,
            input,
            result(config.own_lead(&l)),
        );
    }
    let section = "What a client checks of a provider";
    for (name, min_depth, reaction, window) in [
        ("usual", 3u32, 6u32, 144u32),
        ("min-depth-zero-counts-one", 0, 6, 144),
        ("capped-at-a-week", 1, 100, 2000),
        ("overflow-saturates", u32::MAX, u32::MAX, u32::MAX),
    ] {
        let l = locks(min_depth, reaction, window);
        let limits = SwapLimits::usual(Msat::from_msat(10_000_000));
        f.vector(
            &format!("margin/client-accepts-{name}"),
            section,
            json!({ "min_depth": min_depth, "reaction": reaction, "window": window }),
            json!({ "forced": l.forced(), "margin": limits.margin_at(&l) }),
        );
    }
}
