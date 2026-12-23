use crate::reveal::{
    check_presigs, complete, extract_wots, points, read_wots, reveal_args_wots, wots_assert_verify,
    wots_digits, wots_params, wots_reveal_verify, AdaptorKeys, WotsKey, WOTS_BYTES,
};
use crate::setup::{self, Secret, DIGITS};
use crate::vsss::{self, scalar};
use crate::{gadget, we};
use lichen_btc::bitcoin::opcodes::all::*;
use lichen_btc::bitcoin::script::Builder;
use lichen_btc::bitcoin::Witness;
use lichen_btc::bitcoin::{absolute, Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxOut};
use lichen_btc::keys::{xonly, Seed};
use lichen_btc::regtest::Regtest;
use lichen_btc::script::BuilderExt;
use lichen_btc::secp256k1::SECP256K1;
use lichen_btc::sighash::{sign_tapscript, tapscript_sighash};
use lichen_btc::taptree::{Leaf, TapTree};
use lichen_btc::tx::{build_tx, Timelock};
use lichen_btc::witness::{witness_args_consumption_order, WitnessStack};
use lichen_wots::{WotsPublic, WotsSecret};
use rand_chacha::ChaCha20Rng;
use rand_core::{RngCore, SeedableRng};

const WOTS_ELEMENTS: usize = 2 * (2 * WOTS_BYTES as usize + 3);

fn one_leaf(name: &str, script: ScriptBuf) -> TapTree {
    TapTree::new(vec![Leaf::new(name, script, Timelock::NONE)]).unwrap()
}

fn spend(prev: OutPoint, value: Amount, to: ScriptBuf) -> Transaction {
    build_tx(
        &[(prev, Sequence::MAX)],
        vec![TxOut {
            value,
            script_pubkey: to,
        }],
        absolute::LockTime::ZERO,
    )
}

fn witness(args: &[Vec<u8>], tree: &TapTree, name: &str) -> Witness {
    let mut w = WitnessStack::new();
    w.extend(args.iter().cloned());
    w.build(
        &tree.leaf(name).unwrap().script,
        &tree.control_block(name).unwrap(),
    )
}

fn try_spend(rt: &Regtest, script: ScriptBuf, args: &[Vec<u8>]) -> Result<u64, String> {
    let tree = one_leaf("leaf", script);
    let (funded, _) = rt
        .fund(&tree.script_pubkey(), Amount::from_sat(100_000))
        .unwrap();
    let mut tx = spend(funded, Amount::from_sat(40_000), tree.script_pubkey());
    tx.input[0].witness = witness(args, &tree, "leaf");
    rt.test_accept(&tx)
}

fn sample_digits(last: u8) -> Vec<u8> {
    let mut digits: Vec<u8> = (0..DIGITS).map(|i| ((i * 7 + i / 3) % 4) as u8).collect();
    digits[DIGITS - 1] = last;
    digits
}

fn message(digits: &[u8]) -> Vec<u8> {
    let key = WotsKey::new(&Seed::from_label("message"));
    read_wots(&key.public(), &key.sign(digits))
        .unwrap()
        .message()
}

const BAD_PADDING: [u8; 4] = [0x01, 0x08, 0x10, 0x20];

#[test]
fn packing_round_trips_and_padding_is_canonical() {
    let raw = WotsSecret::from_entropy(wots_params(), [9; 32]);
    let pk = raw.public();
    for last in 0..4 {
        let digits = sample_digits(last);
        let msg = message(&digits);
        assert_eq!(msg.len(), 96);
        assert_eq!(msg[95], last << 6);
        let sig = read_wots(&pk, &raw.sign(&msg).unwrap().consumption_order()).unwrap();
        assert_eq!(wots_digits(&sig), digits);
        for flip in BAD_PADDING {
            let mut bad = msg.clone();
            bad[95] ^= flip;
            let sig = raw.sign(&bad).unwrap();
            assert!(pk.verify(&sig).is_ok());
            assert!(read_wots(&pk, &sig.consumption_order()).is_none());
        }
    }
}

