//! The desktop host against a hub in this process and a mock Esplora, as
//! its web view calls it: a wallet made, restored and opened again, paid
//! on Bitcoin and finding it in whole blocks, and what it refuses.

#[path = "../../../hub/tests/chain/mod.rs"]
mod chain;
#[path = "../../../hub/tests/esplora/mod.rs"]
mod esplora;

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
use licash_api::Fee;
use licash_chain_client::Source;
use licash_desktop::{Host, State};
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
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        Hub::init(&seed, &db, 6).unwrap();
        let fee = Fee {
            base: Msat::sats(1),
            ppm: 0,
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
            deposits: None,
            tweaks: Some(net.tweaks.clone()),
            inbox: None,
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
    assert_eq!(words.split_whitespace().count(), 24);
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
