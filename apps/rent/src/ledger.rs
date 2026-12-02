//! The rentals a fleet made, in `rentals.sqlite`: each written before its
//! market is asked, so that one the market made and did not tell of is
//! still known to be ours, and only ours are ever released.
//!
//! A rental is *asked* (written, its market not yet known to have made
//! it), then *made* (the market's id known), maybe *released* (asked to
//! be, which is retried until done) and finally *ended* (over, or never
//! made). A machine that failed is *avoided* for a while.
//!
//! No earlier release rented, so a missing file proves there is nothing
//! to know of: it is made.

use std::{collections::HashSet, path::Path};

use licash_store::{Error, Kind};
use rusqlite::{params, Connection, OptionalExtension};

const DDL: &str = "
CREATE TABLE rentals (
    tag TEXT PRIMARY KEY,
    market TEXT NOT NULL,
    offer TEXT NOT NULL,
    host TEXT NOT NULL,
    image TEXT NOT NULL,
    usd_hour REAL NOT NULL,
    asked_at INTEGER NOT NULL,
    rental_id TEXT,
    release_at INTEGER,
    ended_at INTEGER,
    note TEXT,
    said_made INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE UNIQUE INDEX rentals_by_id ON rentals (market, rental_id) WHERE rental_id IS NOT NULL;
CREATE INDEX rentals_open ON rentals (ended_at);
CREATE TABLE avoided (
    market TEXT NOT NULL,
    host TEXT NOT NULL,
    until INTEGER NOT NULL,
    why TEXT NOT NULL,
    PRIMARY KEY (market, host)
) STRICT;
";

/// The machines that did their work: preferred once one failed.
const PROVEN_DDL: &str = "
CREATE TABLE proven (
    market TEXT NOT NULL,
    host TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (market, host)
) STRICT;
";

/// A rental of the ledger.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub tag: String,
    pub market: String,
    pub offer: String,
    pub host: String,
    pub image: String,
    pub usd_hour: f64,
    pub asked_at: i64,
    /// The market's id, once known.
    pub id: Option<String>,
    /// When it was to be released, if it was.
    pub release_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub note: Option<String>,
    /// Its market said it made it, telling no id, and it was not found.
    pub said_made: bool,
}

pub struct Ledger {
    conn: Connection,
}

impl Ledger {
    /// The ledger at `path`, made if there is none.
    pub fn open(path: &Path) -> Result<Self, Error> {
        // Empty, and no write-ahead log: a crash while it was made (its WAL
        // mode, set first, writes its header), before any rental was.
        let empty = |p: &Path| std::fs::metadata(p).map(|m| m.len() == 0);
        let wal = path.with_extension("sqlite-wal");
        if empty(path).unwrap_or(false) && empty(&wal).unwrap_or(true) {
            tracing::warn!(path = %path.display(), "an empty ledger, its making cut short: made again");
            std::fs::remove_file(path)?;
            let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
            let _ = std::fs::remove_file(&wal);
        }
        let mut conn = if path.try_exists()? {
            licash_store::open(path, Kind::Rentals)?
        } else {
            licash_store::create(path, Kind::Rentals)?
        };
        licash_store::component(&mut conn, "rentals", 1, DDL)?;
        licash_store::component(&mut conn, "proven", 1, PROVEN_DDL)?;
        Ok(Self { conn })
    }

