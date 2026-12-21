//! A fixed provider's sweep of a deposit to a fallback address of the
//! wallet's, lifted to a package feerate by a child the wallet signs.

#[allow(dead_code)]
mod net;
#[allow(dead_code)]
#[path = "experiments/core.rs"]
mod regtest;
use licash_wallet::Msat;

use bitcoin::{
    absolute::LockTime,
    hashes::Hash,
    key::Secp256k1,
    secp256k1::{Message, XOnlyPublicKey},
    sighash::{Prevouts, SighashCache},
    transaction, Amount, FeeRate, OutPoint, ScriptBuf, Sequence, TapSighashType, Transaction, TxIn,
    TxOut, Txid, Witness,
};
use licash::spend::ChainProfile;
use licash_api::SpendFee;
use licash_wallet::{Error, Wallet};
use net::{Link, Net, HUB};

fn open(seed: u8) -> (Wallet<Link>, tempfile::TempDir) {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.sqlite");
    let wallet = Wallet::create(
        &path,
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net),
    )
    .unwrap();
    (wallet, dir)
}

fn rate(sat_per_vb: u64) -> FeeRate {
    FeeRate::from_sat_per_vb(sat_per_vb).unwrap()
}

#[test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
fn core_accepts_the_fixed_sweep_and_fee_child_as_a_package() {
    use bitcoin::consensus::{deserialize, encode::serialize_hex};
    use serde_json::json;
    let node = regtest::Core::new();
    let (wallet, _dir) = open(7);
    let address = wallet.fallback_address().unwrap();
    let coin = &node.rpc("miner", "listunspent", &[])[0];
    let amount = Amount::from_btc(coin["amount"].as_f64().unwrap()).unwrap();
    let inputs = json!([{"txid":coin["txid"],"vout":coin["vout"]}]);
    let outputs = json!([{address.to_string():(amount-Amount::from_sat(150)).to_btc()}]);
    let raw = node.rpc(
        "miner",
        "createrawtransaction",
        &[&inputs.to_string(), &outputs.to_string()],
    );
    let signed = node.rpc(
        "miner",
        "signrawtransactionwithwallet",
        &[raw.as_str().unwrap()],
    );
    let parent: Transaction =
        deserialize(&hex::decode(signed["hex"].as_str().unwrap()).unwrap()).unwrap();
    let child = wallet
        .fallback_child(&parent, amount, rate(12))
        .unwrap()
        .unwrap();
    let package = json!([serialize_hex(&parent), serialize_hex(&child)]);
    let result = node.rpc("miner", "submitpackage", &[&package.to_string()]);
    assert_eq!(result["package_msg"], "success", "{result}");
    node.mine(1);
    let output = node.rpc(
        "miner",
        "gettxout",
        &[&child.compute_txid().to_string(), "0"],
    );
    assert_eq!(output["confirmations"], 1);
}

/// A provider's signed sweep of `value` less its fee, paying `to`.
fn sweep(to: &ScriptBuf, input_value: u64, fee: u64) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([4; 32]), 1),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::from_slice(&[[1; 64]]),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(input_value - fee),
            script_pubkey: to.clone(),
        }],
    }
}

#[test]
fn fallback_child_signs_a_replaceable_spend_of_the_sweep_at_the_package_rate() {
    let (wallet, _dir) = open(7);
    let script = wallet.fallback_address().unwrap().script_pubkey();
    let parent = sweep(&script, 20_000, 1_000);
    let scripts = wallet.fallback_scripts().unwrap();

    let target = rate(50);
    let child = wallet
        .fallback_child(&parent, Amount::from_sat(20_000), target)
        .unwrap()
        .expect("the parent pays less than 50 sat/vB");

    assert_eq!(child.input.len(), 1);
    assert_eq!(
        child.input[0].previous_output,
        OutPoint::new(parent.compute_txid(), 0)
    );
    assert!(child.input[0].sequence.is_rbf());
    assert_eq!(child.output.len(), 1);
    assert_eq!(child.output[0].script_pubkey, script);

    let paid = 20_000 - child.output[0].value.to_sat();
    let wanted = target.fee_wu(parent.weight() + child.weight()).unwrap();
    assert_eq!(paid, wanted.to_sat());

    let secp = Secp256k1::verification_only();
    let prevouts = [parent.output[0].clone()];
    let sighash = SighashCache::new(&child)
        .taproot_key_spend_signature_hash(0, &Prevouts::All(&prevouts), TapSighashType::Default)
        .unwrap();
    assert_eq!(child.input[0].witness.len(), 1);
    let signature = bitcoin::taproot::Signature::from_slice(&child.input[0].witness[0]).unwrap();
    let key = XOnlyPublicKey::from_slice(&script.as_bytes()[2..]).unwrap();
    secp.verify_schnorr(
        &signature.signature,
        &Message::from_digest(sighash.to_byte_array()),
        &key,
    )
    .unwrap();

    assert_eq!(wallet.fallback_scripts().unwrap(), scripts);
    assert!(wallet.silent_coins().unwrap().is_empty());
}

