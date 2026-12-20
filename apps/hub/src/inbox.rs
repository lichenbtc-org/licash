//! The hub's inbox ([`licash_api::inbox`]): the payments it released that
//! their payers asked it to keep for their payees, for
//! [`inbox::Terms::kept_for`], in the hub's database, the component `inbox`.
//! Nothing in it is secret, and losing it loses only the payments kept:
//! their payers mail them once no ack comes. A payment the hub's ledger
//! holds as released, in every byte, is kept as a reference to it, the
//! ledger never deleting it, with its note alone: the rest is read from the
//! ledger when taken. Its sequence numbers start, at
//! each opening, above the time of day in microseconds, so that they only
//! grow even when the rows are lost or an older copy restored.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicI64, Ordering},
        Mutex, MutexGuard,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use licash::{amount::Msat, spend::ProposalId};
use licash_api::{
    inbox::{self, batches, Entry, Feed, Receipt},
    Hex,
};
use licash_store::{Kind, Run, Step};
use rusqlite::{params, Connection, OptionalExtension};

/// The component the inbox's table is, and its version.
const COMPONENT: &str = "inbox";
const VERSION: i64 = 2;

/// 2 adds `note`, which a payment kept as a reference to the ledger's
/// release holds; the payments of rows of 1 are all in their JSON.
const STEPS: &[Step] = &[Step {
    from: 1,
    run: Run::Sql("ALTER TABLE inbox_kept ADD COLUMN note BLOB;"),
}];

const SCHEMA: &str = "
-- Each payment kept, by its proposal, as its payer asked: the tag its
-- payee finds it by, the key it takes it with, the commitment to its ack,
-- and the ack once told. The payment is a Receipt, in JSON, or empty for
-- one the ledger holds as released: then of the Receipt only its note, if
-- any, is here.
CREATE TABLE inbox_kept (
    seq INTEGER PRIMARY KEY,
    proposal BLOB NOT NULL UNIQUE,
    ephemeral BLOB NOT NULL,
    tag BLOB NOT NULL,
    key BLOB NOT NULL,
    commitment BLOB NOT NULL,
    ack BLOB,
    payment TEXT NOT NULL,
    kept_at INTEGER NOT NULL,
    note BLOB
) STRICT;
CREATE INDEX inbox_kept_by_key ON inbox_kept (key);
CREATE INDEX inbox_kept_by_time ON inbox_kept (kept_at);
";

/// The inbox, in its file.
pub struct Inbox {
    conn: Mutex<Connection>,
    /// What it asks to keep a payment.
    terms: inbox::Terms,
    /// The least sequence number to give next: from the opening's time of
    /// day on, above each given, though its row is forgotten since. Changed
    /// only under `conn`'s lock.
    next: AtomicI64,
}

impl Inbox {
    /// The inbox in the hub's database at `path`, made if the hub never
    /// kept one there, keeping payments on `terms`.
    pub fn open(path: &Path, terms: inbox::Terms) -> anyhow::Result<Self> {
        let mut conn = licash_store::open(path, Kind::Hub)?;
        licash_store::step_forward(&mut conn, COMPONENT, VERSION, STEPS)?;
        licash_store::component(&mut conn, COMPONENT, VERSION, SCHEMA)?;
        let micros = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("the clock")?
            .as_micros();
        Ok(Self {
            conn: Mutex::new(conn),
            terms,
            next: AtomicI64::new(i64::try_from(micros).context("the clock")?),
        })
    }

    /// What it asks to keep a payment, as the hub's info tells.
    pub fn terms(&self) -> inbox::Terms {
        self.terms
    }

