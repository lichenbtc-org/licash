//! The market of swap providers: how each has served this wallet, and
//! which of those offering the same service to take.
//!
//! Every provider competes anew each time, none is added or trusted
//! beforehand: the wallet takes the cheapest once its cost and its
//! failures are weighed (below), and stays with what it chose for one
//! scope of one kind as long as its terms do not rise and it does not
//! fail. A provider that fails is left out for longer each time it does.
//!
//! What is kept is a record per kind of service and provider, by the
//! provider's URL as the wallet's other tables keep it (never joined with
//! another URL it announces): the operations that were done, and those the
//! provider failed after the wallet locked to it, how many failed in a row
//! and when the last did, and how many times in a row it declined before
//! anything was locked, and when. Counts are halved whenever they pass
//! [`DECAY_AT`], so a provider's past fades. The record is written in the
//! transaction of the state change it is of, once, as the guarded update of
//! that change changed its row ([`record`]), and only for a cause of the
//! provider's own ([`provider_caused`]): never for a refusal of the hub, a
//! lock given up, or a fee that rose.
//!
//! The table is a component of its own, made when the first outcome is
//! recorded, from the swaps and payouts of the file's history, replayed
//! oldest first as they would have been recorded ([`ensure`]). A file
//! without it reads as one without history: nothing is replayed or made
//! on a read.
//!
//! Ranking ([`rank`]) is Thompson sampling: each provider's chance of
//! serving is drawn from a Beta distribution of its done and failed
//! operations, and what a failure would cost (a fixed share of the amount,
//! [`FAILURE_COST_PPM`]) is weighed against it, added to the cost of the
//! offer. Providers never proven in any kind of service compete one at a
//! time and for small amounts only, so exploring them is cheap.

use std::{collections::HashMap, sync::PoisonError};

use licash::amount::Msat;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{Error, Transport, Wallet};

const COMPONENT: &str = "market";
const VERSION: i64 = 1;

/// No foreign keys, indexes or triggers, as the codes' tables.
const SCHEMA: &str = "
-- How each swap provider served this wallet in each kind of service
-- (swap, payout, invoice, receive, deposit), by its URL as the other
-- tables keep it: operations done, operations it failed after the wallet
-- locked to it (both halved as they pass a limit), the failures in a row
-- and when the last was (Unix seconds), and the refusals before any lock
-- in a row and when the last was.
CREATE TABLE market_records (
    kind TEXT NOT NULL,
    provider TEXT NOT NULL,
    successes INTEGER NOT NULL,
    failures INTEGER NOT NULL,
    streak INTEGER NOT NULL,
    failed_at INTEGER NOT NULL,
    declined_streak INTEGER NOT NULL,
    declined_at INTEGER NOT NULL,
    PRIMARY KEY (kind, provider)
) STRICT;
";

/// Both counts of a record are halved when they sum to more than this.
const DECAY_AT: u32 = 20;
/// What a failure costs the owner, in parts per million of the amount: the
/// time and risk of an operation that does not come to its end.
pub const FAILURE_COST_PPM: u64 = 10_000;
/// The most an operation through a provider never proven may be, in
/// satoshis, while a proven one is offered.
pub const STRANGER_MOST: Msat = Msat::sats(50_000);
/// A provider's failures in a row wait this many seconds, doubling each
/// time more, up to [`FAILED_WAIT_MAX`].
const FAILED_WAIT: i64 = 10 * 60;
const FAILED_WAIT_MAX: i64 = 7 * 24 * 3600;
/// As for refusals before any lock, up to [`DECLINED_WAIT_MAX`].
const DECLINED_WAIT: i64 = 60;
const DECLINED_WAIT_MAX: i64 = 3600;
/// Open operations through a provider counted as failures, at most.
const PENDING_MAX: u32 = 20;

/// A kind of service a swap provider gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    /// Notes at one hub for notes at another ([`crate::Wallet::swap`]).
    Swap,
    /// A payment on Bitcoin ([`crate::Wallet::payout`]).
    Payout,
    /// An invoice on Lightning paid ([`crate::Wallet::pay_invoice_via`]).
    Invoice,
    /// A payment received over Lightning ([`crate::Wallet::invoice_through`]).
    Receive,
    /// A payment received on Bitcoin ([`crate::Wallet::deposit_through`]).
    Deposit,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 5] = [
        Self::Swap,
        Self::Payout,
        Self::Invoice,
        Self::Receive,
        Self::Deposit,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Swap => "swap",
            Self::Payout => "payout",
            Self::Invoice => "invoice",
            Self::Receive => "receive",
            Self::Deposit => "deposit",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == text)
    }
}

/// How an operation through a provider ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// It came to its end.
    Done,
    /// The provider failed it after the wallet locked to it.
    Failed,
    /// The provider refused it before anything was locked.
    Declined,
}

/// What is kept of one provider in one kind of service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) successes: u32,
    pub(crate) failures: u32,
    pub(crate) streak: u32,
    pub(crate) failed_at: i64,
    pub(crate) declined_streak: u32,
    pub(crate) declined_at: i64,
}

impl Record {
    fn apply(&mut self, outcome: Outcome, at: i64) {
        match outcome {
            Outcome::Done => {
                self.successes = self.successes.saturating_add(1);
                self.streak = 0;
                self.declined_streak = 0;
            }
            Outcome::Failed => {
                self.failures = self.failures.saturating_add(1);
                self.streak = self.streak.saturating_add(1);
                self.failed_at = at;
            }
            Outcome::Declined => {
                self.declined_streak = self.declined_streak.saturating_add(1);
                self.declined_at = at;
            }
        }
        if self.successes.saturating_add(self.failures) > DECAY_AT {
            self.successes /= 2;
            self.failures /= 2;
        }
    }

    /// Until when the provider is left out, if it is at `now`: after
    /// failures in a row, or refusals in a row.
    fn waiting_until(&self, now: i64) -> Option<i64> {
        let wait = |streak: u32, first: i64, most: i64| {
            let doubled = first.saturating_mul(1i64 << (streak - 1).min(30));
            doubled.min(most)
        };
        let failed = (self.streak > 0)
            .then(|| {
                self.failed_at
                    .saturating_add(wait(self.streak, FAILED_WAIT, FAILED_WAIT_MAX))
            })
            .filter(|end| *end > now);
        let declined = (self.declined_streak > 0)
            .then(|| {
                self.declined_at.saturating_add(wait(
                    self.declined_streak,
                    DECLINED_WAIT,
                    DECLINED_WAIT_MAX,
                ))
            })
            .filter(|end| *end > now);
        failed.max(declined)
    }
}

