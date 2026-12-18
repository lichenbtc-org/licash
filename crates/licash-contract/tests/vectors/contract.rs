//! `07-contract.json`: chapter 07, `docs/spec/07-contract.md`.

use crate::harness::File;
use hex::encode as h;
use k256::Scalar;
use licash::{
    base::{
        Base, ChainTerms, Close, Fees, GraphTerms, Limits, Parts, Recipe, GRAPH_VERSION,
        MAX_BASE_BYTES, MIN_AUTHORIZATIONS,
    },
    chain::Checkpoint,
    crypto::{generator_mul, tagged_hash, Point},
    note::IssuerKeys,
    recovery::{self, Format},
    spend::{funded_root, ChainProfile, FundedOutput},
    Msat,
};
use licash_contract::{
    dispute::{add_fee, envelope_tree, fee_script, link_child, sign_fee_input, ANCHOR_VOUT},
    graph::{self, build, draft_hmsg, HubPi1, HubProves, FUNDING_VOUT, PURSE_VOUT, SLOT},
    keys::{HolderKeys, HubKeys, DERIVATION},
    opening::Trust,
    wire,
};
use licash_statement::{envelope_script, script_digit, SLOT_VOUT};
use lichen_btc::bitcoin::{
    consensus::encode::serialize,
    hashes::Hash,
    key::Keypair,
    secp256k1::{schnorr, Message, SECP256K1},
    sighash::{Prevouts, SighashCache, TapSighashType},
    taproot::{LeafVersion, TapLeafHash},
    Amount, FeeRate, OutPoint, ScriptBuf, Transaction, TxOut, Txid,
};
use lichen_btc::{
    keys::{xonly, Seed},
    sighash::tapscript_sighash,
};
use lichen_contract::{
    anchor_tree_for,
    payout::{Payout, Word},
    PartyKeys, Presign, Role, ANCHOR, FLOOR_RATE, POST_CSV,
};
use lichen_wots::{WotsParams, WotsSecret};
use serde_json::{json, Value};

const ALICE: [u8; 32] = [1; 32];
const OPENING: [u8; 32] = [0x0a; 32];
const HUB_SECRET: [u8; 32] = [2; 32];
const DEPOSIT_TXID: [u8; 32] = [0x44; 32];
const FUNDING_TXID: [u8; 32] = [0x66; 32];
const OLD: u32 = 17;
const SLIM: u32 = 21;
const KEPT: u16 = 2;
const MONEY: u64 = 2_100_000_000_000_000;

const BYTES: &str = "Bytes";
const REFUSE: &str = "What a reader MUST refuse";
const TERMS: &str = "Graph terms";
const RECIPE: &str = "Recipe, chain terms, limits and fees";
const CHECK: &str = "What a party MUST check before it garbles or funds";
const POOL: &str = "The pool and the rest";

fn hub_seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn point(k: u64) -> Point {
    Point::from_projective(&generator_mul(&Scalar::from(k)))
}

fn funded_outputs() -> Vec<FundedOutput> {
    [(1u64, 8u64), (2, 4)]
        .map(|(k, sats)| FundedOutput::new(point(k), Msat::sats(sats)).unwrap())
        .to_vec()
}

fn close_script() -> Vec<u8> {
    [&[0x51, 0x20][..], &[9; 32]].concat()
}

fn parts(id: u32) -> Parts {
    let holder = HolderKeys::derive(&ALICE, &OPENING);
    let hub = HubKeys::for_graph(&HUB_SECRET, id);
    let free = recovery::reserve_free(id);
    let mut deposit = [0u8; 36];
    deposit[..32].copy_from_slice(&DEPOSIT_TXID);
    deposit[32..].copy_from_slice(&1u32.to_le_bytes());
    Parts {
        nonce: OPENING,
        holder_wots: holder.public().request_keys().unwrap().digest(),
        funded: funded_root(&funded_outputs()).unwrap(),
        claim_key: holder.claim_key().serialize(),
        keyset: IssuerKeys::from_seed(&hub_seed(), 0).keyset().clone(),
        deposit,
        cap: 3584,
        parties: [
            graph::party(&holder.party.public()),
            graph::party(&hub.party.public()),
        ],
        graph: GraphTerms {
            id,
            unit_sats: 1,
            bits: 12,
            low_bits: 9,
            deposit_units: 12,
            close_height: 1000,
            reserve_alice: if free { 0 } else { 25_000 },
            reserve_hub: 100_000,
            to_self_delay: 6,
            commit_fee: 0,
            presign_fee: 0,
            dust: 330,
            delta: 6,
            delta_prime: 6,
            deadline_margin: 10,
            request_height: 100,
            response_window: 24,
            publication_window: 6,
            contest_window: 12,
            assert_window: 12,
            challenge_window: 12,
            answer_window: 12,
        },
        recipe: Recipe {
            graph_version: 3,
            program: [11; 32],
            setup: [13; 32],
            instances: 4,
            kept: KEPT,
        },
        chain: ChainTerms {
            checkpoint: Checkpoint::genesis(ChainProfile::Core30DefaultRegtest).unwrap(),
            funding_depth: 1,
            work_depth: 1,
            max_headers: 128,
        },
        limits: Limits {
            max_transaction_bytes: 100_000,
            max_publication_bytes: 90_000,
            max_authorizations: 128,
            max_source_inputs: 128,
        },
        fees: Fees {
            max_rate_sat_per_kvb: 10_000,
            opening_fee_quote: 1_000,
        },
        close: if free {
            Close {
                script: vec![],
                fee: 0,
            }
        } else {
            Close {
                script: close_script(),
                fee: 1_000,
            }
        },
    }
}

fn fields(p: &Parts) -> Value {
    let party = |i: usize| {
        let q = &p.parties[i];
        json!({
            "funding": h(q.funding),
            "payment": h(q.payment),
            "delayed": h(q.delayed),
            "payout_script": h(&q.payout_script),
        })
    };
    let g = &p.graph;
    let mut m = serde_json::Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    put("nonce", json!(h(p.nonce)));
    put("claim_key", json!(h(p.claim_key)));
    put("keyset", json!(h(p.keyset.to_bytes())));
    put("deposit", json!(h(p.deposit)));
    put("cap", json!(p.cap));
    put("holder", json!(party(0)));
    put("hub", json!(party(1)));
    put("id", json!(g.id));
    put("unit_sats", json!(dec(g.unit_sats)));
    put("bits", json!(g.bits));
    put("low_bits", json!(g.low_bits));
    put("deposit_units", json!(g.deposit_units));
    put("close_height", json!(g.close_height));
    put("reserve_alice", json!(dec(g.reserve_alice)));
    put("reserve_hub", json!(dec(g.reserve_hub)));
    put("to_self_delay", json!(g.to_self_delay));
    put("commit_fee", json!(dec(g.commit_fee)));
    put("presign_fee", json!(dec(g.presign_fee)));
    put("dust", json!(dec(g.dust)));
    put("delta", json!(g.delta));
    put("delta_prime", json!(g.delta_prime));
    put("deadline_margin", json!(g.deadline_margin));
    put("request_height", json!(g.request_height));
    put("response_window", json!(g.response_window));
    put("publication_window", json!(g.publication_window));
    put("contest_window", json!(g.contest_window));
    put("assert_window", json!(g.assert_window));
    put("challenge_window", json!(g.challenge_window));
    put("answer_window", json!(g.answer_window));
    put("graph_version", json!(p.recipe.graph_version));
    put("program", json!(h(p.recipe.program)));
    put("setup", json!(h(p.recipe.setup)));
    put("instances", json!(p.recipe.instances));
    put("kept", json!(p.recipe.kept));
    put("checkpoint", json!(h(p.chain.checkpoint.to_bytes())));
    put("funding_depth", json!(p.chain.funding_depth));
    put("work_depth", json!(p.chain.work_depth));
    put("max_headers", json!(p.chain.max_headers));
    put(
        "max_transaction_bytes",
        json!(p.limits.max_transaction_bytes),
    );
    put(
        "max_publication_bytes",
        json!(p.limits.max_publication_bytes),
    );
    put("max_authorizations", json!(p.limits.max_authorizations));
    put("max_source_inputs", json!(p.limits.max_source_inputs));
    put(
        "max_rate_sat_per_kvb",
        json!(dec(p.fees.max_rate_sat_per_kvb)),
    );
    put("opening_fee_quote", json!(dec(p.fees.opening_fee_quote)));
    put("holder_wots", json!(h(p.holder_wots)));
    put("funded", json!(h(p.funded)));
    put("close_script", json!(h(&p.close.script)));
    put("close_fee", json!(dec(p.close.fee)));
    Value::Object(m)
}

