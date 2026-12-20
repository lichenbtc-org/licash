//! `16-codes.json`: chapter 16, `docs/spec/16-codes.md`.

use crate::harness::File;
use bitcoin::bech32::{
    primitives::{
        checksum::Checksum,
        decode::CheckedHrpstring,
        iter::{ByteIterExt, Fe32IterExt},
    },
    Bech32, Bech32m, Fe32, Hrp,
};
use hex::encode as h;
use k256::Scalar;
use licash::{
    address::{index, Address, Ephemeral, OwnerKeys},
    claim::Branch,
    crypto::{tagged_hash, x_only_pub, ScalarBytes},
    note::{IssuerKeys, Note},
    spend::{ChainProfile, ProposalId},
    value::Issued,
};
use licash_wallet::{
    bearer::{BearerEntry, BearerGroup, UR_TYPE},
    donation_name,
    frames::{self, FrameReader, Read},
    lnurl_pay_target, payment_memo, payment_reference, BearerDrop, BearerNote, BearerRead,
    BearerReader, HubId, LicashCode, Msat, PaymentCode, Response, Transport, Wallet,
};
use serde_json::{json, Value};

const ALICE: [u8; 32] = [1; 32];
const BOB: [u8; 32] = [2; 32];
const BEARER_SEED: [u8; 32] = [0x44; 32];
const EPHEMERAL_1: [u8; 32] = [0x31; 32];
const EPHEMERAL_2: [u8; 32] = [0x5a; 32];
const CTX: [u8; 32] = [0x77; 32];
const MAILBOX: [u8; 32] = [0x07; 32];
const HUB_URL: &str = "https://hub.example.com";

fn seed_a() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn owner(seed: [u8; 32]) -> OwnerKeys {
    OwnerKeys::from_seed(&seed).unwrap()
}

fn address(seed: [u8; 32]) -> Address {
    owner(seed).address()
}

fn net(name: &str) -> ChainProfile {
    ChainProfile::ALL
        .into_iter()
        .find(|n| n.name() == name)
        .unwrap()
}

fn hub_id(seed: [u8; 32]) -> HubId {
    HubId::of(&address(seed))
}

struct Offline;

impl Transport for Offline {
    async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
        Err("offline".to_string())
    }
}

fn wallet(dir: &std::path::Path, seed: [u8; 32], network: &str) -> Wallet<Offline> {
    let path = dir.join(format!("{}-{}.sqlite", h(&seed[..2]), network));
    Wallet::create(&path, &seed, net(network), Offline).unwrap()
}

struct Long;

impl Checksum for Long {
    type MidstateRepr = u32;
    const CODE_LENGTH: usize = 8192;
    const CHECKSUM_LENGTH: usize = 6;
    const GENERATOR_SH: [u32; 5] = [
        0x3b6a_57b2,
        0x2650_8e6d,
        0x1ea1_19fa,
        0x3d42_33dd,
        0x2a14_62b3,
    ];
    const TARGET_RESIDUE: u32 = 0x2bc8_30a3;
}

/// `bytes` as the 5-bit characters of a text under `hrp`, with `version` first
/// when given and the padding bits set when `dirty`.
fn text_of<C: Checksum>(hrp: &str, version: Option<Fe32>, bytes: &[u8], dirty: bool) -> String {
    let hrp = Hrp::parse(hrp).unwrap();
    let mut fes: Vec<Fe32> = bytes.iter().copied().bytes_to_fes().collect();
    if dirty && !(bytes.len() * 8).is_multiple_of(5) {
        let last = fes.pop().unwrap();
        fes.push(Fe32::try_from(last.to_u8() | 1).unwrap());
    }
    let all = version.into_iter().chain(fes);
    all.with_checksum::<C>(&hrp).chars().collect()
}

/// The payload a text of version `q` carries, read with the bech32 library.
fn payload_of(text: &str) -> Vec<u8> {
    let checked = CheckedHrpstring::new::<Bech32m>(text).unwrap();
    let data = checked.data_part_ascii_no_checksum();
    data[1..]
        .iter()
        .map(|c| Fe32::from_char((*c).into()).unwrap())
        .fes_to_bytes()
        .collect()
}

fn flip_last(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    let last = chars.len() - 1;
    chars[last] = if chars[last] == 'q' { 'p' } else { 'q' };
    chars.into_iter().collect()
}

fn mixed(text: &str) -> String {
    let (head, tail) = text.split_at(text.find('1').unwrap() + 2);
    format!("{head}{}", tail.to_uppercase())
}

#[test]
fn codes() {
    let mut f = File::new("16-codes", "16-codes.md");
    seed_derivations(&mut f);
    hub_ids(&mut f);
    payment_codes(&mut f);
    code_readers(&mut f);
    uris(&mut f);
    bitcoin_codes(&mut f);
    references_and_memos(&mut f);
    donations(&mut f);
    let notes = bearer_notes(&mut f);
    bearer_frames(&mut f, &notes);
    bearer_refusals(&mut f, &notes);
    bearer_drops(&mut f, &notes);
    f.check();
}

fn seed_derivations(f: &mut File) {
    let section = "What the seed derives";
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        ("alice-bitcoin", ALICE, "bitcoin"),
        ("bob-bitcoin", BOB, "bitcoin"),
        ("seed-a-bitcoin", seed_a(), "bitcoin"),
        ("alice-signet", ALICE, "signet"),
        ("alice-regtest", ALICE, "regtest"),
    ];
    for (name, seed, network) in cases {
        let wallet = wallet(dir.path(), seed, network);
        let keys = owner(seed);
        let sp = wallet.silent_keys().address();
        let scanner = wallet.silent_keys().scanner([]);
        let mailbox = wallet.mailbox_secret();
        assert_eq!(mailbox, tagged_hash("licash/mailbox", &[&seed]));
        let contract = wallet.contract_secrets().seed;
        assert_eq!(contract, tagged_hash("licash/contract/seed", &[&seed]));
        assert_eq!(wallet.address(), keys.address());
        let mailbox_key = x_only_pub(&ScalarBytes(mailbox).to_scalar().unwrap());
        let onchain = wallet.onchain_code(true).unwrap();
        let first = scanner.fallback(0).unwrap().output;
        let fallback = onchain.address.as_ref().unwrap().assume_checked_ref();
        assert_eq!(
            fallback.script_pubkey().as_bytes()[2..],
            first.serialize()[..]
        );
        f.vector(
            &format!("seed/{name}"),
            section,
            json!({ "network": network, "seed": h(seed) }),
            json!({
                "B_scan": h(sp.scan.serialize()), "B_spend": h(sp.spend.serialize()),
                "address": h(keys.address().to_bytes()),
                "b_h": h(keys.hold_root().to_bytes()),
                "b_s": h(ScalarBytes::from_scalar(keys.spend_secret()).0),
                "contract_seed": h(contract),
                "fallback_0": h(first.serialize()),
                "fallback_1": h(scanner.fallback(1).unwrap().output.serialize()),
                "mailbox_key": h(mailbox_key),
                "mailbox_secret": h(mailbox),
                "sp": sp.to_string(),
            }),
        );
    }
}

fn hub_ids(f: &mut File) {
    for (name, seed) in [("alice", ALICE), ("bob", BOB), ("seed-a", seed_a())] {
        let address = address(seed);
        let id = HubId::of(&address);
        let hash = tagged_hash("licash/code/hub", &[&address.to_bytes()]);
        assert_eq!(id.0[..], hash[..16]);
        f.vector(
            &format!("hub-id/{name}"),
            "The hub id",
            json!({ "address": h(address.to_bytes()) }),
            json!({ "hub_id": h(id.0) }),
        );
    }
}

struct Spec {
    network: &'static str,
    wallet: [u8; 32],
    mailbox: Option<[u8; 32]>,
    hubs: Vec<HubId>,
    locations: Vec<(HubId, String)>,
}

impl Spec {
    fn new(network: &'static str) -> Self {
        Spec {
            network,
            wallet: ALICE,
            mailbox: None,
            hubs: Vec::new(),
            locations: Vec::new(),
        }
    }

    fn code(&self) -> LicashCode {
        LicashCode {
            network: net(self.network),
            address: address(self.wallet),
            mailbox: self.mailbox,
            hubs: self.hubs.clone(),
            locations: self.locations.clone(),
        }
    }

    fn input(&self) -> Value {
        let mut v = json!({
            "address": h(address(self.wallet).to_bytes()),
            "hubs": self.hubs.iter().map(|id| h(id.0)).collect::<Vec<_>>(),
            "locations": self.locations.iter().map(|(id, url)| json!({"hub": h(id.0), "url": url})).collect::<Vec<_>>(),
            "network": self.network,
        });
        if let Some(m) = self.mailbox {
            v["mailbox"] = json!(h(m));
        }
        v
    }
}

fn fields(code: &LicashCode) -> Value {
    let mut v = json!({
        "address": h(code.address.to_bytes()),
        "hubs": code.hubs.iter().map(|id| h(id.0)).collect::<Vec<_>>(),
        "locations": code.locations.iter().map(|(id, url)| json!({"hub": h(id.0), "url": url})).collect::<Vec<_>>(),
        "network": code.network.name(),
    });
    if let Some(m) = code.mailbox {
        v["mailbox"] = json!(h(m));
    }
    v
}

