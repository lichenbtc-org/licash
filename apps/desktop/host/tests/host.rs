//! The desktop host against a hub in this process and a mock Esplora, as
//! its web view calls it: a wallet made, restored and opened again, paid
//! on Bitcoin and finding it in whole blocks, and what it refuses.

#[path = "../../../hub/tests/chain/mod.rs"]
mod chain;
#[path = "../../../hub/tests/esplora/mod.rs"]
mod esplora;
#[path = "../../../mobile/core/tests/mint/mod.rs"]
mod mint;

use std::sync::{Arc, Mutex};

use bitcoin::{
    absolute::LockTime,
    hashes::Hash,
    key::TweakedPublicKey,
    secp256k1::{Secp256k1, SecretKey},
    transaction, Amount, CompressedPublicKey, OutPoint, ScriptBuf, Sequence, Transaction, TxIn,
    TxOut, Txid, Witness,
};
use licash::amount::Msat;
use licash_api::SpendFee;
use licash_chain_client::Source;
use licash_desktop::{ConnectionKind, Host, Reach, State};
use licash_hub::{Hub, Policy, Timing};
use licash_hub_service::{
    tweaks::{step, Tweaks},
    Services,
};
use licash_wallet::PaymentCode;
use serde_json::{json, Value};

const TIMING: Timing = Timing {
    window: 20,
    reaction: 2,
    min_depth: 1,
    tx_min_depth: 1,
    max_headers: 4032,
    bury: 6,
    max_lag: 120,
};

/// A hub serving its tweaks over a mock Esplora's chain.
struct Net {
    runtime: tokio::runtime::Runtime,
    hub: Arc<Hub>,
    tweaks: Arc<Tweaks>,
    source: Source,
    backend: esplora::Shared,
    /// The mock Esplora, as a chain source names it.
    esplora: String,
    url: String,
    dir: tempfile::TempDir,
}

impl Net {
    fn new() -> Self {
        Self::built(false)
    }

    /// [`Net::new`], the hub keeping the backups its wallets pay it for.
    fn backing() -> Self {
        Self::built(true)
    }

    fn built(backs: bool) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        Hub::init(&seed, &db).unwrap();
        let fee = SpendFee {
            base: Msat::sats(1),
        };
        let policy = Policy {
            spend: fee,
            lock: fee,
            refund: fee,
            output_msat: Msat::ZERO,
            timing: TIMING,
        };
        let hub = Arc::new(Hub::open(&seed, &db, policy).unwrap());
        let chain = chain::Chain::new();
        hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
        let backend = esplora::backend(chain);
        let esplora = esplora::serve(backend.clone());
        let source: Source = esplora.parse().unwrap();
        let tweaks = Arc::new(Tweaks::open(&dir.path().join("tweaks.sqlite")).unwrap());
        let mut net = Self {
            runtime,
            hub,
            tweaks,
            source,
            backend,
            esplora,
            url: String::new(),
            dir,
        };
        net.mine(3, Vec::new());
        let services = Services {
            tweaks: Some(net.tweaks.clone()),
            inbox: None,
            backups: backs.then(|| {
                let path = net.dir.path().join("backups.sqlite");
                let terms = licash_api::backups::Terms::default();
                Arc::new(licash_hub_service::backups::Backups::open(&path, terms, 1_000).unwrap())
            }),
            relays: Vec::new(),
            contracts: None,
            urls: Default::default(),
            ingress: Default::default(),
            revision: None,
        };
        let app = licash_hub_service::router(net.hub.clone(), services);
        let listener = net
            .runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        net.url = format!("http://{}", listener.local_addr().unwrap());
        net.runtime
            .spawn(async move { axum::serve(listener, app).await.unwrap() });
        net
    }

    /// Mine `blocks`, the first with `txs`, which the hub scans and
    /// indexes the tweaks of.
    fn mine(&self, blocks: u32, mut txs: Vec<Transaction>) {
        {
            let mut backend = self.backend.lock().unwrap();
            let chain = &mut backend.chain;
            for _ in 0..blocks {
                let block = chain.mine_with(None, std::mem::take(&mut txs)).clone();
                self.hub.observe(chain.height(), &block).unwrap();
            }
            assert!(self.hub.synced(chain.height(), &chain.tip()).unwrap());
        }
        let indexed = step(&self.tweaks, &self.source, None);
        self.runtime.block_on(indexed).unwrap();
    }

    /// Mine a block whose coinbase claims its subsidy and the fees of a
    /// payment from the `n`th payer at `sat_per_vb`: what the host reads as
    /// the rate the chain confirms at.
    fn mine_at_rate(&self, sat_per_vb: u64, n: u8) {
        let script = ScriptBuf::from_bytes(vec![0x51]);
        let previous_output = OutPoint::new(Txid::from_byte_array([n; 32]), 0);
        let spent = ScriptBuf::new_p2wsh(&script.wscript_hash());
        let mut witness = Witness::new();
        witness.push(script.as_bytes());
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness,
            }],
            output: vec![TxOut {
                value: Amount::from_sat(1_000),
                script_pubkey: spent.clone(),
            }],
        };
        let fees = (sat_per_vb * 250 * tx.weight().to_wu()).div_ceil(1_000);
        {
            let mut backend = self.backend.lock().unwrap();
            backend.outside.insert(previous_output, spent);
            let chain = &mut backend.chain;
            chain.mine_with(None, vec![tx]);
            let height = chain.height();
            let block = chain.blocks.last_mut().unwrap();
            let subsidy = 5_000_000_000u64 >> (height / 150);
            block.txdata[0].output[0].value = Amount::from_sat(subsidy + fees);
            block.header.merkle_root = block.compute_merkle_root().unwrap();
            block.header.nonce = 0;
            while block.header.validate_pow(block.header.target()).is_err() {
                block.header.nonce += 1;
            }
            let block = block.clone();
            self.hub.observe(height, &block).unwrap();
            assert!(self.hub.synced(height, &chain.tip()).unwrap());
        }
        let indexed = step(&self.tweaks, &self.source, None);
        self.runtime.block_on(indexed).unwrap();
    }

    fn dir(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    /// Pay `value` to the silent payment address of the payment code
    /// `code`, from a P2WPKH coin of the `n`th payer.
    fn pay_silent(&self, code: &str, value: u64, n: u8) -> Transaction {
        let code: PaymentCode = code.parse().unwrap();
        let to = code.silent.expect("a silent payment address");
        let secp = Secp256k1::new();
        let sender = SecretKey::from_slice(&[n; 32]).unwrap();
        let key = CompressedPublicKey(sender.public_key(&secp));
        let previous_output = OutPoint::new(Txid::from_byte_array([n; 32]), 0);
        let spent = ScriptBuf::new_p2wpkh(&key.wpubkey_hash());
        self.backend
            .lock()
            .unwrap()
            .outside
            .insert(previous_output, spent);
        let paid = licash_onchain::silent::outputs(&[(sender, false)], &[previous_output], &[to]);
        let output = TweakedPublicKey::dangerous_assume_tweaked(paid.unwrap()[0]);
        let mut witness = Witness::new();
        witness.push([0x30; 71]);
        witness.push(key.to_bytes());
        Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness,
            }],
            output: vec![TxOut {
                value: Amount::from_sat(value),
                script_pubkey: ScriptBuf::new_p2tr_tweaked(output),
            }],
        }
    }
}

impl Net {
    /// A payment of `value` to `address` from coin `n` of a payer's, of a
    /// script-hash input, which silent payments skip.
    fn pay_plain(&self, address: &str, value: u64, n: u8) -> Transaction {
        let address: bitcoin::Address<bitcoin::address::NetworkUnchecked> =
            address.parse().unwrap();
        let script = ScriptBuf::from_bytes(vec![0x51]);
        let previous_output = OutPoint::new(Txid::from_byte_array([n; 32]), 0);
        let spent = ScriptBuf::new_p2wsh(&script.wscript_hash());
        self.backend
            .lock()
            .unwrap()
            .outside
            .insert(previous_output, spent);
        let mut witness = Witness::new();
        witness.push(script.as_bytes());
        Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness,
            }],
            output: vec![TxOut {
                value: Amount::from_sat(value),
                script_pubkey: address.assume_checked().script_pubkey(),
            }],
        }
    }
}

/// A host of `dir`, and the states it told, in turn.
fn start(dir: &std::path::Path) -> (Arc<Host>, Arc<Mutex<Vec<State>>>) {
    let told = Arc::new(Mutex::new(Vec::new()));
    let kept = told.clone();
    let host = Host::new(dir, move |state: &State| {
        kept.lock().unwrap().push(state.clone())
    });
    (host.unwrap(), told)
}

