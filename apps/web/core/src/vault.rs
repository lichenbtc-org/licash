//! What the holder's driver (`licash_contracts::holder`) needs of a browser,
//! the vaults' plumbing: no call here opens, funds or closes one.
//!
//! * Bitcoin as the driver reads it: a [`VaultChain`], over the Esplora the
//!   wallet already reads ([`crate::esplora`]), with the checkpoint, the
//!   header, the fee rate and the mempool the driver asks of it as an
//!   Esplora serves them.
//! * The wallet's transport is [`crate::fetch::Fetch`], which the driver's
//!   calls take as they are but for the time a large body has: see
//!   [`crate::timeouts::sending_ms`].
//! * Her contracts are kept in the wallet's own file, which the driver is
//!   given the path of (`Wallet::path`): `licash_store` opens it in the
//!   browser's file system as the wallet does.
//! * The garbling workers: [`install`].
//!
//! Nothing is reached from the page until the worker calls it, and the
//! page does not offer vaults until it is told it may.

// Nothing calls most of this until the wallet's worker does.
#![allow(dead_code)]

use std::collections::HashMap;

use bitcoin::{block::Header, consensus::deserialize, FeeRate, Transaction, Txid};
use licash::{chain::Checkpoint, spend::ChainProfile};
use licash_contracts::holder::Chain;
use licash_wallet::Blocks;
use serde::Deserialize;

use crate::esplora::{Esplora, Wire};

pub mod calls;
pub mod dispatch;

/// The most a short answer is, as the Esplora's own.
const MAX_SHORT: usize = 1 << 20;

/// The dearest rate an estimate may be, in sat/vB: no source sane says more
/// ([`licash_chain_client`] refuses the same).
const MAX_FEE_RATE: u32 = 1_000;

/// An Esplora as a holder's chain. Made for one call of the driver as the
/// wallet makes its chain sources: what it learns of the chain is kept for
/// its own life, so that a reorganization is seen by the next.
pub struct VaultChain<W> {
    blocks: Esplora<W>,
    base: String,
    profile: ChainProfile,
    wire: W,
}

impl<W: Wire + Clone> VaultChain<W> {
    /// The Esplora API at `base` (as [`crate::esplora::base`] says it), of
    /// the chain `profile`.
    pub fn new(base: String, profile: ChainProfile, wire: W) -> Self {
        Self {
            blocks: Esplora::new(base.clone(), profile, wire.clone()),
            base,
            profile,
            wire,
        }
    }

    async fn get(&self, path: &str, max: usize) -> Result<licash_wallet::Response, String> {
        self.wire
            .download(&format!("{}/{path}", self.base), max)
            .await
    }

    async fn ok(&self, path: &str, max: usize) -> Result<Vec<u8>, String> {
        let answer = self.get(path, max).await?;
        if answer.status != 200 {
            let said = String::from_utf8_lossy(&answer.body);
            let said: String = said.chars().take(120).collect();
            return Err(format!("{path}: HTTP {} {said}", answer.status));
        }
        Ok(answer.body)
    }

    /// The header of the best chain's block at `height`, from its header
    /// alone, which must hash to the hash the chain gave.
    async fn header_at(&self, height: u32) -> Result<Header, String> {
        let hash = self.blocks.hash(height).await?;
        let hex = self.ok(&format!("block/{hash}/header"), MAX_SHORT).await?;
        let hex = String::from_utf8(hex).map_err(|_| "a header: not text".to_owned())?;
        let bytes = hex::decode(hex.trim()).map_err(|e| format!("a header: {e}"))?;
        let header: Header = deserialize(&bytes).map_err(|e| format!("a header: {e}"))?;
        if header.block_hash() != hash {
            return Err(format!("header {hash} does not hash to itself"));
        }
        Ok(header)
    }

