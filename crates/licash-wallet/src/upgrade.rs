//! Giving up the notes of a wallet of a build before value notes (schema
//! 7) to read it again, keeping what it holds on Bitcoin.
//!
//! The owner decides, never a build that opens a file: [`upgrade_summary`]
//! tells what the file holds and has under way, [`give_up_notes`] makes it a
//! wallet of this build. Its seed, address and network are kept, and its
//! silent payment coins, the transactions it made of them, where it looked
//! for payments and its cold storage: tables of the same layout in both
//! schemas. Every other table of the file is dropped, those of the other
//! components too (they are made fresh when used): its notes, hubs, locks,
//! payouts and deposits, and the contracts held there, whatever stage they
//! are at. The file as it was, with the files beside it that went with it,
//! is kept aside, for the build before to read.

use std::path::{Path, PathBuf};

use licash_store::Kind;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::{
    codes::{private_dir, stored},
    store::{COMPONENT, SCHEMA, VERSION},
    Error,
};

/// The schema this file is upgraded from.
const FROM: i64 = 7;

/// The tables kept, each with every column it had: a column added since is
/// null.
const KEPT: [&str; 8] = [
    "meta",
    "silent_scan",
    "silent_blocks",
    "silent_coins",
    "silent_spends",
    "silent_fallback",
    "cold",
    "cold_coins",
];

/// The prefix of a kept table's name while the tables are made anew.
const OLD: &str = "upgrade_old_";

/// Where beside the wallet's file the build before kept what it makes of
/// its contracts: in a directory of its id each.
const CONTRACTS: &str = "contracts";

/// The notes of a wallet at one hub, as of the build before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HubNotes {
    pub hub: String,
    pub count: u64,
    pub msat: u64,
}

/// A number of things worth `total`, in satoshis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counted {
    pub count: u64,
    pub total: u64,
}

/// What a wallet of schema 7 holds, and so what [`give_up_notes`] keeps or
/// gives up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UpgradeSummary {
    pub network: String,
    /// Given up: its notes not spent, by hub.
    pub notes: Vec<HubNotes>,
    /// Given up: contracts not ended, by their value.
    pub contracts: Counted,
    /// Given up: payouts and deposits not done nor failed.
    pub payouts: u64,
    pub deposits: u64,
    /// Given up: the locks paying it whose preimage it revealed.
    pub owed_locks: u64,
    /// Kept, to broadcast again: the transactions it made of its coins
    /// that are not in a block.
    pub unconfirmed_spends: u64,
    /// Kept: its unspent coins on Bitcoin, in satoshis.
    pub coins: Counted,
    /// Kept: its cold storage, if it has one, and the coins found there.
    pub cold: Option<Counted>,
}

impl UpgradeSummary {
    /// Whether giving up its notes gives up something under way or worth
    /// something: a note, a contract not ended, a payout, a
    /// deposit, a lock owed, or a spend not in a block.
    pub fn pending(&self) -> bool {
        !self.notes.is_empty()
            || self.contracts.count > 0
            || self.payouts > 0
            || self.deposits > 0
            || self.owed_locks > 0
            || self.unconfirmed_spends > 0
    }
}

