//! Bitcoin as the web wallet reads it: an Esplora server over fetch, which
//! the wallet trusts for the chain as the desktop app does (the phones'
//! light client trusts none). The server serves no BIP158 filters: a
//! block-dn server's are used where one is named ([`crate::filters`]), else
//! the wallet looks in blocks whole; they are fetched ahead, several at
//! once, once a scan reads them one after another.

use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

#[cfg(test)]
use bitcoin::consensus::serialize;
use bitcoin::{block::Header, consensus::deserialize, hashes::Hash};
use bitcoin::{Address, Block, BlockHash, FeeRate, Network, ScriptBuf, Transaction, Txid};
use futures_util::future::join_all;
use licash::spend::ChainProfile;
use licash_wallet::{Blocks, Response, Transport};
use serde::Deserialize;

use licash_blockdn::headers::RUN;

use crate::filters::Filters;

/// What the chain source needs besides the wallet's transport: a body sent
/// as plain text, which is how Esplora takes a transaction.
pub trait Wire: Transport {
    /// What the server serves at `url`, or the bytes `range` of it (first and
    /// last, both included: a `206`, or none served), given up on after
    /// `within`: a server that does not answer is no more waited on than that,
    /// where the wire's usual time is a minute. A wire that cannot bound a
    /// request, or ask for a range, does as it can.
    fn bounded(
        &self,
        url: &str,
        range: Option<(u64, u64)>,
        max: usize,
        _within: Duration,
    ) -> impl Future<Output = Result<Response, String>> + Send {
        let whole = range.is_none().then(|| self.download(url, max));
        async move {
            match whole {
                Some(whole) => whole.await,
                None => Err("ranges are not asked for here".to_owned()),
            }
        }
    }

    fn post_text(
        &self,
        url: &str,
        body: String,
    ) -> impl Future<Output = Result<Response, String>> + Send;
}

/// Blocks an Esplora lists at once (`/blocks/:height`).
const PAGE: u32 = 10;

/// The most blocks fetched at once.
const MAX_WINDOW: usize = 8;

/// The most a raw block is: 4,000,000 bytes, its weight's limit were it all
/// witness.
const MAX_BLOCK: usize = 4_000_000;

/// The most a short answer is.
const MAX_SHORT: usize = 1 << 20;

/// The most transactions one address's mempool lists, an Esplora's own
/// bound being 50.
const MAX_MEMPOOL: usize = 50;

/// The most transactions of a mempool kept ([`Relayed`]).
const MAX_RELAYED: usize = 256;

/// The transactions a mempool listed for the wallet's addresses, kept from
/// one slice to the next by txid, which names each: one waiting for a block
/// is fetched once, not each time its address is asked after.
#[derive(Default)]
pub struct Relayed(Mutex<HashMap<Txid, Transaction>>);

impl Relayed {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Txid, Transaction>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get(&self, txid: &Txid) -> Option<Transaction> {
        self.lock().get(txid).cloned()
    }

    fn keep(&self, tx: &Transaction) {
        let mut kept = self.lock();
        if kept.len() >= MAX_RELAYED {
            kept.clear();
        }
        kept.insert(tx.compute_txid(), tx.clone());
    }
}

/// `url` as the base of an Esplora's API: `esplora+` as the desktop app
/// names one is optional; http or https, with no credentials.
pub fn base(url: &str) -> Result<String, String> {
    let text = url.trim();
    let text = text.strip_prefix("esplora+").unwrap_or(text);
    let parsed = url::Url::parse(text).map_err(|e| format!("chain source URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("chain source URL: an Esplora API at http or https".into());
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return Err("chain source URL: no credentials, parameters or fragment".into());
    }
    Ok(text.trim_end_matches('/').to_owned())
}

/// Where a wallet of `profile` reads Bitcoin unless told: Mutinynet's own
/// Esplora, as the desktop app does; none elsewhere, the person naming one.
pub fn default_source(profile: ChainProfile) -> Option<&'static str> {
    match profile {
        ChainProfile::Mutinynet => Some("https://mutinynet.com/api"),
        _ => None,
    }
}

/// The network of a chain profile, for the addresses of its coins.
fn network(profile: ChainProfile) -> Network {
    match profile {
        ChainProfile::Core30Mainnet => Network::Bitcoin,
        ChainProfile::Core30DefaultRegtest => Network::Regtest,
        ChainProfile::Core30Signet | ChainProfile::Mutinynet => Network::Signet,
    }
}

#[derive(Default)]
struct Cache {
    tip: Option<u32>,
    hashes: BTreeMap<u32, BlockHash>,
    /// Raw blocks fetched ahead, taken once read.
    blocks: HashMap<BlockHash, Vec<u8>>,
    /// The height of the block read last, and how many are fetched at once
    /// from it: one, until blocks are read one after another.
    last: Option<u32>,
    window: usize,
}

/// What reading a block takes.
enum Plan {
    /// It was fetched ahead: its bytes.
    Fetched(Vec<u8>),
    /// Fetch these together, the block first.
    Ask(Vec<BlockHash>),
}

/// An Esplora server, read for one slice of a scan: what it learns of the
/// chain is kept for that slice only, so that a reorganization is seen by
/// the next.
pub struct Esplora<W> {
    base: String,
    profile: ChainProfile,
    wire: W,
    cache: Mutex<Cache>,
    /// A block-dn server's filters, to read a block only on a match: none,
    /// and every block is read whole.
    filters: Option<Arc<Filters>>,
    relayed: Arc<Relayed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    height: u32,
}

#[derive(Deserialize)]
struct Pending {
    txid: String,
}