    /// The rate an Esplora estimates for `blocks`, in sat/vB as it says:
    /// the latest target within them, else the soonest, as the desktop's
    /// Esplora client reads it.
    async fn estimate(&self, blocks: u16) -> Result<Option<FeeRate>, String> {
        // From sat/vB, rounded up in sat/kwu: none of no fee or not a number.
        let rate = |sat_per_vb: f64| {
            let per_kvb = sat_per_vb * 1e3;
            (per_kvb.is_finite() && per_kvb > 0.0)
                .then(|| FeeRate::from_sat_per_kwu((per_kvb.round().max(1.0) as u64).div_ceil(4)))
        };
        let answer = self.get("fee-estimates", MAX_SHORT).await?;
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
                let fees = self.ok("v1/fees/recommended", MAX_SHORT).await?;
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
}

/// The (least, next hour's) rates, in sat/vB, of an Esplora's `fee-estimates`
/// (confirmation targets in blocks to the rate that confirms within them):
/// the dearest of the cheapest target's, and the soonest within six blocks',
/// the later never below the least. None if it has none that is a rate.
pub fn rates_of(estimates: &HashMap<String, f64>) -> Option<(f64, f64)> {
    let mut targets: Vec<(u32, f64)> = estimates
        .iter()
        .filter_map(|(target, rate)| Some((target.parse().ok()?, *rate)))
        .filter(|(_, rate)| rate.is_finite() && *rate > 0.0)
        .collect();
    targets.sort_by_key(|(target, _)| *target);
    let least = targets.last()?.1;
    let within = targets.iter().rev().find(|(target, _)| *target <= 6);
    let hour = within.or(targets.first())?.1;
    Some((least, hour.max(least)))
}

impl<W: Wire + Clone> VaultChain<W> {
    /// What the Esplora says confirms soon, if it says: its `fee-estimates`,
    /// else a mempool backend's recommendations (its minimum and its hour's).
    async fn recommended(&self) -> Result<Option<(f64, f64)>, String> {
        let answer = self.get("fee-estimates", MAX_SHORT).await?;
        match answer.status {
            200 => {
                let estimates: HashMap<String, f64> = serde_json::from_slice(&answer.body)
                    .map_err(|e| format!("fee-estimates: {e}"))?;
                Ok(rates_of(&estimates))
            }
            404 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Recommended {
                    minimum_fee: f64,
                    hour_fee: f64,
                }
                let fees = self.ok("v1/fees/recommended", MAX_SHORT).await?;
                let fees: Recommended = serde_json::from_slice(&fees)
                    .map_err(|e| format!("v1/fees/recommended: {e}"))?;
                let rate = |r: f64| (r.is_finite() && r > 0.0).then_some(r);
                Ok(rate(fees.minimum_fee)
                    .map(|least| (least, rate(fees.hour_fee).unwrap_or(least).max(least))))
            }
            status => Err(format!("fee-estimates: HTTP {status}")),
        }
    }
}

impl<W: Wire + Clone> calls::Rated for VaultChain<W> {
    async fn rates(&self) -> Option<(f64, f64)> {
        self.recommended().await.ok().flatten()
    }
}

impl<W: Wire + Clone> Blocks for VaultChain<W> {
    async fn height(&self) -> Result<u32, String> {
        self.blocks.height().await
    }

    async fn hash(&self, height: u32) -> Result<bitcoin::BlockHash, String> {
        self.blocks.hash(height).await
    }

    async fn filter(&self, hash: &bitcoin::BlockHash) -> Result<Option<Vec<u8>>, String> {
        self.blocks.filter(hash).await
    }

    async fn block(&self, hash: &bitcoin::BlockHash) -> Result<bitcoin::Block, String> {
        self.blocks.block(hash).await
    }
}

impl<W: Wire + Clone> Chain for VaultChain<W> {
    /// The header, the times of the eleven blocks to it and, where the
    /// difficulty retargets, the time of the first block of its period.
    async fn checkpoint(&self, height: u32) -> Result<Checkpoint, String> {
        let mut headers: Vec<Header> = Vec::new();
        for h in height.saturating_sub(10)..=height {
            let header = self.header_at(h).await?;
            if headers
                .last()
                .is_some_and(|previous| header.prev_blockhash != previous.block_hash())
            {
                return Err("the chain changed while the checkpoint was read: retry".into());
            }
            headers.push(header);
        }
        let anchor = *headers.last().expect("at least the anchor");
        let period_start = match self.profile.retarget_interval() {
            Some(interval) => Some(self.header_at(height - height % interval).await?.time),
            None => None,
        };
        let bytes = bitcoin::consensus::serialize(&anchor)
            .try_into()
            .expect("a header is 80 bytes");
        let times = headers.iter().map(|h| h.time).collect();
        Checkpoint::new(self.profile, height, bytes, times, period_start)
            .map_err(|e| format!("checkpoint at {height}: {e}"))
    }