fn call(host: &Host, method: &str, args: Value) -> Value {
    host.call(method, args)
        .unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn refused(host: &Host, method: &str, args: Value) -> Value {
    match host.call(method, args) {
        Ok(answer) => panic!("{method} answered {answer}"),
        Err(e) => e,
    }
}

/// A wallet made over the host's calls, paid on Bitcoin at its silent
/// payment address, finds the coin in the blocks Esplora serves whole
/// (it serves no filters), and shows it; opened again, it is the same;
/// restored from its words elsewhere, it has the same address.
#[test]
fn a_wallet_made_through_calls_finds_its_coins_on_esplora() {
    let net = Net::new();
    let dir = net.dir("desktop");
    let (host, told) = start(&dir);
    assert!(!host.state().open);
    let none = refused(&host, "balance", Value::Null);
    assert_eq!(none["kind"], "invalid", "{none}");

    // Bitcoin's waits for a later build.
    let mainnet = json!({"network": "bitcoin", "chain": net.esplora});
    let mainnet = refused(&host, "create", mainnet);
    assert!(
        mainnet["message"]
            .as_str()
            .unwrap()
            .contains("test networks"),
        "{mainnet}"
    );
    // A chain of another network is refused before any wallet is made.
    let signet = refused(
        &host,
        "create",
        json!({"network": "signet", "chain": net.esplora}),
    );
    assert_eq!(signet["kind"], "unavailable", "{signet}");
    assert!(!dir.join("wallet.sqlite").exists());

    let made = call(
        &host,
        "create",
        json!({"network": "regtest", "chain": net.esplora}),
    );
    assert_eq!(made["open"], true, "{made}");
    assert_eq!(made["network"], "regtest");
    assert_eq!(made["chain"], net.esplora, "{made}");
    assert!(told.lock().unwrap().iter().any(|s| s.open));
    let again = refused(&host, "create", json!({"network": "regtest"}));
    assert!(
        again["message"].as_str().unwrap().contains("already"),
        "{again}"
    );

    let hub = call(&host, "add_hub", json!({"url": net.url}));
    assert_eq!(hub["url"], net.url, "{hub}");
    assert_eq!(
        call(&host, "hubs", Value::Null).as_array().unwrap().len(),
        1
    );
    let code = call(&host, "bitcoin_code", json!({}));
    let text = code["text"].as_str().unwrap().to_owned();
    let silent = code["silent"].as_str().unwrap().to_owned();

    let paid = net.pay_silent(&text, 50_000, 1);
    net.mine(1, vec![paid]);
    net.mine(1, Vec::new());
    let revision = host.state().revision;
    host.round();
    let state = host.state();
    assert!(state.problem.is_none(), "{:?}", state.problem);
    let scan = state.scan.expect("looked in blocks");
    assert!(scan.next > scan.height, "{scan:?}");
    assert_eq!(scan.found, 1, "{scan:?}");
    assert!(state.revision > revision);
    let balance = call(&host, "balance", Value::Null);
    assert_eq!(balance["onchain"], 50_000, "{balance}");
    let history = call(&host, "history", Value::Null);
    assert!(!history.as_array().unwrap().is_empty(), "{history}");

    // Its words, then the same wallet opened again by a new host.
    let words = call(&host, "words", Value::Null);
    let words = words.as_str().unwrap().to_owned();
    assert_eq!(words.split_whitespace().count(), 12);
    // Its birthday is known from the start: never asked for after the words.
    assert_eq!(call(&host, "birthday_due", Value::Null), json!(false));
    assert_eq!(call(&host, "birthday_noted", Value::Null), Value::Null);
    assert_eq!(call(&host, "birthday_due", Value::Null), json!(false));
    drop(host);
    let (host, _) = start(&dir);
    let state = host.state();
    assert!(state.open && state.problem.is_none(), "{state:?}");
    assert_eq!(state.chain.as_deref(), Some(net.esplora.as_str()));
    let balance = call(&host, "balance", Value::Null);
    assert_eq!(balance["onchain"], 50_000, "{balance}");

    // Restored from its words, made at the first block.
    let (restored, _) = start(&net.dir("restored"));
    let words_only = refused(
        &restored,
        "create",
        json!({"network": "regtest", "words": words}),
    );
    assert_eq!(words_only["kind"], "invalid", "{words_only}");
    let args = json!({"network": "regtest", "words": words, "birthday": 0, "chain": net.esplora});
    call(&restored, "restore", args);
    call(&restored, "add_hub", json!({"url": net.url}));
    let code = call(&restored, "bitcoin_code", json!({}));
    assert_eq!(code["silent"], silent.as_str());
    restored.round();
    let balance = call(&restored, "balance", Value::Null);
    assert_eq!(balance["onchain"], 50_000, "{balance}");
}

/// A wallet trusting no hub still looks in blocks in a round: a payment to
/// its fallback address is found, with no problem told for the hubs it has
/// none of; one to its silent payment address waits for a hub's tweaks.
#[test]
fn a_wallet_with_no_hub_finds_what_its_fallback_address_was_paid_in_a_round() {
    let net = Net::new();
    let (host, _) = start(&net.dir("desktop"));
    call(
        &host,
        "create",
        json!({"network": "regtest", "chain": net.esplora}),
    );
    assert_eq!(call(&host, "hubs", Value::Null), json!([]));
    let code = call(&host, "bitcoin_code", json!({}));
    assert_eq!(code["silent"], Value::Null, "{code}");
    let address = code["address"].as_str().unwrap().to_owned();
    net.mine(1, vec![net.pay_plain(&address, 3_000, 1)]);
    net.mine(1, Vec::new());
    host.round();
    let state = host.state();
    assert!(state.problem.is_none(), "{:?}", state.problem);
    let scan = state.scan.expect("looked in blocks");
    assert!(scan.next > scan.height, "{scan:?}");
    assert_eq!((scan.found, scan.tweaks), (1, false), "{scan:?}");
    let balance = call(&host, "balance", Value::Null);
    assert_eq!(balance["onchain"], 3_000, "{balance}");
}

/// A coin found on Bitcoin is listed, quoted and sent whole to an address
/// through the host's calls, no hub asked: the spend has one input and one
/// output, reserves the coin, and its fee is the quote's.
#[test]
fn a_coin_is_sent_whole_through_calls_without_a_hub() {
    let net = Net::new();
    let (host, _) = start(&net.dir("desktop"));
    call(
        &host,
        "create",
        json!({"network": "regtest", "chain": net.esplora}),
    );
    call(&host, "add_hub", json!({"url": net.url}));
    let none = call(&host, "sendable_coins", Value::Null);
    assert_eq!(none, json!([]));
    let code = call(&host, "bitcoin_code", json!({}));
    let paid = net.pay_silent(code["text"].as_str().unwrap(), 50_000, 1);
    let coin = format!("{}:0", paid.compute_txid());
    net.mine(1, vec![paid]);
    net.mine(1, Vec::new());
    host.round();
    let listed = call(&host, "sendable_coins", Value::Null);
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["coin"], coin.as_str());
    assert_eq!(listed[0]["value"], 50_000);
    assert!(listed[0]["height"].is_u64(), "{listed:?}");

    let to = call(&host, "bitcoin_address", Value::Null);
    let to = to.as_str().unwrap().to_owned();
    // What it refuses says why, plainly, and arguments are checked.
    let wrong = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
    let args = json!({"coin": coin, "to": wrong});
    let refusal = refused(&host, "coin_send_quote", args);
    assert_eq!(refusal["kind"], "invalid", "{refusal}");
    assert_eq!(refusal["message"], "That address is of another network.");
    let missing = refused(&host, "send_coin", json!({"coin": coin, "to": to}));
    assert_eq!(missing["kind"], "invalid", "{missing}");

    let quote = call(&host, "coin_send_quote", json!({"coin": coin, "to": to}));
    assert_eq!(quote["to"], to.as_str(), "{quote}");
    let (pays, fee) = (
        quote["pays"].as_u64().unwrap(),
        quote["fee"].as_u64().unwrap(),
    );
    assert_eq!(pays + fee, 50_000, "{quote}");
    assert!(quote["fee_rate"].as_f64().unwrap() >= 1.0, "{quote}");
    assert!(net.backend.lock().unwrap().mempool.is_empty());

    let args = json!({"coin": coin, "to": to, "fee_rate": quote["fee_rate"]});
    let sent = call(&host, "send_coin", args.clone());
    assert_eq!(sent["sent"], true, "{sent}");
    let mempool = net.backend.lock().unwrap().mempool.clone();
    assert_eq!(mempool.len(), 1);
    assert_eq!(
        mempool[0].compute_txid().to_string(),
        sent["txid"].as_str().unwrap()
    );
    assert_eq!((mempool[0].input.len(), mempool[0].output.len()), (1, 1));
    assert_eq!(mempool[0].output[0].value.to_sat(), pays);
    assert_eq!(call(&host, "sendable_coins", Value::Null), json!([]));
    // A line of the history, as the view reads it, and its details.
    let history = call(&host, "history", Value::Null);
    let line = history
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "sent_onchain")
        .expect("the send in the history");
    assert_eq!(line["id"], sent["txid"], "{line}");
    assert_eq!(line["state"], "pending", "{line}");
    assert_eq!(line["amount_msat"], pays * 1_000, "{line}");
    assert_eq!(line["fee_msat"], fee * 1_000, "{line}");
    let details = json!({"kind": "sent_onchain", "id": sent["txid"]});
    let details = call(&host, "details", details);
    assert_eq!(details["type"], "sent_onchain", "{details}");
    assert_eq!(details["to"], to.as_str(), "{details}");
    let again = refused(&host, "send_coin", args);
    assert!(again["message"]
        .as_str()
        .unwrap()
        .contains("already being spent"));

    // Speeding it up shows its cost first: what arrives and the fee make
    // the coin, and nothing is broadcast until it is asked at that rate.
    let id = sent["txid"].as_str().unwrap();
    let wrong = refused(&host, "speed_up_quote", json!({"id": "no such send"}));
    assert_eq!(wrong["kind"], "invalid", "{wrong}");
    assert_eq!(wrong["message"], "That is no send of this wallet.");
    let speed = call(&host, "speed_up_quote", json!({"id": id}));
    let (amount, total) = (
        speed["amount"].as_u64().unwrap(),
        speed["fee"].as_u64().unwrap(),
    );
    assert_eq!(amount + total, 50_000, "{speed}");
    assert_eq!(speed["paid_fee"], fee, "{speed}");
    assert!(total > fee && amount < pays, "{speed}");
    assert!(speed["fee_rate"].as_f64().unwrap() >= quote["fee_rate"].as_f64().unwrap());
    assert_eq!(net.backend.lock().unwrap().mempool, mempool);
    let faster = call(
        &host,
        "speed_up",
        json!({"id": id, "fee_rate": speed["fee_rate"]}),
    );
    assert_eq!(faster["sent"], true, "{faster}");
    let pool = net.backend.lock().unwrap().mempool.clone();
    let bump = pool
        .iter()
        .find(|tx| tx.compute_txid().to_string() == faster["txid"].as_str().unwrap())
        .expect("the speed up broadcast");
    assert_eq!(
        bump.input[0].previous_output,
        mempool[0].input[0].previous_output
    );
    assert_eq!(bump.output[0].value.to_sat(), amount);
    let history = call(&host, "history", Value::Null);
    let line = history
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "sent_onchain")
        .expect("the send in the history");
    assert_eq!(line["id"], faster["txid"], "{line}");
}