/// A Base's bytes with the offset of each field, for edits.
struct Raw {
    bytes: Vec<u8>,
    spans: Vec<(&'static str, usize, usize)>,
}

impl Raw {
    fn new(p: &Parts) -> Raw {
        let bytes = Base::new(p.clone()).unwrap().to_bytes();
        let blob = |n: usize| 4 + n;
        let layout: Vec<(&'static str, usize)> = vec![
            ("tag", 12),
            ("nonce", 32),
            ("claim_key", 32),
            ("keyset", blob(p.keyset.to_bytes().len())),
            ("deposit", 36),
            ("cap", 4),
            ("holder.funding", 32),
            ("holder.payment", 32),
            ("holder.delayed", 32),
            (
                "holder.payout_script",
                blob(p.parties[0].payout_script.len()),
            ),
            ("hub.funding", 32),
            ("hub.payment", 32),
            ("hub.delayed", 32),
            ("hub.payout_script", blob(p.parties[1].payout_script.len())),
            ("id", 4),
            ("unit_sats", 8),
            ("bits", 1),
            ("low_bits", 1),
            ("deposit_units", 4),
            ("close_height", 4),
            ("reserve_alice", 8),
            ("reserve_hub", 8),
            ("to_self_delay", 2),
            ("commit_fee", 8),
            ("presign_fee", 8),
            ("dust", 8),
            ("delta", 2),
            ("delta_prime", 2),
            ("deadline_margin", 4),
            ("request_height", 4),
            ("response_window", 2),
            ("publication_window", 2),
            ("contest_window", 2),
            ("assert_window", 2),
            ("challenge_window", 2),
            ("answer_window", 2),
            ("graph_version", 4),
            ("program", 32),
            ("setup", 32),
            ("instances", 2),
            ("kept", 2),
            ("checkpoint", blob(p.chain.checkpoint.to_bytes().len())),
            ("funding_depth", 4),
            ("work_depth", 4),
            ("max_headers", 4),
            ("max_transaction_bytes", 4),
            ("max_publication_bytes", 4),
            ("max_authorizations", 4),
            ("max_source_inputs", 4),
            ("max_rate_sat_per_kvb", 8),
            ("opening_fee_quote", 8),
            ("holder_wots", 32),
            ("funded", 32),
            ("close_script", blob(p.close.script.len())),
            ("close_fee", 8),
        ];
        let mut at = 0;
        let spans = layout
            .into_iter()
            .map(|(name, len)| {
                at += len;
                (name, at - len, len)
            })
            .collect();
        assert_eq!(at, bytes.len(), "the layout of the chapter's table");
        Raw { bytes, spans }
    }

    fn span(&self, field: &str) -> (usize, usize) {
        let (_, start, len) = self.spans.iter().find(|s| s.0 == field).expect(field);
        (*start, *len)
    }

    fn num(&self, field: &str, value: u64) -> Vec<u8> {
        let (start, len) = self.span(field);
        assert!(len == 8 || value >> (8 * len) == 0, "{field}");
        let mut b = self.bytes.clone();
        b[start..start + len].copy_from_slice(&value.to_be_bytes()[8 - len..]);
        b
    }

    fn put(&self, field: &str, value: &[u8]) -> Vec<u8> {
        let (start, len) = self.span(field);
        assert_eq!(value.len(), len, "{field}");
        let mut b = self.bytes.clone();
        b[start..start + len].copy_from_slice(value);
        b
    }

    fn blob(&self, field: &str, value: &[u8]) -> Vec<u8> {
        let (start, len) = self.span(field);
        let new = [&(value.len() as u32).to_be_bytes()[..], value].concat();
        [&self.bytes[..start], &new, &self.bytes[start + len..]].concat()
    }

    fn claimed(&self, field: &str, claimed: u32) -> Vec<u8> {
        let (start, _) = self.span(field);
        let mut b = self.bytes.clone();
        b[start..start + 4].copy_from_slice(&claimed.to_be_bytes());
        b
    }