/// The records of all providers, by kind and URL.
pub(crate) type Records = HashMap<(ProviderKind, String), Record>;
/// The operations still open, by kind and provider's URL.
pub(crate) type Pending = HashMap<(ProviderKind, String), u32>;

/// Whether the reason an operation of a swap or a payout was given up is
/// the provider's: what it said or did, or a lock refunded for want of its
/// coin. Never one of the hub's, of a lock not made or given up, or of the
/// wallet's.
pub(crate) fn provider_caused(reason: &str) -> bool {
    reason.starts_with("the provider") || reason.starts_with("no coin was claimed")
}

fn component_version(c: &Connection) -> Result<Option<i64>, Error> {
    licash_store::component_version(c, COMPONENT).map_err(stored)
}

fn stored(e: licash_store::Error) -> Error {
    match e {
        licash_store::Error::Sqlite(e) => Error::Storage(e),
        e => Error::Setup(e.to_string()),
    }
}

/// The table made in `tx` if it is not, filled from the file's history:
/// whether it was made now.
fn ensure(tx: &Transaction) -> Result<bool, Error> {
    let made = component_version(tx)?.is_none();
    // A table of another version is refused, as every component's.
    licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored)?;
    if !made {
        return Ok(false);
    }
    let mut past: Vec<(i64, ProviderKind, String, Outcome)> = Vec::new();
    for (kind, table) in [
        (ProviderKind::Swap, "swaps"),
        (ProviderKind::Payout, "payouts"),
    ] {
        let mut stmt = tx.prepare(&format!(
            "SELECT provider, created_at, done_at, failed FROM {table}
             WHERE done_at IS NOT NULL OR failed IS NOT NULL"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (provider, created_at, done_at, failed) = row?;
            match (done_at, failed) {
                (Some(done_at), _) => past.push((done_at, kind, provider, Outcome::Done)),
                (None, Some(reason)) if provider_caused(&reason) => {
                    // Not kept when it failed: when it was made.
                    past.push((created_at, kind, provider, Outcome::Failed));
                }
                _ => {}
            }
        }
    }
    past.sort_by_key(|(at, ..)| *at);
    for (at, kind, provider, outcome) in past {
        upsert(tx, kind, &provider, outcome, at)?;
    }
    Ok(true)
}

fn upsert(
    tx: &Transaction,
    kind: ProviderKind,
    provider: &str,
    outcome: Outcome,
    at: i64,
) -> Result<(), Error> {
    let mut record = tx
        .query_row(
            "SELECT successes, failures, streak, failed_at, declined_streak, declined_at
             FROM market_records WHERE kind = ?1 AND provider = ?2",
            params![kind.as_str(), provider],
            |r| {
                Ok(Record {
                    successes: r.get(0)?,
                    failures: r.get(1)?,
                    streak: r.get(2)?,
                    failed_at: r.get(3)?,
                    declined_streak: r.get(4)?,
                    declined_at: r.get(5)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default();
    record.apply(outcome, at);
    tx.execute(
        "INSERT OR REPLACE INTO market_records
            (kind, provider, successes, failures, streak, failed_at, declined_streak, declined_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            kind.as_str(),
            provider,
            record.successes,
            record.failures,
            record.streak,
            record.failed_at,
            record.declined_streak,
            record.declined_at,
        ],
    )?;
    Ok(())
}

/// Record `outcome` of an operation of `kind` through `provider`, in the
/// transaction of the state change it ended with, once the guarded update
/// of that change changed its row (not before it, not if it changed none).
/// The first record makes the table, replaying the file's history of swaps
/// and payouts, this change's among them: it is not recorded again then.
pub(crate) fn record(
    tx: &Transaction,
    kind: ProviderKind,
    provider: &str,
    outcome: Outcome,
    at: i64,
) -> Result<(), Error> {
    let replayed = ensure(tx)?;
    let in_history =
        matches!(kind, ProviderKind::Swap | ProviderKind::Payout) && outcome != Outcome::Declined;
    if replayed && in_history {
        return Ok(());
    }
    upsert(tx, kind, provider, outcome, at)
}

/// [`record`] `outcome` of the swap of `hash`, its row just changed.
pub(crate) fn swap_ended(tx: &Transaction, hash: &[u8; 32], outcome: Outcome) -> Result<(), Error> {
    ended(tx, ProviderKind::Swap, "swaps", hash, outcome)
}

/// [`record`] `outcome` of the payout of `hash`, its row just changed.
pub(crate) fn payout_ended(
    tx: &Transaction,
    hash: &[u8; 32],
    outcome: Outcome,
) -> Result<(), Error> {
    ended(tx, ProviderKind::Payout, "payouts", hash, outcome)
}

fn ended(
    tx: &Transaction,
    kind: ProviderKind,
    table: &str,
    hash: &[u8; 32],
    outcome: Outcome,
) -> Result<(), Error> {
    let provider: String = tx.query_row(
        &format!("SELECT provider FROM {table} WHERE hash = ?1"),
        [hash],
        |r| r.get(0),
    )?;
    record(tx, kind, &provider, outcome, licash_store::now())
}

/// [`record`] the end of the lock `id` as the payment of an invoice through
/// a provider, if it is one, its settlement just recorded: done if the
/// provider was paid on its preimage, failed if the lock was refunded,
/// unless its failure was recorded when the provider gave it ([`Outcome`]
/// of the lock's `failure`).
pub(crate) fn route_settled(tx: &Transaction, id: &[u8; 32], paid: bool) -> Result<(), Error> {
    let route: Option<(String, bool)> = tx
        .query_row(
            "SELECT v.provider, l.failure IS NOT NULL FROM lock_routes v
             JOIN locks l ON l.id = v.id WHERE v.id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((provider, failed_before)) = route else {
        return Ok(());
    };
    let outcome = match (paid, failed_before) {
        (true, _) => Outcome::Done,
        (false, false) => Outcome::Failed,
        (false, true) => return Ok(()),
    };
    record(
        tx,
        ProviderKind::Invoice,
        &provider,
        outcome,
        licash_store::now(),
    )
}

/// Record that `provider` refused an operation of `kind` before anything
/// was locked, no operation of the history changed.
pub(crate) fn declined(
    tx: &Transaction,
    kind: ProviderKind,
    provider: &str,
    at: i64,
) -> Result<(), Error> {
    ensure(tx)?;
    upsert(tx, kind, provider, Outcome::Declined, at)
}

/// All the records of the file: none if it keeps none.
pub(crate) fn records(c: &Connection) -> Result<Records, Error> {
    if component_version(c)?.is_none() {
        return Ok(Records::new());
    }
    let mut stmt = c.prepare(
        "SELECT kind, provider, successes, failures, streak, failed_at, declined_streak,
            declined_at FROM market_records",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            Record {
                successes: r.get(2)?,
                failures: r.get(3)?,
                streak: r.get(4)?,
                failed_at: r.get(5)?,
                declined_streak: r.get(6)?,
                declined_at: r.get(7)?,
            },
        ))
    })?;
    let mut all = Records::new();
    for row in rows {
        let (kind, provider, record) = row?;
        // A kind of a later version is none of this one's.
        if let Some(kind) = ProviderKind::parse(&kind) {
            all.insert((kind, provider), record);
        }
    }
    Ok(all)
}

/// The operations open through each provider, from the tables they are
/// in: those of the components a file may not have are none there.
pub(crate) fn pending(c: &Connection) -> Result<Pending, Error> {
    let mut all = Pending::new();
    let mut count = |kind: ProviderKind, sql: &str| -> Result<(), Error> {
        let mut stmt = c.prepare(sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))?;
        for row in rows {
            let (provider, n) = row?;
            *all.entry((kind, provider)).or_default() += n;
        }
        Ok(())
    };
    count(
        ProviderKind::Swap,
        "SELECT provider, COUNT(*) FROM swaps
         WHERE done_at IS NULL AND failed IS NULL GROUP BY provider",
    )?;
    count(
        ProviderKind::Payout,
        "SELECT provider, COUNT(*) FROM payouts
         WHERE done_at IS NULL AND failed IS NULL GROUP BY provider",
    )?;
    count(
        ProviderKind::Invoice,
        "SELECT v.provider, COUNT(*) FROM lock_routes v
         JOIN locks l ON l.id = v.id
         LEFT JOIN lock_settlements s ON s.id = l.id
         WHERE s.id IS NULL AND l.abandoned IS NULL AND l.failure IS NULL
           AND l.refused IS NULL
         GROUP BY v.provider",
    )?;
    let has = |name: &str| -> Result<bool, Error> {
        Ok(licash_store::component_version(c, name)
            .map_err(stored)?
            .is_some())
    };
    if has("invoice_providers")? {
        count(
            ProviderKind::Receive,
            "SELECT p.provider, COUNT(*) FROM invoice_providers p
             JOIN invoices i ON i.hash = p.hash
             WHERE i.done_at IS NULL AND i.canceled IS NULL GROUP BY p.provider",
        )?;
    }
    if has("deposit_providers")? {
        count(
            ProviderKind::Deposit,
            "SELECT p.provider, COUNT(*) FROM deposit_providers p
             JOIN deposits d ON d.hash = p.hash
             WHERE d.done_at IS NULL AND d.canceled IS NULL GROUP BY p.provider",
        )?;
    }
    Ok(all)
}

