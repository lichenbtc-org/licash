//! A block-dn server (block-dn.org) beside an Esplora: its compact block
//! filters (BIP158), so that a block is fetched only when its filter
//! matches, and its headers, whose hashes are the Esplora's own once each
//! links to the one before and the last is what the Esplora gives for its
//! height. What a reader may trust of it, and what it reads (names, files,
//! linkage, the output check), is [`licash_blockdn`]'s, which the web wallet
//! reads the same way.
//!
//! The server is trusted for the chain as the Esplora is: a lying filter can
//! hide a payment, as a lying Esplora can, not invent one. Each block
//! fetched on a match is checked against the filter that matched it, and
//! a server whose filter does not hold its block's outputs is not used again.
//! A server that cannot be reached, serves another chain, or lags the block
//! asked for is not used for that block: it is read whole, from the Esplora.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use bitcoin::{Block, BlockHash};
use licash::spend::ChainProfile;
use licash_blockdn::{
    headers::{self, HEADER, PER_FILE, RUN},
    holds_outputs, parse_file, sound, Status, Unfit, FILE_FROM, MAX_FILE, MAX_FILTER, MAX_SHORT,
    REORG_SAFE,
};

/// How long a server that did not answer is left alone.
const REST: Duration = Duration::from_secs(30);

/// How long before its status is read again, for a block past what it said
/// it has.
const STATUS_FRESH: Duration = Duration::from_secs(10);

/// The most filters served and not yet checked against their block at once.
const MAX_SERVED: usize = 64;

#[derive(Default)]
struct State {
    status: Option<(Status, Instant)>,
    /// The filters of blocks well buried, by height, from the last file.
    window: BTreeMap<u32, Vec<u8>>,
    /// The filters handed out, by block, until the block is read.
    served: HashMap<BlockHash, Vec<u8>>,
    /// The last hash of the last run of headers found to be the Esplora's.
    verified: Option<(u32, BlockHash)>,
    /// It did not answer: left alone until then.
    rest_until: Option<Instant>,
    /// Its headers were not the chain's or could not be had: not asked for
    /// them until then, its filters as ever.
    headers_rest_until: Option<Instant>,
}

/// The block-dn server at `base`, and what has been read of it.
pub struct BlockDn {
    base: String,
    profile: ChainProfile,
    state: Mutex<State>,
    /// It said what the blocks do not, or serves another chain: not asked
    /// again.
    distrusted: AtomicBool,
}