    fn get(&self, field: &str) -> Vec<u8> {
        let (start, len) = self.span(field);
        self.bytes[start..start + len].to_vec()
    }
}

fn refuse(f: &mut File, name: &str, section: &str, bytes: Vec<u8>) {
    assert!(Base::from_bytes(&bytes).is_err(), "{name} is read");
    f.vector(
        name,
        section,
        json!({ "bytes": h(&bytes) }),
        json!({ "valid": false }),
    );
}

fn accept(f: &mut File, name: &str, section: &str, bytes: Vec<u8>) {
    let base = Base::from_bytes(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(base.to_bytes(), bytes, "{name}");
    let digest = base.digest();
    assert_eq!(digest, tagged_hash("licash/base/v8", &[&bytes]), "{name}");
    f.vector(
        name,
        section,
        json!({ "bytes": h(&bytes) }),
        json!({ "valid": true, "digest": h(digest) }),
    );
}

fn built(f: &mut File, name: &str, section: &str, p: Parts) {
    let base = Base::new(p.clone()).unwrap();
    let bytes = base.to_bytes();
    let fixed = 810
        + p.chain.checkpoint.to_bytes().len()
        + p.parties[0].payout_script.len()
        + p.parties[1].payout_script.len()
        + p.close.script.len();
    assert_eq!(bytes.len(), fixed, "810 bytes and the variable parts");
    assert_eq!(Base::from_bytes(&bytes).unwrap().to_bytes(), bytes);
    assert_eq!(base.digest(), tagged_hash("licash/base/v8", &[&bytes]));
    f.vector(
        name,
        section,
        fields(&p),
        json!({
            "valid": true,
            "bytes": h(&bytes),
            "digest": h(base.digest()),
            "size": bytes.len(),
        }),
    );
}

fn bases(f: &mut File) {
    let slim = Raw::new(&parts(SLIM));
    let old = Raw::new(&parts(OLD));

    built(f, "base/slim", BYTES, parts(SLIM));
    built(f, "base/old", BYTES, parts(OLD));
    let mut rest = parts(SLIM);
    rest.cap = 5000;
    built(f, "base/rest", BYTES, rest);
    accept(
        f,
        "base/unknown-id-max",
        REFUSE,
        slim.num("id", u32::MAX.into()),
    );
    accept(f, "base/unbuilt-id-0", REFUSE, old.num("id", 0));

    let tag = slim.get("tag");
    let with_form = |form: u8| {
        let mut t = tag.clone();
        t[11] = form;
        slim.put("tag", &t)
    };
    refuse(f, "refuse/tag-form-7", REFUSE, with_form(7));
    refuse(f, "refuse/tag-form-9", REFUSE, with_form(9));
    let mut other = tag.clone();
    other[0] ^= 1;
    refuse(f, "refuse/tag-other", REFUSE, slim.put("tag", &other));
    refuse(
        f,
        "refuse/field-cut-short",
        REFUSE,
        slim.bytes[..slim.bytes.len() - 3].to_vec(),
    );
    refuse(
        f,
        "refuse/trailing-byte",
        REFUSE,
        [slim.bytes.clone(), vec![0]].concat(),
    );
    refuse(
        f,
        "refuse/payout-script-blob-over-limit",
        REFUSE,
        slim.claimed("holder.payout_script", 10_001),
    );
    refuse(
        f,
        "refuse/keyset-blob-over-limit",
        REFUSE,
        slim.claimed("keyset", 4_097),
    );
    refuse(
        f,
        "refuse/checkpoint-blob-over-limit",
        REFUSE,
        slim.claimed("checkpoint", 257),
    );
    let (keyset_at, _) = slim.span("keyset");
    let mut broken = slim.bytes.clone();
    broken[keyset_at + 4] ^= 1;
    refuse(f, "refuse/keyset-undecodable", REFUSE, broken);
    let (checkpoint_at, _) = slim.span("checkpoint");
    let mut broken = slim.bytes.clone();
    broken[checkpoint_at + 4] ^= 1;
    refuse(f, "refuse/checkpoint-undecodable", REFUSE, broken);

    let off_curve = {
        let mut x = [0u8; 32];
        x[31] = 5;
        x
    };
    for field in ["claim_key", "holder.funding"] {
        refuse(
            f,
            &format!("refuse/key-not-on-curve/{}", field.replace(['.', '_'], "-")),
            REFUSE,
            slim.put(field, &off_curve),
        );
    }
    for field in ["nonce", "funded"] {
        refuse(
            f,
            &format!("refuse/zero/{}", field.replace('_', "-")),
            REFUSE,
            slim.put(field, &[0; 32]),
        );
    }
    let (deposit_at, _) = slim.span("deposit");
    let mut zero_txid = slim.bytes.clone();
    zero_txid[deposit_at..deposit_at + 32].fill(0);
    refuse(f, "refuse/zero/deposit-txid", REFUSE, zero_txid);
    refuse(
        f,
        "refuse/deposit-units-zero",
        REFUSE,
        slim.num("deposit_units", 0),
    );
    refuse(
        f,
        "refuse/deposit-units-above-cap",
        REFUSE,
        slim.num("deposit_units", 3585),
    );
    refuse(f, "refuse/cap-zero", REFUSE, slim.num("cap", 0));
    refuse(
        f,
        "refuse/payments-equal",
        REFUSE,
        slim.put("hub.payment", &slim.get("holder.payment")),
    );
    refuse(
        f,
        "refuse/payout-script-short",
        REFUSE,
        slim.blob("holder.payout_script", &[0x51]),
    );
    accept(
        f,
        "base/payout-script-2-bytes",
        REFUSE,
        slim.blob("hub.payout_script", &[0x51, 0x00]),
    );

    refuse(
        f,
        "refuse/old-close-script-is-payout-script",
        REFUSE,
        old.blob("close_script", &old.get("holder.payout_script")[4..]),
    );
    refuse(
        f,
        "refuse/old-reserve-less-fee-below-dust",
        REFUSE,
        old.num("close_fee", 24_671),
    );
    accept(
        f,
        "base/old-reserve-less-fee-is-dust",
        REFUSE,
        old.num("close_fee", 24_670),
    );
    refuse(
        f,
        "refuse/slim-reserve-alice",
        REFUSE,
        slim.num("reserve_alice", 330),
    );
    refuse(
        f,
        "refuse/slim-close-script",
        REFUSE,
        slim.blob("close_script", &close_script()),
    );
    refuse(f, "refuse/slim-close-fee", REFUSE, slim.num("close_fee", 1));

    refuse(f, "refuse/bits-0", REFUSE, slim.num("bits", 0));
    refuse(f, "refuse/bits-33", REFUSE, slim.num("bits", 33));
    refuse(
        f,
        "refuse/low-bits-equals-bits",
        REFUSE,
        slim.num("low_bits", 12),
    );
    refuse(
        f,
        "refuse/rest-below-low",
        REFUSE,
        slim.num("cap", 4095 + 511),
    );
    refuse(
        f,
        "refuse/pool-above-money",
        REFUSE,
        slim.num("reserve_hub", MONEY - 4094),
    );

    refuse(f, "refuse/unit-sats-2", TERMS, slim.num("unit_sats", 2));
    refuse(f, "refuse/dust-331", TERMS, slim.num("dust", 331));
    refuse(f, "refuse/low-bits-8", TERMS, slim.num("low_bits", 8));
    refuse(
        f,
        "refuse/reserve-hub-329",
        TERMS,
        slim.num("reserve_hub", 329),
    );
    refuse(f, "refuse/old-reserve-alice-329", TERMS, {
        let mut p = parts(OLD);
        p.close.fee = 0;
        let r = Raw::new(&p);
        r.num("reserve_alice", 329)
    });
    for field in ["to_self_delay", "deadline_margin"] {
        refuse(
            f,
            &format!("refuse/{}-0", field.replace('_', "-")),
            TERMS,
            slim.num(field, 0),
        );
    }
    refuse(
        f,
        "refuse/publication-window-1",
        TERMS,
        slim.num("publication_window", 1),
    );
    refuse(
        f,
        "refuse/response-window-publication-plus-1",
        TERMS,
        slim.num("response_window", 7),
    );
    accept(
        f,
        "base/response-window-publication-plus-2",
        TERMS,
        slim.num("response_window", 8),
    );
    refuse(
        f,
        "refuse/assert-window-work-depth-plus-1",
        TERMS,
        slim.num("assert_window", 2),
    );
    for field in ["contest_window", "challenge_window"] {
        refuse(
            f,
            &format!("refuse/{}-1", field.replace('_', "-")),
            TERMS,
            slim.num(field, 1),
        );
    }
    refuse(
        f,
        "refuse/request-height-at-checkpoint",
        TERMS,
        slim.num("request_height", 0),
    );
    refuse(
        f,
        "refuse/close-height-a-time",
        TERMS,
        slim.num("close_height", 500_000_000),
    );
    refuse(
        f,
        "refuse/windows-outlast-close",
        TERMS,
        slim.num("close_height", 171),
    );
    accept(
        f,
        "base/windows-end-at-close",
        TERMS,
        slim.num("close_height", 172),
    );
    refuse(
        f,
        "refuse/windows-overflow",
        TERMS,
        slim.num("request_height", u32::MAX.into()),
    );

    refuse(
        f,
        "refuse/graph-version-2",
        RECIPE,
        slim.num("graph_version", 2),
    );
    refuse(
        f,
        "refuse/program-zero",
        RECIPE,
        slim.put("program", &[0; 32]),
    );
    refuse(f, "refuse/setup-zero", RECIPE, slim.put("setup", &[0; 32]));
    refuse(f, "refuse/kept-0", RECIPE, slim.num("kept", 0));
    refuse(
        f,
        "refuse/kept-equals-instances",
        RECIPE,
        slim.num("kept", 4),
    );
    accept(f, "base/kept-below-instances", RECIPE, slim.num("kept", 3));
    refuse(
        f,
        "refuse/funding-depth-0",
        RECIPE,
        slim.num("funding_depth", 0),
    );
    refuse(
        f,
        "refuse/max-headers-0",
        RECIPE,
        slim.num("max_headers", 0),
    );
    refuse(
        f,
        "refuse/max-headers-short",
        RECIPE,
        slim.num("max_headers", 124),
    );
    accept(
        f,
        "base/max-headers-reach",
        RECIPE,
        slim.num("max_headers", 125),
    );
    refuse(f, "refuse/max-transaction-bytes-59", RECIPE, {
        let r = Raw {
            bytes: slim.num("max_publication_bytes", 59),
            spans: slim.spans.clone(),
        };
        r.num("max_transaction_bytes", 59)
    });
    accept(f, "base/max-transaction-bytes-60", RECIPE, {
        let r = Raw {
            bytes: slim.num("max_publication_bytes", 60),
            spans: slim.spans.clone(),
        };
        r.num("max_transaction_bytes", 60)
    });
    accept(
        f,
        "base/max-transaction-bytes-4000000",
        RECIPE,
        slim.num("max_transaction_bytes", 4_000_000),
    );
    refuse(
        f,
        "refuse/max-transaction-bytes-4000001",
        RECIPE,
        slim.num("max_transaction_bytes", 4_000_001),
    );
    refuse(
        f,
        "refuse/max-publication-bytes-0",
        RECIPE,
        slim.num("max_publication_bytes", 0),
    );
    refuse(
        f,
        "refuse/max-publication-bytes-above-transaction",
        RECIPE,
        slim.num("max_publication_bytes", 100_001),
    );
    refuse(
        f,
        "refuse/max-authorizations-127",
        RECIPE,
        slim.num("max_authorizations", 127),
    );
    refuse(
        f,
        "refuse/max-source-inputs-0",
        RECIPE,
        slim.num("max_source_inputs", 0),
    );
    refuse(
        f,
        "refuse/commit-fee-above-money",
        RECIPE,
        slim.num("commit_fee", MONEY + 1),
    );
    refuse(
        f,
        "refuse/max-rate-0",
        RECIPE,
        slim.num("max_rate_sat_per_kvb", 0),
    );
}

fn fundable(f: &mut File) {
    let case = |f: &mut File,
                name: &str,
                tip: u32,
                trust_program: [u8; 32],
                trust_setup: [u8; 32],
                tweak: &dyn Fn(&mut Parts)| {
        let mut p = parts(SLIM);
        p.chain.max_headers = 1000;
        p.graph.request_height = 800;
        tweak(&mut p);
        let base = Base::new(p.clone()).unwrap();
        let ok = base.check(&trust_program, &trust_setup, tip).is_ok();
        if p.recipe.program == trust_program && p.recipe.setup == trust_setup {
            assert_eq!(ok, base.fundable_at(tip), "{name}");
        }
        let g = &p.graph;
        f.vector(
            name,
            CHECK,
            json!({
                "program": h(p.recipe.program),
                "setup": h(p.recipe.setup),
                "trusted_program": h(trust_program),
                "trusted_setup": h(trust_setup),
                "tip_height": tip,
                "funding_depth": p.chain.funding_depth,
                "to_self_delay": g.to_self_delay,
                "deadline_margin": g.deadline_margin,
                "request_height": g.request_height,
            }),
            json!({ "valid": ok }),
        );
    };
    let (program, setup) = ([11u8; 32], [13u8; 32]);
    case(f, "check/in-time", 783, program, setup, &|_| {});
    case(f, "check/one-block-late", 784, program, setup, &|_| {});
    case(f, "check/tip-overflow", u32::MAX, program, setup, &|_| {});
    case(f, "check/other-program", 783, [12; 32], setup, &|_| {});
    case(f, "check/other-setup", 783, program, [14; 32], &|_| {});
    case(f, "check/deeper-funding", 782, program, setup, &|p| {
        p.chain.funding_depth = 2
    });
}

fn pool_parts(bits: u8, low_bits: u8, cap: u32, reserve_hub: u64) -> Parts {
    let mut p = parts(SLIM);
    p.cap = cap;
    p.graph.bits = bits;
    p.graph.low_bits = low_bits;
    p.graph.reserve_hub = reserve_hub;
    p
}

fn pools(f: &mut File) {
    let case = |f: &mut File, name: &str, bits: u8, low_bits: u8, cap: u32, reserve_hub: u64| {
        let p = pool_parts(bits, low_bits, cap, reserve_hub);
        let output = match (p.rest(), p.pool(), p.graph_value()) {
            (Ok(rest), Ok(pool), Ok(value)) => json!({
                "valid": true,
                "rest": rest,
                "pool": pool,
                "graph_value": dec(value),
                "maximum_amount": p.graph.maximum_amount().unwrap(),
            }),
            _ => {
                assert!(p.graph_value().is_err(), "{name}");
                json!({ "valid": false })
            }
        };
        f.vector(
            name,
            POOL,
            json!({
                "bits": bits,
                "low_bits": low_bits,
                "cap": cap,
                "reserve_hub": dec(reserve_hub),
            }),
            output,
        );
    };
    case(f, "pool/cap-below-binary", 12, 9, 3584, 100_000);
    case(f, "pool/cap-is-binary", 12, 9, 4095, 100_000);
    case(f, "pool/rest", 12, 9, 5000, 100_000);
    case(f, "pool/rest-at-low", 12, 9, 4095 + 512, 100_000);
    case(f, "pool/rest-below-low", 12, 9, 4095 + 511, 100_000);
    case(f, "pool/rest-at-high", 10, 9, 1023 + 1023, 100_000);
    case(f, "pool/rest-not-below-high", 10, 9, 1023 + 1024, 100_000);
    case(
        f,
        "pool/rest-31-bits",
        31,
        9,
        (1 << 31) - 1 + (1 << 20),
        100_000,
    );
    case(f, "pool/bits-32", 32, 9, u32::MAX, 100_000);
    case(f, "pool/bits-0", 0, 0, 1000, 100_000);
    case(f, "pool/bits-33", 33, 9, 1000, 100_000);
    case(f, "pool/low-bits-equals-bits", 12, 12, 1000, 100_000);
    case(
        f,
        "pool/value-at-money",
        32,
        9,
        u32::MAX,
        MONEY - u64::from(u32::MAX),
    );
    case(
        f,
        "pool/value-above-money",
        32,
        9,
        u32::MAX,
        MONEY - u64::from(u32::MAX) + 1,
    );
}

fn paid(payout: &Payout, word: Word) -> u64 {
    payout
        .paid_bits()
        .filter(|i| word.is_set(*i))
        .map(|i| payout.bit_units(i))
        .sum()
}

fn words(f: &mut File) {
    let terms = |bits: u8, low_bits: u8, cap: u32| {
        graph::terms(&pool_parts(bits, low_bits, cap, 100_000)).unwrap()
    };
    let input = |bits: u8, low_bits: u8, cap: u32| json!({ "bits": bits, "low_bits": low_bits, "cap": cap });
    let amount_case = |f: &mut File, name: &str, bits: u8, low_bits: u8, cap: u32, amount: u32| {
        let terms = terms(bits, low_bits, cap);
        let mut i = input(bits, low_bits, cap);
        i["amount"] = json!(amount);
        let output = match graph::word(&terms, amount) {
            Ok(word) => {
                let payout = terms.payout();
                assert_eq!(payout.amount(word), Some(u64::from(amount)), "{name}");
                json!({
                    "valid": true,
                    "word": h(word.to_u32().to_be_bytes()),
                    "paid": dec(paid(&payout, word)),
                })
            }
            Err(_) => json!({ "valid": false }),
        };
        f.vector(name, POOL, i, output);
    };
    amount_case(f, "word/zero", 12, 9, 3584, 0);
    amount_case(f, "word/below-low", 12, 9, 3584, 511);
    amount_case(f, "word/low", 12, 9, 3584, 512);
    amount_case(f, "word/cap", 12, 9, 3584, 3584);
    amount_case(f, "word/above-cap", 12, 9, 3584, 3585);
    amount_case(f, "word/rest-binary-top", 12, 9, 5000, 4095);
    amount_case(f, "word/rest-first", 12, 9, 5000, 4096);
    amount_case(f, "word/rest-cap", 12, 9, 5000, 5000);
    amount_case(f, "word/rest-above-cap", 12, 9, 5000, 5001);

    let word_case = |f: &mut File, name: &str, cap: u32, word: u32| {
        let terms = terms(12, 9, cap);
        let payout = terms.payout();
        let w = Word::new(word);
        let mut i = input(12, 9, cap);
        i["word"] = json!(h(word.to_be_bytes()));
        let mut count = i.clone();
        count["word"] = i["word"].clone();
        f.vector(
            &format!("word/count/{name}"),
            POOL,
            count,
            json!({ "count": dec(payout.count(w)) }),
        );
        let output = match payout.amount(w) {
            Some(amount) => {
                assert_eq!(amount, payout.count(w));
                json!({ "valid": true, "amount": dec(amount), "paid": dec(paid(&payout, w)) })
            }
            None => json!({ "valid": false }),
        };
        f.vector(&format!("word/amount/{name}"), POOL, i, output);
    };
    word_case(f, "low-bit", 3584, 1);
    word_case(f, "binary-top", 5000, 0xfff);
    word_case(f, "rest-bit-and-binary", 5000, 0x1c77);
    word_case(f, "rest-bit-and-all", 5000, 0x1fff);
    word_case(f, "bit-past-rest", 5000, 0x2000);
    word_case(f, "rest-bit-and-past", 5000, 0x3000);
    word_case(f, "bit-bits-without-rest", 3584, 0x1000);
}

fn holder_keys(f: &mut File, name: &str, seed: [u8; 32], id: [u8; 32]) {
    let keys = HolderKeys::derive(&seed, &id);
    let public = keys.party.public();
    let one_time = keys.public();
    let root = Seed::new(tagged_hash(
        "licash/contract/holder",
        &[&[DERIVATION], &seed, &id],
    ));
    let party = PartyKeys::from_seed(Role::User, root.child("party"));
    assert_eq!(party.public(), public);
    assert_eq!(xonly(&root.keypair("claim")), keys.claim_key());
    assert_eq!(
        WotsSecret::from_entropy(WotsParams::for_bytes(4), root.derive_bytes("b")).public(),
        one_time.b_key
    );
    assert_eq!(
        WotsSecret::from_entropy(WotsParams::for_bytes(32), root.derive_bytes("e")).public(),
        one_time.e_key
    );
    let request = one_time.request_keys().unwrap();
    let ends = |k: &lichen_wots::WotsPublic| k.digits.concat();
    assert_eq!(
        request.digest(),
        tagged_hash(
            "licash/hp/request-keys",
            &[&ends(&one_time.b_key), &ends(&one_time.e_key)]
        )
    );
    f.vector(
        name,
        "Derivation",
        json!({ "wallet_seed": h(seed), "opening_id": h(id) }),
        json!({
            "funding": h(public.funding.serialize()),
            "payment": h(public.payment.serialize()),
            "delayed": h(public.delayed.serialize()),
            "claim_key": h(keys.claim_key().serialize()),
            "b_chain_ends": one_time.b_key.digits.len(),
            "e_chain_ends": one_time.e_key.digits.len(),
            "holder_wots": h(request.digest()),
        }),
    );
}

fn hub_keys(f: &mut File, name: &str, secret: [u8; 32], id: u32) {
    let keys = HubKeys::for_graph(&secret, id);
    let public = keys.party.public();
    let hub = keys.public();
    let root = Seed::new(tagged_hash(
        "licash/contract/hub",
        &[&[DERIVATION], &secret],
    ));
    assert_eq!(
        PartyKeys::from_seed(Role::Hub, root.child("party")).public(),
        public
    );
    assert_eq!(
        WotsSecret::from_entropy(WotsParams::for_bytes(4), root.derive_bytes("b")).public(),
        hub.b_key
    );
    let pi1 = match &hub.pi1 {
        HubPi1::Lamport(key) => json!({ "kind": "lamport", "entries": key.0.len() }),
        HubPi1::Wots(key) => json!({ "kind": "winternitz", "entries": key.digits.len() }),
    };
    f.vector(
        name,
        "Derivation",
        json!({ "hub_secret": h(secret), "graph_id": id }),
        json!({
            "funding": h(public.funding.serialize()),
            "payment": h(public.payment.serialize()),
            "delayed": h(public.delayed.serialize()),
            "b_prime_chain_ends": h(hub.b_key.digits.concat()),
            "pi1": pi1,
            "adaptor_sets": hub.adaptor.len(),
            "adaptor_first": hub.adaptor[0].iter().map(|k| h(k.serialize())).collect::<Vec<_>>(),
        }),
    );
}

fn keys(f: &mut File) {
    holder_keys(f, "derive/holder/alice", ALICE, OPENING);
    holder_keys(f, "derive/holder/alice-other-opening", ALICE, [0x0b; 32]);
    holder_keys(f, "derive/holder/bob", [2; 32], OPENING);
    hub_keys(f, "derive/hub/graph-17", HUB_SECRET, OLD);
    hub_keys(f, "derive/hub/graph-21", HUB_SECRET, SLIM);
    hub_keys(f, "derive/hub/other-secret", [3; 32], SLIM);

    let alice = HolderKeys::derive(&ALICE, &OPENING).public();
    let ends = |k: &lichen_wots::WotsPublic| k.digits.clone();
    let (b, e) = (ends(&alice.b_key), ends(&alice.e_key));
    let digest = licash_hp::RequestKeys::new(b.clone(), e.clone())
        .unwrap()
        .digest();
    f.vector(
        "request-keys/digest",
        "The digest of the holder's request keys",
        json!({ "B": h(b.concat()), "E": h(e.concat()) }),
        json!({ "valid": true, "digest": h(digest) }),
    );
    assert!(licash_hp::RequestKeys::new(b[1..].to_vec(), e.clone()).is_none());
    f.vector(
        "request-keys/short-b",
        "The digest of the holder's request keys",
        json!({ "B": h(b[1..].concat()), "E": h(e.concat()) }),
        json!({ "valid": false }),
    );

    let root_case = |f: &mut File, name: &str, outputs: &[(Point, u64)]| {
        let list: Vec<FundedOutput> = outputs
            .iter()
            .map(|(c, v)| FundedOutput::new(*c, Msat::from_msat(*v)).unwrap())
            .collect();
        let root = funded_root(&list).unwrap();
        let mut bytes = (outputs.len() as u32).to_be_bytes().to_vec();
        for (c, v) in outputs {
            bytes.extend(c.0);
            bytes.extend(v.to_be_bytes());
        }
        assert_eq!(root, tagged_hash("licash/funded-outputs/v3", &[&bytes]));
        f.vector(
            name,
            "The root of the funded outputs",
            json!({ "outputs": outputs.iter().map(|(c, v)| json!({ "C": h(c.0), "v": dec(*v) })).collect::<Vec<_>>() }),
            json!({ "valid": true, "funded": h(root) }),
        );
    };
    root_case(f, "funded/one", &[(point(1), 8_000)]);
    root_case(f, "funded/two", &[(point(1), 8_000), (point(2), 4_000)]);
    root_case(
        f,
        "funded/two-swapped",
        &[(point(2), 4_000), (point(1), 8_000)],
    );
    root_case(f, "funded/largest-amount", &[(point(3), (1 << 48) - 1)]);
    assert!(funded_root(&[]).is_err());
    f.vector(
        "funded/none",
        "The root of the funded outputs",
        json!({ "outputs": [] }),
        json!({ "valid": false }),
    );
    assert!(FundedOutput::new(Point([0; 33]), Msat::from_msat(1)).is_err());
    f.vector(
        "funded/identity",
        "The root of the funded outputs",
        json!({ "outputs": [{ "C": h([0u8; 33]), "v": dec(1) }] }),
        json!({ "valid": false }),
    );
    assert!(FundedOutput::new(point(3), Msat::from_msat(1 << 48)).is_err());
    f.vector(
        "funded/amount-2-pow-48",
        "The root of the funded outputs",
        json!({ "outputs": [{ "C": h(point(3).0), "v": dec(1 << 48) }] }),
        json!({ "valid": false }),
    );
}

struct Contract {
    base: Base,
    holder: HolderKeys,
    graph: HubProves,
    hmsg: Vec<[u8; 32]>,
    funding: OutPoint,
}

fn open(p: Parts) -> Contract {
    let id = p.graph.id;
    let kept = p.recipe.kept;
    let base = Base::new(p).unwrap();
    let holder = HolderKeys::derive(&ALICE, &OPENING);
    let hub = HubKeys::for_graph(&HUB_SECRET, id);
    let hmsg = draft_hmsg(kept);
    let graph = build(&base, &holder.public(), &hub.public(), hmsg.clone()).unwrap();
    Contract {
        base,
        holder,
        graph,
        hmsg,
        funding: OutPoint {
            txid: Txid::from_byte_array(FUNDING_TXID),
            vout: FUNDING_VOUT,
        },
    }
}

fn graph_input(c: &Contract) -> Value {
    json!({
        "base": h(c.base.to_bytes()),
        "wallet_seed": h(ALICE),
        "opening_id": h(OPENING),
        "hub_secret": h(HUB_SECRET),
        "hmsg": c.hmsg.iter().map(h).collect::<Vec<_>>(),
        "funding": { "txid": c.funding.txid.to_string(), "vout": c.funding.vout },
    })
}

fn script(s: &ScriptBuf) -> String {
    h(s.as_bytes())
}

fn output_json(o: &TxOut) -> Value {
    json!({ "value": dec(o.value.to_sat()), "script": script(&o.script_pubkey) })
}

/// The BIP341 script path sighash of input 0, which a signature of the
/// reference verifies under.
fn sighash(p: &Presign, signer: &Keypair) -> [u8; 32] {
    assert!(p.extra.is_empty());
    let msg = if p.link {
        tapscript_sighash(&p.tx, 0, std::slice::from_ref(&p.prevout), &p.leaf).unwrap()
    } else {
        let leaf = TapLeafHash::from_script(&p.leaf, LeafVersion::TapScript);
        let digest = SighashCache::new(&p.tx)
            .taproot_script_spend_signature_hash(
                0,
                &Prevouts::One(0, &p.prevout),
                leaf,
                TapSighashType::AllPlusAnyoneCanPay,
            )
            .unwrap();
        Message::from_digest(digest.to_byte_array())
    };
    let signed = p.sign(signer).unwrap();
    let signature = schnorr::Signature::from_slice(&signed[..64]).unwrap();
    SECP256K1
        .verify_schnorr(&signature, &msg, &signer.x_only_public_key().0)
        .unwrap_or_else(|_| panic!("{}: the sighash is not the one signed", p.name));
    *msg.as_ref()
}

fn transaction(p: &Presign, signer: &Keypair) -> Value {
    json!({
        "name": p.name,
        "tx": h(serialize(&p.tx)),
        "txid": p.tx.compute_txid().to_string(),
        "prevout": output_json(&p.prevout),
        "sighash": h(sighash(p, signer)),
    })
}

fn leaf_script(tree: &lichen_btc::taptree::TapTree, name: &str) -> String {
    script(&tree.leaf(name).unwrap().script)
}

fn graph_vector(f: &mut File, name: &str, c: &Contract) {
    let tree = c.graph.tree().unwrap();
    let slot = c.graph.slot().unwrap();
    let disclose = c.graph.disclose().unwrap();
    let set = c.graph.presign(c.funding).unwrap();
    let signer = &c.holder.party.payment;
    f.vector(
        name,
        "The transactions",
        graph_input(c),
        json!({
            "valid": true,
            "contract_output": {
                "value": dec(c.graph.value().to_sat()),
                "script_pubkey": script(&tree.script_pubkey()),
                "internal_key": h(tree.internal_key().serialize()),
                "merkle_root": h(tree.merkle_root().unwrap().to_byte_array()),
                "default_leaf": leaf_script(&tree, "default"),
                "default_leaf_hash": h(tree.leaf("default").unwrap().leaf_hash().to_byte_array()),
                "request_leaf_hash": h(tree.leaf("request").unwrap().leaf_hash().to_byte_array()),
            },
            "slot_s1": {
                "script_pubkey": script(&slot.script_pubkey()),
                "internal_key": h(slot.internal_key().serialize()),
                "publish": leaf_script(&slot, "publish"),
                "reclaim": leaf_script(&slot, "reclaim"),
            },
            "slot_s2": {
                "script_pubkey": script(&disclose.script_pubkey()),
                "internal_key": h(disclose.internal_key().serialize()),
                "disclose": leaf_script(&disclose, "disclose"),
            },
            "purse": c.graph.purse().map_or(Value::Null, |a| dec(a.to_sat())),
            "transactions": set.iter().map(|p| transaction(p, signer)).collect::<Vec<_>>(),
        }),
    );
}

fn named<'a>(set: &'a [Presign], name: &str) -> &'a Presign {
    set.iter().find(|p| p.name == name).expect(name)
}

