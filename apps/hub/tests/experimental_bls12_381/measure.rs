//! What the flow measures, a JSON object a line: printed as it goes, and
//! appended to `LICASH_TEST_RESULTS`, so that a run cut short keeps what it
//! had.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use bitcoin::{Transaction, Txid};
use licash_contracts::holder::recovery::Recovery;
use lichen_btc::regtest::Regtest;
use serde_json::{json, Value};

pub struct Results {
    file: Option<File>,
    started: Instant,
}

impl Results {
    pub fn to(path: Option<PathBuf>) -> Result<Self> {
        let file = path
            .map(|path| {
                File::options()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .with_context(|| format!("LICASH_TEST_RESULTS: {}", path.display()))
            })
            .transpose()?;
        Ok(Self {
            file,
            started: Instant::now(),
        })
    }

    /// `of`, stamped with the time.
    pub fn record(&mut self, mut of: Value) -> Result<()> {
        of["unix"] = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_secs()
            .into();
        of["elapsed_s"] = seconds(self.started).into();
        println!("measure: {of}");
        if let Some(file) = &mut self.file {
            writeln!(file, "{of}")?;
        }
        Ok(())
    }

    /// The wall time of `phase`, begun at `since`.
    pub fn phase(&mut self, phase: &str, since: Instant) -> Result<()> {
        self.record(json!({ "phase": phase, "seconds": seconds(since) }))
    }
}

fn seconds(since: Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 1_000.0).round() / 1_000.0
}

/// The fee of `tx`, of transactions the node has.
pub fn fee_of(rt: &Regtest, tx: &Transaction) -> Result<u64> {
    let mut spent = 0;
    for input in &tx.input {
        let prev = rt.get_tx(&input.previous_output.txid)?;
        spent += prev.output[input.previous_output.vout as usize]
            .value
            .to_sat();
    }
    Ok(spent - tx.output.iter().map(|o| o.value.to_sat()).sum::<u64>())
}

/// Every transaction of the dispute `done` in the blocks from `from`: her
/// contract's `funding`, those her recovery names, and each spending an
/// output of one of its links (their fee children, the hub's answer, the
/// terminals), with its size, weight and fee.
pub fn transactions(
    results: &mut Results,
    rt: &Regtest,
    dispute: &str,
    funding: Txid,
    done: &Recovery,
    from: u32,
) -> Result<()> {
    let links = [
        ("request", done.request),
        ("publication", done.publication),
        ("respond", done.response),
        ("assert", done.assertion),
        ("challenge_assert", done.challenge),
    ];
    let others = [
        ("payout", done.payout),
        ("timeout", done.timeout),
        ("sweep", done.sweep),
        ("fold", done.fold),
    ];
    let mut names: BTreeMap<Txid, Vec<String>> = BTreeMap::new();
    names.entry(funding).or_default().push("funding".into());
    for (name, txid) in links.iter().chain(&others) {
        if let Some(txid) = txid {
            names.entry(*txid).or_default().push((*name).into());
        }
    }
    let mined = (from..=rt.height()?)
        .map(|h| rt.block_txs(h))
        .collect::<Result<Vec<_>, _>>()?
        .concat();
    for tx in &mined {
        for input in &tx.input {
            for (name, link) in &links {
                if *link == Some(input.previous_output.txid) {
                    let spends = format!("spends {name}:{}", input.previous_output.vout);
                    names.entry(tx.compute_txid()).or_default().push(spends);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let of_the_link = |txid: &Txid| {
        links
            .iter()
            .chain(&others)
            .position(|(_, t)| *t == Some(*txid))
            .unwrap_or(usize::MAX)
    };
    let mut txids: Vec<&Txid> = names.keys().collect();
    txids.sort_by_key(|txid| (rt.confirmations(txid).ok().flatten(), of_the_link(txid)));
    for txid in txids {
        if !seen.insert(*txid) {
            continue;
        }
        let Some(height) = rt.confirmations(txid)? else {
            continue;
        };
        let tx = rt.get_tx(txid)?;
        results.record(json!({
            "phase": "transaction",
            "dispute": dispute,
            "name": names[txid].join(", "),
            "txid": txid.to_string(),
            "height": height,
            "vsize": tx.vsize(),
            "weight": tx.weight().to_wu(),
            "fee_sat": fee_of(rt, &tx)?,
            "outputs_sat": tx.output.iter().map(|o| o.value.to_sat()).collect::<Vec<_>>(),
        }))?;
    }
    Ok(())
}

/// The bytes of the files under `path`.
fn size(path: &Path) -> Result<u64> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut total = 0;
    for entry in std::fs::read_dir(path)? {
        total += size(&entry?.path())?;
    }
    Ok(total)
}

/// What the hub whose data is `data` keeps of each contract's instances.
pub fn instances(results: &mut Results, data: &Path) -> Result<()> {
    let kept = data.join("opening-instances");
    if !kept.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(kept)? {
        let entry = entry?;
        results.record(json!({
            "phase": "kept instances",
            "name": entry.file_name().to_string_lossy(),
            "bytes": size(&entry.path())?,
        }))?;
    }
    Ok(())
}