fn ids(n: usize) -> Vec<HubId> {
    (0..n as u8)
        .map(|i| hub_id([0x10 + i; 32]))
        .collect::<Vec<_>>()
}

fn payment_codes(f: &mut File) {
    let hubs = ids(9);
    let long = |n: usize| format!("https://{}.example.com", "h".repeat(n));
    let mut cases: Vec<(&str, Spec)> = Vec::new();
    let mut add = |name, spec: Spec| cases.push((name, spec));
    add("address-only", Spec::new("bitcoin"));
    add(
        "bob-address-only",
        Spec {
            wallet: BOB,
            ..Spec::new("bitcoin")
        },
    );
    add(
        "mailbox",
        Spec {
            mailbox: Some(MAILBOX),
            ..Spec::new("bitcoin")
        },
    );
    add(
        "one-hub",
        Spec {
            hubs: hubs[..1].to_vec(),
            ..Spec::new("bitcoin")
        },
    );
    add(
        "one-hub-located",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], HUB_URL.into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "mailbox-three-hubs-located",
        Spec {
            mailbox: Some(MAILBOX),
            hubs: hubs[..3].to_vec(),
            locations: vec![
                (hubs[0], HUB_URL.into()),
                (hubs[1], "http://hubxyzabcdefghij.onion/v1".into()),
                (hubs[2], "https://other.example.org:8443/hub".into()),
            ],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "three-hubs-one-located",
        Spec {
            hubs: hubs[..3].to_vec(),
            locations: vec![(hubs[2], HUB_URL.into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "eight-hubs-no-location-fits",
        Spec {
            mailbox: Some(MAILBOX),
            hubs: hubs[..8].to_vec(),
            locations: vec![(hubs[0], HUB_URL.into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "nine-hubs-eight-written",
        Spec {
            hubs: hubs.clone(),
            ..Spec::new("bitcoin")
        },
    );
    add(
        "same-hub-twice",
        Spec {
            hubs: vec![hubs[0], hubs[0]],
            locations: vec![(hubs[0], HUB_URL.into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "locations-until-260-bytes",
        Spec {
            hubs: hubs[..3].to_vec(),
            mailbox: Some(MAILBOX),
            locations: vec![
                (hubs[0], long(30)),
                (hubs[1], format!("https://{}.example.com", "k".repeat(50))),
                (hubs[2], "https://c.example.org".into()),
            ],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "rest-of-64-bytes",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], format!("https://{}", "a".repeat(64 - 4) + ".com"))],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-rest-of-65-bytes",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], format!("https://{}", "a".repeat(65 - 4) + ".com"))],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-http-public-host",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], "http://hub.example.com".into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-localhost",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], "https://localhost".into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-private-address",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], "https://10.0.0.1".into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-query",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], "https://hub.example.com/?a=b".into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-credentials",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], "https://user@hub.example.com".into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "location-dropped-unknown-hub",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[1], HUB_URL.into())],
            ..Spec::new("bitcoin")
        },
    );
    add(
        "regtest-http-localhost",
        Spec {
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], "http://localhost:3000".into())],
            ..Spec::new("regtest")
        },
    );
    add(
        "signet-one-hub-located",
        Spec {
            mailbox: Some(MAILBOX),
            hubs: hubs[..1].to_vec(),
            locations: vec![(hubs[0], HUB_URL.into())],
            ..Spec::new("signet")
        },
    );
    add("mutinynet-address-only", Spec::new("mutinynet"));
    add("regtest-address-only", Spec::new("regtest"));
    for (name, spec) in cases {
        let code = spec.code();
        let text = code.to_string();
        let payload = payload_of(&text);
        let read: LicashCode = text.parse().unwrap();
        let mut output = json!({
            "length": payload.len(),
            "payload": h(&payload),
            "read": fields(&read),
            "text": text,
        });
        assert_eq!(read.network, code.network);
        assert_eq!(read.address, code.address);
        assert!(text.starts_with(if spec.network == "bitcoin" {
            "licash1q"
        } else {
            "tlicash1q"
        }));
        output["read"]["valid"] = json!(true);
        f.vector(
            &format!("code/write/{name}"),
            "The text of a code",
            spec.input(),
            output,
        );
    }
}

fn network_byte(name: &str) -> u8 {
    net(name).tag()
}

/// The payload of a code on `network` for `wallet`, with `records`.
fn payload(network: u8, wallet: [u8; 32], records: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = vec![network];
    bytes.extend(address(wallet).to_bytes());
    for (kind, value) in records {
        bytes.extend([*kind, value.len() as u8]);
        bytes.extend(value);
    }
    bytes
}

fn location(index: u8, scheme: u8, rest: &str) -> (u8, Vec<u8>) {
    let mut value = vec![index, scheme];
    value.extend(rest.as_bytes());
    (3, value)
}

fn hub(n: u8) -> (u8, Vec<u8>) {
    (2, hub_id([0x10 + n; 32]).0.to_vec())
}

fn code_readers(f: &mut File) {
    let main = network_byte("bitcoin");
    let mailbox = || (1u8, MAILBOX.to_vec());
    let mut cases: Vec<(String, &str, String, bool)> = Vec::new();
    let mut add = |name: &str, section: &'static str, hrp: &str, payload: Vec<u8>, ok: bool| {
        let text = text_of::<Bech32m>(hrp, Some(Fe32::Q), &payload, false);
        cases.push((name.to_string(), section, text, ok));
    };
    let read = "What a reader MUST check";
    let locs = "Hub locations";
    let base = payload(main, ALICE, &[]);
    add("read/address-only", read, "licash", base.clone(), true);
    add(
        "read/unknown-kind-skipped-at-the-end",
        read,
        "licash",
        payload(main, ALICE, &[hub(0), (9, vec![1, 2, 3])]),
        true,
    );
    add(
        "read/unknown-kind-zero-skipped-first",
        read,
        "licash",
        payload(main, ALICE, &[(0, vec![7]), hub(0)]),
        true,
    );
    add(
        "read/unknown-kind-after-location-skipped",
        read,
        "licash",
        payload(
            main,
            ALICE,
            &[hub(0), location(0, 0, "hub.example.com"), (4, vec![])],
        ),
        true,
    );
    add(
        "read/unknown-kind-then-lower-kind-refused",
        read,
        "licash",
        payload(
            main,
            ALICE,
            &[hub(0), (4, vec![1]), location(0, 0, "a.example.com")],
        ),
        false,
    );
    add(
        "read/same-hub-twice",
        read,
        "licash",
        payload(main, ALICE, &[hub(0), hub(0)]),
        true,
    );
    add(
        "read/refuse-hubs-before-mailbox",
        read,
        "licash",
        payload(main, ALICE, &[hub(0), mailbox()]),
        false,
    );
    add(
        "read/refuse-location-before-hub",
        read,
        "licash",
        payload(
            main,
            ALICE,
            &[hub(0), location(0, 0, "hub.example.com"), hub(1)],
        ),
        false,
    );
    add(
        "read/refuse-mailbox-twice",
        read,
        "licash",
        payload(main, ALICE, &[mailbox(), mailbox()]),
        false,
    );
    add(
        "read/refuse-mailbox-of-31-bytes",
        read,
        "licash",
        payload(main, ALICE, &[(1, vec![7; 31])]),
        false,
    );
    add(
        "read/refuse-hub-of-15-bytes",
        read,
        "licash",
        payload(main, ALICE, &[(2, vec![7; 15])]),
        false,
    );
    add(
        "read/eight-hubs",
        read,
        "licash",
        payload(main, ALICE, &(0..8).map(hub).collect::<Vec<_>>()),
        true,
    );
    add(
        "read/refuse-nine-hubs",
        read,
        "licash",
        payload(main, ALICE, &(0..9).map(hub).collect::<Vec<_>>()),
        false,
    );
    let mut trailing = base.clone();
    trailing.push(2);
    add(
        "read/refuse-one-trailing-byte",
        read,
        "licash",
        trailing,
        false,
    );
    let mut cut = payload(main, ALICE, &[hub(0)]);
    cut.truncate(cut.len() - 1);
    add("read/refuse-record-cut-short", read, "licash", cut, false);
    add(
        "read/refuse-network-unassigned-2",
        read,
        "licash",
        payload(2, ALICE, &[]),
        false,
    );
    add(
        "read/refuse-network-9",
        read,
        "licash",
        payload(9, ALICE, &[]),
        false,
    );
    add(
        "read/refuse-address-cut-short",
        read,
        "licash",
        base[..base.len() - 1].to_vec(),
        false,
    );
    let mut identity_scan = base.clone();
    identity_scan[34..67].fill(0);
    add(
        "read/refuse-address-with-identity-scan-key",
        read,
        "licash",
        identity_scan,
        false,
    );
    add("read/refuse-empty-payload", read, "licash", vec![], false);
    add(
        "read/refuse-prefix-of-another-network-tlicash-on-mainnet",
        read,
        "tlicash",
        base.clone(),
        false,
    );
    add(
        "read/refuse-prefix-of-another-network-licash-on-signet",
        read,
        "licash",
        payload(network_byte("signet"), ALICE, &[]),
        false,
    );
    add("read/refuse-wrong-prefix", read, "bc", base.clone(), false);
    add(
        "read/signet-under-tlicash",
        read,
        "tlicash",
        payload(network_byte("signet"), ALICE, &[]),
        true,
    );
    add(
        "read/mutinynet-under-tlicash",
        read,
        "tlicash",
        payload(network_byte("mutinynet"), ALICE, &[]),
        true,
    );
    add(
        "read/location-skipped-scheme-2",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 2, "hub.example.com")]),
        true,
    );
    add(
        "read/location-skipped-index-past-the-hubs",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(1, 0, "hub.example.com")]),
        true,
    );
    add(
        "read/location-first-valid-one-wins",
        locs,
        "licash",
        payload(
            main,
            ALICE,
            &[
                hub(0),
                location(0, 0, "first.example.com"),
                location(0, 0, "second.example.com"),
            ],
        ),
        true,
    );
    add(
        "read/location-invalid-first-then-valid-for-the-index",
        locs,
        "licash",
        payload(
            main,
            ALICE,
            &[
                hub(0),
                location(0, 0, "bad.example.com/?x"),
                location(0, 0, "good.example.com"),
            ],
        ),
        true,
    );
    add(
        "read/location-skipped-fragment",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "hub.example.com/#a")]),
        true,
    );
    add(
        "read/location-skipped-at-sign",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "u@hub.example.com")]),
        true,
    );
    add(
        "read/location-skipped-backslash",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "hub.example.com\\a")]),
        true,
    );
    add(
        "read/location-skipped-empty-rest",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "")]),
        true,
    );
    add(
        "read/location-skipped-rest-of-65-bytes",
        locs,
        "licash",
        payload(
            main,
            ALICE,
            &[hub(0), location(0, 0, &format!("{}.com", "a".repeat(61)))],
        ),
        true,
    );
    add(
        "read/location-skipped-space-in-rest",
        locs,
        "licash",
        payload(
            main,
            ALICE,
            &[hub(0), location(0, 0, "hub.example.com/a b")],
        ),
        true,
    );
    add(
        "read/location-skipped-two-bytes-only",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), (3, vec![0])]),
        true,
    );
    add(
        "read/location-skipped-http-public-host",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 1, "hub.example.com")]),
        true,
    );
    add(
        "read/location-http-onion",
        locs,
        "licash",
        payload(
            main,
            ALICE,
            &[hub(0), location(0, 1, "hubxyzabcdefghij.onion")],
        ),
        true,
    );
    add(
        "read/location-skipped-single-label",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "intranet")]),
        true,
    );
    add(
        "read/location-skipped-dot-local",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "hub.local")]),
        true,
    );
    add(
        "read/location-skipped-loopback-address",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "127.0.0.1")]),
        true,
    );
    add(
        "read/location-skipped-unique-local-ipv6",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "[fd00::1]")]),
        true,
    );
    add(
        "read/location-public-ipv4",
        locs,
        "licash",
        payload(main, ALICE, &[hub(0), location(0, 0, "93.184.216.34")]),
        true,
    );
    add(
        "read/location-regtest-http-any-host",
        locs,
        "tlicash",
        payload(
            network_byte("regtest"),
            ALICE,
            &[hub(0), location(0, 1, "127.0.0.1:3000")],
        ),
        true,
    );
    for (name, section, text, ok) in cases {
        let payload = payload_of(&text);
        let parsed = text.parse::<LicashCode>();
        let output = match &parsed {
            Ok(code) => {
                let mut v = fields(code);
                v["valid"] = json!(true);
                v
            }
            Err(_) => valid(false),
        };
        assert_eq!(parsed.is_ok(), ok, "{name}");
        f.vector(
            &format!("code/{name}"),
            section,
            json!({ "payload": h(payload), "text": text }),
            output,
        );
    }

    let good = Spec {
        hubs: ids(2),
        ..Spec::new("bitcoin")
    }
    .code()
    .to_string();
    let bad_variant = text_of::<Bech32>("licash", Some(Fe32::Q), &payload(main, ALICE, &[]), false);
    let later_version =
        text_of::<Bech32m>("licash", Some(Fe32::P), &payload(main, ALICE, &[]), false);
    let dirty = text_of::<Bech32m>(
        "licash",
        Some(Fe32::Q),
        &payload(main, ALICE, &[hub(0)]),
        true,
    );
    let texts = [
        ("uppercase", good.to_uppercase(), true),
        ("refuse-mixed-case", mixed(&good), false),
        ("refuse-bad-checksum", flip_last(&good), false),
        ("refuse-bech32-not-bech32m", bad_variant, false),
        ("refuse-later-version-p", later_version, false),
        ("refuse-padding-bits-not-zero", dirty, false),
        ("refuse-empty", String::new(), false),
        ("refuse-no-separator", "licashqqqqqq".into(), false),
        (
            "refuse-text-past-1023-characters",
            format!("{good}{}", "q".repeat(1024)),
            false,
        ),
    ];
    for (name, text, ok) in texts {
        let parsed = text.parse::<LicashCode>();
        assert_eq!(parsed.is_ok(), ok, "{name}");
        let output = match parsed {
            Ok(code) => {
                let mut v = fields(&code);
                v["valid"] = json!(true);
                v
            }
            Err(_) => valid(false),
        };
        f.vector(
            &format!("code/read/{name}"),
            "What a reader MUST check",
            json!({ "text": text }),
            output,
        );
    }
}