fn outputs_json(outputs: &[TxOut]) -> Value {
    json!(outputs.iter().map(output_json).collect::<Vec<_>>())
}

fn endings(f: &mut File, c: &Contract, id: u32) {
    let set = c.graph.presign(c.funding).unwrap();
    let case = |f: &mut File,
                name: &str,
                terminal: &str,
                available: u64,
                pay: &dyn Fn(Amount) -> anyhow::Result<Vec<TxOut>>| {
        let mut input = graph_input(c);
        input["available"] = dec(available);
        let output = match pay(Amount::from_sat(available)) {
            Ok(outputs) => {
                if available == named(&set, terminal).prevout.value.to_sat() {
                    assert_eq!(outputs, named(&set, terminal).tx.output, "{name}");
                }
                json!({ "valid": true, "outputs": outputs_json(&outputs) })
            }
            Err(_) => json!({ "valid": false }),
        };
        f.vector(name, "Endings", input, output);
    };
    let holder = |a| c.graph.pay_alice(a);
    let reduced = |a| c.graph.pay_reduced(a);
    let returned = |a| c.graph.pay_returned(a);
    let value = |t: &str| named(&set, t).prevout.value.to_sat();
    case(
        f,
        &format!("ending/holder/graph-{id}"),
        "contest_timeout",
        value("contest_timeout"),
        &holder,
    );
    case(
        f,
        &format!("ending/reduced/graph-{id}"),
        "success",
        value("success"),
        &reduced,
    );
    case(
        f,
        &format!("ending/returned/graph-{id}"),
        "request_timeout",
        value("request_timeout"),
        &returned,
    );
    if id == SLIM {
        case(
            f,
            &format!("ending/holder-short/graph-{id}"),
            "contest_timeout",
            2_000,
            &holder,
        );
    }
}

