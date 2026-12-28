//! `08-opening-hub.json`: chapter 08, `docs/spec/08-opening.md`, the parts
//! `apps/contracts` defines (the Offer, the price, the Opening, the frames,
//! the closing together, the funded notes and the setup's status). The
//! messages of `crates/licash-contract` are in `08-opening.json`.

use crate::harness::File;
use hex::encode as h;
use k256::Scalar;
use licash::{
    chain::Checkpoint,
    crypto::{
        generator_mul, schnorr_sign, schnorr_verify, tagged_hash, x_only_pub, Point, Signature,
    },
    note::IssuerKeys,
    spend::ChainProfile,
    value::{own_lock_context, public_prove, public_verify, Opening, PublicProof},
};
use licash_contract::{
    keys::HolderKeys,
    opening::Quote,
    wire::{CloseOffer, Envelope, FundedNotes, Kind, Open, Wanted, Writer},
};
use licash_contracts::{
    fold_ask_digest,
    hub::terms::{step, Range, Timing, RANGE},
    setup::{Part, Status},
    FoldAsk, FoldOffer, Frame, FundedAsk, FundedIssued, Offer, Opening as Opened, FOLD, FOLD_CLAIM,
};
use lichen_btc::bitcoin::{
    hashes::{sha256, Hash},
    Amount, OutPoint, ScriptBuf, TxOut, Txid,
};
use serde_json::{json, Value};

const ALICE: [u8; 32] = [1; 32];
const OPENING_ID: [u8; 32] = [9; 32];
const COIN_SECRET: u64 = 7;
const PAYMENT_SECRET: u64 = 11;

fn hub_seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn scalar(n: u64) -> Scalar {
    Scalar::from(n)
}

fn point(n: u64) -> Point {
    Point::from_projective(&generator_mul(&scalar(n)))
}

const PROFILES: [(&str, ChainProfile); 4] = [
    ("regtest", ChainProfile::Core30DefaultRegtest),
    ("signet", ChainProfile::Core30Signet),
    ("mainnet", ChainProfile::Core30Mainnet),
    ("mutinynet", ChainProfile::Mutinynet),
];

fn timing(name: &str) -> Timing {
    let profile = PROFILES.iter().find(|p| p.0 == name).unwrap().1;
    Timing::of(profile, RANGE).unwrap()
}

fn quote_of(timing: &Timing, name: &str, cap: u32, blocks: u32, funded: u32) -> Quote {
    let profile = PROFILES.iter().find(|p| p.0 == name).unwrap().1;
    timing.quote_for(
        IssuerKeys::from_seed(&hub_seed(), 0).keyset().clone(),
        Checkpoint::genesis(profile).unwrap(),
        cap,
        blocks,
        funded,
    )
}

fn offer_of(timing: &Timing, quote: Quote) -> Offer {
    Offer {
        bounds: timing.bounds(&quote),
        quote,
    }
}

fn quote_bytes(q: &Quote) -> Vec<u8> {
    let mut w = Writer::default();
    w.quote(q);
    w.0
}

