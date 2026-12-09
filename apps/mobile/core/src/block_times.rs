//! The times of the blocks of the coins the wallet found, written down as
//! learned, for the history to place the lines on Bitcoin by their dates at
//! once when the app opens, not after a scan asked the chain again. A cache
//! of what the chain says, never something a payment or a restore depends
//! on.
//!
//! The component `block_times` of the wallet's file, made by the first time
//! written and by nothing else: opening or reading makes none. What each
//! state of a file in the field says:
//!
//! - No component (a wallet of the previous release, or one restored from a
//!   backup of it): nothing is known, so times are learned as they were
//!   before and saved as learned; from then on they are known at startup.
//!   No scan, no query of the chain is started because it is absent.
//! - A component of a version this build does not read, half of one, or
//!   with a row that cannot be read: it reads as no times and is logged,
//!   never repaired or dropped, and what is learned is kept in memory only,
//!   as before. A wallet is never failed over a display cache.
//! - A file opened by an older build keeps the unknown component untouched.
//!
//! A time is written once, when first learned: a reorganization can leave a
//! height with the time of a block that is no longer the chain's, a few
//! minutes off at most, which a line's date can bear.
//!
//! Its table is no reason for a backup: [`TABLES`].
//!
//! Over the wallet file's path (the SDK's own `licash_store`), so the native
//! wallet and the browser's share it.

use std::{collections::HashMap, path::Path};

use licash_store::Kind;
use rusqlite::params;

pub const COMPONENT: &str = "block_times";
const VERSION: i64 = 1;

/// No foreign keys, indexes or triggers: nothing an earlier build writing
/// the wallet's tables could trip over.
const SCHEMA: &str = "
-- The time a block of `height` claims, seconds since 1970.
CREATE TABLE block_times (
    height INTEGER PRIMARY KEY,
    time INTEGER NOT NULL
) STRICT;
";

/// The tables of this component: kept in a backup, but their rows alone are
/// no reason for one, as what the chain says again when asked.
pub const TABLES: [&str; 1] = ["block_times"];

/// Write down `learned`, by height, in one transaction.
pub fn record(path: &Path, learned: &HashMap<u32, i64>) -> anyhow::Result<()> {
    if learned.is_empty() {
        return Ok(());
    }
    let mut c = licash_store::open(path, Kind::Wallet)?;
    licash_store::component(&mut c, COMPONENT, VERSION, SCHEMA)?;
    licash_store::write(&mut c, |t| -> anyhow::Result<()> {
        let mut insert =
            t.prepare("INSERT OR IGNORE INTO block_times (height, time) VALUES (?1, ?2)")?;
        for (height, time) in learned {
            insert.execute(params![height, time])?;
        }
        Ok(())
    })
}

/// The times written down, by height: none if none ever were, and none, said
/// and gone on without, if the component cannot be read. Reads, and makes
/// nothing.
pub fn read(path: &Path) -> HashMap<u32, i64> {
    rows(path).unwrap_or_else(|e| {
        tracing::warn!("the block times written down are not read: {e:#}");
        HashMap::new()
    })
}

fn rows(path: &Path) -> anyhow::Result<HashMap<u32, i64>> {
    let Some(c) = licash_store::inspect(path, Kind::Wallet)? else {
        return Ok(HashMap::new());
    };
    match licash_store::component_version(&c, COMPONENT)? {
        Some(VERSION) => {}
        Some(v) => anyhow::bail!("block times of version {v}, this build reads {VERSION}"),
        None => return Ok(HashMap::new()),
    }
    let mut stmt = c.prepare("SELECT height, time FROM block_times")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, i64>(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;
    use crate::{Network, Wallet};

    fn file(dir: &Path) -> std::path::PathBuf {
        let wallet = Wallet::create(dir.display().to_string(), Network::Regtest, 42, None).unwrap();
        drop(wallet);
        dir.join("wallet.sqlite")
    }

    #[test]
    fn times_written_are_read_back_and_none_are_made_by_reading() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        assert!(read(&path).is_empty());
        let c = licash_store::inspect(&path, Kind::Wallet).unwrap().unwrap();
        assert_eq!(
            licash_store::component_version(&c, COMPONENT).unwrap(),
            None
        );
        drop(c);
        record(
            &path,
            &HashMap::from([(100, 1_700_000_000), (101, 1_700_000_600)]),
        )
        .unwrap();
        // A time already known is kept, the rest is added.
        record(&path, &HashMap::from([(100, 5), (102, 1_700_001_200)])).unwrap();
        let known = read(&path);
        assert_eq!(
            known,
            HashMap::from([
                (100, 1_700_000_000),
                (101, 1_700_000_600),
                (102, 1_700_001_200)
            ])
        );
    }

    #[test]
    fn a_component_of_another_version_reads_as_no_times_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        record(&path, &HashMap::from([(100, 1_700_000_000)])).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "UPDATE schema_versions SET version = 2 WHERE component = ?1",
            [COMPONENT],
        )
        .unwrap();
        drop(db);
        assert!(read(&path).is_empty());
        assert!(record(&path, &HashMap::from([(101, 1_700_000_600)])).is_err());
        let db = rusqlite::Connection::open(&path).unwrap();
        let rows: i64 = db
            .query_row("SELECT count(*) FROM block_times", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }
}
