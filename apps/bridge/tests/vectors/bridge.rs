//! `19-bridge.json`: chapter 19, `docs/spec/19-bridge.md`.

use crate::harness::File;
use hex::encode as h;
use licash::{
    crypto::{generator_mul, tagged_hash, x_only_pub, Point, ScalarBytes},
    spend::ChainProfile,
};
use licash_api::{
    bridge::{
        self, audience, deposit_note, is_deposit_note, Account, Connect, Connected, Connection,
        Deposit, Deposited, DustDonated, DustDonation, Empty, Exported, Info, Invoice, PaidOut,
        Payment, Payout, Period, Register, Revoke, Signed, TopUp, Username, Withdraw, ZapKey,
    },
    Fee, Hex,
};
use licash_bridge::{
    DEPOSIT_BODY, MAX_ACCOUNTS, MAX_CONNECTIONS, MAX_DEPOSITING, MAX_PENDING, MAX_SERVING,
};
use licash_wallet::{Msat, Response, Transport, Wallet};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const NOSTR: [u8; 32] = [0x42; 32];
const NOSTR_2: [u8; 32] = [0x43; 32];
const URL: &str = "https://bridge.example.com";
const NOW: i64 = 1_700_000_000;

fn hub_seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

struct Offline;

impl Transport for Offline {
    async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
        Err("offline".to_string())
    }
}

struct Wallets(tempfile::TempDir, usize);

impl Wallets {
    fn make(&mut self, seed: [u8; 32]) -> Wallet<Offline> {
        self.1 += 1;
        let path = self.0.path().join(format!("w{}.sqlite", self.1));
        Wallet::create(&path, &seed, ChainProfile::Core30DefaultRegtest, Offline).unwrap()
    }
}

fn info(nostr: &str) -> Info {
    serde_json::from_value(json!({
        "network": "regtest",
        "hub": "https://hub.example.com",
        "nostr": nostr,
        "relays": [],
        "open": true,
        "receive_fee": { "base_msat": 1000, "ppm": 0 },
    }))
    .unwrap()
}

fn account_secret(seed: &[u8; 32], nostr: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let bridges = tagged_hash("licash/bridges/seed", &[seed]);
    (
        bridges,
        tagged_hash("licash/bridge/account", &[&bridges, nostr]),
    )
}

fn account_key(wallets: &mut Wallets, seed: [u8; 32], nostr: &[u8; 32]) -> [u8; 32] {
    let (_, secret) = account_secret(&seed, nostr);
    let key = x_only_pub(&ScalarBytes(secret).to_scalar().unwrap());
    let wallet = wallets.make(seed);
    assert_eq!(wallet.bridge_key(&info(&h(nostr))).unwrap(), h(key));
    key
}

fn account_key_vectors(f: &mut File, wallets: &mut Wallets) {
    let section = "The account key";
    let cases = [
        ("alice-bridge-1", ALICE, NOSTR),
        ("alice-bridge-2", ALICE, NOSTR_2),
        ("bob-bridge-1", BOB, NOSTR),
        ("hub-seed-bridge-1", hub_seed(), NOSTR),
    ];
    for (name, seed, nostr) in cases {
        let key = account_key(wallets, seed, &nostr);
        let (bridges, secret) = account_secret(&seed, &nostr);
        let point =
            Point::from_projective(&generator_mul(&ScalarBytes(secret).to_scalar().unwrap()));
        assert_eq!(point.x_only(), key);
        f.vector(
            &format!("account-key/{name}"),
            section,
            json!({ "seed": h(seed), "nostr": h(nostr) }),
            json!({
                "bridges": h(bridges),
                "secret": h(secret),
                "odd_y": point.0[0] == 3,
                "key": h(key),
            }),
        );
    }
    let wallet = wallets.make(ALICE);
    let lower = wallet.bridge_key(&info(&h(NOSTR))).unwrap();
    let upper = h(NOSTR).to_uppercase();
    assert_eq!(wallet.bridge_key(&info(&upper)).unwrap(), lower);
    f.vector(
        "account-key/nostr-uppercase",
        section,
        json!({ "seed": h(ALICE), "nostr": upper }),
        json!({ "valid": true, "key": lower }),
    );
    let bad = [
        ("nostr-too-short", h(&NOSTR[..31])),
        ("nostr-too-long", h([&NOSTR[..], &[0x42][..]].concat())),
        ("nostr-not-hex", "zz".repeat(32)),
        ("nostr-empty", String::new()),
    ];
    for (name, nostr) in bad {
        assert!(wallet.bridge_key(&info(&nostr)).is_err(), "{name}");
        f.vector(
            &format!("account-key/{name}"),
            section,
            json!({ "seed": h(ALICE), "nostr": nostr }),
            json!({ "valid": false }),
        );
    }
}

fn audience_vectors(f: &mut File) {
    let cases: [(&str, &str); 25] = [
        ("plain", "https://bridge.example.com"),
        ("trailing-slash", "https://bridge.example.com/"),
        ("many-trailing-slashes", "https://bridge.example.com///"),
        ("surrounding-whitespace", "  https://bridge.example.com/\n"),
        ("uppercase-scheme-and-host", "HTTPS://Bridge.Example.COM"),
        ("port", "http://LOCALHOST:8080"),
        ("path-prefix", "https://bridge.example.com/api"),
        (
            "path-prefix-trailing",
            "https://Bridge.example.com/Api/V1//",
        ),
        ("path-case-kept", "https://bridge.example.com/MixedCase"),
        ("path-holds-scheme", "https://bridge.example.com/a://B"),
        ("non-ascii-host", "https://B\u{dc}CHER.example"),
        ("onion", "http://ABCDEFGHIJKLMNOP.onion"),
        ("ftp", "ftp://bridge.example.com"),
        ("no-scheme", "bridge.example.com"),
        ("scheme-only", "https://"),
        ("empty-authority", "https:///api"),
        ("userinfo", "https://user@bridge.example.com"),
        ("userinfo-in-path", "https://bridge.example.com/a@b"),
        ("query", "https://bridge.example.com?x=1"),
        ("query-in-path", "https://bridge.example.com/api?x=1"),
        ("fragment", "https://bridge.example.com/#top"),
        ("backslash", "https://bridge.example.com\\api"),
        ("inner-whitespace", "https://bridge .example.com"),
        ("control-character", "https://bridge.example.com/\u{7f}"),
        ("empty", ""),
    ];
    for (name, url) in cases {
        let output = match audience(url) {
            Some(a) => json!({ "audience": a }),
            None => json!({ "valid": false }),
        };
        f.vector(
            &format!("audience/{name}"),
            "Audience",
            json!({ "url": url }),
            output,
        );
    }
}

