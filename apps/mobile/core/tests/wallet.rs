//! The mobile wallet against a hub in this process, over HTTP: paid on
//! Bitcoin at its silent payment address, found through a light client,
//! moved to notes, paying another wallet in them through its mailbox or by
//! hand; and what it refuses.

#[path = "../../../hub/tests/chain/mod.rs"]
mod chain;
#[path = "../../../hub/tests/esplora/mod.rs"]
mod esplora;
mod mint;

use std::sync::{
    atomic::{AtomicBool, AtomicI64, Ordering},
    Arc, Mutex,
};

use axum::response::IntoResponse;
use bitcoin::{
    absolute::LockTime,
    bip158::BlockFilter,
    consensus::{deserialize, serialize},
    hashes::Hash,
    key::TweakedPublicKey,
    secp256k1::{Secp256k1, SecretKey},
    transaction, Amount, Block, BlockHash, CompressedPublicKey, OutPoint, ScriptBuf, Sequence,
    Transaction, TxIn, TxOut, Txid, Witness,
};
use licash::amount::Msat;
use licash_api::{Fee, SpendFee};
use licash_chain_client::Source;
use licash_hub::{Hub, Policy, Timing};
use licash_hub_service::{
    tweaks::{step, Tweaks},
    Services,
};
use licash_mobile::{
    activity_json, bearers::bearer_frames, default_relays, set_logger, wallet_exists, Activity,
    Balance, BearerScan, BearerStatus, ChainError, ChainSource, Details, DisputeTrial, Dust,
    DustPlace, Fees, FeesRaised, Kind, LicashError, Logger, Network, Onchain, PaidTo, PayOffer,
    PayQuote, Rate, ScanRead, Scanned, State, TorClient, Wallet, BEARER_MEMO, BEARER_TAKEN_BACK,
    BEARER_TAKEN_BACK_MEMO,
};
use licash_nostr::{Announcement, Announcer, Role, Route};
use licash_wallet::PaymentCode;
use nostr_sdk::prelude::MockRelay;

/// Short, as the wallet CLI's tests have it.
const TIMING: Timing = Timing {
    window: 20,
    reaction: 2,
    min_depth: 1,
    tx_min_depth: 1,
    max_headers: 4032,
    bury: 6,
    max_lag: 120,
};

/// A hub charging 1 on a payment, and indexing tweaks from block 3, over a mock Esplora; mailbox relays
/// if asked.
struct Net {
    runtime: tokio::runtime::Runtime,
    hub: Arc<Hub>,
    tweaks: Arc<Tweaks>,
    source: Source,
    backend: esplora::Shared,
    url: String,
    relay: Option<MockRelay>,
    /// The hub answers 503 to everything while set.
    down: Arc<AtomicBool>,
    dir: tempfile::TempDir,
}

impl Net {
    fn new(relays: bool) -> Self {
        Self::with(relays, true)
    }

    /// The hub serving tweaks only if `tweaks`.
    fn with(relays: bool, tweaks: bool) -> Self {
        Self::built(relays, tweaks, false, false)
    }

    /// [`Net::new`], with relays, the hub keeping the payments its wallets
    /// ask it to for their payees, as hubs do.
    fn keeping() -> Self {
        Self::built(true, true, true, false)
    }

    /// [`Net::new`], the hub keeping the backups its wallets pay it for.
    fn backing() -> Self {
        Self::built(true, true, false, true)
    }

    fn built(relays: bool, tweaks: bool, keeps: bool, backs: bool) -> Self {
        let serves_tweaks = tweaks;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let relay = relays.then(|| relay(&runtime));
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
        let source: Source = esplora::serve(backend.clone()).parse().unwrap();
        let tweaks = Arc::new(Tweaks::open(&dir.path().join("tweaks.sqlite")).unwrap());
        let mut net = Self {
            runtime,
            hub,
            tweaks,
            source,
            backend,
            url: String::new(),
            relay,
            down: Arc::new(AtomicBool::new(false)),
            dir,
        };
        net.mine(3, Vec::new());
        let relays = match &net.relay {
            Some(relay) => vec![net.runtime.block_on(relay.url()).to_string()],
            None => Vec::new(),
        };
        let services = Services {
            tweaks: serves_tweaks.then(|| net.tweaks.clone()),
            inbox: keeps.then(|| {
                let path = net.dir.path().join("hub.sqlite");
                Arc::new(licash_hub_service::inbox::Inbox::open(&path, Default::default()).unwrap())
            }),
            backups: backs.then(|| {
                let path = net.dir.path().join("backups.sqlite");
                Arc::new(
                    licash_hub_service::backups::Backups::open(
                        &path,
                        licash_api::backups::Terms::default(),
                        1_000,
                    )
                    .unwrap(),
                )
            }),
            relays,
            contracts: None,
            urls: Default::default(),
            ingress: Default::default(),
            revision: None,
        };
        let down = net.down.clone();
        let app = licash_hub_service::router(net.hub.clone(), services).layer(
            axum::middleware::from_fn(move |request, next: axum::middleware::Next| {
                let down = down.load(Ordering::SeqCst);
                async move {
                    if down {
                        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    next.run(request).await
                }
            }),
        );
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
            let ids: Vec<Txid> = txs.iter().map(Transaction::compute_txid).collect();
            backend.mempool.retain(|t| !ids.contains(&t.compute_txid()));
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
    /// payment to `to` from the `n`th payer, at `sat_per_vb`: what the
    /// light client reads as the rate the chain confirms at.
    fn mine_at_rate(&self, sat_per_vb: u64, n: u8, to: &str) {
        let tx = self.pay_plain(to, 1_000, n);
        let fees = (sat_per_vb * 250 * tx.weight().to_wu()).div_ceil(1_000);
        {
            let mut backend = self.backend.lock().unwrap();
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

    /// Mine what was sent, in one block.
    fn confirm_sent(&self) {
        let sent = self.sent();
        self.mine(1, sent);
    }

    fn sent(&self) -> Vec<Transaction> {
        self.backend.lock().unwrap().mempool.clone()
    }

    fn height(&self) -> u32 {
        self.backend.lock().unwrap().chain.height()
    }

    fn dir(&self, name: &str) -> String {
        self.dir.path().join(name).display().to_string()
    }

    /// A new wallet `name`, made at `birthday`, trusting the hub.
    fn wallet(&self, name: &str, birthday: u32) -> Arc<Wallet> {
        let wallet = Wallet::create(self.dir(name), Network::Regtest, birthday, None).unwrap();
        wallet.add_hub(self.url.clone()).unwrap();
        wallet
    }

    /// Pay `value` to the silent payment address of the payment code
    /// `code`, from a P2WPKH coin of the `n`th payer: unconfirmed.
    fn pay_silent(&self, code: &str, value: u64, n: u8) -> Transaction {
        let code: PaymentCode = code.parse().unwrap();
        let to = code.silent.expect("a silent payment address");
        let secp = Secp256k1::new();
        let sender = SecretKey::from_slice(&[n; 32]).unwrap();
        let key = CompressedPublicKey(sender.public_key(&secp));
        let previous_output = OutPoint::new(Txid::from_byte_array([n; 32]), 0);
        let spent = ScriptBuf::new_p2wpkh(&key.wpubkey_hash());
        let mut backend = self.backend.lock().unwrap();
        backend.outside.insert(previous_output, spent);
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

/// A Nostr relay in this process, tried again should another socket take
/// the port it probed.
fn relay(runtime: &tokio::runtime::Runtime) -> MockRelay {
    let mut failed = None;
    for _ in 0..5 {
        match runtime.block_on(MockRelay::run()) {
            Ok(relay) => return relay,
            Err(e) => failed = Some(e),
        }
    }
    panic!("no mock relay: {failed:?}");
}

/// The mock's chain as a phone's light client serves it: the blocks'
/// compact filters, the blocks it asks for, counted, and a broadcast that
/// can be made to fail.
struct Light {
    backend: esplora::Shared,
    fetched: Mutex<Vec<u32>>,
    failing: AtomicBool,
    accepted_error: AtomicBool,
    /// Added to the times blocks claim.
    skew: AtomicI64,
    /// The heights it says, in turn, in place of its chain's: the last
    /// for good. Its chain's if none.
    heights: Mutex<Vec<u32>>,
}

impl Light {
    fn new(net: &Net) -> Arc<Self> {
        Arc::new(Self {
            backend: net.backend.clone(),
            fetched: Mutex::new(Vec::new()),
            failing: AtomicBool::new(false),
            accepted_error: AtomicBool::new(false),
            skew: AtomicI64::new(0),
            heights: Mutex::default(),
        })
    }

    /// The heights of the blocks fetched since last asked.
    fn fetched(&self) -> Vec<u32> {
        std::mem::take(&mut self.fetched.lock().unwrap())
    }

    fn block_of(&self, hash: &[u8]) -> Result<Block, ChainError> {
        let hash = BlockHash::from_byte_array(hash.try_into().unwrap());
        let backend = self.backend.lock().unwrap();
        let block = backend.chain.blocks.iter().find(|b| b.block_hash() == hash);
        block.cloned().ok_or_else(|| ChainError::Failed {
            reason: format!("no block {hash}"),
        })
    }
}

impl ChainSource for Light {
    fn height(&self) -> Result<u32, ChainError> {
        let mut heights = self.heights.lock().unwrap();
        match heights.len() {
            0 => Ok(self.backend.lock().unwrap().chain.height()),
            1 => Ok(heights[0]),
            _ => Ok(heights.remove(0)),
        }
    }

    fn hash(&self, height: u32) -> Result<Vec<u8>, ChainError> {
        let backend = self.backend.lock().unwrap();
        match backend.chain.blocks.get(height as usize) {
            Some(block) => Ok(block.block_hash().to_byte_array().to_vec()),
            None => Err(ChainError::Failed {
                reason: format!("no block {height}"),
            }),
        }
    }

    /// Its block's header, no block counted as fetched.
    fn header(&self, height: u32) -> Result<Vec<u8>, ChainError> {
        let backend = self.backend.lock().unwrap();
        match backend.chain.blocks.get(height as usize) {
            Some(block) => Ok(serialize(&block.header)),
            None => Err(ChainError::Failed {
                reason: format!("no block {height}"),
            }),
        }
    }

    fn filter(&self, hash: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let block = self.block_of(&hash)?;
        let backend = self.backend.lock().unwrap();
        let spent = |outpoint: &OutPoint| {
            let mut made = backend.chain.blocks.iter().flat_map(|b| &b.txdata);
            let made = made.find(|tx| tx.compute_txid() == outpoint.txid);
            let made = made.and_then(|tx| tx.output.get(outpoint.vout as usize));
            let made = made.map(|output| output.script_pubkey.clone());
            let outside = backend.outside.get(outpoint).cloned();
            outside
                .or(made)
                .ok_or(bitcoin::bip158::Error::UtxoMissing(*outpoint))
        };
        Ok(BlockFilter::new_script_filter(&block, spent)
            .unwrap()
            .content)
    }

    fn block(&self, hash: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let block = self.block_of(&hash)?;
        let backend = self.backend.lock().unwrap();
        let height = backend.chain.blocks.iter().position(|b| *b == block);
        self.fetched.lock().unwrap().push(height.unwrap() as u32);
        Ok(serialize(&block))
    }

    fn broadcast(&self, tx: Vec<u8>) -> Result<(), ChainError> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(ChainError::Failed {
                reason: "no peers".into(),
            });
        }
        let tx: Transaction = deserialize(&tx).unwrap();
        let mut backend = self.backend.lock().unwrap();
        if !backend.mempool.contains(&tx) {
            backend.mempool.push(tx);
        }
        if self.accepted_error.load(Ordering::SeqCst) {
            return Err(ChainError::Failed {
                reason: "response lost after relay".into(),
            });
        }
        Ok(())
    }

    /// Ten minutes apart, the tip's now: the times its headers claim are
    /// of 2011.
    fn time(&self, height: u32) -> Result<i64, ChainError> {
        let tip = self.backend.lock().unwrap().chain.height();
        if height > tip {
            return Err(ChainError::Failed {
                reason: format!("no block {height}"),
            });
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        Ok(now - i64::from(tip - height) * 600 + self.skew.load(Ordering::SeqCst))
    }

    fn unconfirmed(&self, script: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let backend = self.backend.lock().unwrap();
        let paying = backend.mempool.iter().filter(|tx| {
            let mut outputs = tx.output.iter();
            outputs.any(|o| o.script_pubkey.as_bytes() == script.as_slice())
        });
        Ok(paying.flat_map(serialize).collect())
    }
}

/// The lines logged, by level.
#[derive(Default)]
struct Lines(Mutex<Vec<(String, String)>>);

impl Logger for Lines {
    fn log(&self, level: String, line: String) {
        self.0.lock().unwrap().push((level, line));
    }
}

/// Look until caught up with the chain: the coins found, and their worth.
fn scan(wallet: &Wallet, light: &Arc<Light>) -> (u32, u64) {
    let (mut found, mut value) = (0, 0);
    loop {
        let scan = wallet.scan(light.clone()).unwrap();
        found += scan.found;
        value += scan.found_value;
        if scan.next > scan.height {
            return (found, value);
        }
    }
}

fn invalid(result: Result<impl std::fmt::Debug, LicashError>) -> String {
    match result {
        Err(LicashError::Invalid { reason }) => reason,
        other => panic!("not refused as invalid: {other:?}"),
    }
}

/// What `wallet` holds in notes, in msat.
fn mainnet_code() -> String {
    licash_wallet::LicashCode {
        network: licash::spend::ChainProfile::Core30Mainnet,
        address: licash::address::OwnerKeys::from_seed(&[1; 32])
            .unwrap()
            .address(),
        mailbox: None,
        hubs: vec![licash_wallet::HubId([1; 16])],
        locations: vec![],
    }
    .to_string()
}

fn notes(wallet: &Wallet) -> u64 {
    wallet.balance().unwrap().notes_msat
}

#[test]
fn a_phone_fetches_the_tweaks_ahead_and_looks_with_them() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    // Not watching yet: nothing to fetch ahead, the scan starts it.
    assert!(alice.tweaks(light.clone()).unwrap().is_none());
    let first = alice.scan_with(light.clone(), None).unwrap();
    assert!(first.next > first.height);
    assert!(alice.tweaks(light.clone()).unwrap().is_none());
    let payment = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![payment]);
    let ahead = alice.tweaks(light.clone()).unwrap();
    assert!(ahead.is_some());
    let scan = alice.scan_with(light.clone(), ahead).unwrap();
    assert!(scan.tweaks);
    assert_eq!((scan.found, scan.found_value), (1, 3_000));
    assert_eq!((scan.next, scan.height), (net.height() + 1, net.height()));
}

#[test]
fn coins_found_on_bitcoin_take_their_blocks_time_in_the_history() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    net.mine(2, Vec::new());
    let payment = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![payment]);
    let block = net.height();
    net.mine(2, Vec::new());
    assert_eq!(scan(&alice, &light), (1, 3_000));
    let history = alice.history().unwrap();
    assert_eq!(history[0].detail, format!("block {block}"));
    // The fake chain's times move with the clock: seconds apart at most.
    let claimed = light.time(block).unwrap();
    let at = history[0].at.expect("the time of its block");
    assert!((at - claimed).abs() <= 5, "{at} for a block of {claimed}");
}

#[test]
fn a_phone_opened_again_dates_its_coins_before_any_scan_and_keeps_what_is_unconfirmed_first() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    let mut coins = Vec::new();
    for n in 1..=2 {
        net.mine(2, Vec::new());
        let payment = net.pay_silent(&code.qr, 30_000, n);
        coins.push(OutPoint::new(payment.compute_txid(), 0));
        net.mine(1, vec![payment]);
    }
    net.mine(2, Vec::new());
    assert_eq!(scan(&alice, &light), (2, 60_000));
    // One coin on its way out: no block yet, so no date.
    let address = alice.bitcoin_address().unwrap();
    let quote = alice
        .coin_send_quote(light.clone(), coins[1].to_string(), address.clone())
        .unwrap();
    alice
        .send_coin(light.clone(), coins[1].to_string(), address, quote.fee_rate)
        .unwrap();
    let before = alice.history().unwrap();
    assert!(before[0].at.is_none(), "{before:?}");
    assert!(before[1..].iter().all(|a| a.at.is_some()), "{before:?}");
    drop(alice);

    // Opened again, nothing scanned: the same lines in the same order.
    let alice = Wallet::open(net.dir("alice"), None).unwrap();
    let after = alice.history().unwrap();
    assert_eq!(after, before);
    let ats: Vec<_> = after[1..].iter().map(|a| a.at.unwrap()).collect();
    assert!(ats.windows(2).all(|w| w[0] >= w[1]), "{ats:?}");
}

#[test]
fn a_phone_refuses_what_it_cannot_do_and_retries_an_uncertain_broadcast() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let dir = net.dir("alice");
    assert!(!wallet_exists(dir.clone()));
    let alice = Wallet::create(dir.clone(), Network::Regtest, 0, None).unwrap();
    assert!(wallet_exists(dir.clone()));
    let again = Wallet::create(dir.clone(), Network::Regtest, 0, None).map(|_| ());
    assert!(invalid(again).contains("already"));
    drop(alice);
    let alice = Wallet::open(dir, None).unwrap();
    assert_eq!((alice.network(), alice.tor()), (Network::Regtest, false));

    // No hub: Bitcoin is looked in all the same, with no tweaks to find
    // silent payments with, and nothing to move to.
    let looked = alice.scan(light.clone()).unwrap();
    assert!(!looked.tweaks);
    assert_eq!((looked.found, looked.found_value), (0, 0));
    assert!(
        invalid(alice.move_to_licash(light.clone())).contains("Coins can't be moved to Licash now")
    );
    assert_eq!(
        alice
            .move_coin_fee(light.clone(), "x:0".into(), None)
            .unwrap(),
        None
    );
    assert!(alice.collect().unwrap().is_empty());

    // Onion hubs need Tor; hubs down are unavailable.
    let onion = "http://licashhubv3licashhubv3licashhubv3licashhubv3licashhubqd.onion";
    assert!(matches!(
        alice.add_hub(onion.into()),
        Err(LicashError::NeedsTor)
    ));
    let down = alice.add_hub("http://127.0.0.1:1".into());
    assert!(
        matches!(down, Err(LicashError::Unavailable { .. })),
        "{down:?}"
    );
    assert!(alice.hubs().unwrap().is_empty());
    // Not answering, it rests: passed over at once by the app's own
    // rounds, asked still when the user adds it.
    assert!(alice.hub_resting_ms("http://127.0.0.1:1".into()).is_some());
    let passed = alice.relearn_hub("http://127.0.0.1:1".into());
    assert!(
        matches!(&passed, Err(LicashError::Unavailable { reason }) if reason.contains("did not answer lately")),
        "{passed:?}"
    );
    let asked = alice.add_hub("http://127.0.0.1:1".into());
    assert!(
        matches!(&asked, Err(LicashError::Unavailable { reason }) if !reason.contains("lately")),
        "{asked:?}"
    );
    assert_eq!(alice.hub_answers_ms("http://127.0.0.1:1".into()), None);
    let hub = alice.add_hub(net.url.clone()).unwrap();
    assert!(hub.silent && !hub.mailbox);
    assert!(alice.hub_answers_ms(net.url.clone()).is_some());
    assert_eq!(alice.hub_resting_ms(net.url.clone()), None);
    assert_eq!(alice.relearn_hub(net.url.clone()).unwrap().url, hub.url);
    // A hub naming no relays: no mailbox to look in.
    assert!(alice.collect().unwrap().is_empty());

    // Codes and payments it cannot take.
    assert!(invalid(alice.scanned("garbage".into())).contains("neither"));
    let elsewhere = Wallet::create(net.dir("mainnet"), Network::Bitcoin, 0, None).unwrap();
    assert!(invalid(elsewhere.payment_code(None)).contains("add a hub"));
    assert!(invalid(alice.scanned(mainnet_code())).contains("not on"));
    assert!(invalid(alice.pay(mainnet_code(), Some(10_000), None, None)).contains("not on"));
    assert!(!invalid(alice.pay("garbage".into(), Some(10_000), None, None)).is_empty());
    let bob = net.wallet("bob", 0);
    let asking = bob.payment_code(Some(500_000)).unwrap();
    assert!(
        invalid(alice.pay(asking.text.clone(), Some(400_500), None, None))
            .contains("asks for 500 sat, not 400.5 sat")
    );
    let open = bob.payment_code(None).unwrap();
    assert!(invalid(alice.pay(open.text.clone(), None, None, None)).contains("does not say"));
    // No notes to pay with, and no Bitcoin address to fall back to: a
    // code pays in notes only.
    let unfunded = invalid(alice.pay(open.text, Some(10_000), None, None));
    assert!(
        unfunded.contains("holding 10 sat and the fee"),
        "{unfunded}"
    );
    assert!(!unfunded.contains("on Bitcoin"), "{unfunded}");
    assert!(invalid(alice.receive("{}".into(), false)).contains("not a payment"));
    assert!(alice.history().unwrap().is_empty());
}

#[test]
fn a_phone_refuses_a_move_of_too_little_and_retries_an_uncertain_broadcast() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", 0);

    // Nothing paid on Bitcoin yet: too little to move.
    match alice.move_to_licash(light.clone()) {
        Err(LicashError::Insufficient {
            needed_msat,
            available_msat,
        }) => {
            assert_eq!(available_msat, 0);
            assert!(needed_msat > 301_000, "{needed_msat}");
        }
        other => panic!("{other:?}"),
    }

    // A generic broadcast error cannot prove the signed spend was never
    // relayed. Its inputs stay reserved and scanning retries that spend.
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.text, 3_000, 1);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    light.failing.store(true, Ordering::SeqCst);
    let failed = alice.move_to_licash(light.clone());
    assert!(
        matches!(failed, Err(LicashError::Unavailable { .. })),
        "{failed:?}"
    );
    let moving = Balance {
        moving: 3_000,
        ..Balance::default()
    };
    assert_eq!(alice.balance().unwrap(), moving);
    assert!(net.sent().is_empty());
    light.failing.store(false, Ordering::SeqCst);
    scan(&alice, &light);
    assert_eq!(alice.balance().unwrap(), moving);
    assert_eq!(net.sent().len(), 1);
}

#[test]
fn a_phone_looks_for_payments_from_its_birthday_or_all_the_hub_indexed() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let born = net.height() + 2;
    let young = net.wallet("young", born);
    // Its birthday lost: everything the hub indexed is looked in.
    let unsure = net.wallet("unsure", born);
    std::fs::remove_file(net.dir.path().join("unsure/app.json")).unwrap();
    let pay = |n: u8| {
        let to_young = net.pay_silent(&young.bitcoin_code(None).unwrap().text, 2_000, n);
        let to_unsure = net.pay_silent(&unsure.bitcoin_code(None).unwrap().text, 2_000, n + 1);
        net.mine(1, vec![to_young, to_unsure]);
        net.height()
    };
    let before = pay(1);
    net.mine(1, Vec::new());
    let after = pay(3);
    assert!(before < born && born < after);
    assert_eq!(scan(&young, &light), (1, 2_000));
    assert_eq!(light.fetched(), [after]);
    assert_eq!(scan(&unsure, &light), (2, 4_000));
    assert_eq!(light.fetched(), [before, after]);
    // Where each looked from, kept as its birthday: the one lost, from
    // the day before it was made, block 1 on this chain.
    assert_eq!(young.birthday(), Some(born));
    assert_eq!(unsure.birthday(), Some(1));
    let again = unsure.scan(light.clone()).unwrap();
    assert_eq!((again.from, again.next, again.tweaks), (1, after + 1, true));
    // A scan goes on from where it stood.
    let next = pay(5);
    assert_eq!(scan(&young, &light), (1, 2_000));
    assert_eq!(light.fetched(), [next]);
}