/// The coin quoted, sent and refused through the host's calls while the
/// chain's fees spike and ease: the quote follows the rate, a coin the fee
/// would eat or an absurd estimate is refused with nothing reserved or
/// broadcast, and the coin is sent again once the rate is back.
#[test]
fn a_fee_spike_reprices_the_quote_and_refuses_what_it_would_eat_through_calls() {
    let net = Net::new();
    let (host, _) = start(&net.dir("desktop"));
    call(
        &host,
        "create",
        json!({"network": "regtest", "chain": net.esplora}),
    );
    call(&host, "add_hub", json!({"url": net.url}));
    let code = call(&host, "bitcoin_code", json!({}));
    let text = code["text"].as_str().unwrap().to_owned();
    let (big, small) = (
        net.pay_silent(&text, 50_000, 1),
        net.pay_silent(&text, 3_000, 2),
    );
    let coins = [
        format!("{}:0", big.compute_txid()),
        format!("{}:0", small.compute_txid()),
    ];
    net.mine(1, vec![big]);
    net.mine(1, vec![small]);
    net.mine(1, Vec::new());
    host.round();
    assert_eq!(call(&host, "balance", Value::Null)["onchain"], 53_000);
    let to = call(&host, "bitcoin_address", Value::Null);
    let to = to.as_str().unwrap().to_owned();
    let quote = |coin: &str| host.call("coin_send_quote", json!({"coin": coin, "to": to}));
    let sendable = || {
        call(&host, "sendable_coins", Value::Null)
            .as_array()
            .unwrap()
            .len()
    };

    let calm = quote(&coins[0]).unwrap();
    assert_eq!(calm["fee_rate"].as_f64().unwrap(), 1.0, "{calm}");
    assert!(quote(&coins[1]).is_ok());

    net.mine_at_rate(200, 10);
    let dear = quote(&coins[0]).unwrap();
    let rate = dear["fee_rate"].as_f64().unwrap();
    assert!((rate - 200.0).abs() < 0.1, "{dear}");
    let (pays, fee) = (
        dear["pays"].as_u64().unwrap(),
        dear["fee"].as_u64().unwrap(),
    );
    assert_eq!(pays + fee, 50_000, "{dear}");
    let ratio = fee as f64 / calm["fee"].as_u64().unwrap() as f64;
    assert!((190.0..210.0).contains(&ratio), "{calm} {dear}");
    let eaten = quote(&coins[1]).unwrap_err();
    assert_eq!(eaten["kind"], "invalid", "{eaten}");
    assert_eq!(
        eaten["message"],
        "This coin is too small to send after the fee."
    );
    let args = json!({"coin": coins[1], "to": to, "fee_rate": dear["fee_rate"]});
    assert_eq!(refused(&host, "send_coin", args), eaten);
    assert!(net.backend.lock().unwrap().mempool.is_empty());
    assert_eq!(sendable(), 2);

    net.mine_at_rate(5_000, 11);
    for coin in &coins {
        let wrong = quote(coin).unwrap_err();
        assert_eq!(wrong["kind"], "unavailable", "{wrong}");
        assert!(
            wrong["message"].as_str().unwrap().contains("looks wrong"),
            "{wrong}"
        );
    }
    assert!(net.backend.lock().unwrap().mempool.is_empty());
    assert_eq!(sendable(), 2);

    for n in 12..15 {
        net.mine_at_rate(2, n);
    }
    host.round();
    let eased = quote(&coins[1]).unwrap();
    let rate = eased["fee_rate"].as_f64().unwrap();
    assert!((rate - 2.0).abs() < 0.1, "{eased}");
    let args = json!({"coin": coins[1], "to": to, "fee_rate": eased["fee_rate"]});
    let sent = call(&host, "send_coin", args);
    assert_eq!(sent["sent"], true, "{sent}");
    let mempool = net.backend.lock().unwrap().mempool.clone();
    assert_eq!(mempool.len(), 1);
    assert_eq!(
        mempool[0].output[0].value.to_sat(),
        eased["pays"].as_u64().unwrap()
    );
    assert_eq!(sendable(), 1);
}

/// One host to a directory: two live copies of a wallet can lose money.
#[test]
fn a_directory_is_held_by_one_host_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let (first, _) = start(dir.path());
    let refused = Host::new(dir.path(), |_: &State| {})
        .err()
        .expect("refused");
    assert!(
        refused["message"].as_str().unwrap().contains("another"),
        "{refused}"
    );
    drop(first);
    assert!(Host::new(dir.path(), |_: &State| {}).is_ok());
}

/// Calls are checked: unknown ones, and arguments the call does not
/// take, are refused, the wallet untouched.
#[test]
fn unknown_calls_and_arguments_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    let unknown = refused(&host, "steal", Value::Null);
    assert!(
        unknown["message"].as_str().unwrap().contains("no call"),
        "{unknown}"
    );
    let extra = refused(&host, "hubs", json!({"all": true}));
    assert_eq!(extra["kind"], "invalid", "{extra}");
    let missing = refused(&host, "add_hub", json!({}));
    assert_eq!(missing["kind"], "invalid", "{missing}");
    // No chain source on regtest unless named.
    assert_eq!(host.state().chain, None);
    let moved = refused(&host, "move_to_licash", Value::Null);
    assert!(
        moved["message"].as_str().unwrap().contains("chain source"),
        "{moved}"
    );
    // The coin to move is named: none is a refusal, not an unknown call.
    let none = refused(&host, "move_coin_to_licash", json!({}));
    assert_eq!(none["kind"], "invalid", "{none}");
    let fee = refused(&host, "move_coin_fee", json!({}));
    assert_eq!(fee["kind"], "invalid", "{fee}");
    let named = refused(&host, "move_coin_to_licash", json!({"coin": "x:0"}));
    assert!(
        named["message"].as_str().unwrap().contains("chain source"),
        "{named}"
    );
}