fn digest_vectors(f: &mut File) {
    let big = "x".repeat(300);
    let cases: [(&str, &str, &str, i64, &str); 9] = [
        ("register", URL, "/v1/bridge/register", NOW, "{}"),
        (
            "pairing",
            URL,
            "/v1/bridge/register",
            NOW,
            "{\"pairing\":\"abc-123\"}",
        ),
        ("account", URL, "/v1/bridge/account", NOW, "{}"),
        (
            "path-prefix",
            "https://b.example.com/api",
            "/v1/bridge/account",
            NOW,
            "{}",
        ),
        ("at-zero", URL, "/v1/bridge/account", 0, "{}"),
        ("at-negative", URL, "/v1/bridge/account", -1, "{}"),
        ("at-max", URL, "/v1/bridge/account", i64::MAX, "{}"),
        ("empty-request", URL, "/v1/bridge/account", NOW, ""),
        ("long-request", URL, "/v1/bridge/revoke", NOW, &big),
    ];
    for (name, audience, path, at, request) in cases {
        let digest = Signed::digest(audience, path, at, request);
        let hashed = [
            b"licash/bridge/request/v2".as_slice(),
            audience.as_bytes(),
            &[0],
            path.as_bytes(),
            &[0],
            &at.to_be_bytes(),
            request.as_bytes(),
        ]
        .concat();
        assert_eq!(
            hashed.len(),
            34 + audience.len() + path.len() + request.len()
        );
        assert_eq!(tagged_hash("", &[&hashed]), digest);
        f.vector(
            &format!("digest/{name}"),
            "The digest",
            json!({ "audience": audience, "path": path, "at": at.to_string(), "request": request }),
            json!({ "digest": h(digest) }),
        );
    }
    let a = Signed::digest("https://a.example.com", "/b", NOW, "c");
    let b = Signed::digest("https://a.example.com/b", "", NOW, "c");
    assert_ne!(a, b);
    f.vector(
        "digest/separator-binds-audience-and-path",
        "The digest",
        json!({ "audience": "https://a.example.com/b", "path": "", "at": NOW.to_string(), "request": "c" }),
        json!({ "digest": h(b) }),
    );
}

fn signed(
    f: &File,
    name: &str,
    secret: &[u8; 32],
    (audience, path, at, request): (&str, &str, i64, &str),
) -> Signed {
    let fresh = || Signed::sign(secret, audience, path, at, request.to_string()).unwrap();
    if let Some(signature) = f.kept(name, "signature") {
        let mut kept = fresh();
        kept.signature = Hex(signature);
        if kept.verify(&[kept.audience.clone()], path, at).is_ok() {
            return kept;
        }
    }
    fresh()
}

struct Verify<'a> {
    name: &'a str,
    signed: &'a Signed,
    audiences: &'a [&'a str],
    path: &'a str,
    now: i64,
}

fn case<'a>(
    name: &'a str,
    signed: &'a Signed,
    audiences: &'a [&'a str],
    path: &'a str,
    now: i64,
) -> Verify<'a> {
    Verify {
        name,
        signed,
        audiences,
        path,
        now,
    }
}

/// A request signed for `audience` as written, which a writer of
/// [`Signed::sign`] would have normalized.
fn signed_raw(f: &File, name: &str, secret: &[u8; 32], audience: &str, path: &str) -> Signed {
    let scalar = ScalarBytes(*secret).to_scalar().unwrap();
    let digest = Signed::digest(audience, path, NOW, "{}");
    let make = |signature: Vec<u8>| Signed {
        key: Hex(x_only_pub(&scalar).to_vec()),
        audience: audience.to_string(),
        at: NOW,
        request: "{}".to_string(),
        signature: Hex(signature),
    };
    let listed = [audience.to_string()];
    if let Some(kept) = f.kept(name, "signature") {
        let kept = make(kept);
        if kept.verify(&listed, path, NOW).is_ok() {
            return kept;
        }
    }
    make(
        licash::crypto::schnorr_sign(&scalar, &digest)
            .unwrap()
            .0
            .to_vec(),
    )
}

fn verify(f: &mut File, case: Verify, valid: bool) {
    let audiences: Vec<String> = case.audiences.iter().map(|a| a.to_string()).collect();
    let result = case.signed.verify(&audiences, case.path, case.now);
    assert_eq!(result.is_ok(), valid, "{}: {result:?}", case.name);
    let output = match result {
        Ok(key) => json!({ "valid": true, "key": h(key) }),
        Err(_) => json!({ "valid": false }),
    };
    f.vector(
        &format!("verify/{}", case.name),
        "Checks, in order",
        json!({
            "key": h(&case.signed.key.0),
            "audience": case.signed.audience,
            "at": case.signed.at.to_string(),
            "request": case.signed.request,
            "signature": h(&case.signed.signature.0),
            "audiences": case.audiences,
            "path": case.path,
            "now": case.now.to_string(),
        }),
        output,
    );
}

