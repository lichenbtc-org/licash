//! Compact block filters (BIP158) from a block-dn server, as the Android app
//! reads them (`apps/mobile/chain`): the wallet matches what it looks for
//! against a block's filter and fetches the block, from the Esplora, only on a
//! match. A filter is a few bytes where a block is kilobytes, and a file of
//! them stands for two thousand blocks: a day's catch-up on mutinynet is a
//! file instead of thousands of block requests.
//!
//! The server is trusted for the chain as the Esplora is, and no more: a
//! lying filter can only hide a payment, as a lying Esplora can. Each block
//! fetched on a match is checked against the filter that matched it (the
//! filter must hold every output script of the block): one that does not
//! is not trusted again for the session, and the wallet reads whole blocks.
//! A server that cannot be reached, serves another chain, or lags the block
//! asked for is not used for that block: the wallet reads it whole.
//!
//! Filters of blocks within [`REORG_SAFE`] of the tip are asked one by one
//! and never kept: a block there may be replaced by a reorganization.
//!
//! The same server's headers give the hashes of the blocks, which the
//! Esplora gives ten at a time with more than four kilobytes a page: a header
//! is 80 bytes, and a range of them one request ([`crate::headers`]). They are
//! no more trusted than the Esplora's own hashes, since each run must link
//! block to block, end at the hash the Esplora gives for the same height
//! (read once a slice), and, where the run follows the last, start from the
//! hash it ended at: a run that does not is not used for the slice, and the
//! Esplora's pages are read.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard, PoisonError,
    },
};

use bitcoin::{Block, BlockHash};
use licash::spend::ChainProfile;
use licash_blockdn::{
    headers::{self, HEADER, PER_FILE},
    holds_outputs, parse_file, Status, Unfit, FILE_FROM, MAX_FILE, MAX_FILTER, MAX_SHORT,
    REORG_SAFE,
};
use licash_wallet::Transport;

use crate::esplora::Wire;

/// The most filters served and not yet checked against their block at once.
const MAX_SERVED: usize = 64;

#[derive(Default)]
struct State {
    status: Option<Status>,
    /// The filters of blocks well buried, by height, from the last file.
    window: BTreeMap<u32, Vec<u8>>,
    /// The filters handed out, by block, until the block is read.
    served: HashMap<BlockHash, Vec<u8>>,
    /// The hashes of a run of blocks from the server's headers, and the last
    /// of them found to be the Esplora's.
    run: Option<(u32, Vec<BlockHash>)>,
    verified: Option<(u32, BlockHash)>,
}

/// A block-dn server the wallet reads filters from, and what it has read.
pub struct Filters {
    base: String,
    profile: ChainProfile,
    state: Mutex<State>,
    /// It did not answer lately: not asked again until the next slice.
    down: AtomicBool,
    /// It said what the blocks do not: not asked again for the session.
    distrusted: AtomicBool,
    /// Its status was read again in this slice, a block past what it had
    /// said it had: once a slice.
    refreshed: AtomicBool,
    /// Its headers were not the chain's, or could not be read, in this
    /// slice: the Esplora's hashes are read instead.
    headers_off: AtomicBool,
    /// The run held was found to end at the Esplora's hash in this slice.
    anchored: AtomicBool,
}

