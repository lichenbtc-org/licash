//! Bitcoin as the desktop reads it: an Esplora server or a node, which it
//! trusts for the chain, as the light client of the phones trusts none.

use std::{
    collections::HashMap,
    future::Future,
    sync::{mpsc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use bitcoin::{
    consensus::{deserialize, serialize},
    hashes::Hash,
    BlockHash, Transaction,
};
use licash::spend::ChainProfile;
use licash_chain_client::Source;
use licash_mobile::{ChainError, ChainSource, Network};

/// A chain source the mobile wallet reads Bitcoin from: its calls block,
/// each run on a runtime of its own, as the wallet calls them from its
/// blocking threads.
pub struct Chain {
    source: Source,
    runtime: tokio::runtime::Runtime,
    ahead: Mutex<Ahead>,
}

/// How many block hashes a scan walking the chain has asked ahead at once.
/// Over Tor each request takes a second or so, and a scan asks the hash of
/// every block of its batch, one after the other, then the block itself.
const HASHES_AHEAD: u32 = 16;
/// How many blocks are fetched beside the one asked for, of those walked.
const BLOCKS_AHEAD: usize = 6;
/// How long a hash asked ahead is good for: a block taken off the chain
/// meanwhile must not be answered as its best.
const HASH_FRESH: Duration = Duration::from_secs(20);
/// The most hashes remembered of a walk, past which it starts anew.
const WALKED_MOST: usize = 1024;
/// The most heights remembered of the hashes answered.
const HEIGHTS_MOST: usize = 8192;

/// What a walk along the chain asked for beyond the request it answered:
/// kept only for a request that follows it, and only once the one before
/// it was the previous block's (a lone request fetches only what it asks).
#[derive(Default)]
struct Ahead {
    /// The height whose hash was asked last.
    height: Option<u32>,
    /// Hashes fetched ahead, each answered once, until `fetched_at` plus
    /// [`HASH_FRESH`].
    hashes: HashMap<u32, BlockHash>,
    fetched_at: Option<Instant>,
    /// The hashes answered while walking, in order: the blocks that follow
    /// one are those to fetch ahead.
    walked: Vec<BlockHash>,
    /// The block asked last.
    block: Option<BlockHash>,
    /// Blocks fetched ahead, as they are serialized (a block is its hash's
    /// alone: kept however old, answered once).
    blocks: HashMap<BlockHash, Vec<u8>>,
    /// The chain's height as last read, and the heights of the hashes
    /// answered lately: what a block server's filter is asked for by.
    tip: Option<u32>,
    heights: HashMap<BlockHash, u32>,
}

fn kept(ahead: &Mutex<Ahead>) -> std::sync::MutexGuard<'_, Ahead> {
    ahead.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Chain {
    pub fn new(source: Source) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("chain")
            .enable_all()
            .build()?;
        Ok(Self {
            source,
            runtime,
            ahead: Mutex::default(),
        })
    }

    /// How it shows: its scheme, host and path, never its credentials.
    pub fn shown(&self) -> String {
        self.source.to_string()
    }

    /// Whether it serves the chain of `network`: an error if it does not,
    /// or could not be asked.
    pub fn serves(&self, network: Network) -> Result<(), ChainError> {
        let source = self.source.clone();
        let profile = self.run(async move { source.profile().await })?;
        let wanted = profile_of(network);
        if profile == wanted {
            return Ok(());
        }
        Err(failed(format!(
            "{} serves {profile:?}, not the wallet's {wanted:?}",
            self.shown()
        )))
    }

    fn run<T: Send + 'static>(
        &self,
        call: impl Future<Output = anyhow::Result<T>> + Send + 'static,
    ) -> Result<T, ChainError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.runtime.spawn(async move {
            let _ = tx.send(call.await);
        });
        match rx.recv() {
            Ok(answer) => answer.map_err(|e| failed(format!("{e:#}"))),
            Err(_) => Err(failed("the chain source stopped".into())),
        }
    }

    /// What each of `asks` answers, asked at once, in their order.
    fn together<T: Send + 'static, F>(
        &self,
        asks: impl Iterator<Item = F>,
    ) -> Result<Vec<anyhow::Result<T>>, ChainError>
    where
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let asks: Vec<_> = asks.map(|ask| self.runtime.spawn(ask)).collect();
        self.run(async move {
            let mut answers = Vec::with_capacity(asks.len());
            for ask in asks {
                answers.push(ask.await?);
            }
            Ok(answers)
        })
    }

    /// The hash of the block at `height`. Asked for the height after the
    /// last one, as a scan does for each block of its batch, the next
    /// [`HASHES_AHEAD`] are asked at once, and answered as they come.
    fn hash_of(&self, height: u32) -> Result<BlockHash, ChainError> {
        let walking = {
            let mut ahead = kept(&self.ahead);
            let walking = height.checked_sub(1).is_some() && ahead.height == height.checked_sub(1);
            ahead.height = Some(height);
            if !walking {
                ahead.hashes.clear();
                ahead.walked.clear();
            }
            let fresh = ahead.fetched_at.is_some_and(|at| at.elapsed() < HASH_FRESH);
            if let Some(hash) = ahead.hashes.remove(&height).filter(|_| fresh) {
                ahead.walked.push(hash);
                return Ok(hash);
            }
            ahead.hashes.clear();
            walking
        };
        if walking {
            if let Some(first) = self.hashes_from_headers(height)? {
                return Ok(first);
            }
        }
        let count = if walking { HASHES_AHEAD } else { 1 };
        let source = self.source.clone();
        let hashes = self.together((height..height.saturating_add(count)).map(move |h| {
            let source = source.clone();
            async move { source.hash(h).await }
        }))?;
        let mut hashes = hashes.into_iter();
        let first = hashes
            .next()
            .ok_or_else(|| failed("no block hash asked".into()))?
            .map_err(|e| failed(format!("{e:#}")))?;
        let mut ahead = kept(&self.ahead);
        ahead.heights.insert(first, height);
        // Those past the chain's tip are none: only what was found is kept.
        for (h, hash) in (height + 1..).zip(hashes) {
            match hash {
                Ok(hash) => {
                    ahead.heights.insert(hash, h);
                    ahead.hashes.insert(h, hash)
                }
                Err(_) => break,
            };
        }
        if ahead.heights.len() > HEIGHTS_MOST {
            ahead.heights.clear();
        }
        ahead.fetched_at = Some(Instant::now());
        if ahead.walked.len() > WALKED_MOST {
            ahead.walked.clear();
        }
        ahead.walked.push(first);
        Ok(first)
    }

    /// The hash of the block at `height`, and those after it (up to a run
    /// of 2,000, the tip's last) kept for the walk, from a block server's
    /// headers: 80 bytes a block in a range, in place of a request each.
    /// They are the source's own hashes once linked and the last is found
    /// the source's ([`Source::hashes`]). None if there is no block server,
    /// the tip is not known, or it cannot say: the source is asked for each.
    fn hashes_from_headers(&self, height: u32) -> Result<Option<BlockHash>, ChainError> {
        if self.source.blockdn().is_none() {
            return Ok(None);
        }
        let Some(tip) = kept(&self.ahead).tip.filter(|tip| *tip >= height) else {
            return Ok(None);
        };
        let last = height
            .saturating_add(licash_blockdn::headers::RUN - 1)
            .min(tip);
        let source = self.source.clone();
        let Some(hashes) = self.run(async move { Ok(source.hashes(height, last).await) })? else {
            return Ok(None);
        };
        let mut ahead = kept(&self.ahead);
        for (h, hash) in (height..).zip(&hashes) {
            ahead.heights.insert(*hash, h);
            if h > height {
                ahead.hashes.insert(h, *hash);
            }
        }
        if ahead.heights.len() > HEIGHTS_MOST {
            ahead.heights.clear();
        }
        ahead.fetched_at = Some(Instant::now());
        if ahead.walked.len() > WALKED_MOST {
            ahead.walked.clear();
        }
        let first = hashes[0];
        ahead.walked.push(first);
        Ok(Some(first))
    }
}