impl<W: Wire> Esplora<W> {
    pub fn new(base: String, profile: ChainProfile, wire: W) -> Self {
        Self {
            base,
            profile,
            wire,
            cache: Mutex::new(Cache::default()),
            filters: None,
            relayed: Arc::default(),
        }
    }

    /// Keep the transactions its mempool lists in `relayed`, beyond this
    /// slice.
    pub fn with_relayed(mut self, relayed: Arc<Relayed>) -> Self {
        self.relayed = relayed;
        self
    }

    /// Read the filters of blocks from `filters` before the blocks.
    pub fn with_filters(mut self, filters: Option<Arc<Filters>>) -> Self {
        if let Some(filters) = &filters {
            filters.retry();
        }
        self.filters = filters;
        self
    }

    pub fn shown(&self) -> String {
        format!("esplora+{}", self.base)
    }

    /// The chain's height as last read through this source, if it was.
    pub fn cached_tip(&self) -> Option<u32> {
        self.cache().tip
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn get(&self, path: &str, max: usize) -> Result<Vec<u8>, String> {
        let url = format!("{}/{path}", self.base);
        let answer = self.wire.download(&url, max).await?;
        if answer.status != 200 {
            let said = String::from_utf8_lossy(&answer.body);
            let said: String = said.chars().take(120).collect();
            return Err(format!("{path}: HTTP {} {said}", answer.status));
        }
        Ok(answer.body)
    }

    async fn text(&self, path: &str) -> Result<String, String> {
        let body = self.get(path, MAX_SHORT).await?;
        String::from_utf8(body)
            .map(|t| t.trim().to_owned())
            .map_err(|_| format!("{path}: not text"))
    }

    /// The hash of the best chain's block at `height`, read with the nine
    /// after it: a scan asks for each in turn.
    async fn hash_at(&self, height: u32) -> Result<BlockHash, String> {
        if let Some(hash) = self.cache().hashes.get(&height) {
            return Ok(*hash);
        }
        let cached = self.cache().tip;
        let tip = match cached {
            Some(tip) => tip,
            None => self.height().await?,
        };
        if height > tip {
            return Err(format!("block {height} is past the chain's tip {tip}"));
        }
        if let Some(filters) = &self.filters {
            if let Some(hash) = self.header_hash(filters, height, tip).await {
                return Ok(hash);
            }
        }
        let start = height.saturating_add(PAGE - 1).min(tip);
        let page = self.get(&format!("blocks/{start}"), MAX_SHORT).await?;
        let listed: Vec<Listed> =
            serde_json::from_slice(&page).map_err(|e| format!("blocks/{start}: {e}"))?;
        for block in listed {
            let hash = block
                .id
                .parse::<BlockHash>()
                .map_err(|e| format!("blocks/{start}: a block hash: {e}"))?;
            self.cache().hashes.insert(block.height, hash);
        }
        if let Some(hash) = self.cache().hashes.get(&height) {
            return Ok(*hash);
        }
        let hash = self.text(&format!("block-height/{height}")).await?;
        let hash = hash
            .parse::<BlockHash>()
            .map_err(|e| format!("block {height}: {e}"))?;
        self.cache().hashes.insert(height, hash);
        Ok(hash)
    }

    /// The hash of the block at `height` from the block server's headers: a
    /// run of them from there, hashed here, each linking to the one before,
    /// and the last the hash this Esplora gives for its height (asked once a
    /// slice). All of them are then the Esplora's own, and are kept for the
    /// slice. None if the server cannot say, is behind, or its headers are not
    /// the Esplora's: the hash is then read as the Esplora gives it.
    async fn header_hash(&self, filters: &Filters, height: u32, tip: u32) -> Option<BlockHash> {
        if !filters.headers_usable() {
            return None;
        }
        let hashes = match filters.held(height) {
            Some((hashes, top, anchored)) => {
                if !anchored {
                    if !self.gives(top).await {
                        filters.reject("the last of its run is not the Esplora's");
                        return None;
                    }
                    filters.anchored();
                }
                hashes
            }
            None => {
                let last = height.saturating_add(RUN - 1).min(tip);
                let hashes = filters.run(&self.wire, height, last).await?;
                let top = (height + hashes.len() as u32 - 1, *hashes.last()?);
                if !self.gives(top).await {
                    filters.reject("the last of its run is not the Esplora's");
                    return None;
                }
                filters.hold(height, hashes.clone());
                hashes
            }
        };
        let mut cache = self.cache();
        for (at, hash) in (height..).zip(&hashes) {
            cache.hashes.insert(at, *hash);
        }
        hashes.first().copied()
    }

    /// Whether this Esplora gives `hash` for the block at `height`.
    async fn gives(&self, (height, hash): (u32, BlockHash)) -> bool {
        match self.text(&format!("block-height/{height}")).await {
            Ok(said) => said.parse::<BlockHash>() == Ok(hash),
            Err(_) => false,
        }
    }

    async fn raw(&self, hash: &BlockHash) -> Result<Vec<u8>, String> {
        self.get(&format!("block/{hash}/raw"), MAX_BLOCK).await
    }

    fn decode(hash: &BlockHash, raw: &[u8]) -> Result<Block, String> {
        let block: Block = deserialize(raw).map_err(|e| format!("not a block: {e}"))?;
        if block.block_hash() != *hash {
            return Err(format!("block {} for {hash}", block.block_hash()));
        }
        if !block.check_merkle_root() {
            return Err(format!(
                "block {hash}: its transactions are not its header's"
            ));
        }
        Ok(block)
    }

    /// The hashes of the blocks to fetch with `hash`, which is read now:
    /// those after it that are known and not fetched, as many as the scan
    /// reading blocks one after another has come to read at once.
    fn plan(&self, hash: &BlockHash) -> Plan {
        let mut cache = self.cache();
        let height = cache
            .hashes
            .iter()
            .find_map(|(height, known)| (known == hash).then_some(*height));
        cache.window = match (height, cache.last) {
            (Some(height), Some(last)) if height == last.wrapping_add(1) => {
                (cache.window * 2).clamp(1, MAX_WINDOW)
            }
            _ => 1,
        };
        cache.last = height;
        if let Some(raw) = cache.blocks.remove(hash) {
            return Plan::Fetched(raw);
        }
        let mut list = vec![*hash];
        if let Some(height) = height {
            let tip = cache.tip.unwrap_or(height);
            for next in (height + 1)..=tip.min(height.saturating_add(cache.window as u32 - 1)) {
                match cache.hashes.get(&next) {
                    Some(hash) if !cache.blocks.contains_key(hash) => list.push(*hash),
                    _ => break,
                }
            }
        }
        Plan::Ask(list)
    }

    /// The time the block at `height` claims, from its header alone.
    pub async fn time(&self, height: u32) -> Result<i64, String> {
        let hash = self.hash_at(height).await?;
        let hex = self.text(&format!("block/{hash}/header")).await?;
        let bytes = hex::decode(hex).map_err(|e| format!("a header: {e}"))?;
        let header: Header = deserialize(&bytes).map_err(|e| format!("a header: {e}"))?;
        if header.block_hash() != hash {
            return Err(format!("header {hash} does not hash to itself"));
        }
        Ok(header.time.into())
    }

    /// Whether the server serves the chain of the wallet: an error if it
    /// serves another, or could not be asked.
    pub async fn serves(&self) -> Result<(), String> {
        let genesis = self.hash_at(0).await?.to_byte_array();
        let first = match self.height().await? {
            0 => None,
            _ => Some(self.hash_at(1).await?.to_byte_array()),
        };
        match ChainProfile::identify(&genesis, first.as_ref()) {
            Some(found) if found == self.profile => Ok(()),
            Some(found) => Err(format!(
                "{} serves {found:?}, not the wallet's {:?}",
                self.shown(),
                self.profile
            )),
            None => Err(format!(
                "{} serves a chain Licash has none for",
                self.shown()
            )),
        }
    }

    /// The rate an Esplora estimates for `blocks`, in sat/vB as it says:
    /// the latest target within them, else the soonest, as the desktop's
    /// Esplora client reads it; a mempool backend's recommendations where
    /// the server serves no estimates.
    pub async fn estimate(&self, blocks: u16) -> Result<Option<FeeRate>, String> {
        // From sat/vB, rounded up in sat/kwu: none of no fee or not a number.
        let rate = |sat_per_vb: f64| {
            let per_kvb = sat_per_vb * 1e3;
            (per_kvb.is_finite() && per_kvb > 0.0)
                .then(|| FeeRate::from_sat_per_kwu((per_kvb.round().max(1.0) as u64).div_ceil(4)))
        };
        let url = format!("{}/fee-estimates", self.base);
        let answer = self.wire.download(&url, MAX_SHORT).await?;
        let rate = match answer.status {
            200 => {
                let estimates: HashMap<String, f64> = serde_json::from_slice(&answer.body)
                    .map_err(|e| format!("fee-estimates: {e}"))?;
                let mut estimates: Vec<(u16, FeeRate)> = estimates
                    .into_iter()
                    .filter_map(|(target, r)| Some((target.parse().ok()?, rate(r)?)))
                    .collect();
                estimates.sort_by_key(|(target, _)| *target);
                let within = estimates.iter().rev().find(|(target, _)| *target <= blocks);
                within.or(estimates.first()).map(|(_, r)| *r)
            }
            // What mempool's backend, which serves none, recommends.
            404 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Recommended {
                    fastest_fee: f64,
                    half_hour_fee: f64,
                    hour_fee: f64,
                    economy_fee: f64,
                }
                let fees = self.get("v1/fees/recommended", MAX_SHORT).await?;
                let fees: Recommended = serde_json::from_slice(&fees)
                    .map_err(|e| format!("v1/fees/recommended: {e}"))?;
                rate(match blocks {
                    0..=1 => fees.fastest_fee,
                    2..=3 => fees.half_hour_fee,
                    4..=6 => fees.hour_fee,
                    _ => fees.economy_fee,
                })
            }
            status => return Err(format!("fee-estimates: HTTP {status}")),
        };
        Ok(rate)
    }