fn signed_vectors(f: &mut File, wallets: &mut Wallets) {
    let alice = account_key(wallets, ALICE, &NOSTR);
    let (_, secret) = account_secret(&ALICE, &NOSTR);
    let path = bridge::REGISTER;
    let request = "{\"pairing\":\"abc-123\"}";
    let base = signed(f, "signed/register", &secret, (URL, path, NOW, request));
    assert_eq!(base.key.0, alice);
    let digest = Signed::digest(URL, path, NOW, request);
    f.vector(
        "signed/register",
        "Signed requests",
        json!({
            "wallet_seed": h(ALICE),
            "nostr": h(NOSTR),
            "audience": URL,
            "path": path,
            "at": NOW.to_string(),
            "request": request,
            "signature": h(&base.signature.0),
        }),
        json!({
            "valid": true,
            "key": h(alice),
            "digest": h(digest),
            "envelope": serde_json::to_value(&base).unwrap(),
        }),
    );
    let negative = signed(
        f,
        "signed/negative-time",
        &secret,
        (URL, bridge::ACCOUNT, -1, "{}"),
    );
    f.vector(
        "signed/negative-time",
        "Signed requests",
        json!({
            "wallet_seed": h(ALICE),
            "nostr": h(NOSTR),
            "audience": URL,
            "path": bridge::ACCOUNT,
            "at": "-1",
            "request": "{}",
            "signature": h(&negative.signature.0),
        }),
        json!({
            "valid": true,
            "key": h(alice),
            "digest": h(Signed::digest(URL, bridge::ACCOUNT, -1, "{}")),
            "envelope": serde_json::to_value(&negative).unwrap(),
        }),
    );
    let upper = signed(
        f,
        "signed/messy-audience",
        &secret,
        ("  HTTPS://Bridge.Example.com/api/ ", path, NOW, "{}"),
    );
    assert_eq!(upper.audience, "https://bridge.example.com/api");
    f.vector(
        "signed/messy-audience",
        "Audience",
        json!({
            "wallet_seed": h(ALICE),
            "nostr": h(NOSTR),
            "audience": "  HTTPS://Bridge.Example.com/api/ ",
            "path": path,
            "at": NOW.to_string(),
            "request": "{}",
            "signature": h(&upper.signature.0),
        }),
        json!({
            "valid": true,
            "key": h(alice),
            "digest": h(Signed::digest("https://bridge.example.com/api", path, NOW, "{}")),
            "envelope": serde_json::to_value(&upper).unwrap(),
        }),
    );
    assert!(Signed::sign(&secret, "ftp://bridge.example.com", path, NOW, "{}".into()).is_err());
    assert!(Signed::sign(&[0; 32], URL, path, NOW, "{}".into()).is_err());
    f.vector(
        "signed/no-audience",
        "Audience",
        json!({
            "wallet_seed": h(ALICE),
            "nostr": h(NOSTR),
            "audience": "ftp://bridge.example.com",
            "path": path,
            "at": NOW.to_string(),
            "request": "{}",
        }),
        json!({ "valid": false }),
    );

    let audiences = [URL, "https://other.example.com"];
    let list = &audiences[..];
    verify(f, case("accepted", &base, list, path, NOW), true);
    verify(
        f,
        case("clock-ahead-300", &base, list, path, NOW - 300),
        true,
    );
    verify(
        f,
        case("clock-behind-300", &base, list, path, NOW + 300),
        true,
    );
    verify(
        f,
        case("clock-ahead-301", &base, list, path, NOW - 301),
        false,
    );
    verify(
        f,
        case("clock-behind-301", &base, list, path, NOW + 301),
        false,
    );
    verify(
        f,
        case("another-audience", &base, &audiences[1..], path, NOW),
        false,
    );
    verify(f, case("no-audience-listed", &base, &[], path, NOW), false);
    verify(
        f,
        case("another-path", &base, list, bridge::ACCOUNT, NOW),
        false,
    );
    verify(
        f,
        case(
            "path-with-prefix",
            &base,
            list,
            "/api/v1/bridge/register",
            NOW,
        ),
        false,
    );

    let mut edited = base.clone();
    edited.request = "{\"pairing\":\"abc-124\"}".into();
    verify(f, case("request-changed", &edited, list, path, NOW), false);
    let mut edited = base.clone();
    edited.at = NOW + 1;
    verify(f, case("at-changed", &edited, list, path, NOW), false);
    let mut edited = base.clone();
    edited.signature.0[63] ^= 1;
    verify(
        f,
        case("signature-changed", &edited, list, path, NOW),
        false,
    );
    let mut edited = base.clone();
    edited.key = Hex(account_key(wallets, BOB, &NOSTR).to_vec());
    verify(f, case("another-key", &edited, list, path, NOW), false);
    let mut edited = base.clone();
    edited.key.0.pop();
    verify(f, case("key-31-bytes", &edited, list, path, NOW), false);
    let mut edited = base.clone();
    edited.signature.0.pop();
    verify(
        f,
        case("signature-63-bytes", &edited, list, path, NOW),
        false,
    );
    let mut edited = base.clone();
    edited.signature.0.push(0);
    verify(
        f,
        case("signature-65-bytes", &edited, list, path, NOW),
        false,
    );
    let raw = signed_raw(
        f,
        "verify/audience-not-normalized",
        &secret,
        "https://BRIDGE.example.com",
        path,
    );
    assert!(raw
        .verify(&["https://BRIDGE.example.com".to_string()], path, NOW)
        .is_ok());
    verify(
        f,
        case("audience-not-normalized", &raw, list, path, NOW),
        false,
    );
    let mut edited = base.clone();
    edited.at = i64::MIN;
    verify(f, case("at-minimum", &edited, list, path, NOW), false);

    let wire = serde_json::to_value(&base).unwrap();
    let mut upper = wire.clone();
    for field in ["key", "signature"] {
        upper[field] = json!(wire[field].as_str().unwrap().to_uppercase());
    }
    let read: Signed = serde_json::from_value(upper.clone()).unwrap();
    assert_eq!(read, base);
    f.vector(
        "envelope/uppercase-hex",
        "Signed requests",
        json!({ "body": upper, "audiences": [URL], "path": path, "now": NOW.to_string() }),
        json!({ "valid": true, "key": h(read.verify(&[URL.to_string()], path, NOW).unwrap()) }),
    );
    let broken = |field: &str, value: Option<Value>| {
        let mut body = wire.clone();
        match value {
            Some(v) => body[field] = v,
            None => {
                body.as_object_mut().unwrap().remove(field);
            }
        }
        body
    };
    let refused = [
        ("key-not-hex", broken("key", Some(json!("zz".repeat(32))))),
        ("signature-not-hex", broken("signature", Some(json!("0g")))),
        ("at-missing", broken("at", None)),
        ("at-text", broken("at", Some(json!("1700000000")))),
        ("at-fractional", broken("at", Some(json!(1.5)))),
        ("request-object", broken("request", Some(json!({})))),
        ("audience-number", broken("audience", Some(json!(7)))),
        ("key-missing", broken("key", None)),
    ];
    for (name, body) in refused {
        assert!(
            serde_json::from_value::<Signed>(body.clone()).is_err(),
            "{name}"
        );
        let body = match name {
            "at-fractional" => json!(serde_json::to_string(&body).unwrap()),
            _ => body,
        };
        f.vector(
            &format!("envelope/{name}"),
            "Signed requests",
            json!({ "body": body }),
            json!({ "valid": false }),
        );
    }
    let mut extra = wire.clone();
    extra["extra"] = json!(true);
    let read: Signed = serde_json::from_value(extra.clone()).unwrap();
    assert_eq!(read, base);
    f.vector(
        "envelope/unknown-field",
        "Signed requests",
        json!({ "body": extra }),
        json!({ "valid": true, "json": serde_json::to_value(&read).unwrap() }),
    );
}