fn folds(f: &mut File, c: &Contract, id: u32) {
    let tree = c.graph.tree().unwrap();
    let case = |f: &mut File, name: &str, b: u64, fee: u64| {
        let mut input = graph_input(c);
        input["b"] = dec(b);
        input["fee"] = dec(fee);
        let output =
            match c
                .graph
                .core()
                .fold(&tree, c.funding, Amount::from_sat(b), Amount::from_sat(fee))
            {
                Ok(fold) => json!({
                    "valid": true,
                    "tx": h(serialize(&fold.tx)),
                    "txid": fold.tx.compute_txid().to_string(),
                    "sighash": h(fold.sighash().unwrap()),
                }),
                Err(_) => json!({ "valid": false }),
            };
        f.vector(name, "Endings", input, output);
    };
    case(f, &format!("fold/graph-{id}/b-1000"), 1_000, 300);
    case(f, &format!("fold/graph-{id}/b-above-pool"), 4_096, 300);
    if id == SLIM {
        case(f, &format!("fold/graph-{id}/b-zero"), 0, 300);
        case(f, &format!("fold/graph-{id}/b-dust"), 100, 300);
        case(f, &format!("fold/graph-{id}/hub-dust"), 4_095, 99_800);
    }
}

fn fees(f: &mut File, c: &Contract) {
    for (reserve_alice, reserve_hub, dust) in [
        (25_000u64, 100_000u64, 330u64),
        (1_000_000, 1_000_000, 330),
        (600, 100_000, 330),
        (660, 100_000, 330),
        (25_000, 1_000, 330),
        (0, 100_000, 330),
    ] {
        let purse = graph::purse(
            Amount::from_sat(reserve_alice),
            Amount::from_sat(reserve_hub),
            Amount::from_sat(dust),
        );
        f.vector(
            &format!("purse/{reserve_alice}-{reserve_hub}"),
            "request",
            json!({
                "reserve_alice": dec(reserve_alice),
                "reserve_hub": dec(reserve_hub),
                "dust": dec(dust),
            }),
            json!({ "purse": purse.map_or(Value::Null, |a| dec(a.to_sat())) }),
        );
    }

    let key = &c.holder.party.payment;
    let x = key.x_only_public_key().0;
    let fee_tree = anchor_tree_for(&x).unwrap();
    assert_eq!(fee_script(key).unwrap(), fee_tree.script_pubkey());
    f.vector(
        "fee-script",
        "Fees on Bitcoin",
        json!({ "key": h(x.serialize()) }),
        json!({
            "script_pubkey": script(&fee_script(key).unwrap()),
            "internal_key": h(fee_tree.internal_key().serialize()),
            "fee": leaf_script(&fee_tree, "fee"),
        }),
    );

    let set = c.graph.presign(c.funding).unwrap();
    let link = named(&set, "contest");
    let total: Amount = link.tx.output.iter().map(|o| o.value).sum();
    let link_fee = link.prevout.value - total;
    let coin = |n: u32, sats: u64| {
        (
            OutPoint {
                txid: Txid::from_byte_array([0x70 + n as u8; 32]),
                vout: n,
            },
            TxOut {
                value: Amount::from_sat(sats),
                script_pubkey: fee_script(key).unwrap(),
            },
        )
    };
    let child = |f: &mut File, name: &str, sat_per_vb: u64, coins: Vec<(OutPoint, TxOut)>| {
        let rate = FeeRate::from_sat_per_kwu(sat_per_vb * 250);
        let sign = |tx: &mut Transaction, prevouts: &[TxOut]| {
            for i in 0..tx.input.len() {
                sign_fee_input(key, tx, i, prevouts)?;
            }
            Ok(())
        };
        let made = link_child(
            &link.tx,
            link_fee,
            &coins,
            fee_script(key).unwrap(),
            rate,
            sign,
        );
        let input = json!({
            "link": h(serialize(&link.tx)),
            "link_fee": dec(link_fee.to_sat()),
            "anchor": output_json(&link.tx.output[ANCHOR_VOUT as usize]),
            "coins": coins.iter().map(|(o, out)| json!({
                "txid": o.txid.to_string(),
                "vout": o.vout,
                "value": dec(out.value.to_sat()),
            })).collect::<Vec<_>>(),
            "key": h(x.serialize()),
            "rate_sat_per_vb": dec(sat_per_vb),
        });
        let output = match made {
            Ok(tx) => {
                let inputs: u64 = link.tx.output[ANCHOR_VOUT as usize].value.to_sat()
                    + coins.iter().map(|(_, o)| o.value.to_sat()).sum::<u64>();
                let paid = inputs - tx.output[0].value.to_sat();
                json!({
                    "valid": true,
                    "txid": tx.compute_txid().to_string(),
                    "fee": dec(paid),
                    "vsize": tx.vsize(),
                    "change": dec(tx.output[0].value.to_sat()),
                })
            }
            Err(_) => json!({ "valid": false }),
        };
        f.vector(name, "Fees on Bitcoin", input, output);
    };
    child(f, "link-child/10-sat-per-vb", 10, vec![coin(0, 20_000)]);
    child(f, "link-child/1-sat-per-vb", 1, vec![coin(0, 20_000)]);
    child(
        f,
        "link-child/two-coins",
        25,
        vec![coin(0, 5_000), coin(1, 6_000)],
    );
    child(f, "link-child/coins-short", 100, vec![coin(0, 1_000)]);
    child(f, "link-child/anchor-alone", 10, vec![]);

    let terminal = named(&set, "contest_timeout");
    let fee_coin = coin(0, 2_000);
    let with_fee = add_fee(
        terminal.tx.clone(),
        terminal.prevout.clone(),
        fee_coin.clone(),
        key,
    )
    .unwrap();
    assert_eq!(with_fee.output, terminal.tx.output);
    assert_eq!(with_fee.input.len(), 2);
    f.vector(
        "add-fee/terminal",
        "Fees on Bitcoin",
        json!({
            "tx": h(serialize(&terminal.tx)),
            "prevout": output_json(&terminal.prevout),
            "coin": {
                "txid": fee_coin.0.txid.to_string(),
                "vout": fee_coin.0.vout,
                "value": dec(2_000),
            },
            "key": h(x.serialize()),
        }),
        json!({
            "valid": true,
            "txid": with_fee.compute_txid().to_string(),
            "fee": dec(terminal.prevout.value.to_sat() + 2_000 - with_fee.output.iter().map(|o| o.value.to_sat()).sum::<u64>()),
            "inputs": with_fee.input.len(),
        }),
    );
    assert!(add_fee(with_fee, terminal.prevout.clone(), coin(1, 2_000), key).is_err());
}