    async fn broadcast(&self, tx: &Transaction) -> Result<(), String> {
        self.blocks.broadcast(tx).await
    }

    /// Whether the Esplora has the transaction, in its mempool or its chain.
    async fn in_mempool(&self, txid: &Txid) -> Result<Option<bool>, String> {
        let answer = self.get(&format!("tx/{txid}"), MAX_SHORT).await?;
        match answer.status {
            404 => Ok(Some(false)),
            200..=299 => Ok(Some(true)),
            status => Err(format!("tx/{txid}: HTTP {status}")),
        }
    }

    async fn fee_rate(&self, blocks: u16) -> Result<Option<FeeRate>, String> {
        let rate = self.estimate(blocks).await?;
        let most = FeeRate::from_sat_per_vb_u32(MAX_FEE_RATE);
        match rate {
            Some(rate) if rate > most => Err(format!(
                "{}: an estimate of {} sat/vB, above {MAX_FEE_RATE} sat/vB",
                self.blocks.shown(),
                rate.to_sat_per_vb_ceil()
            )),
            rate => Ok(rate),
        }
    }

    async fn header(&self, height: u32) -> Result<Header, String> {
        self.header_at(height).await
    }
}

/// Garble with the sub-workers from now on (the one call the wallet's worker
/// makes, once, before it opens a vault): nothing is spawned until a job
/// asks. Exported to the page's script as well.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = vault_install)]
pub fn install() {
    crate::garble::pool::install();
}

/// Whether the page's address asks for vaults, as a test build is: the
/// query `?vaults=test`. A page without it, whatever it is built with, opens
/// none.
pub fn flagged(search: &str) -> bool {
    search
        .trim_start_matches('?')
        .split('&')
        .any(|part| part == "vaults=test")
}

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
thread_local! {
    static ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Told by the worker's script, from `self.location.search`, whether the page
/// is a test's ([`flagged`]): in a build with vaults only, as no other has
/// this call. What it answers is what the page's capabilities say
/// (`caps.vaults`), and what [`enabled`] gives the worker's dispatch.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = vault_enabled)]
pub fn set_enabled(search: &str) -> bool {
    let on = flagged(search);
    ENABLED.with(|enabled| enabled.set(on));
    on
}

/// Whether the page may open vaults: as [`set_enabled`] was told, false until.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn enabled() -> bool {
    ENABLED.with(std::cell::Cell::get)
}

/// The vaults of the open wallet: what drives them, and what it has seen.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn vaults() -> std::rc::Rc<calls::Vaults> {
    thread_local! {
        static VAULTS: std::rc::Rc<calls::Vaults> = {
            // Each call that loads an opening would make her dealing again,
            // seconds of the worker's: the last two are kept instead.
            licash_contracts::keep_garblers(2);
            std::rc::Rc::default()
        };
    }
    VAULTS.with(std::rc::Rc::clone)
}

/// The chain the driver reads at `base`, the chain source the settings name
/// (none is refused as the wallet's other calls refuse it), of the wallet's
/// network. One for each call of the driver.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn chain(
    base: Option<String>,
    profile: ChainProfile,
) -> Result<VaultChain<crate::fetch::Fetch>, crate::views::Failure> {
    let base = base.ok_or_else(|| {
        crate::views::Failure::invalid("no chain source: name one in the settings")
    })?;
    Ok(VaultChain::new(base, profile, crate::fetch::Fetch))
}

/// `state`, the view's, with each vault's exit as the last round left it
/// (`exits`), as the desktop host's state has them.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn with_exits(mut state: serde_json::Value) -> serde_json::Value {
    if let Some(object) = state.as_object_mut() {
        let exits = serde_json::to_value(vaults().exits()).unwrap_or_default();
        object.insert("exits".into(), exits);
    }
    state
}

