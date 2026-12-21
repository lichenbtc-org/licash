//! The hub's backups ([`licash_api::backups`]): objects wallets wrote and
//! paid for, each kept for [`backups::Terms::kept_for`] from its write or
//! renewal, in a file of their own, `backups.sqlite`, the component
//! `backups`: bulk data apart from the hub's database, and losing it loses
//! only the backups.
//!
//! Its two tables are not joined: `objects` holds what is kept, and `used`
//! the spends that paid, so that none pays twice. Nothing records which
//! spend paid for which object. A spend is recorded for good: one forgotten
//! would pay again, as the ledger releases it again as it did before.

use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

use licash_api::backups::{self, OBJECT};
use licash_store::Kind;
use rusqlite::{params, Connection, OptionalExtension};

/// The component the backups' tables are, and its version.
const COMPONENT: &str = "backups";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- Each object kept, by its id, and when it is forgotten, in unix seconds.
CREATE TABLE objects (
    id BLOB PRIMARY KEY,
    body BLOB NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX objects_by_expiry ON objects (expires_at);
-- The proposals of the spends that paid for an object.
CREATE TABLE used (
    proposal BLOB PRIMARY KEY
) STRICT;
";

/// The backups, in their file.
pub struct Backups {
    conn: Mutex<Connection>,
    terms: backups::Terms,
    /// The most objects it keeps at once.
    max_objects: u64,
}

/// What came of a write that [`Backups::put`] did not keep.
#[derive(Debug, PartialEq, Eq)]
pub enum Put<E> {
    /// Kept until, in unix seconds.
    Kept(i64),
    /// The id holds another object, or the spend paid for another.
    Taken,
    /// It keeps all the objects it will, and the id is a new one.
    Full,
    /// The payment was refused, nothing kept.
    Unpaid(E),
}

impl Backups {
    /// The backups in the file at `path`, made if the hub never kept any
    /// there, keeping at most `max_objects` on `terms`.
    pub fn open(path: &Path, terms: backups::Terms, max_objects: u64) -> anyhow::Result<Self> {
        let mut conn = match licash_store::exists(path) {
            true => licash_store::open(path, Kind::Hub)?,
            false => licash_store::create(path, Kind::Hub)?,
        };
        licash_store::component(&mut conn, COMPONENT, VERSION, SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
            terms,
            max_objects,
        })
    }

    /// What it asks to keep an object, as the hub's info tells.
    pub fn terms(&self) -> backups::Terms {
        self.terms
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The object kept under `id` and until when, if it is kept now.
    pub fn get(&self, id: &[u8; 32]) -> anyhow::Result<Option<(Vec<u8>, i64)>> {
        let found = self.conn().query_row(
            "SELECT body, expires_at FROM objects WHERE id = ?1 AND expires_at > ?2",
            params![id, now()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        );
        Ok(found.optional()?)
    }

    /// Keep `body`, [`OBJECT`] bytes, under `id`, paid for by the spend of
    /// `proposal`, which `pay` takes as payment: called only once the object
    /// and the spend are written in the transaction that commits them, so
    /// that a write that fails or is refused releases nothing, and a refused
    /// payment keeps nothing. A commit failing after `pay` leaves the spend
    /// released, and the same write again keeps the object, as the release
    /// is idempotent and no spend is recorded.
    ///
    /// Of a spend that paid already, the same object answers as before; the
    /// same object paid for by another spend is renewed, kept from now on.
    /// Objects past their time are forgotten first.
    pub fn put<E>(
        &self,
        id: &[u8; 32],
        proposal: &[u8; 32],
        body: &[u8],
        pay: impl FnOnce() -> Result<(), E>,
    ) -> anyhow::Result<Put<E>> {
        anyhow::ensure!(body.len() == OBJECT, "an object is {OBJECT} bytes");
        let now = now();
        let mut conn = self.conn();
        let tx = licash_store::begin(&mut conn)?;
        tx.execute("DELETE FROM objects WHERE expires_at <= ?1", [now])?;
        let held: Option<(Vec<u8>, i64)> = tx
            .query_row(
                "SELECT body, expires_at FROM objects WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if held.as_ref().is_some_and(|(held, _)| held != body) {
            return Ok(Put::Taken);
        }
        let paid: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM used WHERE proposal = ?1)",
            [proposal],
            |r| r.get(0),
        )?;
        if paid {
            return Ok(match held {
                Some((_, until)) => Put::Kept(until),
                None => Put::Taken,
            });
        }
        if held.is_none() {
            let kept: i64 = tx.query_row("SELECT count(*) FROM objects", [], |r| r.get(0))?;
            if u64::try_from(kept).unwrap_or(u64::MAX) >= self.max_objects {
                return Ok(Put::Full);
            }
        }
        let until = now.saturating_add(self.terms.kept_for);
        tx.execute("INSERT INTO used (proposal) VALUES (?1)", [proposal])?;
        tx.execute(
            "INSERT INTO objects (id, body, expires_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET expires_at = excluded.expires_at",
            params![id, body, until],
        )?;
        if let Err(refused) = pay() {
            return Ok(Put::Unpaid(refused));
        }
        tx.commit()?;
        Ok(Put::Kept(until))
    }
}