fn plain_code() -> LicashCode {
    Spec {
        hubs: ids(1),
        ..Spec::new("bitcoin")
    }
    .code()
}

fn parsed(code: &PaymentCode) -> Value {
    let mut v = json!({ "valid": true });
    if let Some(a) = &code.address {
        v["address"] = json!(a.assume_checked_ref().to_string());
    }
    if let Some(a) = code.amount {
        v["amount_msat"] = dec(a.msat());
    }
    if let Some(s) = &code.silent {
        v["sp"] = json!(s.to_string());
    }
    if let Some(l) = &code.licash {
        v["code"] = json!(l.to_string());
    }
    if let Some(r) = &code.reference {
        v["reference"] = json!(r);
    }
    if let Some(m) = &code.memo {
        v["memo"] = json!(m);
    }
    v
}

fn read_uri(f: &mut File, name: &str, section: &str, uri: &str, ok: bool) {
    let result = uri.parse::<PaymentCode>();
    assert_eq!(result.is_ok(), ok, "{name}: {uri}");
    let output = match &result {
        Ok(code) => parsed(code),
        Err(_) => valid(false),
    };
    f.vector(name, section, json!({ "uri": uri }), output);
}

fn uris(f: &mut File) {
    let section = "The licash: URI";
    let code = plain_code();
    let text = code.to_string();
    type Params<'a> = (&'a str, Option<u64>, Option<&'a str>, Option<&'a str>);
    let cases: Vec<Params> = vec![
        ("bare", None, None, None),
        ("amount-500-sat", Some(500_000), None, None),
        ("amount-1500-msat", Some(1_500), None, None),
        ("amount-1-msat", Some(1), None, None),
        ("amount-zero", Some(0), None, None),
        (
            "amount-all-bitcoin",
            Some(2_100_000_000_000_000_000),
            None,
            None,
        ),
        ("reference", None, Some("order-8f3a"), None),
        ("memo", None, None, Some("Coffee & cake, 2x")),
        ("memo-non-ascii", None, None, Some("Café ☕ 100%")),
        ("memo-with-plus-and-star", None, None, Some("a+b*c-d._e")),
        (
            "amount-reference-memo",
            Some(21_000_000),
            Some("inv_42.a"),
            Some("Thanks, Bob"),
        ),
        ("amount-and-memo", Some(1_000), None, Some("Rent")),
        ("reference-and-memo", None, Some("a1"), Some("Rent")),
    ];
    for (name, amount, reference, memo) in cases {
        let uri = PaymentCode {
            address: None,
            amount: amount.map(Msat::from_msat),
            silent: None,
            licash: Some(code.clone()),
            reference: reference.map(str::to_string),
            memo: memo.map(str::to_string),
        };
        let text_out = uri.to_string();
        let qr = uri.qr();
        assert_eq!(text_out.parse::<PaymentCode>().unwrap(), uri);
        assert_eq!(qr.parse::<PaymentCode>().unwrap(), uri);
        let mut input = json!({ "code": text });
        if let Some(a) = amount {
            input["amount_msat"] = dec(a);
        }
        if let Some(r) = reference {
            input["reference"] = json!(r);
        }
        if let Some(m) = memo {
            input["memo"] = json!(m);
        }
        f.vector(
            &format!("uri/{name}"),
            section,
            input,
            json!({ "qr": qr, "uri": text_out }),
        );
    }

    let upper = text.to_uppercase();
    let reads: Vec<(&str, String, bool)> = vec![
        ("scheme-in-upper-case", format!("LICASH:{text}"), true),
        ("code-in-upper-case", format!("licash:{upper}"), true),
        ("whitespace-trimmed", format!("  licash:{text}\n"), true),
        (
            "keys-in-any-case",
            format!("licash:{text}?AMOUNT=2&Ref=ABC"),
            true,
        ),
        ("amount-zero", format!("licash:{text}?amount=0"), true),
        (
            "amount-three-decimals",
            format!("licash:{text}?amount=0.001"),
            true,
        ),
        (
            "amount-largest",
            format!("licash:{text}?amount=2100000000000000"),
            true,
        ),
        (
            "refuse-amount-past-all-bitcoin",
            format!("licash:{text}?amount=2100000000000001"),
            false,
        ),
        (
            "refuse-amount-with-a-very-long-whole-part",
            format!("licash:{text}?amount={}", "9".repeat(40)),
            false,
        ),
        (
            "refuse-amount-of-four-decimals",
            format!("licash:{text}?amount=1.0001"),
            false,
        ),
        (
            "refuse-amount-with-a-unit",
            format!("licash:{text}?amount=5sat"),
            false,
        ),
        (
            "refuse-amount-negative",
            format!("licash:{text}?amount=-1"),
            false,
        ),
        (
            "refuse-amount-twice",
            format!("licash:{text}?amount=1&amount=2"),
            false,
        ),
        (
            "refuse-amount-twice-in-two-cases",
            format!("licash:{text}?amount=1&AMOUNT=1"),
            false,
        ),
        (
            "refuse-ref-twice",
            format!("licash:{text}?ref=a&ref=a"),
            false,
        ),
        (
            "refuse-memo-twice",
            format!("licash:{text}?memo=a&memo=b"),
            false,
        ),
        (
            "refuse-req-parameter",
            format!("licash:{text}?req-pay=1"),
            false,
        ),
        (
            "refuse-req-parameter-in-upper-case",
            format!("licash:{text}?amount=1&REQ-X=1"),
            false,
        ),
        (
            "unknown-parameter-ignored",
            format!("licash:{text}?label=Shop&amount=3"),
            true,
        ),
        (
            "reference-lowercased",
            format!("licash:{text}?ref=Order-7.A_B"),
            true,
        ),
        (
            "refuse-reference-with-space",
            format!("licash:{text}?ref=a%20b"),
            false,
        ),
        (
            "refuse-reference-with-plus",
            format!("licash:{text}?ref=a+b"),
            false,
        ),
        (
            "refuse-reference-of-65-bytes",
            format!("licash:{text}?ref={}", "a".repeat(65)),
            false,
        ),
        (
            "reference-of-64-bytes",
            format!("licash:{text}?ref={}", "a".repeat(64)),
            true,
        ),
        (
            "refuse-empty-reference",
            format!("licash:{text}?ref="),
            false,
        ),
        (
            "memo-plus-is-a-space-and-runs-collapse",
            format!("licash:{text}?memo=%20a++b%0Ac+"),
            true,
        ),
        (
            "memo-invalid-utf8-is-replaced",
            format!("licash:{text}?memo=a%FFb"),
            true,
        ),
        (
            "refuse-memo-with-a-control-character",
            format!("licash:{text}?memo=a%07b"),
            false,
        ),
        (
            "refuse-memo-with-a-reordering-character",
            format!("licash:{text}?memo=a%E2%80%AEb"),
            false,
        ),
        (
            "empty-pairs-skipped-and-key-without-value",
            format!("licash:{text}?&&flag&amount=4&"),
            true,
        ),
        (
            "refuse-code-of-a-bitcoin-address",
            "licash:bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq".to_string(),
            false,
        ),
        (
            "qr-form-of-a-uri",
            PaymentCode {
                address: None,
                amount: Some(Msat::from_msat(500_000)),
                silent: None,
                licash: Some(code.clone()),
                reference: Some("order-8f3a".into()),
                memo: None,
            }
            .qr(),
            true,
        ),
    ];
    for (name, uri, ok) in reads {
        read_uri(f, &format!("uri/read/{name}"), section, &uri, ok);
    }
}