/// Cold storage of a tpub's taproot addresses: what its first address is
/// paid is found from its birthday, the next withdrawal going to another;
/// nothing withdrawn with no notes held.
#[test]
fn a_phone_counts_what_cold_storage_holds_and_withdraws_to_a_new_address() {
    use bitcoin::bip32::{Xpriv, Xpub};
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = net.wallet("alice", net.height());
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let master = Xpriv::new_master(bitcoin::NetworkKind::Test, &[0xc0; 32]).unwrap();
    let tpub = Xpub::from_priv(&secp, &master).to_string();
    assert_eq!(alice.cold().unwrap(), None);
    assert!(
        invalid(alice.set_cold(tpub.clone(), None, 50_000, 0, 1.0, None, false))
            .contains("wpkh or tr")
    );
    let birthday = net.height();
    let cold = alice
        .set_cold(
            tpub,
            Some("tr".into()),
            50_000,
            0,
            1.0,
            Some(birthday),
            false,
        )
        .unwrap();
    assert_eq!((&cold.privacy, &cold.plan), (&None, &None));
    assert!(cold.next.starts_with("bcrt1p"), "{}", cold.next);
    let payment = net.pay_plain(&cold.next, 4_000, 1);
    net.mine(1, vec![payment]);
    let looked = alice.run_cold(light.clone()).unwrap().unwrap();
    assert_eq!(
        (looked.balance, looked.coins, &looked.pending),
        (4_000, 1, &None)
    );
    assert_eq!(looked.scanned, Some(net.height()));
    assert_ne!(looked.next, cold.next);
    assert_eq!(alice.cold().unwrap(), Some(looked.clone()));
    // Said to be blocks on, then behind what was looked in: not looked in
    // until it gets there, never waited on.
    let at = net.height();
    net.mine(5, vec![]);
    *light.heights.lock().unwrap() = vec![at + 5, at - 1];
    let (phone, chain) = (alice.clone(), light.clone());
    let (done, ran) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(phone.run_cold(chain).unwrap().unwrap());
    });
    let behind = ran
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("not looked in without end");
    assert_eq!(behind.scanned, Some(at));
    light.heights.lock().unwrap().clear();
    let caught_up = alice.run_cold(light.clone()).unwrap().unwrap();
    assert_eq!(caught_up.scanned, Some(at + 5));
    alice.clear_cold().unwrap();
    assert_eq!(alice.cold().unwrap(), None);
    assert_eq!(alice.run_cold(light).unwrap(), None);
}

/// Privacy is suggested for the rules when asked, kept when asked again
/// for the same rules (a range the command line set survives an edit in
/// the app), replaced when they change and cleared when not asked.
#[test]
fn cold_storage_privacy_is_suggested_kept_and_cleared() {
    use bitcoin::bip32::{Xpriv, Xpub};
    use licash_wallet::{ColdPrivacy, ColdRules, ColdScript};
    let net = Net::new(true);
    let alice = net.wallet("alice", net.height());
    let master = Xpriv::new_master(bitcoin::NetworkKind::Test, &[0xc0; 32]).unwrap();
    let tpub = Xpub::from_priv(&bitcoin::secp256k1::Secp256k1::new(), &master).to_string();
    let set = |threshold: u64, privacy: bool| {
        alice
            .set_cold(
                tpub.clone(),
                Some("tr".into()),
                threshold,
                10_000,
                2.0,
                Some(1),
                privacy,
            )
            .unwrap()
    };
    let suggested = licash_mobile::cold::ColdPrivacySettings {
        min_delay_secs: Some(3_600),
        max_delay_secs: Some(86_400),
        min_amount: Some(67_500),
        max_amount: Some(87_750),
        ceiling: 200_000,
    };
    assert_eq!(set(100_000, true).privacy, Some(suggested.clone()));
    assert_eq!(
        alice.cold().unwrap().unwrap().privacy,
        Some(suggested.clone())
    );
    assert_eq!(set(100_000, true).plan, None);
    assert_eq!(set(100_000, false).privacy, None);
    assert_eq!(alice.cold().unwrap().unwrap().privacy, None);
    assert_eq!(set(150_000, true).privacy.map(|p| p.ceiling), Some(300_000));

    let dir = tempfile::tempdir().unwrap();
    let core = licash_wallet::Wallet::create(
        &dir.path().join("wallet.sqlite"),
        &[0x51; 32],
        licash::spend::ChainProfile::Core30DefaultRegtest,
        licash_transport::Http::new(None).unwrap(),
    )
    .unwrap();
    let custom = ColdPrivacy {
        delay: Some((7_200, 21_600)),
        amount: None,
        ceiling: 500_000,
    };
    let rules = ColdRules {
        threshold: 100_000,
        keep: 10_000,
        max_fee_percent: 2.0,
        privacy: Some(custom),
    };
    core.set_cold(&tpub, Some(ColdScript::Tr), rules, 1)
        .unwrap();
    let rules_of = |threshold, privacy| {
        licash_mobile::cold::rules_of(&core, threshold, 10_000, 2.0, privacy)
            .unwrap()
            .privacy
    };
    assert_eq!(rules_of(100_000, true), Some(custom));
    assert_eq!(
        rules_of(120_000, true),
        Some(ColdPrivacy::suggested(120_000, 10_000, 2.0))
    );
    assert_eq!(rules_of(100_000, false), None);
}

#[test]
fn a_phone_paid_at_its_fallback_address_finds_it_and_shows_the_next() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    let address = code.address.clone().expect("a fallback address");
    assert!(address.starts_with("bcrt1p"), "{address}");
    let uri = format!("bitcoin:{address}?sp=");
    assert!(code.text.starts_with(&uri), "{}", code.text);
    // The same until paid.
    assert_eq!(alice.bitcoin_code(None).unwrap(), code);
    let payment = net.pay_plain(&address, 3_000, 1);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    assert_eq!(alice.balance().unwrap().onchain, 3_000);
    let next = alice.bitcoin_code(None).unwrap().address.unwrap();
    assert_ne!(next, address);
}

#[test]
fn a_phone_with_no_hub_finds_what_its_fallback_address_was_paid_and_the_silent_payments_once_a_hub_serves_tweaks(
) {
    let net = Net::new(false);
    let light = Light::new(&net);
    let born = net.height();
    let alice = Wallet::create(net.dir("alice"), Network::Regtest, born, None).unwrap();
    assert!(alice.hubs().unwrap().is_empty());
    let code = alice.bitcoin_code(None).unwrap();
    assert_eq!(code.silent, None);
    let address = code.address.expect("a fallback address");
    // The same words with a hub, for the silent payment address it would give.
    let twin = Wallet::from_phrase(
        net.dir("twin"),
        alice.backup_phrase().unwrap(),
        Network::Regtest,
        Some(born),
        None,
    )
    .unwrap();
    twin.add_hub(net.url.clone()).unwrap();
    let silent = twin.bitcoin_code(None).unwrap();
    net.mine(1, vec![net.pay_silent(&silent.text, 2_000, 1)]);
    let silent_block = net.height();
    net.mine(1, vec![net.pay_plain(&address, 3_000, 2)]);
    let plain_block = net.height();

    let first = alice.scan(light.clone()).unwrap();
    assert!(!first.tweaks);
    assert_eq!((first.found, first.found_value), (1, 3_000));
    assert_eq!(light.fetched(), [plain_block]);
    assert_eq!(alice.balance().unwrap().onchain, 3_000);
    assert_ne!(alice.bitcoin_code(None).unwrap().address.unwrap(), address);

    alice.add_hub(net.url.clone()).unwrap();
    assert_eq!(scan(&alice, &light).1, 5_000);
    assert!(light.fetched().contains(&silent_block));
    assert_eq!(alice.balance().unwrap().onchain, 5_000);
    assert!(alice.scan(light.clone()).unwrap().tweaks);
}

#[test]
fn a_phone_restored_from_its_words_finds_what_its_fallback_addresses_were_paid() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let born = net.height();
    let alice = net.wallet("alice", born);
    let first = alice.bitcoin_code(None).unwrap().address.unwrap();
    net.mine(1, vec![net.pay_plain(&first, 3_000, 1)]);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    let second = alice.bitcoin_code(None).unwrap().address.unwrap();
    net.mine(1, vec![net.pay_plain(&second, 4_000, 2)]);
    // Restored from its words alone, no address handed out there yet.
    let restored = Wallet::from_phrase(
        net.dir("restored"),
        alice.backup_phrase().unwrap(),
        Network::Regtest,
        Some(born),
        None,
    )
    .unwrap();
    restored.add_hub(net.url.clone()).unwrap();
    assert_eq!(scan(&restored, &light), (2, 7_000));
    assert_eq!(restored.balance().unwrap().onchain, 7_000);
    // And hands out the next, not one paid.
    let next = restored.bitcoin_code(None).unwrap().address.unwrap();
    assert!(next != first && next != second, "{next}");
}

#[test]
fn a_phone_sees_payments_to_its_fallback_address_on_their_way() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = net.wallet("alice", net.height());
    // No code shown yet: nothing to watch.
    assert_eq!(alice.incoming(light.clone()).unwrap(), []);
    let address = alice.bitcoin_code(None).unwrap().address.unwrap();
    let payment = net.pay_plain(&address, 3_000, 1);
    net.backend.lock().unwrap().mempool.push(payment.clone());
    let incoming = alice.incoming(light.clone()).unwrap();
    assert_eq!(incoming.len(), 1);
    let on_its_way = &incoming[0];
    assert_eq!(
        (on_its_way.kind, on_its_way.state, on_its_way.amount_msat),
        (Kind::Onchain, State::Pending, 3_000_000)
    );
    assert!(on_its_way
        .id
        .starts_with(&payment.compute_txid().to_string()));
    // Not a coin until found in a block.
    assert_eq!(alice.balance().unwrap().onchain, 0);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    assert_eq!(alice.incoming(light.clone()).unwrap(), []);
}

#[test]
fn a_phone_whose_hubs_serve_no_tweaks_finds_its_fallback_payments_from_the_day_before_it_was_made()
{
    let net = Net::with(true, false);
    let light = Light::new(&net);
    let provider = Depositing::holding(&net, 5_000);
    provider.announce(&net);
    // Its birthday unknown.
    let alice = net.wallet("alice", 0);
    let made = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(!alice.hubs().unwrap()[0].silent);
    // No silent payment address, which no hub's tweaks would find paid.
    let code = alice.bitcoin_code(None).unwrap();
    assert!(!code.text.contains("sp="), "{}", code.text);
    assert_eq!(code.silent, None);
    let address = code.address.unwrap();
    let early = net.pay_plain(&address, 1_000, 1);
    net.mine(1, vec![early]);
    let before = net.height();
    let late = net.pay_plain(&address, 4_000, 2);
    net.mine(1, vec![late]);
    // Block `before` claims a time just before the day before the wallet
    // was made, the next just after.
    let claimed = light.time(before).unwrap();
    let skew = made - 86_400 - 300 - claimed;
    light.skew.store(skew, Ordering::SeqCst);
    assert_eq!(scan(&alice, &light), (1, 4_000));
    assert_eq!(light.fetched(), [before + 1]);
    assert_eq!(alice.balance().unwrap().onchain, 4_000);
    // Its first block kept as its birthday; no tweaks to look with.
    assert_eq!(alice.birthday(), Some(before + 1));
    assert!(!alice.scan(light.clone()).unwrap().tweaks);

    // Moved to notes, whole and alone: no change.
    alice.move_to_licash(light.clone()).unwrap();
    let sent = net.sent();
    assert_eq!((sent[0].input.len(), sent[0].output.len()), (1, 1));
    net.confirm_sent();
    assert_eq!(scan(&alice, &light), (0, 0));
    assert_eq!(alice.balance().unwrap().onchain, 0);
}

#[test]
fn a_phone_born_before_its_hubs_tweaks_looks_in_each_block_once() {
    let net = Net::new(false);
    let light = Light::new(&net);
    // Born at block 1, the hub's tweaks from block 3 on: blocks 1 and 2
    // looked in without them.
    let alice = net.wallet("alice", 1);
    let code = alice.bitcoin_code(None).unwrap();
    let silent = net.pay_silent(&code.text, 2_000, 1);
    net.mine(1, vec![silent]);
    let paid = net.height();
    let plain = net.pay_plain(&code.address.unwrap(), 3_000, 2);
    net.mine(1, vec![plain]);
    assert_eq!(scan(&alice, &light), (2, 5_000));
    assert_eq!(light.fetched(), [paid, paid + 1]);
    net.mine(1, Vec::new());
    assert_eq!(scan(&alice, &light), (0, 0));
    assert!(light.fetched().is_empty());
    assert_eq!(alice.balance().unwrap().onchain, 5_000);
}

#[test]
fn a_lightning_address_or_an_lnurl_is_read_as_one_asking_nothing() {
    let net = Net::new(true);
    let alice = net.wallet("alice", net.height());
    let lnurl = |payee: &str| Scanned::Lnurl {
        payee: payee.into(),
    };
    assert_eq!(
        alice.scanned(" Bob@Pay.Example ".into()).unwrap(),
        lnurl("bob@pay.example")
    );
    let hrp = bitcoin::bech32::Hrp::parse("lnurl").unwrap();
    let url = b"https://pay.example/lnurlp/bob";
    let code = bitcoin::bech32::encode_upper::<bitcoin::bech32::Bech32>(hrp, url).unwrap();
    assert_eq!(alice.scanned(code.clone()).unwrap(), lnurl("pay.example"));
    assert_eq!(
        alice.scanned(format!("lightning:{code}")).unwrap(),
        lnurl("pay.example")
    );
    // Neither: said so.
    let why = invalid(alice.scanned("bob@".into()));
    assert!(why.contains("Lightning Address"), "{why}");
}

#[test]
fn a_phone_pays_out_to_bitcoin_addresses_and_codes_of_hubs_it_does_not_trust() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let address = "bcrt1p8sjsah3xnncxd4jar9pc0xn3lhu7tlg2wwk03vxnvn0zhd24j25sl5zmq9";
    let plain = Scanned::Bitcoin {
        address: address.into(),
        amount: None,
    };
    assert_eq!(alice.scanned(format!(" {address} ")).unwrap(), plain);
    let asked = alice.scanned(format!("bitcoin:{address}?amount=0.0001"));
    let asked_for = Scanned::Bitcoin {
        address: address.into(),
        amount: Some(10_000),
    };
    assert_eq!(asked.unwrap(), asked_for);
    // A code of a wallet at a hub she does not trust, saying where to
    // reach it: paid in notes there if a swap brings them. Its code on
    // Bitcoin is paid out to its silent payment address, not the fallback.
    let other = Net::new(true);
    let bob = other.wallet("bob", other.height());
    let code = bob.payment_code(None).unwrap();
    assert_eq!(
        alice.scanned(code.qr.clone()).unwrap(),
        Scanned::Visit {
            amount_msat: None,
            reference: None,
            memo: None,
        }
    );
    let onchain = bob.bitcoin_code(None).unwrap();
    let silent = onchain.silent.clone().unwrap();
    match alice.scanned(onchain.qr).unwrap() {
        Scanned::Bitcoin {
            amount: None,
            address,
        } => assert_eq!(address.to_lowercase(), silent),
        other => panic!("{other:?}"),
    }
    // No provider to swap there with: not in notes, nothing held there.
    assert!(alice.pay_quote(code.qr, Some(1_000)).is_err());
    assert!(alice.visited().unwrap().is_empty());

    // No provider announced on her hub's relays: nothing quoted, nothing
    // paid out.
    let quote = alice.payout_quote(address.into(), Some(1_000), None);
    assert!(invalid(quote).contains("no swap provider"));
    let all = alice.payout_quote(address.into(), None, None);
    assert!(invalid(all).contains("no swap provider"));
    // Nor any range to say instead.
    assert_eq!(alice.payout_range(address.into(), None).unwrap(), None);
    assert!(!alice.follow_payouts(light.clone()).unwrap());
    let history = alice.history().unwrap();
    assert!(
        history.iter().all(|a| a.kind != Kind::Payout),
        "{history:?}"
    );
}

#[test]
fn a_phone_finds_the_hubs_announced_on_its_hubs_relays_but_those_it_uses() {
    let net = Net::new(true);
    let alice = net.wallet("alice", net.height());
    let relay = net.relay.as_ref().unwrap();
    let relays = vec![net.runtime.block_on(relay.url()).to_string()];
    let other = Net::new(false);
    let announce = |secret: [u8; 32], url: &str, name: &str| {
        let announcement = Announcement {
            urls: vec![url.into()],
            network: "regtest".into(),
            name: Some(name.into()),
        };
        net.runtime.block_on(async {
            let announcer = Announcer::new(&secret, Role::Hub, &relays, &Route::Direct);
            let sent = announcer.await.unwrap().announce(&announcement).await;
            assert_eq!(sent.unwrap(), 1);
        })
    };
    // Nothing announced: nothing found.
    assert_eq!(alice.discover_hubs().unwrap(), []);

    // Her own hub, another, and the other's URL announced by another key:
    // only the other found, at the URL that answered as its key.
    announce(net.hub.nostr_secret().unwrap(), &net.url, "hers");
    announce(other.hub.nostr_secret().unwrap(), &other.url, "another");
    announce([5; 32], &other.url, "not it");
    let found = alice.discover_hubs().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name.as_deref(), Some("another"));
    assert_eq!(found[0].hub.url, other.url);
    assert_eq!(found[0].hub.fee_base_msat, 1_000);
    // Not added by finding it.
    assert_eq!(alice.hubs().unwrap().len(), 1);

    // Added: found no more.
    alice.add_hub(found[0].hub.url.clone()).unwrap();
    assert_eq!(alice.discover_hubs().unwrap(), []);

    // A hub naming no relays: nowhere to look.
    let bob = other.wallet("bob", other.height());
    assert!(invalid(bob.discover_hubs()).contains("no hub you use names relays"));
}

#[test]
fn a_phone_finds_hubs_on_relays_it_is_given_and_is_told_of_those_not_answering() {
    let net = Net::new(true);
    let relay = net.relay.as_ref().unwrap();
    let relays = vec![net.runtime.block_on(relay.url()).to_string()];
    let other = Net::new(false);
    let announce = |secret: [u8; 32], url: String, name: &str| {
        let announcement = Announcement {
            urls: vec![url],
            network: "regtest".into(),
            name: Some(name.into()),
        };
        net.runtime.block_on(async {
            let announcer = Announcer::new(&secret, Role::Hub, &relays, &Route::Direct);
            let sent = announcer.await.unwrap().announce(&announcement).await;
            assert_eq!(sent.unwrap(), 1);
        })
    };
    announce(net.hub.nostr_secret().unwrap(), net.url.clone(), "a hub");
    // One down, and one an onion service only, out of reach without Tor.
    announce([6; 32], "http://127.0.0.1:9".into(), "down");
    let onion = format!("http://{}.onion", "a".repeat(56));
    announce([7; 32], onion, "onion");

    // Bob's hub names no relays: only those given to look on.
    let bob = other.wallet("bob", other.height());
    assert!(invalid(bob.find_hubs(vec![])).contains("no relays"));
    let found = bob.find_hubs(relays.clone()).unwrap();
    assert_eq!(found.hubs.len(), 1, "{found:?}");
    assert_eq!(found.hubs[0].name.as_deref(), Some("a hub"));
    assert_eq!(found.hubs[0].hub.url, net.url);
    assert_eq!((found.silent, found.silent_onion), (2, 1));
    // Not added by finding it.
    assert_eq!(bob.hubs().unwrap().len(), 1);

    // His own hub announced: neither found nor told of.
    announce(other.hub.nostr_secret().unwrap(), other.url.clone(), "his");
    let found = bob.find_hubs(relays.clone()).unwrap();
    assert_eq!(found.hubs.len(), 1, "{found:?}");
    assert_eq!((found.silent, found.silent_onion), (2, 1));

    // Added: found no more, nor told of.
    bob.add_hub(net.url.clone()).unwrap();
    let found = bob.find_hubs(relays).unwrap();
    assert!(found.hubs.is_empty(), "{found:?}");
    assert_eq!((found.silent, found.silent_onion), (2, 1));
}

#[test]
fn default_relays_are_none_on_regtest_and_onion_services_only_over_tor() {
    assert!(default_relays(Network::Regtest, true).is_empty());
    let clear = default_relays(Network::Signet, false);
    let all = default_relays(Network::Signet, true);
    assert!(!clear.is_empty() && clear.len() < all.len());
    assert!(clear.iter().all(|r| !r.contains(".onion")));
    assert!(all.iter().any(|r| r.contains(".onion")));
    assert_eq!(default_relays(Network::Bitcoin, true), all);
}

fn funded(net: &Net, _light: &Arc<Light>, name: &str) -> Arc<Wallet> {
    let wallet = net.wallet(name, net.height());
    let code: licash_wallet::PaymentCode = wallet.payment_code(None).unwrap().qr.parse().unwrap();
    let seed = net.dir.path().join("seed");
    let payment = mint::paid(
        (&net.hub, &seed, &net.url),
        &code.licash.unwrap().address,
        Msat::sats(2_800),
    );
    wallet
        .receive(serde_json::to_string(&payment).unwrap(), false)
        .unwrap();
    assert!(notes(&wallet) > 0);
    wallet
}

#[test]
fn a_phone_exports_its_notes_at_a_hub_to_a_laptop_and_spends_none_there_until_unfrozen() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let phone = funded(&net, &light, "phone");
    let held = notes(&phone);
    let laptop = net.wallet("laptop", net.height());
    let hub = phone.hubs().unwrap()[0].url.clone();
    let code = laptop.pairing_code().unwrap();
    assert!(phone.exported_hubs().unwrap().is_empty());
    assert!(phone.export_hub(hub.clone(), "nonsense".into()).is_err());

    let exported = phone.export_hub(hub.clone(), code.clone()).unwrap();
    assert_eq!((exported.amount_msat, exported.locks), (held, 0));
    let imported = laptop.import_notes(exported.export.clone()).unwrap();
    assert_eq!((imported.amount_msat, imported.unknown), (held, 0));
    let frozen = phone.exported_hubs().unwrap();
    assert_eq!(frozen.len(), 1);
    assert_eq!((&frozen[0].hub, &frozen[0].pairing), (&hub, &code));
    // Frozen: nothing paid there.
    let asked = laptop.payment_code(Some(500)).unwrap();
    assert!(phone.pay(asked.qr.clone(), None, None, None).is_err());
    assert_eq!(notes(&phone), held);

    // Undone: discarded on the laptop, then unfrozen on the phone.
    laptop.discard_imported(imported.source).unwrap();
    assert!(phone.unfreeze_hub(hub).unwrap());
    assert!(phone.exported_hubs().unwrap().is_empty());
    phone.pay(asked.qr, None, None, None).unwrap();
    assert!(notes(&phone) < held);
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