fn now() -> i64 {
    licash_store::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(dir: &Path, max_objects: u64) -> Backups {
        let terms = backups::Terms {
            kept_for: 100,
            ..Default::default()
        };
        Backups::open(&dir.join("backups.sqlite"), terms, max_objects).unwrap()
    }

    fn put(store: &Backups, id: u8, proposal: u8, body: u8) -> Put<()> {
        let body = vec![body; OBJECT];
        store
            .put(&[id; 32], &[proposal; 32], &body, || Ok(()))
            .unwrap()
    }

    fn kept(put: Put<()>) -> i64 {
        match put {
            Put::Kept(until) => until,
            other => panic!("{other:?}"),
        }
    }

    fn rows(store: &Backups, table: &str) -> i64 {
        let sql = format!("SELECT count(*) FROM {table}");
        store.conn().query_row(&sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn an_object_is_written_read_and_asked_for_again_with_the_same_answer() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 10);
        assert!(store.get(&[1; 32]).unwrap().is_none());
        let until = kept(put(&store, 1, 1, 7));
        assert!(until >= now() + 99);
        assert_eq!(store.get(&[1; 32]).unwrap(), Some((vec![7; OBJECT], until)));
        // The same spend and object again, as when its answer was lost.
        assert_eq!(kept(put(&store, 1, 1, 7)), until);
        assert_eq!((rows(&store, "objects"), rows(&store, "used")), (1, 1));
    }

    #[test]
    fn a_spend_pays_for_one_object_and_an_id_holds_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 10);
        kept(put(&store, 1, 1, 7));
        assert_eq!(put(&store, 2, 1, 7), Put::Taken, "the spend paid already");
        assert_eq!(put(&store, 1, 2, 8), Put::Taken, "the id holds another");
        assert_eq!(rows(&store, "used"), 1, "a refused write takes no spend");
        assert!(store.get(&[2; 32]).unwrap().is_none());
    }

    #[test]
    fn a_refused_payment_keeps_nothing_and_uses_no_spend() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 10);
        let body = vec![1; OBJECT];
        let put = store
            .put(&[1; 32], &[1; 32], &body, || Err("unpaid"))
            .unwrap();
        assert_eq!(put, Put::Unpaid("unpaid"));
        assert_eq!((rows(&store, "objects"), rows(&store, "used")), (0, 0));
        kept(self::put(&store, 1, 1, 1));
    }

    #[test]
    fn a_failed_insert_releases_nothing_and_the_same_write_again_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 10);
        let body = vec![1; OBJECT];
        store
            .conn()
            .execute_batch(
                "CREATE TRIGGER fail BEFORE INSERT ON objects
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
            .unwrap();
        let mut paid = 0;
        let failed = store.put(&[1; 32], &[1; 32], &body, || {
            paid += 1;
            Ok::<(), ()>(())
        });
        assert!(failed.is_err());
        assert_eq!(paid, 0, "the spend is released only once it can be kept");
        assert_eq!((rows(&store, "objects"), rows(&store, "used")), (0, 0));

        store.conn().execute_batch("DROP TRIGGER fail").unwrap();
        let again = store.put(&[1; 32], &[1; 32], &body, || {
            paid += 1;
            Ok::<(), ()>(())
        });
        assert!(matches!(again.unwrap(), Put::Kept(_)));
        assert_eq!(paid, 1);
        assert_eq!((rows(&store, "objects"), rows(&store, "used")), (1, 1));
    }

    #[test]
    fn a_fresh_payment_renews_an_object_and_a_forgotten_one_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 10);
        kept(put(&store, 1, 1, 7));
        kept(put(&store, 2, 2, 8));
        let expire = |id: u8, at: i64| {
            let sql = "UPDATE objects SET expires_at = ?2 WHERE id = ?1";
            store
                .conn()
                .execute(sql, params![[id; 32].as_slice(), at])
                .unwrap();
        };
        expire(1, now() + 10);
        expire(2, now() - 1);
        assert!(store.get(&[2; 32]).unwrap().is_none(), "expired is absent");
        assert_eq!(rows(&store, "objects"), 2, "not yet forgotten");
        let renewed = kept(put(&store, 1, 3, 7));
        assert!(renewed >= now() + 99);
        assert_eq!(store.get(&[1; 32]).unwrap().unwrap().1, renewed);
        assert_eq!(rows(&store, "objects"), 1, "forgotten by the next write");
        assert_eq!(rows(&store, "used"), 3, "spends are recorded for good");
        // An expired id is free for another object, paid by a new spend.
        expire(1, now() - 1);
        kept(put(&store, 1, 4, 9));
        assert_eq!(store.get(&[1; 32]).unwrap().unwrap().0, vec![9; OBJECT]);
    }

    #[test]
    fn a_full_store_refuses_new_ids_but_renews_what_it_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 2);
        kept(put(&store, 1, 1, 1));
        kept(put(&store, 2, 2, 2));
        assert_eq!(put(&store, 3, 3, 3), Put::Full);
        assert_eq!(rows(&store, "used"), 2, "a refused write takes no spend");
        kept(put(&store, 2, 4, 2));
        let sql = "UPDATE objects SET expires_at = ?1 WHERE id = ?2";
        store
            .conn()
            .execute(sql, params![now() - 1, [1u8; 32]])
            .unwrap();
        kept(put(&store, 3, 3, 3));
    }

    #[test]
    fn a_wrong_size_is_refused_and_a_file_that_is_not_a_hubs_is_too() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 10);
        assert!(store
            .put::<()>(&[1; 32], &[1; 32], &[0; 5], || Ok(()))
            .is_err());
        drop(store);
        // Reopened: what was kept stays.
        let store = open(dir.path(), 10);
        kept(put(&store, 1, 1, 1));
        drop(store);
        assert_eq!(
            open(dir.path(), 10).get(&[1; 32]).unwrap().unwrap().0.len(),
            OBJECT
        );

        let other = dir.path().join("other.sqlite");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE t (x INTEGER)")
            .unwrap();
        assert!(Backups::open(&other, Default::default(), 1).is_err());
    }
}