fn terms(f: &mut File) {
    let section = "The Offer";
    for (name, _) in PROFILES {
        let t = timing(name);
        let blocks = t.range().min_blocks;
        let quote = quote_of(&t, name, 131_071, blocks, 12);
        let offer = offer_of(&t, quote.clone());
        let bytes = offer.encode();
        let read = Offer::decode(&bytes).unwrap();
        assert_eq!(read.encode(), bytes);
        let l = quote.chain.checkpoint.to_bytes().len();
        assert_eq!(bytes.len(), 428 + l);
        let g = &quote.graph;
        f.vector(
            &format!("terms/{name}"),
            section,
            json!({ "blocks": blocks, "cap": quote.cap, "funded": 12, "profile": name }),
            json!({
                "answer_window": g.answer_window, "assert_window": g.assert_window,
                "bits": g.bits, "bounds_response_window": offer.bounds.response_window,
                "challenge_window": g.challenge_window, "contest_window": g.contest_window,
                "funding_depth": quote.chain.funding_depth, "id": g.id,
                "instances": quote.recipe.instances, "kept": quote.recipe.kept,
                "length": bytes.len(), "lock": offer.bounds.lock,
                "max_headers": quote.chain.max_headers,
                "max_rate_sat_per_kvb": dec(quote.fees.max_rate_sat_per_kvb),
                "offer": h(&bytes), "opening_fee_quote": dec(quote.fees.opening_fee_quote),
                "publication_window": g.publication_window,
                "reserve_alice": dec(g.reserve_alice), "reserve_hub": dec(g.reserve_hub),
                "to_self_delay": g.to_self_delay, "work_depth": quote.chain.work_depth,
            }),
        );
    }
    let t = timing("regtest").with_before_slim();
    let quote = quote_of(&t, "regtest", 131_071, 200, 12);
    f.vector(
        "terms/regtest-before-slim",
        section,
        json!({ "blocks": 200, "cap": 131_071, "funded": 12, "profile": "regtest", "slim": false }),
        json!({
            "id": quote.graph.id, "offer": h(offer_of(&t, quote.clone()).encode()),
            "reserve_alice": dec(quote.graph.reserve_alice),
        }),
    );

    let t = timing("regtest");
    let good = offer_of(&t, quote_of(&t, "regtest", 131_071, 200, 12)).encode();
    for (name, bytes) in [
        ("truncated", good[..good.len() - 1].to_vec()),
        ("trailing-byte", [good.clone(), vec![0]].concat()),
        (
            "quote-only",
            quote_bytes(&quote_of(&t, "regtest", 131_071, 200, 12)),
        ),
    ] {
        assert!(Offer::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("offer/read-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
}

fn prices(f: &mut File) {
    let section = "How a hub prices a contract";
    for (name, ppm, sats, blocks, year_blocks) in [
        ("year", 50_000u32, 100_000u32, 52_560u32, 52_560u32),
        ("half-year", 50_000, 100_000, 26_280, 52_560),
        ("rounds-down", 50_000, 131_071, 1_000, 52_560),
        ("zero-year-counts-as-one", 1, 1_000_000, 1, 0),
        ("saturates", u32::MAX, u32::MAX, u32::MAX, 1),
    ] {
        f.vector(
            &format!("rate/{name}"),
            section,
            json!({ "blocks": blocks, "ppm": ppm, "sats": sats, "year_blocks": year_blocks }),
            json!({ "rate": dec(licash_api::rate(ppm, sats, blocks, year_blocks)) }),
        );
    }

    let funded_range = Range {
        ppm_year_funded: 10_000,
        ..RANGE
    };
    let regtest = ChainProfile::Core30DefaultRegtest;
    let cases: Vec<(&str, Timing, u32, u32, u32)> = vec![
        ("step-0", timing("regtest"), 262_143, 52_560, 0),
        ("step-0-funded", timing("regtest"), 262_143, 52_560, 100_000),
        (
            "funded-above-cap",
            timing("regtest"),
            131_071,
            52_560,
            200_000,
        ),
        ("step-2", timing("regtest").at_step(2), 262_143, 52_560, 0),
        ("step-4", timing("regtest").at_step(4), 262_143, 52_560, 0),
        (
            "step-9-is-4",
            timing("regtest").at_step(9),
            262_143,
            52_560,
            0,
        ),
        (
            "ppm-year-funded",
            Timing::of(regtest, funded_range).unwrap().at_step(1),
            262_143,
            52_560,
            100_000,
        ),
        (
            "own-setup-step-2",
            timing("regtest")
                .with_own_setup_fee(Some(2_000))
                .own_setup()
                .unwrap()
                .at_step(2),
            262_143,
            52_560,
            0,
        ),
        ("mutinynet-year", timing("mutinynet"), 262_143, 525_600, 0),
    ];
    for (name, t, cap, blocks, funded) in cases {
        let range = t.range();
        let fee = range.fee(cap, blocks, funded);
        assert_eq!(t.price(cap, blocks, funded), range.reserve + fee.total());
        f.vector(
            &format!("fee/{name}"),
            section,
            json!({
                "blocks": blocks, "cap": cap, "funded": funded, "fee": dec(range.fee),
                "ppm_year": range.ppm_year, "ppm_year_funded": range.ppm_year_funded,
                "year_blocks": range.year_blocks,
            }),
            json!({
                "interest": dec(fee.interest), "interest_funded": dec(fee.interest_funded),
                "opening": dec(fee.opening), "opening_fee_quote": dec(fee.total()),
            }),
        );
    }

    for (live, max) in [
        (0usize, 32usize),
        (15, 32),
        (16, 32),
        (20, 32),
        (24, 32),
        (28, 32),
        (31, 32),
        (32, 32),
        (40, 32),
    ] {
        f.vector(
            &format!("surcharge/live-{live}-of-{max}"),
            section,
            json!({ "live": live, "max": max }),
            json!({ "step": step(live, max) }),
        );
    }

    for cap in [
        131_070u32,
        131_071,
        131_582,
        131_583,
        262_142,
        262_143,
        262_443,
        262_655,
        (1 << 31) - 1,
        1 << 31,
    ] {
        f.vector(
            &format!("cap/{cap}"),
            "The request",
            json!({ "cap": cap }),
            json!({ "bits": licash_api::payout_bits(cap), "valid": licash_api::is_cap(cap) }),
        );
    }
}

fn holder_open() -> Open {
    let keys = HolderKeys::derive(&ALICE, &OPENING_ID);
    let party = keys.party.public();
    let coin = TxOut {
        value: Amount::from_sat(100_000),
        script_pubkey: ScriptBuf::from_bytes(
            [&[0x51, 0x20][..], &x_only_pub(&scalar(COIN_SECRET))].concat(),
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
            ephemeral: point(3),
            outputs: vec![
                licash::spend::FundedOutput::new(point(4), licash::Msat::sats(12)).unwrap(),
            ],
        },
        close: CloseOffer {
            script: ScriptBuf::new(),
            fee: 0,
        },
        setup: None,
    }
}

fn opening(f: &mut File) {
    let section = "Open";
    let t = timing("regtest");
    let quote = quote_of(&t, "regtest", 131_071, 200, 12);
    let envelope = Envelope {
        kind: Kind::Open,
        id: OPENING_ID,
        body: holder_open().encode(),
    }
    .to_bytes_for(quote.graph.id);
    let digest = Opened::digest(&quote, &envelope);
    let quote_hash = sha256::Hash::hash(&quote_bytes(&quote)).to_byte_array();
    let open_hash = sha256::Hash::hash(&envelope).to_byte_array();
    assert_eq!(
        digest,
        tagged_hash("licash/contract-open/v1", &[&quote_hash, &open_hash])
    );
    let coin_key = x_only_pub(&scalar(COIN_SECRET));
    let verifies = |digest: &[u8; 32], sig: &[u8]| {
        let sig: [u8; 64] = sig.try_into().unwrap();
        schnorr_verify(&coin_key, digest, &Signature(sig)).is_ok()
    };
    let name = "opening/signed";
    let signature = f
        .kept(name, "signature")
        .filter(|s| s.len() == 64 && verifies(&digest, s))
        .unwrap_or_else(|| {
            schnorr_sign(&scalar(COIN_SECRET), &digest)
                .unwrap()
                .0
                .to_vec()
        });
    assert!(verifies(&digest, &signature));
    let opening = Opened {
        quote: quote.clone(),
        open: envelope.clone(),
        signature: signature.clone().try_into().unwrap(),
    };
    let bytes = opening.encode();
    assert_eq!(Opened::decode(&bytes).unwrap().encode(), bytes);
    f.vector(
        name,
        section,
        json!({
            "coin_key": h(coin_key), "open": h(&envelope), "quote": h(quote_bytes(&quote)),
            "signature": h(&signature),
        }),
        json!({ "bytes": h(&bytes), "digest": h(digest), "valid": true }),
    );

    let mut other_quote = quote.clone();
    other_quote.cap += 1;
    let mut other_open = envelope.clone();
    *other_open.last_mut().unwrap() ^= 1;
    for (name, quote, open) in [
        ("other-quote", other_quote, envelope.clone()),
        ("other-open", quote.clone(), other_open),
    ] {
        let digest = Opened::digest(&quote, &open);
        assert!(!verifies(&digest, &signature), "{name}");
        f.vector(
            &format!("opening/signature-{name}"),
            section,
            json!({
                "coin_key": h(coin_key), "open": h(&open), "quote": h(quote_bytes(&quote)),
                "signature": h(&signature),
            }),
            json!({ "digest": h(digest), "valid": false }),
        );
    }
    for (name, bytes) in [
        ("truncated", bytes[..bytes.len() - 1].to_vec()),
        ("trailing-byte", [bytes.clone(), vec![0]].concat()),
    ] {
        assert!(Opened::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("opening/read-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
}

fn frames(f: &mut File) {
    let section = "The envelope";
    let one = Frame::Message(vec![1, 2, 3]);
    let two = [one.clone(), Frame::Message(vec![])];
    for (name, list) in [
        ("none", vec![]),
        ("one", vec![one.clone()]),
        ("two", two.to_vec()),
    ] {
        let bytes = Frame::encode_all(&list);
        assert_eq!(Frame::decode_all(&bytes).unwrap(), list);
        f.vector(
            &format!("frames/{name}"),
            section,
            json!({ "messages": list.iter().map(|Frame::Message(m)| h(m)).collect::<Vec<_>>() }),
            json!({ "bytes": h(&bytes) }),
        );
    }
    let good = Frame::encode_all(&[one]);
    let mut tag = good.clone();
    tag[4] = 1;
    for (name, bytes) in [
        ("tag-1", tag),
        ("trailing-byte", [good.clone(), vec![0]].concat()),
        ("truncated", good[..good.len() - 1].to_vec()),
        ("count-past-message", 5u32.to_be_bytes().to_vec()),
    ] {
        assert!(Frame::decode_all(&bytes).is_err(), "{name}");
        f.vector(
            &format!("frames/read-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
}

fn nonce(a: u64, b: u64) -> [u8; 66] {
    [point(a).0, point(b).0].concat().try_into().unwrap()
}

fn note(n: u64) -> [u8; 64] {
    [
        x_only_pub(&scalar(2 * n + 100)),
        x_only_pub(&scalar(2 * n + 101)),
    ]
    .concat()
    .try_into()
    .unwrap()
}

fn fold(f: &mut File) {
    let section = "What is signed";
    let id = [0x42u8; 32];
    let payment_key = x_only_pub(&scalar(PAYMENT_SECRET));
    let ask = FoldAsk {
        nonce: nonce(5, 6),
        amount: 1_000,
        notes: vec![note(1), note(2)],
    };
    let asked = ask.encode();
    assert_eq!(FoldAsk::decode(&asked).unwrap(), ask);
    let signed = |f: &File, name: &str, route: &str, asked: &[u8]| {
        let digest = fold_ask_digest(&id, route, asked);
        let verifies = |sig: &[u8]| {
            let sig: [u8; 64] = sig.try_into().unwrap();
            schnorr_verify(&payment_key, &digest, &Signature(sig)).is_ok()
        };
        let signature = f
            .kept(name, "signature")
            .filter(|s| s.len() == 64 && verifies(s))
            .unwrap_or_else(|| {
                schnorr_sign(&scalar(PAYMENT_SECRET), &digest)
                    .unwrap()
                    .0
                    .to_vec()
            });
        assert!(verifies(&signature));
        (digest, signature)
    };
    let name = "fold/ask-claim";
    let (digest, signature) = signed(f, name, FOLD_CLAIM, &asked);
    f.vector(
        name,
        section,
        json!({
            "asked": h(&asked), "id": h(id), "payment_key": h(payment_key),
            "route": FOLD_CLAIM, "signature": h(&signature),
        }),
        json!({
            "body": h([asked.clone(), signature.clone()].concat()), "digest": h(digest),
            "valid": true,
        }),
    );
    let other = fold_ask_digest(&id, FOLD, &asked);
    assert_ne!(other, digest);
    assert!(schnorr_verify(
        &payment_key,
        &other,
        &Signature(signature.clone().try_into().unwrap())
    )
    .is_err());
    f.vector(
        "fold/ask-claim-signed-for-the-other-route",
        section,
        json!({
            "asked": h(&asked), "id": h(id), "payment_key": h(payment_key),
            "route": FOLD, "signature": h(&signature),
        }),
        json!({ "digest": h(other), "valid": false }),
    );
    let name = "fold/ask-without-claim";
    let bare = nonce(7, 8);
    let (digest, signature) = signed(f, name, FOLD, &bare);
    f.vector(
        name,
        section,
        json!({
            "asked": h(bare), "id": h(id), "payment_key": h(payment_key),
            "route": FOLD, "signature": h(&signature),
        }),
        json!({
            "body": h([bare.to_vec(), signature.clone()].concat()), "digest": h(digest),
            "valid": true,
        }),
    );

    let section = "Routes and bodies";
    f.vector(
        "fold/ask-two-notes",
        section,
        json!({
            "amount": ask.amount, "nonce": h(ask.nonce),
            "notes": ask.notes.iter().map(h).collect::<Vec<_>>(),
        }),
        json!({ "bytes": h(&asked), "length": asked.len() }),
    );
    let many = FoldAsk {
        notes: (0..64).map(note).collect(),
        ..ask.clone()
    };
    let bytes = many.encode();
    assert_eq!(FoldAsk::decode(&bytes).unwrap(), many);
    f.vector(
        "fold/ask-64-notes",
        section,
        json!({
            "amount": many.amount, "nonce": h(many.nonce),
            "notes": many.notes.iter().map(h).collect::<Vec<_>>(),
        }),
        json!({ "bytes": h(&bytes), "length": bytes.len() }),
    );
    let head = [ask.nonce.to_vec(), 1_000u32.to_be_bytes().to_vec()].concat();
    for (name, bytes) in [
        (
            "no-notes",
            [head.clone(), 0u16.to_be_bytes().to_vec()].concat(),
        ),
        (
            "65-notes",
            [head.clone(), 65u16.to_be_bytes().to_vec()].concat(),
        ),
        ("trailing-byte", [asked.clone(), vec![0]].concat()),
        ("truncated", asked[..asked.len() - 1].to_vec()),
        (
            "count-past-bytes",
            [head.clone(), 3u16.to_be_bytes().to_vec(), note(1).to_vec()].concat(),
        ),
    ] {
        assert!(FoldAsk::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("fold/read-ask-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }

    let offer = FoldOffer {
        nonce: nonce(9, 10),
        fee: 1_234,
    };
    let bytes = offer.encode();
    assert_eq!(
        (FoldOffer::decode(&bytes).unwrap(), bytes.len()),
        (offer, 74)
    );
    f.vector(
        "fold/offer",
        section,
        json!({ "fee": dec(1_234), "nonce": h(offer.nonce) }),
        json!({ "bytes": h(&bytes), "length": 74 }),
    );
    for (name, bytes) in [
        ("73-bytes", bytes[..73].to_vec()),
        ("75-bytes", [bytes.clone(), vec![0]].concat()),
    ] {
        assert!(FoldOffer::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("fold/read-offer-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
}

fn funded(f: &mut File) {
    let section = "Funded notes";
    let seed = [0x33u8; 32];
    let preimage = FundedAsk::preimage_of(&seed, &OPENING_ID);
    assert_eq!(
        preimage,
        tagged_hash("licash/funded-preimage/v2", &[&seed, &OPENING_ID])
    );
    let hash = sha256::Hash::hash(&preimage).to_byte_array();
    let context = own_lock_context(&hash);
    assert_eq!(
        context,
        tagged_hash("licash/value/public", &[b"lock", &[0], &hash])
    );
    f.vector(
        "funded/preimage",
        section,
        json!({ "contract_seed": h(seed), "opening_id": h(OPENING_ID) }),
        json!({ "context": h(context), "lock_hash": h(hash), "preimage": h(preimage) }),
    );

    let keys = IssuerKeys::from_seed(&hub_seed(), 0);
    let ks = *keys.keyset().value();
    let amounts = [5_000u64, 7_000];
    let openings: Vec<Opening> = amounts
        .iter()
        .enumerate()
        .map(|(i, v)| Opening {
            v: *v,
            owner: x_only_pub(&scalar(3 + i as u64)),
            hold: x_only_pub(&scalar(5)),
            s: scalar(7 + i as u64),
        })
        .collect();
    let mut outputs = Vec::new();
    let mut inputs = Vec::new();
    let mut proofs = Vec::new();
    for (i, op) in openings.iter().enumerate() {
        let commitment = op.commitment(&ks);
        let verifies = |b: &[u8]| {
            PublicProof::from_bytes(b).is_ok_and(|p| {
                public_verify(&ks, &context, i as u32, op.v, &commitment, &p).is_ok()
            })
        };
        let proof = f
            .kept("funded/ask", &format!("proof_{i}"))
            .filter(|b| verifies(b))
            .map(|b| PublicProof::from_bytes(&b).unwrap())
            .unwrap_or_else(|| public_prove(&ks, &context, i as u32, op));
        assert!(verifies(&proof.to_bytes()));
        let masked = 0x1000 + i as u64;
        inputs.push(json!({
            "C": h(commitment.0), "amount": dec(op.v), "masked": dec(masked),
        }));
        proofs.push(h(proof.to_bytes()));
        outputs.push((masked, proof));
    }
    let ask = FundedAsk { preimage, outputs };
    let bytes = ask.encode();
    let read = FundedAsk::decode(&bytes).unwrap();
    assert_eq!(read.encode(), bytes);
    assert_eq!(bytes.len(), 32 + 4 + 104 * 2);
    f.vector(
        "funded/ask",
        section,
        json!({
            "keyset": h(keys.keyset().value().to_bytes()), "outputs": inputs,
            "preimage": h(preimage),
            "proof_0": proofs[0], "proof_1": proofs[1],
        }),
        json!({ "bytes": h(&bytes), "length": bytes.len(), "valid": true }),
    );
    let head = |count: u32| [preimage.to_vec(), count.to_be_bytes().to_vec()].concat();
    for (name, bytes) in [
        ("17-outputs", head(17)),
        ("count-past-bytes", head(2)),
        ("trailing-byte", [bytes.clone(), vec![0]].concat()),
        ("truncated", bytes[..bytes.len() - 1].to_vec()),
    ] {
        assert!(FundedAsk::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("funded/read-ask-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
    let issued = FundedIssued {
        lock: [0x51; 32],
        preimage,
    };
    let bytes = issued.encode();
    assert_eq!(FundedIssued::decode(&bytes).unwrap(), issued);
    f.vector(
        "funded/issued",
        section,
        json!({ "lock": h(issued.lock), "preimage": h(preimage) }),
        json!({ "bytes": h(&bytes), "length": 64 }),
    );
    for (name, bytes) in [
        ("63-bytes", bytes[..63].to_vec()),
        ("65-bytes", [bytes.clone(), vec![0]].concat()),
    ] {
        assert!(FundedIssued::decode(&bytes).is_err(), "{name}");
        f.vector(
            &format!("funded/read-issued-{name}"),
            section,
            json!({ "bytes": h(&bytes) }),
            valid(false),
        );
    }
}

fn setups(f: &mut File) {
    let statuses = [
        ("unpaid", Status::Unpaid, json!({ "state": "unpaid" })),
        ("absent", Status::Absent, json!({ "state": "absent" })),
        (
            "uploading-none",
            Status::Uploading { parts: vec![] },
            json!({ "parts": [], "state": "uploading" }),
        ),
        (
            "uploading-phase1",
            Status::Uploading {
                parts: vec![Part::Phase1],
            },
            json!({ "parts": ["phase1"], "state": "uploading" }),
        ),
        ("queued", Status::Queued, json!({ "state": "queued" })),
        (
            "verifying",
            Status::Verifying,
            json!({ "state": "verifying" }),
        ),
        ("testing", Status::Testing, json!({ "state": "testing" })),
        ("ready", Status::Ready, json!({ "state": "ready" })),
        (
            "failed",
            Status::Failed {
                reason: "its transcript is of another key".into(),
            },
            json!({ "reason": "its transcript is of another key", "state": "failed" }),
        ),
    ];
    for (name, status, expected) in statuses {
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json, expected, "{name}");
        assert_eq!(
            serde_json::from_value::<Status>(json.clone()).unwrap(),
            status
        );
        f.vector(
            &format!("status/{name}"),
            "Status",
            json!({ "state": name }),
            json!({ "json": json }),
        );
    }
    for (name, body) in [
        ("unknown-state", json!({ "state": "paid" })),
        ("uppercase-state", json!({ "state": "Ready" })),
        ("uploading-without-parts", json!({ "state": "uploading" })),
        (
            "unknown-part",
            json!({ "parts": ["phase3"], "state": "uploading" }),
        ),
        ("failed-without-reason", json!({ "state": "failed" })),
        ("no-state", json!({})),
    ] {
        assert!(
            serde_json::from_value::<Status>(body.clone()).is_err(),
            "{name}"
        );
        f.vector(
            &format!("status/read-{name}"),
            "Status",
            json!({ "json": body }),
            valid(false),
        );
    }
    for part in Part::ALL {
        let sizes = part.sizes(lichen_babe::Suite::Bn254);
        f.vector(
            &format!("part/{}", part.name()),
            "Parts",
            json!({ "part": part.name() }),
            json!({ "largest": dec(*sizes.end()), "smallest": dec(*sizes.start()) }),
        );
    }
    f.vector(
        "part/unknown",
        "Parts",
        json!({ "part": "phase3" }),
        valid(Part::parse("phase3").is_some()),
    );
}

#[test]
fn opening_hub() {
    let mut f = File::new("08-opening-hub", "08-opening.md");
    terms(&mut f);
    prices(&mut f);
    opening(&mut f);
    frames(&mut f);
    fold(&mut f);
    funded(&mut f);
    setups(&mut f);
    f.check();
}