    /// Hand the transaction `tx` to the network. One the server has
    /// already is no failure.
    pub async fn broadcast(&self, tx: &Transaction) -> Result<(), String> {
        let hex = bitcoin::consensus::encode::serialize_hex(tx);
        let url = format!("{}/tx", self.base);
        let answer = self.wire.post_text(&url, hex).await?;
        if (200..300).contains(&answer.status) {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&answer.body).into_owned();
        if licash_onchain::already_had(&said) {
            return Ok(());
        }
        let said: String = said.chars().take(200).collect();
        Err(format!("broadcast: HTTP {} {said}", answer.status))
    }

    /// The transactions in the server's mempool paying the output script
    /// `script`: hints, which a server may make up. A script no address
    /// names has none.
    pub async fn unconfirmed(&self, script: &ScriptBuf) -> Result<Vec<Transaction>, String> {
        let Ok(address) = Address::from_script(script, network(self.profile)) else {
            return Ok(Vec::new());
        };
        let listed = self
            .get(&format!("address/{address}/txs/mempool"), MAX_SHORT)
            .await?;
        let listed: Vec<Pending> =
            serde_json::from_slice(&listed).map_err(|e| format!("the mempool: {e}"))?;
        let mut txs = Vec::new();
        for pending in listed.into_iter().take(MAX_MEMPOOL) {
            if let Some(tx) = pending.txid.parse().ok().and_then(|t| self.relayed.get(&t)) {
                txs.push(tx);
                continue;
            }
            let raw = self
                .get(&format!("tx/{}/raw", pending.txid), MAX_SHORT)
                .await?;
            let tx: Transaction =
                deserialize(&raw).map_err(|e| format!("a relayed transaction: {e}"))?;
            if tx.compute_txid().to_string() != pending.txid {
                return Err(format!(
                    "transaction {} for {}",
                    tx.compute_txid(),
                    pending.txid
                ));
            }
            self.relayed.keep(&tx);
            txs.push(tx);
        }
        Ok(txs)
    }
}

