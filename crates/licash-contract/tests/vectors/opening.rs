//! `08-opening.json`: chapter 08, `docs/spec/08-opening.md`, the parts
//! `crates/licash-contract` defines. The hub's routes and bodies are in
//! `08-opening-hub.json`.

use crate::harness::File;
use hex::encode as h;
use licash::{
    base::{ChainTerms, Fees, GraphTerms, Limits, Recipe},
    chain::Checkpoint,
    crypto::{generator_mul, Point},
    note::IssuerKeys,
    spend::{funded_root, ChainProfile, FundedOutput},
    Msat,
};
use licash_contract::{
    graph::purse,
    keys::{HolderKeys, HubKeys},
    opening::{Bounds, Ceilings, Floors, Quote, Trust, MAX_EXTRA_WORK, WEEK},
    reserve,
    wire::{
        Choose, CloseOffer, Consent, Envelope, Funded, FundedNotes, Instance, Kind, Open, Reader,
        Wanted, Writer, OWN_KEY_BYTES,
    },
    MAX_INSTANCES,
};
use lichen_babe::Suite;
use lichen_btc::bitcoin::{
    absolute,
    consensus::serialize,
    hashes::{sha256, Hash},
    transaction, Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid, Witness,
};
use serde_json::{json, Value};
use std::collections::HashMap;

const ALICE: [u8; 32] = [1; 32];
const OPENING_ID: [u8; 32] = [9; 32];
const HUB_SECRET: [u8; 32] = [3; 32];

fn hub_seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

const PROFILES: [(&str, ChainProfile); 4] = [
    ("regtest", ChainProfile::Core30DefaultRegtest),
    ("signet", ChainProfile::Core30Signet),
    ("mainnet", ChainProfile::Core30Mainnet),
    ("mutinynet", ChainProfile::Mutinynet),
];

fn profile(name: &str) -> ChainProfile {
    PROFILES.iter().find(|p| p.0 == name).unwrap().1
}

fn quote_on(name: &str, id: u32) -> Quote {
    let floors = Floors::of(profile(name));
    let free = licash::recovery::reserve_free(id);
    Quote {
        keyset: IssuerKeys::from_seed(&hub_seed(), 0).keyset().clone(),
        cap: 131_071,
        graph: GraphTerms {
            id,
            unit_sats: 1,
            bits: 17,
            low_bits: 9,
            deposit_units: 12,
            close_height: 0,
            reserve_alice: if free { 0 } else { 34_700 },
            reserve_hub: 100_000,
            to_self_delay: floors.to_self_delay,
            commit_fee: 1_000,
            presign_fee: 1_000,
            dust: 330,
            delta: 6,
            delta_prime: 6,
            deadline_margin: 2,
            request_height: 0,
            response_window: 0,
            publication_window: floors.publication_window,
            contest_window: floors.contest_window,
            assert_window: 48,
            challenge_window: floors.challenge_window,
            answer_window: 12,
        },
        recipe: Recipe {
            graph_version: licash::base::GRAPH_VERSION,
            program: [0; 32],
            setup: [0; 32],
            instances: 4,
            kept: 2,
        },
        chain: ChainTerms {
            checkpoint: Checkpoint::genesis(profile(name)).unwrap(),
            funding_depth: floors.funding_depth,
            work_depth: floors.work_depth,
            max_headers: 344,
        },
        limits: Limits {
            max_transaction_bytes: 100_000,
            max_publication_bytes: 64_000,
            max_authorizations: 128,
            max_source_inputs: 128,
        },
        fees: Fees {
            max_rate_sat_per_kvb: 10_000,
            opening_fee_quote: 10_000,
        },
    }
}

fn quote_bytes(q: &Quote) -> Vec<u8> {
    let mut w = Writer::default();
    w.quote(q);
    w.0
}

fn quote_input(q: &Quote) -> Value {
    let g = &q.graph;
    json!({
        "keyset": h(q.keyset.to_bytes()), "cap": q.cap, "id": g.id,
        "unit_sats": dec(g.unit_sats), "bits": g.bits, "low_bits": g.low_bits,
        "deposit_units": g.deposit_units, "close_height": g.close_height,
        "reserve_alice": dec(g.reserve_alice), "reserve_hub": dec(g.reserve_hub),
        "to_self_delay": g.to_self_delay, "commit_fee": dec(g.commit_fee),
        "presign_fee": dec(g.presign_fee), "dust": dec(g.dust), "delta": g.delta,
        "delta_prime": g.delta_prime, "deadline_margin": g.deadline_margin,
        "request_height": g.request_height, "response_window": g.response_window,
        "publication_window": g.publication_window, "contest_window": g.contest_window,
        "assert_window": g.assert_window, "challenge_window": g.challenge_window,
        "answer_window": g.answer_window, "graph_version": q.recipe.graph_version,
        "program": h(q.recipe.program), "setup": h(q.recipe.setup),
        "instances": q.recipe.instances, "kept": q.recipe.kept,
        "checkpoint": h(q.chain.checkpoint.to_bytes()),
        "funding_depth": q.chain.funding_depth, "work_depth": q.chain.work_depth,
        "max_headers": q.chain.max_headers,
        "max_transaction_bytes": q.limits.max_transaction_bytes,
        "max_publication_bytes": q.limits.max_publication_bytes,
        "max_authorizations": q.limits.max_authorizations,
        "max_source_inputs": q.limits.max_source_inputs,
        "max_rate_sat_per_kvb": dec(q.fees.max_rate_sat_per_kvb),
        "opening_fee_quote": dec(q.fees.opening_fee_quote),
    })
}