/// The vault call `method` of `args`, of the wallet `wallet`: what the
/// worker's dispatch hands over ([`dispatch::dispatch`]). `base` is the chain
/// source the settings name, `opfs` whether the wallet is kept in the private
/// file system, `enabled` whether the page may open vaults. None if
/// `method` is no vault call; else the answer and whether it changed what
/// the wallet holds.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub async fn call(
    wallet: std::rc::Rc<licash_wallet::Wallet<crate::fetch::Fetch>>,
    base: Option<String>,
    providers: Vec<String>,
    opfs: bool,
    enabled: bool,
    method: &str,
    args: serde_json::Value,
) -> Option<Result<(serde_json::Value, bool), crate::views::Failure>> {
    if !dispatch::is_call(method) {
        return None;
    }
    let gates = if enabled && dispatch::opens(method) {
        Some(calls::gates(opfs, base.is_some()).await)
    } else {
        None
    };
    let profile = wallet.network();
    let ctx = dispatch::Ctx {
        enabled,
        wallet,
        vaults: vaults(),
        chain: std::rc::Rc::new(move || chain(base.clone(), profile)),
        providers,
        gates,
    };
    dispatch::dispatch(&ctx, method, args).await
}

/// Carry the vaults on in the background, as the worker's round (and once
/// the wallet is open, for a page reloaded to resume an opening from its last
/// step): nothing unless `enabled` and a chain source is set, or if
/// something drives them already. Whether it began.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn carry_on(
    wallet: std::rc::Rc<licash_wallet::Wallet<crate::fetch::Fetch>>,
    base: Option<String>,
    providers: Vec<String>,
    enabled: bool,
) -> bool {
    let Some(base) = base.filter(|_| enabled) else {
        return false;
    };
    let profile = wallet.network();
    vaults().resume(
        wallet,
        move || VaultChain::new(base.clone(), profile, crate::fetch::Fetch),
        providers,
    )
}

/// What the driver takes, of what the web wallet has: a chain and a
/// transport, checked as the compiler does.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
const _: () = {
    const fn driver_takes<T: licash_wallet::Transport, C: Chain>() {}
    driver_takes::<crate::fetch::Fetch, VaultChain<crate::fetch::Fetch>>();
};

/// What the calls take, of the web wallet's types, as the compiler checks
/// them: the background driver's chain is to be `Send` and `Sync`, and the
/// wallet's transport `'static`.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
fn _the_calls_take_the_web_wallet() {
    use crate::fetch::Fetch;
    type Web = VaultChain<Fetch>;
    let _ = calls::Vaults::open::<Fetch, Web>;
    let _ = dispatch::dispatch::<Fetch, Web>;
    let _ = |vaults: &std::rc::Rc<calls::Vaults>,
             wallet: std::rc::Rc<licash_wallet::Wallet<Fetch>>| {
        vaults.resume(
            wallet,
            || Web::new(String::new(), ChainProfile::Core30DefaultRegtest, Fetch),
            Vec::new(),
        )
    };
    let _ = calls::Vaults::close::<Fetch, Web>;
    let _ = calls::Vaults::force_close::<Fetch, Web>;
}

#[cfg(test)]
mod tests {
    use std::{future::Future, sync::Arc};

    use bitcoin::{consensus::serialize, hashes::Hash};
    use licash_wallet::{Response, Transport};

    use super::*;
    use crate::esplora::tests::{Chain as Fixture, Fake};

    /// The fake Esplora, and the answers of paths it has none for.
    #[derive(Clone)]
    struct Plus {
        fake: Fake,
        more: Arc<std::sync::Mutex<HashMap<String, Response>>>,
    }

    impl Plus {
        fn new(blocks: usize) -> Self {
            Self {
                fake: Fake::new(Fixture::new(blocks)),
                more: Arc::default(),
            }
        }

        fn says(&self, path: &str, status: u16, body: &str) {
            let answer = Response {
                status,
                body: body.as_bytes().to_vec(),
            };
            self.more.lock().unwrap().insert(path.to_owned(), answer);
        }

        fn chain(&self) -> VaultChain<Plus> {
            VaultChain::new(
                "https://esplora.test/api".into(),
                ChainProfile::Core30DefaultRegtest,
                self.clone(),
            )
        }
    }

    impl Transport for Plus {
        async fn request(&self, url: &str, body: Option<Vec<u8>>) -> Result<Response, String> {
            self.fake.request(url, body).await
        }