impl<W: Wire> Blocks for Esplora<W> {
    async fn height(&self) -> Result<u32, String> {
        let height = self.text("blocks/tip/height").await?;
        let height = height
            .parse::<u32>()
            .map_err(|e| format!("the tip's height: {e}"))?;
        self.cache().tip = Some(height);
        Ok(height)
    }

    async fn hash(&self, height: u32) -> Result<BlockHash, String> {
        self.hash_at(height).await
    }

    /// An Esplora serves no filters: the block server's, if one is named
    /// and answers for this block, else none, and the wallet looks in the
    /// block whole.
    async fn filter(&self, hash: &BlockHash) -> Result<Option<Vec<u8>>, String> {
        let Some(filters) = &self.filters else {
            return Ok(None);
        };
        let (height, tip) = {
            let cache = self.cache();
            let height = (cache.hashes.iter())
                .find_map(|(height, known)| (known == hash).then_some(*height));
            (height, cache.tip)
        };
        let (Some(height), Some(tip)) = (height, tip) else {
            return Ok(None);
        };
        Ok(filters.filter(&self.wire, height, *hash, tip).await)
    }

    async fn block(&self, hash: &BlockHash) -> Result<Block, String> {
        let block = match self.plan(hash) {
            Plan::Fetched(raw) => Self::decode(hash, &raw)?,
            Plan::Ask(list) => {
                let mut answers = join_all(list.iter().map(|h| self.raw(h))).await.into_iter();
                let first = answers.next().ok_or("no block fetched")??;
                // Those fetched ahead that failed are asked again when read.
                for (ahead, answer) in list.iter().skip(1).zip(answers) {
                    if let Ok(raw) = answer {
                        self.cache().blocks.insert(*ahead, raw);
                    }
                }
                Self::decode(hash, &first)?
            }
        };
        // Read on a match of its filter: the filter is the block's, or its
        // server is not trusted again.
        if let Some(filters) = &self.filters {
            filters.check(hash, &block);
        }
        Ok(block)
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        pin::Pin,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::{Context, Poll},
    };

    use bitcoin::{
        absolute::LockTime, block::Version, blockdata::constants::genesis_block, transaction,
        Amount, CompactTarget, OutPoint, Sequence, TxIn, TxMerkleNode, TxOut, Witness,
    };

    use super::*;

    /// A chain source may let a browser keep the tip's height for hours
    /// (mutinynet.com does, four): read from that cache, the scan believes the
    /// chain stopped and never looks in the blocks since, and a coin paid and
    /// confirmed meanwhile never shows. The fetch that is not native here is
    /// held to bypass the browser's cache.
    #[test]
    fn what_the_browser_reads_of_the_chain_never_comes_from_its_cache() {
        let fetch = include_str!("fetch.rs");
        assert!(fetch.contains("set_cache(web_sys::RequestCache::NoStore)"));
    }

    /// Pending once, so that requests made together are in flight together.
    struct Yield(bool);

    impl Future for Yield {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.0 {
                return Poll::Ready(());
            }
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }

    /// A regtest chain: block `i` is at height `i`, the first with the
    /// genesis block's header, each paying `pays` (if any) in a transaction
    /// of its own.
    pub struct Chain {
        pub blocks: Vec<Block>,
    }