/// A payment is made within the fee its review showed: a call without
/// that limit is refused as invalid, one a fee passes is refused as a fee
/// that rose with nothing paid, and one it fits goes through.
#[test]
fn a_payment_is_made_within_the_fee_its_review_showed() {
    let net = Net::new();
    let alice = funded(&net, "alice");
    let bob = wallet_at(&net, "bob");
    let notes = |host: &Host| {
        call(host, "balance", json!({}))["notes_msat"]
            .as_u64()
            .unwrap()
    };
    let held = notes(&alice);
    let code = call(&bob, "payment_code", json!({"amount_msat": 500_000}));
    let qr = code["qr"].as_str().unwrap();

    let unlimited = refused(&alice, "pay", json!({"code": qr}));
    assert_eq!(unlimited["kind"], "invalid", "{unlimited}");
    assert_eq!(notes(&alice), held);

    let quote = call(&alice, "pay_quote", json!({"code": qr}));
    let fee = quote["fee_msat"].as_u64().unwrap();
    assert!(fee > 0, "{quote}");
    for limit in [fee - 1, 0] {
        let rose = refused(&alice, "pay", json!({"code": qr, "max_fee_msat": limit}));
        assert_eq!(rose["kind"], "fee_rose", "{rose}");
        assert_eq!(rose["asked_msat"], fee, "{rose}");
        assert_eq!(notes(&alice), held, "limit {limit}");
    }

    let paid = call(&alice, "pay", json!({"code": qr, "max_fee_msat": fee}));
    assert_eq!(paid["amount_msat"], 500_000, "{paid}");
    assert_eq!(notes(&alice), held - 500_000 - fee);
}

/// Settings the host cannot read are said, never overwritten: the
/// wallet stays closed until they are mended.
#[test]
fn unreadable_settings_keep_the_wallet_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    drop(host);
    let settings = dir.path().join("desktop.json");
    std::fs::write(&settings, "{not json").unwrap();
    let (host, _) = start(dir.path());
    let state = host.state();
    assert!(!state.open, "{state:?}");
    assert!(state.problem.unwrap().contains("desktop.json"));
    let made = refused(&host, "create", json!({"network": "regtest"}));
    assert!(
        made["message"].as_str().unwrap().contains("already"),
        "{made}"
    );
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{not json");
}

/// Rounds run on their own, at once when woken, telling the view to ask
/// again after each; stopped, they end.
#[test]
fn rounds_run_until_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let (host, told) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    let revision = host.state().revision;
    host.run();
    let started = std::time::Instant::now();
    let rounds = |told: &Mutex<Vec<State>>| {
        let told = told.lock().unwrap();
        told.iter().filter(|s| s.revision > revision).count()
    };
    while rounds(&told) < 2 {
        assert!(started.elapsed().as_secs() < 10, "no rounds");
        call(&host, "wake", Value::Null);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    host.stop();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let stopped = host.state().revision;
    host.wake();
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(host.state().revision, stopped);
}

/// A wallet with a hub trusted, in a directory of `net`.
fn wallet_at(net: &Net, name: &str) -> Arc<Host> {
    let (host, _) = start(&net.dir(name));
    call(&host, "create", json!({"network": "regtest"}));
    call(&host, "add_hub", json!({"url": net.url}));
    host
}

/// A round says how Bitcoin and each hub answered, as connections and not as
/// a problem; a refresh is checking until the round it asks for is over.
#[test]
fn connections_are_told_by_the_rounds_and_a_refresh_checks_until_one_ends() {
    let net = Net::new();
    let (host, _) = start(&net.dir("connections"));
    call(
        &host,
        "create",
        json!({"network": "regtest", "chain": net.esplora}),
    );
    call(&host, "add_hub", json!({"url": net.url}));
    assert!(host.state().connections.is_empty());

    host.round();
    let state = host.state();
    assert!(state.problem.is_none(), "{:?}", state.problem);
    let said: Vec<_> = state
        .connections
        .iter()
        .map(|c| (c.kind, c.state, c.detail.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            (ConnectionKind::Bitcoin, Reach::Ok, "Up to date"),
            (ConnectionKind::Hub, Reach::Ok, "Reached"),
        ]
    );
    assert_eq!(state.connections[1].url.as_deref(), Some(net.url.as_str()));
    assert!(!state.checking);

    call(&host, "refresh", Value::Null);
    assert!(host.state().checking);
    host.round();
    assert!(!host.state().checking);
}

/// Contacts are saved by name with a payment code, found by the code, and
/// removed.
#[test]
fn contacts_are_saved_found_and_removed() {
    let net = Net::new();
    let host = wallet_at(&net, "contacts");
    assert_eq!(call(&host, "contacts", Value::Null), json!([]));
    let code = call(&host, "payment_code", json!({}))["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let saved = call(
        &host,
        "save_contact",
        json!({"name": "Alice", "code": code}),
    );
    assert_eq!(saved["name"], "Alice", "{saved}");
    let all = call(&host, "contacts", Value::Null);
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    let found = call(&host, "contact_of", json!({"code": code}));
    assert_eq!(found["name"], "Alice", "{found}");
    call(&host, "remove_contact", json!({"name": "Alice"}));
    assert_eq!(call(&host, "contacts", Value::Null), json!([]));
    let none = call(&host, "contact_of", json!({"code": code}));
    assert!(none.is_null(), "{none}");
}

/// The hub of the harness opens no vaults: asked for one, the wallet
/// refuses clearly, and holds none; the vault calls answer their empty.
#[test]
fn a_hub_without_vaults_is_refused_a_quote() {
    let net = Net::new();
    let host = wallet_at(&net, "vaults");
    assert_eq!(call(&host, "contracts", Value::Null), json!([]));
    assert_eq!(call(&host, "recoveries", Value::Null), json!([]));
    assert_eq!(call(&host, "paid_contracts", Value::Null), json!([]));
    assert!(call(&host, "exit_consent", Value::Null).is_null());
    let quote = refused(&host, "contract_quote", json!({"hub": net.url}));
    assert!(quote["message"].is_string(), "{quote}");
    let open = refused(&host, "open_contract", json!({"hub": net.url}));
    assert!(
        open["message"].as_str().unwrap().contains("chain"),
        "{open}"
    );
    let paid = refused(&host, "open_paid_contract", json!({"quote": {"hub": 1}}));
    assert_eq!(paid["kind"], "invalid", "{paid}");
}

/// Cold storage is set, shown and cleared; a bad key is refused.
#[test]
fn cold_storage_is_set_and_cleared() {
    use bitcoin::bip32::{Xpriv, Xpub};
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    assert!(call(&host, "cold", Value::Null).is_null());
    let args = |key: &str| {
        json!({"key": key, "script": "tr", "threshold": 50_000, "keep": 0,
               "max_fee_percent": 1.0, "birthday": 1})
    };
    let bad = refused(&host, "set_cold", args("not a key"));
    assert_eq!(bad["kind"], "invalid", "{bad}");
    let master = Xpriv::new_master(bitcoin::NetworkKind::Test, &[0xc0; 32]).unwrap();
    let tpub = Xpub::from_priv(&Secp256k1::new(), &master).to_string();
    let set = call(&host, "set_cold", args(&tpub));
    assert!(set["next"].as_str().unwrap().starts_with("bcrt1p"), "{set}");
    assert_eq!(call(&host, "cold", Value::Null)["key"], tpub.as_str());
    assert!(set["privacy"].is_null(), "{set}");
    let mut private = args(&tpub);
    private["privacy"] = json!(true);
    let set = call(&host, "set_cold", private);
    assert_eq!(set["privacy"]["min_delay_secs"], 3_600, "{set}");
    assert_eq!(set["privacy"]["max_delay_secs"], 86_400, "{set}");
    assert_eq!(set["privacy"]["ceiling"], 100_000, "{set}");
    assert!(set["plan"].is_null(), "{set}");
    call(&host, "clear_cold", Value::Null);
    assert!(call(&host, "cold", Value::Null).is_null());
}

/// A backup is prepared with its files given back as base64, and the
/// wallet's state bundle restores into a directory of another host.
#[test]
fn a_backup_is_prepared_and_a_state_bundle_restores_elsewhere() {
    let net = Net::new();
    let host = wallet_at(&net, "original");
    let words = call(&host, "words", Value::Null);
    let prepared = call(
        &host,
        "prepare_backup",
        json!({"present": [], "force": true, "others": []}),
    );
    assert_eq!(prepared["step"]["type"], "write", "{prepared}");
    let written = prepared["step"]["run"]["write"].as_array().unwrap();
    assert!(!written.is_empty());
    let files = prepared["files"].as_array().unwrap();
    assert_eq!(files.len(), written.len());
    assert!(files
        .iter()
        .all(|f| f["base64"].as_str().unwrap().len() > 8));
    let generation = prepared["step"]["run"]["generation"].clone();
    call(&host, "backup_published", json!({"generation": generation}));
    assert!(call(&host, "backup_stamp", Value::Null).is_string());
    let unsafe_name = refused(
        &host,
        "prepare_backup",
        json!({"present": [], "force": true,
               "others": [{"name": "../x", "base64": "AA=="}]}),
    );
    assert_eq!(unsafe_name["kind"], "invalid", "{unsafe_name}");

    let bundle = call(&host, "export_state_bundle", Value::Null);
    let base64 = bundle["base64"].as_str().unwrap();
    assert!(!base64.is_empty());
    // Only the wallet's files stay, none of the staging.
    assert!(!net.dir("original").join("exports").exists());

    let (fresh, _) = start(&net.dir("elsewhere"));
    let bad = refused(&fresh, "from_state_bundle", json!({"bundle": "AAAA"}));
    assert!(bad["message"].is_string(), "{bad}");
    assert!(!fresh.state().open);
    let state = call(&fresh, "from_state_bundle", json!({"bundle": base64}));
    assert_eq!(state["open"], true, "{state}");
    assert_eq!(state["network"], "regtest");
    assert_eq!(call(&fresh, "words", Value::Null), words);
    let hubs = call(&fresh, "hubs", Value::Null);
    assert_eq!(hubs[0]["url"], net.url.as_str(), "{hubs}");
}

