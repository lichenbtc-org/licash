//! What a hub's ledger records over time, read back for its operator
//! ([`Ledger`]): the value that entered and left, the fees counted, locks,
//! payments outside the ledger and the chain as scanned. Read-only, as
//! `Ledger` is.
//!
//! Notes' amounts are hidden from the hub, so what it records of value is
//! what it knows in public: what it issued in public (the hub's own locks
//! paid: deposits, receipts, mints), the fees it counted, what it paid out
//! on Bitcoin (as its operator told it: [`crate::Hub::record_payout`]) and
//! what locks paying it alone moved to a payment outside the ledger.

use licash::amount::Msat;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::{Error, Ledger};

/// What a [`Movement`] moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovementKind {
    /// Value issued in public: the hub's own lock paid.
    Issued,
    /// A fee counted: a branch of a spend or a lock issued.
    Fee,
    /// A lock that pays the hub alone was paid: the value left for a
    /// payment outside the ledger.
    Forwarded,
    /// Paid out on Bitcoin, as told ([`crate::Hub::record_payout`]).
    PaidOut,
}

/// Value the ledger moved in public, when it recorded it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Movement {
    /// Unix seconds.
    pub at: u64,
    pub kind: MovementKind,
    pub amount: Msat,
}

/// A lock as admitted, and settled if it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockRecord {
    pub id: [u8; 32],
    /// Known of the hub's own locks and of one paying the hub alone.
    pub amount: Option<Msat>,
    /// Of notes the hub issued itself, backed by what the caller holds.
    pub own: bool,
    pub expiry: u32,
    /// Unix seconds.
    pub created_at: u64,
    /// `Some(true)` paid, `Some(false)` refunded.
    pub paid: Option<bool>,
    pub settled_at: Option<u64>,
}

/// A payment the hub made outside its ledger for a lock that pays it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardRecord {
    pub lock: [u8; 32],
    /// The request it paid, such as a BOLT 11 invoice.
    pub request: String,
    /// The lock's amount.
    pub amount: Msat,
    pub expiry: u32,
    /// `pending`, `paid` or `failed`.
    pub state: String,
    pub reason: Option<String>,
    pub created_at: u64,
    pub resolved_at: Option<u64>,
}

/// The ledger's value in public, summed ([`Ledger::totals`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    /// Issued in public.
    pub issued: Msat,
    /// Fees counted: the hub's income.
    pub fees: Msat,
    /// Left in payments outside the ledger.
    pub forwarded: Msat,
    /// Paid out on Bitcoin, as told.
    pub paid_out: Msat,
    /// Outputs issued, and identities retired by spends.
    pub notes_issued: u64,
    pub notes_retired: u64,
}

impl Totals {
    /// How much more left the ledger than it ever issued: fees, payments
    /// outside the ledger and payouts on Bitcoin, together beyond what was
    /// issued in public. Spends move value between hidden amounts and keep
    /// it, so there is none while every note the hub took was issued by it:
    /// any was made with the keyset's secret outside it, as by whoever else
    /// holds the hub's seed. Zero tells little: such value shows only once
    /// more left than the hub ever issued.
    pub fn excess(&self) -> Msat {
        self.fees
            .saturating_add(self.forwarded)
            .saturating_add(self.paid_out)
            .saturating_sub(self.issued)
    }
}

fn id(bytes: Vec<u8>) -> Result<[u8; 32], Error> {
    bytes
        .try_into()
        .map_err(|_| Error::Setup("a ledger id of the wrong length".into()))
}

impl Ledger {
    /// When the ledger began, Unix seconds.
    pub fn created_at(&self) -> Result<u64, Error> {
        Ok(self
            .conn
            .query_row("SELECT created_at FROM meta", [], |r| r.get::<_, i64>(0))?
            as u64)
    }