/// What the wallet file at `path` holds and has under way, read as it is:
/// none if it is of this build's schema already. A file that is neither is
/// refused.
pub fn upgrade_summary(path: &Path) -> Result<Option<UpgradeSummary>, Error> {
    let Some(conn) = licash_store::inspect(path, Kind::Wallet).map_err(stored)? else {
        return Err(Error::Setup(format!("no wallet at {}", path.display())));
    };
    if !from_schema(&conn)? {
        return Ok(None);
    }
    let network = conn.query_row("SELECT network FROM meta", [], |r| r.get(0))?;
    let notes = if present(&conn, &["notes", "keysets", "reach"])? {
        let mut stmt = conn.prepare(
            "SELECT COALESCE(r.url, 'hub ' || k.hub), COUNT(*), SUM(n.denom)
             FROM notes n JOIN keysets k ON k.id = n.keyset
             LEFT JOIN reach r ON r.hub = k.hub
             WHERE n.spent_by IS NULL AND n.gone_at IS NULL
             GROUP BY 1 ORDER BY 1",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(HubNotes {
                hub: r.get(0)?,
                count: unsigned(r, 1)?,
                msat: unsigned(r, 2)?,
            })
        })?;
        rows.collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    let tip = chain_tip(&conn)?;
    let mut ended = String::new();
    if present(&conn, &["contract_folds"])? {
        ended.push_str(" AND id NOT IN (SELECT id FROM contract_folds)");
    }
    if present(&conn, &["contract_recoveries"])? {
        ended.push_str(
            " AND id NOT IN (SELECT id FROM contract_recoveries WHERE stage IN ('done', 'lost'))",
        );
    }
    let funded = if present(&conn, &["deposit_fundings"])? {
        " OR hash IN (SELECT hash FROM deposit_fundings)"
    } else {
        ""
    };
    Ok(Some(UpgradeSummary {
        network,
        notes,
        contracts: counted(
            &conn,
            "contracts",
            &format!(
                "SELECT COUNT(*), COALESCE(SUM(value), 0) FROM contracts
                 WHERE abandoned IS NULL AND (fate IS NULL OR fate != 'dead')
                   AND close_height > {tip}{ended}"
            ),
        )?,
        payouts: counted(
            &conn,
            "payouts",
            "SELECT COUNT(*), 0 FROM payouts WHERE done_at IS NULL AND failed IS NULL",
        )?
        .count,
        deposits: counted(
            &conn,
            "deposits",
            &format!(
                "SELECT COUNT(*), 0 FROM deposits
                 WHERE done_at IS NULL AND canceled IS NULL
                   AND (lock IS NOT NULL OR refund IS NOT NULL{funded})"
            ),
        )?
        .count,
        owed_locks: counted(
            &conn,
            "owed_locks",
            &format!(
                "SELECT COUNT(*), 0 FROM owed_locks
                 WHERE claimed_by IS NULL AND expiry_height > {tip}"
            ),
        )?
        .count,
        unconfirmed_spends: counted(
            &conn,
            "silent_spends",
            "SELECT COUNT(*), 0 FROM silent_spends s
             WHERE EXISTS (SELECT 1 FROM silent_coins c
                           WHERE c.spent_by = s.txid AND c.spent_height IS NULL)",
        )?
        .count,
        coins: counted(
            &conn,
            "silent_coins",
            "SELECT COUNT(*), COALESCE(SUM(value), 0) FROM silent_coins
             WHERE spent_height IS NULL",
        )?,
        cold: match counted(&conn, "cold", "SELECT COUNT(*), 0 FROM cold")?.count {
            0 => None,
            _ => Some(counted(
                &conn,
                "cold_coins",
                "SELECT COUNT(*), COALESCE(SUM(value), 0) FROM cold_coins
                 WHERE spent_height IS NULL",
            )?),
        },
    }))
}

/// Make the wallet file at `path`, of schema 7, one of this build's,
/// keeping what [`UpgradeSummary`] says is kept, and return where the file
/// as it was, and the files beside it that went with it, are kept: a
/// directory of its own, named by the time, for the build before to read.
///
/// An attempt that fails before the file is rewritten leaves it as it was,
/// the files moved beside it put back; a later attempt makes another
/// directory.
pub fn give_up_notes(path: &Path) -> Result<PathBuf, Error> {
    let mut conn = licash_store::open(path, Kind::Wallet).map_err(stored)?;
    if !from_schema(&conn)? {
        return Err(Error::Setup(format!(
            "{} is already upgraded: nothing to give up",
            path.display()
        )));
    }
    let name = path
        .file_name()
        .ok_or_else(|| Error::Setup(format!("{} names no file", path.display())))?
        .to_string_lossy()
        .into_owned();
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let aside = dir
        .join(format!("{name}.before-value-notes"))
        .join(stamp(licash_store::now()));
    if aside.exists() {
        return Err(Error::Setup(format!("{} exists", aside.display())));
    }
    private_dir(&aside)?;

    let partial = aside.join(format!("{name}.partial"));
    licash_store::backup(&conn, &partial).map_err(stored)?;
    std::fs::rename(&partial, aside.join(&name)).map_err(|e| io(&aside, e))?;

    let mut moved = Vec::new();
    let beside = beside(&conn, &name)?;
    let rewritten =
        move_aside(dir, &aside, &beside, &mut moved).and_then(|()| rewrite_and_compact(&mut conn));
    if let Err(e) = rewritten {
        for (from, to) in moved.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
        return Err(e);
    }
    Ok(aside)
}

