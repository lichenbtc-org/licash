//! The chain source of the desktop host over an Esplora with a block-dn server
//! beside it: a scan walking the chain reads the hashes of its blocks from
//! the server's headers, a range for many, and the filters of its blocks
//! from the server too, fetching a block only on a match. With no block
//! server it is as it was: a request for each hash, and no filter.

use std::sync::{Arc, Mutex};

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use bitcoin::{
    absolute::LockTime, bip158::BlockFilter, block, consensus::serialize, hashes::Hash,
    transaction::Version, Amount, Block, CompactTarget, OutPoint, ScriptBuf, Sequence, Transaction,
    TxIn, TxMerkleNode, TxOut, Witness,
};
use licash::spend::ChainProfile;
use licash_chain_client::Source;
use licash_desktop::Chain;
use licash_mobile::ChainSource;

const HEIGHT: u32 = 160;

struct Net {
    blocks: Vec<Block>,
    asked: Mutex<Vec<String>>,
}

fn pays(script: &ScriptBuf, nonce: u32) -> Transaction {
    Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::null(),
            script_sig: ScriptBuf::from_bytes(nonce.to_le_bytes().to_vec()),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(1_000),
            script_pubkey: script.clone(),
        }],
    }
}

fn chain() -> Vec<Block> {
    let mut blocks = vec![bitcoin::constants::genesis_block(bitcoin::Network::Regtest)];
    for height in 1..=HEIGHT {
        let previous = blocks.last().unwrap().header;
        let script = ScriptBuf::from_bytes(vec![0x00, 0x14, height as u8]);
        let mut block = Block {
            header: block::Header {
                version: block::Version::from_consensus(4),
                prev_blockhash: previous.block_hash(),
                merkle_root: TxMerkleNode::all_zeros(),
                time: previous.time + 600,
                bits: CompactTarget::from_consensus(0x207f_ffff),
                nonce: 0,
            },
            txdata: vec![pays(&script, height)],
        };
        block.header.merkle_root = block.compute_merkle_root().unwrap();
        blocks.push(block);
    }
    blocks
}

fn filter(block: &Block) -> Vec<u8> {
    let none = |_: &OutPoint| Ok::<ScriptBuf, bitcoin::bip158::Error>(ScriptBuf::new());
    BlockFilter::new_script_filter(block, none).unwrap().content
}

fn log(net: &Net, what: String) {
    net.asked.lock().unwrap().push(what);
}

fn asked(net: &Net, prefix: &str) -> usize {
    let asked = net.asked.lock().unwrap();
    asked.iter().filter(|a| a.starts_with(prefix)).count()
}

async fn tip(State(net): State<Arc<Net>>) -> String {
    log(&net, "tip".into());
    HEIGHT.to_string()
}