    pub fn paying(script: &ScriptBuf, value: u64, nonce: u32) -> Transaction {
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

    pub fn block(prev: &Block, txs: Vec<Transaction>) -> Block {
        let mut block = Block {
            header: Header {
                version: Version::from_consensus(4),
                prev_blockhash: prev.block_hash(),
                merkle_root: TxMerkleNode::all_zeros(),
                time: prev.header.time + 600,
                bits: CompactTarget::from_consensus(0x207f_ffff),
                nonce: 0,
            },
            txdata: txs,
        };
        block.header.merkle_root = block
            .compute_merkle_root()
            .unwrap_or(TxMerkleNode::all_zeros());
        block
    }

    impl Chain {
        pub fn new(n: usize) -> Self {
            let mut blocks = vec![genesis_block(Network::Regtest)];
            while blocks.len() < n {
                let tx = paying(&ScriptBuf::new(), 0, blocks.len() as u32);
                let next = block(blocks.last().unwrap(), vec![tx]);
                blocks.push(next);
            }
            Self { blocks }
        }

        pub fn mine(&mut self, txs: Vec<Transaction>) {
            let next = block(self.blocks.last().unwrap(), txs);
            self.blocks.push(next);
        }
    }

    /// An Esplora's answers over a chain, counting what it is asked.
    #[derive(Clone)]
    pub struct Fake {
        pub chain: Arc<Mutex<Chain>>,
        pub asked: Arc<Mutex<Vec<String>>>,
        pub in_flight: Arc<AtomicUsize>,
        pub most: Arc<AtomicUsize>,
        pub broken: Arc<Mutex<Option<u32>>>,
        pub posted: Arc<Mutex<Vec<String>>>,
        /// What the mempool holds, listed for the addresses its transactions pay.
        pub mempool: Arc<Mutex<Vec<Transaction>>>,
        /// The block-dn server beside it: what it serves, and how.
        pub cdn: Arc<Mutex<Cdn>>,
        /// The bytes of what was answered, both servers.
        pub bytes: Arc<AtomicUsize>,
        /// What `fee-estimates` says, JSON: not found, if none.
        pub estimates: Arc<Mutex<Option<String>>>,
        /// Whether a broadcast cannot be made.
        pub offline: Arc<std::sync::atomic::AtomicBool>,
        /// What a broadcast is refused with (an HTTP 400), if it is.
        pub refusal: Arc<Mutex<Option<String>>>,
    }

    /// Where the fake block-dn server's base is.
    pub const CDN: &str = "https://blockdn.test";

    /// How the fake block-dn server answers.
    pub enum CdnMode {
        /// The filter of each block as the chain has it.
        Honest,
        /// It refuses each request (a 503).
        Down,
        /// It does not answer: each request is given up on at the bound.
        Hang,
        /// Its filters hold only the transactions paying this script: a
        /// filter that matches what the wallet looks for, and is not its
        /// block's.
        Only(ScriptBuf),
        /// Its filters claim more elements than their size holds.
        Malformed,
    }

    /// How the fake block-dn server's headers are not the chain's.
    pub enum Headers {
        /// Each as the chain has it.
        Honest,
        /// None served: the file is not found.
        Off,
        /// The header at this height does not follow the one before.
        Unlinked(u32),
        /// The last header of every range is another block than the chain's,
        /// the run linking up to it.
        Another,
    }

    pub struct Cdn {
        pub name: &'static str,
        pub per_file: u32,
        /// How many blocks it is behind the chain.
        pub lag: u32,
        pub mode: CdnMode,
        pub headers: Headers,
    }

    impl Default for Cdn {
        fn default() -> Self {
            Self {
                name: "regtest",
                per_file: 200,
                lag: 0,
                mode: CdnMode::Honest,
                headers: Headers::Honest,
            }
        }
    }

    impl Fake {
        pub fn new(chain: Chain) -> Self {
            Self {
                chain: Arc::new(Mutex::new(chain)),
                asked: Arc::default(),
                in_flight: Arc::default(),
                most: Arc::default(),
                broken: Arc::default(),
                posted: Arc::default(),
                mempool: Arc::default(),
                cdn: Arc::default(),
                bytes: Arc::default(),
                estimates: Arc::default(),
                offline: Arc::default(),
                refusal: Arc::default(),
            }
        }

        /// The filter of the block at `height`, serialized as BIP158 says.
        fn filter_of(&self, chain: &Chain, height: u32) -> Vec<u8> {
            let block = &chain.blocks[height as usize];
            let none =
                |out: &OutPoint| Err::<ScriptBuf, _>(bitcoin::bip158::Error::UtxoMissing(*out));
            if matches!(self.cdn.lock().unwrap().mode, CdnMode::Malformed) {
                return vec![0xff; 9];
            }
            let only = match &self.cdn.lock().unwrap().mode {
                CdnMode::Only(script) => Some(script.clone()),
                _ => None,
            };
            let filter = match only {
                Some(script) => {
                    let paying =
                        |tx: &&Transaction| tx.output.iter().any(|o| o.script_pubkey == script);
                    let txdata = block.txdata.iter().filter(paying).cloned().collect();
                    let kept = Block {
                        header: block.header,
                        txdata,
                    };
                    bitcoin::bip158::BlockFilter::new_script_filter(&kept, none)
                }
                None => bitcoin::bip158::BlockFilter::new_script_filter(block, none),
            };
            filter.unwrap().content
        }

        /// The bytes `first` to `last` of the headers file `path` names, from
        /// its start up to the block the server has the last of.
        fn answer_range(&self, path: &str, first: u64, last: u64) -> Response {
            let chain = self.chain.lock().unwrap();
            let cdn = self.cdn.lock().unwrap();
            if matches!(cdn.headers, Headers::Off) {
                return Response {
                    status: 404,
                    body: b"not found".to_vec(),
                };
            }
            let start: u32 = path.strip_prefix("headers/").unwrap().parse().unwrap();
            let best = (chain.blocks.len() as u32 - 1).saturating_sub(cdn.lag);
            let mut file = Vec::new();
            for height in start..(start + 100_000).min(best + 1) {
                let mut header = chain.blocks[height as usize].header;
                if matches!(cdn.headers, Headers::Unlinked(at) if at == height) {
                    header.prev_blockhash = BlockHash::from_byte_array([5; 32]);
                }
                file.extend(serialize(&header));
            }
            let last = (last as usize).min(file.len().saturating_sub(1));
            if first as usize >= file.len() {
                return Response {
                    status: 416,
                    body: Vec::new(),
                };
            }
            let mut body = file[first as usize..=last].to_vec();
            if matches!(cdn.headers, Headers::Another) {
                // The last header of the range, as another block: its nonce.
                let end = body.len();
                body[end - 4] ^= 1;
            }
            Response { status: 206, body }
        }

        fn answer_cdn(&self, path: &str) -> Response {
            let chain = self.chain.lock().unwrap();
            let (name, per_file, lag, down) = {
                let cdn = self.cdn.lock().unwrap();
                (
                    cdn.name,
                    cdn.per_file,
                    cdn.lag,
                    matches!(cdn.mode, CdnMode::Down),
                )
            };
            let missing = Response {
                status: 404,
                body: b"not found".to_vec(),
            };
            if down {
                return Response {
                    status: 503,
                    body: b"down".to_vec(),
                };
            }
            let best = (chain.blocks.len() as u32 - 1).saturating_sub(lag);
            let ok = |body: Vec<u8>| Response { status: 200, body };
            if path == "status" {
                let said = serde_json::json!({
                    "chain_name": name, "best_filter_height": best,
                    "entries_per_filter_file": per_file,
                });
                return ok(said.to_string().into_bytes());
            }
            if let Some(height) = path.strip_prefix("filters/single/") {
                let height: u32 = height.parse().unwrap();
                return match height <= best {
                    true => ok(self.filter_of(&chain, height)),
                    false => missing,
                };
            }
            let Some(start) = path.strip_prefix("filters/") else {
                return missing;
            };
            let start: u32 = start.parse().unwrap();
            let mut file = Vec::new();
            for height in start..(start + per_file).min(best + 1) {
                let filter = self.filter_of(&chain, height);
                file.extend(serialize(&bitcoin::VarInt(filter.len() as u64)));
                file.extend(filter);
            }
            ok(file)
        }

        fn answer(&self, path: &str) -> Response {
            let chain = self.chain.lock().unwrap();
            let ok = |body: Vec<u8>| Response { status: 200, body };
            let missing = Response {
                status: 404,
                body: b"Block not found".to_vec(),
            };
            let tip = chain.blocks.len() as u32 - 1;
            if path == "blocks/tip/height" {
                return ok(tip.to_string().into_bytes());
            }
            if path == "fee-estimates" {
                if let Some(said) = self.estimates.lock().unwrap().clone() {
                    return ok(said.into_bytes());
                }
            }
            if path.starts_with("address/") && path.ends_with("/txs/mempool") {
                let address = path
                    .strip_prefix("address/")
                    .and_then(|p| p.strip_suffix("/txs/mempool"))
                    .and_then(|a| {
                        a.parse::<Address<bitcoin::address::NetworkUnchecked>>()
                            .ok()
                    })
                    .map(|a| a.assume_checked().script_pubkey());
                let listed: Vec<_> = (self.mempool.lock().unwrap().iter())
                    .filter(|tx| {
                        let paid = |o: &bitcoin::TxOut| Some(&o.script_pubkey) == address.as_ref();
                        tx.output.iter().any(paid)
                    })
                    .map(|tx| serde_json::json!({"txid": tx.compute_txid().to_string()}))
                    .collect();
                return ok(serde_json::to_vec(&listed).unwrap());
            }
            if let Some(txid) = path
                .strip_prefix("tx/")
                .and_then(|p| p.strip_suffix("/raw"))
            {
                let pool = self.mempool.lock().unwrap();
                return match pool.iter().find(|tx| tx.compute_txid().to_string() == txid) {
                    Some(tx) => ok(serialize(tx)),
                    None => missing,
                };
            }
            if let Some(start) = path.strip_prefix("blocks/") {
                let start: u32 = start.parse().unwrap();
                let listed: Vec<_> = (0..=start.min(tip))
                    .rev()
                    .take(PAGE as usize)
                    .map(|h| {
                        serde_json::json!({
                            "id": chain.blocks[h as usize].block_hash().to_string(),
                            "height": h,
                        })
                    })
                    .collect();
                return ok(serde_json::to_vec(&listed).unwrap());
            }
            if let Some(height) = path.strip_prefix("block-height/") {
                return match chain.blocks.get(height.parse::<usize>().unwrap()) {
                    Some(block) => ok(block.block_hash().to_string().into_bytes()),
                    None => missing,
                };
            }
            let Some(rest) = path.strip_prefix("block/") else {
                return missing;
            };
            let (hash, what) = rest.split_once('/').unwrap();
            let Some(height) = chain
                .blocks
                .iter()
                .position(|b| b.block_hash().to_string() == hash)
            else {
                return missing;
            };
            if *self.broken.lock().unwrap() == Some(height as u32) {
                return Response {
                    status: 500,
                    body: b"broken".to_vec(),
                };
            }
            match what {
                "raw" => ok(serialize(&chain.blocks[height])),
                "header" => ok(hex::encode(serialize(&chain.blocks[height].header)).into_bytes()),
                _ => missing,
            }
        }
    }

    impl Transport for Fake {
        async fn request(&self, _url: &str, _body: Option<Vec<u8>>) -> Result<Response, String> {
            Err("no hub".to_owned())
        }

        fn download(
            &self,
            url: &str,
            _max: usize,
        ) -> impl Future<Output = Result<Response, String>> + Send {
            let (cdn, path) = match url.strip_prefix(&format!("{CDN}/")) {
                Some(path) => (true, path.to_owned()),
                None => (
                    false,
                    url.strip_prefix("https://esplora.test/api/")
                        .unwrap()
                        .to_owned(),
                ),
            };
            let this = self.clone();
            async move {
                let asked = if cdn {
                    format!("cdn:{path}")
                } else {
                    path.clone()
                };
                this.asked.lock().unwrap().push(asked);
                let now = this.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                this.most.fetch_max(now, Ordering::SeqCst);
                Yield(false).await;
                this.in_flight.fetch_sub(1, Ordering::SeqCst);
                let answer = match cdn {
                    true => this.answer_cdn(&path),
                    false => this.answer(&path),
                };
                this.bytes.fetch_add(answer.body.len(), Ordering::SeqCst);
                Ok(answer)
            }
        }
    }

    impl Wire for Fake {
        fn bounded(
            &self,
            url: &str,
            range: Option<(u64, u64)>,
            max: usize,
            _within: Duration,
        ) -> impl Future<Output = Result<Response, String>> + Send {
            let hang = matches!(self.cdn.lock().unwrap().mode, CdnMode::Hang);
            let url = url.to_owned();
            let this = self.clone();
            async move {
                let Some(path) = url.strip_prefix(&format!("{CDN}/")) else {
                    return this.download(&url, max).await;
                };
                // A server that does not answer is given up on after the bound.
                if hang {
                    this.asked.lock().unwrap().push(format!("cdn:{path}"));
                    return Err("timed out".to_owned());
                }
                match range {
                    None => this.download(&url, max).await,
                    Some((first, last)) => {
                        this.asked
                            .lock()
                            .unwrap()
                            .push(format!("cdn:{path} bytes={first}-{last}"));
                        Yield(false).await;
                        let answer = this.answer_range(path, first, last);
                        this.bytes.fetch_add(answer.body.len(), Ordering::SeqCst);
                        Ok(answer)
                    }
                }
            }
        }

        fn post_text(
            &self,
            _url: &str,
            body: String,
        ) -> impl Future<Output = Result<Response, String>> + Send {
            let posted = self.posted.clone();
            let offline = self.offline.clone();
            let refusal = self.refusal.lock().unwrap().clone();
            async move {
                if offline.load(Ordering::SeqCst) {
                    return Err("no network".to_owned());
                }
                posted.lock().unwrap().push(body.clone());
                if let Some(refusal) = refusal {
                    return Ok(Response {
                        status: 400,
                        body: refusal.into_bytes(),
                    });
                }
                Ok(Response {
                    status: 200,
                    body: b"txid".to_vec(),
                })
            }
        }
    }

    pub fn esplora(fake: &Fake) -> Esplora<Fake> {
        Esplora::new(
            "https://esplora.test/api".into(),
            ChainProfile::Core30DefaultRegtest,
            fake.clone(),
        )
    }

    #[test]
    fn a_source_is_an_http_url_without_credentials() {
        assert_eq!(
            base("esplora+https://mutinynet.com/api/").unwrap(),
            "https://mutinynet.com/api"
        );
        assert_eq!(
            base(" http://localhost:3000 ").unwrap(),
            "http://localhost:3000"
        );
        for bad in [
            "ftp://x.test",
            "https://u:p@x.test",
            "https://x.test/?a=1",
            "nonsense",
        ] {
            assert!(base(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mutinynet_has_a_default_and_other_chains_name_theirs() {
        assert_eq!(
            default_source(ChainProfile::Mutinynet),
            Some("https://mutinynet.com/api")
        );
        assert_eq!(default_source(ChainProfile::Core30DefaultRegtest), None);
        assert_eq!(default_source(ChainProfile::Core30Signet), None);
    }

    #[tokio::test]
    async fn hashes_are_read_ten_to_a_request() {
        let fake = Fake::new(Chain::new(30));
        let chain = esplora(&fake);
        assert_eq!(chain.height().await.unwrap(), 29);
        for height in 0..25 {
            let want = fake.chain.lock().unwrap().blocks[height as usize].block_hash();
            assert_eq!(chain.hash(height).await.unwrap(), want);
        }
        let asked = fake.asked.lock().unwrap().clone();
        let pages = asked
            .iter()
            .filter(|p| p.starts_with("blocks/") && *p != "blocks/tip/height");
        // 25 hashes: three pages, not 25 requests.
        assert_eq!(pages.count(), 3, "{asked:?}");
        assert!(chain
            .hash(30)
            .await
            .unwrap_err()
            .contains("past the chain's tip"));
    }

    #[tokio::test]
    async fn blocks_read_in_turn_are_fetched_ahead_within_a_window() {
        let fake = Fake::new(Chain::new(40));
        let chain = esplora(&fake);
        chain.height().await.unwrap();
        for height in 1..=30u32 {
            let hash = chain.hash(height).await.unwrap();
            let block = chain.block(&hash).await.unwrap();
            assert_eq!(block.block_hash(), hash);
        }
        let asked = fake.asked.lock().unwrap().clone();
        let mut raw: Vec<_> = asked.iter().filter(|p| p.ends_with("/raw")).collect();
        // Each block fetched once, some of them together, a few ahead of
        // the last read.
        assert!(raw.len() >= 30, "{}", raw.len());
        raw.sort();
        raw.dedup();
        assert_eq!(
            raw.len(),
            asked.iter().filter(|p| p.ends_with("/raw")).count()
        );
        let most = fake.most.load(Ordering::SeqCst);
        assert!(most > 1 && most <= MAX_WINDOW, "{most} in flight");
    }

    #[tokio::test]
    async fn blocks_read_apart_are_fetched_alone() {
        let fake = Fake::new(Chain::new(40));
        let chain = esplora(&fake);
        chain.height().await.unwrap();
        for height in [3u32, 9, 15, 21] {
            let hash = chain.hash(height).await.unwrap();
            chain.block(&hash).await.unwrap();
        }
        let raw = fake
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.ends_with("/raw"))
            .count();
        assert_eq!(raw, 4);
        assert_eq!(fake.most.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_block_that_cannot_be_fetched_is_an_error_and_one_ahead_is_asked_again() {
        let fake = Fake::new(Chain::new(30));
        let chain = esplora(&fake);
        chain.height().await.unwrap();
        for height in 1..=3u32 {
            let hash = chain.hash(height).await.unwrap();
            chain.block(&hash).await.unwrap();
        }
        // Block 6 is within the window of block 4, which is fetched with it.
        *fake.broken.lock().unwrap() = Some(6);
        let hash = chain.hash(4).await.unwrap();
        chain.block(&hash).await.unwrap();
        let hash = chain.hash(5).await.unwrap();
        chain.block(&hash).await.unwrap();
        let hash = chain.hash(6).await.unwrap();
        let error = chain.block(&hash).await.unwrap_err();
        assert!(error.contains("HTTP 500"), "{error}");
        *fake.broken.lock().unwrap() = None;
        assert_eq!(chain.block(&hash).await.unwrap().block_hash(), hash);
    }

    #[tokio::test]
    async fn a_block_that_is_not_the_one_asked_for_is_refused() {
        let fake = Fake::new(Chain::new(10));
        let chain = esplora(&fake);
        chain.height().await.unwrap();
        let other = fake.chain.lock().unwrap().blocks[5].clone();
        fake.chain.lock().unwrap().blocks[4] = other;
        let hash = BlockHash::from_byte_array([7; 32]);
        assert!(chain.block(&hash).await.is_err());
    }

    #[tokio::test]
    async fn a_block_whose_transactions_are_not_its_headers_is_refused() {
        let fake = Fake::new(Chain::new(10));
        let chain = esplora(&fake);
        chain.height().await.unwrap();
        let hash = chain.hash(4).await.unwrap();
        // Same header, so the same hash, with another transaction in it.
        fake.chain.lock().unwrap().blocks[4].txdata[0].output[0].value = Amount::from_sat(5);
        let error = chain.block(&hash).await.unwrap_err();
        assert!(error.contains("not its header's"), "{error}");
    }

    #[tokio::test]
    async fn filters_are_none_and_the_chain_is_checked_against_the_wallets() {
        let fake = Fake::new(Chain::new(5));
        let chain = esplora(&fake);
        assert_eq!(
            chain.filter(&BlockHash::from_byte_array([1; 32])).await,
            Ok(None)
        );
        chain.serves().await.unwrap();
        let wrong = Esplora::new(
            "https://esplora.test/api".into(),
            ChainProfile::Mutinynet,
            fake.clone(),
        );
        assert!(wrong
            .serves()
            .await
            .unwrap_err()
            .contains("not the wallet's"));
    }

    #[tokio::test]
    async fn a_header_tells_the_time_of_its_block() {
        let fake = Fake::new(Chain::new(5));
        let chain = esplora(&fake);
        chain.height().await.unwrap();
        let want = i64::from(fake.chain.lock().unwrap().blocks[3].header.time);
        assert_eq!(chain.time(3).await.unwrap(), want);
    }

    #[tokio::test]
    async fn a_transaction_the_source_has_is_broadcast_all_the_same() {
        let fake = Fake::new(Chain::new(2));
        let chain = esplora(&fake);
        let tx = paying(&ScriptBuf::new(), 1, 1);
        chain.broadcast(&tx).await.unwrap();
        assert_eq!(fake.posted.lock().unwrap()[0], hex::encode(serialize(&tx)));
        // Had already, in its mempool or its chain, however it says so: as
        // Mutinynet's Esplora does of one confirmed since, its node's code.
        for had in [
            r#"sendrawtransaction RPC error: {"code":-27,"message":"Transaction outputs already in utxo set"}"#,
            "sendrawtransaction RPC error: Transaction already in block chain",
            r#"sendrawtransaction RPC error: {"code":-26,"message":"txn-already-in-mempool"}"#,
        ] {
            *fake.refusal.lock().unwrap() = Some(had.into());
            assert_eq!(chain.broadcast(&tx).await, Ok(()), "{had}");
        }
        // Refused: a failure, with why.
        let refused =
            r#"sendrawtransaction RPC error: {"code":-26,"message":"min relay fee not met"}"#;
        *fake.refusal.lock().unwrap() = Some(refused.into());
        let said = chain.broadcast(&tx).await.unwrap_err();
        assert!(
            said.contains("HTTP 400") && said.contains("min relay fee not met"),
            "{said}"
        );
    }

    #[tokio::test]
    async fn a_transaction_a_mempool_lists_is_fetched_once_across_slices() {
        let fake = Fake::new(Chain::new(2));
        // Any address's script: a P2WSH of an empty script.
        let script = ScriptBuf::new_p2wsh(&ScriptBuf::new().wscript_hash());
        let tx = paying(&script, 5_000, 3);
        fake.mempool.lock().unwrap().push(tx.clone());
        let count = |fake: &Fake, end: &str| {
            let asked = fake.asked.lock().unwrap();
            asked.iter().filter(|p| p.ends_with(end)).count()
        };
        let relayed = Arc::new(Relayed::default());
        for _ in 0..3 {
            let chain = esplora(&fake).with_relayed(relayed.clone());
            assert_eq!(
                chain.unconfirmed(&script).await.unwrap(),
                std::slice::from_ref(&tx)
            );
        }
        // Listed each slice, fetched once.
        assert_eq!((count(&fake, "/txs/mempool"), count(&fake, "/raw")), (3, 1));
        // Without what was kept, fetched again.
        let alone = esplora(&fake);
        assert_eq!(alone.unconfirmed(&script).await.unwrap(), [tx]);
        assert_eq!(count(&fake, "/raw"), 2);
    }
}