/// The files of the backups under `chosen`: in the folder of their own, by name.
fn backup_files(chosen: &std::path::Path) -> Vec<String> {
    let mut names = Vec::new();
    for folder in std::fs::read_dir(chosen).unwrap() {
        let folder = folder.unwrap().path();
        assert!(
            folder
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("Licash-"),
            "{folder:?}"
        );
        for file in std::fs::read_dir(&folder).unwrap() {
            names.push(file.unwrap().file_name().into_string().unwrap());
        }
    }
    names.sort();
    names
}

/// A folder chosen is written to at once, its snapshots rotated (the newest
/// three stay), nothing in part is left, a round does not write one before
/// the wallet rests, and it stops when the person says: the files stay.
#[test]
fn a_folder_chosen_is_backed_up_into_and_rotated_until_stopped() {
    let net = Net::new();
    let host = wallet_at(&net, "folder-backup");
    let chosen = net.dir("synced");
    std::fs::create_dir_all(&chosen).unwrap();
    // Nothing is backed up before a folder is chosen: not by a round, not by a call.
    assert!(host.state().backup.is_none());
    host.round();
    assert!(std::fs::read_dir(&chosen).unwrap().next().is_none());
    let none = refused(&host, "backup_again", Value::Null);
    assert!(
        none["message"]
            .as_str()
            .unwrap()
            .contains("no backup folder"),
        "{none}"
    );
    let kept = std::fs::read_to_string(net.dir("folder-backup").join("desktop.json")).unwrap();
    assert!(!kept.contains("backup_folder"), "{kept}");

    let state = call(&host, "start_backups", json!({"path": chosen}));
    assert_eq!(
        state["backup"]["folder"],
        chosen.to_str().unwrap(),
        "{state}"
    );
    assert!(state["backup"]["at"].is_u64(), "{state}");
    assert!(state["backup"]["problem"].is_null(), "{state}");
    let first = backup_files(&chosen);
    assert!(
        first
            .iter()
            .any(|f| f.starts_with("s-") && f.ends_with(".lcb")),
        "{first:?}"
    );
    assert!(first.iter().all(|f| !f.ends_with(".part")), "{first:?}");
    // The folder is kept in the settings, with when it was last written.
    let kept = std::fs::read_to_string(net.dir("folder-backup").join("desktop.json")).unwrap();
    assert!(
        kept.contains("backup_folder") && kept.contains("backup_at"),
        "{kept}"
    );

    // A round at once writes none: the wallet has not rested.
    host.round();
    assert_eq!(backup_files(&chosen), first);

    // Backing up again writes a new snapshot each time; only the newest three stay.
    for _ in 0..4 {
        call(&host, "backup_again", Value::Null);
    }
    let snapshots: Vec<_> = backup_files(&chosen)
        .into_iter()
        .filter(|f| f.starts_with("s-"))
        .collect();
    assert_eq!(snapshots.len(), 3, "{snapshots:?}");
    assert!(
        !snapshots.contains(&first[0]),
        "the first snapshot is rotated out: {snapshots:?}"
    );

    // Stopped: off in the state and the settings; what was written stays.
    let stopped = call(&host, "stop_backups", Value::Null);
    assert!(stopped["backup"].is_null(), "{stopped}");
    let kept = std::fs::read_to_string(net.dir("folder-backup").join("desktop.json")).unwrap();
    assert!(!kept.contains("backup_folder"), "{kept}");
    assert_eq!(
        backup_files(&chosen)
            .iter()
            .filter(|f| f.starts_with("s-"))
            .count(),
        3
    );
    assert!(refused(&host, "backup_again", Value::Null)["message"].is_string());
}

/// A folder gone, or one that cannot be written, is said as a problem on
/// the backup, not made again and not a crash; the wallet carries on, and
/// the next backup into a folder that works clears it.
#[test]
fn a_folder_gone_or_unwritable_is_a_visible_problem_not_a_crash() {
    let net = Net::new();
    let host = wallet_at(&net, "folder-gone");
    let chosen = net.dir("synced");
    std::fs::create_dir_all(&chosen).unwrap();
    call(&host, "start_backups", json!({"path": chosen}));

    // Not a folder, or not a whole path: refused, the folder chosen stays.
    for bad in [json!("relative/folder"), json!(net.dir("nowhere"))] {
        let e = refused(&host, "start_backups", json!({"path": bad}));
        assert_eq!(e["kind"], "invalid", "{e}");
    }
    assert_eq!(
        host.state().backup.unwrap().folder,
        chosen.to_str().unwrap()
    );

    // Gone: said, and not made again.
    std::fs::remove_dir_all(&chosen).unwrap();
    let e = refused(&host, "backup_again", Value::Null);
    assert!(
        e["message"].as_str().unwrap().contains("is not there"),
        "{e}"
    );
    let backup = host.state().backup.unwrap();
    assert!(backup.problem.unwrap().contains("is not there"));
    assert!(backup.at.is_some(), "when it last worked stays");
    assert!(!chosen.exists());
    assert!(host.state().open);

    // Back, but not to be written (a permission a sync tool or a drive may take away).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(&chosen).unwrap();
        std::fs::set_permissions(&chosen, std::fs::Permissions::from_mode(0o555)).unwrap();
        let writable = std::fs::File::create(chosen.join("probe")).is_ok();
        if !writable {
            let e = refused(&host, "backup_again", Value::Null);
            assert!(e["message"].is_string(), "{e}");
            assert!(host.state().backup.unwrap().problem.is_some());
            assert!(host.state().open);
        }
        let _ = std::fs::remove_file(chosen.join("probe"));
        std::fs::set_permissions(&chosen, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Mended: the next backup works and the problem is gone.
    call(&host, "backup_again", Value::Null);
    let backup = host.state().backup.unwrap();
    assert!(backup.problem.is_none(), "{backup:?}");
    assert!(!backup_files(&chosen).is_empty());
}

/// A link planted in the backup folder, at the fixed `<name>.part` an earlier
/// version wrote through, or as the `Licash-<id>` folder itself, is never
/// followed: what it points to is left as it is.
#[cfg(unix)]
#[test]
fn links_planted_in_the_backup_folder_are_not_written_through() {
    use std::os::unix::fs::symlink;
    let net = Net::new();
    let host = wallet_at(&net, "folder-links");
    let victim = net.dir("victim");
    std::fs::write(&victim, b"precious").unwrap();

    // A first backup says the folder's name and the writer's.
    let chosen = net.dir("synced-links");
    std::fs::create_dir_all(&chosen).unwrap();
    call(&host, "start_backups", json!({"path": chosen}));
    let own = std::fs::read_dir(&chosen)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let snapshot = std::fs::read_dir(&own)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .find(|f| f.starts_with("s-"))
        .unwrap();
    let parts: Vec<&str> = snapshot.trim_end_matches(".lcb").splitn(3, '-').collect();
    let generation: u64 = parts[1].parse().unwrap();

    // Links at the names the next files would have had under the old fixed `.part`.
    for next in generation..generation + 6 {
        symlink(&victim, own.join(format!("s-{next}-{}.lcb.part", parts[2]))).unwrap();
    }
    for _ in 0..3 {
        call(&host, "backup_again", Value::Null);
    }
    assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    let kept: Vec<_> = backup_files(&chosen)
        .into_iter()
        .filter(|f| f.starts_with("s-") && f.ends_with(".lcb"))
        .collect();
    assert!(kept.len() >= 2, "{kept:?}");

    // A link in the place of the wallet's own folder: refused, and nothing in what it points to.
    let other = net.dir("synced-linked-folder");
    std::fs::create_dir_all(&other).unwrap();
    let target = net.dir("linked-target");
    std::fs::create_dir_all(&target).unwrap();
    symlink(&target, other.join(own.file_name().unwrap())).unwrap();
    let e = refused(&host, "start_backups", json!({"path": other}));
    assert!(e["message"].as_str().unwrap().contains("is a link"), "{e}");
    assert!(std::fs::read_dir(&target).unwrap().next().is_none());
    assert!(host.state().backup.unwrap().problem.is_some());
}

/// What an installation of an earlier version and one that chose a folder
/// each find when opened again: no folder in the settings is off, and a
/// round writes nothing; a folder chosen is still chosen.
#[test]
fn backups_are_off_unless_a_folder_was_chosen_and_stay_chosen_when_opened_again() {
    let net = Net::new();
    let dir = net.dir("folder-upgrade");
    let host = wallet_at(&net, "folder-upgrade");
    drop(host);
    // The settings of a version that knew no backup folder.
    std::fs::write(
        dir.join("desktop.json"),
        "{\"chain\": null, \"tor\": false}",
    )
    .unwrap();
    let (host, _) = start(&dir);
    assert!(host.state().open);
    assert!(host.state().backup.is_none());
    host.round();
    assert!(host.state().backup.is_none());

    let chosen = net.dir("synced");
    std::fs::create_dir_all(&chosen).unwrap();
    call(&host, "start_backups", json!({"path": chosen}));
    let at = host.state().backup.unwrap().at;
    drop(host);
    let (host, _) = start(&dir);
    let backup = host.state().backup.expect("still chosen");
    assert_eq!(backup.folder, chosen.to_str().unwrap());
    assert_eq!(backup.at, at);
}

/// Bridges are listed, and one not reached is refused, nothing added.
#[test]
fn a_bridge_not_reached_is_refused_and_none_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    assert_eq!(call(&host, "bridges", Value::Null), json!([]));
    let added = refused(
        &host,
        "add_bridge",
        json!({"url": "http://127.0.0.1:9", "allow_http": true}),
    );
    assert!(added["message"].is_string(), "{added}");
    assert_eq!(call(&host, "bridges", Value::Null), json!([]));
    assert_eq!(call(&host, "imported_notes", Value::Null), json!([]));
    let tor = call(&host, "tor_status", Value::Null);
    assert!(tor.is_null(), "{tor}");
}