/// [`give_up_notes`] for the file at `path` where it is, with no copy of it
/// and no file beside it moved: for a caller that keeps the copy itself,
/// where the file system is not a directory this crate can write to (a
/// browser's). Whatever the caller keeps, it keeps before this is called:
/// the file is rewritten in one transaction, and a failure leaves it as it
/// was.
pub fn give_up_notes_in_place(path: &Path) -> Result<(), Error> {
    let mut conn = licash_store::open(path, Kind::Wallet).map_err(stored)?;
    if !from_schema(&conn)? {
        return Err(Error::Setup(format!(
            "{} is already upgraded: nothing to give up",
            path.display()
        )));
    }
    rewrite_and_compact(&mut conn)
}

/// [`rewrite`], then the file made as small as it can be: the file is
/// rewritten whatever the compaction does.
fn rewrite_and_compact(conn: &mut Connection) -> Result<(), Error> {
    rewrite(conn)?;
    let _ = conn.execute_batch("VACUUM");
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    Ok(())
}

/// Whether the wallet in `conn` is of schema 7: an error if it is of no
/// other schema this build knows.
fn from_schema(conn: &Connection) -> Result<bool, Error> {
    match licash_store::component_version(conn, COMPONENT).map_err(stored)? {
        Some(FROM) => Ok(true),
        Some(VERSION) => Ok(false),
        Some(v) if v < FROM => Err(Error::Setup(format!(
            "a wallet of an earlier version (schema {v}) is refused, and left as it is: \
             only a wallet of schema {FROM} is upgraded"
        ))),
        Some(v) => Err(Error::Setup(format!(
            "wallet schema {v}, this build reads {VERSION}"
        ))),
        None => Err(Error::Setup(
            "no wallet in this file: it holds another's tables only".to_owned(),
        )),
    }
}