        fn download(
            &self,
            url: &str,
            max: usize,
        ) -> impl Future<Output = Result<Response, String>> + Send {
            let said = url
                .strip_prefix("https://esplora.test/api/")
                .and_then(|path| self.more.lock().unwrap().get(path).cloned());
            let fake = self.fake.clone();
            let url = url.to_owned();
            async move {
                match said {
                    Some(answer) => Ok(answer),
                    None => fake.download(&url, max).await,
                }
            }
        }
    }

    impl Wire for Plus {
        fn post_text(
            &self,
            url: &str,
            body: String,
        ) -> impl Future<Output = Result<Response, String>> + Send {
            self.fake.post_text(url, body)
        }
    }

    fn block_time(plus: &Plus, height: usize) -> u32 {
        plus.fake.chain.lock().unwrap().blocks[height].header.time
    }

    #[tokio::test]
    async fn the_checkpoint_is_the_header_and_the_times_of_eleven_blocks_to_it() {
        let plus = Plus::new(20);
        let chain = plus.chain();
        // The fixture's blocks are not mined: of those, the ones that happen
        // to meet the regtest target are checkpoints.
        let expected = |height: usize| {
            let header: [u8; 80] =
                serialize(&plus.fake.chain.lock().unwrap().blocks[height].header)
                    .try_into()
                    .unwrap();
            let times = (height.saturating_sub(10)..=height)
                .map(|h| block_time(&plus, h))
                .collect();
            Checkpoint::new(
                ChainProfile::Core30DefaultRegtest,
                height as u32,
                header,
                times,
                None,
            )
        };
        let height = (11..20)
            .find(|h| expected(*h).is_ok())
            .expect("one of nine");
        let found = chain.checkpoint(height as u32).await.unwrap();
        assert_eq!(found.to_bytes(), expected(height).unwrap().to_bytes());
        // An anchor whose proof of work fails is refused as the checkpoint is.
        if let Some(bad) = (11..20).find(|h| expected(*h).is_err()) {
            let error = chain.checkpoint(bad as u32).await.unwrap_err();
            assert!(error.contains("proof of work"), "{error}");
        }
        // The genesis block has the one time to read.
        let early = chain.checkpoint(0).await.unwrap();
        assert_eq!(early.height(), 0);
        assert!(chain.checkpoint(25).await.is_err(), "past the tip");
    }

    #[tokio::test]
    async fn a_header_is_read_alone_and_must_be_its_blocks() {
        let plus = Plus::new(8);
        let chain = plus.chain();
        let header = chain.header(4).await.unwrap();
        assert_eq!(
            header,
            plus.fake.chain.lock().unwrap().blocks[4].header,
            "the header of block 4"
        );
        let asked = plus.fake.asked.lock().unwrap().clone();
        assert!(
            asked.iter().all(|path| !path.ends_with("/raw")),
            "{asked:?}"
        );
        // Another block's header under a block's hash is refused.
        let other = hex::encode(serialize(&plus.fake.chain.lock().unwrap().blocks[5].header));
        let hash = plus.fake.chain.lock().unwrap().blocks[6].block_hash();
        plus.says(&format!("block/{hash}/header"), 200, &other);
        assert!(chain
            .header(6)
            .await
            .unwrap_err()
            .contains("hash to itself"));
    }