#[test]
fn a_phone_writes_its_backup_to_a_hub_keeping_them_reads_it_back_and_stops_when_told() {
    let net = Net::backing();
    let light = Light::new(&net);
    let phone = funded(&net, &light, "phone");
    assert!(phone.hub_backups().unwrap());
    let status = phone.hub_backup_status().unwrap();
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].hub, net.url);
    assert_eq!((status[0].price_sat, status[0].kept_for_days), (2, 90));
    assert_eq!((status[0].last_written_at, status[0].parts), (None, 0));

    let before = notes(&phone);
    let round = phone.hub_backup_round_at(late(0)).unwrap();
    assert_eq!((round.written, round.failed), (1, 0), "{round:?}");
    assert!(notes(&phone) < before, "the write was paid for");
    let status = phone.hub_backup_status().unwrap();
    assert_eq!(status[0].parts, 1);
    assert!(status[0].last_written_at.is_some() && status[0].kept_until.is_some());
    assert_eq!(status[0].last_reason, None);
    let again = phone.hub_backup_round_at(late(0)).unwrap();
    assert_eq!(
        (again.written, again.failed),
        (0, 0),
        "nothing is due twice"
    );

    let next = phone.hub_backup_round_at(late(1)).unwrap();
    assert_eq!((next.audited, next.audit_failed), (1, 0), "{next:?}");
    let status = phone.hub_backup_status().unwrap();
    assert_eq!(status[0].audit_ok, Some(true));
    assert!(status[0].last_audit_at.is_some());

    phone.set_hub_backups(false).unwrap();
    assert!(!phone.hub_backups().unwrap());
    let held = notes(&phone);
    let off = phone.hub_backup_round_at(late(2)).unwrap();
    assert_eq!(off, Default::default());
    assert_eq!(notes(&phone), held, "nothing paid while off");
    phone.set_hub_backups(true).unwrap();
    assert!(phone.hub_backups().unwrap());
    assert!(
        !holds_contracts(std::path::Path::new(&net.dir("phone"))),
        "a round made no contracts store"
    );
}

/// A contract not funded in its snapshot is no record: the round writes as
/// it does without one, and tells no failure.
#[test]
fn a_contract_with_no_record_to_back_up_does_not_stop_a_round() {
    let net = Net::backing();
    let light = Light::new(&net);
    let phone = funded(&net, &light, "phone");
    contract_under(&net.dir("phone"), "http://hub.example", "{}");
    let round = phone.hub_backup_round_at(late(0)).unwrap();
    assert_eq!((round.written, round.failed), (1, 0), "{round:?}");
}

#[test]
fn a_phone_made_of_the_words_alone_takes_its_notes_back_from_the_hub_that_kept_its_backup() {
    let net = Net::backing();
    let light = Light::new(&net);
    let old = funded(&net, &light, "old");
    let round = old.hub_backup_round_at(late(0)).unwrap();
    assert_eq!(round.written, 1, "{round:?}");
    let held = notes(&old);
    assert!(held > 0);

    let new = Wallet::from_phrase(
        net.dir("new"),
        old.backup_phrase().unwrap(),
        Network::Regtest,
        Some(net.height()),
        None,
    )
    .unwrap();
    assert!(new.hubs().unwrap().is_empty());
    assert_eq!(notes(&new), 0);
    let none = new.restore_from_hubs(vec![]).unwrap();
    assert_eq!((none.made_at, none.notes), (None, 0));

    let restored = new.restore_from_hubs(vec![net.url.clone()]).unwrap();
    assert!(restored.made_at.is_some(), "{restored:?}");
    assert_eq!(restored.from.as_deref(), Some(net.url.as_str()));
    assert_eq!(
        (restored.hubs, restored.notes > 0),
        (1, true),
        "{restored:?}"
    );
    assert_eq!(restored.balance_msat, held);
    assert!(restored.unreachable.is_empty() && restored.problems.is_empty());
    assert_eq!(
        (
            restored.contracts,
            restored.recoveries,
            restored.contract_problems.is_empty()
        ),
        (0, 0, true),
        "{restored:?}"
    );
    assert!(
        !holds_contracts(std::path::Path::new(&net.dir("new"))),
        "no contract found, no contracts store made"
    );
    assert_eq!(notes(&new), held);
    assert_eq!(new.hubs().unwrap().len(), 1);

    let again = new.restore_from_hubs(vec![net.url.clone()]).unwrap();
    assert_eq!((again.notes, again.balance_msat), (0, held), "{again:?}");
    assert_eq!(notes(&new), held);

    let other = Wallet::from_phrase(
        net.dir("other"),
        net.wallet("stranger", net.height())
            .backup_phrase()
            .unwrap(),
        Network::Regtest,
        Some(net.height()),
        None,
    )
    .unwrap();
    let nothing = other.restore_from_hubs(vec![net.url.clone()]).unwrap();
    assert_eq!(
        (nothing.made_at, nothing.notes, nothing.balance_msat),
        (None, 0, 0)
    );
}

/// A funded contract of the wallet in `dir`, opened under its own seed with
/// the mock authority, its signed graph and the hub's signatures kept: its
/// id, hex.
fn funded_contract_under(dir: &str, hub: &str) -> String {
    let wallet = std::path::Path::new(dir).join("wallet.sqlite");
    hex::encode(licash_contracts::holder::seed_funded_contract(&wallet, hub).unwrap())
}

#[test]
fn a_phone_made_of_the_words_alone_takes_its_funded_contract_back_held_from_the_hub_that_kept_its_record(
) {
    let net = Net::backing();
    let light = Light::new(&net);
    let old = funded(&net, &light, "old");
    let id = funded_contract_under(&net.dir("old"), &net.url);
    let before = notes(&old);
    let round = old.hub_backup_round_at(late(0)).unwrap();
    assert_eq!((round.written, round.failed), (1, 0), "{round:?}");
    let status = old.hub_backup_status().unwrap();
    assert_eq!(status[0].last_reason, None);
    let paid = before - notes(&old);
    assert!(
        paid > 4_000,
        "the checkpoint alone costs 3000 msat, with a fee: the record's body's objects were paid too ({paid})"
    );

    let new = Wallet::from_phrase(
        net.dir("new"),
        old.backup_phrase().unwrap(),
        Network::Regtest,
        Some(net.height()),
        None,
    )
    .unwrap();
    assert!(!holds_contracts(std::path::Path::new(&net.dir("new"))));
    let restored = new.restore_from_hubs(vec![net.url.clone()]).unwrap();
    assert_eq!(
        (
            restored.contracts,
            restored.recoveries,
            &restored.contract_problems
        ),
        (1, 0, &Vec::new()),
        "{restored:?}"
    );
    assert!(holds_contracts(std::path::Path::new(&net.dir("new"))));
    let held = new
        .close_contract(light.clone(), id.clone(), false, None)
        .unwrap_err()
        .to_string();
    assert!(held.contains("Restored backup"), "{held}");

    let again = new.restore_from_hubs(vec![net.url.clone()]).unwrap();
    assert_eq!(
        (again.contracts, again.recoveries, again.contract_problems),
        (0, 0, Vec::new())
    );
}

#[test]
fn a_phone_at_a_hub_keeping_no_backups_has_none_to_show_or_write() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let phone = funded(&net, &light, "phone");
    assert!(phone.hub_backups().unwrap());
    assert!(phone.hub_backup_status().unwrap().is_empty());
    assert_eq!(
        phone.hub_backup_round_at(late(0)).unwrap(),
        Default::default()
    );
}

#[test]
fn a_phone_pays_a_code_as_quoted() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let hub = bob.hubs().unwrap()[0].url.clone();
    let asked = bob.payment_code(Some(500_000)).unwrap();

    // At the hub she trusts, holding enough there: no swap.
    let quote = alice.pay_quote(asked.qr.clone(), None).unwrap();
    let wanted = PayQuote {
        hub: hub.clone(),
        amount_msat: 500_000,
        fee_msat: 1_000,
        swap_from: None,
        swapped_msat: 0,
        swap_fee_msat: 0,
        trusted: true,
        reference: None,
        memo: None,
    };
    assert_eq!(quote, wanted);
    let paid = alice.pay(asked.qr.clone(), None, None, None).unwrap();
    assert_eq!((paid.amount_msat, &paid.hub), (500_000, &hub));
    assert_eq!(notes(&alice), held - 501_000);

    // Quoted for another amount than paid: paid as without a quote. Of a
    // fraction of a sat too.
    let open = bob.payment_code(None).unwrap();
    alice.pay_quote(open.qr.clone(), Some(100_000)).unwrap();
    let paid = alice.pay(open.qr, Some(200_500), None, None).unwrap();
    assert_eq!(paid.amount_msat, 200_500);
    assert_eq!(notes(&alice), held - 501_000 - 201_500);
}

#[test]
fn a_phone_pays_all_its_notes_at_a_hub_to_a_code_leaving_under_a_sat() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let hub = bob.hubs().unwrap()[0].url.clone();
    let open = bob.payment_code(None).unwrap();

    let quote = alice.pay_all_quote(open.qr.clone()).unwrap();
    assert_eq!((&quote.hub, quote.trusted), (&hub, true));
    assert_eq!(quote.swap_from, None);
    // Whole sat, and the fee is what paying that amount costs.
    assert_eq!(quote.amount_msat % 1_000, 0);
    let fee = alice
        .pay_fee(open.qr.clone(), Some(quote.amount_msat))
        .unwrap();
    assert_eq!(fee, Some(quote.fee_msat));
    let left = held - quote.amount_msat - quote.fee_msat;
    assert!(left < 1_000, "{left} msat left of {held} before paying");

    let paid = alice
        .pay(open.qr.clone(), Some(quote.amount_msat), None, None)
        .unwrap();
    assert_eq!((paid.amount_msat, &paid.hub), (quote.amount_msat, &hub));
    assert_eq!(notes(&alice), left);
    // Nothing is left to pay.
    assert!(alice.pay_all_quote(open.qr.clone()).is_err());

    // A code that asks for an amount has nothing to choose.
    let asked = bob.payment_code(Some(500_000)).unwrap();
    assert!(alice.pay_all_quote(asked.qr).is_err());
    assert!(alice.pay_all_quote("garbage".into()).is_err());
}

#[test]
fn a_phone_donates_what_is_too_little_to_send_to_its_hub_with_no_fee() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let hub = bob.hubs().unwrap()[0].url.clone();
    let open = bob.payment_code(None).unwrap();
    assert_eq!(alice.dust().unwrap(), []);

    // Paid down to 500 msat, under what any payment costs: sending all has
    // nothing to send.
    let held = notes(&alice);
    alice
        .pay(open.qr.clone(), Some(held - 1_500), None, None)
        .unwrap();
    assert!(alice.pay_all_quote(open.qr).is_err());
    let left = notes(&alice);
    assert_eq!(left, 500);
    let offered = alice.dust().unwrap();
    assert_eq!(
        offered,
        [Dust {
            place: DustPlace::Hub,
            url: hub.clone(),
            name: hub.clone(),
            amount_msat: left
        }]
    );

    let stale = alice.donate_dust(DustPlace::Hub, hub.clone(), left + 1);
    assert!(invalid(stale).contains("not the dust"));
    assert_eq!(notes(&alice), left);
    assert!(!alice
        .history()
        .unwrap()
        .iter()
        .any(|a| a.kind == Kind::DustDonation));

    alice
        .donate_dust(DustPlace::Hub, hub.clone(), left)
        .unwrap();
    assert_eq!(notes(&alice), 0);
    assert_eq!(alice.dust().unwrap(), []);
    let history = alice.history().unwrap();
    let donations: Vec<&Activity> = (history.iter())
        .filter(|a| a.kind == Kind::DustDonation)
        .collect();
    assert_eq!(donations.len(), 1, "{history:?}");
    let line = donations[0];
    assert_eq!(
        (line.amount_msat, line.fee_msat, line.state, &line.detail),
        (left, 0, State::Done, &hub)
    );
    assert!(matches!(
        alice.details(Kind::DustDonation, line.id.clone()).unwrap(),
        Details::Notes { hub: h } if h == hub
    ));
    let notes_of = alice.notes_of(Kind::DustDonation, line.id.clone()).unwrap();
    assert!(!notes_of.spent.is_empty());
    assert!(alice.donate_dust(DustPlace::Hub, hub, left).is_err());
}

#[test]
fn a_phone_sweeps_fractional_notes_without_rounding_or_inventing_a_shortfall() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let code = bob.payment_code(None).unwrap().qr;
    alice.pay(code.clone(), Some(500_100), None, None).unwrap();
    let held = notes(&alice);
    assert_ne!(held % 1_000, 0);
    let quote = alice.pay_all_quote(code.clone()).unwrap();
    assert_eq!(quote.amount_msat + quote.fee_msat, held);
    alice
        .pay(code.clone(), Some(quote.amount_msat), None, None)
        .unwrap();
    assert_eq!(notes(&alice), 0);
    assert!(invalid(alice.pay_all_quote(code)).contains("after fees"));
}

#[test]
fn paying_all_as_quoted_is_refused_with_nothing_paid_if_the_notes_changed() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let open = bob.payment_code(None).unwrap();
    let quote = alice.pay_all_quote(open.qr.clone()).unwrap();

    // Spent elsewhere meanwhile: the quoted amount no longer fits.
    alice
        .pay(open.qr.clone(), Some(500_000), None, None)
        .unwrap();
    let before = notes(&alice);
    assert!(alice
        .pay(open.qr, Some(quote.amount_msat), None, None)
        .is_err());
    assert_eq!(notes(&alice), before);
}

#[test]
fn a_phone_knows_what_paying_a_code_costs_without_the_network_and_pays_no_more() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let open = bob.payment_code(None).unwrap();
    for amount in [500_000, 1_234_567, held / 3] {
        let fee = alice
            .pay_fee(open.qr.clone(), Some(amount))
            .unwrap()
            .unwrap();
        let quote = alice.pay_quote(open.qr.clone(), Some(amount)).unwrap();
        let local = alice
            .direct_quote(open.qr.clone(), Some(amount))
            .unwrap()
            .unwrap();
        assert_eq!(local.hub, quote.hub);
        assert_eq!(local.fee_msat, fee);
        assert!(local.trusted && local.swap_from.is_none());
        assert_eq!(quote.fee_msat, fee, "paying {amount}");
        let before = notes(&alice);
        alice
            .pay(open.qr.clone(), Some(amount), None, None)
            .unwrap();
        assert_eq!(notes(&alice), before - amount - fee, "paying {amount}");
    }
    // More than held there: told over the network, by a quote.
    assert_eq!(alice.pay_fee(open.qr.clone(), Some(held)).unwrap(), None);
    assert!(alice
        .direct_quote(open.qr.clone(), Some(held))
        .unwrap()
        .is_none());
    assert!(alice.pay_fee("garbage".into(), Some(10_000)).is_err());
}

#[test]
fn a_phone_paying_now_answers_once_paid_and_mails_it_after() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let hub = bob.hubs().unwrap()[0].url.clone();
    let asked = bob.payment_code(Some(500_000)).unwrap();

    // Answered once paid: neither delivered yet nor to hand over.
    let paid = alice
        .clone()
        .pay_now(asked.qr, None, None, None, 1_000)
        .unwrap();
    assert_eq!((paid.amount_msat, &paid.hub), (500_000, &hub));
    assert!(!paid.delivered, "{paid:?}");
    assert_eq!((&paid.handover, &paid.undelivered), (&None, &None));
    assert_eq!(notes(&alice), held - 501_000);

    // In Bob's mailbox right after.
    let waited = std::time::Instant::now();
    let got = loop {
        let got = bob.collect().unwrap();
        if !got.is_empty() || waited.elapsed().as_secs() > 30 {
            break got;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].kind, got[0].amount_msat), (Kind::Received, 500_000));
    assert_eq!(notes(&bob), 500_000);
    // Mailed once: not mailed again.
    alice.resume().unwrap();
    assert_eq!(alice.on_their_way().unwrap(), 0);
    assert!(bob.collect().unwrap().is_empty());
    let history = alice.history().unwrap();
    assert_eq!(
        (history[0].kind, history[0].state),
        (Kind::Sent, State::Done)
    );
}

#[test]
fn a_phone_paying_now_pays_within_the_fee_its_review_showed_and_no_more() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let before = alice.history().unwrap().len();
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let rose = |refused: LicashError, agreed: u64| match refused {
        LicashError::FeeRose {
            agreed_msat,
            asked_msat,
            ..
        } => assert_eq!((agreed_msat, asked_msat), (agreed, 1_000)),
        other => panic!("not a fee that rose: {other:?}"),
    };
    let quote = alice.pay_quote(asked.qr.clone(), None).unwrap();
    assert_eq!(quote.fee_msat, 1_000);

    // The plan quoted costs more than the review showed: nothing paid.
    let refused = alice
        .clone()
        .pay_now(asked.qr.clone(), None, None, None, 999)
        .unwrap_err();
    rose(refused, 999);
    assert_eq!(notes(&alice), held);

    // The plan is gone: no tap after it pays any dearer, a free review included.
    let refused = alice
        .clone()
        .pay_now(asked.qr.clone(), None, None, None, 999)
        .unwrap_err();
    rose(refused, 999);
    let refused = alice
        .clone()
        .pay_now(asked.qr.clone(), None, None, None, 0)
        .unwrap_err();
    rose(refused, 0);
    assert_eq!(alice.history().unwrap().len(), before);

    // The fee shown, with the plan or without it: paid.
    alice.pay_quote(asked.qr.clone(), None).unwrap();
    let paid = alice
        .clone()
        .pay_now(asked.qr.clone(), None, None, None, 1_000)
        .unwrap();
    assert_eq!(paid.amount_msat, 500_000);
    assert_eq!(notes(&alice), held - 501_000);
    let again = bob.payment_code(Some(100_000)).unwrap();
    alice
        .clone()
        .pay_now(again.qr, None, None, None, 2_000)
        .unwrap();
    assert_eq!(notes(&alice), held - 501_000 - 101_000);
}

#[test]
fn a_phone_collecting_now_answers_once_taken_and_refreshes_after() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    assert!(paid.delivered, "{paid:?}");

    let got = bob.clone().collect_now().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].kind, got[0].amount_msat), (Kind::Received, 500_000));
    assert_eq!(notes(&bob), 500_000);
    // Each payment is taken once.
    assert!(bob.clone().collect_now().unwrap().is_empty());
    assert_eq!(notes(&bob), 500_000);
}

#[test]
fn a_phone_waiting_for_mail_wakes_as_its_relays_push_a_payment() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    // Not looked in yet: nothing pushes.
    assert!(!bob.wait_for_mail(0));
    assert!(bob.clone().collect_now().unwrap().is_empty());
    // Looked in, and nothing came.
    assert!(!bob.wait_for_mail(1));

    let waiting = {
        let bob = bob.clone();
        std::thread::spawn(move || bob.wait_for_mail(30))
    };
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    assert!(paid.delivered, "{paid:?}");
    assert!(waiting.join().unwrap());
    let got = bob.clone().collect_now().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].kind, got[0].amount_msat), (Kind::Received, 500_000));
}

#[test]
fn a_phone_keeps_contacts_by_name_one_to_each_wallet() {
    let net = Net::new(true);
    let alice = net.wallet("alice", net.height());
    let bob = net.wallet("bob", net.height());
    let carol = net.wallet("carol", net.height());
    assert!(alice.contacts().unwrap().is_empty());

    // Bob's code asking 500: kept asking nothing, paid in notes.
    let asking = bob.payment_code(Some(500_000)).unwrap();
    let kept = alice.save_contact(" Bob ".into(), asking.text).unwrap();
    assert_eq!(kept.name, "Bob");
    let code: PaymentCode = kept.code.parse().unwrap();
    assert_eq!((code.amount, &code.address), (None, &None));
    assert!(code.silent.is_none() && code.licash.is_some(), "{code:?}");
    assert!(matches!(
        alice.scanned(kept.code.clone()).unwrap(),
        Scanned::Code {
            amount_msat: None,
            notes: true,
            ..
        }
    ));
    // Whom another of his codes pays: Bob.
    let open = bob.payment_code(None).unwrap();
    assert_eq!(
        alice.contact_of(open.text.clone()).unwrap(),
        Some(kept.clone())
    );
    let carols = carol.payment_code(None).unwrap();
    assert_eq!(alice.contact_of(carols.text.clone()).unwrap(), None);
    assert_eq!(alice.contact_of("garbage".into()).unwrap(), None);

    // Another wallet under his name: refused. His again: renamed.
    let taken = invalid(alice.save_contact("bob".into(), carols.text.clone()));
    assert!(taken.contains("another contact's name"), "{taken}");
    alice.save_contact("Carol".into(), carols.text).unwrap();
    alice.save_contact("Bobby".into(), open.text).unwrap();
    let names: Vec<String> = alice
        .contacts()
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["Bobby", "Carol"]);

    // Codes paying on Bitcoin only, or on another chain: no contacts.
    let address = bob.bitcoin_address().unwrap();
    assert!(invalid(alice.save_contact("Dan".into(), address)).contains("paid in notes"));
    assert!(invalid(alice.save_contact("Eve".into(), mainnet_code())).contains("not on"));
    assert!(
        invalid(alice.save_contact(" ".into(), carol.payment_code(None).unwrap().text))
            .contains("a name")
    );

    // Forgotten, and kept so: opened again, the same.
    alice.remove_contact("Carol".into()).unwrap();
    alice.remove_contact("nobody".into()).unwrap();
    let left = alice.contacts().unwrap();
    assert_eq!(left.len(), 1);
    drop(alice);
    let alice = Wallet::open(net.dir("alice"), None).unwrap();
    assert_eq!(alice.contacts().unwrap(), left);
}

#[test]
fn a_phone_shows_whom_the_notes_a_payment_spent_paid_and_what_it_kept() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    let sent = alice.notes_of(Kind::Sent, paid.id.clone()).unwrap();
    let spent: u64 = sent.spent.iter().map(|n| n.amount_msat).sum();
    let parts: Vec<_> = sent.paid.iter().map(|p| (p.to, p.amount_msat)).collect();
    assert_eq!(
        parts,
        [
            (PaidTo::Payee, 500_000),
            (PaidTo::Hub, 1_000),
            (PaidTo::Kept, spent - 501_000)
        ],
        "{sent:?}"
    );
    assert!(sent.paid.iter().all(|p| p.hub == paid.hub));
    // All of it, as JSON to share for debugging: the line, its details and
    // its notes, each note by its id.
    let line = (alice.history().unwrap().into_iter())
        .find(|a| a.kind == Kind::Sent && a.id == paid.id)
        .unwrap();
    let details = alice.details(Kind::Sent, paid.id.clone()).unwrap();
    let json = activity_json(line, Some(details), Some(sent.clone()));
    let read: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(read["activity"]["id"], paid.id.as_str(), "{json}");
    assert_eq!(read["activity"]["kind"], "sent", "{json}");
    assert_eq!(read["activity"]["amount_msat"], 500_000, "{json}");
    assert_eq!(read["details"]["type"], "notes", "{json}");
    assert_eq!(read["details"]["hub"], paid.hub.as_str(), "{json}");
    assert_eq!(read["notes"]["paid"][0]["to"], "payee", "{json}");
    let ids: Vec<&str> = (read["notes"]["spent"].as_array().unwrap().iter())
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    let spent: Vec<&str> = sent.spent.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, spent);
    // What is not known is said so.
    let alone = alice.history().unwrap().remove(0);
    let read: serde_json::Value = serde_json::from_str(&activity_json(alone, None, None)).unwrap();
    assert!(
        read["details"].is_null() && read["notes"].is_null(),
        "{read}"
    );
}

#[test]
fn a_phone_offers_the_ways_it_could_pay_to_choose_from() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let hub = bob.hubs().unwrap()[0].url.clone();
    let asked = bob.payment_code(Some(500_000)).unwrap();

    // Holding enough at the payee's hub: one way, through no provider,
    // the one quoted.
    let offers = alice.pay_offers(asked.qr.clone(), None).unwrap();
    let quote = PayQuote {
        hub: hub.clone(),
        amount_msat: 500_000,
        fee_msat: 1_000,
        swap_from: None,
        swapped_msat: 0,
        swap_fee_msat: 0,
        trusted: true,
        reference: None,
        memo: None,
    };
    let direct = PayOffer {
        provider: None,
        provider_name: None,
        quote: quote.clone(),
    };
    assert_eq!(offers, [direct]);
    assert_eq!(alice.pay_quote(asked.qr.clone(), None).unwrap(), quote);
    // No provider to choose: refused, nothing paid.
    let chosen = alice.choose_pay_offer(asked.qr.clone(), None, "http://swaps.example".into());
    assert!(invalid(chosen).contains("offers no swap"));
    assert_eq!(notes(&alice), held);

    // No provider announced on her hub's relays: no payout offered.
    let address = "bcrt1p8sjsah3xnncxd4jar9pc0xn3lhu7tlg2wwk03vxnvn0zhd24j25sl5zmq9";
    let offers = alice.payout_offers(address.into(), Some(1_000), None);
    assert!(invalid(offers).contains("no swap provider"));
    assert_eq!(notes(&alice), held);
}