async fn hash(State(net): State<Arc<Net>>, Path(height): Path<usize>) -> Response {
    log(&net, "hash".into());
    match net.blocks.get(height) {
        Some(block) => block.block_hash().to_string().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn raw(State(net): State<Arc<Net>>, Path(hash): Path<String>) -> Response {
    log(&net, "block".into());
    match (net.blocks.iter()).find(|b| b.block_hash().to_string() == hash) {
        Some(block) => serialize(block).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn status(State(net): State<Arc<Net>>) -> String {
    log(&net, "status".into());
    format!(
        r#"{{"chain_name":"regtest","best_filter_height":{HEIGHT},"entries_per_filter_file":50}}"#
    )
}

async fn single(State(net): State<Arc<Net>>, Path(height): Path<usize>) -> Response {
    log(&net, "single".into());
    filter(&net.blocks[height]).into_response()
}

async fn file(State(net): State<Arc<Net>>, Path(start): Path<usize>) -> Response {
    log(&net, "file".into());
    let mut body = Vec::new();
    for block in net.blocks.iter().skip(start).take(50) {
        let filter = filter(block);
        body.extend(serialize(&bitcoin::VarInt(filter.len() as u64)));
        body.extend(filter);
    }
    body.into_response()
}

async fn headers(
    State(net): State<Arc<Net>>,
    Path(start): Path<usize>,
    request: HeaderMap,
) -> Response {
    log(&net, "headers".into());
    let range = (request.get(header::RANGE))
        .and_then(|r| r.to_str().ok())
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
    let all: Vec<u8> = (net.blocks.iter().skip(start))
        .flat_map(|b| serialize(&b.header))
        .collect();
    let (first, last) = range.unwrap();
    (
        StatusCode::PARTIAL_CONTENT,
        all[first..=last.min(all.len() - 1)].to_vec(),
    )
        .into_response()
}

/// The servers, and a chain source over the Esplora with or without the
/// block server beside it.
fn serve(beside: bool) -> (Arc<Net>, Chain, tokio::runtime::Runtime) {
    let net = Arc::new(Net {
        blocks: chain(),
        asked: Mutex::default(),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let app = Router::new()
        .route("/api/blocks/tip/height", get(tip))
        .route("/api/block-height/{height}", get(hash))
        .route("/api/block/{hash}/raw", get(raw))
        .route("/cdn/status", get(status))
        .route("/cdn/filters/single/{height}", get(single))
        .route("/cdn/filters/{start}", get(file))
        .route("/cdn/headers/{start}", get(headers))
        .with_state(net.clone());
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let at = listener.local_addr().unwrap();
    runtime.spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut source: Source = format!("esplora+http://{at}/api").parse().unwrap();
    if beside {
        source = source
            .with_blockdn(
                &format!("http://{at}/cdn"),
                ChainProfile::Core30DefaultRegtest,
            )
            .unwrap();
    }
    (net, Chain::new(source).unwrap(), runtime)
}

#[test]
fn a_walk_reads_hashes_from_headers_and_filters_from_the_block_server() {
    let (net, chain, _runtime) = serve(true);
    assert_eq!(chain.height().unwrap(), HEIGHT);
    // Each hash in turn, as a scan asks them: the chain's, a range for them
    // all and one hash of the Esplora's to be sure of it.
    for height in 0..=HEIGHT {
        let want = net.blocks[height as usize].block_hash();
        assert_eq!(chain.hash(height).unwrap(), want.to_byte_array().to_vec());
    }
    // The first alone, the rest of the walk by a range (and its anchor).
    assert!(
        asked(&net, "headers") <= 2,
        "{:?}",
        net.asked.lock().unwrap()
    );
    assert!(asked(&net, "hash") <= 4, "{:?}", net.asked.lock().unwrap());
    // Far behind: filters a file at a time; near the tip, one by one.
    let hash = |h: usize| net.blocks[h].block_hash().to_byte_array().to_vec();
    assert_eq!(chain.filter(hash(10)).unwrap(), filter(&net.blocks[10]));
    assert_eq!(chain.filter(hash(12)).unwrap(), filter(&net.blocks[12]));
    assert_eq!(asked(&net, "file"), 1);
    assert_eq!(chain.filter(hash(158)).unwrap(), filter(&net.blocks[158]));
    assert_eq!(asked(&net, "single"), 1);
    // The block, read whole on a match, agrees with its filter.
    assert_eq!(chain.block(hash(10)).unwrap(), serialize(&net.blocks[10]));
    assert_eq!(asked(&net, "block"), 1);
    // A hash never walked has no height to ask by: no filter, read whole.
    assert!(chain.filter(vec![9; 32]).unwrap().is_empty());
}

#[test]
fn with_no_block_server_each_hash_is_asked_and_no_filter_served() {
    let (net, chain, _runtime) = serve(false);
    assert_eq!(chain.height().unwrap(), HEIGHT);
    for height in 0..=40 {
        chain.hash(height).unwrap();
    }
    assert_eq!(asked(&net, "headers"), 0);
    assert!(asked(&net, "hash") >= 41, "{}", asked(&net, "hash"));
    let hash = net.blocks[10].block_hash().to_byte_array().to_vec();
    assert!(chain.filter(hash).unwrap().is_empty());
    assert_eq!(
        asked(&net, "status") + asked(&net, "file") + asked(&net, "single"),
        0
    );
}