/// What a swap provider offers for one operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderOffer {
    /// Its URL.
    pub provider: String,
    /// All it costs the owner for the amount asked, the provider's fee
    /// and the rest.
    pub cost: Msat,
    /// The terms it announces, in a fixed order the caller chooses (a
    /// base fee in millisatoshis, a fee in parts per million, a miner's
    /// fee, say): one that rose since the wallet chose the provider ends
    /// its choice.
    pub terms: Vec<u64>,
}

/// What each kind of service costs the owner and which terms it announces,
/// from the quote or offer the provider at `url` gave: the one place that
/// says which of a provider's terms end its choice when they rise.
impl ProviderOffer {
    fn of(url: &str, cost: Msat, terms: Vec<u64>) -> Self {
        Self {
            provider: url.to_owned(),
            cost,
            terms,
        }
    }

    /// A swap: the provider's fee (its margin, an allowance, is a term).
    pub fn swap(url: &str, quote: &crate::SwapQuote) -> Self {
        let fee = quote.info.fee;
        let terms = vec![fee.base.msat(), fee.ppm, u64::from(quote.margin)];
        Self::of(url, quote.fee, terms)
    }

    /// A payout: all it costs on top of the amount, its fee, the claim's
    /// budget and the hub's lock; the terms its fee and the miners' share.
    pub fn payout(url: &str, quote: &crate::PayoutQuote) -> Self {
        let terms = match quote.info.chain.as_ref() {
            Some(c) => vec![c.fee.base.msat(), c.fee.ppm, c.miner],
            None => Vec::new(),
        };
        Self::of(url, quote.costs(), terms)
    }

    /// An invoice paid: its fee and the hub's on the lock; the terms the
    /// provider's Lightning fee.
    pub fn invoice(url: &str, quote: &crate::ViaQuote) -> Self {
        let terms = match quote.info.lightning.as_ref() {
            Some(l) => vec![l.fee.base.msat(), l.fee.ppm],
            None => Vec::new(),
        };
        Self::of(url, quote.costs(), terms)
    }

    /// A payment received over Lightning of `amount`: its fee on it.
    pub fn receive(url: &str, offer: &crate::ReceiveOffer, amount: Msat) -> Self {
        let fee = offer.terms.fee;
        Self::of(url, fee.due(amount), vec![fee.base.msat(), fee.ppm])
    }

    /// A deposit on Bitcoin of a coin worth `value` sat: what the coin
    /// pays on top of its value; the terms the fee and the miners' share.
    pub fn deposit(url: &str, offer: &crate::DepositOffer, value: u64) -> Self {
        let terms = &offer.terms;
        let cost = Msat::from_sat(terms.pays(value).saturating_sub(value)).unwrap_or(Msat::MAX);
        let fee = terms.fee;
        Self::of(url, cost, vec![fee.base.msat(), fee.ppm, terms.miner])
    }
}

/// The provider a wallet chose for one scope of one kind, and its terms
/// then.
pub(crate) type Sticky = (String, Vec<u64>);

/// What the wallet remembers of a choice: [`Sticky`], and when it was made.
pub(crate) struct Chosen {
    sticky: Sticky,
    at: i64,
}