fn buildable(f: &mut File) {
    let case = |f: &mut File, name: &str, reserve_hub: u64| {
        let mut p = parts(16);
        p.graph.reserve_alice = 25_000;
        p.graph.reserve_hub = reserve_hub;
        p.recipe.instances = 78;
        p.recipe.kept = 10;
        let base = Base::new(p).unwrap();
        let holder = HolderKeys::derive(&ALICE, &OPENING);
        let hub = HubKeys::for_graph(&HUB_SECRET, 16);
        let hmsg = draft_hmsg(10);
        let funding = OutPoint {
            txid: Txid::from_byte_array(FUNDING_TXID),
            vout: 0,
        };
        let made = build(&base, &holder.public(), &hub.public(), hmsg.clone())
            .and_then(|g| g.presign(funding));
        let input = json!({
            "base": h(base.to_bytes()),
            "wallet_seed": h(ALICE),
            "opening_id": h(OPENING),
            "hub_secret": h(HUB_SECRET),
            "hmsg": hmsg.iter().map(h).collect::<Vec<_>>(),
            "funding": { "txid": funding.txid.to_string(), "vout": 0 },
        });
        let output = match made {
            Ok(set) => {
                let floors =
                    named(&set, "request").prevout.value - named(&set, "failure").prevout.value;
                json!({ "valid": true, "floors": dec(floors.to_sat()) })
            }
            Err(_) => json!({ "valid": false }),
        };
        f.vector(name, "The graph must be buildable", input, output);
    };
    case(f, "buildable/least-reserve-hub", 58_252);
    case(f, "buildable/one-below-least", 58_251);
}