fn bitcoin_codes(f: &mut File) {
    let section = "Codes to pay on Bitcoin";
    let dir = tempfile::tempdir().unwrap();
    let main = wallet(dir.path(), ALICE, "bitcoin");
    let signet = wallet(dir.path(), ALICE, "signet");
    for (name, w, network) in [
        ("alice-bitcoin", &main, "bitcoin"),
        ("alice-signet", &signet, "signet"),
    ] {
        for silent in [true, false] {
            let code = w.onchain_code(silent).unwrap();
            let text = code.to_string();
            assert_eq!(text.parse::<PaymentCode>().unwrap(), code);
            let kind = if silent { "with-sp" } else { "address-only" };
            f.vector(
                &format!("bitcoin/onchain-code-{name}-{kind}"),
                section,
                json!({ "network": network, "seed": h(ALICE), "silent": silent }),
                json!({ "qr": code.qr(), "uri": text }),
            );
        }
    }
    let address = main
        .onchain_code(false)
        .unwrap()
        .address
        .unwrap()
        .assume_checked_ref()
        .to_string();
    let sp = main.silent_keys().address().to_string();
    let tsp = signet.silent_keys().address().to_string();
    let legacy = "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2";
    let cases: Vec<(&str, String, bool)> = vec![
        ("address-only", format!("bitcoin:{address}"), true),
        (
            "amount-500-sat",
            format!("bitcoin:{address}?amount=0.000005"),
            true,
        ),
        (
            "amount-one-bitcoin",
            format!("bitcoin:{address}?amount=1"),
            true,
        ),
        (
            "amount-eight-decimals",
            format!("bitcoin:{address}?amount=0.00000001"),
            true,
        ),
        (
            "amount-largest",
            format!("bitcoin:{address}?amount=21000000"),
            true,
        ),
        ("amount-zero", format!("bitcoin:{address}?amount=0"), true),
        ("silent-only", format!("bitcoin:?sp={sp}"), true),
        (
            "address-and-silent",
            format!("bitcoin:{address}?amount=0.5&sp={sp}"),
            true,
        ),
        (
            "keys-in-any-case-and-scheme",
            format!("BITCOIN:{address}?AMOUNT=0.5&SP={sp}"),
            true,
        ),
        (
            "legacy-address",
            format!("bitcoin:{legacy}?amount=0.1"),
            true,
        ),
        (
            "unknown-parameters-ignored",
            format!("bitcoin:{address}?label=a&message=b&ref=x&memo=y&licash=z"),
            true,
        ),
        ("bare-silent-address", sp.clone(), true),
        ("bare-silent-address-upper-case", sp.to_uppercase(), true),
        ("bare-address", address.clone(), true),
        ("bare-payment-code", plain_code().to_string(), true),
        (
            "refuse-amount-past-21-million",
            format!("bitcoin:{address}?amount=21000001"),
            false,
        ),
        (
            "refuse-amount-of-nine-decimals",
            format!("bitcoin:{address}?amount=0.000000001"),
            false,
        ),
        (
            "refuse-amount-negative",
            format!("bitcoin:{address}?amount=-1"),
            false,
        ),
        (
            "refuse-amount-twice",
            format!("bitcoin:{address}?amount=1&amount=1"),
            false,
        ),
        (
            "refuse-sp-twice",
            format!("bitcoin:?sp={sp}&sp={sp}"),
            false,
        ),
        (
            "refuse-req-parameter",
            format!("bitcoin:{address}?req-x=1"),
            false,
        ),
        (
            "refuse-nothing-to-pay",
            "bitcoin:?amount=1".to_string(),
            false,
        ),
        ("refuse-empty", "bitcoin:".to_string(), false),
        (
            "refuse-sp-that-is-not-an-address",
            format!("bitcoin:?sp={}", &sp[..sp.len() - 1]),
            false,
        ),
        (
            "refuse-bad-address",
            "bitcoin:bc1qnotanaddress".to_string(),
            false,
        ),
    ];
    for (name, uri, ok) in cases {
        read_uri(f, &format!("bitcoin/read/{name}"), section, &uri, ok);
    }

    let silent_texts = |version: Fe32, bytes: usize, hrp: &str| {
        let keys = main.silent_keys().address();
        let mut data = keys.scan.serialize().to_vec();
        data.extend(keys.spend.serialize());
        data.resize(bytes, 0x5a);
        text_of::<Bech32m>(hrp, Some(version), &data, false)
    };
    let silent_cases = [
        (
            "later-version-reads-the-first-66-bytes",
            silent_texts(Fe32::P, 70, "sp"),
            true,
        ),
        (
            "later-version-of-exactly-66-bytes",
            silent_texts(Fe32::Z, 66, "sp"),
            true,
        ),
        ("refuse-version-31", silent_texts(Fe32::L, 66, "sp"), false),
        (
            "refuse-version-0-of-67-bytes",
            silent_texts(Fe32::Q, 67, "sp"),
            false,
        ),
        (
            "refuse-later-version-of-65-bytes",
            silent_texts(Fe32::P, 65, "sp"),
            false,
        ),
    ];
    for (name, text, ok) in silent_cases {
        read_uri(
            f,
            &format!("bitcoin/read/silent-{name}"),
            section,
            &text,
            ok,
        );
    }

    let on = |f: &mut File, name: &str, uri: String, network: &str, ok: bool| {
        let code: PaymentCode = uri.parse().unwrap();
        assert_eq!(code.check(net(network)).is_ok(), ok, "{name}");
        f.vector(
            &format!("bitcoin/check/{name}"),
            section,
            json!({ "network": network, "uri": uri }),
            valid(ok),
        );
    };
    on(
        f,
        "address-on-its-network",
        format!("bitcoin:{address}"),
        "bitcoin",
        true,
    );
    on(
        f,
        "address-on-another-network",
        format!("bitcoin:{address}"),
        "signet",
        false,
    );
    on(
        f,
        "silent-address-on-its-network",
        format!("bitcoin:?sp={tsp}"),
        "signet",
        true,
    );
    on(
        f,
        "silent-address-on-another-network",
        format!("bitcoin:?sp={tsp}"),
        "bitcoin",
        false,
    );
    on(
        f,
        "silent-address-of-signet-on-regtest",
        format!("bitcoin:?sp={tsp}"),
        "regtest",
        true,
    );
    on(
        f,
        "payment-code-on-its-network",
        plain_code().to_string(),
        "bitcoin",
        true,
    );
    on(
        f,
        "payment-code-on-another-network",
        plain_code().to_string(),
        "signet",
        false,
    );
}

