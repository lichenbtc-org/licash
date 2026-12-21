//! Disposable Bitcoin Core regtest. Only the providers use the test hub.
//! Run with `cargo test -p licash-wallet --test txlocks delayed -- --ignored`.
//!
//! The joint transaction transfers ownership in one block. The user must
//! retain the three scripts and keys, but can sleep through every delay.
//! The ingress input lets its owner force a conflict before the lock pays
//! by default. All inputs and outputs appear together on chain.
//!
//! Separate HTLCs share a secret. Its first disclosure lets everyone settle
//! even if the user misses a later payout. Script claims also reveal the link.
//! Core and the test hub have separate clocks. The hub sees selected events
//! and assumes provider recovery coverage as in the other txlock tests.
use super::*;
use bitcoin::{
    consensus::deserialize,
    opcodes::all::{OP_CHECKSIG, OP_CSV, OP_DROP},
    script::Builder,
    secp256k1::{Message, Secp256k1, SecretKey},
    sighash::SighashCache,
    Address, EcdsaSighashType, Network, PublicKey,
};
use serde_json::{json, Value};
use std::process::Command;

struct Core(String);

impl Drop for Core {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).output();
    }
}

impl Core {
    fn new() -> Self {
        let run = Command::new("docker")
            .args([
                "run",
                "-d",
                "--rm",
                "--network=none",
                "--entrypoint",
                "bitcoind",
                "bitcoin/bitcoin:32.1",
                "-regtest",
                "-listen=0",
                "-fallbackfee=0.0001",
            ])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let node = Self(String::from_utf8(run.stdout).unwrap().trim().to_owned());
        node.rpc("miner", "createwallet", &["miner"]);
        node.mine(101);
        node
    }

    fn rpc(&self, wallet: &str, method: &str, args: &[&str]) -> Value {
        let result = Command::new("docker")
            .args([
                "exec",
                &self.0,
                "bitcoin-cli",
                "-regtest",
                "-rpcwait",
                "-rpcwaittimeout=15",
                &format!("-rpcwallet={wallet}"),
                method,
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{method}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let text = String::from_utf8(result.stdout).unwrap();
        serde_json::from_str(text.trim()).unwrap_or_else(|_| json!(text.trim()))
    }

    fn mine(&self, blocks: u32) {
        self.rpc("miner", "-generate", &[&blocks.to_string()]);
    }

    fn check(&self, tx: &Transaction) -> Value {
        self.rpc(
            "miner",
            "testmempoolaccept",
            &[&json!([hex::encode(bytes(tx))]).to_string()],
        )[0]
        .clone()
    }

    fn send(&self, tx: &Transaction) {
        assert_eq!(
            self.rpc("miner", "sendrawtransaction", &[&hex::encode(bytes(tx))]),
            tx.compute_txid().to_string()
        );
    }
}

struct Payout {
    key: SecretKey,
    delay: u16,
    sats: u64,
}

impl Payout {
    fn script(&self) -> ScriptBuf {
        let key = PublicKey::new(self.key.public_key(&Secp256k1::new()));
        Builder::new()
            .push_int(self.delay.into())
            .push_opcode(OP_CSV)
            .push_opcode(OP_DROP)
            .push_key(&key)
            .push_opcode(OP_CHECKSIG)
            .into_script()
    }

    fn spend(&self, parent: &Transaction, vout: u32, sequence: u16, to: ScriptBuf) -> Transaction {
        let mut tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::new(parent.compute_txid(), vout),
                sequence: Sequence::from_height(sequence),
                ..Default::default()
            }],
            output: vec![TxOut {
                value: Amount::from_sat(self.sats - 500),
                script_pubkey: to,
            }],
        };
        let script = self.script();
        let digest = SighashCache::new(&tx)
            .p2wsh_signature_hash(
                0,
                &script,
                Amount::from_sat(self.sats),
                EcdsaSighashType::All,
            )
            .unwrap();
        let signature =
            Secp256k1::new().sign_ecdsa(&Message::from_digest(digest.to_byte_array()), &self.key);
        tx.input[0]
            .witness
            .push(bitcoin::ecdsa::Signature::sighash_all(signature).to_vec());
        tx.input[0].witness.push(script);
        tx
    }
}