    #[tokio::test]
    async fn a_fee_rate_is_the_latest_target_within_the_blocks_and_never_absurd() {
        let plus = Plus::new(3);
        let chain = plus.chain();
        plus.says("fee-estimates", 200, r#"{"1": 20.5, "3": 10.0, "6": 4.0}"#);
        let sat_per_vb = |blocks| {
            let chain = &chain;
            async move {
                chain
                    .fee_rate(blocks)
                    .await
                    .unwrap()
                    .map(|r| r.to_sat_per_kwu())
            }
        };
        assert_eq!(sat_per_vb(3).await, Some(2_500));
        assert_eq!(sat_per_vb(2).await, Some(5_125));
        assert_eq!(sat_per_vb(144).await, Some(1_000));
        // None of an estimate that is none.
        plus.says("fee-estimates", 200, "{}");
        assert_eq!(sat_per_vb(3).await, None);
        // Dearer than any sane source says.
        plus.says("fee-estimates", 200, r#"{"1": 5000.0}"#);
        let error = plus.chain().fee_rate(1).await.unwrap_err();
        assert!(error.contains("above 1000 sat/vB"), "{error}");
        // A backend without estimates: what it recommends.
        plus.says("fee-estimates", 404, "");
        plus.says(
            "v1/fees/recommended",
            200,
            r#"{"fastestFee": 9, "halfHourFee": 7, "hourFee": 5, "economyFee": 2}"#,
        );
        let rate = |blocks| {
            let plus = &plus;
            async move {
                plus.chain()
                    .fee_rate(blocks)
                    .await
                    .unwrap()
                    .map(|r| r.to_sat_per_vb_ceil())
            }
        };
        assert_eq!((rate(1).await, rate(3).await), (Some(9), Some(7)));
        assert_eq!((rate(6).await, rate(100).await), (Some(5), Some(2)));
    }

    #[tokio::test]
    async fn a_transaction_is_held_if_the_esplora_has_it() {
        let plus = Plus::new(3);
        let chain = plus.chain();
        let txid = Txid::from_byte_array([7; 32]);
        assert_eq!(chain.in_mempool(&txid).await.unwrap(), Some(false));
        plus.says(&format!("tx/{txid}"), 200, "{}");
        assert_eq!(chain.in_mempool(&txid).await.unwrap(), Some(true));
        plus.says(&format!("tx/{txid}"), 500, "");
        assert!(chain.in_mempool(&txid).await.is_err());
    }

    #[tokio::test]
    async fn a_transaction_is_broadcast_as_the_wallet_does() {
        let plus = Plus::new(3);
        let tx = crate::esplora::tests::paying(&bitcoin::ScriptBuf::new(), 5, 1);
        plus.chain().broadcast(&tx).await.unwrap();
        let posted = plus.fake.posted.lock().unwrap().clone();
        assert_eq!(posted, [bitcoin::consensus::encode::serialize_hex(&tx)]);
    }

    #[test]
    fn the_rates_are_the_cheapest_targets_and_the_soonest_within_an_hour() {
        let rates = |pairs: &[(&str, f64)]| {
            rates_of(&pairs.iter().map(|(t, r)| ((*t).to_owned(), *r)).collect())
        };
        let all = [
            ("1", 20.5),
            ("3", 10.0),
            ("6", 4.0),
            ("144", 1.0),
            ("1008", 1.0),
        ];
        assert_eq!(rates(&all), Some((1.0, 4.0)));
        // No target within six blocks: the soonest there is.
        assert_eq!(rates(&[("12", 3.0), ("144", 1.5)]), Some((1.5, 3.0)));
        // The hour never below the least, nor a target or a rate that is none.
        assert_eq!(rates(&[("6", 0.5), ("144", 2.0)]), Some((2.0, 2.0)));
        assert_eq!(rates(&[("six", 3.0), ("6", f64::NAN), ("12", -1.0)]), None);
        assert_eq!(rates(&[]), None);
    }

    #[tokio::test]
    async fn the_chain_says_the_rates_of_its_estimates_else_of_a_mempool_backend() {
        use calls::Rated;
        let plus = Plus::new(3);
        let chain = plus.chain();
        // None where it says nothing at all.
        assert_eq!(chain.rates().await, None);
        plus.says("fee-estimates", 200, r#"{"1": 9.0, "6": 3.0, "144": 1.0}"#);
        assert_eq!(chain.rates().await, Some((1.0, 3.0)));
        plus.says("fee-estimates", 404, "");
        plus.says(
            "v1/fees/recommended",
            200,
            r#"{"minimumFee": 1, "hourFee": 5}"#,
        );
        assert_eq!(chain.rates().await, Some((1.0, 5.0)));
    }

    #[test]
    fn only_a_test_page_asks_for_vaults() {
        assert!(flagged("?vaults=test"));
        assert!(flagged("?x=1&vaults=test"));
        assert!(flagged("vaults=test&x=1"));
        for no in [
            "",
            "?",
            "?vaults",
            "?vaults=1",
            "?vaults=tests",
            "?novaults=test",
            "?x=vaults=test",
        ] {
            assert!(!flagged(no), "{no}");
        }
    }
}