#[test]
fn a_phone_paying_while_its_hub_is_down_sends_the_payment_to_the_mailbox_once_made() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();

    // Its hub down: under way, and still so when resumed.
    net.down.store(true, Ordering::SeqCst);
    let paid = alice.pay(asked.qr.clone(), None, None, None);
    assert!(matches!(paid, Err(LicashError::Pending { .. })), "{paid:?}");
    alice.resume().unwrap();
    assert!(notes(&alice) < held);

    // Back up: made when resumed, and sent to Bob's mailbox, once.
    net.down.store(false, Ordering::SeqCst);
    alice.resume().unwrap();
    assert_eq!(notes(&alice), held - 501_000);
    let got = bob.collect().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].kind, got[0].amount_msat), (Kind::Received, 500_000));
    alice.resume().unwrap();
    assert!(bob.collect().unwrap().is_empty());
    assert_eq!(notes(&bob), 500_000);
    assert_eq!(alice.on_their_way().unwrap(), 0);

    // Paid with its hub up: sent at once, nothing kept to send later.
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    assert!(paid.delivered, "{paid:?}");
    alice.resume().unwrap();
    assert_eq!(bob.collect().unwrap().len(), 1);
    assert_eq!(notes(&bob), 1_000_000);
}

#[test]
fn a_phone_paying_a_code_at_a_hub_keeping_it_is_done_once_released_and_collected_there() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let hub = bob.hubs().unwrap()[0].url.clone();
    let asked = bob.payment_code(Some(500_000)).unwrap();

    // Kept at the hub for Bob: nothing mailed, nothing to hand over.
    let paid = alice.pay(asked.qr.clone(), None, None, None).unwrap();
    assert_eq!((paid.amount_msat, &paid.hub), (500_000, &hub));
    assert!(paid.kept && !paid.delivered, "{paid:?}");
    assert_eq!((&paid.handover, &paid.undelivered), (&None, &None));
    assert_eq!(notes(&alice), held - 501_000);
    assert_eq!(alice.on_their_way().unwrap(), 1);

    // Bob collects it there, once, and tells Alice so through the hub.
    let got = bob.collect().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].kind, got[0].amount_msat), (Kind::Received, 500_000));
    assert!(bob.collect().unwrap().is_empty());
    assert_eq!(notes(&bob), 500_000);
    alice.resume().unwrap();
    assert_eq!(alice.on_their_way().unwrap(), 0);

    // Paying now: answered once released, collected as soon.
    let paid = alice
        .clone()
        .pay_now(asked.qr, None, None, None, 1_000)
        .unwrap();
    assert!(paid.kept && paid.handover.is_none(), "{paid:?}");
    let got = bob.clone().collect_now().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(notes(&bob), 1_000_000);
}

#[test]
fn a_phone_tells_whom_it_pays_a_note_and_learns_who_paid_it() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();

    let note = Some("  for the  pizza ".into());
    let paid = alice.pay(asked.qr.clone(), None, note, Some(0)).unwrap();
    assert!(paid.kept, "{paid:?}");
    let sent = alice.history().unwrap();
    let sent = sent.iter().find(|a| a.id == paid.id).unwrap();
    assert_eq!(
        (sent.memo.as_deref(), &sent.from),
        (Some("for the pizza"), &None)
    );

    // Bob reads the note, and who paid: Alice, proved to him alone, whom
    // he may keep as a contact, and finds as one once kept.
    let got = bob.collect().unwrap();
    assert_eq!(got[0].memo.as_deref(), Some("for the pizza"));
    let from = got[0].from.clone().expect("who paid");
    let alices = alice.payment_code(None).unwrap();
    assert_eq!(from, alices.text);
    assert_eq!(bob.contact_of(from.clone()).unwrap(), None);
    let kept = bob.save_contact("Alice".into(), from.clone()).unwrap();
    assert_eq!(bob.contact_of(from).unwrap(), Some(kept));
    let history = bob.history().unwrap();
    let line = history.iter().find(|a| a.id == paid.id).unwrap();
    assert_eq!(line, &got[0]);

    // A note alone, no code shared: no one named.
    let paid = alice
        .pay(asked.qr, None, Some("rent".into()), None)
        .unwrap();
    let got = bob.collect().unwrap();
    assert_eq!(
        (got[0].memo.as_deref(), &got[0].from),
        (Some("rent"), &None)
    );
    assert_eq!(got[0].id, paid.id);
}

#[test]
fn a_phone_names_the_contacts_its_payments_went_to_and_came_from() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let paid = alice.pay(asked.qr.clone(), None, None, Some(0)).unwrap();
    let got = bob.collect().unwrap();
    let sent = alice.history().unwrap();
    let sent: Vec<Activity> = sent.into_iter().filter(|a| a.id == paid.id).collect();
    let taken: Vec<Activity> = bob
        .history()
        .unwrap()
        .into_iter()
        .filter(|a| a.id == got[0].id)
        .collect();

    // No contacts: no one named.
    assert_eq!(alice.contacts_of(sent.clone()).unwrap(), vec![None]);
    assert_eq!(bob.contacts_of(taken.clone()).unwrap(), vec![None]);

    // Each kept as the other's contact: the payment says to whom, and from whom.
    let bobs = bob.payment_code(None).unwrap();
    alice.save_contact("Bob".into(), bobs.text).unwrap();
    let from = got[0].from.clone().expect("who paid");
    bob.save_contact("Alice".into(), from).unwrap();
    assert_eq!(
        alice.contacts_of(sent).unwrap(),
        vec![Some("Bob".to_string())]
    );
    assert_eq!(
        bob.contacts_of(taken).unwrap(),
        vec![Some("Alice".to_string())]
    );
}

#[test]
fn a_phone_is_paid_at_an_extra_code_apart_from_its_own_and_shows_each_payment() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    assert!(bob.codes().unwrap().is_empty());
    let made = bob.add_code(" Bob  online ".into()).unwrap();
    assert_eq!((made.index, made.label.as_str()), (1, "Bob online"));
    let shown = made.code.clone().expect("a code at its hubs");
    let own = bob.payment_code(None).unwrap();
    assert_ne!(shown.text, own.text);
    let asked = bob.extra_code(1, Some(500_000)).unwrap();

    // Alice pays it, telling who pays: an extra code of her own.
    let alices = alice.add_code("Alice online".into()).unwrap();
    let note = Some("for the pizza".into());
    let paid = alice.pay(asked.qr, None, note, Some(1)).unwrap();
    assert!(paid.kept, "{paid:?}");

    // Collected at the code, paid on to Bob's own: one line, the payment
    // taken at the code, its fee that of paying it on.
    let got = bob.collect().unwrap();
    assert_eq!(got.len(), 1, "{got:#?}");
    let line = &got[0];
    assert_eq!(
        (line.id.as_str(), line.amount_msat, line.kind),
        (paid.id.as_str(), 500_000, Kind::Received)
    );
    assert_eq!(line.code.as_deref(), Some("Bob online"));
    assert_eq!(line.memo.as_deref(), Some("for the pizza"));
    assert_eq!(line.from, alices.code.map(|c| c.text));
    assert!(line.fee_msat > 0 && line.state == State::Done, "{line:?}");
    assert_eq!(notes(&bob), 500_000 - line.fee_msat);
    let history = bob.history().unwrap();
    assert_eq!(history, got, "the payment on not shown itself");
    assert!(matches!(
        bob.details(Kind::Received, paid.id.clone()),
        Ok(Details::Notes { .. })
    ));
    let codes = bob.codes().unwrap();
    assert_eq!(
        (
            codes[0].received_msat,
            codes[0].payments,
            codes[0].fees_msat
        ),
        (500_000, 1, line.fee_msat)
    );
    assert!(bob.collect().unwrap().is_empty());
}

#[test]
fn a_phone_paying_a_code_naming_no_mailbox_hands_it_over_though_its_hub_keeps_it() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    // Bob's code, its mailbox left out.
    let mut code: PaymentCode = asked.text.parse().unwrap();
    code.licash.as_mut().unwrap().mailbox = None;
    let paid = alice.pay(code.to_string(), None, None, None).unwrap();
    assert!(paid.kept && !paid.delivered, "{paid:?}");
    let handover = paid.handover.unwrap();
    let handed = handover.clone();
    // Collected at the hub, or handed over: taken once.
    assert_eq!(bob.collect().unwrap().len(), 1);
    assert!(invalid(bob.receive(handover, false)).contains("received already"));
    assert_eq!(notes(&bob), 500_000);
    // Handed again, the same payment.
    assert_eq!(alice.handover(paid.id.clone()).unwrap(), handed);
}

#[test]
fn a_phone_paying_a_code_with_a_mailbox_can_hand_the_payment_over_too_at_once() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let paid = alice
        .clone()
        .pay_now(asked.qr, None, None, None, 1_000)
        .unwrap();
    // Handed over another way as well (phones tapped), as soon as paid: taken once.
    let payment = alice.handover(paid.id.clone()).unwrap();
    let taken = bob.receive(payment.clone(), false).unwrap();
    assert_eq!(
        (taken.id.as_str(), taken.amount_msat),
        (paid.id.as_str(), 500_000)
    );
    bob.collect().unwrap();
    assert!(invalid(bob.receive(payment, false)).contains("received already"));
    assert_eq!(notes(&bob), 500_000);
}

#[test]
fn a_phone_takes_a_payment_handed_over_to_one_of_its_extra_codes() {
    let net = Net::keeping();
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    bob.add_code("Bob online".into()).unwrap();
    let asked = bob.extra_code(1, Some(500_000)).unwrap();
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    let handover = paid.handover.expect("no mailbox at an extra code");

    // Handed over before collected: taken at the code, its line the code's.
    let taken = bob.receive(handover.clone(), false).unwrap();
    assert_eq!(
        (taken.id.as_str(), taken.amount_msat, taken.kind),
        (paid.id.as_str(), 500_000, Kind::Received)
    );
    assert_eq!(taken.code.as_deref(), Some("Bob online"));
    assert!(invalid(bob.receive(handover, false)).contains("received already"));
    // Paid on to Bob's own as collected, the inbox's copy not taken twice.
    bob.collect().unwrap();
    let line = bob
        .history()
        .unwrap()
        .into_iter()
        .find(|a| a.id == paid.id)
        .unwrap();
    assert!(line.state == State::Done && line.fee_msat > 0, "{line:?}");
    assert_eq!(notes(&bob), 500_000 - line.fee_msat);
}

/// The text of the bearer note `text`'s frames, read back as a camera would.
fn scanned_back(text: &str) -> String {
    let frames = bearer_frames(text.to_owned()).unwrap();
    let scan = BearerScan::new();
    assert_eq!(scan.read("bitcoin:not-a-frame".into()), ScanRead::NotAFrame);
    // Out of order, the first twice: any order, any number of times.
    let mut order: Vec<&String> = frames.iter().rev().collect();
    order.push(&frames[0]);
    let mut last = ScanRead::NotAFrame;
    for frame in order {
        last = scan.read(frame.clone());
        if matches!(last, ScanRead::Complete { .. }) {
            break;
        }
        assert!(matches!(last, ScanRead::Progress { .. }), "{last:?}");
    }
    match last {
        ScanRead::Complete { text } => text,
        other => panic!("not read whole: {other:?}"),
    }
}

#[test]
fn a_phone_makes_bearer_notes_others_take_and_it_recovers_the_rest() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let hub = alice.hubs().unwrap()[0].url.clone();
    let held = notes(&alice);

    // Made at the hub holding most when none is named: in limbo, its text
    // kept, its notes in no balance.
    // Quoted first, with no hub named: the hub it is made at, the fee it is
    // charged, exactly; no amount is too small.
    let quote = alice.quote_bearer(None, 1_234_567).unwrap();
    assert_eq!(quote.hub, hub);
    assert!(quote.take_fee_msat < 1_234_567);
    assert_eq!(notes(&alice), held, "quoting pays nothing");
    assert!(alice.quote_bearer(Some(hub.clone()), 1_000).is_ok());
    assert!(alice.quote_bearer(None, 0).is_err());
    let first = alice.make_bearer(None, 1_234_567).unwrap();
    assert_eq!(first.hub, quote.hub);
    let charged = held - notes(&alice) - 1_234_567;
    assert_eq!(charged, quote.fee_msat, "the quote is what making charged");
    assert_eq!(first.state, BearerStatus::Waiting);
    assert!(first.made && first.hub == hub && first.amount_msat == 1_234_567);
    assert!(first.created_at > 0 && first.checked_at.is_none() && first.settled_at.is_none());
    assert!(notes(&alice) <= held - 1_234_567);
    let text = first.text.clone().expect("its text, while it waits");
    let second = alice.make_bearer(Some(hub.clone()), 300_000).unwrap();
    assert_eq!(
        alice.bearers().unwrap(),
        vec![second.clone(), first.clone()]
    );

    // Its frames, scanned back whole and then as any text: this wallet's.
    assert!(bearer_frames(text.clone()).unwrap().len() > 1);
    let read = scanned_back(&text);
    assert_eq!(read, text);
    let Scanned::Bearer {
        id,
        amount_msat,
        hub: at,
        trusted,
        fee_msat,
        made_here,
        state,
        text: again,
    } = alice.scanned(read.clone()).unwrap()
    else {
        panic!("not a bearer note")
    };
    assert_eq!(
        (id.as_str(), amount_msat, &at),
        (first.id.as_str(), 1_234_567, &hub)
    );
    assert!(trusted && fee_msat.is_some() && made_here && again == text);
    assert_eq!(state, Some(BearerStatus::Waiting));
    let said_fee = fee_msat.unwrap();
    // Another wallet knows nothing of it; one not trusting its hub says so.
    let bob = net.wallet("bob", net.height());
    let carol = Wallet::create(net.dir("carol"), Network::Regtest, net.height(), None).unwrap();
    assert!(matches!(
        bob.scanned(text.clone()).unwrap(),
        Scanned::Bearer {
            trusted: true,
            made_here: false,
            state: None,
            ..
        }
    ));
    assert!(matches!(
        carol.scanned(text.clone()).unwrap(),
        Scanned::Bearer {
            trusted: false,
            fee_msat: None,
            ..
        }
    ));

    // Resuming and looking recover nothing: both stay in limbo.
    alice.resume().unwrap();
    let looked = alice.check_bearers().unwrap();
    assert!(looked
        .iter()
        .all(|b| b.state == BearerStatus::Waiting && b.checked_at.is_some()));

    // Bob takes the first; it is gone for anyone else. His line is the
    // note's amount, with what taking it cost as its fee, which the scan
    // said before: the balance rose by the amount less the fee.
    let seen = bob.scanned(text.clone()).unwrap();
    let Scanned::Bearer {
        amount_msat: seen_amount,
        fee_msat: Some(seen_fee),
        ..
    } = seen
    else {
        panic!("not a bearer note with a fee: {seen:?}")
    };
    assert_eq!((seen_amount, seen_fee), (1_234_567, said_fee));
    let taken = bob.take_bearer(read, false).unwrap();
    assert_eq!((taken.kind, taken.state), (Kind::Received, State::Done));
    assert_eq!(
        (taken.amount_msat, taken.fee_msat),
        (1_234_567, seen_fee),
        "{taken:?}"
    );
    assert!(taken.fee_msat > 0 && taken.fee_msat < 34_567);
    assert_eq!(notes(&bob), taken.amount_msat - taken.fee_msat);
    // The history says the same, and so do the statistics: what came is
    // the balance's rise, the fee beside it.
    assert_eq!(bob.history().unwrap(), vec![taken.clone()]);
    let events = bob.stats(light.clone()).unwrap().events;
    let came = events.iter().find(|e| e.id == taken.id).unwrap();
    assert_eq!(
        (came.amount_msat, came.fee_msat),
        (notes(&bob), taken.fee_msat)
    );
    assert!(matches!(
        bob.take_bearer(text.clone(), false),
        Err(LicashError::BearerClaimed)
    ));
    let mine = bob.bearers().unwrap();
    assert_eq!(
        (mine[0].state, mine[0].made, &mine[0].text),
        (BearerStatus::Received, false, &None)
    );
    // Alice finds it claimed by asking, and cannot recover it.
    let looked = alice.check_bearers().unwrap();
    let found = looked.iter().find(|b| b.id == first.id).unwrap();
    assert_eq!(found.state, BearerStatus::Claimed);
    assert!(found.settled_at.is_some() && found.text.is_none());
    assert_eq!(
        looked.iter().find(|b| b.id == second.id).unwrap().state,
        BearerStatus::Waiting
    );
    let claimed = alice.recover_bearer(first.id.clone());
    assert!(
        matches!(claimed, Err(LicashError::BearerClaimed)),
        "{claimed:?}"
    );
    let json = licash_mobile::LicashError::BearerClaimed;
    assert_eq!(
        serde_json::to_value(&json).unwrap()["kind"],
        "bearer_claimed"
    );

    // A hub not trusted is trusted only if the owner says so.
    let second_text = second.text.clone().unwrap();
    match carol.take_bearer(second_text.clone(), false) {
        Err(LicashError::UnknownHub { url }) => assert_eq!(url, hub),
        other => panic!("{other:?}"),
    }
    assert!(carol.hubs().unwrap().is_empty());
    let taken = carol.take_bearer(second_text, true).unwrap();
    assert!(taken.amount_msat > 290_000 && carol.hubs().unwrap().len() == 1);

    // The owner recovers one nobody took, when she chooses.
    let third = alice.make_bearer(None, 200_000).unwrap();
    let before = notes(&alice);
    let back = alice.recover_bearer(third.id.clone()).unwrap();
    assert_eq!(back.kind, Kind::Received);
    assert_eq!(notes(&alice), before + back.amount_msat - back.fee_msat);
    assert_eq!(back.amount_msat, 200_000);
    let list = alice.bearers().unwrap();
    let recovered = list.iter().find(|b| b.id == third.id).unwrap();
    assert_eq!(recovered.state, BearerStatus::TakenBack);
    assert!(recovered.made && recovered.text.is_none());
    assert!(matches!(
        alice.recover_bearer(third.id),
        Err(LicashError::BearerClaimed)
    ));
}

#[test]
fn a_phone_leaves_a_bearer_note_on_its_hubs_relays_for_a_code_another_opens() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let relay = net.runtime.block_on(net.relay.as_ref().unwrap().url());
    let relay = relay.to_string();
    let first = alice.make_bearer(None, 500_000).unwrap();
    let second = alice.make_bearer(None, 300_000).unwrap();
    let note_text = first.text.clone().unwrap();

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = alice.bearer_drop(first.id.clone()).unwrap();
    let parsed: licash_wallet::BearerDrop = code.text.parse().unwrap();
    assert_eq!(parsed.relays(), [relay.trim_end_matches('/')]);
    assert_eq!(code.relays, parsed.relays());
    assert_eq!(code.qr, code.text.to_ascii_uppercase());
    assert!(code.text.len() < note_text.len() / 4, "{}", code.text.len());
    let twelve_days = 12 * 86_400;
    assert!(
        (now + twelve_days - 60..=now + twelve_days + 60).contains(&code.expires_at),
        "{} from {now}",
        code.expires_at
    );
    assert!(!code.text.contains(&note_text));
    assert_eq!(
        alice
            .bearers()
            .unwrap()
            .iter()
            .find(|b| b.id == first.id)
            .unwrap()
            .state,
        BearerStatus::Waiting,
        "the note keeps waiting"
    );

    let Scanned::BearerDrop { relays, text } = bob.scanned(code.text.clone()).unwrap() else {
        panic!("not a bearer drop")
    };
    assert_eq!((relays, text), (code.relays.clone(), code.text.clone()));
    let Scanned::Bearer {
        text: opened,
        amount_msat,
        ..
    } = bob.open_bearer_drop(code.text.clone()).unwrap()
    else {
        panic!("not a bearer note")
    };
    assert_eq!(
        (opened.as_str(), amount_msat),
        (note_text.as_str(), 500_000)
    );
    let taken = bob.take_bearer(opened, false).unwrap();
    assert_eq!((taken.kind, taken.state), (Kind::Received, State::Done));
    assert_eq!(taken.amount_msat, 500_000);

    // Left again on a second tap, the same code.
    let again = alice.bearer_drop(second.id.clone()).unwrap();
    assert_ne!(again.text, code.text);
    assert_eq!(
        alice.bearer_drop(second.id.clone()).unwrap().text,
        again.text
    );

    // A code for a note never left finds nothing; one for a note taken is
    // refused, and so is one taken back.
    let unleft = alice.make_bearer(None, 200_000).unwrap();
    let note: licash_wallet::BearerNote = unleft.text.clone().unwrap().parse().unwrap();
    let drop = licash_wallet::BearerDrop::new(&note, std::slice::from_ref(&relay)).unwrap();
    let reason = invalid(bob.open_bearer_drop(drop.to_string()));
    assert!(reason.contains("hold no bearer note"), "{reason}");
    alice.check_bearers().unwrap();
    assert!(alice.bearer_drop(first.id.clone()).is_err());
    alice.recover_bearer(unleft.id.clone()).unwrap();
    assert!(alice.bearer_drop(unleft.id).is_err());
    assert!(alice.bearer_drop("00".into()).is_err());
    assert!(bob.open_bearer_drop("not a drop".into()).is_err());
}

#[test]
fn a_hub_naming_no_relay_leaves_a_bearer_note_nowhere() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let made = alice.make_bearer(None, 500_000).unwrap();
    let reason = invalid(alice.bearer_drop(made.id));
    assert!(reason.contains("names no relay"), "{reason}");
}