fn references_and_memos(f: &mut File) {
    let section = "References and memos";
    let references = [
        ("order-8f3a", true),
        ("ORDER-8F3A", true),
        ("a", true),
        ("a.b_c-d", true),
        (&"a".repeat(64), true),
        (&"a".repeat(65), false),
        ("", false),
        ("a b", false),
        ("a+b", false),
        ("a/b", false),
        ("é", false),
    ];
    for (n, (text, ok)) in references.into_iter().enumerate() {
        let result = payment_reference(text);
        assert_eq!(result.is_ok(), ok, "{text}");
        let output = match result {
            Ok(r) => json!({ "reference": r, "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("reference/{n:02}"),
            section,
            json!({ "text": text }),
            output,
        );
    }
    let memos = [
        ("plain", "Coffee".to_string(), true),
        ("keeps-its-case", "Rent For MAY".to_string(), true),
        (
            "runs-of-whitespace-become-one-space",
            "  a \t b\n\n c  ".to_string(),
            true,
        ),
        ("longest-of-100-characters", "a".repeat(100), true),
        ("refuse-101-characters", "a".repeat(101), false),
        ("longest-of-100-multibyte-characters", "é".repeat(100), true),
        ("refuse-101-multibyte-characters", "é".repeat(101), false),
        ("emoji", "Thanks \u{1f600}".to_string(), true),
        ("refuse-empty", String::new(), false),
        ("refuse-only-whitespace", " \t ".to_string(), false),
        ("refuse-control-character", "a\u{7}b".to_string(), false),
        ("refuse-escape", "a\u{1b}[31mb".to_string(), false),
        (
            "refuse-right-to-left-override",
            "a\u{202e}b".to_string(),
            false,
        ),
        ("refuse-left-to-right-mark", "a\u{200e}b".to_string(), false),
        ("refuse-arabic-letter-mark", "a\u{61c}b".to_string(), false),
        ("refuse-isolate", "a\u{2066}b".to_string(), false),
    ];
    for (name, text, ok) in memos {
        let result = payment_memo(&text);
        assert_eq!(result.is_ok(), ok, "{name}");
        let output = match result {
            Ok(m) => json!({ "memo": m, "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("memo/{name}"),
            section,
            json!({ "text": text }),
            output,
        );
    }
}

fn donations(f: &mut File) {
    let code = plain_code();
    let text = code.to_string();
    for (name, base) in [
        ("provider", "https://donate.example.com"),
        (
            "provider-with-a-trailing-slash",
            "https://donate.example.com/",
        ),
        ("provider-with-a-path", "https://example.com/swaps"),
    ] {
        let lnurl = code.lnurl(base).unwrap();
        let url = licash_api::swaps::donation_url(base, &text);
        let hrp = lnurl_pay_target(&lnurl, net("bitcoin")).unwrap();
        assert_eq!(hrp.0, url);
        assert!(lnurl.starts_with("LNURL1"));
        f.vector(
            &format!("lnurl/{name}"),
            "The LNURL",
            json!({ "base": base, "code": text }),
            json!({ "lnurl": lnurl, "url": url }),
        );
    }
    let long = |n: usize| format!("https://{}", "a".repeat(n));
    let longest = (0..2_000)
        .take_while(|&n| code.lnurl(&long(n)).is_ok())
        .last()
        .unwrap();
    let base = long(longest);
    let lnurl = code.lnurl(&base).unwrap();
    assert!(lnurl.len() <= 1_023);
    let url = licash_api::swaps::donation_url(&base, &text);
    assert_eq!(lnurl_pay_target(&lnurl, net("bitcoin")).unwrap().0, url);
    f.vector(
        "lnurl/longest-that-fits",
        "The LNURL",
        json!({ "base": base, "code": text }),
        json!({ "lnurl": lnurl, "url": url }),
    );
    let base = long(longest + 1);
    assert!(code.lnurl(&base).is_err());
    f.vector(
        "lnurl/refuse-too-long",
        "The LNURL",
        json!({ "base": base, "code": text }),
        valid(false),
    );
    let alice_code = Spec::new("bitcoin").code();
    for (name, code, domain) in [
        ("with-one-hub", code.clone(), "Donate.Example.COM"),
        ("address-only", alice_code, "pay.example.org:8080"),
        (
            "signet",
            Spec {
                hubs: ids(2),
                mailbox: Some(MAILBOX),
                ..Spec::new("signet")
            }
            .code(),
            "pay.example.org",
        ),
    ] {
        let name_of = donation_name(&code);
        let parsed: LicashCode = code.to_string().parse().unwrap();
        assert_eq!(donation_name(&parsed), name_of);
        let named = format!("{name_of}@{domain}");
        let target = lnurl_pay_target(&named, net("bitcoin")).unwrap();
        f.vector(
            &format!("lightning-address/{name}"),
            "The Lightning Address",
            json!({ "code": code.to_string(), "domain": domain }),
            json!({ "name": name_of, "url": target.0 }),
        );
    }

    let section = "Reading an LNURL or a Lightning Address";
    let url = "https://donate.example.com/v1/lnurlp/abcd";
    let enc = |hrp: &str, data: &[u8]| {
        let hrp = Hrp::parse(hrp).unwrap();
        bitcoin::bech32::encode::<Bech32>(hrp, data).unwrap()
    };
    let lnurl = enc("lnurl", url.as_bytes());
    let lnurl_m = {
        let hrp = Hrp::parse("lnurl").unwrap();
        bitcoin::bech32::encode::<Bech32m>(hrp, url.as_bytes()).unwrap()
    };
    let cases: Vec<(&str, String, &str)> = vec![
        ("lnurl", lnurl.clone(), "bitcoin"),
        ("lnurl-upper-case", lnurl.to_uppercase(), "bitcoin"),
        ("lnurl-bech32m", lnurl_m, "bitcoin"),
        (
            "lnurl-after-lightning",
            format!("lightning:{lnurl}"),
            "bitcoin",
        ),
        (
            "lnurl-after-lightning-in-upper-case",
            format!("LIGHTNING:{}", lnurl.to_uppercase()),
            "bitcoin",
        ),
        ("lnurl-trimmed", format!("  {lnurl}\n"), "bitcoin"),
        (
            "lnurl-of-a-url-with-a-port",
            enc("lnurl", b"https://h.example.com:8443/p"),
            "bitcoin",
        ),
        (
            "lnurlp-scheme",
            "lnurlp://pay.example.com/lnurlp/a".to_string(),
            "bitcoin",
        ),
        (
            "lnurlp-scheme-onion",
            "lnurlp://abcdefghij.onion/p".to_string(),
            "bitcoin",
        ),
        (
            "lnurlp-scheme-regtest",
            "lnurlp://localhost:3000/p".to_string(),
            "regtest",
        ),
        (
            "lnurlp-scheme-with-an-upper-case-host",
            "lnurlp://Pay.Example.COM:8443/p".to_string(),
            "bitcoin",
        ),
        (
            "lnurlp-scheme-with-a-backslash-names-the-host-asked",
            "lnurlp://evil.example\\@trusted.example/x".to_string(),
            "bitcoin",
        ),
        (
            "refuse-lnurlp-scheme-with-extra-slashes",
            "lnurlp:////pay.example.com/p".to_string(),
            "bitcoin",
        ),
        (
            "refuse-lnurlp-scheme-with-credentials",
            "lnurlp://trusted.example@evil.example/x".to_string(),
            "bitcoin",
        ),
        (
            "refuse-lnurlp-scheme-without-a-host",
            "lnurlp://".to_string(),
            "bitcoin",
        ),
        ("address", "Alice@Example.COM".to_string(), "bitcoin"),
        (
            "address-with-allowed-name-characters",
            "a.b_c-d+e@example.com".to_string(),
            "bitcoin",
        ),
        (
            "address-with-a-port",
            "alice@example.com:8443".to_string(),
            "bitcoin",
        ),
        (
            "address-onion",
            "alice@abcdefghij.onion".to_string(),
            "bitcoin",
        ),
        (
            "address-regtest-any-host",
            "alice@localhost:3000".to_string(),
            "regtest",
        ),
        (
            "refuse-address-host-without-a-dot",
            "alice@localhost".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-empty-name",
            "@example.com".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-name-with-a-space",
            "a b@example.com".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-name-with-a-slash",
            "a/b@example.com".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-domain-with-a-leading-dot",
            "alice@.example.com".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-domain-with-a-trailing-dot",
            "alice@example.com.".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-domain-with-a-path",
            "alice@example.com/x".to_string(),
            "bitcoin",
        ),
        (
            "refuse-address-domain-with-credentials",
            "alice@user@example.com".to_string(),
            "bitcoin",
        ),
        ("refuse-plain-text", "hello".to_string(), "bitcoin"),
        (
            "refuse-lnurl-bad-checksum",
            {
                let mut s = lnurl.clone();
                s.pop();
                s.push(if lnurl.ends_with('q') { 'p' } else { 'q' });
                s
            },
            "bitcoin",
        ),
        (
            "refuse-lnurl-mixed-case",
            format!("LNURL1{}", &lnurl[6..]),
            "bitcoin",
        ),
        (
            "refuse-lnurl-of-bytes-that-are-not-utf8",
            enc("lnurl", &[0xff, 0xfe, 0xfd]),
            "bitcoin",
        ),
        (
            "refuse-lnurl-of-a-url-without-a-host",
            enc("lnurl", b"https:///x"),
            "bitcoin",
        ),
        (
            "refuse-lnurl-of-a-url-with-credentials",
            enc("lnurl", b"https://trusted.example@evil.example/x"),
            "bitcoin",
        ),
        (
            "lnurl-of-a-url-with-a-backslash-names-the-host-asked",
            enc("lnurl", b"https://evil.example\\@trusted.example/x"),
            "bitcoin",
        ),
        (
            "refuse-lnurl-of-a-text-without-a-scheme",
            enc("lnurl", b"example.com/x"),
            "bitcoin",
        ),
    ];
    for (name, text, network) in cases {
        let target = lnurl_pay_target(&text, net(network));
        let output = match &target {
            Some((url, who)) => json!({ "named": who, "url": url, "valid": true }),
            None => valid(false),
        };
        assert_eq!(
            target.is_some(),
            !name.starts_with("refuse"),
            "{name}: {text}"
        );
        if let Some((url, who)) = &target {
            let parsed = url::Url::parse(url).unwrap();
            let host = parsed.host_str().unwrap();
            let shown = who.rsplit('@').next().unwrap();
            assert!(
                shown.eq_ignore_ascii_case(host) || shown.starts_with(&format!("{host}:")),
                "{name}: {who} is not {host}"
            );
        }
        f.vector(
            &format!("lnurl/read/{name}"),
            section,
            json!({ "network": network, "text": text }),
            output,
        );
    }
}

struct Notes {
    one: BearerNote,
    two: BearerNote,
    groups: BearerNote,
    onion: BearerNote,
    regtest: BearerNote,
}

fn ephemeral(secret: [u8; 32]) -> Ephemeral {
    Ephemeral::from_scalar(ScalarBytes(secret).to_scalar().unwrap()).unwrap()
}

/// A note paid to the throwaway address of `BEARER_SEED`, its issuance kept
/// across rewrites, as the entry of a bearer note.
fn entry(
    f: &mut File,
    name: &str,
    secret: [u8; 32],
    position: usize,
    amount: u64,
    seal: Option<Scalar>,
) -> BearerEntry {
    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let keyset = keys.keyset();
    let d = ephemeral(secret)
        .derive(
            &address(BEARER_SEED),
            Msat::from_msat(amount),
            Branch::Pay,
            position,
        )
        .unwrap();
    let issuance = position as u32;
    let kept = f
        .kept(name, "note")
        .and_then(|b| Note::from_bytes(keyset, &b).ok())
        .filter(|n| {
            n.message() == d.message()
                && n.amount() == d.amount()
                && n.blinding() == &d.blinding()
                && n.ctx() == &CTX
                && n.index() == issuance
                && matches!(n.issued(), Issued::Sealed { .. }) == seal.is_some()
        });
    let note = kept.unwrap_or_else(|| {
        let c = d.commitment(keyset);
        let issued = match seal {
            None => keys.value().issue(&CTX, issuance, &c).unwrap(),
            Some(t) => keys.value().seal(&CTX, issuance, &c, &t).unwrap().open(&t),
        };
        Note::new(keyset, d.opening(), CTX, issuance, issued).unwrap()
    });
    let tail = note.to_compact_bytes();
    f.vector(
        name,
        "The bytes of a bearer note",
        json!({ "keyset": h(keyset.to_bytes()), "note": h(note.to_bytes()) }),
        json!({ "compact": h(&tail), "valid": true }),
    );
    BearerEntry {
        index: index(Branch::Pay, position).unwrap(),
        amount: Msat::from_msat(amount),
        tail,
    }
}

fn group(secret: [u8; 32], proposal: u8, entries: Vec<BearerEntry>) -> BearerGroup {
    BearerGroup {
        proposal: ProposalId::from_bytes([proposal; 32]),
        ephemeral: ephemeral(secret).public(),
        entries,
    }
}

fn bearer_input(note: &BearerNote) -> Value {
    json!({
        "groups": note.groups().iter().map(|g| json!({
            "ephemeral": h(g.ephemeral.0),
            "notes": g.entries.iter().map(|e| json!({
                "amount": dec(e.amount.msat()), "index": e.index, "tail": h(&e.tail),
            })).collect::<Vec<_>>(),
            "proposal": h(g.proposal.as_bytes()),
        })).collect::<Vec<_>>(),
        "hub_id": h(note.hub().0),
        "keyset": h(note.keyset()),
        "network": note.network().name(),
        "seed": h(note.seed()),
        "url": note.url(),
    })
}

fn bearer_notes(f: &mut File) -> Notes {
    let keys = IssuerKeys::from_seed(&seed_a(), 0);
    let keyset = keys.keyset();
    let a = entry(f, "bearer/issuance-plain-a", EPHEMERAL_1, 0, 21_000, None);
    let b = entry(
        f,
        "bearer/issuance-sealed-b",
        EPHEMERAL_1,
        1,
        4_000,
        Some(Scalar::from(9u64)),
    );
    let c = entry(
        f,
        "bearer/issuance-plain-c",
        EPHEMERAL_2,
        2,
        1_000_000,
        None,
    );
    let hub = hub_id(BOB);
    let make = |network: &str, url: &str, groups: Vec<BearerGroup>| {
        BearerNote::new(net(network), BEARER_SEED, url, hub, *keyset.id(), groups).unwrap()
    };
    let g1 = group(EPHEMERAL_1, 0x91, vec![a.clone()]);
    let notes = Notes {
        one: make("bitcoin", HUB_URL, vec![g1.clone()]),
        two: make(
            "bitcoin",
            HUB_URL,
            vec![group(EPHEMERAL_1, 0x91, vec![a.clone(), b])],
        ),
        groups: make(
            "signet",
            HUB_URL,
            vec![g1.clone(), group(EPHEMERAL_2, 0x92, vec![c])],
        ),
        onion: make(
            "bitcoin",
            "http://hubxyzabcdefghij.onion/v1",
            vec![g1.clone()],
        ),
        regtest: make("regtest", "http://localhost:3000", vec![g1]),
    };
    for (name, note) in [
        ("one-note", &notes.one),
        ("two-notes-one-group", &notes.two),
        ("two-groups-signet", &notes.groups),
        ("onion-http", &notes.onion),
        ("regtest-localhost", &notes.regtest),
    ] {
        let bytes = note.to_bytes();
        let text = note.to_string();
        let upper = text.to_uppercase();
        let verified = note.notes(keyset).unwrap();
        assert_eq!(
            verified.len(),
            note.groups().iter().map(|g| g.entries.len()).sum::<usize>()
        );
        assert_eq!(BearerNote::from_bytes(&bytes).unwrap(), *note);
        assert_eq!(text.parse::<BearerNote>().unwrap(), *note);
        assert_eq!(upper.parse::<BearerNote>().unwrap(), *note);
        let frames = note.qr_frames().unwrap();
        assert_eq!(frames.len() == 1, upper.len() <= 600);
        f.vector(
            &format!("bearer/{name}"),
            "The text of a bearer note",
            bearer_input(note),
            json!({
                "amount": dec(note.amount().msat()),
                "bytes": h(&bytes),
                "id": h(note.id()),
                "length": bytes.len(),
                "static_qr": frames.len() == 1,
                "text": text,
            }),
        );
    }
    let id = tagged_hash("licash/bearer/id", &[&BEARER_SEED]);
    assert_eq!(notes.one.id(), id);
    f.vector(
        "bearer/identifier",
        "The identifier",
        json!({ "seed": h(BEARER_SEED) }),
        json!({ "id": h(notes.one.id()) }),
    );
    notes
}

fn run(frames: &[String]) -> Option<(usize, BearerNote)> {
    let mut reader = BearerReader::new();
    for (n, frame) in frames.iter().enumerate() {
        match reader.read(frame) {
            BearerRead::Complete(note) => return Some((n + 1, note)),
            BearerRead::NotAFrame | BearerRead::Invalid(_) | BearerRead::Progress { .. } => {}
        }
    }
    None
}

fn bearer_frames(f: &mut File, notes: &Notes) {
    let section = "The QR form of a bearer note";
    let small: Vec<u8> = (0..20).collect();
    let sizes = [
        ("small-one-part", small, 150),
        ("one-note-150", notes.one.to_bytes(), 150),
        ("one-note-100", notes.one.to_bytes(), 100),
        ("two-notes-150", notes.two.to_bytes(), 150),
    ];
    let mut sets = Vec::new();
    for (name, data, fragment) in sizes {
        let frames = frames::encode(UR_TYPE, &data, fragment).unwrap();
        let mut reader = FrameReader::new(UR_TYPE);
        let mut done = None;
        for frame in &frames {
            if let Read::Complete(bytes) = reader.read(frame) {
                done = Some(bytes);
                break;
            }
        }
        assert_eq!(done.as_deref(), Some(&data[..]));
        f.vector(
            &format!("frames/{name}"),
            section,
            json!({ "data": h(&data), "fragment": fragment, "type": UR_TYPE }),
            json!({ "count": frames.len(), "frames": frames }),
        );
        sets.push((name, frames));
    }
    assert_eq!(sets[0].1.len(), 1);
    assert_eq!(notes.one.qr_frames().unwrap(), sets[1].1);

    let frames = sets[3].1.clone();
    let chunks = frames.len() / 2;
    let input = |list: &[String]| json!({ "frames": list, "type": UR_TYPE });
    let read = |f: &mut File, name: &str, list: Vec<String>, expect: bool| {
        let got = run(&list);
        assert_eq!(got.is_some(), expect, "{name}");
        let output = match got {
            Some((consumed, note)) => {
                assert_eq!(note, notes.two);
                json!({ "bytes": h(note.to_bytes()), "consumed": consumed, "valid": true })
            }
            None => valid(false),
        };
        f.vector(
            &format!("frames/read/{name}"),
            section,
            input(&list),
            output,
        );
    };
    read(f, "in-order", frames[..chunks].to_vec(), true);
    let mut reversed = frames[..chunks].to_vec();
    reversed.reverse();
    read(f, "out-of-order", reversed, true);
    let mixed_in = frames[1..].to_vec();
    read(f, "a-chunk-made-up-by-mixed-parts", mixed_in, true);
    let mut repeated = vec![frames[0].clone(), frames[0].clone()];
    let mut damaged = frames[1].clone();
    let at = damaged.len() / 2;
    let replacement = if damaged.as_bytes()[at] == b'A' {
        "E"
    } else {
        "A"
    };
    damaged.replace_range(at..at + 1, replacement);
    repeated.push(damaged);
    repeated.extend(frames[1..chunks].iter().cloned());
    read(f, "repeated-and-damaged-parts-ignored", repeated, true);
    read(
        f,
        "refuse-a-chunk-missing",
        frames[1..chunks].to_vec(),
        false,
    );
    let other = frames::encode("licash-other", &notes.two.to_bytes(), 150).unwrap();
    read(f, "refuse-another-type", other, false);
    let refused = frames::encode(UR_TYPE, &[2; 30], 150).unwrap();
    read(f, "refuse-bytes-that-are-no-bearer-note", refused, false);
}

fn bearer_refusals(f: &mut File, notes: &Notes) {
    let bytes_section = "The bytes of a bearer note";
    let text_section = "The text of a bearer note";
    let one = notes.one.to_bytes();
    let two = notes.two.to_bytes();
    let groups = notes.groups.to_bytes();
    let with = |base: &[u8], at: usize, replacement: &[u8]| {
        let mut b = base.to_vec();
        b[at..at + replacement.len()].copy_from_slice(replacement);
        b
    };
    let not_on_curve = [&[2u8][..], &[0; 31], &[5]].concat();
    let rest = HUB_URL.len() - "https://".len();
    let local = [&one[..51], &[9], b"localhost", &one[52 + rest..]].concat();
    let second_entry = 180 + notes.one.groups()[0].entries[0].tail.len();
    let second_group = 166 + 14 + notes.one.groups()[0].entries[0].tail.len();
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("version-0", with(&one, 0, &[0])),
        ("version-1", with(&one, 0, &[1])),
        ("version-3", with(&one, 0, &[3])),
        ("network-unassigned-2", with(&one, 1, &[2])),
        ("network-9", with(&one, 1, &[9])),
        ("truncated", one[..one.len() - 1].to_vec()),
        ("truncated-in-the-header", one[..40].to_vec()),
        ("trailing-byte", [&one[..], &[0]].concat()),
        ("scheme-2", with(&one, 50, &[2])),
        ("rest-not-utf8", with(&one, 52, &[0xff])),
        ("rest-empty", [&one[..51], &[0], &one[52 + rest..]].concat()),
        ("url-a-location-could-not-write", local),
        ("no-group", with(&one, 99, &[0])),
        ("group-with-no-note", with(&one, 165, &[0])),
        ("ephemeral-identity", with(&one, 132, &[0; 33])),
        ("ephemeral-not-on-the-curve", with(&one, 132, &not_on_curve)),
        ("amount-zero", with(&one, 170, &[0; 8])),
        ("past-5000-bytes", [&one[..], &[0; 5000]].concat()),
        (
            "same-index-twice-in-a-group",
            with(&two, second_entry, &two[166..170]),
        ),
        (
            "same-proposal-twice",
            with(&groups, second_group, &groups[100..132]),
        ),
        (
            "sum-past-u64",
            with(&with(&two, 170, &[0xff; 8]), second_entry + 4, &[0xff; 8]),
        ),
    ];
    for (name, bytes) in refused {
        assert!(BearerNote::from_bytes(&bytes).is_err(), "{name}");
        f.vector(
            &format!("bearer/refuse/{name}"),
            bytes_section,
            json!({ "bytes": h(bytes) }),
            valid(false),
        );
    }

    let text = notes.one.to_string();
    let body = text.strip_prefix("licash:").unwrap().to_string();
    let hrp = "licashbearer";
    let dirty = text_of::<Long>(hrp, None, &one, true);
    assert_ne!(dirty, body);
    let accepted = [
        ("upper-case", text.to_uppercase()),
        ("without-the-scheme", body.clone()),
        ("scheme-in-upper-case", format!("LICASH:{body}")),
        ("whitespace-trimmed", format!(" {text}\n")),
    ];
    for (name, text) in accepted {
        let note: BearerNote = text.parse().unwrap();
        assert_eq!(note, notes.one);
        f.vector(
            &format!("bearer/text/{name}"),
            text_section,
            json!({ "text": text }),
            json!({ "id": h(note.id()), "valid": true }),
        );
    }
    let refused_texts: Vec<(&str, String)> = vec![
        (
            "wrong-prefix",
            format!(
                "licash:{}",
                text_of::<Long>("licashbearex", None, &one, false)
            ),
        ),
        (
            "prefix-of-a-drop",
            format!(
                "licash:{}",
                text_of::<Long>("licashdrop", None, &one, false)
            ),
        ),
        (
            "prefix-of-another-network",
            format!(
                "licash:{}",
                text_of::<Long>("tlicashbearer", None, &one, false)
            ),
        ),
        ("padding-bits-not-zero", format!("licash:{dirty}")),
        ("bad-checksum", flip_last(&text)),
        ("mixed-case", mixed(&text)),
        (
            "bech32-not-bech32m",
            format!("licash:{}", text_of::<Bech32>(hrp, None, &one, false)),
        ),
        ("empty", String::new()),
        ("scheme-only", "licash:".to_string()),
        (
            "bytes-with-a-trailing-byte",
            format!(
                "licash:{}",
                text_of::<Long>(hrp, None, &[&one[..], &[0]].concat(), false)
            ),
        ),
    ];
    for (name, text) in refused_texts {
        assert!(text.parse::<BearerNote>().is_err(), "{name}");
        f.vector(
            &format!("bearer/text/refuse-{name}"),
            text_section,
            json!({ "text": text }),
            valid(false),
        );
    }
    let ur = frames::encode(UR_TYPE, &[1; 10], 150).unwrap();
    assert!(ur[0].parse::<BearerNote>().is_err());
}

fn drop_bytes(network: &str, secret: &[u8], relays: &[(u8, &str)]) -> Vec<u8> {
    let mut bytes = vec![1, net(network).tag()];
    bytes.extend(secret);
    bytes.push(relays.len() as u8);
    for (scheme, rest) in relays {
        bytes.extend([*scheme, rest.len() as u8]);
        bytes.extend(rest.as_bytes());
    }
    bytes
}

fn bearer_drops(f: &mut File, notes: &Notes) {
    let bytes_section = "The bytes of a drop";
    let text_section = "The text of a drop";
    let relay = "wss://relay.example.com";
    let cases: Vec<(&str, &BearerNote, Vec<&str>)> = vec![
        ("one-relay", &notes.one, vec![relay]),
        (
            "two-relays",
            &notes.one,
            vec![relay, "wss://relay2.example.net/nostr"],
        ),
        (
            "trailing-slash-dropped",
            &notes.one,
            vec!["wss://relay.example.com/"],
        ),
        ("onion-over-ws", &notes.one, vec!["ws://abcdefghij.onion"]),
        (
            "onion-after-public",
            &notes.one,
            vec!["ws://abcdefghij.onion", relay],
        ),
        (
            "three-relays-two-written",
            &notes.one,
            vec![relay, "wss://b.example.net", "wss://c.example.net"],
        ),
        (
            "same-relay-twice",
            &notes.one,
            vec![relay, "wss://relay.example.com/"],
        ),
        (
            "unwritable-relays-skipped",
            &notes.one,
            vec![
                "ws://relay.example.com",
                "wss://localhost",
                "wss://10.0.0.1",
                "wss://relay.example.com:7777/x",
            ],
        ),
        (
            "rest-of-64-bytes",
            &notes.one,
            vec!["wss://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.com"],
        ),
        ("signet", &notes.groups, vec![relay]),
        (
            "regtest-any-relay",
            &notes.regtest,
            vec!["ws://localhost:7777"],
        ),
    ];
    let mut base = None;
    for (name, note, relays) in cases {
        let owned: Vec<String> = relays.iter().map(|r| r.to_string()).collect();
        let drop = BearerDrop::new(note, &owned).unwrap();
        let bytes = drop.to_bytes();
        let text = drop.to_string();
        assert_eq!(text.parse::<BearerDrop>().unwrap(), drop);
        assert_eq!(BearerDrop::from_bytes(&bytes).unwrap(), drop);
        assert_eq!(text.to_uppercase().parse::<BearerDrop>().unwrap(), drop);
        let secret = tagged_hash("licash/bearer/drop", &[note.seed()]);
        assert_eq!(bytes[2..18], secret[..16]);
        let mailbox = tagged_hash("licash/bearer/drop/mailbox", &[&secret[..16]]);
        assert_eq!(drop.mailbox_secret(), mailbox);
        assert_eq!(
            licash_wallet::bearer_drop::drop_mailbox_secret(note),
            mailbox
        );
        if name == "two-relays" {
            base = Some((bytes.clone(), text.clone()));
        }
        f.vector(
            &format!("drop/{name}"),
            bytes_section,
            json!({ "network": note.network().name(), "relays": relays, "seed": h(note.seed()) }),
            json!({
                "bytes": h(&bytes), "mailbox_secret": h(drop.mailbox_secret()),
                "relays": drop.relays(), "secret": h(&bytes[2..18]), "text": text,
            }),
        );
    }
    let nowhere = [
        ("no-relay-given", vec![]),
        (
            "none-can-be-written",
            vec![
                "ws://relay.example.com",
                "wss://10.0.0.1",
                "https://relay.example.com",
            ],
        ),
        (
            "rest-of-65-bytes",
            vec!["wss://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.com"],
        ),
        ("rest-with-a-query", vec!["wss://relay.example.com/?a=b"]),
    ];
    for (name, relays) in nowhere {
        let owned: Vec<String> = relays.iter().map(|r| r.to_string()).collect();
        assert!(BearerDrop::new(&notes.one, &owned).is_err(), "{name}");
        f.vector(
            &format!("drop/refuse-to-write/{name}"),
            bytes_section,
            json!({ "network": "bitcoin", "relays": relays, "seed": h(BEARER_SEED) }),
            valid(false),
        );
    }

    let (bytes, text) = base.unwrap();
    let secret = bytes[2..18].to_vec();
    let with = |at: usize, replacement: &[u8]| {
        let mut b = bytes.clone();
        b[at..at + replacement.len()].copy_from_slice(replacement);
        b
    };
    let r = |scheme: u8, rest: &'static str| (scheme, rest);
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("version-0", with(0, &[0])),
        ("version-2", with(0, &[2])),
        ("network-9", with(1, &[9])),
        ("network-unassigned-2", with(1, &[2])),
        ("no-relay", with(18, &[0])),
        ("three-relays", with(18, &[3])),
        ("scheme-2", with(19, &[2])),
        ("truncated", bytes[..bytes.len() - 1].to_vec()),
        ("trailing-byte", [&bytes[..], &[0]].concat()),
        (
            "same-relay-twice",
            drop_bytes(
                "bitcoin",
                &secret,
                &[r(0, "relay.example.com"), r(0, "relay.example.com")],
            ),
        ),
        (
            "rest-ends-in-a-slash",
            drop_bytes("bitcoin", &secret, &[r(0, "relay.example.com/")]),
        ),
        (
            "rest-starts-with-a-slash",
            drop_bytes("bitcoin", &secret, &[r(0, "/relay.example.com")]),
        ),
        (
            "rest-starts-with-a-colon",
            drop_bytes("bitcoin", &secret, &[r(0, ":7777")]),
        ),
        ("rest-empty", drop_bytes("bitcoin", &secret, &[r(0, "")])),
        (
            "rest-with-a-query",
            drop_bytes("bitcoin", &secret, &[r(0, "relay.example.com/?a")]),
        ),
        (
            "rest-with-a-space",
            drop_bytes("bitcoin", &secret, &[r(0, "relay.example.com/a b")]),
        ),
        (
            "rest-with-credentials",
            drop_bytes("bitcoin", &secret, &[r(0, "u@relay.example.com")]),
        ),
        (
            "rest-of-65-bytes",
            drop_bytes(
                "bitcoin",
                &secret,
                &[r(
                    0,
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.com",
                )],
            ),
        ),
        (
            "ws-of-a-public-host",
            drop_bytes("bitcoin", &secret, &[r(1, "relay.example.com")]),
        ),
        (
            "wss-of-localhost",
            drop_bytes("bitcoin", &secret, &[r(0, "localhost")]),
        ),
        (
            "wss-of-a-private-address",
            drop_bytes("bitcoin", &secret, &[r(0, "192.168.1.5")]),
        ),
        (
            "rest-not-utf8",
            drop_bytes("bitcoin", &secret, &[(0, "\u{7f}")])
                .iter()
                .copied()
                .take(21)
                .chain([0xff])
                .collect(),
        ),
    ];
    for (name, bytes) in refused {
        assert!(BearerDrop::from_bytes(&bytes).is_err(), "{name}");
        f.vector(
            &format!("drop/refuse/{name}"),
            bytes_section,
            json!({ "bytes": h(bytes) }),
            valid(false),
        );
    }
    let accepted = [
        (
            "ws-of-an-onion-service",
            drop_bytes("bitcoin", &secret, &[r(1, "abcdefghij.onion")]),
        ),
        (
            "ws-of-localhost-on-regtest",
            drop_bytes("regtest", &secret, &[r(1, "localhost:7777")]),
        ),
    ];
    for (name, bytes) in accepted {
        let drop = BearerDrop::from_bytes(&bytes).unwrap();
        f.vector(
            &format!("drop/read/{name}"),
            bytes_section,
            json!({ "bytes": h(&bytes) }),
            json!({ "relays": drop.relays(), "valid": true }),
        );
    }

    let body = text.strip_prefix("licash:").unwrap().to_string();
    let hrp = "licashdrop";
    let dirty = text_of::<Bech32m>(hrp, None, &bytes, true);
    assert_ne!(dirty, body);
    for (name, text) in [
        ("upper-case", text.to_uppercase()),
        ("without-the-scheme", body.clone()),
        ("scheme-in-upper-case", format!("LICASH:{body}")),
    ] {
        assert!(text.parse::<BearerDrop>().is_ok(), "{name}");
        f.vector(
            &format!("drop/text/{name}"),
            text_section,
            json!({ "text": text }),
            json!({ "bytes": h(&bytes), "valid": true }),
        );
    }
    let refused_texts: Vec<(&str, String)> = vec![
        (
            "wrong-prefix",
            format!(
                "licash:{}",
                text_of::<Bech32m>("licashdroq", None, &bytes, false)
            ),
        ),
        (
            "prefix-of-a-bearer-note",
            format!(
                "licash:{}",
                text_of::<Bech32m>("licashbearer", None, &bytes, false)
            ),
        ),
        (
            "prefix-of-another-network",
            format!(
                "licash:{}",
                text_of::<Bech32m>("tlicashdrop", None, &bytes, false)
            ),
        ),
        ("padding-bits-not-zero", format!("licash:{dirty}")),
        ("bad-checksum", flip_last(&text)),
        ("mixed-case", mixed(&text)),
        (
            "bech32-not-bech32m",
            format!("licash:{}", text_of::<Bech32>(hrp, None, &bytes, false)),
        ),
        ("empty", String::new()),
    ];
    for (name, text) in refused_texts {
        assert!(text.parse::<BearerDrop>().is_err(), "{name}");
        f.vector(
            &format!("drop/text/refuse-{name}"),
            text_section,
            json!({ "text": text }),
            valid(false),
        );
    }

    let drop: BearerDrop = text.parse().unwrap();
    let section = "Leaving and collecting";
    let other_seed = BearerNote::new(
        net("bitcoin"),
        [0x45; 32],
        HUB_URL,
        notes.one.hub(),
        *notes.one.keyset(),
        notes.one.groups().to_vec(),
    )
    .unwrap();
    let one_text = notes.one.to_string();
    let opens: Vec<(&str, Vec<String>, bool)> = vec![
        (
            "finds-the-note-among-other-texts",
            vec![
                "hello".into(),
                text.clone(),
                other_seed.to_string(),
                one_text.clone(),
            ],
            true,
        ),
        ("note-in-upper-case", vec![one_text.to_uppercase()], true),
        (
            "refuse-a-note-of-another-seed",
            vec![other_seed.to_string()],
            false,
        ),
        (
            "refuse-a-note-of-another-network",
            vec![notes.groups.to_string()],
            false,
        ),
        ("refuse-nothing-opened", vec![], false),
        (
            "refuse-texts-that-are-no-notes",
            vec!["hello".into(), text.clone()],
            false,
        ),
    ];
    for (name, contents, ok) in opens {
        let opened = drop.open(&contents);
        assert_eq!(opened.is_ok(), ok, "{name}");
        let output = match opened {
            Ok(note) => json!({ "note": note.to_string(), "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("drop/open/{name}"),
            section,
            json!({ "contents": contents, "drop": text }),
            output,
        );
    }
}