/// Whether every one of `names` is a table or view of the file.
fn present(conn: &Connection, names: &[&str]) -> Result<bool, Error> {
    for name in names {
        let found: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE name = ?1",
            [name],
            |r| r.get(0),
        )?;
        if found == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The block the wallet last looked in, as the build before took the
/// chain's tip: 0 if it looked in none, which ends nothing.
fn chain_tip(conn: &Connection) -> Result<i64, Error> {
    if !present(conn, &["silent_scan"])? {
        return Ok(0);
    }
    let next: Option<i64> = conn
        .query_row("SELECT next_height FROM silent_scan", [], |r| r.get(0))
        .optional()?;
    Ok(next.map_or(0, |next| (next - 1).max(0)))
}

/// The count and total `sql` selects, none if `table` is not in the file.
fn counted(conn: &Connection, table: &str, sql: &str) -> Result<Counted, Error> {
    if !present(conn, &[table])? {
        return Ok(Counted::default());
    }
    Ok(conn.query_row(sql, [], |r| {
        Ok(Counted {
            count: unsigned(r, 0)?,
            total: unsigned(r, 1)?,
        })
    })?)
}

/// What lies beside the wallet file `name` that went with it, as paths
/// relative to its directory: the wallets of its bearer notes and extra
/// codes, what its collection said, and each contract's kept instances.
fn beside(conn: &Connection, name: &str) -> Result<Vec<PathBuf>, Error> {
    let mut beside: Vec<PathBuf> = ["bearer", "codes", "collect"]
        .iter()
        .map(|suffix| PathBuf::from(format!("{name}.{suffix}")))
        .collect();
    if present(conn, &["contracts"])? {
        let mut stmt = conn.prepare("SELECT id FROM contracts ORDER BY id")?;
        let ids = stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        for id in ids {
            beside.push(Path::new(CONTRACTS).join(hex::encode(id?)));
        }
    }
    Ok(beside)
}

/// Move each of `beside` that is in `dir` to the same place in `aside`,
/// telling what was moved, from where to where.
fn move_aside(
    dir: &Path,
    aside: &Path,
    beside: &[PathBuf],
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), Error> {
    for relative in beside {
        let from = dir.join(relative);
        if std::fs::symlink_metadata(&from).is_err() {
            continue;
        }
        let to = aside.join(relative);
        if let Some(parent) = to.parent() {
            private_dir(parent)?;
        }
        std::fs::rename(&from, &to).map_err(|e| io(&from, e))?;
        moved.push((from, to));
    }
    Ok(())
}

/// The file's tables made anew in one transaction, the kept ones' rows put
/// back, and every coin's reservation by an owner that is gone released.
fn rewrite(conn: &mut Connection) -> Result<(), Error> {
    conn.pragma_update(None, "foreign_keys", false)?;
    let made = (|| {
        let tx = licash_store::begin(conn)?;
        if !from_schema(&tx)? {
            return Err(Error::Setup("the wallet was upgraded meanwhile".to_owned()));
        }
        for table in KEPT {
            if !present(&tx, &[table])? {
                return Err(Error::Setup(format!("the wallet has no table {table}")));
            }
            tx.execute_batch(&format!("ALTER TABLE {table} RENAME TO {OLD}{table}"))?;
        }
        for kind in ["view", "trigger", "table"] {
            let mut stmt = tx.prepare(
                "SELECT name FROM sqlite_schema
                 WHERE type = ?1 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                   AND name != 'schema_versions' AND name NOT LIKE 'upgrade\\_old\\_%' ESCAPE '\\'",
            )?;
            let names = stmt
                .query_map([kind], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for name in names {
                let name = name.replace('"', "\"\"");
                tx.execute_batch(&format!("DROP {kind} \"{name}\""))?;
            }
        }
        tx.execute("DELETE FROM schema_versions", [])?;
        licash_store::component_in(&tx, COMPONENT, VERSION, SCHEMA).map_err(stored)?;
        for table in KEPT {
            let columns = tx
                .prepare(&format!("PRAGMA table_info({OLD}{table})"))?
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            tx.execute_batch(&format!(
                "INSERT INTO {table} ({columns}) SELECT {columns} FROM {OLD}{table};
                 DROP TABLE {OLD}{table};"
            ))?;
        }
        tx.execute(
            "UPDATE silent_coins SET spent_by = NULL
             WHERE spent_height IS NULL AND spent_by IS NOT NULL
               AND spent_by NOT IN (SELECT txid FROM silent_spends)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    })();
    let restored = conn.pragma_update(None, "foreign_keys", true);
    made?;
    Ok(restored?)
}

/// Column `at` of `row`, a count or an amount, which is never negative.
fn unsigned(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<u64> {
    Ok(row.get::<_, i64>(at)?.max(0) as u64)
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Setup(format!("{}: {e}", path.display()))
}

/// `seconds` since 1970 as the UTC time `YYYYMMDDTHHMMSSZ`, as the name of
/// the copy [`give_up_notes`] keeps is made, for a caller that keeps its own.
pub fn stamp(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        time / 3_600,
        time % 3_600 / 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::stamp;

    #[test]
    fn a_stamp_is_the_time_in_utc() {
        assert_eq!(stamp(0), "19700101T000000Z");
        assert_eq!(stamp(1_700_000_000), "20231114T221320Z");
        assert_eq!(stamp(951_782_399), "20000228T235959Z");
        assert_eq!(stamp(951_782_400), "20000229T000000Z");
    }
}