/// A wallet is restored from the files of its backup: found first, then
/// installed in a fresh host's directory, as a bundle is; a wallet here,
/// or one of Bitcoin, is refused and leaves nothing behind.
#[test]
fn a_wallet_is_restored_from_the_files_of_its_backup() {
    let net = Net::new();
    let host = wallet_at(&net, "backed");
    let words = call(&host, "words", Value::Null);
    let prepared = call(
        &host,
        "prepare_backup",
        json!({"present": [], "force": true, "others": []}),
    );
    let files = prepared["files"].clone();
    let (fresh, _) = start(&net.dir("from-backup"));

    let nothing = call(
        &fresh,
        "find_backup",
        json!({"phrase": words, "network": "regtest", "files": []}),
    );
    assert!(nothing.is_null(), "{nothing}");
    let found = call(
        &fresh,
        "find_backup",
        json!({"phrase": words, "network": "regtest", "files": files}),
    );
    let generation = found["generation"].clone();
    assert!(generation.is_number(), "{found}");

    let mainnet = refused(
        &fresh,
        "from_backup",
        json!({"phrase": words, "network": "bitcoin", "files": files, "generation": generation}),
    );
    assert!(
        mainnet["message"]
            .as_str()
            .unwrap()
            .contains("test networks"),
        "{mainnet}"
    );
    assert!(!net.dir("from-backup").join("desktop.json").exists());
    let wrong = refused(
        &fresh,
        "from_backup",
        json!({"phrase": words, "network": "regtest", "files": files, "generation": 999}),
    );
    assert!(wrong["message"].is_string(), "{wrong}");
    assert!(!net.dir("from-backup").join("desktop.json").exists());
    assert!(!fresh.state().open);

    let state = call(
        &fresh,
        "from_backup",
        json!({"phrase": words, "network": "regtest", "files": files, "generation": generation}),
    );
    assert_eq!(state["open"], true, "{state}");
    assert_eq!(call(&fresh, "words", Value::Null), words);
    let again = refused(
        &fresh,
        "from_backup",
        json!({"phrase": words, "network": "regtest", "files": files, "generation": generation}),
    );
    assert!(
        again["message"].as_str().unwrap().contains("already"),
        "{again}"
    );
    // None of the staging stays.
    for name in [
        "restoring",
        "restoring-files",
        "backup-outbox",
        "backup-others",
    ] {
        assert!(!net.dir("from-backup").join(name).exists(), "{name}");
    }
}

/// The word `delete` removes the wallet's files, those of the directory
/// the host holds and no others; the host is then as before a wallet was
/// made, and makes another. The log and the lock stay.
#[test]
fn a_wallet_is_deleted_after_its_word_and_nothing_outside_its_directory() {
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("data");
    let neighbor = outer.path().join("neighbor.txt");
    std::fs::write(&neighbor, "keep").unwrap();
    let (host, _) = start(&dir);
    assert_eq!(
        refused(&host, "delete_wallet", json!({"confirm": "delete"}))["kind"],
        "invalid",
        "no wallet yet"
    );
    call(&host, "create", json!({"network": "regtest"}));
    assert!(licash_mobile_exists(&dir));
    let storage = call(&host, "storage", Value::Null);
    assert!(storage["wallet"].as_u64().unwrap() > 0, "{storage}");

    for args in [
        json!({}),
        json!({"confirm": ""}),
        json!({"confirm": "erase"}),
    ] {
        let asked = refused(&host, "delete_wallet", args);
        assert_eq!(asked["kind"], "invalid", "{asked}");
        assert!(host.state().open && licash_mobile_exists(&dir));
    }
    let state = call(&host, "delete_wallet", json!({"confirm": "delete"}));
    assert_eq!(state["open"], false, "{state}");
    assert!(!licash_mobile_exists(&dir));
    assert!(!dir.join("desktop.json").exists());
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["desktop.lock"], "only the host's lock stays");
    assert_eq!(std::fs::read(&neighbor).unwrap(), b"keep");
    let none = refused(&host, "words", Value::Null);
    assert!(none["message"].as_str().unwrap().contains("no wallet"));

    // Over again, in the same directory, with the same host.
    call(&host, "create", json!({"network": "regtest"}));
    assert!(host.state().open);
}

fn licash_mobile_exists(dir: &std::path::Path) -> bool {
    dir.join("wallet.sqlite").exists()
}

/// What the app logged is read back, its secrets cut out, and exported as
/// a file with a header; the log file stays under the wallet's directory.
#[test]
fn the_log_is_read_and_exported_without_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let log = Arc::new(licash_desktop::Log::in_dir(dir.path()));
    let host = Host::with_log(dir.path(), |_: &State| {}, log.clone()).unwrap();
    log.record("2026-12-05T10:00:00Z  INFO licash: sending id=ab hub=https://hub.example");
    log.record("2026-12-05T10:00:01Z  WARN licash: chain https://user:hunter2@esplora.example/api");
    log.record("2026-12-05T10:00:02Z  INFO licash: restoring words=abandon ability able");
    let lines = call(&host, "logs", Value::Null);
    let lines: Vec<&str> = lines
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    let exported = call(&host, "export_logs", Value::Null);
    assert_eq!(exported["name"], "licash-logs.txt");
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(exported["base64"].as_str().unwrap())
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.starts_with("Licash "), "{text}");
    assert!(
        text.contains("sending id=ab hub=https://hub.example"),
        "{text}"
    );
    for secret in ["hunter2", "abandon", "able"] {
        assert!(!text.contains(secret), "{secret} in {text}");
        assert!(!lines.iter().any(|l| l.contains(secret)), "{secret}");
    }
    assert!(dir.path().join("logs/app.log").is_file());
}

/// Tor started afresh forgets what it learned (its state and cache) and
/// opens the wallet again; off, or with no wallet, it is refused.
#[test]
fn tor_is_reset_by_forgetting_its_state_and_opening_the_wallet_again() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    let none = refused(&host, "reset_tor", Value::Null);
    assert_eq!(none["kind"], "invalid", "{none}");
    call(&host, "create", json!({"network": "regtest", "tor": true}));
    assert!(host.state().tor);
    let tor = dir.path().join("tor");
    for part in ["state", "cache"] {
        std::fs::create_dir_all(tor.join(part)).unwrap();
    }
    std::fs::write(tor.join("state/learned"), "x").unwrap();
    std::fs::write(tor.join("cache/consensus"), "x").unwrap();
    let state = call(&host, "reset_tor", Value::Null);
    assert_eq!(state["open"], true, "{state}");
    assert!(!tor.join("state/learned").exists());
    assert!(!tor.join("cache/consensus").exists());
    assert!(host.state().tor);
    assert!(call(&host, "words", Value::Null).is_string());

    call(&host, "settings", json!({"tor": false}));
    let off = refused(&host, "reset_tor", Value::Null);
    assert!(off["message"].as_str().unwrap().contains("off"), "{off}");
}