fn destination(core: &Core, wallet: &str) -> Address {
    core.rpc(wallet, "getnewaddress", &[])
        .as_str()
        .unwrap()
        .parse::<Address<_>>()
        .unwrap()
        .require_network(Network::Regtest)
        .unwrap()
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn atomic_exchange_with_delayed_spends() {
    exchange(false).await;
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn missing_signature_allows_ingress_to_cancel() {
    exchange(true).await;
}

async fn exchange(cancel: bool) {
    let core = Core::new();
    let (net, ingress, providers) = coinjoin().await;
    let amounts = [70_000, 45_000, 85_000];
    let wallets = ["user", "a", "b", "c", "ingress"];
    let mut inputs = Vec::new();
    for (name, sats) in wallets
        .into_iter()
        .zip([200_000, amounts[0], amounts[1], amounts[2], 10_000])
    {
        core.rpc("miner", "createwallet", &[name]);
        let address = destination(&core, name);
        core.rpc(
            "miner",
            "sendtoaddress",
            &[
                &address.to_string(),
                &Amount::from_sat(sats).to_string_in(bitcoin::Denomination::Bitcoin),
            ],
        );
        core.mine(1);
        let coin = &core.rpc(name, "listunspent", &[])[0];
        inputs.push(TxIn {
            previous_output: OutPoint::new(
                coin["txid"].as_str().unwrap().parse().unwrap(),
                coin["vout"].as_u64().unwrap() as u32,
            ),
            ..Default::default()
        });
    }
    let payouts = [2, 5, 9]
        .into_iter()
        .zip(amounts)
        .map(|(delay, sats)| Payout {
            key: SecretKey::from_slice(&[delay as u8; 32]).unwrap(),
            delay,
            sats: sats - 1000,
        })
        .collect::<Vec<_>>();
    let mut x = Transaction {
        version: transaction::Version::TWO,
        lock_time: LockTime::ZERO,
        input: inputs,
        output: payouts
            .iter()
            .map(|p| TxOut {
                value: Amount::from_sat(p.sats),
                script_pubkey: p.script().to_p2wsh(),
            })
            .collect(),
    };
    x.output.push(TxOut {
        value: Amount::from_sat(211_000),
        script_pubkey: destination(&core, "ingress").script_pubkey(),
    });
    ingress
        .receive(&net.pay(HUB, &ingress.address(), 210_000))
        .unwrap();
    let payees = providers
        .iter()
        .zip(amounts)
        .map(|(p, sats)| (p.address(), Msat::sats(sats)))
        .collect::<Vec<_>>();
    let (lock, handovers) = ingress
        .lock_tx(HUB, &payees, &bytes(&x), TxLockTerms::default())
        .await
        .unwrap();
    assert_eq!(handovers.len(), providers.len());
    for ((provider, handover), sats) in providers.iter().zip(handovers).zip(amounts) {
        provider
            .accept_tx_lock(&handover.to_bytes(), &expected(sats, &x))
            .await
            .unwrap();
    }
    let mut raw = hex::encode(bytes(&x));
    for name in ["ingress", "a", "b", "c", "user"] {
        if cancel && name == "c" {
            let conflict = Transaction {
                version: transaction::Version::TWO,
                lock_time: LockTime::ZERO,
                input: vec![x.input[4].clone()],
                output: vec![TxOut {
                    value: Amount::from_sat(9_500),
                    script_pubkey: destination(&core, "ingress").script_pubkey(),
                }],
            };
            let signed = core.rpc(
                "ingress",
                "signrawtransactionwithwallet",
                &[&hex::encode(bytes(&conflict))],
            );
            let spend =
                deserialize(&hex::decode(signed["hex"].as_str().unwrap()).unwrap()).unwrap();
            core.send(&spend);
            core.mine(1);
            assert_eq!(core.rpc("user", "getbalance", &[]), json!(0.002));
            net.confirm(HUB, vec![spend]);
            net.mine(HUB, 2, None);
            assert_eq!(
                ingress.follow_lock(&lock.id).await.unwrap().state,
                LockState::Refunded
            );
            for provider in providers {
                assert_eq!(
                    provider
                        .follow_owed_tx_lock(&lock.id)
                        .await
                        .unwrap()
                        .settled,
                    Some(Settled::Refund)
                );
                assert_eq!(held(&provider), Msat::ZERO);
            }
            return;
        }
        let signed = core.rpc(name, "signrawtransactionwithwallet", &[&raw]);
        assert_eq!(signed["complete"], name == "user");
        raw = signed["hex"].as_str().unwrap().to_owned();
    }
    let signed: Transaction = deserialize(&hex::decode(raw).unwrap()).unwrap();
    assert_eq!(signed.compute_txid(), x.compute_txid());
    let mut partial = signed.clone();
    partial.output.remove(2);
    assert_eq!(core.check(&partial)["allowed"], false);
    core.send(&signed);
    core.mine(1);
    assert_eq!(
        core.rpc(
            "miner",
            "gettxout",
            &[&signed.compute_txid().to_string(), "0"]
        )["confirmations"],
        1
    );
    net.confirm(HUB, vec![signed]);
    net.mine(HUB, 2, None);
    for (provider, sats) in providers.iter().zip(amounts) {
        assert_eq!(
            provider
                .follow_owed_tx_lock(&lock.id)
                .await
                .unwrap()
                .settled,
            Some(Settled::Pay)
        );
        assert_eq!(held(provider), Msat::sats(sats));
    }
    let mut depth = 1;
    for (i, payout) in payouts.iter().enumerate() {
        let to = destination(&core, "user").script_pubkey();
        let child = payout.spend(&x, i as u32, payout.delay, to.clone());
        if payout.delay > depth + 1 {
            core.mine(u32::from(payout.delay - depth - 1));
        }
        assert_eq!(core.check(&child)["reject-reason"], "non-BIP68-final");
        core.mine(1);
        let bypass = payout.spend(&x, i as u32, 0, to);
        assert_eq!(core.check(&bypass)["allowed"], false);
        core.send(&child);
        core.mine(1);
        depth = payout.delay + 1;
    }
    assert_eq!(core.rpc("user", "getbalance", &[]), json!(0.001955));
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn separate_payouts_can_leave_the_user_short() {
    separate(Outcome::MissDeadline).await;
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn separate_payouts_claimed_in_time() {
    separate(Outcome::ClaimBoth).await;
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn missing_payout_before_disclosure_allows_bitcoin_refund() {
    separate(Outcome::Abort).await;
}

enum Outcome {
    ClaimBoth,
    MissDeadline,
    Abort,
}

async fn separate(outcome: Outcome) {
    use bitcoin::FeeRate;
    use licash::spend::lock_hash;
    use licash_onchain::deposit::Htlc;

    let core = Core::new();
    let preimage = [42; 32];
    let (net, ingress, [alice, bob, _]) = coinjoin().await;
    ingress
        .receive(&net.pay(HUB, &ingress.address(), 210_000))
        .unwrap();
    let key = |n| SecretKey::from_slice(&[n; 32]).unwrap();
    let public = |n| key(n).x_only_public_key(&Secp256k1::new()).0;
    let fund = |claim, refund, timeout, sats| {
        let terms = Htlc {
            hash: lock_hash(&preimage),
            claim: public(claim),
            refund: public(refund),
            timeout,
            sized: true,
        };
        let value = Amount::from_sat(sats);
        let txid = core.rpc(
            "miner",
            "sendtoaddress",
            &[
                &terms.address(Network::Regtest).to_string(),
                &value.to_string_in(bitcoin::Denomination::Bitcoin),
            ],
        );
        let raw = core.rpc("miner", "getrawtransaction", &[txid.as_str().unwrap()]);
        let tx: Transaction = deserialize(&hex::decode(raw.as_str().unwrap()).unwrap()).unwrap();
        let index = tx
            .output
            .iter()
            .position(|o| o.script_pubkey == terms.script_pubkey() && o.value == value)
            .unwrap();
        core.mine(1);
        (terms, OutPoint::new(tx.compute_txid(), index as u32), value)
    };
    let (deposit, input, total) = fund(1, 2, 140, 200_000);
    let mut locks = Vec::new();
    for provider in [&alice, &bob] {
        locks.push(
            ingress
                .lock(
                    HUB,
                    &provider.address(),
                    Msat::sats(100_000),
                    lock_hash(&preimage),
                    None,
                )
                .await
                .unwrap(),
        );
    }
    let (first, a, part) = fund(3, 4, 120, 100_000);
    for wallet in ["user", "ingress", "provider"] {
        core.rpc("miner", "createwallet", &[wallet]);
    }
    let to = |wallet| destination(&core, wallet).script_pubkey();
    let fee = FeeRate::from_sat_per_vb(3).unwrap();
    if matches!(outcome, Outcome::Abort) {
        let back = deposit
            .refund_tx(input, total, to("user"), fee, &key(2))
            .unwrap();
        assert_eq!(core.check(&back)["allowed"], false);
        core.mine(140 - 103);
        core.send(&back);
        core.send(
            &first
                .refund_tx(a, part, to("provider"), fee, &key(4))
                .unwrap(),
        );
        core.mine(1);
        assert_eq!(
            core.rpc("user", "getbalance", &[]),
            json!(back.output[0].value.to_btc())
        );
        net.mine(HUB, 20, None);
        for lock in locks {
            assert_eq!(
                ingress.follow_lock(&lock.id).await.unwrap().state,
                LockState::Refunded
            );
        }
        return;
    }
    let (last, b, rest) = fund(5, 6, 125, 100_000);
    let early = first
        .claim_tx(a, part, to("user"), fee, &key(3), &preimage)
        .unwrap();
    let late = last
        .claim_tx(b, rest, to("user"), fee, &key(5), &preimage)
        .unwrap();
    assert_eq!(core.check(&late)["allowed"], true);
    let refund = last
        .refund_tx(b, rest, to("provider"), fee, &key(6))
        .unwrap();
    assert_eq!(core.check(&refund)["allowed"], false);
    core.send(&early);
    let revealed = first.preimage_in(&early, a).unwrap();
    for (provider, lock) in [&alice, &bob].into_iter().zip(locks) {
        provider.claim(HUB, &lock.id, &revealed).await.unwrap();
        assert_eq!(held(provider), Msat::sats(100_000));
    }
    let take = deposit
        .claim_tx(input, total, to("ingress"), fee, &key(1), &revealed)
        .unwrap();
    core.send(&take);
    let mut received = early.output[0].value;
    if matches!(outcome, Outcome::ClaimBoth) {
        core.mine(5);
        core.send(&late);
        core.mine(1);
        assert_eq!(last.preimage_in(&late, b), Some(revealed));
        received += late.output[0].value;
    } else {
        core.mine(125 - 104);
        core.send(&refund);
        core.mine(1);
        assert_eq!(core.check(&late)["allowed"], false);
        assert_eq!(
            core.rpc("provider", "getbalance", &[]),
            json!(refund.output[0].value.to_btc())
        );
    }
    assert_eq!(
        core.rpc("ingress", "getbalance", &[]),
        json!(take.output[0].value.to_btc())
    );
    assert_eq!(
        core.rpc("user", "getbalance", &[]),
        json!(received.to_btc())
    );
}
