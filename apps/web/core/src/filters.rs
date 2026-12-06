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

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard, PoisonError,
    },
};

use bitcoin::{bip158::BlockFilter, Block, BlockHash};
use licash::spend::ChainProfile;
use licash_wallet::Transport;
use serde::Deserialize;

/// How deep a block is before its filter is kept: block-dn's own depth for
/// the blocks it seals (`--reorg-safe-depth`).
pub const REORG_SAFE: u32 = 6;

/// How far behind the tip a block is before its filters are read a file at
/// a time rather than one by one: a file holds [`Status::per_file`] of them.
const FILE_FROM: u32 = 100;

/// The most a file of filters is, as served: a file of 2,000 holds 3.4 MB on
/// signet.
const MAX_FILE: usize = 32 << 20;

/// The most a status or a single filter is.
const MAX_SHORT: usize = 1 << 20;

/// The most one filter is: a block's whole outputs, a few for each byte.
const MAX_FILTER: usize = 4 << 20;

/// The most filters served and not yet checked against their block at once.
const MAX_SERVED: usize = 64;

/// How the person names the block server (Android's `cdn` preference):
/// "default", a URL, or empty for none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    /// The deploy's, else the network's.
    Default,
    Off,
    At(String),
}

impl Named {
    /// What a person typed, or the settings file kept.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("default") {
            return Ok(Self::Default);
        }
        if text.is_empty() {
            return Ok(Self::Off);
        }
        base(text).map(Self::At)
    }

    /// As kept in the settings file: none for the default.
    pub fn kept(&self) -> Option<String> {
        match self {
            Self::Default => None,
            Self::Off => Some(String::new()),
            Self::At(url) => Some(url.clone()),
        }
    }

    /// As shown in the field.
    pub fn shown(&self) -> String {
        match self {
            Self::Default => "default".into(),
            Self::Off => String::new(),
            Self::At(url) => url.clone(),
        }
    }
}

/// `url` as the base of a block-dn server: http or https, no credentials.
pub fn base(url: &str) -> Result<String, String> {
    let text = url.trim();
    let parsed = url::Url::parse(text).map_err(|e| format!("block server URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return Err(
            "block server URL: http or https, no credentials, parameters or fragment".into(),
        );
    }
    Ok(text.trim_end_matches('/').to_owned())
}

/// The block server a wallet of `profile` reads filters from. What the
/// person named (`named`, in the settings file) comes first, then the one
/// the deploy names (`deploy`, from `/config.json`: "" for none), else the
/// network's own, as Android's. Nothing kept proves nothing: the default.
/// A name that cannot be read is no name.
pub fn source(
    profile: ChainProfile,
    named: Option<&Named>,
    deploy: Option<&Named>,
) -> Option<String> {
    for name in [named, deploy].into_iter().flatten() {
        match name {
            Named::Default => {}
            Named::Off => return None,
            Named::At(url) => return Some(url.clone()),
        }
    }
    default_source(profile).map(str::to_owned)
}

/// Where Android reads a network's filters from by default
/// (`apps/mobile/chain/mobile/mobile.go`); none on regtest.
pub fn default_source(profile: ChainProfile) -> Option<&'static str> {
    match profile {
        ChainProfile::Core30Mainnet => Some("https://block-dn.org"),
        ChainProfile::Core30Signet => Some("https://signet.block-dn.org"),
        ChainProfile::Mutinynet => Some("https://mutinynet.block-dn.org"),
        ChainProfile::Core30DefaultRegtest => None,
    }
}

/// What a block-dn server's `/status` calls the chain of `profile`.
fn chain_name(profile: ChainProfile) -> &'static str {
    match profile {
        ChainProfile::Core30Mainnet => "mainnet",
        ChainProfile::Core30Signet => "signet",
        ChainProfile::Mutinynet => "mutinynet",
        ChainProfile::Core30DefaultRegtest => "regtest",
    }
}

/// What `/status` says of the server, as far as the wallet reads it.
#[derive(Clone, Copy)]
struct Status {
    /// The newest block it has the filter of.
    best: u32,
    /// How many filters a file of `/filters/<start>` holds.
    per_file: u32,
}

#[derive(Deserialize)]
struct Said {
    chain_name: String,
    best_filter_height: u32,
    #[serde(default)]
    entries_per_filter_file: u32,
}