fn versions(f: &mut File) {
    let section = "The gates";
    for id in [
        0u32,
        7,
        8,
        9,
        10,
        11,
        12,
        13,
        14,
        15,
        16,
        17,
        18,
        19,
        20,
        21,
        22,
        u32::MAX,
    ] {
        let format = match Format::at(id) {
            Format::Legacy => "legacy",
            Format::Compact => "compact",
            Format::Lean => "lean",
            Format::Tx => "tx",
        };
        f.vector(
            &format!("gates/id-{id}"),
            section,
            json!({ "id": id }),
            json!({
                "returned": id >= graph::RETURNING,
                "format": format,
                "chained": recovery::chained(id),
                "own_claims_void": recovery::own_claims_void(id),
                "leaf_carried": recovery::leaf_carried(id),
                "supported": recovery::supported(id),
                "two_claims_void": recovery::two_claims_void(id),
                "disclose_by": recovery::disclose_by(id),
                "pi1_wots": recovery::pi1_wots(id),
                "no_equiv": recovery::no_equiv(id),
                "reserve_free": recovery::reserve_free(id),
                "wide": recovery::wide(id),
                "max_outputs": recovery::max_outputs(id),
                "tx_locks": recovery::tx_locks(id),
                "point_locks": recovery::point_locks(id),
                "opening_version": wire::version_of(id),
            }),
        );
    }

    let bytes = Base::new(parts(SLIM)).unwrap().to_bytes();
    f.vector(
        "numbers/constants",
        "Three numbers",
        json!({}),
        json!({
            "graph_version": GRAPH_VERSION,
            "base_form": bytes[11],
            "derivation": DERIVATION,
            "opening_version": wire::VERSION,
            "opening_version_slim": wire::VERSION_WOTS,
            "max_base_bytes": MAX_BASE_BYTES,
            "min_authorizations": MIN_AUTHORIZATIONS,
            "returning": graph::RETURNING,
            "compact_from": recovery::COMPACT_FROM,
            "lean_from": recovery::LEAN_FROM,
            "chained_from": recovery::CHAINED_FROM,
            "own_claims_from": recovery::OWN_CLAIMS_FROM,
            "bound_base_from": recovery::BOUND_BASE_FROM,
            "signed_from": recovery::SIGNED_FROM,
            "leaf_from": recovery::LEAF_FROM,
            "pi1_alone_from": recovery::PI1_ALONE_FROM,
            "disclose_by_from": recovery::DISCLOSE_BY_FROM,
            "slim_from": recovery::SLIM_FROM,
            "wide_from": recovery::WIDE_FROM,
            "tx_lock_from": recovery::TX_LOCK_FROM,
            "point_locks_from": recovery::POINT_LOCKS_FROM,
            "funding_vout": FUNDING_VOUT,
            "anchor_vout": ANCHOR_VOUT,
            "slot_vout": SLOT_VOUT,
            "purse_vout": PURSE_VOUT,
            "slot_sats": SLOT.to_sat(),
            "anchor_sats": ANCHOR.to_sat(),
            "floor_rate": FLOOR_RATE,
            "post_csv": POST_CSV,
        }),
    );

    let programs = [[0xa1u8; 32], [0xb2; 32], [0xc3; 32]];
    let trust = |before: Option<[u8; 32]>, before_points: Option<[u8; 32]>| Trust {
        program: programs[2],
        before,
        before_points,
        ..Trust::mock()
    };
    for (label, t) in [
        ("three", trust(Some(programs[0]), Some(programs[1]))),
        ("one", trust(None, None)),
    ] {
        for id in [5u32, 16, 19, 20, 21, 22, u32::MAX] {
            f.vector(
                &format!("program-for/{label}/id-{id}"),
                "The program of each id",
                json!({
                    "program": h(t.program),
                    "before_tx_locks": t.before.map(h),
                    "before_point_locks": t.before_points.map(h),
                    "id": id,
                }),
                json!({ "program": h(t.program_for(id)) }),
            );
        }
    }

    let bytes = Raw::new(&parts(15)).bytes;
    assert!(!recovery::supported(15));
    let (base, holder, hub) = (
        Base::from_bytes(&bytes).unwrap(),
        HolderKeys::derive(&ALICE, &OPENING),
        HubKeys::for_graph(&HUB_SECRET, 15),
    );
    assert!(build(&base, &holder.public(), &hub.public(), draft_hmsg(KEPT)).is_err());
    f.vector(
        "build/id-15",
        "The lowest graph and unknown ids",
        json!({ "base": h(&bytes) }),
        json!({ "valid": false }),
    );
}