impl BlockDn {
    pub fn new(base: &str, profile: ChainProfile) -> anyhow::Result<Self> {
        Ok(Self {
            base: licash_blockdn::base(base).map_err(anyhow::Error::msg)?,
            profile,
            state: Mutex::default(),
            distrusted: AtomicBool::new(false),
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Whether it said what the blocks do not, or serves another chain.
    pub fn distrusted(&self) -> bool {
        self.distrusted.load(Ordering::Relaxed)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether to ask it now.
    fn usable(&self) -> bool {
        !self.distrusted()
            && !self
                .state()
                .rest_until
                .is_some_and(|until| Instant::now() < until)
    }

    fn rest(&self, why: impl std::fmt::Display) {
        tracing::info!(source = %self.base, "block server: {why}");
        self.state().rest_until = Some(Instant::now() + REST);
    }

    /// Whether to ask it for headers now.
    fn headers_usable(&self) -> bool {
        self.usable()
            && !self
                .state()
                .headers_rest_until
                .is_some_and(|until| Instant::now() < until)
    }

    fn rest_headers(&self, why: impl std::fmt::Display) {
        tracing::info!(source = %self.base, "block server: {why}");
        self.state().headers_rest_until = Some(Instant::now() + REST);
    }

    /// GET `url` (the bytes `range` of it, first and last, if asked): its
    /// status and its body of at most `limit` bytes.
    async fn fetch(
        &self,
        client: &reqwest::Client,
        url: &str,
        range: Option<(u64, u64)>,
        limit: usize,
    ) -> anyhow::Result<(u16, Vec<u8>)> {
        let mut request = client.get(url);
        if let Some((first, last)) = range {
            request = request.header(reqwest::header::RANGE, format!("bytes={first}-{last}"));
        }
        let response = request
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("{}", crate::failed(e)))?;
        let status = response.status().as_u16();
        Ok((status, crate::body(response, limit).await?))
    }

    /// What the server says of itself, read once and found to be of the
    /// wallet's chain; again once `STATUS_FRESH` is past, if `past` is a
    /// block it did not have.
    async fn status(&self, client: &reqwest::Client, past: Option<u32>) -> Option<Status> {
        if let Some((status, at)) = self.state().status {
            let stale = past.is_some_and(|h| h > status.best) && at.elapsed() >= STATUS_FRESH;
            if !stale {
                return Some(status);
            }
        }
        let url = format!("{}/status", self.base);
        let (code, body) = match self.fetch(client, &url, None, MAX_SHORT).await {
            Ok(answer) => answer,
            Err(e) => {
                self.rest(format!("status: {e:#}"));
                return None;
            }
        };
        if code != 200 {
            self.rest(format!("status: HTTP {code}"));
            return None;
        }
        match Status::read(&body, self.profile) {
            Ok(status) => {
                self.state().status = Some((status, Instant::now()));
                Some(status)
            }
            Err(Unfit::Unreadable(e)) => {
                self.rest(format!("status: {e}"));
                None
            }
            Err(Unfit::Chain(other)) => {
                tracing::warn!(
                    source = %self.base,
                    "block server serves {other}, not {}: not used",
                    licash_blockdn::chain_name(self.profile)
                );
                self.distrusted.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    /// The filter of the block `hash` at `height`, `tip` being the chain's
    /// height: none if the server cannot say, and the block is then read
    /// whole.
    pub async fn filter(
        &self,
        client: &reqwest::Client,
        height: u32,
        hash: &BlockHash,
        tip: u32,
    ) -> Option<Vec<u8>> {
        if !self.usable() {
            return None;
        }
        let status = self.status(client, Some(height)).await?;
        if height > status.best {
            return None;
        }
        let kept = self.state().window.get(&height).cloned();
        let filter = match kept {
            Some(filter) => filter,
            None if tip.saturating_sub(height) >= FILE_FROM => {
                self.file(client, height, tip, status).await?
            }
            None => self.single(client, height).await?,
        };
        if !sound(&filter) {
            tracing::warn!(
                source = %self.base, %hash,
                "block server: a filter claiming more elements than it can hold: not used again"
            );
            self.distrusted.store(true, Ordering::Relaxed);
            let mut state = self.state();
            state.window.clear();
            state.served.clear();
            return None;
        }
        let mut state = self.state();
        if state.served.len() >= MAX_SERVED {
            state.served.clear();
        }
        state.served.insert(*hash, filter.clone());
        Some(filter)
    }

    /// The filters of the file holding `height`, those of blocks buried at
    /// least [`REORG_SAFE`] deep from `height` on kept, and the filter of
    /// `height`.
    async fn file(
        &self,
        client: &reqwest::Client,
        height: u32,
        tip: u32,
        status: Status,
    ) -> Option<Vec<u8>> {
        let start = height - height % status.per_file;
        let url = format!("{}/filters/{start}", self.base);
        let filters = match self.fetch(client, &url, None, MAX_FILE).await {
            Ok((200, body)) => parse_file(&body, status.per_file),
            Ok((code, _)) => Err(format!("HTTP {code}")),
            Err(e) => Err(format!("{e:#}")),
        };
        let filters = match filters {
            Ok(filters) => filters,
            Err(e) => {
                self.rest(format!("filters {start}: {e}"));
                return None;
            }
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
    async fn single(&self, client: &reqwest::Client, height: u32) -> Option<Vec<u8>> {
        let url = format!("{}/filters/single/{height}", self.base);
        match self.fetch(client, &url, None, MAX_SHORT).await {
            Ok((200, body)) if !body.is_empty() && body.len() <= MAX_FILTER => Some(body),
            // Not indexed yet: the block is read whole, the server is not down.
            Ok((404, _)) => None,
            Ok((code, _)) => {
                self.rest(format!("filter {height}: HTTP {code}"));
                None
            }
            Err(e) => {
                self.rest(format!("filter {height}: {e:#}"));
                None
            }
        }
    }

    /// The block `hash` was fetched on a match of its filter: whether the
    /// filter is the block's (it holds every output script, as BIP158 says it
    /// must). One that does not is not trusted again.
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

    /// The hashes of the blocks `first` to `last` (at most [`RUN`] of them,
    /// within a file of headers) from the server's headers, each linking to
    /// the one before, the first to the last run's end if it follows it:
    /// the chain's only once the last is found the chain source's
    /// ([`BlockDn::found`]; [`BlockDn::unfit`] if it is not). None if the
    /// server cannot say, or they do not link.
    pub async fn run(
        &self,
        client: &reqwest::Client,
        first: u32,
        last: u32,
    ) -> Option<Vec<BlockHash>> {
        if !self.headers_usable() {
            return None;
        }
        let start = first - first % PER_FILE;
        let last = last
            .min(start + PER_FILE - 1)
            .min(first.saturating_add(RUN - 1));
        let url = format!("{}/headers/{start}", self.base);
        let (from, to) = (
            u64::from(first - start) * HEADER as u64,
            u64::from(last - start + 1) * HEADER as u64 - 1,
        );
        let max = (to - from + 1) as usize;
        let body = match self.fetch(client, &url, Some((from, to)), max).await {
            Ok((206, body)) => body,
            Ok((code, _)) => {
                self.rest_headers(format!("headers {first}: HTTP {code}"));
                return None;
            }
            Err(e) => {
                self.rest_headers(format!("headers {first}: {e:#}"));
                return None;
            }
        };
        let before = match self.state().verified {
            Some((at, hash)) if at + 1 == first => Some(hash),
            _ => None,
        };
        let linked = headers::parse(&body).and_then(|run| headers::link(&run, before));
        match linked {
            Ok(hashes) if !hashes.is_empty() => Some(hashes),
            Ok(_) => {
                self.rest_headers(format!("headers {first}: none"));
                None
            }
            Err(e) => self.unfit(format!("headers {first}: {e}")),
        }
    }

    /// The run ending at `hash`, block `height`, is the chain source's.
    pub fn found(&self, height: u32, hash: BlockHash) {
        self.state().verified = Some((height, hash));
    }

    /// Its headers are not the chain source's: none held, none asked for a while.
    pub fn unfit<R>(&self, why: String) -> Option<R> {
        tracing::warn!(source = %self.base, "block server: its headers are not used: {why}");
        let mut state = self.state();
        state.verified = None;
        state.headers_rest_until = Some(Instant::now() + REST);
        None
    }
}