/// A wallet made here has its words due until they are shown; one of an
/// earlier version (settings without the field), and one restored, have
/// none due, so nothing is suggested of them.
#[test]
fn the_words_of_a_wallet_made_here_are_due_until_shown() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    assert_eq!(call(&host, "words_due", Value::Null), json!(true));
    // Kept across openings, until shown.
    drop(host);
    let (host, _) = start(dir.path());
    assert_eq!(call(&host, "words_due", Value::Null), json!(true));
    assert_eq!(call(&host, "has_words", Value::Null), json!(true));
    let words = call(&host, "words", Value::Null);
    assert_eq!(words.as_str().unwrap().split_whitespace().count(), 12);
    assert_eq!(call(&host, "words_due", Value::Null), json!(false));
    // Neither an earlier version's settings nor a restore suggest it.
    let earlier = tempfile::tempdir().unwrap();
    let (old, _) = start(earlier.path());
    call(&old, "create", json!({"network": "regtest"}));
    drop(old);
    let file = earlier.path().join("desktop.json");
    let mut settings: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    settings.as_object_mut().unwrap().remove("words_due");
    std::fs::write(&file, serde_json::to_vec(&settings).unwrap()).unwrap();
    let (old, _) = start(earlier.path());
    assert_eq!(call(&old, "words_due", Value::Null), json!(false));
    let restored = tempfile::tempdir().unwrap();
    let (host, _) = start(restored.path());
    call(
        &host,
        "restore",
        json!({"network": "regtest", "words": words.as_str().unwrap()}),
    );
    assert_eq!(call(&host, "words_due", Value::Null), json!(false));
}

/// The block server filters are read from is the network's own where the
/// settings say nothing (those of an earlier version too), none if empty,
/// else the URL named; asking nothing changes nothing.
#[test]
fn the_block_server_is_the_default_unless_named_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (host, told) = start(dir.path());
    call(&host, "create", json!({"network": "regtest"}));
    let file = dir.path().join("desktop.json");
    let kept = |file: &std::path::Path| -> Value {
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    };
    // Nothing named: the default, and nothing written of it.
    let before = told.lock().unwrap().len();
    assert_eq!(call(&host, "settings", Value::Null)["cdn"], "default");
    assert!(kept(&file).get("cdn").is_none());
    // Reading the settings opens nothing again.
    assert_eq!(told.lock().unwrap().len(), before);
    // A URL, none, the default again; each kept as Android keeps its `cdn`.
    let said = call(
        &host,
        "settings",
        json!({"cdn": " https://block.example/ "}),
    );
    assert_eq!(said["cdn"], "https://block.example");
    assert_eq!(kept(&file)["cdn"], "https://block.example");
    assert_eq!(call(&host, "settings", json!({"cdn": ""}))["cdn"], "");
    assert_eq!(kept(&file)["cdn"], "");
    assert_eq!(
        call(&host, "settings", json!({"cdn": "default"}))["cdn"],
        "default"
    );
    assert!(kept(&file).get("cdn").is_none());
    // One that is no server is refused, the setting as it was.
    let bad = refused(&host, "settings", json!({"cdn": "ftp://x.example"}));
    assert_eq!(bad["kind"], "invalid", "{bad}");
    assert_eq!(call(&host, "settings", Value::Null)["cdn"], "default");
    // Kept as named, across openings; and the settings of a wallet of an
    // earlier version, which has no such key, are the default.
    call(&host, "settings", json!({"cdn": "https://block.example"}));
    drop(host);
    let (host, _) = start(dir.path());
    assert_eq!(
        call(&host, "settings", Value::Null)["cdn"],
        "https://block.example"
    );
    drop(host);
    let mut settings = kept(&file);
    settings.as_object_mut().unwrap().remove("cdn");
    std::fs::write(&file, serde_json::to_vec(&settings).unwrap()).unwrap();
    let (host, _) = start(dir.path());
    assert_eq!(call(&host, "settings", Value::Null)["cdn"], "default");
    assert_eq!(call(&host, "words_due", Value::Null), json!(true));
}

/// Restoring from the backup's folder reads the backup files of the folder chosen and of a wallet's own
/// folder in it, and nothing else: no other name, no link, none too large, no folder of too many entries.
#[test]
fn a_backup_folder_is_read_for_its_backup_files_only() {
    let root = tempfile::tempdir().unwrap();
    let chosen = root.path().join("Sync");
    let own = chosen.join("Licash-0123abcd");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(chosen.join("Photos")).unwrap();
    std::fs::create_dir_all(own.join("Licash-ffff")).unwrap();
    std::fs::write(own.join("s-2-ab12.lcb"), b"two").unwrap();
    std::fs::write(own.join("s-1-ab12.lcb"), b"one").unwrap();
    std::fs::write(own.join("notes.txt"), b"x").unwrap();
    std::fs::write(own.join("s-9-ab12.lcb.part"), b"x").unwrap();
    std::fs::write(own.join("Licash-ffff").join("s-8-ab12.lcb"), b"too deep").unwrap();
    std::fs::write(chosen.join("Photos").join("s-7-ab12.lcb"), b"hidden").unwrap();
    std::fs::write(chosen.join("b-ff.lcb"), b"blob").unwrap();
    let outside = root.path().join("outside.lcb");
    std::fs::write(&outside, b"secret").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, own.join("s-5-ab12.lcb")).unwrap();
        std::os::unix::fs::symlink(root.path(), chosen.join("Licash-abc")).unwrap();
    }
    let (host, _) = start(&root.path().join("data"));
    let read = call(&host, "read_backup_folder", json!({"path": chosen}));
    let mut names: Vec<&str> = read
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["b-ff.lcb", "s-1-ab12.lcb", "s-2-ab12.lcb"],
        "{read}"
    );
    let two = read
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "s-2-ab12.lcb")
        .unwrap();
    assert_eq!(two["base64"], "dHdv");

    // The wallet's own folder, chosen itself.
    let own_read = call(&host, "read_backup_folder", json!({"path": own}));
    assert_eq!(own_read.as_array().unwrap().len(), 2, "{own_read}");

    // Not a folder; and one of more entries than backups are.
    assert!(
        refused(&host, "read_backup_folder", json!({"path": outside}))["message"]
            .as_str()
            .unwrap()
            .contains("not a folder")
    );
    let many = root.path().join("many");
    std::fs::create_dir(&many).unwrap();
    for i in 0..=licash_desktop::READ_ENTRIES_MOST {
        std::fs::write(many.join(format!("f{i}.txt")), b"").unwrap();
    }
    assert!(
        refused(&host, "read_backup_folder", json!({"path": many}))["message"]
            .as_str()
            .unwrap()
            .contains("more than 4096")
    );
    // A folder with no backups reads none.
    let empty = root.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert_eq!(
        call(&host, "read_backup_folder", json!({"path": empty})),
        json!([])
    );
}

/// A wallet of a build before value notes does not open: the host offers
/// what giving its notes up keeps and gives up, and does it only when
/// asked, then opening the wallet with its coins, the old wallet kept aside.
#[test]
fn a_wallet_before_value_notes_is_upgraded_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/licash-wallet/tests/fixtures/wallet-v7.sqlite");
    std::fs::copy(fixture, dir.path().join("wallet.sqlite")).unwrap();
    let (host, told) = start(dir.path());

    let state = host.state();
    assert!(!state.open && state.problem.is_some(), "{state:?}");
    let offered = state.upgrade.expect("the upgrade is offered");
    assert!(offered.coins.count > 0, "{offered:?}");
    assert!(dir.path().join("wallet.sqlite").exists());
    assert!(refused(&host, "words", Value::Null)["message"]
        .as_str()
        .unwrap()
        .contains("no wallet"));

    let done = call(&host, "give_up_notes", Value::Null);
    let aside = std::path::PathBuf::from(done["aside"].as_str().unwrap());
    assert!(aside.join("wallet.sqlite").is_file(), "{done}");
    let state = host.state();
    assert!(state.open && state.problem.is_none() && state.upgrade.is_none());
    assert!(told.lock().unwrap().iter().any(|s| s.open));

    let again = refused(&host, "give_up_notes", Value::Null);
    assert_eq!(again["kind"], "invalid", "{again}");
}

/// Nothing is given up of a directory with no wallet before value notes.
#[test]
fn giving_up_notes_is_refused_without_an_old_wallet() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = start(dir.path());
    assert!(host.state().upgrade.is_none());
    assert!(refused(&host, "give_up_notes", Value::Null)["kind"].is_string());
    call(&host, "create", json!({"network": "regtest"}));
    assert!(host.state().upgrade.is_none());
    assert_eq!(
        refused(&host, "give_up_notes", Value::Null)["kind"],
        "invalid"
    );
}