#[derive(Default)]
struct State {
    status: Option<Status>,
    /// The filters of blocks well buried, by height, from the last file.
    window: BTreeMap<u32, Vec<u8>>,
    /// The filters handed out, by block, until the block is read.
    served: HashMap<BlockHash, Vec<u8>>,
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
        let said: Said = match serde_json::from_slice(&answer.body) {
            Ok(said) => said,
            Err(e) => return self.fail_with(format!("status: {e}")),
        };
        if said.chain_name != chain_name(self.profile) {
            tracing::warn!(
                source = %self.base,
                "block server serves {}, not {}: not used",
                said.chain_name,
                chain_name(self.profile)
            );
            self.distrusted.store(true, Ordering::Relaxed);
            return None;
        }
        let status = Status {
            best: said.best_filter_height,
            per_file: if said.entries_per_filter_file == 0 {
                2_000
            } else {
                said.entries_per_filter_file
            },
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

/// Whether the BIP158 `filter` of the block `hash` holds every script the
/// outputs of `block` pay (but those of no bytes and `OP_RETURN`, which it
/// leaves out).
pub fn holds_outputs(filter: &[u8], hash: &BlockHash, block: &Block) -> bool {
    let scripts: Vec<&[u8]> = block
        .txdata
        .iter()
        .flat_map(|tx| &tx.output)
        .map(|o| &o.script_pubkey)
        .filter(|s| !s.is_empty() && !s.is_op_return())
        .map(|s| s.as_bytes())
        .collect();
    if scripts.is_empty() {
        return true;
    }
    BlockFilter::new(filter)
        .match_all(hash, scripts.into_iter())
        .unwrap_or(false)
}

/// The filters of a file of `/filters/<start>`, in the block's order: each
/// after its length as a CompactSize, at most `most` of them and nothing
/// after.
pub fn parse_file(body: &[u8], most: u32) -> Result<Vec<Vec<u8>>, String> {
    let mut filters = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (length, used) = compact_size(rest).ok_or("a cut length")?;
        rest = &rest[used..];
        let length = usize::try_from(length).map_err(|_| "a filter too large")?;
        if length == 0 || length > MAX_FILTER || length > rest.len() {
            return Err(format!("filter {} is cut short or invalid", filters.len()));
        }
        let (filter, after) = rest.split_at(length);
        filters.push(filter.to_vec());
        rest = after;
        if filters.len() > most as usize {
            return Err(format!("more than {most} filters"));
        }
    }
    Ok(filters)
}

/// A Bitcoin CompactSize at the start of `bytes`, and its length.
fn compact_size(bytes: &[u8]) -> Option<(u64, usize)> {
    let (first, rest) = bytes.split_first()?;
    let read = |n: usize| -> Option<u64> {
        let raw = rest.get(..n)?;
        Some(
            raw.iter()
                .rev()
                .fold(0u64, |value, b| value << 8 | u64::from(*b)),
        )
    };
    match first {
        0..=0xfc => Some((u64::from(*first), 1)),
        0xfd => Some((read(2)?, 3)),
        0xfe => Some((read(4)?, 5)),
        0xff => Some((read(8)?, 9)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_default_none_or_a_url_as_android_takes_it() {
        assert_eq!(Named::parse("default").unwrap(), Named::Default);
        assert_eq!(Named::parse(" Default ").unwrap(), Named::Default);
        assert_eq!(Named::parse("").unwrap(), Named::Off);
        assert_eq!(Named::parse("  ").unwrap(), Named::Off);
        assert_eq!(
            Named::parse(" https://block.example/ ").unwrap(),
            Named::At("https://block.example".into())
        );
        for bad in [
            "ftp://x.test",
            "https://u:p@x.test",
            "https://x.test/?a=1",
            "nonsense",
        ] {
            assert!(Named::parse(bad).is_err(), "{bad}");
        }
        // As kept in the settings file, and read again.
        assert_eq!(Named::Default.kept(), None);
        for named in [Named::Off, Named::At("https://block.example".into())] {
            let kept = named.kept().unwrap();
            assert_eq!(Named::parse(&kept).unwrap(), named);
            assert_eq!(Named::parse(&named.shown()).unwrap(), named);
        }
    }

    #[test]
    fn the_source_is_what_the_person_named_then_the_deploys_then_the_networks() {
        let url = |u: &str| Named::At(u.into());
        let mutinynet = ChainProfile::Mutinynet;
        let regtest = ChainProfile::Core30DefaultRegtest;
        // Nothing kept, nothing named by the deploy: the network's own, as
        // for a wallet made before the setting existed.
        assert_eq!(
            source(mutinynet, None, None).as_deref(),
            Some("https://mutinynet.block-dn.org")
        );
        assert_eq!(
            source(ChainProfile::Core30Signet, None, None).as_deref(),
            Some("https://signet.block-dn.org")
        );
        assert_eq!(source(regtest, None, None), None);
        // "default" kept or named is no name.
        let default = Named::Default;
        assert_eq!(
            source(mutinynet, Some(&default), Some(&default)),
            source(mutinynet, None, None)
        );
        // The deploy's: none (empty) or a URL, where the person said nothing.
        assert_eq!(source(mutinynet, None, Some(&Named::Off)), None);
        assert_eq!(
            source(regtest, None, Some(&url("http://127.0.0.1:1/cdn"))).as_deref(),
            Some("http://127.0.0.1:1/cdn")
        );
        // The person's first: none, or another server, whatever the deploy says.
        assert_eq!(
            source(mutinynet, Some(&Named::Off), Some(&url("https://d.test"))),
            None
        );
        assert_eq!(
            source(
                mutinynet,
                Some(&url("https://mine.test")),
                Some(&Named::Off)
            )
            .as_deref(),
            Some("https://mine.test")
        );
        // Back to "default": the deploy's again.
        assert_eq!(
            source(mutinynet, Some(&default), Some(&url("https://d.test"))).as_deref(),
            Some("https://d.test")
        );
    }

    #[test]
    fn a_file_of_filters_is_each_filter_after_its_length_and_nothing_else() {
        let file = [&[2u8, 7, 7][..], &[1, 9], &[3, 1, 2, 3]].concat();
        assert_eq!(
            parse_file(&file, 10).unwrap(),
            [vec![7, 7], vec![9], vec![1, 2, 3]]
        );
        assert!(parse_file(&[], 10).unwrap().is_empty());
        // Cut short, empty, more than a file holds, a length cut.
        assert!(parse_file(&[5, 1, 2], 10).is_err());
        assert!(parse_file(&[0], 10).is_err());
        assert!(parse_file(&file, 2).is_err());
        assert!(parse_file(&[0xfd, 1], 10).is_err());
        // CompactSize of two bytes.
        let long = [&[0xfd, 0x2c, 0x01][..], &[7u8; 300]].concat();
        assert_eq!(parse_file(&long, 1).unwrap(), [vec![7u8; 300]]);
    }
}