fn failed(reason: String) -> ChainError {
    ChainError::Failed { reason }
}

fn block_hash(hash: &[u8]) -> Result<BlockHash, ChainError> {
    let bytes: [u8; 32] = hash
        .try_into()
        .map_err(|_| failed(format!("a block hash of {} bytes", hash.len())))?;
    Ok(BlockHash::from_byte_array(bytes))
}

/// The checkpoint profile of the chain of `network`.
pub fn profile_of(network: Network) -> ChainProfile {
    match network {
        Network::Bitcoin => ChainProfile::Core30Mainnet,
        Network::Signet => ChainProfile::Core30Signet,
        Network::Mutinynet => ChainProfile::Mutinynet,
        Network::Regtest => ChainProfile::Core30DefaultRegtest,
    }
}

/// Where a wallet of `network` reads Bitcoin unless told: Mutinynet's own
/// Esplora; none elsewhere, the user naming theirs (on regtest, the chain
/// is theirs alone).
pub fn default_source(network: Network) -> Option<&'static str> {
    match network {
        Network::Mutinynet => Some("esplora+https://mutinynet.com/api"),
        Network::Bitcoin | Network::Signet | Network::Regtest => None,
    }
}

impl ChainSource for Chain {
    fn height(&self) -> Result<u32, ChainError> {
        let source = self.source.clone();
        let height = self.run(async move { Ok(source.tip().await?.height) })?;
        kept(&self.ahead).tip = Some(height);
        Ok(height)
    }