#[test]
fn bearer_notes_show_in_the_history_as_such_and_not_as_sent_or_received_alone() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let bob = net.wallet("bob", net.height());
    let sent_before = |w: &Wallet| {
        let history = w.history().unwrap();
        history.iter().filter(|a| a.kind == Kind::Sent).count()
    };
    let before = sent_before(&alice);

    let first = alice.make_bearer(None, 1_234_567).unwrap();
    let second = alice.make_bearer(None, 200_000).unwrap();
    let history = alice.history().unwrap();
    // One Bearer line each, pending while they wait, and no Sent line for
    // the payments that made them.
    assert_eq!(sent_before(&alice), before);
    let line = |id: &str| {
        let lines: Vec<_> = history
            .iter()
            .filter(|a| a.kind == Kind::Bearer && a.detail == id)
            .collect();
        assert_eq!(lines.len(), 1, "{id}: {lines:?}");
        lines[0].clone()
    };
    let waiting = line(&first.id);
    assert_eq!(waiting.state, State::Pending);
    assert_eq!(waiting.amount_msat, 1_234_567);
    assert!(waiting.fee_msat > 0 && waiting.at.is_some());
    // It is a line of the payment that made it, which opens as one does.
    assert!(matches!(
        alice.details(Kind::Bearer, waiting.id.clone()).unwrap(),
        Details::Notes { .. }
    ));
    assert!(!alice
        .notes_of(Kind::Bearer, waiting.id.clone())
        .unwrap()
        .spent
        .is_empty());
    assert_eq!(line(&second.id).state, State::Pending);

    // Bob takes the first: his line is a Received marked as a bearer note's.
    let taken = bob.take_bearer(first.text.clone().unwrap(), false).unwrap();
    assert_eq!(
        (taken.kind, taken.memo.as_deref()),
        (Kind::Received, Some(BEARER_MEMO))
    );
    let theirs = bob.history().unwrap();
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0], taken);
    assert!(bob.bearers().unwrap()[0].state == BearerStatus::Received);

    // Alice finds it claimed: done, still the one line.
    alice.check_bearers().unwrap();
    let claimed = {
        let history = alice.history().unwrap();
        let found = history.iter().filter(|a| a.kind == Kind::Bearer);
        assert_eq!(found.count(), 2);
        history
            .into_iter()
            .find(|a| a.kind == Kind::Bearer && a.detail == first.id)
            .unwrap()
    };
    assert_eq!((claimed.state, claimed.id), (State::Done, waiting.id));

    // Recovered, the other one is taken back, its sweep marked.
    let back = alice.recover_bearer(second.id.clone()).unwrap();
    assert_eq!(
        (back.kind, back.memo.as_deref()),
        (Kind::Received, Some(BEARER_TAKEN_BACK_MEMO))
    );
    let history = alice.history().unwrap();
    let returned: Vec<_> = history
        .iter()
        .filter(|a| {
            a.kind == Kind::Bearer && a.state == State::Done && a.detail == BEARER_TAKEN_BACK
        })
        .collect();
    assert_eq!(returned.len(), 1, "{history:?}");
    assert_eq!(returned[0].amount_msat, 200_000);
    assert!(history.iter().any(|a| a == &back));
    assert_eq!(back.amount_msat, 200_000);
    assert!(back.fee_msat > 0);
    assert_eq!(history.iter().filter(|a| a.kind == Kind::Bearer).count(), 2);
    assert_eq!(sent_before(&alice), before);
    // The JSON key of the kind.
    assert_eq!(serde_json::to_value(Kind::Bearer).unwrap(), "bearer");
}

#[test]
fn a_phone_reaches_a_hub_named_by_its_host_alone_over_https() {
    let net = Net::new(false);
    let alice = Wallet::create(net.dir("alice"), Network::Regtest, 0, None).unwrap();
    // Not over plain HTTP, which the hub here serves on its port.
    let host = net.url.strip_prefix("http://").unwrap();
    let secure = alice.add_hub(host.into());
    assert!(
        matches!(secure, Err(LicashError::Unavailable { .. })),
        "{secure:?}"
    );
    assert!(alice.hubs().unwrap().is_empty());
    alice.add_hub(net.url.clone()).unwrap();
    assert_eq!(alice.hubs().unwrap()[0].url, net.url);
}

#[test]
fn a_phone_whose_hub_opens_no_contracts_has_none_and_keeps_no_file_for_them() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let hub = alice.hubs().unwrap().remove(0);
    assert_eq!(hub.contracts, None);
    assert!(alice.contracts().unwrap().is_empty());
    assert!(alice.resume_contracts(light.clone()).unwrap().is_empty());
    let balance = alice.balance().unwrap();
    assert_eq!((balance.covered_msat, balance.opening), (0, 0));
    // Asked anyway: refused, and nothing kept.
    let quoted = invalid(alice.contract_quote(hub.url.clone()));
    assert!(quoted.contains("opens no contracts"), "{quoted}");
    let opened = invalid(alice.open_contract(light.clone(), hub.url.clone(), None, None));
    assert!(opened.contains("opens no contracts"), "{opened}");
    let other = invalid(alice.contract_quote("https://other.example".into()));
    assert!(other.contains("no hub you use"), "{other}");
    // Nor paid for with notes: none waiting.
    let paid = invalid(alice.paid_contract_quote(hub.url.clone(), None, None, None, None));
    assert!(paid.contains("opens no contracts"), "{paid}");
    assert!(alice.paid_contracts().unwrap().is_empty());
    // No contract to exit: no consent taken, nothing driven.
    assert_eq!(alice.exit_consent().unwrap(), None);
    let address = alice.bitcoin_address().unwrap();
    let consent = invalid(alice.consent_to_exit(address, 2_016));
    assert!(consent.contains("no contracts"), "{consent}");
    assert!(alice.drive_exits(light.clone(), 2_016).unwrap().is_empty());
    alice.revoke_exit_consent().unwrap();
    let dir = std::path::Path::new(&net.dir("alice")).to_owned();
    assert!(dir.join("wallet.sqlite").exists());
    assert!(!holds_contracts(&dir));
}

/// A contract at `hub` in the wallet's directory `dir`, its F buried, as
/// one opened there leaves it: its hub held to `fees`, as JSON.
fn contract_under(dir: &str, hub: &str, fees: &str) {
    let fees: licash_api::Fees = serde_json::from_str(fees).unwrap();
    let wallet = std::path::Path::new(dir).join("wallet.sqlite");
    licash_contracts::holder::seed_contract(&wallet, hub, &fees).unwrap();
}

/// Whether the wallet's directory `dir` holds the holder's contracts: made
/// with the first contract, and by no reading of them.
fn holds_contracts(dir: &std::path::Path) -> bool {
    let db = rusqlite::Connection::open(dir.join("wallet.sqlite")).unwrap();
    let n: i64 = db
        .query_row(
            "SELECT count(*) FROM schema_versions WHERE component = 'contracts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    n > 0 || dir.join("contracts").exists()
}

#[test]
fn a_phone_pays_a_hub_charging_more_than_its_contract_opened_under_once_approved() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let held = notes(&alice);
    let bob = net.wallet("bob", net.height());
    let hub = alice.hubs().unwrap().remove(0);
    // No contract: no hub is held to anything, and nothing is made.
    assert!(alice.fees_raised().unwrap().is_empty());
    let one = Rate {
        base_msat: 1_000,
        ppm: 0,
    };
    let charged = Fees {
        spend: one,
        lock: one,
        refund: one,
        output_msat: 0,
    };
    alice.approve_fees(hub.url.clone(), charged).unwrap();
    let dir = net.dir("alice");
    assert!(!holds_contracts(std::path::Path::new(&dir)));
    let other = invalid(alice.approve_fees("https://other.example".into(), charged));
    assert!(other.contains("no hub you use"), "{other}");
    drop(alice);

    // Her contract there opened while a payment was free.
    let free = r#"{"spend":{"base_msat":0,"ppm":0},"lock":{"base_msat":1000,"ppm":0},"refund":{"base_msat":1000,"ppm":0},"output_msat":0}"#;
    contract_under(&dir, &hub.url, free);
    let alice = Wallet::open(dir.clone(), None).unwrap();
    let agreed = Fees {
        spend: Rate {
            base_msat: 0,
            ppm: 0,
        },
        ..charged
    };
    let raised = vec![FeesRaised {
        hub: hub.url.clone(),
        charged,
        agreed,
    }];
    assert_eq!(alice.fees_raised().unwrap(), raised);
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let refused = alice.pay(asked.qr.clone(), None, None, None).unwrap_err();
    assert!(
        matches!(&refused, LicashError::FeesRaised { hub: at } if *at == hub.url),
        "{refused:?}"
    );
    assert_eq!(notes(&alice), held);
    assert_eq!(alice.fees_raised().unwrap(), raised);

    // Approved as shown: paid, and kept for the wallet opened again.
    alice.approve_fees(hub.url.clone(), charged).unwrap();
    assert!(alice.fees_raised().unwrap().is_empty());
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    assert_eq!(paid.amount_msat, 500_000);
    assert_eq!(notes(&alice), held - 501_000);
    drop(alice);
    let alice = Wallet::open(dir.clone(), None).unwrap();
    assert!(alice.fees_raised().unwrap().is_empty());
    let asked = bob.payment_code(Some(100_000)).unwrap();
    assert_eq!(
        alice.pay(asked.qr, None, None, None).unwrap().amount_msat,
        100_000
    );
    drop(alice);

    // Her contracts unreadable: what they agreed unknown, a hub charging
    // anything is paid nothing, and shown so.
    let db = rusqlite::Connection::open(format!("{dir}/wallet.sqlite")).unwrap();
    let version = |v: i64| {
        db.execute(
            "UPDATE schema_versions SET version = ?1 WHERE component = 'contracts'",
            [v],
        )
        .unwrap()
    };
    let kept: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'contracts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    version(kept + 1);
    let alice = Wallet::open(dir.clone(), None).unwrap();
    let nothing = Fees {
        spend: Rate {
            base_msat: 0,
            ppm: 0,
        },
        lock: Rate {
            base_msat: 0,
            ppm: 0,
        },
        refund: Rate {
            base_msat: 0,
            ppm: 0,
        },
        output_msat: 0,
    };
    let raised = vec![FeesRaised {
        hub: hub.url.clone(),
        charged,
        agreed: nothing,
    }];
    assert_eq!(alice.fees_raised().unwrap(), raised);
    let asked = bob.payment_code(Some(100_000)).unwrap();
    let refused = alice.pay(asked.qr.clone(), None, None, None).unwrap_err();
    assert!(
        matches!(refused, LicashError::FeesRaised { .. }),
        "{refused:?}"
    );
    drop(alice);
    // Readable again: paid.
    version(kept);
    let alice = Wallet::open(dir, None).unwrap();
    assert_eq!(
        alice.pay(asked.qr, None, None, None).unwrap().amount_msat,
        100_000
    );
}

#[test]
fn a_phone_with_no_contract_forces_none_closed_and_keeps_no_file_for_it() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    assert!(alice.recoveries().unwrap().is_empty());
    let bad =
        invalid(alice.force_close_contract(light.clone(), "zz".into(), DisputeTrial::default()));
    assert!(bad.contains("no contract id"), "{bad}");
    let failed = |result: Result<_, LicashError>| match result {
        Err(LicashError::Failed { reason }) => reason,
        other => panic!("not failed: {other:?}"),
    };
    let none = failed(
        alice
            .force_close_contract(light.clone(), "00".repeat(32), DisputeTrial::default())
            .map(|_| ()),
    );
    assert!(none.contains("no contracts"), "{none}");
    // A dispute tried on Bitcoin's network: refused before anything else.
    let mainnet = Wallet::create(net.dir("mainnet"), Network::Bitcoin, 0, None).unwrap();
    let trial = DisputeTrial {
        overclaim: true,
        ..DisputeTrial::default()
    };
    let refused = failed(
        mainnet
            .force_close_contract(light.clone(), "00".repeat(32), trial)
            .map(|_| ()),
    );
    assert!(refused.contains("test networks only"), "{refused}");
    let none = failed(alice.give_up_recovery("00".repeat(32)));
    assert!(none.contains("no contracts"), "{none}");
    let none = failed(alice.allow_publication_fee("00".repeat(32), 1_000));
    assert!(none.contains("no contracts"), "{none}");
    let bad = invalid(alice.allow_publication_fee("zz".into(), 1_000));
    assert!(bad.contains("no contract id"), "{bad}");
    // Carried on with the others: nothing.
    assert!(alice.resume_contracts(light.clone()).unwrap().is_empty());
    assert!(alice.recoveries().unwrap().is_empty());
    let dir = std::path::Path::new(&net.dir("alice")).to_owned();
    assert!(!holds_contracts(&dir));
}

#[test]
fn closing_a_restored_contract_is_held_until_the_backup_is_confirmed_unused() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let dir = net.dir("alice");
    contract_under(&dir, &net.url, "{}");
    let db = rusqlite::Connection::open(std::path::Path::new(&dir).join("wallet.sqlite")).unwrap();
    licash_contracts::holder::recovery::guard_restored(&db).unwrap();
    let id = "01".repeat(32);
    let held = alice
        .close_contract(light.clone(), id.clone(), false, None)
        .unwrap_err()
        .to_string();
    assert!(held.contains("Restored backup"), "{held}");
    let past = alice
        .close_contract(light.clone(), id.clone(), true, None)
        .unwrap_err()
        .to_string();
    assert!(!past.contains("Restored backup"), "{past}");
    let again = alice
        .close_contract(light.clone(), id, false, None)
        .unwrap_err()
        .to_string();
    assert!(!again.contains("Restored backup"), "{again}");
}

#[test]
fn a_close_is_shown_before_it_is_made_and_a_refused_one_changes_nothing() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let id = funded_contract_under(&net.dir("alice"), &net.url);
    let held = notes(&alice);

    let shown = alice.close_preview(id.clone()).unwrap();
    assert!(!shown.pinned, "{shown:?}");
    assert_eq!((shown.claimed, shown.notes), (0, 0), "{shown:?}");
    assert_eq!(alice.close_preview(id.clone()).unwrap(), shown);

    alice
        .close_contract(light.clone(), id.clone(), false, Some(shown.claimed + 1))
        .unwrap_err();
    assert!(alice.recoveries().unwrap().is_empty());
    assert_eq!(notes(&alice), held);
    assert_eq!(alice.close_preview(id).unwrap(), shown);

    let none = alice
        .close_preview("00".repeat(32))
        .unwrap_err()
        .to_string();
    assert!(none.contains("no such contract"), "{none}");
    let bad = invalid(alice.close_preview("zz".into()));
    assert!(bad.contains("no contract id"), "{bad}");
}

#[test]
fn an_amount_paid_to_its_own_code_is_a_payment_to_itself_not_notes_kept_in_shape() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = funded(&net, &light, "alice");
    let refreshed = |history: &[licash_mobile::Activity]| {
        history.iter().filter(|a| a.kind == Kind::Refreshed).count()
    };
    let earlier = alice.history().unwrap();
    let before = earlier.len();
    let code = alice.payment_code(Some(100_000)).unwrap();
    let paid = alice.pay(code.qr, None, None, None).unwrap();
    let history = alice.history().unwrap();
    assert_eq!(history.len(), before + 1);
    let line = history.iter().find(|a| a.id == paid.id).unwrap();
    assert_eq!(line.kind, Kind::SentToSelf);
    assert_eq!(line.amount_msat, 100_000);
    assert!(line.fee_msat > 0);
    assert_eq!(refreshed(&history), refreshed(&earlier));
    assert!(matches!(
        alice.details(Kind::SentToSelf, paid.id.clone()).unwrap(),
        Details::Notes { .. }
    ));
    let notes = alice.notes_of(Kind::SentToSelf, paid.id).unwrap();
    assert!(!notes.spent.is_empty() && notes.made.iter().all(|n| n.made_by_itself));
    assert_eq!(
        serde_json::to_value(Kind::SentToSelf).unwrap(),
        "sent_to_self"
    );
}

/// Over Tor, the light client goes through the app's Tor client, wallet or
/// not: a SOCKS5 proxy only it can use. Nothing here reaches the Tor
/// network.
#[test]
fn the_tor_client_lends_the_light_client_a_proxy_of_its_own() {
    use std::io::{Read, Write};

    let dir = tempfile::tempdir().unwrap();
    let client = TorClient::new(dir.path().join("tor").display().to_string(), None).unwrap();
    let url = client.proxy().unwrap();
    assert_eq!(
        client.proxy().unwrap().as_str(),
        url.as_str(),
        "the same each time"
    );
    let (credentials, address) = url
        .strip_prefix("socks5://")
        .unwrap()
        .split_once('@')
        .unwrap();
    let (user, password) = credentials.split_once(':').unwrap();
    assert!(address.starts_with("127.0.0.1:"), "{address}");

    let greet = |user: &str, password: &str| {
        let mut client = std::net::TcpStream::connect(address).unwrap();
        client.write_all(&[5, 1, 2]).unwrap();
        let mut reply = [0; 2];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [5, 2]);
        let mut auth = vec![1, user.len() as u8];
        auth.extend(user.as_bytes());
        auth.push(password.len() as u8);
        auth.extend(password.as_bytes());
        client.write_all(&auth).unwrap();
        client.read_exact(&mut reply).unwrap();
        reply[1]
    };
    assert_eq!(greet(user, password), 0);
    assert_ne!(greet(user, "guessed"), 0);

    // Kept open by a wallet over it, closed with the last of them.
    let wallet = Wallet::create(
        dir.path().join("wallet").display().to_string(),
        Network::Signet,
        0,
        Some(client.clone()),
    )
    .unwrap();
    assert!(wallet.tor());
    drop(client);
    assert_eq!(greet(user, password), 0);
    drop(wallet);
    assert!(std::net::TcpStream::connect(address).is_err());
}

/// Taken on from the app's thread, outside any runtime, over Tor: the hubs
/// asked what URLs they name, here none, without failing for want of one.
/// Nothing here reaches the Tor network.
#[test]
fn a_wallet_over_tor_takes_things_on_from_a_thread_of_the_apps() {
    let dir = tempfile::tempdir().unwrap();
    let tor = TorClient::new(dir.path().join("tor").display().to_string(), None).unwrap();
    let wallet = Wallet::create(
        dir.path().join("wallet").display().to_string(),
        Network::Signet,
        0,
        Some(tor),
    )
    .unwrap();
    wallet.resume().unwrap();
    wallet.resume().unwrap();
}

/// A swap provider on a local port taking deposits on Bitcoin for notes at
/// the hub of `net`, holding 3000 there, following its chain, in the
/// runtime of its own thread: its URL and its key on Nostr, and what stops
/// it.
struct Depositing {
    url: String,
    nostr: [u8; 32],
    stop: Option<(
        tokio::sync::oneshot::Sender<()>,
        std::thread::JoinHandle<()>,
    )>,
    _dir: tempfile::TempDir,
}

impl Depositing {
    fn start(net: &Net) -> Self {
        Self::holding(net, 3_000)
    }

    /// As [`Depositing::start`], holding `stock` sat at the hub: as much
    /// taken at once, 5000 at least.
    fn holding(net: &Net, stock: u64) -> Self {
        let most = stock.max(5_000);
        let dir = tempfile::tempdir().unwrap();
        let wallet = licash_wallet::Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[0x50; 32],
            licash::spend::ChainProfile::Core30DefaultRegtest,
            licash_transport::Http::new(None).unwrap(),
        )
        .unwrap();
        let seed = net.dir.path().join("seed");
        let stocked = mint::paid(
            (&net.hub, &seed, &net.url),
            &wallet.address(),
            Msat::sats(stock),
        );
        let (hub, chain) = (net.url.clone(), net.source.clone());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                wallet.add_hub(&hub).await.unwrap();
                wallet.receive(&stocked).unwrap();
                let config = licash_swaps::Config {
                    fee: Fee {
                        base: Msat::sats(1),
                        ppm: 0,
                    },
                    min: Msat::sats(5),
                    max: Msat::sats(most),
                    margin: 6,
                    confirm: 4,
                };
                let terms = licash_swaps::DepositTerms {
                    fee: Fee {
                        base: Msat::sats(1),
                        ppm: 0,
                    },
                    miner: 200,
                    min: 100,
                    max: most,
                    depth: 2,
                    window: 10,
                    timeout: 1_008,
                    sweep: 6,
                    max_open: 10,
                };
                let provider = licash_swaps::Provider::create(wallet, config).unwrap();
                // Waiting for its claims by the key path, as the service.
                let provider = provider.take_deposits(terms).unwrap();
                let grace = licash_swaps_service::COSIGN_GRACE;
                let provider = Arc::new(provider.wait_for_cosigned_sweeps(grace));
                let nostr = provider.nostr_secret().unwrap();
                let chain = Arc::new(licash_swaps_service::ChainView(chain));
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                ready.send((addr, nostr)).unwrap();
                let every = std::time::Duration::from_millis(100);
                let stepping = tokio::spawn(licash_swaps_service::step(provider.clone(), every));
                let following =
                    licash_swaps_service::take_deposits(provider.clone(), chain.clone(), every);
                let following = tokio::spawn(following);
                let serving = licash_swaps_service::Serving {
                    nostr: Some(licash_nostr::public_key(&nostr).unwrap()),
                    chain: Some(chain),
                    ..Default::default()
                };
                let router = licash_swaps_service::router(provider, serving);
                axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        stopped.await.ok();
                    })
                    .await
                    .unwrap();
                stepping.abort();
                following.abort();
            });
        });
        let (addr, nostr) = started.recv().unwrap();
        Self {
            url: format!("http://{addr}"),
            nostr,
            stop: Some((stop, thread)),
            _dir: dir,
        }
    }

    /// Announced on the relay of `net`'s hub, as its service announces it.
    fn announce(&self, net: &Net) {
        let relays = vec![net
            .runtime
            .block_on(net.relay.as_ref().unwrap().url())
            .to_string()];
        let announcement = Announcement {
            urls: vec![self.url.clone()],
            network: "regtest".into(),
            name: Some("depositing".into()),
        };
        net.runtime.block_on(async {
            let announcer = Announcer::new(&self.nostr, Role::Swaps, &relays, &Route::Direct);
            let sent = announcer.await.unwrap().announce(&announcement).await;
            assert_eq!(sent.unwrap(), 1);
        });
    }
}

impl Drop for Depositing {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.stop.take() {
            stop.send(()).ok();
            thread.join().ok();
        }
    }
}

#[test]
fn a_phone_says_why_its_provider_would_not_move_a_coin_rather_than_ask_its_hub() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.qr, 4_000, 1);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 4_000));
    // More than the provider holds at the hub: refused, and the hub, which
    // would take it, not asked instead.
    let refused = invalid(alice.move_to_licash(light.clone()));
    assert!(refused.contains("takes at once (2999 sat"), "{refused}");
    assert!(net.sent().is_empty(), "{:?}", net.sent());
    assert!(alice
        .history()
        .unwrap()
        .iter()
        .all(|a| a.kind != Kind::Moved));
}