fn sealed(f: &File, wallets: &mut Wallets, name: &str, to: &[u8; 32]) -> Vec<u8> {
    if let Some(kept) = f.kept(name, "sealed") {
        let ours = kept.get(1..33) == Some(&NOSTR[..]) && kept.get(33..65) == Some(&to[..]);
        if ours && wallets.make(ALICE).import_notes(&kept).is_ok() {
            return kept;
        }
    }
    wallets.make(BOB).export_notes(&NOSTR, to).unwrap().sealed
}

fn import_refused(wallets: &mut Wallets, sealed: &[u8]) {
    assert!(wallets.make(ALICE).import_notes(sealed).is_err());
}

fn export_vectors(f: &mut File, wallets: &mut Wallets) {
    let section = "The sealed export";
    let to = account_key(wallets, ALICE, &NOSTR);
    let sealed_bytes = sealed(f, wallets, "export/empty", &to);
    let exported = wallets.make(BOB).export_notes(&NOSTR, &to).unwrap();
    assert_eq!((exported.notes, exported.locks), (0, 0));
    assert_eq!(exported.sealed.len(), sealed_bytes.len());
    let imported = wallets.make(ALICE).import_notes(&sealed_bytes).unwrap();
    assert_eq!(imported.source, h(NOSTR));
    assert_eq!(sealed_bytes[0], 3);
    assert_eq!(&sealed_bytes[33..65], &to[..]);
    f.vector(
        "export/empty",
        section,
        json!({ "wallet_seed": h(ALICE), "nostr": h(NOSTR), "sealed": h(&sealed_bytes) }),
        json!({
            "valid": true,
            "format": sealed_bytes[0],
            "source": h(&sealed_bytes[1..33]),
            "to": h(&sealed_bytes[33..65]),
            "ephemeral": h(&sealed_bytes[65..98]),
            "added": imported.added,
            "known": imported.known,
            "unknown": imported.unknown,
            "locks": imported.locks,
            "amount": dec(imported.amount.msat()),
            "locked": dec(imported.locked.msat()),
        }),
    );
    let again = wallets.make(ALICE);
    again.import_notes(&sealed_bytes).unwrap();
    let twice = again.import_notes(&sealed_bytes).unwrap();
    assert_eq!((twice.added, twice.known), (0, 0));

    let bob_to = account_key(wallets, BOB, &NOSTR);
    let mut cases: Vec<(String, Vec<u8>)> = Vec::new();
    let edit = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = sealed_bytes.clone();
        change(&mut bytes);
        bytes
    };
    cases.push((
        "to-another-key".to_string(),
        edit(&|b| b[33..65].copy_from_slice(&bob_to)),
    ));
    cases.push((
        "source-changed".to_string(),
        edit(&|b| b[1..33].copy_from_slice(&NOSTR_2)),
    ));
    cases.push((
        "ephemeral-identity".to_string(),
        edit(&|b| b[65..98].fill(0)),
    ));
    cases.push((
        "ephemeral-off-curve".to_string(),
        edit(&|b| {
            b[65] = 2;
            b[66..98].fill(0xff)
        }),
    ));
    cases.push((
        "ephemeral-another-point".to_string(),
        edit(&|b| {
            let one = ScalarBytes(std::array::from_fn(|i| u8::from(i == 31)));
            let point = Point::from_projective(&generator_mul(&one.to_scalar().unwrap()));
            b[65..98].copy_from_slice(&point.0)
        }),
    ));
    for format in [0u8, 1, 2, 4, 5, 255] {
        cases.push((format!("format-{format}"), edit(&|b| b[0] = format)));
    }
    cases.push((
        "body-changed".to_string(),
        edit(&|b| *b.last_mut().unwrap() ^= 1),
    ));
    cases.push((
        "body-cut".to_string(),
        edit(&|b| {
            b.pop();
        }),
    ));
    cases.push(("body-extended".to_string(), edit(&|b| b.push(0))));
    cases.push(("tag-only".to_string(), edit(&|b| b.truncate(98 + 16))));
    cases.push((
        "shorter-than-header-and-tag".to_string(),
        edit(&|b| b.truncate(98 + 15)),
    ));
    cases.push(("empty".to_string(), Vec::new()));
    for (name, bytes) in cases {
        import_refused(wallets, &bytes);
        f.vector(
            &format!("export/refused-{name}"),
            section,
            json!({ "wallet_seed": h(ALICE), "nostr": h(NOSTR), "sealed": h(&bytes) }),
            json!({ "valid": false }),
        );
    }
}