    /// The height of the best chain as last scanned, if any.
    pub fn tip(&self) -> Result<Option<u32>, Error> {
        Ok(self
            .conn
            .query_row("SELECT max(height) FROM blocks", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .optional()?
            .flatten()
            .map(|h| h as u32))
    }

    /// Every public movement of value, oldest first.
    pub fn movements(&self) -> Result<Vec<Movement>, Error> {
        let tx = self.conn.unchecked_transaction()?;
        let mut movements = Vec::new();
        for (kind, sql) in [
            (
                MovementKind::Issued,
                "SELECT settled_at, amount FROM locks
                 WHERE own = 1 AND settled = 'pay' AND amount IS NOT NULL",
            ),
            (MovementKind::Fee, "SELECT at, fee FROM fees"),
            (
                MovementKind::Forwarded,
                "SELECT resolved_at, amount FROM forwards WHERE state = 'paid'",
            ),
            (MovementKind::PaidOut, "SELECT at, amount FROM payouts"),
        ] {
            let mut stmt = tx.prepare(sql)?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (at, amount) = row?;
                movements.push(Movement {
                    at: at as u64,
                    kind,
                    amount: Msat::from_msat(amount as u64),
                });
            }
        }
        movements.sort_by_key(|m| (m.at, m.kind));
        Ok(movements)
    }

    /// The movements summed, with the notes issued and retired, read at one
    /// moment.
    pub fn totals(&self) -> Result<Totals, Error> {
        let tx = self.conn.unchecked_transaction()?;
        let count = |sql: &str| -> Result<u64, Error> {
            Ok(tx.query_row(sql, [], |r| r.get::<_, i64>(0))? as u64)
        };
        Ok(Totals {
            issued: Msat::from_msat(count(
                "SELECT coalesce(sum(amount), 0) FROM locks
                 WHERE own = 1 AND settled = 'pay' AND amount IS NOT NULL",
            )?),
            fees: Msat::from_msat(count("SELECT coalesce(sum(fee), 0) FROM fees")?),
            forwarded: Msat::from_msat(count(
                "SELECT coalesce(sum(amount), 0) FROM forwards WHERE state = 'paid'",
            )?),
            paid_out: Msat::from_msat(count("SELECT coalesce(sum(amount), 0) FROM payouts")?),
            notes_issued: count("SELECT count(*) FROM issued WHERE issued_at IS NOT NULL")?,
            notes_retired: count("SELECT count(*) FROM spent")?,
        })
    }

    /// Every lock, oldest first.
    pub fn locks(&self) -> Result<Vec<LockRecord>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT l.id, l.amount, l.own, l.expiry_height, p.created_at, l.settled, l.settled_at
             FROM locks l JOIN proposals p ON p.id = l.id ORDER BY p.created_at, l.rowid",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                LockRecord {
                    id: [0; 32],
                    amount: r
                        .get::<_, Option<i64>>(1)?
                        .map(|a| Msat::from_msat(a as u64)),
                    own: r.get::<_, i64>(2)? != 0,
                    expiry: r.get::<_, i64>(3)? as u32,
                    created_at: r.get::<_, i64>(4)? as u64,
                    paid: r.get::<_, Option<String>>(5)?.map(|s| s == "pay"),
                    settled_at: r.get::<_, Option<i64>>(6)?.map(|t| t as u64),
                },
            ))
        })?;
        rows.map(|row| {
            let (bytes, lock) = row?;
            Ok(LockRecord {
                id: id(bytes)?,
                ..lock
            })
        })
        .collect()
    }

    /// Every payment outside the ledger, oldest first.
    pub fn forwards(&self) -> Result<Vec<ForwardRecord>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT f.lock, f.request, f.amount, l.expiry_height, f.state, f.reason, f.created_at,
                f.resolved_at
             FROM forwards f JOIN locks l ON l.id = f.lock ORDER BY f.created_at, f.rowid",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                ForwardRecord {
                    lock: [0; 32],
                    request: r.get(1)?,
                    amount: Msat::from_msat(r.get::<_, i64>(2)? as u64),
                    expiry: r.get::<_, i64>(3)? as u32,
                    state: r.get(4)?,
                    reason: r.get(5)?,
                    created_at: r.get::<_, i64>(6)? as u64,
                    resolved_at: r.get::<_, Option<i64>>(7)?.map(|t| t as u64),
                },
            ))
        })?;
        rows.map(|row| {
            let (bytes, forward) = row?;
            Ok(ForwardRecord {
                lock: id(bytes)?,
                ..forward
            })
        })
        .collect()
    }
}