fn envelope(kind: Kind, body: &[u8]) -> Envelope {
    Envelope {
        kind,
        id: [5; 32],
        body: body.to_vec(),
    }
}

fn envelopes(f: &mut File) {
    let section = "The envelope";
    let kinds = [
        (1, Kind::Open),
        (2, Kind::Terms),
        (3, Kind::Commit),
        (4, Kind::Choose),
        (5, Kind::Opened),
        (6, Kind::Instance),
        (7, Kind::Offer),
        (8, Kind::Consent),
        (9, Kind::Signed),
        (10, Kind::Funded),
    ];
    for (n, kind) in kinds {
        assert_eq!(kind as u8, n);
        let e = envelope(kind, &[0xaa, 0xbb, 0xcc]);
        let bytes = e.to_bytes_for(17);
        assert_eq!(Kind::peek(&bytes), Some(kind));
        f.vector(
            &format!("envelope/kind-{n}"),
            section,
            json!({ "kind": n, "id": h(e.id), "body": h(&e.body), "graph": 17 }),
            json!({ "bytes": h(&bytes), "version": 3 }),
        );
    }
    for graph in [0u32, 16, 17, 18, 21] {
        let e = envelope(Kind::Funded, &[]);
        let bytes = e.to_bytes_for(graph);
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        assert_eq!(version, licash_contract::wire::version_of(graph));
        f.vector(
            &format!("envelope/graph-{graph}"),
            section,
            json!({ "kind": 10, "id": h(e.id), "body": "", "graph": graph }),
            json!({ "bytes": h(&bytes), "version": version }),
        );
    }

    let body = [1u8, 2, 3];
    let v3 = envelope(Kind::Choose, &body).to_bytes_for(17);
    let v4 = envelope(Kind::Choose, &body).to_bytes_for(18);
    let read = |f: &mut File, name: &str, bytes: &[u8], graph: Option<u32>, ok: bool| {
        let got = match graph {
            Some(g) => Envelope::from_bytes_for(bytes, g),
            None => Envelope::from_bytes(bytes),
        };
        assert_eq!(got.is_ok(), ok, "{name}");
        let mut input = json!({ "bytes": h(bytes) });
        if let Some(g) = graph {
            input["graph"] = json!(g);
        }
        let output = match got {
            Ok(e) => json!({
                "body": h(&e.body), "id": h(e.id), "kind": e.kind as u8,
                "valid": true, "version": u16::from_be_bytes([bytes[4], bytes[5]]),
            }),
            Err(_) => valid(false),
        };
        f.vector(&format!("envelope/read-{name}"), section, input, output);
    };
    read(f, "v3-unknown-graph", &v3, None, true);
    read(f, "v4-unknown-graph", &v4, None, true);
    read(f, "v3-graph-17", &v3, Some(17), true);
    read(f, "v4-graph-18", &v4, Some(18), true);
    read(f, "v3-graph-18", &v3, Some(18), false);
    read(f, "v4-graph-17", &v4, Some(17), false);
    let patched = |at: usize, to: u8| {
        let mut b = v3.clone();
        b[at] = to;
        b
    };
    read(f, "wrong-magic", &patched(0, b'X'), None, false);
    read(f, "version-2", &patched(5, 2), None, false);
    read(f, "version-5", &patched(5, 5), None, false);
    read(f, "kind-0", &patched(6, 0), None, false);
    read(f, "kind-11", &patched(6, 11), None, false);
    read(f, "truncated-body", &v3[..v3.len() - 1], None, false);
    read(f, "truncated-header", &v3[..6], None, false);
    read(
        f,
        "trailing-byte",
        &[v3.as_slice(), &[0]].concat(),
        None,
        false,
    );
    let mut long = v3.clone();
    long[39..43].copy_from_slice(&u32::MAX.to_be_bytes());
    read(f, "body-length-past-message", &long, None, false);
}

