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
    time::Duration,
};

use bitcoin::{Block, BlockHash};
use licash::spend::ChainProfile;
use licash_blockdn::{
    headers::{self, HEADER, PER_FILE},
    holds_outputs, parse_file, sound, Status, Unfit, FILE_FROM, MAX_FILE, MAX_FILTER, MAX_SHORT,
    REORG_SAFE,
};
use licash_wallet::{timer::Instant, Response};

use crate::esplora::Wire;

/// How long a request to the server is waited on: a file of 2,000 filters is
/// about half a megabyte, and a run of headers 160 KB. A server that does not
/// answer within it has failed, and is left alone for a while
/// ([`cooldown`]): the wallet's usual minute, every slice, would hold the
/// scan back by that much each time.
pub const WITHIN: Duration = Duration::from_secs(20);

/// How long a server that failed is left alone: this the first time, twice as
/// long each time it fails again, up to [`COOLEST`].
const COOL: Duration = Duration::from_secs(30);
const COOLEST: Duration = Duration::from_secs(600);

/// How long a server is left alone after its `failures`th failure in a row.
pub fn cooldown(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    COOL.saturating_mul(1 << doublings).min(COOLEST)
}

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
    /// How many requests failed in a row (no answer, or the server's own
    /// failure), and until when it is left alone for the last.
    failures: u32,
    cool_until: Option<Instant>,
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
    /// Time moved on, in the tests, for the cooldowns.
    #[cfg(test)]
    skew: std::sync::atomic::AtomicU64,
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
            #[cfg(test)]
            skew: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn now(&self) -> Instant {
        #[cfg(test)]
        return Instant::now() + Duration::from_millis(self.skew.load(Ordering::Relaxed));
        #[cfg(not(test))]
        Instant::now()
    }

    /// Time moves on by `by`, for the cooldowns.
    #[cfg(test)]
    pub fn advance(&self, by: Duration) {
        self.skew
            .fetch_add(by.as_millis() as u64, Ordering::Relaxed);
    }

    /// Whether the server failed lately and is left alone: the blocks and the
    /// Esplora's pages are read.
    pub fn cooling(&self) -> bool {
        let now = self.now();
        self.state().cool_until.is_some_and(|until| now < until)
    }

    /// A request got no answer, or the server's own failure: it is left alone
    /// for [`cooldown`]. Until it answers.
    fn server_failed(&self, why: impl std::fmt::Display) {
        let until = self.now();
        let mut state = self.state();
        state.failures = state.failures.saturating_add(1);
        let wait = cooldown(state.failures);
        state.cool_until = Some(until + wait);
        tracing::info!(
            source = %self.base, failures = state.failures,
            "block server: {why}: left alone for {} s", wait.as_secs()
        );
    }

    /// The server answered: whatever it was, it is not failing.
    fn answered(&self) {
        let mut state = self.state();
        state.failures = 0;
        state.cool_until = None;
    }

    /// What `got` of a request to the server says of it: its answer if it
    /// answered, however it said no (a block it has not, a range it cannot
    /// serve); none if it did not answer in time, could not be reached or failed
    /// (5xx, or told us to slow down), when it is left alone for a while.
    fn judged(&self, what: &str, got: Result<Response, String>) -> Option<Response> {
        match got {
            Ok(answer) if answer.status < 500 && answer.status != 429 => {
                self.answered();
                Some(answer)
            }
            Ok(answer) => {
                self.server_failed(format!("{what}: HTTP {}", answer.status));
                None
            }
            Err(e) => {
                self.server_failed(format!("{what}: {e}"));
                None
            }
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Whether it said what the blocks do not.
    pub fn distrusted(&self) -> bool {
        self.distrusted.load(Ordering::Relaxed)
    }

    /// A new slice of the scan begins: a server that said no to one request,
    /// and one that is behind, is asked again. (One that failed is left alone
    /// until its cooldown is over.)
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
            && !self.cooling()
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
        // Past the last block it said it had: not asked, its answer a 416
        // each slice near the tip. Its status, read again when a filter is
        // past it ([`Filters::filter`]), says when it has caught up.
        if self
            .state()
            .status
            .is_some_and(|status| first > status.best)
        {
            self.headers_off.store(true, Ordering::Relaxed);
            return None;
        }
        let start = first - first % PER_FILE;
        let last = last.min(start + PER_FILE - 1);
        let url = format!("{}/headers/{start}", self.base);
        let (from, to) = (
            u64::from(first - start) * HEADER as u64,
            u64::from(last - start + 1) * HEADER as u64 - 1,
        );
        let max = (to - from + 1) as usize;
        let got = wire.bounded(&url, Some((from, to)), max, WITHIN).await;
        let answer = match self.judged(&format!("headers {first}"), got)? {
            answer if answer.status == 206 && answer.body.len() <= max => answer,
            // Past the end of what it has, or no ranges served: not used.
            answer => return self.headers_fail(format!("headers {first}: HTTP {}", answer.status)),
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
    pub async fn filter<T: Wire>(
        &self,
        wire: &T,
        height: u32,
        hash: BlockHash,
        tip: u32,
    ) -> Option<Vec<u8>> {
        if self.distrusted() || self.down.load(Ordering::Relaxed) || self.cooling() {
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
        state.served.insert(hash, filter.clone());
        Some(filter)
    }

    /// What the server says of itself, asked once and found to be of the
    /// wallet's chain.
    async fn status<T: Wire>(&self, wire: &T) -> Option<Status> {
        if let Some(status) = self.state().status {
            return Some(status);
        }
        let url = format!("{}/status", self.base);
        let got = wire.bounded(&url, None, MAX_SHORT, WITHIN).await;
        let answer = match self.judged("status", got)? {
            answer if answer.status == 200 => answer,
            answer => return self.fail_with(format!("status: HTTP {}", answer.status)),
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
    async fn file<T: Wire>(
        &self,
        wire: &T,
        height: u32,
        tip: u32,
        status: Status,
    ) -> Option<Vec<u8>> {
        let start = height - height % status.per_file;
        let url = format!("{}/filters/{start}", self.base);
        let got = wire.bounded(&url, None, MAX_FILE, WITHIN).await;
        let answer = match self.judged(&format!("filters {start}"), got)? {
            answer if answer.status == 200 => answer,
            answer => return self.fail_with(format!("filters {start}: HTTP {}", answer.status)),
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
    async fn single<T: Wire>(&self, wire: &T, height: u32) -> Option<Vec<u8>> {
        let url = format!("{}/filters/single/{height}", self.base);
        let got = wire.bounded(&url, None, MAX_SHORT, WITHIN).await;
        let answer = self.judged(&format!("filter {height}"), got)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::esplora::tests::{CdnMode, Chain, Fake, CDN};

    fn server() -> (Fake, Filters) {
        let fake = Fake::new(Chain::new(40));
        (
            fake,
            Filters::new(CDN.into(), ChainProfile::Core30DefaultRegtest),
        )
    }

    fn asks(fake: &Fake) -> usize {
        let asked = fake.asked.lock().unwrap();
        asked.iter().filter(|p| p.starts_with("cdn:")).count()
    }

    /// Asked for the filter of block `height` in a slice of its own.
    async fn slice(fake: &Fake, filters: &Filters, height: u32) -> Option<Vec<u8>> {
        filters.retry();
        let hash = fake.chain.lock().unwrap().blocks[height as usize].block_hash();
        filters.filter(fake, height, hash, 39).await
    }

    #[test]
    fn a_server_that_fails_is_left_alone_twice_as_long_each_time_to_ten_minutes() {
        let secs = |n| Duration::from_secs(n);
        let waits: Vec<Duration> = (1..=7).map(cooldown).collect();
        assert_eq!(
            waits,
            [
                secs(30),
                secs(60),
                secs(120),
                secs(240),
                secs(480),
                secs(600),
                secs(600)
            ]
        );
        assert_eq!(cooldown(0), secs(30));
        assert_eq!(cooldown(u32::MAX), secs(600));
    }

    #[tokio::test]
    async fn a_server_that_does_not_answer_is_asked_once_not_each_slice_until_its_cooldown_is_over()
    {
        let (fake, filters) = server();
        fake.cdn.lock().unwrap().mode = CdnMode::Hang;
        // Slice after slice, one ask: the bound is lost once, not each time.
        for height in 1..8 {
            assert!(slice(&fake, &filters, height).await.is_none());
        }
        assert_eq!(asks(&fake), 1);
        assert!(filters.cooling());
        // The cooldown, 30 s; then 60, doubling.
        filters.advance(Duration::from_secs(29));
        assert!(slice(&fake, &filters, 1).await.is_none());
        assert_eq!(asks(&fake), 1);
        filters.advance(Duration::from_secs(2));
        assert!(slice(&fake, &filters, 1).await.is_none());
        assert_eq!(asks(&fake), 2);
        filters.advance(Duration::from_secs(59));
        assert!(slice(&fake, &filters, 1).await.is_none());
        assert_eq!(asks(&fake), 2);
        filters.advance(Duration::from_secs(2));
        assert!(slice(&fake, &filters, 1).await.is_none());
        assert_eq!(asks(&fake), 3);
        // The headers are left alone too: they are the same server.
        assert!(!filters.headers_usable());
        // It answers again: asked after its cooldown (120 s), and a success
        // resets it, so the next failure is left alone for 30 s only.
        fake.cdn.lock().unwrap().mode = CdnMode::Honest;
        filters.advance(Duration::from_secs(119));
        assert!(slice(&fake, &filters, 1).await.is_none());
        assert_eq!(asks(&fake), 3);
        filters.advance(Duration::from_secs(2));
        assert!(slice(&fake, &filters, 1).await.is_some());
        assert!(!filters.cooling());
        assert!(filters.headers_usable());
        fake.cdn.lock().unwrap().mode = CdnMode::Hang;
        let before = asks(&fake);
        assert!(slice(&fake, &filters, 2).await.is_none());
        assert_eq!(asks(&fake), before + 1);
        filters.advance(Duration::from_secs(31));
        assert!(slice(&fake, &filters, 2).await.is_none());
        assert_eq!(asks(&fake), before + 2);
    }

    #[tokio::test]
    async fn a_server_that_refuses_is_left_alone_as_one_that_does_not_answer_is() {
        let (fake, filters) = server();
        fake.cdn.lock().unwrap().mode = CdnMode::Down;
        for height in 1..6 {
            assert!(slice(&fake, &filters, height).await.is_none());
        }
        assert_eq!(asks(&fake), 1);
        filters.advance(Duration::from_secs(31));
        assert!(slice(&fake, &filters, 1).await.is_none());
        assert_eq!(asks(&fake), 2);
    }

    #[tokio::test]
    async fn a_filter_claiming_more_elements_than_it_holds_is_not_used_and_its_server_not_again() {
        for height in [3, 35] {
            let (fake, filters) = server();
            fake.cdn.lock().unwrap().mode = CdnMode::Malformed;
            assert!(slice(&fake, &filters, height).await.is_none());
            assert!(filters.distrusted());
            let before = asks(&fake);
            assert!(slice(&fake, &filters, 4).await.is_none());
            assert_eq!(asks(&fake), before);
        }
    }

    #[tokio::test]
    async fn a_server_that_is_behind_or_has_not_a_block_is_asked_each_slice_and_never_cooled() {
        let (fake, filters) = server();
        fake.cdn.lock().unwrap().lag = 30;
        // Its status each slice a block past what it has is asked for, once.
        for _ in 0..3 {
            assert!(slice(&fake, &filters, 35).await.is_none());
        }
        assert!(!filters.cooling());
        assert!(slice(&fake, &filters, 3).await.is_some());
        assert!(!filters.cooling());
        // Another network is not a failure to wait out: not used at all.
        let (fake, filters) = server();
        fake.cdn.lock().unwrap().name = "signet";
        assert!(slice(&fake, &filters, 3).await.is_none());
        assert!(filters.distrusted());
        assert!(!filters.cooling());
    }
}