    fn hash(&self, height: u32) -> Result<Vec<u8>, ChainError> {
        Ok(self.hash_of(height)?.to_byte_array().to_vec())
    }

    fn time(&self, height: u32) -> Result<i64, ChainError> {
        let hash = self.hash_of(height)?;
        let source = self.source.clone();
        self.run(async move { Ok(source.header(&hash).await?.time.into()) })
    }

    fn header(&self, height: u32) -> Result<Vec<u8>, ChainError> {
        let hash = self.hash_of(height)?;
        let source = self.source.clone();
        self.run(async move { Ok(serialize(&source.header(&hash).await?)) })
    }

    /// None (no bytes) from Esplora, unless a block server is named beside
    /// it: its filter of the block, if it has one; else the wallet looks in
    /// the block whole.
    fn filter(&self, hash: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let hash = block_hash(&hash)?;
        if self.source.blockdn().is_some() {
            let (height, tip) = {
                let ahead = kept(&self.ahead);
                (ahead.heights.get(&hash).copied(), ahead.tip)
            };
            let (Some(height), Some(tip)) = (height, tip) else {
                return Ok(Vec::new());
            };
            let source = self.source.clone();
            let filter = self.run(async move { Ok(source.filter_at(height, &hash, tip).await) })?;
            return Ok(filter.unwrap_or_default());
        }
        let source = self.source.clone();
        self.run(async move { Ok(source.filter(&hash).await?.unwrap_or_default()) })
    }

    /// The block of `hash`, whole. Asked for the block after the last one
    /// of those whose hashes were walked (a scan looking in each), the next
    /// `BLOCKS_AHEAD` are fetched beside it, at once.
    fn block(&self, hash: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let hash = block_hash(&hash)?;
        let next: Vec<BlockHash> = {
            let mut ahead = kept(&self.ahead);
            let at = ahead.walked.iter().position(|h| *h == hash);
            let walking = match (at, ahead.block) {
                (Some(at), Some(last)) => at > 0 && ahead.walked[at - 1] == last,
                _ => false,
            };
            ahead.block = Some(hash);
            if let Some(bytes) = ahead.blocks.remove(&hash) {
                return Ok(bytes);
            }
            ahead.blocks.clear();
            match at.filter(|_| walking) {
                Some(at) => ahead.walked[at + 1..]
                    .iter()
                    .take(BLOCKS_AHEAD)
                    .copied()
                    .collect(),
                None => Vec::new(),
            }
        };
        let source = self.source.clone();
        let blocks = self.together(std::iter::once(hash).chain(next).map(move |h| {
            let source = source.clone();
            async move { source.block(&h).await }
        }))?;
        let mut blocks = blocks.into_iter();
        let first = blocks
            .next()
            .ok_or_else(|| failed("no block asked".into()))?
            .map_err(|e| failed(format!("{e:#}")))?;
        let mut ahead = kept(&self.ahead);
        let more = blocks.flatten().map(|b| (b.block_hash(), serialize(&b)));
        ahead.blocks.extend(more);
        Ok(serialize(&first))
    }

    fn broadcast(&self, tx: Vec<u8>) -> Result<(), ChainError> {
        let tx: Transaction =
            deserialize(&tx).map_err(|e| failed(format!("a transaction: {e}")))?;
        let source = self.source.clone();
        self.run(async move { source.broadcast(&tx).await.map(|_| ()) })
    }

    /// None: payments on their way show once in a block.
    fn unconfirmed(&self, _script: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        Ok(Vec::new())
    }
}