fn carriers(f: &mut File) {
    let holder = HolderKeys::derive(&ALICE, &OPENING);
    let key = &holder.party.payment;
    let x = key.x_only_public_key().0.serialize();
    let section = "Publication: C and P";
    let case = |f: &mut File, name: &str, bytes: Vec<u8>| {
        let script = envelope_script(&x, &bytes).unwrap();
        let tree = envelope_tree(key, &bytes).unwrap();
        assert_eq!(tree.leaf("envelope").unwrap().script.as_bytes(), script);
        f.vector(
            name,
            section,
            json!({ "key": h(x), "bytes": h(&bytes) }),
            json!({
                "script": h(&script),
                "script_pubkey": h(tree.script_pubkey().as_bytes()),
            }),
        );
    };
    case(f, "envelope/empty", vec![]);
    case(f, "envelope/one-byte-1", vec![1]);
    case(f, "envelope/one-byte-16", vec![16]);
    case(f, "envelope/one-byte-17", vec![17]);
    case(f, "envelope/one-byte-0", vec![0]);
    case(f, "envelope/one-byte-0x81", vec![0x81]);
    case(f, "envelope/two-bytes", vec![0x81, 0x01]);
    case(f, "envelope/75-bytes", vec![0xab; 75]);
    case(f, "envelope/76-bytes", vec![0xab; 76]);
    case(f, "envelope/255-bytes", vec![0xab; 255]);
    case(f, "envelope/256-bytes", vec![0xab; 256]);
    case(f, "envelope/520-bytes", vec![0xab; 520]);
    case(
        f,
        "envelope/521-bytes-last-chunk-1",
        [vec![0xab; 520], vec![5]].concat(),
    );

    let section = "request";
    for (name, item) in [
        ("empty", vec![]),
        ("zero", vec![0]),
        ("one", vec![1]),
        ("fifteen", vec![15]),
        ("sixteen", vec![16]),
        ("two-bytes-255", vec![0xff, 0]),
        ("four-bytes", vec![1, 0, 0, 0]),
        ("negative-zero", vec![0x80]),
        ("negative-zero-4-bytes", vec![0, 0, 0, 0x80]),
        ("negative", vec![0x81]),
        ("negative-multi-byte", vec![1, 0x80]),
        ("five-bytes", vec![1, 0, 0, 0, 0]),
    ] {
        let output = match script_digit(&item) {
            Some(digit) => json!({ "valid": true, "digit": digit }),
            None => json!({ "valid": false }),
        };
        f.vector(
            &format!("script-digit/{name}"),
            section,
            json!({ "item": h(&item) }),
            output,
        );
    }
}

fn graphs(f: &mut File) {
    for id in [OLD, SLIM] {
        let c = open(parts(id));
        graph_vector(f, &format!("graph/id-{id}"), &c);
        folds(f, &c, id);
        endings(f, &c, id);
        if id == SLIM {
            fees(f, &c);
        }
    }
}

#[test]
fn contract() {
    let mut f = File::new("07-contract", "07-contract.md");
    bases(&mut f);
    fundable(&mut f);
    pools(&mut f);
    words(&mut f);
    keys(&mut f);
    graphs(&mut f);
    buildable(&mut f);
    versions(&mut f);
    carriers(&mut f);
    f.check();
}