#[test]
#[ignore = "needs bitcoind"]
fn a_wots_reveal_opens_a_kept_instance() {
    let (vk, public, proof) = crate::checked_fixture();
    let bits = gadget::input(&we::pi1(&proof));
    let digits = setup::digits(&bits);
    assert_eq!(digits.len(), DIGITS);

    let rng = &mut ChaCha20Rng::seed_from_u64(6);
    let (dealer, dealing) = vsss::deal(DIGITS, crate::N - crate::M, rng);
    let kept = setup::choose(crate::N, crate::M, rng);
    let opened: Vec<_> = (0..crate::N)
        .filter(|i| !kept.contains(i))
        .map(|i| (i as u64 + 1, dealer.shares(i as u64 + 1)))
        .collect();
    assert_eq!(opened.len(), 68);
    assert!(dealing.verify(&opened, rng));
    let index = kept[0] as u64 + 1;
    let mut seed = [0; 32];
    rng.fill_bytes(&mut seed);
    let (instance, msg) = setup::instance(&seed, &dealer.shares(index), &vk, &public);

    let (got, revealed) = mine(&dealer, &dealing, &digits);
    let got_bits: Vec<bool> = got.iter().flat_map(|d| [d & 1 == 1, d & 2 == 2]).collect();
    let secrets = selected(&got, &opened);
    assert_eq!(got_bits, bits);
    let result = setup::kept_msg(&instance, index, &secrets, &revealed, &got_bits, &proof).unwrap();
    assert_eq!(result, msg);
    assert!(instance.is_msg(&result));
}