/// The last second of the day `days` after today.
fn late(days: u64) -> u64 {
    let today = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400;
    (today + days) * 86_400 + 86_399
}

/// A wallet at the hub of `net`, paid 2,800 sat in notes there.
fn funded(net: &Net, name: &str) -> Arc<Host> {
    let host = wallet_at(net, name);
    let code = call(&host, "payment_code", json!({}));
    let code: PaymentCode = code["qr"].as_str().unwrap().parse().unwrap();
    let payment = mint::paid(
        (&net.hub, &net.dir("seed"), &net.url),
        &code.licash.unwrap().address,
        Msat::sats(2_800),
    );
    call(
        &host,
        "receive",
        json!({"payment": serde_json::to_string(&payment).unwrap(), "trust": false}),
    );
    host
}

/// Backups at the hubs are on by default, written at a hub that keeps them
/// when due and read back the day after, shown hub by hub, and stopped
/// when turned off.
#[test]
fn backups_at_a_hub_are_written_read_back_shown_and_turned_off_through_calls() {
    let net = Net::backing();
    let host = funded(&net, "keeper");
    assert_eq!(call(&host, "hub_backups", Value::Null), json!(true));
    let shown = call(&host, "hub_backup_status", Value::Null);
    let shown = shown.as_array().unwrap();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0]["hub"], net.url.as_str());
    assert_eq!(shown[0]["price_sat"], 2);
    assert_eq!(shown[0]["kept_for_days"], 90);
    assert_eq!(shown[0]["last_written_at"], Value::Null);

    let round = host.hub_backup_round_at(late(0)).unwrap();
    assert_eq!(
        (round["written"].as_u64(), round["failed"].as_u64()),
        (Some(1), Some(0)),
        "{round}"
    );
    let shown = call(&host, "hub_backup_status", Value::Null);
    assert_eq!(shown[0]["parts"], 1, "{shown}");
    assert!(shown[0]["last_written_at"].is_u64() && shown[0]["kept_until"].is_u64());

    let next = host.hub_backup_round_at(late(1)).unwrap();
    assert_eq!(next["audited"], 1, "{next}");
    let shown = call(&host, "hub_backup_status", Value::Null);
    assert_eq!(shown[0]["audit_ok"], true, "{shown}");

    call(&host, "set_hub_backups", json!({"on": false}));
    assert_eq!(call(&host, "hub_backups", Value::Null), json!(false));
    let off = host.hub_backup_round_at(late(2)).unwrap();
    assert_eq!(
        (off["written"].as_u64(), off["audited"].as_u64()),
        (Some(0), Some(0)),
        "{off}"
    );
    call(&host, "set_hub_backups", json!({"on": true}));
    assert_eq!(call(&host, "hub_backups", Value::Null), json!(true));
}

/// A hub keeping no backups has none to show; a round at it does nothing.
#[test]
fn a_hub_keeping_no_backups_has_none_to_show_or_write() {
    let net = Net::new();
    let host = funded(&net, "bare");
    assert_eq!(call(&host, "hub_backup_status", Value::Null), json!([]));
    let round = host.hub_backup_round_at(late(0)).unwrap();
    assert_eq!(round["written"], 0, "{round}");
}

/// A wallet made again of the words alone restores its notes from the hub
/// that kept its backup, given the hub's address; a hub that answers no
/// backup says so and loses nothing.
#[test]
fn a_wallet_made_of_its_words_restores_its_notes_from_the_hubs() {
    let net = Net::backing();
    let host = funded(&net, "first");
    host.hub_backup_round_at(late(0)).unwrap();
    let words = call(&host, "words", Value::Null);

    let (again, _) = start(&net.dir("again"));
    call(
        &again,
        "restore",
        json!({"network": "regtest", "words": words}),
    );
    let nothing = call(&again, "restore_from_hubs", json!({"urls": []}));
    assert_eq!(nothing["made_at"], Value::Null, "{nothing}");
    let bad = call(
        &again,
        "restore_from_hubs",
        json!({"urls": ["http://127.0.0.1:1"]}),
    );
    assert_eq!(bad["made_at"], Value::Null, "{bad}");
    assert_eq!(bad["problems"].as_array().unwrap().len(), 1, "{bad}");

    let found = call(&again, "restore_from_hubs", json!({"urls": [net.url]}));
    assert!(found["made_at"].is_u64(), "{found}");
    assert_eq!(found["from"], net.url.as_str());
    assert!(found["notes"].as_u64().unwrap() > 0, "{found}");
    assert_eq!(found["contracts"], 0, "{found}");
    assert_eq!(found["recoveries"], 0, "{found}");
    assert_eq!(found["contract_problems"], json!([]), "{found}");
    assert_eq!(
        call(&again, "hubs", Value::Null).as_array().unwrap().len(),
        1
    );
    let balance = call(&again, "balance", Value::Null);
    assert!(balance["notes_msat"].as_u64().unwrap() > 0, "{balance}");
}

/// What a wallet's `receipt_action` answered to `request`, as its web view
/// reads it.
fn receipt(host: &Host, request: Value) -> Value {
    let answer = call(
        host,
        "receipt_action",
        json!({"request": request.to_string()}),
    );
    serde_json::from_str(answer.as_str().expect("a JSON text")).unwrap()
}

/// A payee's invoice paid by two wallets: both offers are found by the
/// payee only on a sync, the one it accepts is paid and proven to its payer,
/// the other is a duplicate, and the proof is verified by a third wallet.
#[test]
fn an_invoice_is_previewed_paid_synced_accepted_and_proven_through_calls() {
    let net = Net::new();
    net.hub.read_with(Arc::new(|| {
        licash_hub::Reads::wide(100_000)
            .with_point_locks()
            .with_signature_locks()
    }));
    let (alice, carol) = (funded(&net, "alice"), funded(&net, "carol"));
    let bob = wallet_at(&net, "bob");
    let hubs = receipt(&bob, json!({"action": "hubs"}));
    assert_eq!(hubs[0]["url"], net.url.as_str(), "{hubs}");
    assert_eq!(hubs[0]["invoices"], true, "{hubs}");

    let invoice = receipt(
        &bob,
        json!({"action": "invoice", "url": net.url, "amount_msat": 10_000, "description": "tea"}),
    );
    let text = invoice["text"].as_str().unwrap().to_owned();
    let preview = json!({"action": "preview", "text": text});
    let price = receipt(&alice, preview.clone());
    assert_eq!(price["amount_msat"], 10_000, "{price}");
    let pay = json!({"action": "pay", "text": text, "max_fee_msat": price["fee_msat"],
        "max_locked_msat": price["locked_msat"], "expiry": price["expiry"]});

    let first = receipt(&alice, pay.clone());
    assert_eq!(first["delivered"], true, "{first}");
    let other = receipt(&carol, pay);
    let sent = receipt(&alice, json!({"action": "list"}));
    assert_eq!(sent[0]["state"], "pending", "{sent}");

    assert_eq!(receipt(&bob, json!({"action": "local"})), json!([]));
    let offers = receipt(&bob, json!({"action": "sync"}));
    let offers = offers.as_array().unwrap();
    assert_eq!(offers.len(), 2, "{offers:?}");
    assert!(offers.iter().all(|o| o["state"] == "pending"), "{offers:?}");
    let local = receipt(&bob, json!({"action": "local"}));
    assert_eq!(local.as_array().unwrap().len(), 2, "{local}");

    let accepted = receipt(&bob, json!({"action": "accept", "text": first["text"]}));
    assert_eq!(accepted["id"], first["id"], "{accepted}");
    assert_eq!(call(&bob, "balance", Value::Null)["notes_msat"], 10_000);
    let history = receipt(&bob, json!({"action": "sync"}));
    let state = |id: &Value| {
        history
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == *id)
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(state(&first["id"]), "paid");
    assert_eq!(state(&other["id"]), "duplicate");
    let again = bob.call(
        "receipt_action",
        json!({"request": json!({"action": "accept", "text": other["text"]}).to_string()}),
    );
    assert!(again.is_err());

    let paid = receipt(&alice, json!({"action": "sync"}));
    let line = paid
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == first["id"])
        .unwrap();
    assert_eq!(line["state"], "paid", "{paid}");
    let proof = line["receipt"].as_str().expect("a receipt").to_owned();
    assert!(proof.starts_with("licash:tlicashproof1"), "{proof}");

    let verified = receipt(&carol, json!({"action": "inspect", "text": proof}));
    assert_eq!(verified["attribution"], "invoice", "{verified}");
    let own = receipt(&carol, json!({"action": "sync"}));
    let own = own
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == other["id"])
        .unwrap();
    assert_ne!(own["state"], "paid", "{own}");
    assert_eq!(own["receipt"], Value::Null, "{own}");
}