    /// Whether a spend paying the hub `paid` in all, its fee counted, has
    /// its payment kept: none paying less than [`inbox::Terms::min_fee`].
    pub fn admits(&self, paid: Msat) -> bool {
        paid >= self.terms.min_fee
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keep the payment `receipt` of proposal `id`, of ephemeral key
    /// `ephemeral`, as `keep` asks: unless kept already, as first asked.
    /// Payments kept for longer than [`inbox::Terms::kept_for`] are forgotten.
    pub fn keep(
        &self,
        id: &ProposalId,
        ephemeral: &[u8; 33],
        keep: &inbox::Keep,
        receipt: &Receipt,
    ) -> anyhow::Result<()> {
        let (tag, key, commitment) = keep.decode()?;
        let now = now();
        let mut conn = self.conn();
        let tx = licash_store::begin(&mut conn)?;
        let (payment, note) = stored(&tx, id, receipt)?;
        tx.execute(
            "DELETE FROM inbox_kept WHERE kept_at < ?1",
            [now.saturating_sub(self.terms.kept_for)],
        )?;
        let last: Option<i64> =
            tx.query_row("SELECT max(seq) FROM inbox_kept", [], |r| r.get(0))?;
        let next = self.next.load(Ordering::Relaxed);
        let seq = last.map_or(next, |last| (last + 1).max(next));
        let kept = tx.execute(
            "INSERT INTO inbox_kept
                 (seq, proposal, ephemeral, tag, key, commitment, payment, kept_at, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT (proposal) DO NOTHING",
            params![
                seq,
                id.as_bytes(),
                ephemeral,
                tag,
                key,
                commitment,
                payment,
                now,
                note
            ],
        )?;
        tx.commit()?;
        if kept > 0 {
            // Its row forgotten, the next is still above it: a payee that
            // saw it would miss one given its number again.
            self.next.store(seq + 1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// The entries kept after `after`, at most [`inbox::MAX_ENTRIES`].
    pub fn feed(&self, after: u64) -> anyhow::Result<Feed> {
        let after = i64::try_from(after).unwrap_or(i64::MAX);
        let conn = self.conn();
        let mut query = conn.prepare(
            "SELECT seq, ephemeral, tag FROM inbox_kept WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let limit = inbox::MAX_ENTRIES as i64 + 1;
        let rows = query.query_map(params![after, limit], entry)?;
        let mut entries = rows.collect::<Result<Vec<_>, _>>()?;
        let more = entries.len() > inbox::MAX_ENTRIES;
        entries.truncate(inbox::MAX_ENTRIES);
        Ok(Feed { entries, more })
    }

    pub(crate) fn head(&self) -> anyhow::Result<batches::Head> {
        let conn = self.conn();
        let mut query = conn.prepare_cached(
            "SELECT seq, ephemeral, tag FROM inbox_kept ORDER BY seq DESC LIMIT ?1",
        )?;
        let mut entries = query
            .query_map([batches::RECENT as i64 + 1], entry)?
            .collect::<Result<Vec<_>, _>>()?;
        let previous = if entries.len() > batches::RECENT {
            entries.pop().unwrap().seq
        } else {
            0
        };
        entries.reverse();
        Ok(batches::Head { previous, entries })
    }

    pub(crate) fn batch(&self, number: u64) -> anyhow::Result<batches::Batch> {
        let conn = self.conn();
        let mut query = conn.prepare_cached(
            "SELECT seq, ephemeral, tag FROM inbox_kept WHERE seq >= ?1 ORDER BY seq LIMIT ?2",
        )?;
        let mut batch = batches::Batch::default();
        for row in query.query_map(
            params![
                i64::try_from(number * batches::WIDTH)?,
                inbox::MAX_ENTRIES as i64 + 1
            ],
            entry,
        )? {
            let item = row?;
            let found = item.seq / batches::WIDTH;
            if found != number {
                batch.next = found;
                break;
            }
            batch.entries.push(item);
        }
        Ok(batch)
    }

    /// The payments of the entries `asked`, by sequence number, each if
    /// kept under its key.
    pub fn take(&self, asked: &[(u64, [u8; 32])]) -> anyhow::Result<Vec<Option<Receipt>>> {
        let conn = self.conn();
        let mut query = conn.prepare(
            "SELECT payment, note, proposal FROM inbox_kept WHERE seq = ?1 AND key = ?2",
        )?;
        asked
            .iter()
            .map(|(seq, key)| {
                let seq = i64::try_from(*seq).unwrap_or(i64::MAX);
                let kept: Option<(String, Option<Vec<u8>>, [u8; 32])> = query
                    .query_row(params![seq, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                kept.map(|(payment, note, id)| {
                    if payment.is_empty() {
                        referred(&conn, &id, note)
                    } else {
                        Ok(serde_json::from_str(&payment)?)
                    }
                })
                .transpose()
            })
            .collect()
    }

    /// Take each of `acks`, a key and the ack of the payment kept under it:
    /// whether it is that payment's, which then tells its payer.
    pub fn acknowledge(&self, acks: &[([u8; 32], [u8; 32])]) -> anyhow::Result<Vec<bool>> {
        let mut conn = self.conn();
        let tx = licash_store::begin(&mut conn)?;
        let mut acked = Vec::with_capacity(acks.len());
        for (key, ack) in acks {
            let commitment = inbox::commitment(ack);
            let changed = tx.execute(
                "UPDATE inbox_kept SET ack = ?3 WHERE key = ?1 AND commitment = ?2",
                params![key, commitment, ack],
            )?;
            acked.push(changed > 0);
        }
        tx.commit()?;
        Ok(acked)
    }

    /// The ack told of the payment kept under each of `keys`, if any.
    pub fn acks(&self, keys: &[[u8; 32]]) -> anyhow::Result<Vec<Option<[u8; 32]>>> {
        let conn = self.conn();
        let mut query = conn.prepare(
            "SELECT ack FROM inbox_kept WHERE key = ?1 AND ack IS NOT NULL ORDER BY seq LIMIT 1",
        )?;
        keys.iter()
            .map(|key| {
                let ack: Option<[u8; 32]> = query.query_row([key], |r| r.get(0)).optional()?;
                Ok(ack)
            })
            .collect()
    }
}

fn entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        seq: row.get::<_, i64>(0)? as u64,
        ephemeral: Hex(row.get(1)?),
        tag: Hex(row.get(2)?),
    })
}

/// How `receipt` of proposal `id` is kept: its JSON, and no note, unless
/// the ledger in `conn`'s file holds that very release, then no JSON and
/// the note alone. Of a file without the ledger, or another release of
/// the proposal, it is kept in full.
fn stored(
    conn: &Connection,
    id: &ProposalId,
    receipt: &Receipt,
) -> anyhow::Result<(String, Option<Vec<u8>>)> {
    let same = licash_hub::released_payment(conn, id.as_bytes())?.is_some_and(|released| {
        released.keyset == receipt.keyset.0
            && released.signed == receipt.signed.0
            && released.unlock == receipt.unlock.0
    });
    if same {
        Ok((
            String::new(),
            receipt.note.as_ref().map(|note| note.0.clone()),
        ))
    } else {
        Ok((serde_json::to_string(receipt)?, None))
    }
}

/// The payment kept as a reference to the ledger's release of proposal
/// `id`, with its `note`: an error if the ledger holds none.
fn referred(conn: &Connection, id: &[u8; 32], note: Option<Vec<u8>>) -> anyhow::Result<Receipt> {
    let released = licash_hub::released_payment(conn, id)?
        .with_context(|| format!("no release of {} in the ledger", hex::encode(id)))?;
    Ok(Receipt {
        keyset: Hex(released.keyset),
        signed: Hex(released.signed),
        unlock: Hex(released.unlock),
        note: note.map(Hex),
    })
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(n: u8) -> Receipt {
        Receipt {
            keyset: Hex(vec![n; 32]),
            signed: Hex(vec![n; 8]),
            unlock: Hex(vec![n; 32]),
            note: None,
        }
    }

    fn keep(n: u8) -> (inbox::Keep, [u8; 32]) {
        inbox::Keep::new(&[n; 32], &ProposalId::from_bytes([n; 32]))
    }

    #[test]
    fn a_payment_is_kept_once_taken_with_its_key_and_acknowledged_with_its_ack() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), Default::default()).unwrap();
        let (asked, ack) = keep(1);
        let id = ProposalId::from_bytes([1; 32]);
        inbox.keep(&id, &[2; 33], &asked, &receipt(1)).unwrap();
        // Asked again, as a payer retrying its release: kept once, as first.
        let (other, _) = keep(9);
        inbox.keep(&id, &[3; 33], &other, &receipt(9)).unwrap();
        let feed = inbox.feed(0).unwrap();
        assert_eq!(feed.entries.len(), 1);
        assert!(!feed.more);
        let entry = &feed.entries[0];
        assert_eq!(entry.decode().unwrap(), ([2; 33], inbox::tag(&[1; 32])));
        assert!(inbox.feed(entry.seq).unwrap().entries.is_empty());

        let key = inbox::key(&[1; 32]);
        let taken = inbox
            .take(&[(entry.seq, key), (entry.seq, [0; 32])])
            .unwrap();
        assert_eq!(taken[0].as_ref().unwrap().unlock, receipt(1).unlock);
        assert!(taken[1].is_none(), "not without its key");
        assert!(inbox.take(&[(entry.seq + 1, key)]).unwrap()[0].is_none());

        assert_eq!(inbox.acks(&[key]).unwrap(), [None]);
        let acked = inbox.acknowledge(&[(key, [7; 32]), (key, ack)]).unwrap();
        assert_eq!(acked, [false, true], "only the ack committed to");
        assert_eq!(inbox.acks(&[key, [0; 32]]).unwrap(), [Some(ack), None]);
    }

    #[test]
    fn its_numbers_only_grow_though_its_rows_are_lost_or_the_database_restored() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::testing::hub_file(dir.path());
        let inbox = Inbox::open(&path, Default::default()).unwrap();
        for n in 1..=3 {
            let id = ProposalId::from_bytes([n; 32]);
            inbox.keep(&id, &[2; 33], &keep(n).0, &receipt(n)).unwrap();
        }
        let seen = inbox.feed(0).unwrap().entries;
        let last = seen.last().unwrap().seq;
        assert!(seen.windows(2).all(|w| w[0].seq < w[1].seq));
        drop(inbox);

        // Lost: it goes on above what payees saw.
        Connection::open(&path)
            .unwrap()
            .execute("DELETE FROM inbox_kept", [])
            .unwrap();
        let inbox = Inbox::open(&path, Default::default()).unwrap();
        let id = ProposalId::from_bytes([4; 32]);
        inbox.keep(&id, &[2; 33], &keep(4).0, &receipt(4)).unwrap();
        let after = inbox.feed(last).unwrap().entries;
        assert_eq!(after.len(), 1);
        assert!(after[0].seq > last);
    }

    #[test]
    fn its_numbers_grow_past_rows_forgotten_while_open() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), Default::default()).unwrap();
        let id = ProposalId::from_bytes([1; 32]);
        inbox.keep(&id, &[2; 33], &keep(1).0, &receipt(1)).unwrap();
        let first = inbox.feed(0).unwrap().entries[0].seq;
        // Forgotten, as once kept for longer than its terms say.
        inbox.conn().execute("DELETE FROM inbox_kept", []).unwrap();

        let id = ProposalId::from_bytes([2; 32]);
        inbox.keep(&id, &[2; 33], &keep(2).0, &receipt(2)).unwrap();
        let after = inbox.feed(first).unwrap().entries;
        assert_eq!(after.len(), 1, "a payee that saw the first sees the next");
        assert!(after[0].seq > first);
    }

    /// The proposals still kept, after keeping one more.
    fn kept_after_another(inbox: &Inbox) -> Vec<Vec<u8>> {
        let id = ProposalId::from_bytes([9; 32]);
        inbox.keep(&id, &[2; 33], &keep(9).0, &receipt(9)).unwrap();
        let conn = inbox.conn();
        let mut query = conn
            .prepare("SELECT proposal FROM inbox_kept ORDER BY seq")
            .unwrap();
        let kept = query
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        kept
    }

    fn kept_days_ago(inbox: &Inbox, n: u8, days: i64) {
        let id = ProposalId::from_bytes([n; 32]);
        inbox.keep(&id, &[2; 33], &keep(n).0, &receipt(n)).unwrap();
        inbox
            .conn()
            .execute(
                "UPDATE inbox_kept SET kept_at = ?1 WHERE proposal = ?2",
                params![now() - days * 24 * 60 * 60, id.as_bytes()],
            )
            .unwrap();
    }

    #[test]
    fn payments_are_kept_four_years_unless_its_terms_say_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), Default::default()).unwrap();
        assert_eq!(inbox.terms().kept_for, inbox::DEFAULT_KEPT_FOR);
        kept_days_ago(&inbox, 1, 1460);
        kept_days_ago(&inbox, 2, 1462);
        // Only the one kept for longer than four years is forgotten.
        let kept = kept_after_another(&inbox);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], [1; 32]);

        let dir = tempfile::tempdir().unwrap();
        let terms = inbox::Terms {
            kept_for: 24 * 60 * 60,
            ..Default::default()
        };
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), terms).unwrap();
        kept_days_ago(&inbox, 1, 0);
        kept_days_ago(&inbox, 2, 2);
        let kept = kept_after_another(&inbox);
        assert_eq!(kept.len(), 2, "kept for one day: only the older forgotten");
        assert_eq!(kept[0], [1; 32]);
    }

    #[test]
    fn batches_skip_gaps_and_the_head_names_its_predecessor() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), Default::default()).unwrap();
        assert!(inbox.head().unwrap().entries.is_empty());
        inbox.next.store(2999, Ordering::Relaxed);
        for n in 1..=10 {
            if n == 3 {
                inbox.next.store(999_000, Ordering::Relaxed);
            }
            let id = ProposalId::from_bytes([n; 32]);
            inbox.keep(&id, &[2; 33], &keep(n).0, &receipt(n)).unwrap();
        }
        let feed = inbox.feed(0).unwrap();
        let head = inbox.head().unwrap();
        assert_eq!(head.previous, 3000);
        assert_eq!(head.entries, feed.entries[2..]);
        assert_eq!(inbox.batch(0).unwrap().next, 2);
        assert_eq!(inbox.batch(2).unwrap().next, 3);
        assert_eq!(inbox.batch(3).unwrap().next, 999);
        assert_eq!(inbox.batch(999).unwrap().entries, head.entries);
        assert_eq!(inbox.batch(999).unwrap().next, 0);
    }

    #[test]
    fn the_feed_comes_in_pages() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), Default::default()).unwrap();
        {
            // In one transaction, rather than a sync each.
            let mut conn = inbox.conn();
            let tx = conn.transaction().unwrap();
            for n in 1..=inbox::MAX_ENTRIES as i64 + 1 {
                tx.execute(
                    "INSERT INTO inbox_kept (seq, proposal, ephemeral, tag, key, commitment, payment,
                        kept_at) VALUES (?1, ?2, x'02', x'00', x'00', x'00', '{}', ?3)",
                    params![n, n.to_be_bytes(), now()],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        let first = inbox.feed(0).unwrap();
        assert_eq!(first.entries.len(), inbox::MAX_ENTRIES);
        assert!(first.more);
        let rest = inbox.feed(first.entries.last().unwrap().seq).unwrap();
        assert_eq!(rest.entries.len(), 1);
        assert!(!rest.more);
    }

    /// A hub's database in `dir` with its ledger, holding the grant of
    /// proposal `n` released as `receipt(n)` is, and that of `n + 1` not.
    fn ledger_releasing(dir: &std::path::Path, n: u8) -> std::path::PathBuf {
        let db = dir.join("hub.sqlite");
        licash_hub::Hub::init(&dir.join("seed"), &db).unwrap();
        let conn = Connection::open(&db).unwrap();
        let keyset: Vec<u8> = conn
            .query_row("SELECT id FROM keysets", [], |r| r.get(0))
            .unwrap();
        for (id, released) in [(n, true), (n + 1, false)] {
            conn.execute(
                "INSERT INTO proposals (id, keyset, created_at) VALUES (?1, ?2, 1)",
                params![[id; 32], keyset],
            )
            .unwrap();
            let (signed, at) = if released {
                (Some(receipt(id).signed.0), Some(1))
            } else {
                (None, None)
            };
            conn.execute(
                "INSERT INTO grants (id, offer, salt, signed, released_at)
                 VALUES (?1, x'00', x'00', ?2, ?3)",
                params![[id; 32], signed, at],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO released_unlocks (id, unlock) VALUES (?1, ?2)",
            params![[n; 32], receipt(n).unlock.0],
        )
        .unwrap();
        db
    }

    fn released(db: &Path, n: u8) -> Receipt {
        let conn = Connection::open(db).unwrap();
        let keyset: Vec<u8> = conn
            .query_row("SELECT id FROM keysets", [], |r| r.get(0))
            .unwrap();
        Receipt {
            keyset: Hex(keyset),
            note: Some(Hex(vec![n; inbox::NOTE_SEALED])),
            ..receipt(n)
        }
    }

    fn stored_form(inbox: &Inbox, n: u8) -> (String, Option<Vec<u8>>) {
        inbox
            .conn()
            .query_row(
                "SELECT payment, note FROM inbox_kept WHERE proposal = ?1",
                [[n; 32]],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    fn taken(inbox: &Inbox, n: u8) -> anyhow::Result<Option<Receipt>> {
        let seq = inbox.feed(0).unwrap().entries[usize::from(n) - 1].seq;
        Ok(inbox.take(&[(seq, inbox::key(&[n; 32]))])?.remove(0))
    }

    #[test]
    fn a_payment_the_ledger_released_is_kept_as_a_reference_and_taken_whole() {
        let dir = tempfile::tempdir().unwrap();
        let db = ledger_releasing(dir.path(), 1);
        let inbox = Inbox::open(&db, Default::default()).unwrap();
        let id = ProposalId::from_bytes([1; 32]);
        let whole = released(&db, 1);
        inbox.keep(&id, &[2; 33], &keep(1).0, &whole).unwrap();
        assert_eq!(
            stored_form(&inbox, 1),
            (String::new(), Some(vec![1; inbox::NOTE_SEALED]))
        );
        let got = taken(&inbox, 1).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            serde_json::to_value(&whole).unwrap()
        );

        let seq = inbox.feed(0).unwrap().entries[0].seq;
        let wrong = inbox.take(&[(seq, [0; 32])]).unwrap();
        assert!(wrong[0].is_none(), "not without its key");

        let id = ProposalId::from_bytes([3; 32]);
        let bare = Receipt {
            note: None,
            ..whole
        };
        inbox.keep(&id, &[2; 33], &keep(3).0, &bare).unwrap();
        assert_eq!(
            stored_form(&inbox, 3).0,
            serde_json::to_string(&bare).unwrap()
        );
    }

    #[test]
    fn a_payment_differing_from_the_release_is_kept_whole() {
        for field in 0..3 {
            let dir = tempfile::tempdir().unwrap();
            let db = ledger_releasing(dir.path(), 1);
            let mut other = released(&db, 1);
            [&mut other.keyset, &mut other.signed, &mut other.unlock][field].0[0] ^= 1;
            let inbox = Inbox::open(&db, Default::default()).unwrap();
            let id = ProposalId::from_bytes([1; 32]);
            inbox.keep(&id, &[2; 33], &keep(1).0, &other).unwrap();
            let kept = stored_form(&inbox, 1);
            assert_eq!(kept, (serde_json::to_string(&other).unwrap(), None));
        }

        let dir = tempfile::tempdir().unwrap();
        let db = ledger_releasing(dir.path(), 1);
        let inbox = Inbox::open(&db, Default::default()).unwrap();
        for n in [2, 7] {
            let id = ProposalId::from_bytes([n; 32]);
            let own = Receipt {
                note: None,
                ..released(&db, n)
            };
            inbox.keep(&id, &[2; 33], &keep(n).0, &own).unwrap();
            let kept = stored_form(&inbox, n);
            assert_eq!(kept, (serde_json::to_string(&own).unwrap(), None));
        }
    }

    #[test]
    fn a_hub_without_a_ledger_keeps_payments_whole() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::open(&crate::testing::hub_file(dir.path()), Default::default()).unwrap();
        let id = ProposalId::from_bytes([1; 32]);
        inbox.keep(&id, &[2; 33], &keep(1).0, &receipt(1)).unwrap();
        let kept = stored_form(&inbox, 1);
        assert_eq!(kept, (serde_json::to_string(&receipt(1)).unwrap(), None));
        assert_eq!(taken(&inbox, 1).unwrap().unwrap().unlock, receipt(1).unlock);
    }

    #[test]
    fn payments_kept_before_references_are_still_taken_after_the_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::testing::hub_file(dir.path());
        let mut conn = licash_store::open(&path, Kind::Hub).unwrap();
        let v1 = SCHEMA.replace(",\n    note BLOB", "");
        assert!(!v1.contains("note BLOB"));
        licash_store::component(&mut conn, COMPONENT, 1, &v1).unwrap();
        let legacy = Receipt {
            note: Some(Hex(vec![5; inbox::NOTE_SEALED])),
            ..receipt(1)
        };
        let (tag, key, commitment) = keep(1).0.decode().unwrap();
        conn.execute(
            "INSERT INTO inbox_kept (seq, proposal, ephemeral, tag, key, commitment, payment, kept_at)
             VALUES (10, ?1, x'02', ?2, ?3, ?4, ?5, ?6)",
            params![[1u8; 32], tag, key, commitment, serde_json::to_string(&legacy).unwrap(), now()],
        )
        .unwrap();
        drop(conn);

        let inbox = Inbox::open(&path, Default::default()).unwrap();
        let version = licash_store::component_version(&inbox.conn(), COMPONENT).unwrap();
        assert_eq!(version, Some(VERSION));
        let got = taken(&inbox, 1).unwrap().unwrap();
        assert_eq!(got.unlock, legacy.unlock);
        assert_eq!(got.note.unwrap().0, vec![5; inbox::NOTE_SEALED]);
        assert_eq!(stored_form(&inbox, 1).1, None);
        let id = ProposalId::from_bytes([2; 32]);
        inbox.keep(&id, &[2; 33], &keep(2).0, &receipt(2)).unwrap();
        assert_eq!(inbox.feed(0).unwrap().entries.len(), 2);
    }

    #[test]
    fn a_reference_without_its_release_is_an_error_when_taken() {
        let dir = tempfile::tempdir().unwrap();
        let db = ledger_releasing(dir.path(), 1);
        let inbox = Inbox::open(&db, Default::default()).unwrap();
        let id = ProposalId::from_bytes([1; 32]);
        inbox
            .keep(&id, &[2; 33], &keep(1).0, &released(&db, 1))
            .unwrap();
        inbox
            .conn()
            .execute("DELETE FROM released_unlocks", [])
            .unwrap();
        let seq = inbox.feed(0).unwrap().entries[0].seq;
        assert!(inbox.take(&[(seq, [0; 32])]).unwrap()[0].is_none());
        assert!(taken(&inbox, 1).is_err());
    }

    #[test]
    fn a_file_that_is_not_a_hubs_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE t (x INTEGER)")
            .unwrap();
        assert!(Inbox::open(&path, Default::default()).is_err());
        // Nor a wallet's.
        let wallet = dir.path().join("wallet.sqlite");
        drop(licash_store::create(&wallet, licash_store::Kind::Wallet).unwrap());
        assert!(Inbox::open(&wallet, Default::default()).is_err());
    }
}