pub fn mine(
    dealer: &vsss::Dealer,
    dealing: &vsss::Dealing,
    digits: &[u8],
) -> (Vec<u8>, Vec<Secret>) {
    let rt = Regtest::start_standard().unwrap();
    let prover = Seed::from_label("prover");
    let wots = WotsKey::new(&prover);
    let pk = wots.public();
    let akeys = AdaptorKeys::new(&prover, DIGITS);
    let verifier = Seed::from_label("verifier").keypair("challenge");
    let verifier_out = ScriptBuf::new_p2tr(SECP256K1, xonly(&verifier), None);

    let assert_script = |pk: &WotsPublic| {
        wots_assert_verify(Builder::new(), pk)
            .push_opcode(OP_PUSHNUM_1)
            .into_script()
    };
    let challenge_script = |pk: &WotsPublic| {
        wots_reveal_verify(Builder::new(), pk, &akeys.public())
            .checksig(&xonly(&verifier))
            .into_script()
    };

    let raw = WotsSecret::from_entropy(wots_params(), [9; 32]);
    let raw_pk = raw.public();
    let canonical = message(digits);
    let sig = raw.sign(&canonical).unwrap().consumption_order();
    try_spend(&rt, assert_script(&raw_pk), &sig).unwrap();
    for flip in BAD_PADDING {
        let mut bad = canonical.clone();
        bad[95] ^= flip;
        let mut args = raw.sign(&bad).unwrap().consumption_order();
        let err = try_spend(&rt, assert_script(&raw_pk), &args).unwrap_err();
        assert!(err.contains("NUMEQUALVERIFY"), "{err}");
        args.extend(vec![vec![1; 64]; DIGITS + 1]);
        let err = try_spend(&rt, challenge_script(&raw_pk), &args).unwrap_err();
        assert!(err.contains("NUMEQUALVERIFY"), "{err}");
    }

    let assert_tree = one_leaf("assert", assert_script(&pk));
    let challenge_tree = one_leaf("challenge", challenge_script(&pk));
    let (funded, _) = rt
        .fund(&assert_tree.script_pubkey(), Amount::from_sat(1_000_000))
        .unwrap();
    let mut assert_tx = spend(
        funded,
        Amount::from_sat(980_000),
        challenge_tree.script_pubkey(),
    );
    let challenge_prev = assert_tx.output[0].clone();
    let mut challenge_tx = spend(
        OutPoint {
            txid: assert_tx.compute_txid(),
            vout: 0,
        },
        Amount::from_sat(900_000),
        verifier_out,
    );

    let leaf = &challenge_tree.leaf("challenge").unwrap().script;
    let sighash = tapscript_sighash(
        &challenge_tx,
        0,
        std::slice::from_ref(&challenge_prev),
        leaf,
    )
    .unwrap();
    let pts = points(dealing);
    let presigs = akeys.presign(&sighash, &pts);
    assert!(check_presigs(&akeys.public(), &sighash, &pts, &presigs));

    assert_tx.input[0].witness = witness(&wots.sign(digits), &assert_tree, "assert");
    let assert_vsize = assert_tx.vsize();
    let (assert_id, _) = rt.send_and_confirm(&assert_tx).unwrap();

    let posted = witness_args_consumption_order(&rt.get_tx(&assert_id).unwrap().input[0].witness);
    let posted_sig = read_wots(&pk, &posted).unwrap();
    let read = wots_digits(&posted_sig);
    assert_eq!(read, digits);
    let secrets: Vec<Secret> = read
        .iter()
        .enumerate()
        .map(|(d, v)| dealer.reveal(d, *v))
        .collect();
    let sigs = complete(&presigs, &read, &secrets);
    let verifier_sig = sign_tapscript(
        &verifier,
        &challenge_tx,
        0,
        std::slice::from_ref(&challenge_prev),
        leaf,
    )
    .unwrap();
    let with_verifier = |sigs| {
        let mut args = reveal_args_wots(&posted_sig, sigs);
        args.push(verifier_sig.as_ref().to_vec());
        args
    };

    let last = DIGITS - 1;
    let other = read[last] ^ 1;
    let mut bad = sigs.clone();
    bad[last] = complete(&presigs[last..], &[other], &[dealer.reveal(last, other)])[0];
    challenge_tx.input[0].witness = witness(&with_verifier(&bad), &challenge_tree, "challenge");
    let err = rt.test_accept(&challenge_tx).unwrap_err();
    assert!(err.contains("Invalid Schnorr signature"), "{err}");

    let args = with_verifier(&sigs);
    assert_eq!(args.len(), WOTS_ELEMENTS + DIGITS + 1);
    challenge_tx.input[0].witness = witness(&args, &challenge_tree, "challenge");
    let challenge_vsize = challenge_tx.vsize();
    let (challenge_id, _) = rt.send_and_confirm(&challenge_tx).unwrap();
    println!(
        "assert: {assert_vsize} vB, leaf {} B; challenge_assert: {challenge_vsize} vB, leaf {} B, {} stack elements",
        assert_tree.leaf("assert").unwrap().script.len(),
        leaf.len(),
        args.len()
    );

    let mined = witness_args_consumption_order(&rt.get_tx(&challenge_id).unwrap().input[0].witness);
    let (got, revealed) = extract_wots(&pk, &presigs, &mined[..WOTS_ELEMENTS + DIGITS]).unwrap();
    assert_eq!(got, digits);
    assert_eq!(revealed, secrets);
    for (d, (v, t)) in got.iter().zip(&revealed).enumerate() {
        assert_eq!(
            k256::ProjectivePoint::GENERATOR * scalar(t).unwrap(),
            dealing.point(d, *v)
        );
    }

    (got, revealed)
}

pub fn selected(
    got: &[u8],
    opened: &[(u64, Vec<[Secret; setup::VALUES]>)],
) -> Vec<(u64, Vec<Secret>)> {
    opened
        .iter()
        .map(|(i, shares)| {
            let selected = shares.iter().zip(got).map(|(s, v)| s[*v as usize]);
            (*i, selected.collect())
        })
        .collect()
}