#[test]
fn a_phone_moves_a_coin_to_notes_through_a_provider_announced_before_its_hub() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 3_000));

    // Through the provider, though the hub takes deposits too: its fee of 1
    // and 200 for its claim's miners, not the hub's 100.
    let moving = alice.move_to_licash(light.clone()).unwrap();
    assert_eq!((moving.kind, moving.state), (Kind::Moved, State::Pending));
    assert_eq!(moving.fee_msat, 201_000);
    let sent = net.sent();
    assert_eq!((sent.len(), sent[0].output.len()), (1, 1));
    let paid = OutPoint::new(sent[0].compute_txid(), 0);
    let amount = moving.amount_msat / 1_000;
    assert_eq!(sent[0].output[0].value.to_sat(), amount + 201);
    assert_eq!(
        3_000 - amount - 201,
        2 * sent[0].vsize() as u64,
        "the coin, whole"
    );

    // Confirmed at the provider's depth: found on scanning, told to the
    // provider on resuming, which locks its notes, claimed.
    net.confirm_sent();
    net.mine(1, Vec::new());
    assert_eq!(scan(&alice, &light), (0, 0));
    for _ in 0..50 {
        alice.resume().unwrap();
        if notes(&alice) > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    // Issued in public, refreshed for the hub's fee.
    assert_eq!(notes(&alice), moving.amount_msat - 1_000);
    let history = alice.history().unwrap();
    let moved = history.iter().find(|a| a.id == moving.id).unwrap();
    assert_eq!(moved.state, State::Done, "{history:#?}");
    // Its details name the provider, and no depth of the hub's.
    match alice.details(Kind::Moved, moving.id.clone()).unwrap() {
        Details::Moved {
            provider: shown,
            depth,
            ..
        } => assert_eq!((shown, depth), (Some(provider.url.clone()), None)),
        other => panic!("{other:?}"),
    }
    // The provider sweeps the coin, by its key path signed with the app.
    let mut swept = false;
    for _ in 0..50 {
        let sent = net.sent();
        swept = sent
            .iter()
            .any(|tx| tx.input.iter().any(|i| i.previous_output == paid));
        if swept {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(swept, "{:?}", net.sent());
    let sent = net.sent();
    let sweep = sent
        .iter()
        .find(|tx| tx.input.iter().any(|i| i.previous_output == paid))
        .unwrap();
    assert_eq!(
        sweep.input[0].witness.len(),
        1,
        "by the key path: {sweep:?}"
    );
}

/// Let the provider's thread follow the chain a while.
fn follow() {
    std::thread::sleep(std::time::Duration::from_millis(300));
}

/// Scan and resume `wallet` until it holds notes, the provider following
/// its payment on a thread of its own.
fn resume_until_notes(wallet: &Wallet, light: &Arc<Light>) {
    for _ in 0..50 {
        scan(wallet, light);
        wallet.resume().unwrap();
        if notes(wallet) > 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    panic!("no notes came: {:?}", wallet.balance().unwrap());
}

/// A wallet `name` paid 3,000 sat on Bitcoin, which it moved to notes
/// through the provider announced, its payment confirmed at depth.
fn funded_by_move(net: &Net, light: &Arc<Light>, name: &str) -> Arc<Wallet> {
    let wallet = net.wallet(name, net.height());
    let code = wallet.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&wallet, light), (1, 3_000));
    wallet.move_to_licash(light.clone()).unwrap();
    net.confirm_sent();
    net.mine(1, Vec::new());
    resume_until_notes(&wallet, light);
    wallet
}

/// Alice's move of a 3,000 sat coin through the provider announced, paid
/// and confirmed at depth, its notes locked by the provider and never
/// claimed: what her payment spends, pays and times out at, and the move's
/// id. She never resumed since, and knows none of it.
fn moved_unclaimed(net: &Net, light: &Arc<Light>, alice: &Wallet) -> (OutPoint, u64, u32, String) {
    moved_unclaimed_of(net, light, alice, 3_000)
}

/// [`moved_unclaimed`] of a coin worth `value`.
fn moved_unclaimed_of(
    net: &Net,
    light: &Arc<Light>,
    alice: &Wallet,
    value: u64,
) -> (OutPoint, u64, u32, String) {
    let code = alice.bitcoin_code(None).unwrap();
    net.mine(2, Vec::new());
    let payment = net.pay_silent(&code.qr, value, 1);
    net.mine(1, vec![payment]);
    net.mine(2, Vec::new());
    assert_eq!(scan(alice, light), (1, value));
    let moving = alice.move_to_licash(light.clone()).unwrap();
    let sent = net.sent();
    let funding = OutPoint::new(sent[0].compute_txid(), 0);
    let pays = moving.amount_msat / 1_000 + 201;
    assert_eq!(sent[0].output[0].value.to_sat(), pays);
    let timeout = match alice.details(Kind::Moved, moving.id.clone()).unwrap() {
        Details::Moved { timeout, .. } => timeout.unwrap(),
        other => panic!("{other:?}"),
    };
    net.confirm_sent();
    for _ in 0..10 {
        follow();
        net.mine(1, Vec::new());
    }
    follow();
    (funding, pays, timeout, moving.id)
}

/// The transactions sent spending `coin`.
fn spending(net: &Net, coin: OutPoint) -> Vec<Transaction> {
    let sent = net.sent().into_iter();
    sent.filter(|t| t.input.iter().any(|i| i.previous_output == coin))
        .collect()
}

#[test]
fn a_phone_shows_the_notes_each_line_of_its_history_spent_and_made() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = funded_by_move(&net, &light, "alice");
    let held = notes(&alice);
    let history = alice.history().unwrap();
    let moved = history.iter().find(|a| a.kind == Kind::Moved).unwrap();
    let got = alice.notes_of(Kind::Moved, moved.id.clone()).unwrap();
    assert!(got.spent.is_empty(), "{got:?}");
    // Issued in public, as a coin turned into notes is: its hub knows
    // what they are worth, so the wallet paid them to itself, for the
    // hub's fee.
    let made: u64 = got.made.iter().map(|n| n.amount_msat).sum();
    assert_eq!(made, held + 1_000);
    assert!(got.made.iter().all(|n| n.known_to_hub), "{got:?}");
    let refresh = history.iter().find(|a| a.kind == Kind::Refreshed).unwrap();
    assert_eq!((refresh.amount_msat, refresh.fee_msat), (held, 1_000));
    assert!(got
        .made
        .iter()
        .all(|n| !n.made_by_itself && n.spent_by.as_ref() == Some(&refresh.id)));
    let refreshed = alice.notes_of(Kind::Refreshed, refresh.id.clone()).unwrap();
    assert_eq!(refreshed.spent.len(), got.made.len());
    assert!(refreshed
        .made
        .iter()
        .all(|n| n.made_by_itself && !n.known_to_hub));

    let bob = net.wallet("bob", net.height());
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    let sent = alice.notes_of(Kind::Sent, paid.id.clone()).unwrap();
    let spent: u64 = sent.spent.iter().map(|n| n.amount_msat).sum();
    let change: u64 = sent.made.iter().map(|n| n.amount_msat).sum();
    assert_eq!(spent, 501_000 + change, "{sent:?}");
    assert!(sent
        .spent
        .iter()
        .all(|n| n.spent_by.as_ref() == Some(&paid.id)));
    assert!(sent.made.iter().all(|n| n.made_by == paid.id));
    // Its change is hidden from its hub as it is made.
    assert!(sent.made.iter().all(|n| !n.known_to_hub), "{sent:?}");
    let after = alice
        .notes_of(Kind::Refreshed, refresh.id.clone())
        .unwrap()
        .made;
    let by = after
        .iter()
        .filter(|n| n.spent_by.as_ref() == Some(&paid.id));
    assert_eq!(by.count(), sent.spent.len());

    // A coin on Bitcoin alone: no notes; a line of none: refused.
    let coin = history.iter().find(|a| a.kind == Kind::Onchain);
    if let Some(coin) = coin {
        assert_eq!(
            alice.notes_of(Kind::Onchain, coin.id.clone()).unwrap(),
            Default::default()
        );
    }
    assert!(alice.notes_of(Kind::Moved, "00".repeat(32)).is_err());
}

#[test]
fn a_hub_backup_payment_is_a_line_of_its_own_and_not_a_refresh() {
    use licash_mobile::{Flow, Way};

    let net = Net::backing();
    let light = Light::new(&net);
    let phone = funded(&net, &light, "phone");
    let refreshes = |phone: &Wallet| {
        let history = phone.history().unwrap();
        history
            .iter()
            .filter(|a| a.kind == Kind::Refreshed)
            .map(|a| a.id.clone())
            .collect::<Vec<_>>()
    };
    let before = refreshes(&phone);

    let round = phone.hub_backup_round_at(late(0)).unwrap();
    assert_eq!(round.written, 1, "{round:?}");

    assert_eq!(refreshes(&phone), before, "the backup is no refresh");
    let history = phone.history().unwrap();
    let lines: Vec<_> = history
        .iter()
        .filter(|a| a.kind == Kind::HubBackup)
        .collect();
    assert_eq!(lines.len(), 1, "{history:?}");
    let line = lines[0];
    assert_eq!((line.state, line.amount_msat), (State::Done, 0));
    let price_msat = phone.hub_backup_status().unwrap()[0].price_sat * 1_000;
    assert!(line.fee_msat > price_msat, "{line:?}");
    assert_eq!(line.detail, net.url);

    assert!(matches!(
        phone.details(Kind::HubBackup, line.id.clone()).unwrap(),
        Details::Notes { hub } if hub == net.url
    ));
    let notes = phone.notes_of(Kind::HubBackup, line.id.clone()).unwrap();
    assert!(!notes.spent.is_empty(), "{notes:?}");
    assert_eq!(serde_json::to_value(Kind::HubBackup).unwrap(), "hub_backup");

    let stats = phone.stats(light.clone()).unwrap();
    let costs: Vec<_> = stats
        .events
        .iter()
        .filter(|e| e.flow == Flow::HubBackup)
        .collect();
    assert_eq!(costs.len(), 1, "{:?}", stats.events);
    assert_eq!(
        (costs[0].id.as_str(), costs[0].way, costs[0].fee_msat),
        (line.id.as_str(), Way::Licash, line.fee_msat)
    );
}

#[test]
fn a_phone_counts_what_it_did_and_what_it_cost_and_replays_its_balance() {
    use licash_mobile::{Flow, Way};

    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = funded_by_move(&net, &light, "alice");
    // A payment in notes.
    let bob = net.wallet("bob", net.height());
    let code = bob.payment_code(Some(200_000)).unwrap();
    let paid = alice.pay(code.qr, None, None, None).unwrap();
    alice.resume().unwrap();

    let stats = alice.stats(light.clone()).unwrap();
    let of = |flow: Flow, way: Way| {
        stats
            .events
            .iter()
            .filter(|e| e.flow == flow && e.way == way)
            .collect::<Vec<_>>()
    };
    // The coin that came, once; its conversion into notes, apart.
    let came = of(Flow::Received, Way::Bitcoin);
    assert_eq!(came.len(), 1, "{:?}", stats.events);
    assert_eq!(
        (came[0].amount_msat, came[0].fee_msat, came[0].state),
        (3_000_000, 0, State::Done)
    );
    assert!(came[0].at.is_some());
    let moved = of(Flow::Moved, Way::Bitcoin);
    assert_eq!(moved.len(), 1, "{:?}", stats.events);
    let history = alice.history().unwrap();
    let line = history.iter().find(|a| a.kind == Kind::Moved).unwrap();
    assert_eq!(
        (moved[0].amount_msat, moved[0].fee_msat),
        (line.amount_msat, line.fee_msat)
    );
    assert_eq!(moved[0].hub_fee_msat, Some(line.fee_msat));

    // The payment in notes, the hub's fee on it.
    let sent = of(Flow::Sent, Way::Licash);
    assert_eq!(
        (sent.len(), sent[0].amount_msat),
        (1, 200_000),
        "{:?}",
        stats.events
    );
    assert_eq!(
        (sent[0].id.as_str(), sent[0].fee_msat),
        (paid.id.as_str(), 1_000)
    );

    // The refresh of the notes its hub knew the amounts of, its fee its own.
    let refreshed = of(Flow::Refreshed, Way::Licash);
    assert_eq!(refreshed.len(), 1, "{:?}", stats.events);
    assert_eq!(refreshed[0].fee_msat, 1_000);
    assert!(history
        .iter()
        .any(|a| a.kind == Kind::Refreshed && a.id == refreshed[0].id));

    // Fees add up to the history's.
    let total: u64 = stats.events.iter().map(|e| e.fee_msat).sum();
    let shown: u64 = history
        .iter()
        .filter(|a| a.state == State::Done)
        .map(|a| a.fee_msat)
        .sum();
    assert_eq!(total, shown, "{:?}", stats.events);

    // Replayed to now, the balance is what it is.
    let balance = alice.balance().unwrap();
    let now = i64::MAX;
    let [point] = &alice.balance_over(vec![now], light.clone()).unwrap()[..] else {
        panic!("one point");
    };
    assert_eq!(
        point.licash_msat,
        balance.notes_msat + balance.notes_pending_msat
    );
    assert_eq!(point.bitcoin_msat, balance.onchain * 1_000);
    assert_eq!(
        point.hubs.iter().map(|h| h.amount_msat).sum::<u64>(),
        point.licash_msat
    );
    // And before anything, nothing.
    let [before] = &alice.balance_over(vec![0], light.clone()).unwrap()[..] else {
        panic!("one point");
    };
    assert_eq!((before.licash_msat, before.bitcoin_msat), (0, 0));
}

#[test]
fn a_move_accepted_before_an_error_is_kept_and_rebroadcast_after_restart() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.text, 3_000, 1);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    light.accepted_error.store(true, Ordering::SeqCst);
    let failed = alice.move_to_licash(light.clone());
    assert!(
        matches!(failed, Err(LicashError::Unavailable { .. })),
        "{failed:?}"
    );
    let accepted = net.sent();
    assert_eq!(accepted.len(), 1);
    assert!(!accepted[0].input[0].witness.is_empty());
    assert_eq!(alice.balance().unwrap().moving, 3_000);
    assert_eq!(alice.balance().unwrap().onchain, 0);
    drop(alice);
    let alice = Wallet::open(net.dir("alice"), None).unwrap();
    light.accepted_error.store(false, Ordering::SeqCst);
    scan(&alice, &light);
    assert_eq!(net.sent(), accepted);
    net.confirm_sent();
    net.mine(1, Vec::new());
    resume_until_notes(&alice, &light);
    scan(&alice, &light);
    assert_eq!(alice.balance().unwrap().moving, 0);
    assert!(alice.balance().unwrap().notes_msat > 0);
}

#[test]
fn the_coin_held_back_for_a_forced_closes_fees_is_not_refused_when_named_for_a_move() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let mut coins = Vec::new();
    for (n, value) in [(1, 150_000), (2, 120_000)] {
        let payment = net.pay_silent(&code.text, value, n);
        coins.push(OutPoint::new(payment.compute_txid(), 0));
        net.mine(1, vec![payment]);
    }
    assert_eq!(scan(&alice, &light), (2, 270_000));
    contract_under(&net.dir("alice"), &net.url, "{}");
    assert_eq!(alice.balance().unwrap().fees, 120_000);
    // The user's choice is not refused for being it: the provider, which
    // takes 5,000 sat at most, is the one to refuse the coin of 120,000 sat,
    // and names it, not the largest.
    let refused = invalid(alice.move_coin_to_licash(light.clone(), coins[1].to_string(), None));
    assert!(
        refused.starts_with("a coin of 120000 sat: more than"),
        "{refused}"
    );
    assert!(net.sent().is_empty(), "{:?}", net.sent());
}

#[test]
fn a_phone_moves_the_one_coin_named_to_notes_not_the_largest_and_refuses_what_is_not_free() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", 0);
    let pay = |value: u64, n: u8| {
        let code = alice.bitcoin_code(None).unwrap();
        let payment = net.pay_silent(&code.text, value, n);
        let id = payment.compute_txid();
        net.mine(1, vec![payment]);
        OutPoint::new(id, 0)
    };
    let (big, aside, small) = (pay(50_000, 1), pay(30_000, 2), pay(3_000, 3));
    assert_eq!(scan(&alice, &light), (3, 83_000));
    opening_at(&net.dir("alice"), &net.url, aside);
    let one = |coin: &str| alice.move_coin_to_licash(light.clone(), coin.into(), None);

    // What is no free coin of the wallet is refused, nothing broadcast.
    assert_eq!(invalid(one("x")), "That is not a coin of this wallet.");
    let unknown = OutPoint::new(Txid::from_byte_array([9; 32]), 0);
    assert_eq!(
        invalid(one(&unknown.to_string())),
        "That coin is not in this wallet."
    );
    assert_eq!(
        invalid(one(&aside.to_string())),
        "That coin is set aside for a contract being opened."
    );
    assert!(net.sent().is_empty(), "{:?}", net.sent());

    // What it would cost is told where a provider takes it, none where none does.
    let fee = alice.move_coin_fee(light.clone(), small.to_string(), Some(net.url.clone()));
    assert!(fee.unwrap().is_some());
    let elsewhere = alice.move_coin_fee(
        light.clone(),
        small.to_string(),
        Some("http://other.test".into()),
    );
    assert_eq!(elsewhere.unwrap(), None);
    let refused = invalid(alice.move_coin_to_licash(
        light.clone(),
        small.to_string(),
        Some("http://other.test".into()),
    ));
    assert_eq!(refused, "Coins can't be moved to that hub now.");

    // The smallest, not the largest, is the one deposited, whole and alone.
    let moving = one(&small.to_string()).unwrap();
    assert_eq!((moving.kind, moving.state), (Kind::Moved, State::Pending));
    let sent = net.sent();
    assert_eq!((sent.len(), sent[0].input.len()), (1, 1));
    assert_eq!(sent[0].input[0].previous_output, small);
    let moved = moving.amount_msat / 1_000;
    assert_eq!(3_000 - moved - 201, 2 * sent[0].vsize() as u64);
    let others = alice.sendable_coins().unwrap();
    assert_eq!(
        others.iter().map(|c| c.coin.clone()).collect::<Vec<_>>(),
        [big.to_string()]
    );

    // Being moved, it is no more to move.
    assert_eq!(
        invalid(one(&small.to_string())),
        "That coin is already being spent."
    );
}

#[test]
fn a_move_whose_payment_is_in_a_block_is_moving_until_its_notes_arrive() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    net.mine(1, vec![net.pay_silent(&code.text, 3_000, 1)]);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    let moving = alice.move_to_licash(light.clone()).unwrap();

    // Its payment in a block, seen spent before its provider made the notes:
    // neither the wallet's coins nor its notes, moving still.
    net.confirm_sent();
    assert_eq!(scan(&alice, &light).1, 0);
    let confirmed = Balance {
        moving: moving.amount_msat / 1_000,
        ..Balance::default()
    };
    assert_eq!(alice.balance().unwrap(), confirmed);

    // Its notes received: counted once, as notes.
    net.mine(1, Vec::new());
    resume_until_notes(&alice, &light);
    // Issued in public, they are refreshed for the hub's fee as they come.
    let held = Balance {
        notes_msat: moving.amount_msat - 1_000,
        ..Balance::default()
    };
    assert_eq!(alice.balance().unwrap(), held);
}

#[test]
fn a_phone_shows_what_a_move_cost_and_how_deep_its_payment_is() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let url = alice.hubs().unwrap()[0].url.clone();
    let code = alice.bitcoin_code(None).unwrap();
    net.mine(2, Vec::new());
    let paying = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![paying.clone()]);
    let paid_in = net.height();
    net.mine(1, Vec::new());
    scan(&alice, &light);
    let id = OutPoint::new(paying.compute_txid(), 0).to_string();
    let found = Onchain {
        txid: paying.compute_txid().to_string(),
        fee: None,
        height: Some(paid_in),
        confirmations: 2,
    };
    let coin = Details::Coin {
        tx: found.clone(),
        vout: 0,
        change: false,
        moving: None,
        sent_by: None,
        contract: false,
    };
    assert_eq!(alice.details(Kind::Onchain, id.clone()).unwrap(), coin);

    // Moved: the provider's fee and the miners', and its payment in no block.
    let moving = alice.move_to_licash(light.clone()).unwrap();
    let sent = net.sent().remove(0);
    let txid = sent.compute_txid().to_string();
    let coin = Details::Coin {
        tx: found,
        vout: 0,
        change: false,
        moving: Some(txid.clone()),
        sent_by: None,
        contract: false,
    };
    assert_eq!(alice.details(Kind::Onchain, id).unwrap(), coin);
    let paid = |confirmations, height| Onchain {
        txid: txid.clone(),
        fee: Some(3_000 - moving.amount_msat / 1_000 - 201),
        height,
        confirmations,
    };
    let moved = |payment| match alice.details(Kind::Moved, moving.id.clone()).unwrap() {
        Details::Moved {
            hub,
            hash,
            provider: shown_provider,
            pays,
            address,
            payment: shown,
            depth,
            fund_by,
            timeout,
            refund,
            came_back,
            refund_blocks,
            waiting,
        } => {
            assert_eq!((hub, hash), (url.clone(), moving.id.clone()));
            assert_eq!(shown_provider, Some(provider.url.clone()));
            assert_eq!(pays, Some(moving.amount_msat / 1_000 + 201));
            let address: bitcoin::Address<bitcoin::address::NetworkUnchecked> =
                address.unwrap().parse().unwrap();
            let script = address.assume_checked().script_pubkey();
            assert_eq!(script, sent.output[0].script_pubkey);
            assert_eq!(depth, None);
            assert!(fund_by.unwrap() < timeout.unwrap());
            assert_eq!((refund, came_back, refund_blocks), (None, None, None));
            assert!(!waiting);
            assert_eq!(shown, Some(payment));
        }
        other => panic!("{other:?}"),
    };
    moved(paid(0, None));

    // In a block once the phone looked in it, deeper with each block.
    net.confirm_sent();
    let confirmed = net.height();
    moved(paid(0, None));
    scan(&alice, &light);
    moved(paid(1, Some(confirmed)));
    net.mine(1, Vec::new());
    scan(&alice, &light);
    moved(paid(2, Some(confirmed)));
    resume_until_notes(&alice, &light);
    let history = alice.history().unwrap();
    let line = history.iter().find(|a| a.kind == Kind::Moved).unwrap();
    assert_eq!(line.state, State::Done);
    moved(paid(2, Some(confirmed)));

    let none = invalid(alice.details(Kind::Moved, "00".repeat(32)));
    assert!(none.contains("nothing in the history"), "{none}");
    assert!(invalid(alice.details(Kind::Onchain, "no".into())).contains("nothing"));
    assert!(invalid(alice.details(Kind::Sent, "no".into())).contains("nothing"));
}

