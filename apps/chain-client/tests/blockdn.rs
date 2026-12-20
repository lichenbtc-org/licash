//! An Esplora source with a block-dn server beside it, both mock, serving the
//! same self-mined chain: its filters (read a file at a time or one by one,
//! and checked against the blocks fetched on a match), and the hashes its
//! headers give.

use std::sync::{Arc, Mutex};

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use bitcoin::{
    absolute::LockTime,
    bip158::BlockFilter,
    block::{Header, Version},
    consensus::serialize,
    hashes::Hash,
    pow::CompactTarget,
    transaction, Amount, Block, BlockHash, Network, OutPoint, ScriptBuf, Sequence, Transaction,
    TxIn, TxMerkleNode, TxOut, Witness,
};
use licash::spend::ChainProfile;
use licash_chain_client::Source;

/// How the mock block-dn server answers.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Every request is refused.
    Down,
    /// It is of another chain.
    Another,
    /// A filter that holds only the transactions paying the wallet's script.
    Partial,
    /// Every filter claims more elements than its size holds.
    Malformed,
    /// The header at height 40 does not follow the one before.
    Unlinked,
    /// The last header of every range is another block than the chain's.
    Forked,
    /// It has the chain up to this height only.
    Behind(u32),
}

struct Net {
    blocks: Vec<Block>,
    fault: Mutex<Fault>,
    asked: Mutex<Vec<String>>,
    /// The script the wallet looks for.
    mine: ScriptBuf,
}

const PER_FILE: u32 = 20;

fn pays(script: &ScriptBuf, value: u64, nonce: u32) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::null(),
            script_sig: ScriptBuf::from_bytes(nonce.to_le_bytes().to_vec()),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(value),
            script_pubkey: script.clone(),
        }],
    }
}

fn seal(previous: &Header, txdata: Vec<Transaction>) -> Block {
    let mut block = Block {
        header: Header {
            version: Version::from_consensus(4),
            prev_blockhash: previous.block_hash(),
            merkle_root: TxMerkleNode::all_zeros(),
            time: previous.time + 600,
            bits: CompactTarget::from_consensus(0x207f_ffff),
            nonce: 0,
        },
        txdata,
    };
    block.header.merkle_root = block.compute_merkle_root().unwrap();
    block
}

/// `n` blocks after genesis, each paying nothing in particular but the
/// 30th, which pays `mine` and another script besides.
fn chain(n: u32, mine: &ScriptBuf) -> Vec<Block> {
    let other = ScriptBuf::from_bytes(vec![0x51, 0x20, 9, 9, 9, 9]);
    let mut blocks = vec![bitcoin::constants::genesis_block(Network::Regtest)];
    for height in 1..=n {
        let nothing = pays(
            &ScriptBuf::from_bytes(vec![0x00, 0x14, height as u8]),
            1,
            height,
        );
        let txs = match height {
            30 => {
                // The first pays the wallet; the second spends some coin and pays another.
                let mut second = pays(&other, 1_000, 1_001);
                second.input[0].previous_output =
                    OutPoint::new(bitcoin::Txid::from_byte_array([1; 32]), 0);
                vec![pays(mine, 7_000, 1_000), second]
            }
            _ => vec![nothing],
        };
        let next = seal(&blocks.last().unwrap().header, txs);
        blocks.push(next);
    }
    blocks
}

fn filter_of(net: &Net, block: &Block) -> Vec<u8> {
    if *net.fault.lock().unwrap() == Fault::Malformed {
        return vec![0xff; 9];
    }
    let none = |_: &OutPoint| Ok::<ScriptBuf, bitcoin::bip158::Error>(ScriptBuf::new());
    let block = match *net.fault.lock().unwrap() {
        Fault::Partial => Block {
            header: block.header,
            txdata: (block.txdata.iter())
                .filter(|tx| tx.output.iter().any(|o| o.script_pubkey == net.mine))
                .cloned()
                .collect(),
        },
        _ => block.clone(),
    };
    BlockFilter::new_script_filter(&block, none)
        .unwrap()
        .content
}