    /// A rental about to be asked of its market.
    pub fn ask(&mut self, e: &Entry) -> Result<(), Error> {
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(
                "INSERT INTO rentals (tag, market, offer, host, image, usd_hour, asked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![e.tag, e.market, e.offer, e.host, e.image, e.usd_hour, e.asked_at],
            )?;
            Ok(())
        })
    }

    /// Its market's id for it, now known.
    pub fn made(&mut self, tag: &str, id: &str) -> Result<(), Error> {
        self.update(
            "UPDATE rentals SET rental_id = ?2 WHERE tag = ?1 AND rental_id IS NULL",
            tag,
            id,
        )
    }

    /// Its market said it made it, and it was not found.
    pub fn said_made(&mut self, tag: &str) -> Result<(), Error> {
        licash_store::write(&mut self.conn, |tx| {
            tx.execute("UPDATE rentals SET said_made = 1 WHERE tag = ?1", [tag])?;
            Ok(())
        })
    }

    /// To be released: kept until it is.
    pub fn release(&mut self, tag: &str, why: &str) -> Result<(), Error> {
        let now = licash_store::now();
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(
                "UPDATE rentals SET release_at = ?2, note = ?3
                 WHERE tag = ?1 AND release_at IS NULL AND ended_at IS NULL",
                params![tag, now, why],
            )?;
            Ok(())
        })
    }

    /// Over, or never made.
    pub fn ended(&mut self, tag: &str, why: &str) -> Result<(), Error> {
        let now = licash_store::now();
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(
                "UPDATE rentals SET ended_at = ?2, note = coalesce(note || '; ', '') || ?3
                 WHERE tag = ?1 AND ended_at IS NULL",
                params![tag, now, why],
            )?;
            Ok(())
        })
    }

    /// The rentals not ended, oldest first.
    pub fn open_entries(&self) -> Result<Vec<Entry>, Error> {
        self.select("WHERE ended_at IS NULL ORDER BY asked_at, rowid", [])
    }

    pub fn entry(&self, tag: &str) -> Result<Option<Entry>, Error> {
        Ok(self.select("WHERE tag = ?1", [tag])?.into_iter().next())
    }

    /// The ids of `market`'s rentals in the ledger, ended or not: those
    /// a rental found by machine and time cannot be.
    pub fn ids(&self, market: &str) -> Result<HashSet<String>, Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT rental_id FROM rentals WHERE market = ?1 AND rental_id IS NOT NULL")?;
        let ids = stmt
            .query_map([market], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Avoid `market`'s machine `host` until `until`.
    pub fn avoid(&mut self, market: &str, host: &str, until: i64, why: &str) -> Result<(), Error> {
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(
                "INSERT INTO avoided (market, host, until, why) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (market, host) DO UPDATE SET until = max(until, ?3), why = ?4",
                params![market, host, until, why],
            )?;
            Ok(())
        })
    }

    /// `market`'s machines avoided at `now`.
    pub fn avoided(&self, market: &str, now: i64) -> Result<HashSet<String>, Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT host FROM avoided WHERE market = ?1 AND until > ?2")?;
        let hosts = stmt
            .query_map(params![market, now], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// The machine `host` of `market` did its work, at `at`.
    pub fn proven(&mut self, market: &str, host: &str, at: i64) -> Result<(), Error> {
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(
                "INSERT INTO proven (market, host, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (market, host) DO UPDATE SET at = excluded.at",
                params![market, host, at],
            )?;
            Ok(())
        })
    }

    /// The machines of `market` that did their work.
    pub fn proven_hosts(&self, market: &str) -> Result<HashSet<String>, Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT host FROM proven WHERE market = ?1")?;
        let hosts = stmt
            .query_map(params![market], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// Asked `secs` earlier than written.
    #[cfg(test)]
    pub fn backdate(&mut self, tag: &str, secs: i64) -> Result<(), Error> {
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(
                "UPDATE rentals SET asked_at = asked_at - ?2 WHERE tag = ?1",
                params![tag, secs],
            )?;
            Ok(())
        })
    }

    fn update(&mut self, sql: &str, tag: &str, value: &str) -> Result<(), Error> {
        licash_store::write(&mut self.conn, |tx| {
            tx.execute(sql, params![tag, value])?;
            Ok(())
        })
    }

    fn select<P: rusqlite::Params>(&self, filter: &str, p: P) -> Result<Vec<Entry>, Error> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT tag, market, offer, host, image, usd_hour, asked_at, rental_id,
                    release_at, ended_at, note, said_made
             FROM rentals {filter}"
        ))?;
        let rows = stmt
            .query_map(p, |r| {
                Ok(Entry {
                    tag: r.get(0)?,
                    market: r.get(1)?,
                    offer: r.get(2)?,
                    host: r.get(3)?,
                    image: r.get(4)?,
                    usd_hour: r.get(5)?,
                    asked_at: r.get(6)?,
                    id: r.get(7)?,
                    release_at: r.get(8)?,
                    ended_at: r.get(9)?,
                    note: r.get(10)?,
                    said_made: r.get(11)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The tag of `market`'s rental `id`, if it is ours.
    pub fn tag_of(&self, market: &str, id: &str) -> Result<Option<String>, Error> {
        Ok(self
            .conn
            .query_row(
                "SELECT tag FROM rentals WHERE market = ?1 AND rental_id = ?2",
                [market, id],
                |r| r.get(0),
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tag: &str) -> Entry {
        Entry {
            tag: tag.into(),
            market: "clore".into(),
            offer: "7".into(),
            host: "7".into(),
            image: "img".into(),
            usd_hour: 0.2,
            asked_at: 100,
            id: None,
            release_at: None,
            ended_at: None,
            note: None,
            said_made: false,
        }
    }

    #[test]
    fn a_rental_asked_made_released_and_ended() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rentals.sqlite");
        let mut ledger = Ledger::open(&path).unwrap();
        ledger.ask(&entry("a")).unwrap();
        ledger.ask(&entry("b")).unwrap();
        assert!(ledger.ask(&entry("a")).is_err(), "a tag is asked once");
        ledger.made("a", "900").unwrap();
        ledger.made("a", "901").unwrap();
        assert_eq!(
            ledger.entry("a").unwrap().unwrap().id.as_deref(),
            Some("900"),
            "its id kept"
        );
        assert_eq!(ledger.tag_of("clore", "900").unwrap().as_deref(), Some("a"));
        assert_eq!(
            ledger.ids("clore").unwrap(),
            HashSet::from(["900".to_string()])
        );
        ledger.release("a", "done").unwrap();
        ledger.ended("b", "never made").unwrap();
        drop(ledger);

        // Kept across a restart.
        let mut ledger = Ledger::open(&path).unwrap();
        let open = ledger.open_entries().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].tag, "a");
        assert!(open[0].release_at.is_some());
        ledger.ended("a", "released").unwrap();
        assert!(ledger.open_entries().unwrap().is_empty());
        let a = ledger.entry("a").unwrap().unwrap();
        assert_eq!(a.note.as_deref(), Some("done; released"));
        assert_eq!(
            ledger.ids("clore").unwrap().len(),
            1,
            "an ended rental's id is still ours"
        );
    }

    #[test]
    fn a_machine_avoided_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(&dir.path().join("rentals.sqlite")).unwrap();
        ledger.avoid("vast", "42", 200, "no SSH").unwrap();
        ledger.avoid("vast", "42", 150, "again").unwrap();
        assert!(ledger.avoided("vast", 199).unwrap().contains("42"));
        assert!(ledger.avoided("vast", 200).unwrap().is_empty());
        assert!(ledger.avoided("clore", 0).unwrap().is_empty());
    }

    #[test]
    fn another_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rentals.sqlite");
        drop(licash_store::create(&path, Kind::Hub).unwrap());
        assert!(Ledger::open(&path).is_err());
    }

    #[test]
    fn one_cut_short_while_made_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rentals.sqlite");
        // What it rests on: a ledger just made has its header written,
        // before any checkpoint.
        drop(licash_store::create(&path, Kind::Rentals).unwrap());
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"").unwrap();
        let mut ledger = Ledger::open(&path).unwrap();
        ledger.ask(&entry("licash-1")).unwrap();
        assert_eq!(ledger.open_entries().unwrap().len(), 1);
        // Empty beside a log with something in it: refused, not made again.
        drop(ledger);
        let other = dir.path().join("other.sqlite");
        std::fs::write(&other, b"").unwrap();
        std::fs::write(other.with_extension("sqlite-wal"), b"x").unwrap();
        assert!(Ledger::open(&other).is_err());
        assert!(other.exists(), "left as it is");
    }
}