#[test]
fn a_phone_paid_on_bitcoin_moves_it_to_notes_and_pays_in_them() {
    let lines = Arc::new(Lines::default());
    set_logger(lines.clone(), "info".into());
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let bob = net.wallet("bob", net.height());
    let hubs = alice.hubs().unwrap();
    assert_eq!(hubs.len(), 1);
    assert_eq!(hubs[0].fee_base_msat, 1_000);
    assert!(hubs[0].silent && hubs[0].mailbox);

    // Paid at the silent payment address in her code on Bitcoin: found in
    // the one block whose filter matches, and shown first in her history.
    // Her code in notes says nothing of Bitcoin, nor her code on Bitcoin
    // of notes.
    let in_notes = alice.payment_code(None).unwrap();
    assert!(
        in_notes.qr.starts_with("LICASH:TLICASH1Q"),
        "{}",
        in_notes.qr
    );
    assert_eq!((&in_notes.address, &in_notes.silent), (&None, &None));
    let code = alice.bitcoin_code(None).unwrap();
    assert!(code.qr.starts_with("BITCOIN:BCRT1P"), "{}", code.qr);
    assert!(code.qr.contains("?SP=TSP1Q"), "{}", code.qr);
    assert!(!code.qr.contains("LICASH"), "{}", code.qr);
    // The silent payment address on its own, as in the code.
    let silent = code.silent.clone().expect("a silent payment address");
    assert!(silent.starts_with("tsp1q"), "{silent}");
    assert!(code.text.contains(&format!("sp={silent}")), "{}", code.text);
    net.mine(2, Vec::new());
    let payment = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![payment]);
    net.mine(2, Vec::new());
    assert_eq!(scan(&alice, &light), (1, 3_000));
    assert_eq!(light.fetched(), [6]);
    let onchain = Balance {
        onchain: 3_000,
        ..Balance::default()
    };
    assert_eq!(alice.balance().unwrap(), onchain);
    let history = alice.history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(
        (history[0].kind, history[0].amount_msat),
        (Kind::Onchain, 3_000_000)
    );
    // Nothing new: nothing fetched.
    assert_eq!(scan(&alice, &light), (0, 0));
    assert_eq!(light.fetched(), [0; 0]);

    // Moved to notes: all of it but the provider's fee and the miners' and
    // the transaction's, under way until the deposit confirms at depth.
    let moving = alice.move_to_licash(light.clone()).unwrap();
    assert_eq!((moving.kind, moving.state), (Kind::Moved, State::Pending));
    assert_eq!(moving.fee_msat, 201_000);
    let sent = net.sent();
    assert_eq!(
        (sent.len(), sent[0].input.len(), sent[0].output.len()),
        (1, 1, 1)
    );
    let moved = moving.amount_msat / 1_000;
    assert_eq!(moving.amount_msat % 1_000, 0);
    assert_eq!(sent[0].output[0].value.to_sat(), moved + 201);
    let fee = 3_000 - moved - 201;
    assert_eq!(fee, 2 * sent[0].vsize() as u64);
    let moving_balance = Balance {
        moving: 3_000,
        ..Balance::default()
    };
    assert_eq!(alice.balance().unwrap(), moving_balance);
    net.confirm_sent();
    net.mine(1, Vec::new());
    resume_until_notes(&alice, &light);
    assert_eq!(scan(&alice, &light), (0, 0));
    // Issued in public, they are refreshed for the hub's fee as they come.
    let held = Balance {
        notes_msat: moving.amount_msat - 1_000,
        ..Balance::default()
    };
    assert_eq!(alice.balance().unwrap(), held);
    let history = alice.history().unwrap();
    assert_eq!(history.len(), 2, "{history:#?}");
    let kinds: Vec<_> = history.iter().map(|a| (a.kind, a.state)).collect();
    assert!(kinds.contains(&(Kind::Moved, State::Done)), "{kinds:?}");
    assert!(kinds.contains(&(Kind::Refreshed, State::Done)), "{kinds:?}");
    let logged = lines.0.lock().unwrap().clone();
    assert!(
        logged
            .iter()
            .any(|(level, line)| level == "INFO" && line.contains("moving to notes")),
        "{logged:?}"
    );

    // More than she holds: what is needed and held.
    let held = notes(&alice);
    let open = bob.payment_code(None).unwrap();
    match alice.pay(open.text, Some(held + 1), None, None) {
        Err(LicashError::Insufficient {
            needed_msat,
            available_msat,
        }) => {
            // The msat over and the hub's 1 sat on it.
            assert_eq!((needed_msat, available_msat), (held + 1_001, held));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(notes(&alice), held);

    // Bob asks for 500 with a code naming his mailbox: she pays it there.
    let asked = bob.payment_code(Some(500_000)).unwrap();
    let scanned = alice.scanned(asked.qr.clone()).unwrap();
    let wanted = Scanned::Code {
        amount_msat: Some(500_000),
        notes: true,
        reference: None,
        memo: None,
    };
    assert_eq!(scanned, wanted);
    let paid = alice.pay(asked.qr, None, None, None).unwrap();
    assert!(paid.delivered, "{paid:?}");
    assert_eq!((paid.amount_msat, &paid.hub), (500_000, &hubs[0].url));
    assert_eq!((paid.handover, paid.undelivered), (None, None));
    assert_eq!(notes(&alice), moving.amount_msat - 502_000);
    let got = bob.collect().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].kind, got[0].amount_msat), (Kind::Received, 500_000));
    // Each payment is taken once.
    assert!(bob.collect().unwrap().is_empty());
    assert_eq!(notes(&bob), 500_000);
    let history = alice.history().unwrap();
    let sent = Activity {
        id: paid.id.clone(),
        kind: Kind::Sent,
        state: State::Done,
        amount_msat: 500_000,
        fee_msat: 1_000,
        detail: hubs[0].url.clone(),
        at: history[0].at,
        memo: None,
        from: None,
        code: None,
        to: None,
    };
    assert_eq!(history[0], sent);
    // That hub keeps no payments, so no note with one: refused, nothing
    // paid, to pay without it if the user chooses.
    let refused = alice.pay(
        bob.payment_code(Some(5_000)).unwrap().qr,
        None,
        Some("hi".into()),
        None,
    );
    assert!(
        matches!(&refused, Err(LicashError::NoteUnkept { hub }) if *hub == hubs[0].url),
        "{refused:?}"
    );
    assert_eq!(notes(&alice), moving.amount_msat - 502_000);

    // The mailbox's relay down: a payment to hand over, which Bob takes
    // once, and someone else not at all.
    net.relay.as_ref().unwrap().shutdown();
    let code = bob.payment_code(None).unwrap();
    let paid = alice.pay(code.text, Some(100_000), None, None).unwrap();
    assert!(!paid.delivered && paid.undelivered.is_some(), "{paid:?}");
    let handover = paid.handover.unwrap();
    assert_eq!(bob.scanned(handover.clone()).unwrap(), Scanned::Payment);
    let carol = Wallet::create(net.dir("carol"), Network::Regtest, 0, None).unwrap();
    let unknown = carol.receive(handover.clone(), false);
    assert!(
        matches!(&unknown, Err(LicashError::UnknownHub { url }) if *url == hubs[0].url),
        "{unknown:?}"
    );
    let refused = invalid(carol.receive(handover.clone(), true));
    assert!(refused.contains("pays this wallet nothing"), "{refused}");
    assert_eq!(carol.hubs().unwrap().len(), 1);
    let received = bob.receive(handover.clone(), false).unwrap();
    assert_eq!(
        (received.kind, received.amount_msat),
        (Kind::Received, 100_000)
    );
    assert!(invalid(bob.receive(handover, false)).contains("received already"));
    assert_eq!(notes(&bob), 600_000);
    assert_eq!(notes(&alice), moving.amount_msat - 603_000);
}

/// A move to notes is paid at the rate the chain's last blocks paid, 2
/// sat/vB at least: its quote, asked within the same block, the same.
#[test]
fn a_phone_pays_a_move_at_the_rate_its_last_blocks_paid_as_quoted() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let coin = pay_coin(&net, &alice, 3_000, 1).to_string();
    net.mine_at_rate(6, 10, &to);
    assert_eq!(scan(&alice, &light), (1, 3_000));
    let quoted = alice.move_coin_fee(light.clone(), coin.clone(), None);
    let quoted = quoted.unwrap().expect("a provider takes it");
    let moving = alice
        .move_coin_to_licash(light.clone(), coin, None)
        .unwrap();
    assert_eq!(quoted, 3_000 - moving.amount_msat / 1_000);
    let sent = net.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let fee = 3_000 - sent[0].output.iter().map(|o| o.value.to_sat()).sum::<u64>();
    let at_six = (6 * sent[0].weight().to_wu()).div_ceil(4);
    assert!(fee >= at_six && fee <= at_six + 6, "{fee} of {at_six}");
}

/// A refund made with no one asked pays the least of what the chain's last
/// blocks paid: it has no deadline. A twentieth of its coin at most, lest
/// a spike, or blocks paying more than they look to, eat it.
#[test]
fn a_phone_refunds_at_the_least_its_last_blocks_paid_and_a_twentieth_of_its_coin_at_most() {
    for (value, capped) in [(20_000, false), (3_000, true)] {
        let net = Net::new(true);
        let light = Light::new(&net);
        let provider = Depositing::holding(&net, value);
        provider.announce(&net);
        let alice = net.wallet("alice", net.height());
        let (funding, pays, timeout, _) = moved_unclaimed_of(&net, &light, &alice, value);
        let to = net.wallet("bob", 0).bitcoin_address().unwrap();
        while net.height() < timeout - 3 {
            net.mine(1, Vec::new());
        }
        for (n, rate) in [(10, 8), (11, 3), (12, 5)] {
            net.mine_at_rate(rate, n, &to);
        }
        scan(&alice, &light);
        let refunded = spending(&net, funding);
        assert_eq!(refunded.len(), 1, "{refunded:?}");
        let fee = pays - refunded[0].output[0].value.to_sat();
        let at_three = (3 * refunded[0].weight().to_wu()).div_ceil(4);
        match capped {
            false => assert_eq!(fee, at_three),
            true => assert!(fee <= pays / 20 && fee < at_three, "{fee} of {pays}"),
        }
    }
}

/// A refund in no block yet, fees risen, is sped up at the fee its quote
/// shows: whichever of the two a block holds is the deposit's refund, and
/// on its way no more.
#[test]
fn a_phone_speeds_up_a_refund_at_the_fee_shown_and_takes_whichever_confirms() {
    for latest_mined in [true, false] {
        let net = Net::new(true);
        let light = Light::new(&net);
        let provider = Depositing::holding(&net, 20_000);
        provider.announce(&net);
        let alice = net.wallet("alice", net.height());
        let (funding, pays, timeout, hash) = moved_unclaimed_of(&net, &light, &alice, 20_000);
        while net.height() < timeout {
            net.mine(1, Vec::new());
        }
        scan(&alice, &light);
        let first = spending(&net, funding);
        assert_eq!(first.len(), 1, "{first:?}");
        let first = first[0].clone();
        let paid_fee = pays - first.output[0].value.to_sat();
        let deposit_line = |wallet: &Wallet| {
            let history = wallet.history().unwrap();
            history.into_iter().find(|a| a.id == hash).unwrap()
        };
        assert!(deposit_line(&alice).detail.contains("on its way"));

        let to = net.wallet("bob", 0).bitcoin_address().unwrap();
        net.mine_at_rate(20, 10, &to);
        let faster = alice.speed_up_quote(light.clone(), hash.clone()).unwrap();
        assert_eq!(faster.paid_fee, paid_fee);
        assert_eq!(faster.amount + faster.fee, pays);
        assert!((faster.fee_rate - 20.0).abs() < 0.1, "{faster:?}");
        assert_eq!(spending(&net, funding).len(), 1);
        let sped = alice
            .speed_up(light.clone(), hash.clone(), faster.fee_rate)
            .unwrap();
        let both = spending(&net, funding);
        assert_eq!(both.len(), 2, "{both:?}");
        let new = both
            .iter()
            .find(|t| t.compute_txid().to_string() == sped.txid);
        let new = new.unwrap().clone();
        assert_eq!(new.output[0].value.to_sat(), faster.amount);
        assert_eq!(new.output[0].script_pubkey, first.output[0].script_pubkey);
        let line = deposit_line(&alice);
        assert!(line.detail.contains(&sped.txid), "{}", line.detail);

        let mined = if latest_mined { new } else { first };
        net.mine(1, vec![mined.clone()]);
        scan(&alice, &light);
        scan(&alice, &light);
        let line = deposit_line(&alice);
        assert!(!line.detail.contains("on its way"), "{}", line.detail);
        let txid = mined.compute_txid().to_string();
        let history = alice.history().unwrap();
        let back = history.iter().find(|a| a.id == format!("{txid}:0"));
        assert!(back.is_some_and(|a| a.memo.is_some()), "{history:?}");
        let done = alice.speed_up_quote(light.clone(), hash.clone());
        assert!(invalid(done).contains("confirmed"));
    }
}

#[test]
fn a_phone_hands_its_refund_on_long_after_its_timeout() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let (funding, _, timeout, _) = moved_unclaimed(&net, &light, &alice);
    while net.height() < timeout {
        net.mine(1, Vec::new());
    }
    // Made, but its broadcasts fail for over two weeks.
    light.failing.store(true, Ordering::SeqCst);
    scan(&alice, &light);
    assert!(spending(&net, funding).is_empty());
    net.mine(2_016 + 144, Vec::new());
    scan(&alice, &light);
    // Working again: handed on a day after the last try.
    light.failing.store(false, Ordering::SeqCst);
    net.mine(143, Vec::new());
    scan(&alice, &light);
    assert!(spending(&net, funding).is_empty());
    net.mine(1, Vec::new());
    scan(&alice, &light);
    let refunded = spending(&net, funding);
    assert_eq!(refunded.len(), 1, "{refunded:?}");
    net.confirm_sent();
    scan(&alice, &light);
    let value = refunded[0].output[0].value.to_sat();
    assert_eq!(alice.balance().unwrap().onchain, value);
}

#[test]
fn a_phone_takes_back_the_coins_of_a_move_whose_notes_it_never_claimed() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let code = alice.bitcoin_code(None).unwrap();
    net.mine(2, Vec::new());
    let payment = net.pay_silent(&code.qr, 3_000, 1);
    net.mine(1, vec![payment]);
    net.mine(2, Vec::new());
    assert_eq!(scan(&alice, &light), (1, 3_000));

    // Moved, paid and confirmed at depth, the phone asleep: its provider
    // is never told, and locks nothing. The deposit is canceled all the
    // same, as the wallet does when it finds its notes can no more be
    // claimed (their lock refunded, say), its payment named.
    let moving = alice.move_to_licash(light.clone()).unwrap();
    let sent = net.sent();
    let funding = OutPoint::new(sent[0].compute_txid(), 0);
    let pays = moving.amount_msat / 1_000 + 201;
    assert_eq!(sent[0].output[0].value.to_sat(), pays);
    let timeout = match alice.details(Kind::Moved, moving.id.clone()).unwrap() {
        Details::Moved { timeout, .. } => timeout.unwrap(),
        other => panic!("{other:?}"),
    };
    net.confirm_sent();
    let paid_at = net.height();
    net.mine(10, Vec::new());
    follow();
    let file = std::path::Path::new(&net.dir("alice")).join("wallet.sqlite");
    let db = rusqlite::Connection::open(file).unwrap();
    db.execute(
        "INSERT INTO deposit_fundings (hash, txid, vout, height)
         SELECT hash, ?1, ?2, ?3 FROM deposits",
        rusqlite::params![funding.txid.to_byte_array(), funding.vout, paid_at],
    )
    .unwrap();
    db.execute("UPDATE deposits SET canceled = 'its lock was refunded'", [])
        .unwrap();
    drop(db);
    alice.resume().unwrap();
    assert_eq!(alice.balance().unwrap().notes_msat, 0);
    let line = alice
        .history()
        .unwrap()
        .into_iter()
        .find(|a| a.id == moving.id);
    let line = line.unwrap();
    assert_eq!(line.state, State::Failed);
    assert!(line.detail.starts_with("refund due: "), "{}", line.detail);
    let refunds = |net: &Net| -> Vec<Transaction> {
        let sent = net.sent().into_iter();
        let spending = sent.filter(|t| t.input.iter().any(|i| i.previous_output == funding));
        spending.collect()
    };

    // Not before its timeout.
    while net.height() + 1 < timeout {
        net.mine(1, Vec::new());
    }
    scan(&alice, &light);
    assert!(refunds(&net).is_empty());

    // From it on, taken back by itself, to an address of its own: found
    // once confirmed, and shown with the move.
    net.mine(1, Vec::new());
    assert!(net.height() >= timeout);
    scan(&alice, &light);
    let refunded = refunds(&net);
    assert_eq!(refunded.len(), 1, "{refunded:?}");
    let refund = &refunded[0];
    assert_eq!(refund.output.len(), 1);
    let fee = pays - refund.output[0].value.to_sat();
    assert!(fee > 0 && fee <= 2 * refund.vsize() as u64 + 2, "{fee}");
    let txid = refund.compute_txid().to_string();
    match alice.details(Kind::Moved, moving.id.clone()).unwrap() {
        Details::Moved { refund, .. } => assert_eq!(refund, Some(txid.clone())),
        other => panic!("{other:?}"),
    }
    // Handed the network again until found in a block.
    net.confirm_sent();
    assert_eq!(scan(&alice, &light), (1, refund.output[0].value.to_sat()));
    scan(&alice, &light);
    assert!(refunds(&net).is_empty());
}

#[test]
fn a_phone_takes_back_the_coins_of_a_move_its_provider_never_locked_to_it_as_far_as_it_knows() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let (funding, pays, timeout, id) = moved_unclaimed(&net, &light, &alice);
    // Moving, paid in a block: no longer her coin, not yet her notes.
    scan(&alice, &light);
    let balance = alice.balance().unwrap();
    assert_eq!((balance.onchain, balance.notes_msat), (0, 0));
    assert_eq!(balance.moving, pays - 201);

    // Still open as far as she knows, no lock to her ever seen: not
    // before its timeout, then taken back all the same.
    while net.height() + 1 < timeout {
        net.mine(1, Vec::new());
    }
    scan(&alice, &light);
    assert!(spending(&net, funding).is_empty());
    net.mine(1, Vec::new());
    scan(&alice, &light);
    let refunded = spending(&net, funding);
    assert_eq!(refunded.len(), 1, "{refunded:?}");
    let txid = refunded[0].compute_txid().to_string();
    let detail = |alice: &Wallet| {
        let history = alice.history().unwrap();
        let moved = history.into_iter().find(|a| a.id == id).unwrap();
        (moved.state, moved.detail)
    };
    // On its way until found in a block.
    let on_its_way = format!("refund {txid} on its way");
    assert_eq!(detail(&alice), (State::Failed, on_its_way));
    net.confirm_sent();
    let value = refunded[0].output[0].value.to_sat();
    assert_eq!(scan(&alice, &light), (1, value));
    let refunded_in = format!("refunded in {txid}");
    assert_eq!(detail(&alice), (State::Failed, refunded_in));
    assert_eq!(alice.balance().unwrap().onchain, value);
    // The move says what came back, and no longer waits for it.
    match alice.details(Kind::Moved, id).unwrap() {
        Details::Moved {
            refund,
            came_back,
            refund_blocks,
            ..
        } => assert_eq!(
            (refund, came_back, refund_blocks),
            (Some(txid.clone()), Some(value), None)
        ),
        other => panic!("{other:?}"),
    }
    // The coin that came back says so.
    let history = alice.history().unwrap();
    let coin = history
        .iter()
        .find(|a| a.id == format!("{txid}:0"))
        .unwrap();
    assert_eq!(coin.memo.as_deref(), Some(licash_mobile::MOVE_REFUND_MEMO));
}

#[test]
fn a_phone_takes_back_only_a_deposit_payment_its_hub_names_that_a_block_shows() {
    let net = Net::new(true);
    let light = Light::new(&net);
    let provider = Depositing::start(&net);
    provider.announce(&net);
    let alice = net.wallet("alice", net.height());
    let (funding, _, timeout, _) = moved_unclaimed(&net, &light, &alice);
    while net.height() < timeout {
        net.mine(1, Vec::new());
    }
    // Its own payment forgotten, which its hub names, as it would after a
    // restore: first another output of it.
    let paid_at = (0..=net.height())
        .find(|&h| {
            let block = light.block(light.hash(h).unwrap()).unwrap();
            let block: Block = deserialize(&block).unwrap();
            block
                .txdata
                .iter()
                .any(|t| t.compute_txid() == funding.txid)
        })
        .unwrap();
    let db = rusqlite::Connection::open(format!("{}/wallet.sqlite", net.dir("alice"))).unwrap();
    db.execute("DELETE FROM silent_spends", []).unwrap();
    let named = |vout: u32| {
        db.execute("DELETE FROM deposit_fundings", []).unwrap();
        db.execute(
            "INSERT INTO deposit_fundings (hash, txid, vout, height)
             SELECT hash, ?1, ?2, ?3 FROM deposits",
            rusqlite::params![funding.txid.to_byte_array(), vout, paid_at],
        )
        .unwrap();
    };
    named(funding.vout + 1);
    scan(&alice, &light);
    let wrong = OutPoint::new(funding.txid, funding.vout + 1);
    assert!(spending(&net, wrong).is_empty());
    assert!(spending(&net, funding).is_empty());
    // Named right, at its next look.
    named(funding.vout);
    net.mine(6, Vec::new());
    scan(&alice, &light);
    assert_eq!(spending(&net, funding).len(), 1);
}

/// The output script an address on regtest pays.
fn script_of(address: &str) -> ScriptBuf {
    let address: bitcoin::Address<bitcoin::address::NetworkUnchecked> = address.parse().unwrap();
    address.assume_checked().script_pubkey()
}

/// Make `coin` the deposit of a contract being opened in the wallet's
/// directory `dir`.
fn opening_at(dir: &str, hub: &str, coin: OutPoint) {
    contract_under(dir, hub, "{}");
    let file = std::path::Path::new(dir).join("wallet.sqlite");
    let db = rusqlite::Connection::open(file).unwrap();
    let phase = "UPDATE contracts SET deposit = ?1, phase = 0, fate = NULL";
    db.execute(phase, [serialize(&coin)]).unwrap();
}

#[test]
fn the_coin_a_contract_being_opened_will_deposit_is_onchain_but_not_sendable() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let mut coins = Vec::new();
    for (n, value) in [(1, 50_000), (2, 30_000)] {
        let code = alice.bitcoin_code(None).unwrap();
        let payment = net.pay_silent(&code.text, value, n);
        let id = payment.compute_txid();
        net.mine(1, vec![payment]);
        coins.push(OutPoint::new(id, 0));
    }
    assert_eq!(scan(&alice, &light), (2, 80_000));
    let held = alice.balance().unwrap();
    assert_eq!((held.onchain, held.opening_coins), (80_000, 0));

    // Counted onchain still, but told apart: the coins list lacks it.
    opening_at(&net.dir("alice"), &net.url, coins[1]);
    let held = alice.balance().unwrap();
    assert_eq!((held.onchain, held.opening_coins), (80_000, 30_000));
    let listed: Vec<u64> = alice
        .sendable_coins()
        .unwrap()
        .iter()
        .map(|c| c.value)
        .collect();
    assert_eq!(listed, [50_000]);
}

#[test]
fn a_phone_sends_one_coin_whole_to_an_address_or_a_silent_payment_address_asking_no_hub() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let bob = net.wallet("bob", 0);
    assert!(alice.sendable_coins().unwrap().is_empty());
    let pay = |value: u64, n: u8| {
        let code = alice.bitcoin_code(None).unwrap();
        let payment = net.pay_silent(&code.text, value, n);
        let id = payment.compute_txid();
        net.mine(1, vec![payment]);
        OutPoint::new(id, 0)
    };
    let (big, aside, middle, dust) = (pay(50_000, 1), pay(30_000, 2), pay(20_000, 3), pay(400, 4));
    assert_eq!(scan(&alice, &light), (4, 100_400));

    // Largest first, but the coin a contract being opened will deposit.
    let listed = |wallet: &Wallet| -> Vec<(String, u64)> {
        let coins = wallet.sendable_coins().unwrap();
        coins.into_iter().map(|c| (c.coin, c.value)).collect()
    };
    let all = |coins: &[(OutPoint, u64)]| -> Vec<(String, u64)> {
        coins.iter().map(|(c, v)| (c.to_string(), *v)).collect()
    };
    let coins = [
        (big, 50_000),
        (aside, 30_000),
        (middle, 20_000),
        (dust, 400),
    ];
    assert_eq!(listed(&alice), all(&coins));
    opening_at(&net.dir("alice"), &net.url, aside);
    assert_eq!(listed(&alice), all(&[coins[0], coins[2], coins[3]]));
    let one = |coin: OutPoint, to: &str| {
        alice.coin_send_quote(light.clone(), coin.to_string(), to.into())
    };
    let address = bob.bitcoin_address().unwrap();
    assert!(invalid(one(aside, &address)).contains("set aside for a contract"));

    // What is refused, in sentences for the person.
    let mainnet = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
    assert_eq!(
        invalid(one(big, mainnet)),
        "That address is of another network."
    );
    assert_eq!(
        invalid(one(big, "garbage")),
        "That is not a Bitcoin address."
    );
    let licash = bob.payment_code(None).unwrap().text;
    assert_eq!(invalid(one(big, &licash)), "That is not a Bitcoin address.");
    let unknown = OutPoint::new(Txid::from_byte_array([9; 32]), 0);
    assert!(invalid(one(unknown, &address)).contains("not in this wallet"));
    assert!(
        invalid(alice.coin_send_quote(light.clone(), "x".into(), address.clone()))
            .contains("not a coin")
    );
    assert_eq!(
        invalid(one(dust, &address)),
        "This coin is too small to send after the fee."
    );

    // The quote of a whole coin: all of it but the fee, no change.
    let quote = one(big, &address).unwrap();
    assert_eq!(quote.to, address);
    assert!(quote.fee > 0 && quote.fee_rate >= 1.0, "{quote:?}");
    assert_eq!(quote.pays + quote.fee, 50_000);
    // A BIP21 URI naming it quotes the same, its amount not asked.
    let uri = format!("bitcoin:{address}?amount=0.0001");
    assert_eq!(one(big, &uri).unwrap(), quote);
    // Quoting reserves nothing.
    assert_eq!(listed(&alice).len(), 3);
    assert!(net.sent().is_empty());

    // Sent at the rate shown: one input, one output, the fee the quote's.
    let sent = alice
        .send_coin(light.clone(), big.to_string(), uri, quote.fee_rate)
        .unwrap();
    assert!(sent.sent);
    let txs = net.sent();
    assert_eq!(txs.len(), 1);
    assert_eq!(txs[0].compute_txid().to_string(), sent.txid);
    let inputs: Vec<OutPoint> = txs[0].input.iter().map(|i| i.previous_output).collect();
    assert_eq!(inputs, [big]);
    assert_eq!(txs[0].output.len(), 1);
    assert_eq!(txs[0].output[0].value.to_sat(), quote.pays);
    assert_eq!(txs[0].output[0].script_pubkey, script_of(&address));
    // Reserved: no longer offered, nor sent again.
    assert_eq!(listed(&alice), all(&[coins[2], coins[3]]));
    let again = alice.send_coin(
        light.clone(),
        big.to_string(),
        address.clone(),
        quote.fee_rate,
    );
    assert!(invalid(again).contains("already being spent"));
    assert!(invalid(one(big, &address)).contains("already being spent"));
    assert_eq!(net.sent().len(), 1);
    // The fee is the person's to see: no other rate is sent at.
    let cheap = alice.send_coin(light.clone(), middle.to_string(), address.clone(), 0.5);
    assert!(invalid(cheap).contains("fee rate"));
    let dear = alice.send_coin(light.clone(), middle.to_string(), address.clone(), 5_000.0);
    assert!(invalid(dear).contains("fee rate"));
    assert_eq!(net.sent().len(), 1);

    // A silent payment address, through the code naming it with an address.
    let code = bob.bitcoin_code(None).unwrap();
    let quote = one(middle, &code.text).unwrap();
    assert!(
        quote.to.contains("sp1") && !quote.to.contains(':'),
        "{quote:?}"
    );
    assert_eq!(quote.pays + quote.fee, 20_000);
    let sent = alice
        .send_coin(light.clone(), middle.to_string(), code.text, quote.fee_rate)
        .unwrap();
    let txs = net.sent();
    let tx = txs
        .iter()
        .find(|t| t.compute_txid().to_string() == sent.txid);
    let tx = tx.expect("broadcast");
    assert_eq!((tx.input.len(), tx.output.len()), (1, 1));
    assert_eq!(tx.output[0].value.to_sat(), quote.pays);
    assert!(tx.output[0].script_pubkey.is_p2tr());
    assert_ne!(
        tx.output[0].script_pubkey,
        script_of(&code.address.unwrap())
    );
    assert_eq!(listed(&alice), all(&[coins[3]]));
}

