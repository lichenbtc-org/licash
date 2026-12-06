//! The chain source of the desktop host over a slow Esplora (Tor takes a
//! second a request): a scan walking the chain asks the hash and the block
//! of each height one after the other, and is answered without waiting
//! for each in turn; a lone request asks for no more than itself.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use bitcoin::{
    absolute::LockTime, block, consensus::serialize, hashes::Hash, transaction, Block, BlockHash,
    CompactTarget, Transaction, TxMerkleNode,
};
use licash_desktop::Chain;
use licash_mobile::ChainSource;

const SLOW: Duration = Duration::from_millis(100);
const HEIGHT: u32 = 60;

fn mined(height: u32) -> Block {
    let coinbase = Transaction {
        version: transaction::Version::TWO,
        lock_time: LockTime::from_height(height).unwrap(),
        input: Vec::new(),
        output: Vec::new(),
    };
    let mut block = Block {
        header: block::Header {
            version: block::Version::ONE,
            prev_blockhash: BlockHash::all_zeros(),
            merkle_root: TxMerkleNode::all_zeros(),
            time: height,
            bits: CompactTarget::from_consensus(0x207f_ffff),
            nonce: height,
        },
        txdata: vec![coinbase],
    };
    block.header.merkle_root = block.compute_merkle_root().unwrap();
    block
}

struct Slow {
    blocks: Vec<Block>,
    asked: AtomicUsize,
    inflight: AtomicUsize,
    most: AtomicUsize,
}

impl Slow {
    async fn wait(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(SLOW).await;
        self.inflight.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn hash(State(slow): State<Arc<Slow>>, Path(height): Path<usize>) -> Response {
    slow.wait().await;
    match slow.blocks.get(height) {
        Some(block) => block.block_hash().to_string().into_response(),
        None => (StatusCode::NOT_FOUND, "Block not found").into_response(),
    }
}

async fn raw(State(slow): State<Arc<Slow>>, Path(hash): Path<String>) -> Response {
    slow.wait().await;
    let found = slow
        .blocks
        .iter()
        .find(|b| b.block_hash().to_string() == hash);
    match found {
        Some(block) => serialize(block).into_response(),
        None => (StatusCode::NOT_FOUND, "Block not found").into_response(),
    }
}

/// A slow Esplora of `HEIGHT + 1` blocks, and a chain source over it.
fn slow() -> (Arc<Slow>, Chain, tokio::runtime::Runtime) {
    let slow = Arc::new(Slow {
        blocks: (0..=HEIGHT).map(mined).collect(),
        asked: AtomicUsize::new(0),
        inflight: AtomicUsize::new(0),
        most: AtomicUsize::new(0),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let app = Router::new()
        .route("/block-height/{height}", get(hash))
        .route("/block/{hash}/raw", get(raw))
        .with_state(slow.clone());
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = listener.local_addr().unwrap();
    runtime.spawn(async move { axum::serve(listener, app).await.unwrap() });
    let source = format!("esplora+http://{address}").parse().unwrap();
    (slow, Chain::new(source).unwrap(), runtime)
}

/// Each height's hash in turn, as the scan asks them, is the chain's, and
/// takes far less than a request each: the lone first asks one only.
#[test]
fn hashes_walked_are_asked_ahead_at_once() {
    let (slow, chain, _runtime) = slow();
    assert_eq!(
        chain.hash(10).unwrap(),
        slow.blocks[10].block_hash().to_byte_array()
    );
    assert_eq!(slow.asked.load(Ordering::SeqCst), 1, "a lone request");

    let started = Instant::now();
    for height in 11..=HEIGHT {
        let expected = slow.blocks[height as usize].block_hash();
        assert_eq!(chain.hash(height).unwrap(), expected.to_byte_array());
    }
    let walk = started.elapsed();
    let alone = SLOW * (HEIGHT - 10);
    assert!(walk < alone / 3, "{walk:?} walking, {alone:?} one by one");
    assert!(slow.most.load(Ordering::SeqCst) > 1);
    // None past the tip is kept, nor answered.
    assert!(chain.hash(HEIGHT + 1).is_err());
}

/// A hash asked again after a walk is asked of the chain anew, not
/// answered from what was fetched ahead.
#[test]
fn a_hash_asked_twice_is_asked_of_the_chain_twice() {
    let (slow, chain, _runtime) = slow();
    for height in 0..8 {
        chain.hash(height).unwrap();
    }
    let before = slow.asked.load(Ordering::SeqCst);
    chain.hash(3).unwrap();
    assert!(slow.asked.load(Ordering::SeqCst) > before);
}

/// The blocks of heights walked are fetched beside each other, each whole
/// and its own; a lone block asks for itself only.
#[test]
fn blocks_walked_are_fetched_ahead_at_once() {
    let (slow, chain, _runtime) = slow();
    let hashes: Vec<Vec<u8>> = (0..=HEIGHT).map(|h| chain.hash(h).unwrap()).collect();
    slow.asked.store(0, Ordering::SeqCst);
    slow.most.store(0, Ordering::SeqCst);

    assert_eq!(
        chain.block(hashes[5].clone()).unwrap(),
        serialize(&slow.blocks[5])
    );
    assert_eq!(slow.asked.load(Ordering::SeqCst), 1, "a lone block");

    let started = Instant::now();
    for height in 6..=HEIGHT as usize {
        let block = chain.block(hashes[height].clone()).unwrap();
        assert_eq!(block, serialize(&slow.blocks[height]));
    }
    let walk = started.elapsed();
    let alone = SLOW * (HEIGHT - 5);
    assert!(walk < alone / 2, "{walk:?} walking, {alone:?} one by one");
    assert!(slow.most.load(Ordering::SeqCst) > 1);
    // Each block fetched once, though ahead.
    assert!(slow.asked.load(Ordering::SeqCst) <= (HEIGHT - 5) as usize + 1);
}
