//! What is read of a block-dn server (block-dn.org), as the web wallet and
//! the desktop host read it, apart from asking it: how it is named and where
//! it is by default, what its `/status` says, the files of compact block
//! filters (BIP158) and of headers it serves, and the checks that make what
//! is read of it no more trusted than the chain source it is read beside:
//!
//! - each block fetched on a match of its filter must be consistent with it
//!   ([`holds_outputs`]): one that is not is not trusted again;
//! - the hashes of a run of headers ([`headers::link`]) are the chain
//!   source's only once each links to the one before and the last is the
//!   hash the source gives for its height.
//!
//! Nothing here does I/O, so each reader (the web's `fetch`, the desktop's
//! HTTP client) does it its own way.

use bitcoin::{bip158::BlockFilter, Block, BlockHash};
use licash::spend::ChainProfile;
use serde::Deserialize;

pub mod headers;

/// How deep a block is before its filter is kept: block-dn's own depth for
/// the blocks it seals (`--reorg-safe-depth`).
pub const REORG_SAFE: u32 = 6;

/// How far behind the tip a block is before its filters are read a file at
/// a time rather than one by one.
pub const FILE_FROM: u32 = 100;

/// The most a file of filters is, as served: a file of 2,000 holds 3.4 MB on
/// signet.
pub const MAX_FILE: usize = 32 << 20;

/// The most a status or a single filter is.
pub const MAX_SHORT: usize = 1 << 20;

/// The most one filter is: a block's whole outputs, a few for each byte.
pub const MAX_FILTER: usize = 4 << 20;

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

    /// As kept in a settings file: none for the default.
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
pub fn chain_name(profile: ChainProfile) -> &'static str {
    match profile {
        ChainProfile::Core30Mainnet => "mainnet",
        ChainProfile::Core30Signet => "signet",
        ChainProfile::Mutinynet => "mutinynet",
        ChainProfile::Core30DefaultRegtest => "regtest",
    }
}

/// What `/status` says of the server, as far as it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// The newest block it has the filter of.
    pub best: u32,
    /// How many filters a file of `/filters/<start>` holds.
    pub per_file: u32,
}

/// Why a status is of no use.
#[derive(Debug, PartialEq, Eq)]
pub enum Unfit {
    /// It could not be read: the server is not one, or is not well.
    Unreadable(String),
    /// It is the server of another chain, this one.
    Chain(String),
}

impl Status {
    /// The status `body` is, if of the chain of `profile`.
    pub fn read(body: &[u8], profile: ChainProfile) -> Result<Self, Unfit> {
        #[derive(Deserialize)]
        struct Said {
            chain_name: String,
            best_filter_height: u32,
            #[serde(default)]
            entries_per_filter_file: u32,
        }
        let said: Said =
            serde_json::from_slice(body).map_err(|e| Unfit::Unreadable(e.to_string()))?;
        if said.chain_name != chain_name(profile) {
            return Err(Unfit::Chain(said.chain_name));
        }
        Ok(Self {
            best: said.best_filter_height,
            per_file: match said.entries_per_filter_file {
                0 => 2_000,
                n => n,
            },
        })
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
        // As kept in a settings file, and read again.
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
    fn a_status_is_of_the_chain_asked_for_or_of_no_use() {
        let body = br#"{"chain_name":"mutinynet","best_filter_height":10,"entries_per_filter_file":2000,"x":1}"#;
        assert_eq!(
            Status::read(body, ChainProfile::Mutinynet),
            Ok(Status {
                best: 10,
                per_file: 2_000
            })
        );
        // No size for a file said: block-dn's.
        let bare = br#"{"chain_name":"regtest","best_filter_height":0}"#;
        assert_eq!(
            Status::read(bare, ChainProfile::Core30DefaultRegtest)
                .unwrap()
                .per_file,
            2_000
        );
        assert_eq!(
            Status::read(body, ChainProfile::Core30Signet),
            Err(Unfit::Chain("mutinynet".into()))
        );
        assert!(matches!(
            Status::read(b"<html>", ChainProfile::Mutinynet),
            Err(Unfit::Unreadable(_))
        ));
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