const U64: [&str; 15] = [
    "amount",
    "amount_msat",
    "balance",
    "base_msat",
    "credits",
    "dust",
    "fee",
    "locked_msat",
    "max_balance",
    "max_fee",
    "max_payment",
    "ppm",
    "reserved",
    "spent",
    "withdrawable",
];

/// The body as the reference reads it: the u64 fields the files write as
/// decimal strings, as JSON numbers.
fn wire(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                    let v = match v {
                        Value::String(s) if U64.contains(&k.as_str()) && digits(s) => {
                            json!(s.parse::<u64>().unwrap())
                        }
                        v => wire(v),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(wire).collect()),
        v => v.clone(),
    }
}

fn body<T: Serialize + DeserializeOwned>(
    f: &mut File,
    name: &str,
    section: &str,
    kind: &str,
    fields: Value,
) {
    let parsed: T = serde_json::from_value(wire(&fields)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let json = serde_json::to_value(&parsed).unwrap();
    let again: T = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&again).unwrap(), json, "{name}");
    f.vector(
        &format!("json/{name}"),
        section,
        json!({ "type": kind, "body": wire(&fields) }),
        json!({ "json": json }),
    );
}

fn refused<T: DeserializeOwned>(
    f: &mut File,
    name: &str,
    section: &str,
    kind: &str,
    fields: Value,
) {
    assert!(
        serde_json::from_value::<T>(wire(&fields)).is_err(),
        "{name}"
    );
    f.vector(
        &format!("json/{name}"),
        section,
        json!({ "type": kind, "body": wire(&fields) }),
        json!({ "valid": false }),
    );
}

/// As [`refused`], the body given as its exact text, for a number's syntax.
fn refused_text<T: DeserializeOwned>(
    f: &mut File,
    name: &str,
    section: &str,
    kind: &str,
    fields: Value,
) {
    let text = serde_json::to_string(&wire(&fields)).unwrap();
    assert!(serde_json::from_str::<T>(&text).is_err(), "{name}");
    f.vector(
        &format!("json/{name}"),
        section,
        json!({ "type": kind, "body": text }),
        json!({ "valid": false }),
    );
}