fn tip(net: &Net) -> u32 {
    net.blocks.len() as u32 - 1
}

fn best(net: &Net) -> u32 {
    match *net.fault.lock().unwrap() {
        Fault::Behind(at) => at.min(tip(net)),
        _ => tip(net),
    }
}

fn log(net: &Net, what: String) {
    net.asked.lock().unwrap().push(what);
}

fn down(net: &Net) -> Option<Response> {
    (*net.fault.lock().unwrap() == Fault::Down)
        .then(|| (StatusCode::SERVICE_UNAVAILABLE, "down").into_response())
}

async fn esplora_tip(State(net): State<Arc<Net>>) -> String {
    log(&net, "tip".into());
    tip(&net).to_string()
}

async fn esplora_hash(State(net): State<Arc<Net>>, Path(height): Path<usize>) -> Response {
    log(&net, format!("hash {height}"));
    match net.blocks.get(height) {
        Some(block) => block.block_hash().to_string().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn esplora_block(State(net): State<Arc<Net>>, Path(hash): Path<String>) -> Response {
    log(&net, format!("block {hash}"));
    match net
        .blocks
        .iter()
        .find(|b| b.block_hash().to_string() == hash)
    {
        Some(block) => serialize(block).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn status(State(net): State<Arc<Net>>) -> Response {
    log(&net, "status".into());
    if let Some(refused) = down(&net) {
        return refused;
    }
    let name = match *net.fault.lock().unwrap() {
        Fault::Another => "signet",
        _ => "regtest",
    };
    let said = serde_json::json!({
        "chain_name": name, "best_filter_height": best(&net),
        "entries_per_filter_file": PER_FILE,
    });
    said.to_string().into_response()
}

async fn single(State(net): State<Arc<Net>>, Path(height): Path<u32>) -> Response {
    log(&net, format!("single {height}"));
    if let Some(refused) = down(&net) {
        return refused;
    }
    match height <= best(&net) {
        true => filter_of(&net, &net.blocks[height as usize]).into_response(),
        false => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn file(State(net): State<Arc<Net>>, Path(start): Path<u32>) -> Response {
    log(&net, format!("file {start}"));
    if let Some(refused) = down(&net) {
        return refused;
    }
    let mut body = Vec::new();
    for height in start..(start + PER_FILE).min(best(&net) + 1) {
        let filter = filter_of(&net, &net.blocks[height as usize]);
        body.extend(serialize(&bitcoin::VarInt(filter.len() as u64)));
        body.extend(filter);
    }
    body.into_response()
}

async fn headers(
    State(net): State<Arc<Net>>,
    Path(start): Path<u32>,
    request: HeaderMap,
) -> Response {
    let range = request
        .get(header::RANGE)
        .and_then(|r| r.to_str().ok())
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
    log(&net, format!("headers {start} {range:?}"));
    if let Some(refused) = down(&net) {
        return refused;
    }
    let fault = *net.fault.lock().unwrap();
    let mut all = Vec::new();
    for height in start..(start + 100_000).min(best(&net) + 1) {
        let mut header = net.blocks[height as usize].header;
        if fault == Fault::Unlinked && height == 40 {
            header.prev_blockhash = BlockHash::from_byte_array([5; 32]);
        }
        all.extend(serialize(&header));
    }
    let Some((first, last)) = range else {
        return (StatusCode::OK, all).into_response();
    };
    if first >= all.len() {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let mut body = all[first..=last.min(all.len() - 1)].to_vec();
    if fault == Fault::Forked {
        let end = body.len();
        body[end - 4] ^= 1;
    }
    (StatusCode::PARTIAL_CONTENT, body).into_response()
}

/// An Esplora source and a block-dn server beside it, over `net`.
async fn serve(net: Arc<Net>) -> (Source, String) {
    let app = Router::new()
        .route("/api/blocks/tip/height", get(esplora_tip))
        .route("/api/block-height/{height}", get(esplora_hash))
        .route("/api/block/{hash}/raw", get(esplora_block))
        .route("/cdn/status", get(status))
        .route("/cdn/filters/single/{height}", get(single))
        .route("/cdn/filters/{start}", get(file))
        .route("/cdn/headers/{start}", get(headers))
        .with_state(net);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let source: Source = format!("esplora+http://{at}/api").parse().unwrap();
    (source, format!("http://{at}/cdn"))
}

fn net(fault: Fault) -> Arc<Net> {
    let mine = ScriptBuf::from_bytes(vec![0x51, 0x20, 7, 7, 7, 7]);
    Arc::new(Net {
        blocks: chain(200, &mine),
        fault: Mutex::new(fault),
        asked: Mutex::default(),
        mine,
    })
}

fn asked(net: &Net, prefix: &str) -> usize {
    net.asked
        .lock()
        .unwrap()
        .iter()
        .filter(|a| a.starts_with(prefix))
        .count()
}

async fn beside(fault: Fault) -> (Arc<Net>, Source) {
    let net = net(fault);
    let (source, cdn) = serve(net.clone()).await;
    let source = source
        .with_blockdn(&cdn, ChainProfile::Core30DefaultRegtest)
        .unwrap();
    (net, source)
}

#[tokio::test]
async fn the_filters_of_blocks_far_behind_come_a_file_at_a_time_and_those_near_the_tip_one_by_one()
{
    let (net, source) = beside(Fault::None).await;
    let tip = tip(&net);
    let hash = |h: u32| net.blocks[h as usize].block_hash();
    // Far behind: one file of 20 serves the 20 blocks of it.
    for height in 0..20 {
        let filter = source.filter_at(height, &hash(height), tip).await.unwrap();
        assert_eq!(filter, filter_of(&net, &net.blocks[height as usize]));
    }
    assert_eq!(asked(&net, "file"), 1);
    assert_eq!(asked(&net, "status"), 1);
    // The block that pays the wallet matches its filter.
    let filter = source.filter_at(30, &hash(30), tip).await.unwrap();
    assert!(BlockFilter::new(&filter)
        .match_any(&hash(30), [net.mine.as_bytes()].into_iter())
        .unwrap());
    assert_eq!(asked(&net, "file"), 2);
    // Near the tip: one request each, none kept.
    for height in [196, 197, 198] {
        assert!(source.filter_at(height, &hash(height), tip).await.is_some());
    }
    assert_eq!(asked(&net, "single"), 3);
    // Past what the server has: none, and the block is read whole.
    assert!(source.filter_at(201, &hash(200), tip).await.is_none());
    // A block read on that filter's match, which holds its outputs: trusted.
    let found = source.block(&hash(30)).await.unwrap();
    assert_eq!(found.block_hash(), hash(30));
    assert!(!source.blockdn().unwrap().distrusted());
    assert!(source.filter_at(31, &hash(31), tip).await.is_some());
}

#[tokio::test]
async fn a_server_that_is_down_or_of_another_chain_is_not_used_and_one_down_is_left_alone_a_while()
{
    let (net, source) = beside(Fault::Down).await;
    let hash = net.blocks[5].block_hash();
    assert!(source.filter_at(5, &hash, tip(&net)).await.is_none());
    assert!(source.filter_at(6, &hash, tip(&net)).await.is_none());
    assert_eq!(asked(&net, "status"), 1, "asked again at once");
    assert!(!source.blockdn().unwrap().distrusted());

    let (net, source) = beside(Fault::Another).await;
    assert!(source.filter_at(5, &hash, tip(&net)).await.is_none());
    assert!(source.blockdn().unwrap().distrusted());
    assert!(source.hashes(1, 20).await.is_none());
    assert_eq!(asked(&net, "headers"), 0);
}

#[tokio::test]
async fn a_filter_that_does_not_hold_its_blocks_outputs_is_not_trusted_again() {
    let (net, source) = beside(Fault::Partial).await;
    let tip = tip(&net);
    let hash = net.blocks[30].block_hash();
    // It holds the script the wallet looks for, so the block matches and is read.
    let filter = source.filter_at(30, &hash, tip).await.unwrap();
    assert!(BlockFilter::new(&filter)
        .match_any(&hash, [net.mine.as_bytes()].into_iter())
        .unwrap());
    source.block(&hash).await.unwrap();
    // It does not hold the other output of the block: no more of its filters.
    assert!(source.blockdn().unwrap().distrusted());
    assert!(source
        .filter_at(31, &net.blocks[31].block_hash(), tip)
        .await
        .is_none());
    assert!(source.hashes(1, 20).await.is_none());
}

#[tokio::test]
async fn a_filter_claiming_more_elements_than_it_holds_is_not_used_and_its_server_not_again() {
    for height in [30, 196] {
        let (net, source) = beside(Fault::Malformed).await;
        let tip = tip(&net);
        let hash = net.blocks[height as usize].block_hash();
        assert!(source.filter_at(height, &hash, tip).await.is_none());
        assert!(source.blockdn().unwrap().distrusted());
        let asked_before = asked(&net, "");
        assert!(source
            .filter_at(31, &net.blocks[31].block_hash(), tip)
            .await
            .is_none());
        assert_eq!(asked(&net, ""), asked_before);
        assert!(source.hashes(1, 20).await.is_none());
    }
}

#[tokio::test]
async fn hashes_come_from_headers_linked_and_ending_at_the_sources_own() {
    let (net, source) = beside(Fault::None).await;
    let want: Vec<BlockHash> = (10..=60).map(|h| net.blocks[h].block_hash()).collect();
    let hashes = source.hashes(10, 60).await.unwrap();
    assert_eq!(hashes, want);
    // A range of the headers file and one hash of the source to be sure, not
    // a request for each block.
    assert_eq!(asked(&net, "headers"), 1);
    assert_eq!(asked(&net, "hash"), 1);
    // The next run starts from the hash the last ended at.
    let next: Vec<BlockHash> = (61..=70).map(|h| net.blocks[h].block_hash()).collect();
    assert_eq!(source.hashes(61, 70).await.unwrap(), next);
}

#[tokio::test]
async fn headers_that_do_not_link_or_end_at_another_block_are_not_used_and_the_filters_are() {
    for fault in [Fault::Unlinked, Fault::Forked] {
        let (net, source) = beside(fault).await;
        assert!(source.hashes(10, 60).await.is_none());
        // Not asked again for a while; its filters are read as ever.
        assert!(source.hashes(10, 60).await.is_none());
        assert_eq!(asked(&net, "headers"), 1);
        let hash = net.blocks[5].block_hash();
        assert!(source.filter_at(5, &hash, tip(&net)).await.is_some());
        assert!(!source.blockdn().unwrap().distrusted());
    }
}

#[tokio::test]
async fn a_server_behind_gives_the_hashes_it_has_and_none_past_them() {
    let (net, source) = beside(Fault::Behind(50)).await;
    let have: Vec<BlockHash> = (10..=50).map(|h| net.blocks[h].block_hash()).collect();
    assert_eq!(source.hashes(10, 60).await.unwrap(), have);
    // Past its last: nothing, and the source's own are asked for.
    assert!(source.hashes(51, 60).await.is_none());
    // Its filters, those it has, are read as ever.
    let hash = net.blocks[5].block_hash();
    assert!(source.filter_at(5, &hash, tip(&net)).await.is_some());
    assert!(source
        .filter_at(60, &net.blocks[60].block_hash(), tip(&net))
        .await
        .is_none());
}