fn quotes(f: &mut File) {
    let section = "The Offer";
    let regtest = quote_on("regtest", 21);
    let bytes = quote_bytes(&regtest);
    let checkpoint = regtest.chain.checkpoint.to_bytes();
    assert_eq!(bytes.len(), 422 + checkpoint.len());
    let read = Reader(&bytes).quote().unwrap();
    assert_eq!(quote_bytes(&read), bytes);
    f.vector(
        "quote/regtest",
        section,
        quote_input(&regtest),
        json!({ "bytes": h(&bytes), "length": bytes.len() }),
    );

    let mut filled = quote_on("regtest", 17);
    filled.graph.close_height = 1_000;
    filled.graph.request_height = 400;
    filled.graph.response_window = 24;
    filled.recipe.program = Trust::mock().program_for(17);
    filled.recipe.setup = Trust::mock().setup;
    let bytes = quote_bytes(&filled);
    assert_eq!(Reader(&bytes).quote().unwrap().graph.close_height, 1_000);
    f.vector(
        "quote/graph-17-filled",
        section,
        quote_input(&filled),
        json!({ "bytes": h(&bytes), "length": bytes.len() }),
    );

    let signet = quote_on("signet", 21);
    let bytes = quote_bytes(&signet);
    f.vector(
        "quote/signet",
        section,
        quote_input(&signet),
        json!({ "bytes": h(&bytes), "length": bytes.len() }),
    );

    let good = quote_bytes(&regtest);
    let mut bad_keyset = good.clone();
    bad_keyset[..4].copy_from_slice(&205u32.to_be_bytes());
    let mut bad_checkpoint = good.clone();
    let at = good.len() - 44 - checkpoint.len() - 4;
    bad_checkpoint[at..at + 4].copy_from_slice(&(checkpoint.len() as u32 - 1).to_be_bytes());
    for (name, bytes) in [
        ("truncated", good[..good.len() - 1].to_vec()),
        ("truncated-checkpoint", good[..good.len() - 40].to_vec()),
        ("keyset-length", bad_keyset),
        ("checkpoint-length", bad_checkpoint),
        ("empty", Vec::new()),
    ] {
        assert!(Reader(&bytes).quote().is_err(), "{name}");
        f.vector(
            &format!("quote/read-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
    f.vector(
        "quote/read",
        section,
        json!({ "bytes": h(&good) }),
        json!({ "cap": regtest.cap, "id": regtest.graph.id, "valid": true }),
    );
}

fn check(f: &mut File, name: &str, on: &str, q: &Quote, change: &str, refused: Option<&str>) {
    let got = q.check(profile(on));
    match (&got, refused) {
        (Ok(()), None) => {}
        (Err(e), Some(why)) => assert!(e.to_string().contains(why), "{name}: {e}"),
        _ => panic!("{name}: {got:?}"),
    }
    f.vector(
        &format!("check/{name}"),
        "What the holder checks before opening",
        json!({ "change": change, "profile": on, "quote": h(quote_bytes(q)) }),
        valid(got.is_ok()),
    );
}

fn holder_checks(f: &mut File) {
    let section = "What the holder checks before opening";
    for (name, p) in PROFILES {
        let floors = Floors::of(p);
        f.vector(
            &format!("floors/{name}"),
            section,
            json!({ "profile": name }),
            json!({
                "challenge_window": floors.challenge_window,
                "contest_window": floors.contest_window,
                "forced_close_rate": dec(floors.reserve_rate),
                "funding_depth": floors.funding_depth,
                "publication_window": floors.publication_window,
                "to_self_delay": floors.to_self_delay,
                "work_depth": floors.work_depth,
            }),
        );
        let ceilings = Ceilings::of(p);
        f.vector(
            &format!("ceilings/{name}"),
            section,
            json!({ "profile": name }),
            json!({ "assert_window": ceilings.assert_window, "window": ceilings.window }),
        );
    }
    f.vector(
        "limits/windows",
        "Limits",
        json!({}),
        json!({
            "max_extra_work": MAX_EXTRA_WORK, "max_instances": MAX_INSTANCES, "week": WEEK,
        }),
    );

    let base = quote_on("regtest", 21);
    check(f, "regtest", "regtest", &base, "none", None);
    check(f, "signet", "signet", &quote_on("signet", 21), "none", None);
    check(
        f,
        "mainnet",
        "mainnet",
        &quote_on("mainnet", 21),
        "none",
        None,
    );
    check(
        f,
        "mutinynet",
        "mutinynet",
        &quote_on("mutinynet", 21),
        "none",
        None,
    );

    type Edit = fn(&mut Quote);
    let floors: [(&str, &str, &str, Edit); 6] = [
        (
            "challenge-window-5",
            "challenge_window = 5",
            "challenge window below floor",
            |q| q.graph.challenge_window = 5,
        ),
        (
            "contest-window-5",
            "contest_window = 5",
            "contest window below floor",
            |q| q.graph.contest_window = 5,
        ),
        (
            "publication-window-5",
            "publication_window = 5",
            "publication window below floor",
            |q| q.graph.publication_window = 5,
        ),
        (
            "to-self-delay-5",
            "to_self_delay = 5",
            "funding delay below floor",
            |q| q.graph.to_self_delay = 5,
        ),
        (
            "funding-depth-0",
            "funding_depth = 0",
            "funding depth below floor",
            |q| q.chain.funding_depth = 0,
        ),
        (
            "work-depth-0",
            "work_depth = 0",
            "work depth below floor",
            |q| q.chain.work_depth = 0,
        ),
    ];
    for (name, change, why, edit) in floors {
        let mut q = base.clone();
        edit(&mut q);
        check(f, name, "regtest", &q, change, Some(why));
    }
    let mut at_floor = base.clone();
    (
        at_floor.graph.challenge_window,
        at_floor.graph.contest_window,
        at_floor.graph.publication_window,
    ) = (6, 6, 6);
    check(
        f,
        "regtest-at-floors",
        "regtest",
        &at_floor,
        "windows at their floors",
        None,
    );
    let mut low_mainnet = quote_on("mainnet", 21);
    low_mainnet.chain.funding_depth = 3;
    check(
        f,
        "mainnet-funding-depth-3",
        "mainnet",
        &low_mainnet,
        "funding_depth = 3",
        Some("funding depth below floor"),
    );

    let ceilings: [(&str, &str, Edit); 8] = [
        ("response-window", "response_window = 1009", |q| {
            q.graph.response_window = 1_009
        }),
        ("publication-window", "publication_window = 1009", |q| {
            q.graph.publication_window = 1_009
        }),
        ("contest-window", "contest_window = 1009", |q| {
            q.graph.contest_window = 1_009
        }),
        ("challenge-window", "challenge_window = 1009", |q| {
            q.graph.challenge_window = 1_009
        }),
        ("answer-window", "answer_window = 1009", |q| {
            q.graph.answer_window = 1_009
        }),
        ("to-self-delay", "to_self_delay = 1009", |q| {
            q.graph.to_self_delay = 1_009
        }),
        ("delta", "delta = 1009", |q| q.graph.delta = 1_009),
        ("delta-prime", "delta_prime = 1009", |q| {
            q.graph.delta_prime = 1_009
        }),
    ];
    for (name, change, edit) in ceilings {
        let mut q = base.clone();
        edit(&mut q);
        check(
            f,
            &format!("{name}-1009"),
            "regtest",
            &q,
            change,
            Some("longer than 1008 at most"),
        );
    }
    let mut week = base.clone();
    (
        week.graph.response_window,
        week.graph.delta,
        week.graph.answer_window,
    ) = (1_008, 1_008, 1_008);
    check(
        f,
        "windows-1008",
        "regtest",
        &week,
        "response_window, delta and answer_window = 1008",
        None,
    );
    for (name, on, window, why) in [
        ("assert-window-1153", "regtest", 1_153, None),
        (
            "assert-window-1154",
            "regtest",
            1_154,
            Some("assert window"),
        ),
        ("mutinynet-assert-window-20310", "mutinynet", 20_310, None),
        (
            "mutinynet-assert-window-20311",
            "mutinynet",
            20_311,
            Some("assert window"),
        ),
    ] {
        let mut q = quote_on(on, 21);
        q.graph.assert_window = window;
        check(f, name, on, &q, &format!("assert_window = {window}"), why);
    }
    for (name, instances, why) in [
        ("instances-128", 128, None),
        ("instances-129", 129, Some("too many garbled instances")),
    ] {
        let mut q = base.clone();
        q.recipe.instances = instances;
        check(
            f,
            name,
            "regtest",
            &q,
            &format!("instances = {instances}"),
            why,
        );
    }
    let mut reserve = base.clone();
    reserve.graph.id = 18;
    reserve.graph.reserve_alice = 1;
    check(
        f,
        "graph-18-reserve",
        "regtest",
        &reserve,
        "id = 18, reserve_alice = 1",
        Some("which has none"),
    );
    for (name, reserve_alice, why) in [
        ("mainnet-graph-17-reserve-34700", 34_700, None),
        (
            "mainnet-graph-17-reserve-20000",
            20_000,
            Some("her reserve affords a forced close"),
        ),
    ] {
        let mut q = quote_on("mainnet", 17);
        q.graph.reserve_alice = reserve_alice;
        check(
            f,
            name,
            "mainnet",
            &q,
            &format!("id = 17, reserve_alice = {reserve_alice}"),
            why,
        );
    }
    let mut regtest_small = quote_on("regtest", 17);
    regtest_small.graph.reserve_alice = 1_000;
    check(
        f,
        "regtest-graph-17-reserve-1000",
        "regtest",
        &regtest_small,
        "id = 17, reserve_alice = 1000: no rate floor on regtest",
        None,
    );

    let trust = Trust::mock();
    f.vector(
        "trust/mock",
        section,
        json!({ "graph": 21 }),
        json!({
            "mock": trust.mock, "program": h(trust.program_for(21)), "setup": h(trust.setup),
        }),
    );

    for (name, lock, window, close, tip, wanted_window, ok) in [
        ("ok", 400u32, 2u16, 1_000u32, 700u32, 2u16, true),
        ("lock-at-most", 300, 2, 1_000, 700, 2, true),
        ("lock-one-more", 299, 2, 1_000, 700, 2, false),
        ("tip-past-close", 0, 2, 1_000, 1_100, 2, true),
        ("window-one-less", 400, 12, 1_000, 700, 11, false),
        ("window-at-least", 400, 12, 1_000, 700, 12, true),
    ] {
        let bounds = Bounds {
            lock,
            response_window: window,
        };
        let wanted = Wanted {
            request_height: 0,
            close_height: close,
            response_window: wanted_window,
        };
        assert_eq!(bounds.check(&wanted, tip).is_ok(), ok, "{name}");
        f.vector(
            &format!("bounds/{name}"),
            "Open",
            json!({
                "bounds_lock": lock, "bounds_response_window": window, "close_height": close,
                "response_window": wanted_window, "tip": tip,
            }),
            valid(ok),
        );
    }
}

fn forced_close(f: &mut File) {
    let section = "The forced-close affordability rule";
    for (name, id, reserve_alice, reserve_hub, bits, low_bits) in [
        ("graph-17-34700", 17u32, 34_700u64, 100_000u64, 17u8, 9u8),
        ("graph-16-34700", 16, 34_700, 100_000, 17, 9),
        ("reserve-below-dust", 17, 300, 100_000, 17, 9),
        ("purse-below-dust", 17, 600, 100_000, 17, 9),
        ("purse-hub-half", 17, 90_000, 20_000, 17, 9),
        ("bits-31", 17, 34_700, 100_000, 31, 9),
        ("bits-below-low-bits", 17, 34_700, 100_000, 8, 9),
    ] {
        let mut q = quote_on("regtest", id);
        q.graph.reserve_alice = reserve_alice;
        q.graph.reserve_hub = reserve_hub;
        q.graph.bits = bits;
        q.graph.low_bits = low_bits;
        let g = &q.graph;
        let budget_purse = purse(
            Amount::from_sat(reserve_alice),
            Amount::from_sat(reserve_hub),
            Amount::from_sat(g.dust),
        );
        let affordable = reserve::affordable_rate_at_most(g);
        let vsize = reserve::forced_close_vsize(g, 64);
        assert_eq!(
            vsize,
            2_160 + 680 + 102 * 64 + reserve::terminal_vsize(g),
            "{name}"
        );
        f.vector(
            &format!("reserve/{name}"),
            section,
            json!({
                "bits": bits, "dust": dec(g.dust), "id": id, "low_bits": low_bits,
                "reserve_alice": dec(reserve_alice), "reserve_hub": dec(reserve_hub),
            }),
            json!({
                "affordable": dec(affordable),
                "purse": budget_purse.map_or(Value::Null, |a| dec(a.to_sat())),
                "terminal": reserve::terminal_vsize(g),
                "vsize": vsize,
            }),
        );
    }
}

fn holder_open() -> Open {
    let keys = HolderKeys::derive(&ALICE, &OPENING_ID);
    let party = keys.party.public();
    let coin = TxOut {
        value: Amount::from_sat(100_000),
        script_pubkey: ScriptBuf::from_bytes(
            [&[0x51, 0x20][..], &party.payment.serialize()].concat(),
        ),
    };
    Open {
        party,
        claim_key: keys.claim_key(),
        deposit: OutPoint {
            txid: Txid::from_byte_array([4; 32]),
            vout: 1,
        },
        coin,
        wanted: Wanted {
            request_height: 400,
            close_height: 1_000,
            response_window: 24,
        },
        mock: true,
        request_keys: keys.public().request_keys().unwrap().digest(),
        funded: FundedNotes {
            ephemeral: Point::from_projective(&generator_mul(&3u64.into())),
            outputs: vec![
                funded_output(4, Msat::sats(5)),
                funded_output(8, Msat::sats(7)),
            ],
        },
        close: CloseOffer {
            script: ScriptBuf::new(),
            fee: 0,
        },
        setup: None,
    }
}

fn funded_output(secret: u64, amount: Msat) -> FundedOutput {
    FundedOutput::new(
        Point::from_projective(&generator_mul(&secret.into())),
        amount,
    )
    .unwrap()
}

fn own_key() -> std::sync::Arc<lichen_babe::sp1::Key> {
    let mut bytes = sp1_verifier::GROTH16_VK_BYTES.to_vec();
    let first = bytes[292..324].to_vec();
    bytes.copy_within(324..356, 292);
    bytes[324..356].copy_from_slice(&first);
    std::sync::Arc::new(lichen_babe::sp1::Key::from_verified_setup(Suite::Bn254, &bytes).unwrap())
}

fn open_input(o: &Open) -> Value {
    json!({
        "claim_key": h(o.claim_key.serialize()),
        "close_fee": dec(o.close.fee),
        "close_height": o.wanted.close_height,
        "close_script": h(o.close.script.as_bytes()),
        "coin": h(serialize(&o.coin)),
        "delayed": h(o.party.delayed.serialize()),
        "deposit": h(serialize(&o.deposit)),
        "ephemeral": h(o.funded.ephemeral.0),
        "funded": o.funded.outputs.iter().map(|out| {
            json!({ "C": h(out.commitment().0), "amount": dec(out.amount().msat()) })
        }).collect::<Vec<_>>(),
        "funding": h(o.party.funding.serialize()),
        "mock": o.mock,
        "payment": h(o.party.payment.serialize()),
        "payout_spk": h(o.party.payout_spk.as_bytes()),
        "request_height": o.wanted.request_height,
        "request_keys": h(o.request_keys),
        "response_window": o.wanted.response_window,
        "setup": o.setup.as_ref().map_or(Value::Null, |k| json!(h(k.bytes()))),
    })
}

fn opens(f: &mut File) {
    let section = "Open";
    let open = holder_open();
    let bytes = open.encode();
    assert_eq!(Open::decode(&bytes, Suite::Bn254).unwrap(), open);
    f.vector(
        "open/mock",
        section,
        open_input(&open),
        json!({ "bytes": h(&bytes), "length": bytes.len() }),
    );

    let own = Open {
        mock: false,
        setup: Some(own_key()),
        ..holder_open()
    };
    let own_bytes = own.encode();
    assert_eq!(own_bytes.len(), bytes.len() + OWN_KEY_BYTES);
    assert_eq!(Open::decode(&own_bytes, Suite::Bn254).unwrap(), own);
    f.vector(
        "open/own-setup",
        section,
        open_input(&own),
        json!({
            "bytes": h(&own_bytes), "length": own_bytes.len(),
            "setup_digest": h(own.setup.as_ref().unwrap().digest()),
        }),
    );

    let keys = HolderKeys::derive(&ALICE, &OPENING_ID);
    let public = keys.public();
    let request_keys = public.request_keys().unwrap();
    let digits: Vec<u8> = public
        .b_key
        .digits
        .iter()
        .chain(&public.e_key.digits)
        .flatten()
        .copied()
        .collect();
    assert_eq!(
        request_keys.digest(),
        licash::crypto::tagged_hash("licash/hp/request-keys", &[&digits])
    );
    assert_eq!(public.b_key.digits.len(), 10);
    assert_eq!(public.e_key.digits.len(), 67);
    f.vector(
        "open/request-keys",
        section,
        json!({ "opening_id": h(OPENING_ID), "wallet_seed": h(ALICE) }),
        json!({
            "b_key_hashes": public.b_key.digits.len(),
            "e_key_hashes": public.e_key.digits.len(),
            "request_keys": h(request_keys.digest()),
        }),
    );

    let tail = |o: &Open| 4 + o.close.script.len() + 8;
    let n = open.funded.outputs.len();
    let outputs_at = bytes.len() - tail(&open) - 41 * n;
    let ephemeral_at = outputs_at - 4 - 33;
    let mock_at = ephemeral_at - 32 - 1;
    let patched = |at: usize, with: &[u8]| {
        let mut b = bytes.clone();
        b[at..at + with.len()].copy_from_slice(with);
        b
    };
    let mut no_funded = holder_open();
    no_funded.funded.outputs.clear();
    let under_mock = Open {
        mock: true,
        ..own.clone()
    };
    let sp1 = [bytes.as_slice(), &sp1_verifier::GROTH16_VK_BYTES[..]].concat();
    let mut non_point = [0u8; 33];
    non_point[0] = 5;
    let refused: Vec<(&str, Vec<u8>)> = vec![
        ("mock-2", patched(mock_at, &[2])),
        ("ephemeral-not-a-point", patched(ephemeral_at, &non_point)),
        ("no-funded-outputs", no_funded.encode()),
        ("funded-identity", patched(outputs_at, &[0; 33])),
        (
            "funded-amount-2-48",
            patched(outputs_at + 33, &(1u64 << 48).to_be_bytes()),
        ),
        ("trailing-byte", [bytes.as_slice(), &[0]].concat()),
        (
            "trailing-491-bytes",
            [bytes.as_slice(), &own.setup.as_ref().unwrap().bytes()[1..]].concat(),
        ),
        ("truncated", bytes[..bytes.len() - 1].to_vec()),
        ("own-setup-under-mock", under_mock.encode()),
        ("own-setup-is-sp1-public", sp1),
        ("own-setup-cut", own_bytes[..own_bytes.len() - 1].to_vec()),
        ("own-setup-one-more", [own_bytes.as_slice(), &[0]].concat()),
    ];
    for (name, bytes) in refused {
        assert!(Open::decode(&bytes, Suite::Bn254).is_err(), "{name}");
        f.vector(
            &format!("open/read-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }

    let outputs = &open.funded.outputs;
    for (name, list) in [("one", &outputs[..1]), ("two", &outputs[..])] {
        let root = funded_root(list).unwrap();
        f.vector(
            &format!("funded-root/{name}"),
            section,
            json!({ "funded": list.iter().map(|out| {
                json!({ "C": h(out.commitment().0), "amount": dec(out.amount().msat()) })
            }).collect::<Vec<_>>() }),
            json!({ "funded_root": h(root) }),
        );
    }
    assert!(funded_root(&[]).is_err());
    f.vector(
        "funded-root/none",
        section,
        json!({ "funded": [] }),
        valid(false),
    );
    for (name, amount) in [
        ("amount-2-48-1", (1u64 << 48) - 1),
        ("amount-2-48", 1 << 48),
    ] {
        let made = FundedOutput::new(
            Point::from_projective(&generator_mul(&4u64.into())),
            Msat::from_msat(amount),
        );
        f.vector(
            &format!("funded-output/{name}"),
            section,
            json!({ "C": h(Point::from_projective(&generator_mul(&4u64.into())).0), "amount": dec(amount) }),
            match made {
                Ok(out) => json!({ "bytes": h(out.to_bytes()), "valid": true }),
                Err(_) => valid(false),
            },
        );
    }
}

fn setups(f: &mut File) {
    let section = "How a setup is named";
    let vk = sp1_verifier::GROTH16_VK_BYTES.to_vec();
    let root = *sp1_verifier::VK_ROOT_BYTES;
    assert_eq!(vk.len(), OWN_KEY_BYTES);
    assert_eq!(
        h(root),
        "002f850ee998974d6cc00e50cd0814b098c05bfade466d28573240d057f25352"
    );
    let named = |vk: &[u8]| sha256::Hash::hash(&[vk, &root[..]].concat()).to_byte_array();
    assert_eq!(lichen_babe::sp1::setup_digest(), named(&vk));
    f.vector(
        "setup/sp1-public",
        section,
        json!({ "root": h(root), "vk": h(&vk) }),
        json!({ "digest": h(lichen_babe::sp1::setup_digest()), "valid": true }),
    );
    let own = own_key();
    assert_eq!(own.digest(), named(own.bytes()));
    f.vector(
        "setup/own",
        section,
        json!({ "root": h(root), "vk": h(own.bytes()) }),
        json!({ "digest": h(own.digest()), "valid": true }),
    );

    let swapped = |a: usize, b: usize, len: usize| {
        let mut bytes = vk.clone();
        let first = bytes[a..a + len].to_vec();
        bytes.copy_within(b..b + len, a);
        bytes[b..b + len].copy_from_slice(&first);
        bytes
    };
    let mut tail = vk.clone();
    tail[491] = 1;
    let mut identity = vk.clone();
    identity[292..324].copy_from_slice(&[[0x40u8].as_slice(), &[0; 31]].concat());
    let mut off_curve = vk.clone();
    off_curve[1] ^= 1;
    let refused = [
        ("length-491", vk[..491].to_vec()),
        ("length-493", [vk.as_slice(), &[0]].concat()),
        ("commitments", tail),
        ("beta-in-g1-is-not-beta", swapped(0, 32, 32)),
        ("input-point-identity", identity),
        ("point-off-the-curve", off_curve),
    ];
    for (name, bytes) in refused {
        assert!(
            lichen_babe::sp1::Key::from_verified_setup(Suite::Bn254, &bytes).is_err(),
            "{name}"
        );
        f.vector(
            &format!("setup/read-{name}"),
            section,
            json!({ "vk": h(&bytes) }),
            valid(false),
        );
    }
}

fn messages(f: &mut File) {
    let choose = Choose { kept: vec![2, 4] };
    f.vector(
        "choose/two-of-four",
        "Choose",
        json!({ "kept": [2, 4] }),
        json!({ "bytes": h(choose.encode()) }),
    );
    for (name, bytes) in [
        ("truncated", choose.encode()[..11].to_vec()),
        ("trailing-byte", [choose.encode(), vec![0]].concat()),
        ("count-past-message", 100u32.to_be_bytes().to_vec()),
    ] {
        assert!(Choose::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("choose/read-{name}"),
            "Choose",
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }

    let instance = Instance {
        i: 3,
        bytes: vec![0xde, 0xad, 0xbe, 0xef, 0x01],
    };
    f.vector(
        "instance/three",
        "Instance",
        json!({ "bytes": h(&instance.bytes), "i": instance.i }),
        json!({ "bytes": h(instance.encode()) }),
    );
    let good = instance.encode();
    for (name, bytes) in [
        ("truncated", good[..good.len() - 1].to_vec()),
        ("trailing-byte", [good.clone(), vec![0]].concat()),
    ] {
        assert!(Instance::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("instance/read-{name}"),
            "Instance",
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }

    let sig = |n: u8| vec![n; 64];
    let sigs: HashMap<String, Vec<u8>> = [("a", 1u8), ("b", 2), ("\u{e9}", 3)]
        .into_iter()
        .map(|(k, n)| (k.to_string(), sig(n)))
        .collect();
    let entries = |list: &[(&str, u8)]| {
        list.iter()
            .map(|(k, n)| json!({ "name": k, "sig": h(sig(*n)) }))
            .collect::<Vec<_>>()
    };
    let list = [("a", 1u8), ("b", 2), ("\u{e9}", 3)];
    for (name, sighash_type, extra) in [
        ("sighash-default", "default", vec![]),
        ("sighash-all", "all", vec![1u8]),
    ] {
        let deposit_sig = [vec![0x5a; 64], extra].concat();
        let consent = Consent {
            sigs: sigs.clone(),
            deposit: Witness::from_slice(std::slice::from_ref(&deposit_sig)),
        };
        let bytes = consent.encode();
        assert_eq!(Consent::decode(&bytes).unwrap(), consent);
        f.vector(
            &format!("consent/{name}"),
            "Consent",
            json!({
                "deposit_signature": h(&deposit_sig), "sighash_type": sighash_type,
                "sigs": entries(&list),
            }),
            json!({
                "bytes": h(&bytes),
                "deposit_witness": h(serialize(&consent.deposit)),
            }),
        );
    }
    let witness = serialize(&Witness::from_slice(&[vec![0x5a; 64]]));
    let manual = |names: &[(&str, u8)]| {
        let mut w = Writer::default();
        w.count(names.len());
        for (name, n) in names {
            w.blob(name.as_bytes());
            w.blob(&sig(*n));
        }
        w.blob(&witness);
        w.0
    };
    assert_eq!(
        Consent::decode(&manual(&[("a", 1), ("b", 2)]))
            .unwrap()
            .sigs
            .len(),
        2
    );
    let sorted = manual(&[("a", 1), ("b", 2)]);
    for (name, bytes) in [
        ("unordered-names", manual(&[("b", 2), ("a", 1)])),
        ("duplicate-name", manual(&[("a", 1), ("a", 2)])),
        ("unordered-multibyte", manual(&[("\u{e9}", 3), ("z", 1)])),
        ("truncated", sorted[..sorted.len() - 1].to_vec()),
        ("trailing-byte", [sorted.clone(), vec![0]].concat()),
    ] {
        assert!(Consent::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("consent/read-{name}"),
            "Consent",
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }

    let tx = Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: Txid::from_byte_array([4; 32]),
                vout: 1,
            },
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::from_slice(&[vec![7u8; 64]]),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(100_000),
            script_pubkey: ScriptBuf::from_bytes([&[0x51, 0x20][..], &[6; 32]].concat()),
        }],
    };
    let funded = Funded {
        funding: tx.clone(),
    };
    let bytes = funded.encode();
    assert_eq!(Funded::decode(&bytes).unwrap(), funded);
    f.vector(
        "funded/signed-input",
        "Funded",
        json!({ "tx": h(serialize(&tx)) }),
        json!({ "bytes": h(&bytes), "txid": tx.compute_txid().to_string() }),
    );
    for (name, bytes) in [
        ("trailing-byte", [bytes.clone(), vec![0]].concat()),
        ("truncated", bytes[..bytes.len() - 1].to_vec()),
        ("not-a-transaction", {
            let mut w = Writer::default();
            w.blob(&[1, 2, 3]);
            w.0
        }),
    ] {
        assert!(Funded::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("funded/read-{name}"),
            "Funded",
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
}

fn key_sizes(f: &mut File) {
    let public = HolderKeys::derive(&ALICE, &OPENING_ID).public();
    let mut w = Writer::default();
    w.holder_pub(&public);
    f.vector(
        "keys/holder-pub",
        "Commit",
        json!({ "opening_id": h(OPENING_ID), "wallet_seed": h(ALICE) }),
        json!({ "b_key": 212, "e_key": 1352, "length": w.0.len() }),
    );
    assert_eq!(w.0.len(), 212 + 1_352);
    for graph in [17u32, 18] {
        let public = HubKeys::for_graph(&HUB_SECRET, graph).public();
        let mut w = Writer::default();
        w.hub_pub(&public);
        f.vector(
            &format!("keys/hub-pub-graph-{graph}"),
            "Terms",
            json!({ "graph": graph, "hub_secret": h(HUB_SECRET) }),
            json!({
                "length": w.0.len(),
                "pi1": if graph == 17 { "lamport" } else { "winternitz" },
            }),
        );
        assert_eq!(
            w.0.len(),
            212 + if graph == 17 { 20_324 } else { 2_632 } + 4 + 254 * 4 * 32
        );
    }
}

#[test]
fn opening() {
    let mut f = File::new("08-opening", "08-opening.md");
    envelopes(&mut f);
    quotes(&mut f);
    holder_checks(&mut f);
    forced_close(&mut f);
    opens(&mut f);
    setups(&mut f);
    messages(&mut f);
    key_sizes(&mut f);
    f.check();
}