impl Filters {
    pub fn new(base: String, profile: ChainProfile) -> Self {
        Self {
            base,
            profile,
            state: Mutex::default(),
            down: AtomicBool::new(false),
            distrusted: AtomicBool::new(false),
            refreshed: AtomicBool::new(false),
            headers_off: AtomicBool::new(false),
            anchored: AtomicBool::new(false),
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Whether it said what the blocks do not.
    pub fn distrusted(&self) -> bool {
        self.distrusted.load(Ordering::Relaxed)
    }

    /// A new slice of the scan begins: a server that did not answer is asked
    /// again.
    pub fn retry(&self) {
        self.down.store(false, Ordering::Relaxed);
        self.refreshed.store(false, Ordering::Relaxed);
        self.headers_off.store(false, Ordering::Relaxed);
        self.anchored.store(false, Ordering::Relaxed);
    }

    /// Whether the server's headers may give the hashes of blocks now.
    pub fn headers_usable(&self) -> bool {
        !self.distrusted()
            && !self.down.load(Ordering::Relaxed)
            && !self.headers_off.load(Ordering::Relaxed)
    }

    /// The hashes of the run held from `height` on, if it holds `height`,
    /// the last of them, and whether the run was found the Esplora's in this
    /// slice.
    pub fn held(&self, height: u32) -> Option<(Vec<BlockHash>, (u32, BlockHash), bool)> {
        let state = self.state();
        let (first, hashes) = state.run.as_ref()?;
        let index = usize::try_from(height.checked_sub(*first)?).ok()?;
        let tail = hashes.get(index..).filter(|t| !t.is_empty())?;
        let top = (first + hashes.len() as u32 - 1, *hashes.last()?);
        Some((tail.to_vec(), top, self.anchored.load(Ordering::Relaxed)))
    }

    /// The run held ends at the Esplora's hash.
    pub fn anchored(&self) {
        self.anchored.store(true, Ordering::Relaxed);
    }

    /// The run `hashes` from `first` is the Esplora's up to its last, which
    /// the next run may start from.
    pub fn hold(&self, first: u32, hashes: Vec<BlockHash>) {
        let top = first + hashes.len() as u32 - 1;
        let mut state = self.state();
        state.verified = hashes.last().map(|hash| (top, *hash));
        state.run = Some((first, hashes));
        self.anchored.store(true, Ordering::Relaxed);
    }

    /// Its headers were not the chain's: none held, none read again until the
    /// next slice.
    pub fn reject(&self, why: impl std::fmt::Display) {
        tracing::warn!(source = %self.base, "block server: its headers are not used: {why}");
        let mut state = self.state();
        state.run = None;
        state.verified = None;
        self.headers_off.store(true, Ordering::Relaxed);
    }

    /// The hashes of the blocks `first` to `last` from the server's headers,
    /// each linking to the one before, and the first to the last run's end
    /// if it follows it: none if it cannot say. They are the chain's only
    /// once the last is found the Esplora's ([`Filters::hold`]).
    pub async fn run<T: Wire>(&self, wire: &T, first: u32, last: u32) -> Option<Vec<BlockHash>> {
        let start = first - first % PER_FILE;
        let last = last.min(start + PER_FILE - 1);
        let url = format!("{}/headers/{start}", self.base);
        let (from, to) = (
            u64::from(first - start) * HEADER as u64,
            u64::from(last - start + 1) * HEADER as u64 - 1,
        );
        let max = (to - from + 1) as usize;
        let answer = match wire.range(&url, from, to, max).await {
            Ok(answer) if answer.status == 206 && answer.body.len() <= max => answer,
            // Past the end of what it has, or no ranges served: not used.
            Ok(answer) => {
                return self.headers_fail(format!("headers {first}: HTTP {}", answer.status))
            }
            Err(e) => return self.headers_fail(format!("headers {first}: {e}")),
        };
        let before = match self.state().verified {
            Some((at, hash)) if at + 1 == first => Some(hash),
            _ => None,
        };
        let linked = headers::parse(&answer.body).and_then(|run| headers::link(&run, before));
        match linked {
            Ok(hashes) if !hashes.is_empty() => Some(hashes),
            Ok(_) => self.headers_fail(format!("headers {first}: none")),
            Err(e) => {
                self.reject(format!("headers {first}: {e}"));
                None
            }
        }
    }

    fn headers_fail<R>(&self, why: String) -> Option<R> {
        tracing::info!(source = %self.base, "block server: {why}");
        self.headers_off.store(true, Ordering::Relaxed);
        None
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, why: impl std::fmt::Display) {
        tracing::info!(source = %self.base, "block server: {why}");
        self.down.store(true, Ordering::Relaxed);
    }

    /// The filter of the block `hash` at `height`, `tip` being the chain's
    /// height as the wallet reads it: none if the server cannot say, and the
    /// block is then read whole.
    pub async fn filter<T: Transport>(
        &self,
        wire: &T,
        height: u32,
        hash: BlockHash,
        tip: u32,
    ) -> Option<Vec<u8>> {
        if self.distrusted() || self.down.load(Ordering::Relaxed) {
            return None;
        }
        let mut status = self.status(wire).await?;
        if height > status.best {
            // Past what it had when it was read: it may have it now.
            if self.refreshed.swap(true, Ordering::Relaxed) {
                return None;
            }
            self.state().status = None;
            status = self.status(wire).await?;
            if height > status.best {
                return None;
            }
        }
        let kept = self.state().window.get(&height).cloned();
        let filter = match kept {
            Some(filter) => filter,
            None if tip.saturating_sub(height) >= FILE_FROM => {
                self.file(wire, height, tip, status).await?
            }
            None => self.single(wire, height).await?,
        };
        let mut state = self.state();
        if state.served.len() >= MAX_SERVED {
            state.served.clear();
        }
        state.served.insert(hash, filter.clone());
        Some(filter)
    }

    /// What the server says of itself, asked once and found to be of the
    /// wallet's chain.
    async fn status<T: Transport>(&self, wire: &T) -> Option<Status> {
        if let Some(status) = self.state().status {
            return Some(status);
        }
        let url = format!("{}/status", self.base);
        let answer = match wire.download(&url, MAX_SHORT).await {
            Ok(answer) if answer.status == 200 => answer,
            Ok(answer) => return self.fail_with(format!("status: HTTP {}", answer.status)),
            Err(e) => return self.fail_with(format!("status: {e}")),
        };
        let status = match Status::read(&answer.body, self.profile) {
            Ok(status) => status,
            Err(Unfit::Unreadable(e)) => return self.fail_with(format!("status: {e}")),
            Err(Unfit::Chain(other)) => {
                tracing::warn!(
                    source = %self.base,
                    "block server serves {other}, not {}: not used",
                    licash_blockdn::chain_name(self.profile)
                );
                self.distrusted.store(true, Ordering::Relaxed);
                return None;
            }
        };
        self.state().status = Some(status);
        Some(status)
    }

    fn fail_with<R>(&self, why: String) -> Option<R> {
        self.fail(why);
        None
    }

    /// The filters of the file holding `height`, those of blocks buried at
    /// least [`REORG_SAFE`] deep from `height` on kept, and the filter of
    /// `height`.
    async fn file<T: Transport>(
        &self,
        wire: &T,
        height: u32,
        tip: u32,
        status: Status,
    ) -> Option<Vec<u8>> {
        let start = height - height % status.per_file;
        let url = format!("{}/filters/{start}", self.base);
        let answer = match wire.download(&url, MAX_FILE).await {
            Ok(answer) if answer.status == 200 => answer,
            Ok(answer) => {
                return self.fail_with(format!("filters {start}: HTTP {}", answer.status))
            }
            Err(e) => return self.fail_with(format!("filters {start}: {e}")),
        };
        let filters = match parse_file(&answer.body, status.per_file) {
            Ok(filters) => filters,
            Err(e) => return self.fail_with(format!("filters {start}: {e}")),
        };
        let buried = tip.saturating_sub(REORG_SAFE);
        let mut state = self.state();
        state.window = (start..)
            .zip(filters)
            .filter(|(at, _)| (height..=buried).contains(at))
            .collect();
        state.window.get(&height).cloned()
    }

    /// The filter of the block at `height` alone: of a block near the tip,
    /// or when only a few are wanted.
    async fn single<T: Transport>(&self, wire: &T, height: u32) -> Option<Vec<u8>> {
        let url = format!("{}/filters/single/{height}", self.base);
        let answer = match wire.download(&url, MAX_SHORT).await {
            Ok(answer) => answer,
            Err(e) => return self.fail_with(format!("filter {height}: {e}")),
        };
        match answer.status {
            200 if !answer.body.is_empty() && answer.body.len() <= MAX_FILTER => Some(answer.body),
            // Not indexed yet: the block is read whole, the server is not down.
            404 => None,
            200 => self.fail_with(format!("filter {height}: an empty or oversized answer")),
            other => self.fail_with(format!("filter {height}: HTTP {other}")),
        }
    }

    /// The block `hash` was fetched on a match of its filter: whether the
    /// filter is the block's (it holds every output script, as BIP158 says
    /// it must). One that does not is not trusted again for the session.
    pub fn check(&self, hash: &BlockHash, block: &Block) {
        let Some(filter) = self.state().served.remove(hash) else {
            return;
        };
        if !holds_outputs(&filter, hash, block) {
            tracing::warn!(
                source = %self.base, %hash,
                "block server: a filter that does not hold its block's outputs: not used again"
            );
            self.distrusted.store(true, Ordering::Relaxed);
            let mut state = self.state();
            state.window.clear();
            state.served.clear();
        }
    }
}