fn proven(records: &Records, provider: &str) -> bool {
    ProviderKind::ALL.iter().any(|k| {
        records
            .get(&(*k, provider.to_owned()))
            .is_some_and(|r| r.successes > 0)
    })
}

fn open_in_all(pending: &Pending, provider: &str) -> u32 {
    ProviderKind::ALL
        .iter()
        .map(|k| {
            pending
                .get(&(*k, provider.to_owned()))
                .copied()
                .unwrap_or(0)
        })
        .sum()
}

/// Whether `offer` may be taken at `now`: its provider not waiting out
/// failures, and not an unproven one with an operation open.
pub(crate) fn available(
    kind: ProviderKind,
    offer: &ProviderOffer,
    now: i64,
    records: &Records,
    pending: &Pending,
) -> bool {
    let record = records
        .get(&(kind, offer.provider.clone()))
        .copied()
        .unwrap_or_default();
    record.waiting_until(now).is_none()
        && (proven(records, &offer.provider) || open_in_all(pending, &offer.provider) == 0)
}

/// A uniform number in (0, 1).
fn uniform(rng: &mut impl RngCore) -> f64 {
    ((rng.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
}

/// A number of Beta(`a`, `b`) for whole `a` and `b`, at least 1: the
/// `a`th smallest of `a + b - 1` uniform numbers.
fn beta(a: u32, b: u32, rng: &mut impl RngCore) -> f64 {
    let (a, b) = (a.clamp(1, 64) as usize, b.clamp(1, 64) as usize);
    let mut draws: Vec<f64> = (0..a + b - 1).map(|_| uniform(rng)).collect();
    draws.sort_by(f64::total_cmp);
    draws[a - 1]
}

/// Whether any of `now` terms is above the same of `then`.
fn risen(now: &[u64], then: &[u64]) -> bool {
    now.len() != then.len() || now.iter().zip(then).any(|(n, t)| n > t)
}

/// `offers` as indices, the one to take first: sticky if it still holds,
/// else the cheapest once failures are weighed, by sampling; the rest
/// after it, in the order to try. Those waiting out failures, and
/// unproven ones with an operation open, are last.
///
/// `amount` is what the operation moves, in msat as the costs are;
/// `sticky` the provider chosen before for this scope, if it was and it
/// has not failed since.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rank(
    kind: ProviderKind,
    offers: &[ProviderOffer],
    amount: Msat,
    now: i64,
    records: &Records,
    pending: &Pending,
    sticky: Option<&Sticky>,
    rng: &mut impl RngCore,
) -> Vec<usize> {
    let mut waiting: Vec<(i64, usize)> = Vec::new();
    let mut stuck: Vec<usize> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (i, offer) in offers.iter().enumerate() {
        let record = records
            .get(&(kind, offer.provider.clone()))
            .copied()
            .unwrap_or_default();
        if let Some(end) = record.waiting_until(now) {
            waiting.push((end, i));
        } else if !proven(records, &offer.provider) && open_in_all(pending, &offer.provider) > 0 {
            stuck.push(i);
        } else {
            open.push(i);
        }
    }
    waiting.sort();
    stuck.sort_by_key(|&i| (offers[i].cost, i));

    // Who competes: those proven, and strangers as few as can be told.
    let (known, strangers): (Vec<usize>, Vec<usize>) = open
        .iter()
        .partition(|&&i| proven(records, &offers[i].provider));
    let mut competing = known.clone();
    let mut trailing: Vec<usize> = Vec::new();
    if known.is_empty() {
        competing = strangers;
    } else {
        let best = known.iter().map(|&i| offers[i].cost).min();
        let tried = offers
            .iter()
            .any(|o| !proven(records, &o.provider) && open_in_all(pending, &o.provider) > 0);
        let eligible: Vec<usize> = strangers
            .iter()
            .copied()
            .filter(|&i| Some(offers[i].cost) <= best)
            .collect();
        let chosen = if amount <= STRANGER_MOST && !tried && !eligible.is_empty() {
            Some(eligible[(rng.next_u64() % eligible.len() as u64) as usize])
        } else {
            None
        };
        competing.extend(chosen);
        trailing = strangers
            .into_iter()
            .filter(|i| Some(*i) != chosen)
            .collect();
        trailing.sort_by_key(|&i| (offers[i].cost, i));
    }

    // What a failure costs, weighed by how likely it is.
    let failure = amount.msat() as f64 * FAILURE_COST_PPM as f64 / 1_000_000.0;
    let mut sampled: Vec<(f64, usize)> = competing
        .iter()
        .map(|&i| {
            let offer = &offers[i];
            let waiting_ops = open_in_all(pending, &offer.provider).min(PENDING_MAX);
            let r = if proven(records, &offer.provider) {
                let r = records
                    .get(&(kind, offer.provider.clone()))
                    .copied()
                    .unwrap_or_default();
                beta(
                    1 + r.successes,
                    1 + r.failures.saturating_add(waiting_ops),
                    rng,
                )
            } else {
                beta(1, 2 + waiting_ops, rng)
            };
            (offer.cost.msat() as f64 + failure * (1.0 - r) / r, i)
        })
        .collect();
    sampled.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut order: Vec<usize> = sampled.into_iter().map(|(_, i)| i).collect();
    order.extend(trailing);
    // What it chose before stays first while it holds.
    if let Some((provider, terms)) = sticky {
        let kept = order
            .iter()
            .position(|&i| offers[i].provider == *provider && !risen(&offers[i].terms, terms));
        if let Some(at) = kept {
            let first = order.remove(at);
            order.insert(0, first);
        }
    }
    order.extend(waiting.into_iter().map(|(_, i)| i));
    order.extend(stuck);
    order
}

/// Choosing among swap providers.
impl<T: Transport> Wallet<T> {
    /// `offers`, each a swap provider's for one operation of `kind` moving
    /// `amount`, as indices into it: the one to take first, then the ones
    /// to try after it should it fail (`rank`'s reading of them). The
    /// first is remembered for `scope` (a swap's "from>to" hubs, a
    /// payout's, a receipt's or a deposit's hub URL, "" for the invoices
    /// paid) as long as it is offered, its terms ([`ProviderOffer::terms`])
    /// do not rise, and it fails or refuses none since: the next call for
    /// the same scope takes it again, whoever is cheaper now.
    pub fn rank_offers(
        &self,
        kind: ProviderKind,
        scope: &str,
        offers: &[ProviderOffer],
        amount: Msat,
    ) -> Result<Vec<usize>, Error> {
        // As the other tables key them.
        let offers: Vec<ProviderOffer> = offers
            .iter()
            .map(|o| ProviderOffer {
                provider: crate::hub_url(&o.provider).unwrap_or_else(|_| o.provider.clone()),
                ..o.clone()
            })
            .collect();
        let (records, pending) = self.store.read(|c| Ok((records(c)?, pending(c)?)))?;
        let now = crate::now();
        let key = (kind, scope.to_owned());
        let mut chosen = self.chosen.lock().unwrap_or_else(PoisonError::into_inner);
        // One that failed or refused since it was chosen is not kept.
        let kept = chosen
            .get(&key)
            .filter(|c| {
                records
                    .get(&(kind, c.sticky.0.clone()))
                    .is_none_or(|r| r.failed_at < c.at && r.declined_at < c.at)
            })
            .map(|c| c.sticky.clone());
        let order = rank(
            kind,
            &offers,
            amount,
            now,
            &records,
            &pending,
            kept.as_ref(),
            &mut OsRng,
        );
        match order.first().map(|&i| &offers[i]) {
            Some(first) if available(kind, first, now, &records, &pending) => {
                chosen.insert(
                    key,
                    Chosen {
                        sticky: (first.provider.clone(), first.terms.clone()),
                        at: now,
                    },
                );
            }
            _ => {
                chosen.remove(&key);
            }
        }
        Ok(order)
    }

    /// `providers` in the order [`Wallet::rank_offers`] gives their
    /// `offer`s: the one to take first, then those to try after it.
    pub fn rank_providers<P>(
        &self,
        kind: ProviderKind,
        scope: &str,
        amount: Msat,
        providers: Vec<P>,
        offer: impl Fn(&P) -> ProviderOffer,
    ) -> Result<Vec<P>, Error> {
        if providers.is_empty() {
            return Ok(providers);
        }
        let offers: Vec<ProviderOffer> = providers.iter().map(offer).collect();
        let order = self.rank_offers(kind, scope, &offers, amount)?;
        let mut slots: Vec<Option<P>> = providers.into_iter().map(Some).collect();
        Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
    }

    /// The providers, by URL, that served this wallet at least once in any
    /// kind of service: those never proven are strangers to ranking.
    pub fn proven_providers(&self) -> Result<std::collections::HashSet<String>, Error> {
        let records = self.store.read(records)?;
        Ok(records
            .iter()
            .filter(|(_, r)| r.successes > 0)
            .map(|((_, provider), _)| provider.clone())
            .collect())
    }

    /// Record that the swap provider at `provider` refused an operation of
    /// `kind` before anything was locked, for a caller that saw it: the
    /// provider waits a minute, doubling each time it refuses again, and is
    /// no longer the one kept for any scope. A refusal after a lock is
    /// recorded by the wallet itself.
    pub fn provider_declined(&self, kind: ProviderKind, provider: &str) -> Result<(), Error> {
        let provider = crate::hub_url(provider)?;
        self.store
            .write(|tx| declined(tx, kind, &provider, crate::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed sequence of numbers: splitmix64 from a seed.
    struct Seeded(u64);

    impl RngCore for Seeded {
        fn next_u32(&mut self) -> u32 {
            (self.next_u64() >> 32) as u32
        }
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn fill_bytes(&mut self, dest: &mut [u8]) {
            for chunk in dest.chunks_mut(8) {
                let bytes = self.next_u64().to_le_bytes();
                chunk.copy_from_slice(&bytes[..chunk.len()]);
            }
        }
        fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
            self.fill_bytes(dest);
            Ok(())
        }
    }

    const NOW: i64 = 1_000_000;
    const KIND: ProviderKind = ProviderKind::Swap;

    fn offer(provider: &str, cost_msat: u64) -> ProviderOffer {
        ProviderOffer {
            provider: provider.into(),
            cost: Msat::from_msat(cost_msat),
            terms: vec![cost_msat],
        }
    }

    fn rec(successes: u32, failures: u32) -> Record {
        Record {
            successes,
            failures,
            ..Record::default()
        }
    }

    fn known(of: &[(&str, Record)]) -> Records {
        of.iter()
            .map(|(p, r)| ((KIND, (*p).to_owned()), *r))
            .collect()
    }

    fn first(
        offers: &[ProviderOffer],
        amount: Msat,
        records: &Records,
        pending: &Pending,
    ) -> usize {
        rank(
            KIND,
            offers,
            amount,
            NOW,
            records,
            pending,
            None,
            &mut Seeded(7),
        )[0]
    }

    const AMOUNT: Msat = Msat::sats(10_000);

    #[test]
    fn counts_are_halved_when_they_pass_the_limit() {
        let mut r = rec(11, 9);
        r.apply(Outcome::Done, 5);
        assert_eq!((r.successes, r.failures), (12 / 2, 9 / 2));
        let mut r = rec(10, 10);
        r.apply(Outcome::Declined, 5);
        assert_eq!((r.successes, r.failures), (10, 10));
        let mut r = rec(0, 20);
        r.apply(Outcome::Failed, 5);
        assert_eq!((r.successes, r.failures, r.streak), (0, 10, 1));
    }

    #[test]
    fn a_done_ends_the_streaks_and_a_decline_counts_nothing() {
        let mut r = rec(1, 1);
        r.apply(Outcome::Failed, 10);
        r.apply(Outcome::Declined, 20);
        assert_eq!((r.streak, r.failed_at, r.declined_streak), (1, 10, 1));
        assert_eq!((r.successes, r.failures), (1, 2));
        r.apply(Outcome::Done, 30);
        assert_eq!((r.streak, r.declined_streak), (0, 0));
    }

    #[test]
    fn the_provider_is_to_blame_for_its_reasons_only() {
        assert!(provider_caused("the provider gave the swap up: no reason"));
        assert!(provider_caused(
            "no coin was claimed: its lock was refunded"
        ));
        assert!(!provider_caused("its lock was not made"));
        assert!(!provider_caused("its hub refused its lock: no"));
        assert!(!provider_caused("its lock was given up: x"));
    }

    #[test]
    fn failures_in_a_row_wait_twice_as_long_each_to_a_week() {
        let at = |streak| {
            Record {
                streak,
                failed_at: NOW,
                ..Record::default()
            }
            .waiting_until(NOW - 1)
        };
        assert_eq!(at(0), None);
        assert_eq!(at(1), Some(NOW + 600));
        assert_eq!(at(2), Some(NOW + 1200));
        assert_eq!(at(4), Some(NOW + 4800));
        assert_eq!(at(100), Some(NOW + 7 * 24 * 3600));
        // Over at its end.
        let one = Record {
            streak: 1,
            failed_at: NOW - 600,
            ..Record::default()
        };
        assert_eq!(one.waiting_until(NOW), None);
        assert_eq!(one.waiting_until(NOW - 1), Some(NOW));
    }

    #[test]
    fn refusals_in_a_row_wait_a_minute_doubling_to_an_hour() {
        let at = |j| {
            Record {
                declined_streak: j,
                declined_at: NOW,
                ..Record::default()
            }
            .waiting_until(NOW)
        };
        assert_eq!(at(1), Some(NOW + 60));
        assert_eq!(at(3), Some(NOW + 240));
        assert_eq!(at(50), Some(NOW + 3600));
    }

    #[test]
    fn those_waiting_are_last_by_the_end_of_their_wait_and_leave_when_it_ends() {
        let offers = [
            offer("a", 0),
            offer("b", 100),
            offer("c", 200),
            offer("d", 300),
        ];
        let failing = |streak| Record {
            successes: 5,
            streak,
            failed_at: NOW,
            ..Record::default()
        };
        let all = known(&[("a", failing(3)), ("b", failing(1)), ("c", rec(5, 0))]);
        let order = rank(
            KIND,
            &offers,
            AMOUNT,
            NOW,
            &all,
            &Pending::new(),
            None,
            &mut Seeded(1),
        );
        // c is the only proven one free; d a stranger; b's wait ends first.
        assert_eq!(order, vec![2, 3, 1, 0]);
        let later = rank(
            KIND,
            &offers,
            AMOUNT,
            NOW + 601,
            &all,
            &Pending::new(),
            None,
            &mut Seeded(1),
        );
        assert!(later[..2].contains(&1), "{later:?}");
        assert_eq!(*later.last().unwrap(), 0);
    }

    #[test]
    fn a_stranger_with_an_operation_open_is_offered_last() {
        let offers = [offer("new", 0), offer("old", 500)];
        let all = known(&[("old", rec(3, 0))]);
        let open: Pending = [((ProviderKind::Payout, "new".to_owned()), 1)].into();
        // Any kind of operation counts, for a provider proven in none.
        assert_eq!(first(&offers, AMOUNT, &all, &open), 1);
        let order = rank(
            KIND,
            &offers,
            AMOUNT,
            NOW,
            &all,
            &open,
            None,
            &mut Seeded(1),
        );
        assert_eq!(order, vec![1, 0]);
        // The same one, proven, is not left out.
        let proven_new = known(&[("old", rec(3, 0)), ("new", rec(3, 0))]);
        let mut firsts = 0;
        for seed in 0..50 {
            let order = rank(
                KIND,
                &offers,
                AMOUNT,
                NOW,
                &proven_new,
                &open,
                None,
                &mut Seeded(seed),
            );
            firsts += usize::from(order[0] == 0);
        }
        assert!(firsts > 0);
    }

    #[test]
    fn the_sticky_provider_stays_first_while_its_terms_do_not_rise() {
        let offers = [offer("cheap", 0), offer("held", 100_000)];
        let all = known(&[("cheap", rec(20, 0)), ("held", rec(20, 0))]);
        let held = ("held".to_owned(), vec![100_000]);
        let rank_of = |offers: &[ProviderOffer], sticky: Option<&Sticky>, now| {
            rank(
                KIND,
                offers,
                AMOUNT,
                now,
                &all,
                &Pending::new(),
                sticky,
                &mut Seeded(3),
            )
        };
        assert_eq!(rank_of(&offers, Some(&held), NOW)[0], 1);
        // Lower terms keep it too.
        let lower = [offer("cheap", 0), offer("held", 50_000)];
        assert_eq!(rank_of(&lower, Some(&held), NOW)[0], 1);
        // A rise drops it: the cheaper one is first.
        let higher = [offer("cheap", 0), offer("held", 100_001)];
        assert_eq!(rank_of(&higher, Some(&held), NOW)[0], 0);
        // As does a different number of terms, or its absence.
        let mut more = offers.clone();
        more[1].terms = vec![100_000, 0];
        assert_eq!(rank_of(&more, Some(&held), NOW)[0], 0);
        assert_eq!(rank_of(&offers[..1], Some(&held), NOW), vec![0]);
        // And its failing: waiting, it is last whatever it was.
        let mut failed = all.clone();
        failed.insert(
            (KIND, "held".into()),
            Record {
                successes: 20,
                streak: 1,
                failed_at: NOW,
                ..Record::default()
            },
        );
        let order = rank(
            KIND,
            &offers,
            AMOUNT,
            NOW,
            &failed,
            &Pending::new(),
            Some(&held),
            &mut Seeded(3),
        );
        assert_eq!(order, vec![0, 1]);
    }

    #[test]
    fn at_most_one_stranger_competes_while_a_proven_provider_is_offered() {
        // 0.5% of 10,000 sat.
        let offers = [
            offer("old", 50_000),
            offer("s1", 0),
            offer("s2", 0),
            offer("s3", 0),
        ];
        let all = known(&[("old", rec(20, 0))]);
        let mut wins = [0u32; 4];
        for seed in 0..600 {
            let order = rank(
                KIND,
                &offers,
                AMOUNT,
                NOW,
                &all,
                &Pending::new(),
                None,
                &mut Seeded(seed),
            );
            wins[order[0]] += 1;
            // The strangers not sampled follow, by cost then offer order.
            let strangers: Vec<usize> = order.iter().copied().filter(|i| *i != 0).collect();
            assert_eq!(strangers.len(), 3);
        }
        // Each stranger is the one sampled a third of the time: of those,
        // each wins a share, never twice at once.
        assert!(wins[1] > 0 && wins[2] > 0 && wins[3] > 0, "{wins:?}");
        assert!(wins[0] > 400, "{wins:?}");
        // The one sampled wins at most about 13% of its third.
        assert!(wins[1] + wins[2] + wins[3] < 200, "{wins:?}");
    }

    #[test]
    fn no_stranger_is_tried_above_the_cap_nor_dearer_than_the_best_proven() {
        // 0.5% of 50,000 sat, and more.
        let offers = [
            offer("old", 250_000),
            offer("new", 0),
            offer("dear", 400_000),
        ];
        let all = known(&[("old", rec(20, 0))]);
        let big = Msat::sats(50_001);
        for seed in 0..300 {
            let order = rank(
                KIND,
                &offers,
                big,
                NOW,
                &all,
                &Pending::new(),
                None,
                &mut Seeded(seed),
            );
            // Strangers follow, cheapest first.
            assert_eq!(order, vec![0, 1, 2]);
        }
        let small = Msat::sats(50_000);
        let mut tried = false;
        for seed in 0..300 {
            let order = rank(
                KIND,
                &offers,
                small,
                NOW,
                &all,
                &Pending::new(),
                None,
                &mut Seeded(seed),
            );
            // "dear" costs more than "old": never the one tried.
            assert_ne!(order[0], 2);
            tried |= order[0] == 1;
        }
        assert!(tried);
    }

    #[test]
    fn strangers_alone_compete_on_their_sampled_cost() {
        let offers = [offer("a", 1000), offer("b", 0)];
        let order = rank(
            KIND,
            &offers,
            Msat::sats(1_000_000),
            NOW,
            &Records::new(),
            &Pending::new(),
            None,
            &mut Seeded(5),
        );
        assert_eq!(order.len(), 2);
    }

    /// A zero-fee provider never proven, against one proven by 20 successes
    /// at 0.5%: tried a share of the time at and below the cap, never above.
    #[test]
    fn a_stranger_is_explored_one_time_in_eight_up_to_the_cap_and_never_beyond() {
        let offers = |amount: Msat| vec![offer("old", amount.msat() / 200), offer("new", 0)];
        let all = known(&[("old", rec(20, 0))]);
        let explored = |amount: Msat| {
            let offers = offers(amount);
            let mut rng = Seeded(2024);
            let tried = (0..10_000)
                .filter(|_| {
                    rank(
                        KIND,
                        &offers,
                        amount,
                        NOW,
                        &all,
                        &Pending::new(),
                        None,
                        &mut rng,
                    )[0] == 1
                })
                .count();
            tried as f64 / 10_000.0
        };
        for amount in [Msat::sats(1_000), Msat::sats(50_000)] {
            let share = explored(amount);
            assert!((0.05..=0.20).contains(&share), "{amount:?}: {share}");
        }
        assert_eq!(explored(Msat::sats(50_001)), 0.0);
    }

    #[test]
    fn a_provider_failing_half_of_the_time_loses_to_one_never_failing() {
        let offers = [offer("flaky", 100), offer("sound", 100)];
        let all = known(&[("flaky", rec(5, 5)), ("sound", rec(10, 0))]);
        let mut rng = Seeded(99);
        let sound = (0..10_000)
            .filter(|_| {
                rank(
                    KIND,
                    &offers,
                    AMOUNT,
                    NOW,
                    &all,
                    &Pending::new(),
                    None,
                    &mut rng,
                )[0] == 1
            })
            .count();
        assert!(sound > 8_500, "{sound}");
        // Operations open count as failures too.
        let open: Pending = [((KIND, "sound".to_owned()), 10)].into();
        let mut rng = Seeded(99);
        let flaky = (0..10_000)
            .filter(|_| rank(KIND, &offers, AMOUNT, NOW, &all, &open, None, &mut rng)[0] == 0)
            .count();
        assert!(flaky > 3_500, "{flaky}");
    }

    #[test]
    fn a_cheaper_provider_wins_at_equal_standing() {
        let offers = [offer("dear", 900_000), offer("cheap", 100_000)];
        let all = known(&[("dear", rec(10, 0)), ("cheap", rec(10, 0))]);
        let mut rng = Seeded(4);
        let cheap = (0..1_000)
            .filter(|_| {
                rank(
                    KIND,
                    &offers,
                    AMOUNT,
                    NOW,
                    &all,
                    &Pending::new(),
                    None,
                    &mut rng,
                )[0] == 1
            })
            .count();
        assert!(cheap > 900, "{cheap}");
    }

    // The store.

    fn file() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE schema_versions (
                component TEXT PRIMARY KEY, version INTEGER NOT NULL, created_at INTEGER NOT NULL
             );
             CREATE TABLE swaps (provider TEXT, created_at INTEGER, done_at INTEGER, failed TEXT);
             CREATE TABLE payouts (provider TEXT, created_at INTEGER, done_at INTEGER, failed TEXT);",
        )
        .unwrap();
        c
    }

    fn kept(c: &Connection) -> bool {
        component_version(c).unwrap().is_some()
    }

    fn write<T>(c: &mut Connection, op: impl FnOnce(&Transaction) -> Result<T, Error>) -> T {
        let tx = c.transaction().unwrap();
        let out = op(&tx).unwrap();
        tx.commit().unwrap();
        out
    }

    #[test]
    fn a_file_without_the_table_reads_as_empty_and_a_read_makes_none() {
        let c = file();
        assert!(records(&c).unwrap().is_empty());
        assert!(!kept(&c));
    }

    #[test]
    fn the_first_record_makes_the_table_and_replays_the_history_oldest_first() {
        let mut c = file();
        c.execute_batch(
            "INSERT INTO swaps VALUES ('https://a', 100, 150, NULL);
             INSERT INTO swaps VALUES ('https://b', 100, NULL, 'its hub refused its lock: no');
             INSERT INTO swaps VALUES ('https://c', 100, NULL, 'its lock was not made');
             INSERT INTO swaps VALUES ('https://a', 300, NULL, 'the provider gave the swap up: x');
             INSERT INTO swaps VALUES ('https://d', 100, NULL, NULL);
             INSERT INTO payouts VALUES ('https://p', 200, 250, NULL);
             INSERT INTO payouts VALUES ('https://p', 260, NULL, 'no coin was claimed: its lock was refunded');",
        )
        .unwrap();
        assert!(records(&c).unwrap().is_empty());
        write(&mut c, |tx| {
            record(tx, ProviderKind::Receive, "https://r", Outcome::Failed, 900)
        });
        assert!(kept(&c));
        let all = records(&c).unwrap();
        let key = |k, p: &str| (k, p.to_owned());
        let a = all[&key(ProviderKind::Swap, "https://a")];
        assert_eq!((a.successes, a.failures, a.streak), (1, 1, 1));
        // Not when it was made: the failure of a row is of its creation.
        assert_eq!(a.failed_at, 300);
        assert!(!all.contains_key(&key(ProviderKind::Swap, "https://b")));
        assert!(!all.contains_key(&key(ProviderKind::Swap, "https://c")));
        assert!(!all.contains_key(&key(ProviderKind::Swap, "https://d")));
        let p = all[&key(ProviderKind::Payout, "https://p")];
        assert_eq!((p.successes, p.failures, p.failed_at), (1, 1, 260));
        // The one that made it is recorded, only once.
        let r = all[&key(ProviderKind::Receive, "https://r")];
        assert_eq!((r.failures, r.streak), (1, 1));
        // Proven in any kind, a provider is no stranger.
        assert!(proven(&all, "https://a") && proven(&all, "https://p"));
        assert!(!proven(&all, "https://b") && !proven(&all, "https://r"));
    }

    #[test]
    fn the_history_replayed_decays_as_it_would_have() {
        let mut c = file();
        for at in 0..30 {
            c.execute("INSERT INTO swaps VALUES ('https://a', ?1, ?1, NULL)", [at])
                .unwrap();
        }
        write(&mut c, |tx| {
            declined(tx, ProviderKind::Swap, "https://x", 5)
        });
        let a = records(&c).unwrap()[&(ProviderKind::Swap, "https://a".to_owned())];
        // 20, then 21 halved to 10, and 9 more: 19.
        assert_eq!(a.successes, 19);
    }

    #[test]
    fn the_change_that_makes_the_table_is_counted_once_as_those_after_it() {
        let mut c = file();
        // As a site does: the guarded update first, then the record.
        c.execute("INSERT INTO swaps VALUES ('https://a', 10, NULL, NULL)", [])
            .unwrap();
        let swap_done = |c: &mut Connection, at| {
            write(c, |tx| {
                let changed = tx.execute(
                    "UPDATE swaps SET done_at = ?1 WHERE done_at IS NULL AND failed IS NULL",
                    [at],
                )?;
                if changed == 1 {
                    record(tx, ProviderKind::Swap, "https://a", Outcome::Done, at)?;
                }
                Ok(())
            })
        };
        swap_done(&mut c, 20);
        swap_done(&mut c, 30);
        let a = records(&c).unwrap()[&(ProviderKind::Swap, "https://a".to_owned())];
        assert_eq!(a.successes, 1);
        c.execute("INSERT INTO swaps VALUES ('https://a', 40, NULL, NULL)", [])
            .unwrap();
        swap_done(&mut c, 50);
        swap_done(&mut c, 60);
        let a = records(&c).unwrap()[&(ProviderKind::Swap, "https://a".to_owned())];
        assert_eq!(a.successes, 2);
    }

    #[test]
    fn a_decline_is_kept_apart_and_does_not_count_as_a_failure() {
        let mut c = file();
        write(&mut c, |tx| {
            declined(tx, ProviderKind::Invoice, "https://a", 77)
        });
        let a = records(&c).unwrap()[&(ProviderKind::Invoice, "https://a".to_owned())];
        assert_eq!(
            (a.failures, a.streak, a.declined_streak, a.declined_at),
            (0, 0, 1, 77)
        );
    }

    #[test]
    fn open_operations_come_from_the_tables_they_are_in() {
        let c = file();
        c.execute_batch(
            "CREATE TABLE locks (id BLOB, abandoned TEXT, failure TEXT, refused TEXT);
             CREATE TABLE lock_settlements (id BLOB);
             CREATE TABLE lock_routes (id BLOB, provider TEXT);
             INSERT INTO swaps VALUES ('https://a', 1, NULL, NULL);
             INSERT INTO swaps VALUES ('https://a', 1, 2, NULL);
             INSERT INTO swaps VALUES ('https://a', 1, NULL, 'x');
             INSERT INTO payouts VALUES ('https://b', 1, NULL, NULL);
             INSERT INTO locks VALUES (x'01', NULL, NULL, NULL), (x'02', NULL, 'declined', NULL),
                (x'03', NULL, NULL, NULL), (x'04', NULL, NULL, 'refused');
             INSERT INTO lock_settlements VALUES (x'03');
             INSERT INTO lock_routes VALUES (x'01', 'https://c'), (x'02', 'https://c'),
                (x'03', 'https://c'), (x'04', 'https://c');",
        )
        .unwrap();
        let open = pending(&c).unwrap();
        assert_eq!(open[&(ProviderKind::Swap, "https://a".to_owned())], 1);
        assert_eq!(open[&(ProviderKind::Payout, "https://b".to_owned())], 1);
        assert_eq!(open[&(ProviderKind::Invoice, "https://c".to_owned())], 1);
        assert_eq!(open.len(), 3);
    }

    #[test]
    fn a_lock_through_a_provider_is_done_if_paid_and_failed_if_refunded_unfailed() {
        let mut c = file();
        c.execute_batch(
            "CREATE TABLE locks (id BLOB, abandoned TEXT, failure TEXT);
             CREATE TABLE lock_routes (id BLOB, provider TEXT);",
        )
        .unwrap();
        // Paid, refunded, refunded after the provider's failure was
        // recorded, and a lock of no provider.
        let locks = [
            (1u8, Some("https://a"), None),
            (2, Some("https://b"), None),
            (3, Some("https://c"), Some("the provider declined: x")),
            (4, None, None),
        ];
        for (n, provider, failure) in locks {
            c.execute(
                "INSERT INTO locks VALUES (?1, NULL, ?2)",
                params![[n; 32], failure],
            )
            .unwrap();
            if let Some(provider) = provider {
                c.execute(
                    "INSERT INTO lock_routes VALUES (?1, ?2)",
                    params![[n; 32], provider],
                )
                .unwrap();
            }
        }
        for (n, paid) in [(1u8, true), (2, false), (3, false), (4, false)] {
            write(&mut c, |tx| route_settled(tx, &[n; 32], paid));
        }
        let all = records(&c).unwrap();
        let of = |p: &str| all.get(&(ProviderKind::Invoice, p.to_owned())).copied();
        assert_eq!(
            of("https://a").map(|r| (r.successes, r.failures)),
            Some((1, 0))
        );
        assert_eq!(
            of("https://b").map(|r| (r.successes, r.failures)),
            Some((0, 1))
        );
        assert_eq!(of("https://c"), None);
        assert_eq!(all.len(), 2);
    }
}