#[test]
fn fallback_child_pays_more_for_a_higher_rate() {
    let (wallet, _dir) = open(7);
    let script = wallet.fallback_address().unwrap().script_pubkey();
    let parent = sweep(&script, 50_000, 500);
    let value = |sat_per_vb| {
        wallet
            .fallback_child(&parent, Amount::from_sat(50_000), rate(sat_per_vb))
            .unwrap()
            .unwrap()
            .output[0]
            .value
    };
    assert!(value(20) > value(40));
    assert!(value(40) > value(80));
}

#[test]
fn fallback_child_is_none_when_the_parent_pays_the_rate_alone() {
    let (wallet, _dir) = open(7);
    let script = wallet.fallback_address().unwrap().script_pubkey();
    let parent = sweep(&script, 20_000, 5_000);
    let at = |sat_per_vb| {
        wallet
            .fallback_child(&parent, Amount::from_sat(20_000), rate(sat_per_vb))
            .unwrap()
    };
    assert_eq!(at(1), None);
    assert_eq!(at(10), None);
    let exact = FeeRate::from_sat_per_kwu(5_000 * 1_000 / parent.weight().to_wu());
    assert_eq!(
        wallet
            .fallback_child(&parent, Amount::from_sat(20_000), exact)
            .unwrap(),
        None
    );
    assert!(at(60).is_some());
}

#[test]
fn fallback_child_is_none_when_it_would_leave_dust() {
    let (wallet, _dir) = open(7);
    let script = wallet.fallback_address().unwrap().script_pubkey();
    let dust = script.minimal_non_dust().to_sat();
    let parent = sweep(&script, 1_000, 100);
    let at = |sat_per_vb| {
        wallet
            .fallback_child(&parent, Amount::from_sat(1_000), rate(sat_per_vb))
            .unwrap()
    };
    assert_eq!(at(10_000), None);
    let first = at(1).unwrap();
    assert!(first.output[0].value.to_sat() >= dust);
    let none_from = (1..10_000).find(|r| at(*r).is_none()).unwrap();
    assert!(none_from > 1);
    let last = at(none_from - 1).unwrap();
    assert!(last.output[0].value.to_sat() >= dust);
}

#[test]
fn fallback_child_refuses_a_script_the_wallet_does_not_know() {
    let (wallet, _dir) = open(7);
    let (other, _other_dir) = open(9);
    let mine = wallet.fallback_address().unwrap().script_pubkey();
    let theirs = other.fallback_address().unwrap().script_pubkey();
    assert_ne!(mine, theirs);
    for script in [theirs, ScriptBuf::new_op_return([1u8; 4])] {
        let parent = sweep(&script, 20_000, 1_000);
        let refused = wallet.fallback_child(&parent, Amount::from_sat(20_000), rate(50));
        assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    }
}

#[test]
fn fallback_child_refuses_before_any_fallback_is_handed_out() {
    let (wallet, _dir) = open(7);
    let (other, _other_dir) = open(9);
    let theirs = other.fallback_address().unwrap().script_pubkey();
    let parent = sweep(&theirs, 20_000, 1_000);
    let refused = wallet.fallback_child(&parent, Amount::from_sat(20_000), rate(50));
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
}

#[test]
fn fallback_child_refuses_a_parent_of_another_shape_or_a_value_it_cannot_have() {
    let (wallet, _dir) = open(7);
    let script = wallet.fallback_address().unwrap().script_pubkey();
    let parent = sweep(&script, 20_000, 1_000);

    let mut two_outputs = parent.clone();
    two_outputs.output.push(parent.output[0].clone());
    let mut two_inputs = parent.clone();
    two_inputs.input.push(parent.input[0].clone());
    for odd in [two_outputs, two_inputs] {
        let refused = wallet.fallback_child(&odd, Amount::from_sat(20_000), rate(50));
        assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    }

    let refused = wallet.fallback_child(&parent, Amount::from_sat(10_000), rate(50));
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
}