fn connection(key: &str, extra: Value) -> Value {
    let mut base = json!({
        "key": key,
        "name": "Stacker News",
        "permissions": ["pay", "receive"],
        "spent": "0",
        "revoked": false,
        "created_at": NOW,
    });
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

fn activity(extra: Value) -> Value {
    let mut base = json!({
        "direction": "outgoing",
        "state": "settled",
        "hash": h([0x11; 32]),
        "invoice": "lnbc10n1pexample",
        "amount": "21000",
        "fee": "3000",
        "created_at": NOW,
    });
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

fn payment_object() -> Value {
    json!({
        "hub": "https://hub.example.com",
        "keyset": h([0x21; 32]),
        "signed": "0a0b0c",
        "unlock": "0d0e0f",
        "note": "10",
    })
}

fn json_vectors(f: &mut File) {
    let key = h([0x31; 32]);
    let info = "The info document";
    body::<Info>(
        f,
        "info-full",
        info,
        "Info",
        json!({
            "name": "Example bridge",
            "network": "regtest",
            "hub": "https://hub.example.com",
            "nostr": h(NOSTR),
            "relays": ["wss://relay.example.com", "wss://relay.example.org"],
            "open": false,
            "max_balance": "100000000",
            "max_payment": "10000000",
            "receive_fee": { "base_msat": "1000", "ppm": "5000" },
            "lightning_address": "bridge.example.com",
        }),
    );
    body::<Info>(
        f,
        "info-required-only",
        info,
        "Info",
        json!({
            "network": "bitcoin",
            "hub": "https://hub.example.com",
            "nostr": h(NOSTR),
            "relays": [],
            "open": true,
            "receive_fee": { "base_msat": "0", "ppm": "0" },
        }),
    );
    body::<Info>(
        f,
        "info-unknown-field",
        info,
        "Info",
        json!({
            "network": "signet",
            "hub": "https://hub.example.com",
            "nostr": h(NOSTR),
            "relays": ["wss://relay.example.com"],
            "open": true,
            "receive_fee": { "base_msat": "1000", "ppm": "0", "tier": "gold" },
            "color": "#ff9900",
        }),
    );
    let required = json!({
        "network": "regtest",
        "hub": "https://hub.example.com",
        "nostr": h(NOSTR),
        "relays": [],
        "open": true,
        "receive_fee": { "base_msat": "1000", "ppm": "0" },
    });
    for field in ["network", "hub", "nostr", "relays", "open", "receive_fee"] {
        let mut missing = required.clone();
        missing.as_object_mut().unwrap().remove(field);
        refused::<Info>(
            f,
            &format!("info-without-{}", field.replace('_', "-")),
            info,
            "Info",
            missing,
        );
    }
    let mut no_ppm = required.clone();
    no_ppm["receive_fee"] = json!({ "base_msat": "1000" });
    refused::<Info>(f, "info-fee-without-ppm", info, "Info", no_ppm);
    let mut text_open = required.clone();
    text_open["open"] = json!("true");
    refused::<Info>(f, "info-open-text", info, "Info", text_open);
    let mut negative = required.clone();
    negative["max_payment"] = json!(-1);
    refused_text::<Info>(f, "info-negative-max-payment", info, "Info", negative);

    let section = "register";
    body::<Register>(
        f,
        "register-pairing",
        section,
        "Register",
        json!({ "pairing": "abc-123" }),
    );
    body::<Register>(f, "register-empty", section, "Register", json!({}));
    body::<Register>(
        f,
        "register-unknown-field",
        section,
        "Register",
        json!({ "pairing": "x", "extra": 1 }),
    );
    refused::<Register>(
        f,
        "register-pairing-number",
        section,
        "Register",
        json!({ "pairing": 7 }),
    );
    body::<Empty>(f, "account-empty", "account", "Empty", json!({}));
    body::<Empty>(
        f,
        "account-unknown-field",
        "account",
        "Empty",
        json!({ "extra": 1 }),
    );

    let section = "connect";
    body::<Connect>(
        f,
        "connect-full",
        section,
        "Connect",
        json!({
            "name": "Stacker News",
            "permissions": ["receive", "pay"],
            "max_payment": "500000",
            "budget": { "amount": "2000000", "period": "monthly" },
            "expires_at": NOW + 86_400,
        }),
    );
    body::<Connect>(
        f,
        "connect-minimal",
        section,
        "Connect",
        json!({ "name": "Zeus", "permissions": ["pay"] }),
    );
    for period in ["daily", "weekly", "monthly", "yearly", "never"] {
        body::<Connect>(
            f,
            &format!("connect-budget-{period}"),
            section,
            "Connect",
            json!({ "name": "Zeus", "permissions": ["pay"], "budget": { "amount": "1000", "period": period } }),
        );
    }
    refused::<Connect>(
        f,
        "connect-period-hourly",
        section,
        "Connect",
        json!({ "name": "Zeus", "permissions": ["pay"], "budget": { "amount": "1000", "period": "hourly" } }),
    );
    refused::<Connect>(
        f,
        "connect-permission-admin",
        section,
        "Connect",
        json!({ "name": "Zeus", "permissions": ["admin"] }),
    );
    refused::<Connect>(
        f,
        "connect-permission-uppercase",
        section,
        "Connect",
        json!({ "name": "Zeus", "permissions": ["Pay"] }),
    );
    refused::<Connect>(
        f,
        "connect-without-name",
        section,
        "Connect",
        json!({ "permissions": ["pay"] }),
    );
    refused::<Connect>(
        f,
        "connect-without-permissions",
        section,
        "Connect",
        json!({ "name": "Zeus" }),
    );
    refused::<Connect>(
        f,
        "connect-budget-without-period",
        section,
        "Connect",
        json!({ "name": "Zeus", "permissions": ["pay"], "budget": { "amount": "1000" } }),
    );
    refused_text::<Connect>(
        f,
        "connect-fractional-max-payment",
        section,
        "Connect",
        json!({ "name": "Zeus", "permissions": ["pay"], "max_payment": 1.5 }),
    );
    body::<Connected>(
        f,
        "connected",
        section,
        "Connected",
        json!({
            "connection": connection(&key, json!({ "budget": { "amount": "10000000", "period": "weekly" } })),
            "uri": format!("nostr+walletconnect://{}?secret={}&relay=wss%3A%2F%2Frelay.example.com", h(NOSTR), h([0x32; 32])),
        }),
    );

    let section = "The shared objects";
    body::<Connection>(
        f,
        "connection-full",
        section,
        "Connection",
        connection(
            &key,
            json!({
                "max_payment": "500000",
                "budget": { "amount": "2000000", "period": "never" },
                "spent": "123000",
                "expires_at": NOW + 3600,
                "revoked": true,
            }),
        ),
    );
    body::<Connection>(
        f,
        "connection-minimal",
        section,
        "Connection",
        connection(&key, json!({ "permissions": ["receive"] })),
    );
    refused::<Connection>(f, "connection-without-spent", section, "Connection", {
        let mut c = connection(&key, json!({}));
        c.as_object_mut().unwrap().remove("spent");
        c
    });
    refused::<Connection>(
        f,
        "connection-revoked-text",
        section,
        "Connection",
        connection(&key, json!({ "revoked": "no" })),
    );
    body::<Account>(
        f,
        "account-empty-account",
        section,
        "Account",
        json!({ "balance": "0", "reserved": "0", "connections": [], "activity": [] }),
    );
    body::<Account>(
        f,
        "account-full",
        section,
        "Account",
        json!({
            "balance": "5000000",
            "reserved": "24000",
            "connections": [connection(&key, json!({}))],
            "activity": [
                activity(json!({
                    "connection": key,
                    "description": "coffee",
                    "preimage": h([0x12; 32]),
                    "settled_at": NOW + 5,
                })),
                activity(json!({
                    "direction": "incoming",
                    "state": "failed",
                    "fee": "0",
                    "failure": "no route",
                })),
                activity(json!({
                    "state": "settled",
                    "hash": h([0x13; 32]),
                    "invoice": "",
                    "fee": "0",
                    "description": "Dust donation",
                    "dust_donation": true,
                    "settled_at": NOW,
                })),
                activity(json!({ "direction": "incoming", "state": "expired", "dust_donation": false })),
                activity(json!({ "state": "pending" })),
            ],
            "lightning_address": "alice@bridge.example.com",
            "zap_key": h([0x14; 32]),
            "withdrawable": "4900000",
            "dust": "800",
        }),
    );
    refused::<Account>(
        f,
        "account-without-activity",
        section,
        "Account",
        json!({ "balance": "0", "reserved": "0", "connections": [] }),
    );
    refused_text::<Account>(
        f,
        "account-negative-balance",
        section,
        "Account",
        json!({ "balance": -1, "reserved": "0", "connections": [], "activity": [] }),
    );
    refused::<Account>(
        f,
        "account-state-unknown",
        section,
        "Account",
        json!({ "balance": "0", "reserved": "0", "connections": [], "activity": [activity(json!({ "state": "done" }))] }),
    );
    refused::<Account>(
        f,
        "account-direction-unknown",
        section,
        "Account",
        json!({ "balance": "0", "reserved": "0", "connections": [], "activity": [activity(json!({ "direction": "both" }))] }),
    );
    for period in [
        Period::Daily,
        Period::Weekly,
        Period::Monthly,
        Period::Yearly,
        Period::Never,
    ] {
        let name = serde_json::to_value(period).unwrap();
        f.vector(
            &format!("period/{}", name.as_str().unwrap()),
            section,
            json!({ "period": name }),
            match period.seconds() {
                Some(seconds) => json!({ "seconds": seconds }),
                None => json!({ "seconds": null }),
            },
        );
    }

    body::<Revoke>(f, "revoke", "revoke", "Revoke", json!({ "key": key }));
    refused::<Revoke>(f, "revoke-without-key", "revoke", "Revoke", json!({}));

    let section = "top-up";
    body::<TopUp>(
        f,
        "top-up",
        section,
        "TopUp",
        json!({ "amount": "21000000" }),
    );
    refused_text::<TopUp>(
        f,
        "top-up-negative",
        section,
        "TopUp",
        json!({ "amount": -1 }),
    );
    refused_text::<TopUp>(
        f,
        "top-up-fractional",
        section,
        "TopUp",
        json!({ "amount": 1.5 }),
    );
    refused::<TopUp>(f, "top-up-without-amount", section, "TopUp", json!({}));
    body::<Invoice>(
        f,
        "invoice",
        section,
        "Invoice",
        json!({
            "invoice": "lnbc210u1pexample",
            "hash": h([0x15; 32]),
            "amount": "21000000",
            "credits": "20978000",
            "expires_at": NOW + 3600,
        }),
    );
    refused::<Invoice>(
        f,
        "invoice-without-credits",
        section,
        "Invoice",
        json!({
            "invoice": "lnbc210u1pexample",
            "hash": h([0x15; 32]),
            "amount": "21000000",
            "expires_at": NOW + 3600,
        }),
    );

    let section = "withdraw";
    body::<Withdraw>(
        f,
        "withdraw-max-fee",
        section,
        "Withdraw",
        json!({ "invoice": "lnbc10n1pexample", "max_fee": "5000" }),
    );
    body::<Withdraw>(
        f,
        "withdraw",
        section,
        "Withdraw",
        json!({ "invoice": "lnbc10n1pexample" }),
    );
    refused::<Withdraw>(
        f,
        "withdraw-without-invoice",
        section,
        "Withdraw",
        json!({ "max_fee": "5000" }),
    );
    body::<Payment>(
        f,
        "payment-settled",
        section,
        "Payment",
        json!({ "state": "settled", "hash": h([0x11; 32]), "amount": "21000", "fee": "3000", "preimage": h([0x12; 32]) }),
    );
    body::<Payment>(
        f,
        "payment-failed",
        section,
        "Payment",
        json!({ "state": "failed", "hash": h([0x11; 32]), "amount": "21000", "fee": "0", "failure": "no route" }),
    );
    refused::<Payment>(
        f,
        "payment-state-expired-text",
        section,
        "Payment",
        json!({ "state": "Settled", "hash": h([0x11; 32]), "amount": "1", "fee": "0" }),
    );

    let section = "deposit";
    body::<Deposit>(
        f,
        "deposit-ask",
        section,
        "Deposit",
        json!({ "amount_msat": "1000000" }),
    );
    body::<Deposit>(
        f,
        "deposit-payment",
        section,
        "Deposit",
        json!({ "amount_msat": "1000000", "payment": payment_object() }),
    );
    body::<Deposit>(
        f,
        "deposit-payment-without-note",
        section,
        "Deposit",
        json!({ "amount_msat": "0", "payment": {
            "hub": "https://hub.example.com",
            "keyset": h([0x21; 32]),
            "signed": "0a",
            "unlock": "0b",
        } }),
    );
    refused::<Deposit>(
        f,
        "deposit-without-amount",
        section,
        "Deposit",
        json!({ "payment": payment_object() }),
    );
    refused::<Deposit>(
        f,
        "deposit-payment-not-hex",
        section,
        "Deposit",
        json!({ "amount_msat": "1", "payment": {
        "hub": "https://hub.example.com",
        "keyset": "zz",
        "signed": "0a",
        "unlock": "0b",
    } }),
    );
    body::<Deposited>(
        f,
        "deposited-code",
        section,
        "Deposited",
        json!({ "hub": "https://hub.example.com", "code": "licash:example" }),
    );
    body::<Deposited>(
        f,
        "deposited-credited",
        section,
        "Deposited",
        json!({ "hub": "https://hub.example.com", "code": "licash:example", "credited": { "id": h([0x16; 32]), "amount": "1000000" } }),
    );
    refused::<Deposited>(
        f,
        "deposited-credited-without-amount",
        section,
        "Deposited",
        json!({ "hub": "h", "code": "c", "credited": { "id": h([0x16; 32]) } }),
    );
    let account = h(account_key_for_notes());
    for (name, text) in [
        ("exact", deposit_note(&account)),
        ("another-key", deposit_note(&h([0x99; 32]))),
        ("empty-key", deposit_note("")),
        ("no-space", "licash bridge deposit".to_string()),
        ("uppercase", "LICASH BRIDGE DEPOSIT abc".to_string()),
        (
            "embedded",
            "for the rent, licash bridge deposit x".to_string(),
        ),
        ("empty", String::new()),
    ] {
        f.vector(
            &format!("deposit-note/{name}"),
            section,
            json!({ "text": text }),
            json!({ "valid": is_deposit_note(&text) }),
        );
    }
    let text = deposit_note(&account);
    f.vector(
        "deposit-note/text-of-key",
        section,
        json!({ "key": account }),
        json!({ "text": text }),
    );

    let section = "payout";
    let code = "licash:example";
    body::<Payout>(
        f,
        "payout",
        section,
        "Payout",
        json!({ "id": h([0x17; 32]), "amount_msat": "50000", "code": code }),
    );
    refused::<Payout>(
        f,
        "payout-without-code",
        section,
        "Payout",
        json!({ "id": h([0x17; 32]), "amount_msat": "50000" }),
    );
    refused::<Payout>(
        f,
        "payout-amount-text",
        section,
        "Payout",
        json!({ "id": h([0x17; 32]), "amount_msat": "five", "code": code }),
    );
    body::<PaidOut>(
        f,
        "paid-out-pending",
        section,
        "PaidOut",
        json!({ "id": h([0x17; 32]), "state": "pending", "amount": "50000", "fee": "0" }),
    );
    body::<PaidOut>(
        f,
        "paid-out-settled",
        section,
        "PaidOut",
        json!({ "id": h([0x17; 32]), "state": "settled", "amount": "50000", "fee": "1000", "payment": payment_object() }),
    );
    body::<PaidOut>(
        f,
        "paid-out-failed",
        section,
        "PaidOut",
        json!({ "id": h([0x17; 32]), "state": "failed", "amount": "50000", "fee": "0", "failure": "the hub refused" }),
    );

    let section = "dust-donation";
    body::<DustDonation>(
        f,
        "dust-donation",
        section,
        "DustDonation",
        json!({ "id": h([0x18; 32]), "amount_msat": "800" }),
    );
    body::<DustDonated>(
        f,
        "dust-donated",
        section,
        "DustDonated",
        json!({ "id": h([0x18; 32]), "amount": "800", "created_at": NOW }),
    );
    refused::<DustDonated>(
        f,
        "dust-donated-without-time",
        section,
        "DustDonated",
        json!({ "id": h([0x18; 32]), "amount": "800" }),
    );

    body::<Username>(
        f,
        "username",
        "username",
        "Username",
        json!({ "username": "alice" }),
    );
    body::<Username>(f, "username-clear", "username", "Username", json!({}));
    refused::<Username>(
        f,
        "username-number",
        "username",
        "Username",
        json!({ "username": 5 }),
    );
    body::<ZapKey>(
        f,
        "zap-key",
        "zap-key",
        "ZapKey",
        json!({ "zap_key": h([0x14; 32]) }),
    );
    body::<ZapKey>(f, "zap-key-clear", "zap-key", "ZapKey", json!({}));

    let section = "export";
    body::<Exported>(
        f,
        "exported-notes",
        section,
        "Exported",
        json!({ "export": "03aabb", "notes": 2, "amount_msat": "300000" }),
    );
    body::<Exported>(
        f,
        "exported-locks",
        section,
        "Exported",
        json!({ "export": "04aabb", "notes": 2, "amount_msat": "300000", "locks": 1, "locked_msat": "70000" }),
    );
    refused::<Exported>(
        f,
        "exported-export-not-hex",
        section,
        "Exported",
        json!({ "export": "xyz", "notes": 0, "amount_msat": "0" }),
    );
    refused::<Exported>(
        f,
        "exported-without-notes",
        section,
        "Exported",
        json!({ "export": "03", "amount_msat": "0" }),
    );
}

fn account_key_for_notes() -> [u8; 32] {
    let (_, secret) = account_secret(&ALICE, &NOSTR);
    x_only_pub(&ScalarBytes(secret).to_scalar().unwrap())
}

fn fee(base: u64, ppm: u64) -> Fee {
    Fee {
        base: Msat::from_msat(base),
        ppm,
    }
}

fn fee_json(fee: &Fee) -> Value {
    json!({ "base_msat": dec(fee.base.msat()), "ppm": dec(fee.ppm) })
}

fn limit(f: &mut File, name: &str, section: &str, output: Value) {
    f.vector(&format!("limits/{name}"), section, json!({}), output);
}

fn arithmetic_vectors(f: &mut File) {
    let fees = [
        ("base-only", fee(1000, 0)),
        ("ppm-only", fee(0, 10_000)),
        ("base-and-ppm", fee(1000, 5000)),
        ("free", fee(0, 0)),
        ("high", fee(0, 500_000)),
    ];
    for (name, fee) in &fees {
        for amount in [1u64, 999, 1001, 21_000, 123_456_789] {
            let due = fee.due(Msat::from_msat(amount));
            f.vector(
                &format!("receive-fee/{name}-{amount}"),
                "The info document",
                json!({ "receive_fee": fee_json(fee), "amount": dec(amount) }),
                json!({ "fee": dec(due.msat()) }),
            );
        }
        for amount in [500u64, 1000, 1001, 21_000_000, 123_456_789] {
            let output = match fee.most_within(Msat::from_msat(amount)) {
                Some(credits) => {
                    let paid = |x: u64| x + fee.due(Msat::from_msat(x)).msat();
                    assert!(paid(credits.msat()) <= amount);
                    assert!(paid(credits.msat() + 1) > amount);
                    json!({
                        "valid": true,
                        "credits": dec(credits.msat()),
                        "fee": dec(fee.due(credits).msat()),
                    })
                }
                None => json!({ "valid": false }),
            };
            f.vector(
                &format!("credits/{name}-{amount}"),
                "top-up",
                json!({ "receive_fee": fee_json(fee), "amount": dec(amount) }),
                output,
            );
        }
    }
    limit(
        f,
        "skew",
        "Checks, in order",
        json!({ "max_skew": bridge::MAX_SKEW }),
    );
    limit(
        f,
        "body",
        "Transport and problems",
        json!({
            "deposit_body": DEPOSIT_BODY,
            "max_depositing": MAX_DEPOSITING,
            "max_serving": MAX_SERVING,
        }),
    );
    limit(
        f,
        "default-budget",
        "connect",
        json!({
            "budget": serde_json::to_value(bridge::DEFAULT_BUDGET).unwrap(),
            "max_connections": MAX_CONNECTIONS,
        }),
    );
    limit(
        f,
        "pending",
        "top-up",
        json!({ "max_pending": MAX_PENDING }),
    );
    limit(
        f,
        "accounts",
        "register",
        json!({ "max_accounts": dec(MAX_ACCOUNTS) }),
    );
    limit(
        f,
        "dust-donation",
        "dust-donation",
        json!({ "most": dec(licash_api::DUST_DONATION_MOST.msat()) }),
    );
}

#[test]
fn chapter_19() {
    let mut f = File::new("19-bridge", "19-bridge.md");
    let mut wallets = Wallets(tempfile::tempdir().unwrap(), 0);
    account_key_vectors(&mut f, &mut wallets);
    audience_vectors(&mut f);
    digest_vectors(&mut f);
    signed_vectors(&mut f, &mut wallets);
    export_vectors(&mut f, &mut wallets);
    json_vectors(&mut f);
    arithmetic_vectors(&mut f);
    f.check();
}