/// A send in no block yet, fees risen, is sped up at the fee its quote
/// shows, its payee given the rise less: one line of the history, of the
/// latest, then of whichever of the two a block holds.
#[test]
fn a_phone_speeds_up_a_send_at_the_fee_shown_and_keeps_one_line_whichever_confirms() {
    for latest_mined in [true, false] {
        let net = Net::new(false);
        let light = Light::new(&net);
        let alice = net.wallet("alice", 0);
        let to = net.wallet("bob", 0).bitcoin_address().unwrap();
        let coin = pay_coin(&net, &alice, 50_000, 1);
        assert_eq!(scan(&alice, &light), (1, 50_000));
        let quote = alice
            .coin_send_quote(light.clone(), coin.to_string(), to.clone())
            .unwrap();
        let sent = alice
            .send_coin(light.clone(), coin.to_string(), to.clone(), quote.fee_rate)
            .unwrap();
        let sends = |wallet: &Wallet| -> Vec<Activity> {
            let history = wallet.history().unwrap().into_iter();
            history.filter(|a| a.kind == Kind::SentOnchain).collect()
        };

        net.mine_at_rate(20, 10, &to);
        let faster = alice
            .speed_up_quote(light.clone(), sent.txid.clone())
            .unwrap();
        assert_eq!(faster.paid_fee, quote.fee);
        assert_eq!(faster.amount + faster.fee, 50_000);
        assert!((faster.fee_rate - 20.0).abs() < 0.1, "{faster:?}");
        assert!(faster.fee > quote.fee * 15, "{quote:?} {faster:?}");
        // Quoting keeps nothing.
        assert_eq!(spending(&net, coin).len(), 1);
        assert_eq!(sends(&alice)[0].id, sent.txid);

        let sped = alice
            .speed_up(light.clone(), sent.txid.clone(), faster.fee_rate)
            .unwrap();
        assert!(sped.sent);
        let both = spending(&net, coin);
        assert_eq!(both.len(), 2, "{both:?}");
        let by = |txid: &str| both.iter().find(|t| t.compute_txid().to_string() == txid);
        let (old, new) = (by(&sent.txid).unwrap(), by(&sped.txid).unwrap());
        assert_eq!(new.output.len(), 1);
        assert_eq!(new.output[0].value.to_sat(), faster.amount);
        assert_eq!(new.output[0].script_pubkey, old.output[0].script_pubkey);
        // The one it took the place of is sped up no more.
        let stale = alice.speed_up_quote(light.clone(), sent.txid.clone());
        assert!(invalid(stale).contains("latest"));
        // One line, of the latest; the coin sent, not moving to notes.
        let lines = sends(&alice);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!((lines[0].state, &lines[0].id), (State::Pending, &sped.txid));
        assert_eq!(
            (lines[0].amount_msat, lines[0].fee_msat),
            (faster.amount * 1_000, faster.fee * 1_000)
        );
        assert_eq!(alice.balance().unwrap(), Balance::default());

        let mined = if latest_mined { new } else { old };
        net.mine(1, vec![mined.clone()]);
        scan(&alice, &light);
        let lines = sends(&alice);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let txid = mined.compute_txid().to_string();
        assert_eq!((lines[0].state, &lines[0].id), (State::Done, &txid));
        assert_eq!(alice.balance().unwrap(), Balance::default());
        let done = alice.speed_up_quote(light.clone(), txid);
        assert!(invalid(done).contains("confirmed"));
    }
}

/// A coin paid to `alice`, in a block of its own: its outpoint.
fn pay_coin(net: &Net, alice: &Wallet, value: u64, n: u8) -> OutPoint {
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.text, value, n);
    let coin = OutPoint::new(payment.compute_txid(), 0);
    net.mine(1, vec![payment]);
    coin
}

#[test]
fn a_fee_spike_reprices_the_quote_and_refuses_a_coin_it_would_eat_until_the_rate_recovers() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let (big, small) = (
        pay_coin(&net, &alice, 50_000, 1),
        pay_coin(&net, &alice, 3_000, 2),
    );
    assert_eq!(scan(&alice, &light), (2, 53_000));
    let quote = |coin: OutPoint| alice.coin_send_quote(light.clone(), coin.to_string(), to.clone());
    let calm = quote(big).unwrap();
    assert_eq!(calm.fee_rate, 1.0);
    assert!(quote(small).is_ok());

    // The chain's fees go to 200 sat/vB: the quote follows, all of the coin
    // still paid or taken as the fee, and the coin the fee would eat is
    // refused in a sentence, quoted or sent, nothing reserved nor broadcast.
    net.mine_at_rate(200, 10, &to);
    let dear = quote(big).unwrap();
    assert!((dear.fee_rate - 200.0).abs() < 0.1, "{dear:?}");
    assert_eq!(dear.pays + dear.fee, 50_000);
    let ratio = dear.fee as f64 / calm.fee as f64;
    assert!((190.0..210.0).contains(&ratio), "{calm:?} {dear:?}");
    let eaten = "This coin is too small to send after the fee.";
    assert_eq!(invalid(quote(small)), eaten);
    let sent = alice.send_coin(light.clone(), small.to_string(), to.clone(), dear.fee_rate);
    assert_eq!(invalid(sent), eaten);
    assert!(net.sent().is_empty());
    assert_eq!(alice.sendable_coins().unwrap().len(), 2);

    // An estimate no source sane gives is no quote, whatever the coin.
    net.mine_at_rate(5_000, 11, &to);
    for coin in [big, small] {
        match quote(coin) {
            Err(LicashError::Unavailable { reason }) => {
                assert!(reason.contains("looks wrong"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(net.sent().is_empty());
    assert_eq!(alice.sendable_coins().unwrap().len(), 2);

    // The spike passes out of the blocks read: the small coin is sendable
    // again, at the rate now, the same as the quote said.
    for n in 12..15 {
        net.mine_at_rate(2, n, &to);
    }
    assert_eq!(scan(&alice, &light), (0, 0));
    let eased = quote(small).unwrap();
    assert!((eased.fee_rate - 2.0).abs() < 0.1, "{eased:?}");
    assert_eq!(eased.pays + eased.fee, 3_000);
    let sent = alice
        .send_coin(light.clone(), small.to_string(), to.clone(), eased.fee_rate)
        .unwrap();
    assert!(sent.sent);
    let txs = net.sent();
    assert_eq!(txs.len(), 1);
    assert_eq!(txs[0].output[0].value.to_sat(), eased.pays);

    // Blocks with nothing to read are the least relayed rate again.
    net.mine(3, Vec::new());
    assert_eq!(quote(big).unwrap().fee_rate, 1.0);
}

#[test]
fn a_quote_approved_before_a_fee_spike_is_sent_at_the_rate_shown_while_a_fresh_one_is_dearer() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let coin = pay_coin(&net, &alice, 50_000, 1);
    assert_eq!(scan(&alice, &light), (1, 50_000));
    let quote = || alice.coin_send_quote(light.clone(), coin.to_string(), to.clone());
    let approved = quote().unwrap();

    net.mine_at_rate(300, 10, &to);
    let fresh = quote().unwrap();
    assert!(fresh.fee > approved.fee * 250, "{approved:?} {fresh:?}");
    assert!(fresh.pays < approved.pays);

    let sent = alice
        .send_coin(
            light.clone(),
            coin.to_string(),
            to.clone(),
            approved.fee_rate,
        )
        .unwrap();
    assert!(sent.sent);
    let txs = net.sent();
    assert_eq!(txs.len(), 1);
    assert_eq!(txs[0].output[0].value.to_sat(), approved.pays);
    let history = alice.history().unwrap();
    let line = history.iter().find(|a| a.kind == Kind::SentOnchain);
    assert_eq!(line.unwrap().fee_msat, approved.fee * 1_000);
}

#[test]
fn a_send_kept_through_a_fee_spike_goes_out_again_as_it_was_quoted() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let coin = pay_coin(&net, &alice, 50_000, 1);
    assert_eq!(scan(&alice, &light), (1, 50_000));
    let approved = alice
        .coin_send_quote(light.clone(), coin.to_string(), to.clone())
        .unwrap();

    light.failing.store(true, Ordering::SeqCst);
    let sent = alice
        .send_coin(
            light.clone(),
            coin.to_string(),
            to.clone(),
            approved.fee_rate,
        )
        .unwrap();
    assert!(!sent.sent);

    // The fees climb while it waits: the wallet does not reprice it.
    net.mine_at_rate(400, 10, &to);
    light.failing.store(false, Ordering::SeqCst);
    scan(&alice, &light);
    let txs = net.sent();
    assert_eq!(txs.len(), 1);
    assert_eq!(txs[0].compute_txid().to_string(), sent.txid);
    assert_eq!(txs[0].output[0].value.to_sat(), approved.pays);

    // And it is done at the fee it was quoted, once a block has it.
    net.confirm_sent();
    scan(&alice, &light);
    let history = alice.history().unwrap();
    let line = history.iter().find(|a| a.kind == Kind::SentOnchain);
    let line = line.expect("the send");
    assert_eq!(
        (line.state, line.fee_msat),
        (State::Done, approved.fee * 1_000)
    );
}

#[test]
fn a_coin_sent_while_the_network_cannot_be_reached_stays_reserved_and_goes_out_again() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.text, 5_000, 1);
    let coin = OutPoint::new(payment.compute_txid(), 0);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 5_000));
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let quote = alice
        .coin_send_quote(light.clone(), coin.to_string(), to.clone())
        .unwrap();

    light.failing.store(true, Ordering::SeqCst);
    let sent = alice
        .send_coin(light.clone(), coin.to_string(), to.clone(), quote.fee_rate)
        .unwrap();
    assert!(!sent.sent);
    assert!(net.sent().is_empty());
    // Kept: not offered, not sent twice, and not counted as free.
    assert!(alice.sendable_coins().unwrap().is_empty());
    let again = alice.send_coin(light.clone(), coin.to_string(), to, quote.fee_rate);
    assert!(invalid(again).contains("already being spent"));
    assert_eq!(alice.balance().unwrap(), Balance::default());
    // Not sent yet, it is a line of the history, pending.
    let pending = alice.history().unwrap();
    let line = pending
        .iter()
        .find(|a| a.kind == Kind::SentOnchain)
        .unwrap();
    assert_eq!((line.state, &line.id), (State::Pending, &sent.txid));

    // The next scan hands the same transaction to the network.
    light.failing.store(false, Ordering::SeqCst);
    scan(&alice, &light);
    let txs = net.sent();
    assert_eq!(txs.len(), 1);
    assert_eq!(txs[0].compute_txid().to_string(), sent.txid);
    assert_eq!(txs[0].output[0].value.to_sat(), quote.pays);
    drop(alice);
    // And it is kept across a restart: a response lost after relay too.
    let alice = Wallet::open(net.dir("alice"), None).unwrap();
    assert!(alice.sendable_coins().unwrap().is_empty());
    scan(&alice, &light);
    assert_eq!(net.sent(), txs);
}

#[test]
fn the_coin_held_back_for_a_forced_closes_fees_is_flagged_and_still_sendable() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let mut coins = Vec::new();
    for (n, value) in [(1, 150_000), (2, 120_000), (3, 5_000)] {
        let payment = net.pay_silent(&code.text, value, n);
        coins.push(OutPoint::new(payment.compute_txid(), 0));
        net.mine(1, vec![payment]);
    }
    assert_eq!(scan(&alice, &light), (3, 275_000));
    let flags = |wallet: &Wallet| -> Vec<(u64, bool)> {
        let coins = wallet.sendable_coins().unwrap();
        coins.into_iter().map(|c| (c.value, c.fee_coin)).collect()
    };
    // No contract, no coin held back.
    assert_eq!(
        flags(&alice),
        [(150_000, false), (120_000, false), (5_000, false)]
    );
    // While one runs, the smallest of the coins of 100,000 sat or more is
    // held back: still hers to send, and said so.
    contract_under(&net.dir("alice"), &net.url, "{}");
    assert_eq!(alice.balance().unwrap().fees, 120_000);
    assert_eq!(
        flags(&alice),
        [(150_000, false), (120_000, true), (5_000, false)]
    );
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let quote = alice
        .coin_send_quote(light.clone(), coins[1].to_string(), to.clone())
        .unwrap();
    let sent = alice.send_coin(light.clone(), coins[1].to_string(), to, quote.fee_rate);
    assert!(sent.unwrap().sent);
}

#[test]
fn a_coin_sent_is_a_line_of_the_history_pending_then_done_beside_the_coin_it_spent() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.text, 50_000, 1);
    let coin = OutPoint::new(payment.compute_txid(), 0);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 50_000));
    let lines = |wallet: &Wallet| -> Vec<(Kind, State, String)> {
        let lines = wallet.history().unwrap();
        lines.into_iter().map(|a| (a.kind, a.state, a.id)).collect()
    };
    assert_eq!(
        lines(&alice),
        [(Kind::Onchain, State::Done, coin.to_string())]
    );
    let coin_height = match alice.details(Kind::Onchain, coin.to_string()).unwrap() {
        Details::Coin { tx, sent_by, .. } => {
            assert_eq!(sent_by, None);
            tx.height.expect("its block")
        }
        other => panic!("{other:?}"),
    };

    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let quote = alice
        .coin_send_quote(light.clone(), coin.to_string(), to.clone())
        .unwrap();
    let sent = alice
        .send_coin(light.clone(), coin.to_string(), to.clone(), quote.fee_rate)
        .unwrap();
    // Pending, and not a move to notes: nothing is moving, nothing is held.
    assert_eq!(alice.balance().unwrap(), Balance::default());
    let found = alice.history().unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    let coin_line = found.iter().find(|a| a.kind == Kind::Onchain).unwrap();
    assert_eq!(
        (coin_line.state, &coin_line.id),
        (State::Done, &coin.to_string())
    );
    assert_eq!(coin_line.amount_msat, 50_000_000);
    let line = found.iter().find(|a| a.kind == Kind::SentOnchain).unwrap();
    assert_eq!((line.state, &line.id), (State::Pending, &sent.txid));
    assert_eq!(line.amount_msat, quote.pays * 1_000);
    assert_eq!(line.fee_msat, quote.fee * 1_000);
    assert_eq!(line.detail, to);
    assert_eq!(line.at, None);
    // The coin it spent is not moving to notes: it was sent, by that.
    let spent = |wallet: &Wallet| match wallet.details(Kind::Onchain, coin.to_string()).unwrap() {
        Details::Coin {
            tx,
            moving,
            sent_by,
            ..
        } => {
            assert_eq!((moving, tx.height), (None, Some(coin_height)));
            sent_by
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(spent(&alice), Some(sent.txid.clone()));
    match alice.details(Kind::SentOnchain, sent.txid.clone()).unwrap() {
        Details::SentOnchain { to: paid, tx } => {
            assert_eq!(paid, to);
            assert_eq!(
                (tx.txid.as_str(), tx.fee, tx.height, tx.confirmations),
                (sent.txid.as_str(), Some(quote.fee), None, 0)
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(alice
        .notes_of(Kind::SentOnchain, sent.txid.clone())
        .unwrap()
        .spent
        .is_empty());
    assert!(invalid(alice.details(Kind::SentOnchain, "x".into())).contains("nothing"));

    // In a block: done, and still there, the coin's line too, and so after
    // the wallet is opened again.
    net.confirm_sent();
    scan(&alice, &light);
    let confirmed = |wallet: &Wallet| {
        // The coin is no longer listed: its details are as they were written.
        assert_eq!(spent(wallet), Some(sent.txid.clone()));
        let found = wallet.history().unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        let coin_line = found.iter().find(|a| a.kind == Kind::Onchain).unwrap();
        assert_eq!(
            (coin_line.state, &coin_line.id),
            (State::Done, &coin.to_string())
        );
        assert!(coin_line.at.is_some(), "{coin_line:?}");
        assert_eq!(coin_line.detail, format!("block {}", net.height() - 1));
        let line = found.iter().find(|a| a.kind == Kind::SentOnchain).unwrap();
        assert_eq!((line.state, &line.id), (State::Done, &sent.txid));
        assert_eq!(line.amount_msat, quote.pays * 1_000);
        assert_eq!(line.fee_msat, quote.fee * 1_000);
        assert!(line.at.is_some(), "{line:?}");
        match wallet
            .details(Kind::SentOnchain, sent.txid.clone())
            .unwrap()
        {
            Details::SentOnchain { tx, .. } => {
                assert_eq!((tx.height, tx.fee), (Some(net.height()), Some(quote.fee)));
                assert!(tx.confirmations >= 1);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(wallet.balance().unwrap(), Balance::default());
    };
    confirmed(&alice);
    drop(alice);
    let alice = Wallet::open(net.dir("alice"), None).unwrap();
    // Its block's time is learned again, as the app's next look does.
    scan(&alice, &light);
    confirmed(&alice);
    // The moves, fundings and payouts of other coins keep their lines: a
    // coin moved to notes is no send.
    assert!(alice
        .history()
        .unwrap()
        .iter()
        .all(|a| matches!(a.kind, Kind::Onchain | Kind::SentOnchain)));
}

#[test]
fn sends_that_cannot_be_read_are_none_and_the_wallet_goes_on() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let mut coins = Vec::new();
    for n in 1..=4 {
        let payment = net.pay_silent(&code.text, 40_000, n);
        coins.push(OutPoint::new(payment.compute_txid(), 0));
        net.mine(1, vec![payment]);
    }
    assert_eq!(scan(&alice, &light), (4, 160_000));
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let send = |coin: OutPoint| {
        let quote = alice
            .coin_send_quote(light.clone(), coin.to_string(), to.clone())
            .unwrap();
        alice.send_coin(light.clone(), coin.to_string(), to.clone(), quote.fee_rate)
    };
    assert!(send(coins[0]).unwrap().sent);
    let file = std::path::Path::new(&net.dir("alice")).join("wallet.sqlite");
    let db = rusqlite::Connection::open(file).unwrap();
    let goes_on = |coin: OutPoint| {
        assert!(alice.balance().is_ok());
        assert!(alice.history().is_ok());
        assert!(alice.details(Kind::Onchain, coins[0].to_string()).is_ok());
        // A coin sent meanwhile is still sent: only its record is refused.
        assert!(send(coin).unwrap().sent);
    };
    // Of a version this build does not read.
    db.execute(
        "UPDATE schema_versions SET version = 99 WHERE component = 'sends'",
        [],
    )
    .unwrap();
    goes_on(coins[1]);
    db.execute(
        "UPDATE schema_versions SET version = 1 WHERE component = 'sends'",
        [],
    )
    .unwrap();
    // A version row without its table.
    db.execute("ALTER TABLE coin_sends RENAME TO kept_sends", [])
        .unwrap();
    goes_on(coins[2]);
    // A row it cannot read.
    db.execute("ALTER TABLE kept_sends RENAME TO coin_sends", [])
        .unwrap();
    db.execute(
        "INSERT INTO coin_sends VALUES (x'00', 'to', x'00', 0, 1, 1, 1)",
        [],
    )
    .unwrap();
    goes_on(coins[3]);
    assert_eq!(net.sent().len(), 4);
}

#[test]
fn a_send_another_device_took_the_place_of_in_a_block_is_no_line_pending_for_ever() {
    let net = Net::new(false);
    let light = Light::new(&net);
    let alice = net.wallet("alice", 0);
    let code = alice.bitcoin_code(None).unwrap();
    let payment = net.pay_silent(&code.text, 50_000, 1);
    let coin = OutPoint::new(payment.compute_txid(), 0);
    net.mine(1, vec![payment]);
    assert_eq!(scan(&alice, &light), (1, 50_000));
    let to = net.wallet("bob", 0).bitcoin_address().unwrap();
    let quote = alice
        .coin_send_quote(light.clone(), coin.to_string(), to.clone())
        .unwrap();
    let sent = alice
        .send_coin(light.clone(), coin.to_string(), to, quote.fee_rate)
        .unwrap();
    assert!(sent.sent);
    let pending = |wallet: &Wallet| {
        let found = wallet.history().unwrap();
        found
            .iter()
            .any(|a| a.kind == Kind::SentOnchain && a.state == State::Pending)
    };
    assert!(pending(&alice));
    // Another device of the seed spent the coin: its spend, not the one the
    // wallet made, is what a block holds.
    let mut other = net.sent().remove(0);
    other.output[0].value = Amount::from_sat(other.output[0].value.to_sat() - 500);
    assert_ne!(other.compute_txid().to_string(), sent.txid);
    net.mine(1, vec![other]);
    scan(&alice, &light);
    // The wallet gave its own spend up: not pending, not rebroadcast.
    assert!(!pending(&alice));
    let found = alice.history().unwrap();
    assert!(
        found.iter().all(|a| a.kind != Kind::SentOnchain),
        "{found:?}"
    );
    assert_eq!(alice.balance().unwrap(), Balance::default());
    assert!(alice.sendable_coins().unwrap().is_empty());
}

#[test]
fn no_bridge_found_is_a_kind_of_its_own_with_the_short_words() {
    let wallet_says = licash_wallet::Error::NoBridge {
        network: "mutinynet".into(),
        found: 0,
    };
    assert_eq!(
        wallet_says.to_string(),
        "no open bridge on mutinynet among the 0 found: `bridge add` adds one by its URL"
    );
    let phone = LicashError::from(wallet_says);
    assert!(matches!(phone, LicashError::NoBridge), "{phone:?}");
    assert_eq!(
        phone.to_string(),
        "No bridge found. Add one by its address below."
    );
    assert_eq!(serde_json::to_value(&phone).unwrap()["kind"], "no_bridge");
}
