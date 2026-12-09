//! The hub's dashboard (`licash-hub dashboard`): what its files in its
//! data directory recorded, read only, beside the running hub or without
//! it, into a [`Report`] for its operator. History comes from the records
//! themselves: the ledger's movements of public value and events, the Lightning gateway's
//! receipts, the deposits and the openings. Nothing is written anywhere.

mod pages;

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context as _, Result};
use licash::amount::Msat;
use licash_contracts::hub::Summary;
use licash_dashboard::{Probe, Report, Series, Unit};
use licash_hub::{
    Event, ForwardRecord, Ledger, LockRecord, Movement, MovementKind, Notice, Settled, Totals,
};
use rusqlite::Connection;

/// The kinds of payment, as the dashboard labels them.
const TRANSFER: &str = "transfers";
const LOCK: &str = "locks";
const PAY: &str = "lightning out";
const RECEIVE: &str = "lightning in";
const DEPOSIT: &str = "deposits";
const CONTRACT: &str = "contracts";

/// The most events the overview lists.
const RECENT: usize = 100;

/// A receipt of the Lightning gateway: notes asked for over Lightning.
struct Receipt {
    amount: u64,
    msat: u64,
    lock: Option<[u8; 32]>,
    state: String,
    created_at: i64,
    done_at: Option<i64>,
}

/// A deposit asked for on Bitcoin.
struct Deposit {
    amount: u64,
    pays: u64,
    /// Its payment confirmed.
    confirmed: bool,
    lock: Option<[u8; 32]>,
    state: String,
    created_at: i64,
    done_at: Option<i64>,
}

/// Everything the hub's files say, read at one moment each.
struct Records {
    created_at: i64,
    tip: Option<u32>,
    /// What the ledger knows of value, in public: its notes' amounts are
    /// hidden from it.
    movements: Vec<Movement>,
    totals: Totals,
    locks: Vec<LockRecord>,
    forwards: Vec<ForwardRecord>,
    events: Vec<Event>,
    /// None if the hub never ran a Lightning gateway.
    receipts: Option<Vec<Receipt>>,
    /// None if the hub never took deposits.
    deposits: Option<Vec<Deposit>>,
    openings: Vec<Summary>,
}

/// The hub's dashboard of its data directory `data` as of now, its service
/// asked by `probe`.
pub fn report(data: &Path, probe: Option<&Probe>) -> Result<Report> {
    let records = read(data)?;
    let service = probe.map_or_else(licash_dashboard::unasked, Probe::check);
    Ok(pages::report(&records, now(), service, data))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

fn read(data: &Path) -> Result<Records> {
    let ledger = Ledger::open(&data.join("hub.sqlite")).context("read the hub")?;
    let mut events = Vec::new();
    loop {
        let after = events.last().map_or(0, |e: &Event| e.seq);
        let page = ledger.events(after, 10_000)?;
        if page.is_empty() {
            break;
        }
        events.extend(page);
    }
    Ok(Records {
        created_at: ledger.created_at()? as i64,
        tip: ledger.tip()?,
        movements: ledger.movements()?,
        totals: ledger.totals()?,
        locks: ledger.locks()?,
        forwards: ledger.forwards()?,
        events,
        receipts: receipts(&data.join("hub.sqlite"))?,
        deposits: deposits(&data.join("hub.sqlite"))?,
        openings: licash_contracts::hub::openings(data).context("read the openings")?,
    })
}

/// The tables of the gateway `component` in the hub's database at `db`, read
/// only: none if there is no database, or the gateway never ran in it.
fn read_only(db: &Path, component: &str) -> Result<Option<Connection>> {
    crate::peer::reader(db, component)
}

fn lock_id(bytes: Option<Vec<u8>>) -> Option<[u8; 32]> {
    bytes.and_then(|b| b.try_into().ok())
}

fn receipts(db: &Path) -> Result<Option<Vec<Receipt>>> {
    let Some(conn) = read_only(db, "lightning")? else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT amount, msat, lock, state, created_at, done_at FROM lightning_receipts
         ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Receipt {
            amount: r.get::<_, i64>(0)? as u64,
            msat: r.get::<_, i64>(1)? as u64,
            lock: lock_id(r.get(2)?),
            state: r.get(3)?,
            created_at: r.get(4)?,
            done_at: r.get(5)?,
        })
    })?;
    Ok(Some(rows.collect::<Result<_, _>>()?))
}

fn deposits(db: &Path) -> Result<Option<Vec<Deposit>>> {
    let Some(conn) = read_only(db, "deposits")? else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT amount, pays,
            EXISTS (SELECT 1 FROM deposit_fundings f WHERE f.hash = d.hash),
            lock, state, created_at, done_at
         FROM deposits d ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Deposit {
            amount: r.get::<_, i64>(0)? as u64,
            pays: r.get::<_, i64>(1)? as u64,
            confirmed: r.get(2)?,
            lock: lock_id(r.get(3)?),
            state: r.get(4)?,
            created_at: r.get(5)?,
            done_at: r.get(6)?,
        })
    })?;
    Ok(Some(rows.collect::<Result<_, _>>()?))
}

/// What each lock paid for, beside a transfer between holders: a payment
/// out over Lightning, notes for one in, or a deposit's.
fn lock_kinds(r: &Records) -> HashMap<[u8; 32], &'static str> {
    let mut kinds = HashMap::new();
    for f in &r.forwards {
        kinds.insert(f.lock, PAY);
    }
    for lock in r.receipts.iter().flatten().filter_map(|x| x.lock) {
        kinds.insert(lock, RECEIVE);
    }
    for lock in r.deposits.iter().flatten().filter_map(|x| x.lock) {
        kinds.insert(lock, DEPOSIT);
    }
    kinds
}

/// A payment's failure as an operator reads it: LND's reasons without
/// their prefix.
fn reason(why: &str) -> String {
    match why.strip_prefix("FAILURE_REASON_") {
        Some(r) => r.to_lowercase().replace('_', " "),
        None => why.to_owned(),
    }
}

/// The millisatoshis an invoice asks for, if it reads as one.
fn invoice_msat(request: &str) -> Option<u64> {
    let invoice: lightning_invoice::Bolt11Invoice = request.parse().ok()?;
    invoice.amount_milli_satoshis()
}

/// `amount` as the dashboard counts millisatoshis.
fn msat(amount: Msat) -> i64 {
    i64::try_from(amount.msat()).unwrap_or(i64::MAX)
}

/// `sat`, of Bitcoin or of the records of an earlier release, as the
/// dashboard counts millisatoshis.
fn of_sat(sat: u64) -> i64 {
    msat(Msat::from_sat(sat).unwrap_or(Msat::MAX))
}

/// The series of what the hub's records say happened, of millisatoshis.
fn flows(r: &Records) -> Vec<Series> {
    let mut volume = Series::flow("volume", "Volume", Unit::Msat);
    let mut fees = Series::flow("fees", "Fees", Unit::Msat);
    let mut failures = Series::flow("failures", "Failed payments", Unit::Msat);
    let mut unpaid = Series::flow("unpaid", "Asked for, never paid", Unit::Count);
    let mut openings = Series::flow("openings", "Openings", Unit::Count);
    for kind in [TRANSFER, LOCK, PAY, RECEIVE, DEPOSIT] {
        volume.label(kind);
        fees.label(kind);
    }
    let kinds = lock_kinds(r);
    for e in &r.events {
        let at = e.at as i64;
        match e.notice() {
            Some(Notice::Released { fee, .. }) => {
                // What moved is hidden from the hub: counted, not summed.
                volume.add(at, TRANSFER, 0);
                fees.add(at, TRANSFER, msat(fee));
            }
            Some(Notice::Settled {
                proposal,
                amount,
                fee,
                branch,
            }) => {
                let id: Option<[u8; 32]> =
                    hex::decode(&proposal).ok().and_then(|b| b.try_into().ok());
                // The others' fees and outcomes are their records'.
                if id.is_some_and(|id| kinds.contains_key(&id)) {
                    continue;
                }
                match branch {
                    Settled::Pay => volume.add(at, LOCK, amount.map_or(0, msat)),
                    Settled::Refund => failures.add(at, "lock refunded", amount.map_or(0, msat)),
                }
                fees.add(at, LOCK, msat(fee));
            }
            Some(Notice::DoubleSpend { .. }) => failures.add(at, "double spend", 0),
            _ => {}
        }
    }
    for f in &r.forwards {
        let Some(at) = f.resolved_at.map(|t| t as i64) else {
            continue;
        };
        match f.state.as_str() {
            "paid" => {
                volume.add(at, PAY, msat(f.amount));
                // Gross: the routing fee the node paid is not recorded.
                if let Some(asked) = invoice_msat(&f.request) {
                    let fee = f.amount.saturating_sub(Msat::from_msat(asked));
                    fees.add(at, PAY, msat(fee));
                }
            }
            "failed" => {
                let why = reason(f.reason.as_deref().unwrap_or("unknown"));
                failures.add(at, &why, msat(f.amount));
            }
            _ => {}
        }
    }
    // Of notes in whole satoshis, as an earlier release's gateway counted.
    for x in r.receipts.iter().flatten() {
        let at = x.done_at.unwrap_or(x.created_at);
        match (x.state.as_str(), x.lock) {
            ("settled", _) => {
                let paid = Msat::from_msat(x.msat);
                volume.add(at, RECEIVE, msat(paid));
                fees.add(at, RECEIVE, msat(paid).saturating_sub(of_sat(x.amount)));
            }
            ("canceled", Some(_)) => failures.add(at, "receipt canceled", of_sat(x.amount)),
            ("canceled", None) => unpaid.add(at, "invoices", 1),
            _ => {}
        }
    }
    for x in r.deposits.iter().flatten() {
        let at = x.done_at.unwrap_or(x.created_at);
        match (x.state.as_str(), x.confirmed) {
            ("settled", _) => {
                volume.add(at, DEPOSIT, of_sat(x.pays));
                fees.add(at, DEPOSIT, of_sat(x.pays.saturating_sub(x.amount)));
            }
            ("canceled", true) => failures.add(at, "deposit canceled", of_sat(x.pays)),
            ("canceled", false) => unpaid.add(at, "deposit addresses", 1),
            _ => {}
        }
    }
    for o in &r.openings {
        if o.signed {
            openings.add(o.created_at as i64, "signed", 1);
            if let Some(terms) = &o.terms {
                fees.add(o.created_at as i64, CONTRACT, of_sat(terms.fee));
            }
        } else if o.abandoned {
            openings.add(o.updated_at as i64, "given up", 1);
        }
    }
    vec![volume, fees, failures, unpaid, openings]
}

/// The series of levels the hub's records moved: the value of its notes
/// outstanding, which is what it issued in public less what left, and what
/// moved by kind.
fn levels(r: &Records) -> Vec<Series> {
    let mut ecash = Series::level("ecash", "Notes outstanding", Unit::Msat);
    let mut moved = Series::flow("moved", "Value in public", Unit::Msat);
    ecash.label(NOTES);
    for kind in [ISSUED, COUNTED, FORWARDED, PAID_OUT] {
        moved.label(kind);
    }
    for m in &r.movements {
        let (label, sign) = match m.kind {
            MovementKind::Issued => (ISSUED, 1),
            MovementKind::Fee => (COUNTED, -1),
            MovementKind::Forwarded => (FORWARDED, -1),
            MovementKind::PaidOut => (PAID_OUT, -1),
        };
        ecash.add(m.at as i64, NOTES, sign * msat(m.amount));
        moved.add(m.at as i64, label, msat(m.amount));
    }
    vec![ecash, moved]
}

/// The labels of the value in public, and of the notes it backs.
const NOTES: &str = "notes";
const ISSUED: &str = "issued in public";
const COUNTED: &str = "fees";
const FORWARDED: &str = "forwarded";
const PAID_OUT: &str = "paid out";

#[cfg(test)]
mod tests {
    use licash_dashboard::Tone;

    use super::*;

    #[test]
    fn failures_read_as_an_operator_would_say_them() {
        assert_eq!(reason("FAILURE_REASON_NO_ROUTE"), "no route");
        assert_eq!(
            reason("FAILURE_REASON_INSUFFICIENT_BALANCE"),
            "insufficient balance"
        );
        assert_eq!(reason("invoice expired"), "invoice expired");
        assert_eq!(invoice_msat("not an invoice"), None);
    }

    fn event(seq: u64, at: u64, notice: Notice) -> Event {
        Event {
            seq,
            at,
            kind: notice.kind().into(),
            data: serde_json::to_value(&notice).unwrap(),
        }
    }

    /// A row's cells but its time, as text: amounts in sat.
    fn texts(row: &licash_dashboard::Row) -> Vec<String> {
        use licash_dashboard::Cell;
        let text = |c: &Cell| match c {
            Cell::Text(s) => s.clone(),
            Cell::Sat(v) | Cell::Int(v) | Cell::Time(v) | Cell::Blocks(v) => v.to_string(),
            Cell::Msat(v) if v % 1_000 == 0 => (v / 1_000).to_string(),
            Cell::Msat(v) => (*v as f64 / 1_000.0).to_string(),
            Cell::Empty => String::new(),
        };
        row.cells.iter().skip(1).map(text).collect()
    }

    fn recent(r: &Records, now: i64) -> licash_dashboard::Table {
        let report = pages::report(r, now, licash_dashboard::unasked(), Path::new("hub"));
        if std::env::var_os("DASHBOARD_SCREEN").is_some() {
            for page in 0..report.pages.len() {
                for (width, height) in [(80, 30), (140, 44)] {
                    println!("HUB page {page} {width}x{height}");
                    licash_dashboard::testing::screen(&report, page, width, height);
                }
            }
        }
        let overview = &report.pages[0];
        match &overview.rows.last().unwrap()[..] {
            [licash_dashboard::Panel::Table(t)] if t.title == "Recent events" => t.clone(),
            _ => panic!("no recent events below the overview"),
        }
    }

    #[test]
    fn the_empty_hub_renders_every_page_at_terminal_sizes() {
        let dir = tempfile::tempdir().unwrap();
        licash_hub::Hub::init(&dir.path().join("seed"), &dir.path().join("hub.sqlite")).unwrap();
        let report = super::report(dir.path(), None).unwrap();
        for page in 0..report.pages.len() {
            for (width, height) in [(80, 30), (140, 44)] {
                let screen = licash_dashboard::testing::screen(&report, page, width, height);
                assert!(screen.contains("q quit"), "{screen}");
                assert!(screen.contains("? help"), "{screen}");
            }
        }
    }

    #[test]
    fn recent_events_read_what_each_lock_paid_for_newest_first() {
        const NOW: u64 = 1_800_000_000;
        let (pay, plain) = ([1; 32], [2; 32]);
        let proposal = |id: [u8; 32]| hex::encode(id);
        let events = vec![
            event(1, NOW - 600, Notice::Started { boot: "b".into() }),
            event(
                2,
                NOW - 500,
                Notice::Released {
                    proposal: proposal([9; 32]),
                    fee: Msat::sats(1),
                },
            ),
            event(
                3,
                NOW - 400,
                Notice::Locked {
                    proposal: proposal(pay),
                    amount: Some(Msat::sats(22)),
                    fee: Msat::sats(0),
                    expiry: 900,
                    own: false,
                },
            ),
            // Paid out: its forward says so, its lock settling no more.
            event(
                4,
                NOW - 300,
                Notice::Forwarded {
                    proposal: proposal(pay),
                    amount: Msat::sats(22),
                    failed: None,
                },
            ),
            event(
                5,
                NOW - 300,
                Notice::Settled {
                    proposal: proposal(pay),
                    amount: Some(Msat::sats(22)),
                    fee: Msat::sats(2),
                    branch: Settled::Pay,
                },
            ),
            event(
                6,
                NOW - 200,
                Notice::Locked {
                    proposal: proposal(plain),
                    amount: Some(Msat::sats(50)),
                    fee: Msat::sats(1),
                    expiry: 950,
                    own: false,
                },
            ),
            // Of one second, the last recorded first.
            event(
                7,
                NOW - 200,
                Notice::Settled {
                    proposal: proposal(plain),
                    amount: Some(Msat::sats(50)),
                    fee: Msat::sats(1),
                    branch: Settled::Refund,
                },
            ),
            event(
                8,
                NOW - 100,
                Notice::Alert {
                    message: "low on collateral".into(),
                },
            ),
            // Of a newer hub.
            Event {
                seq: 9,
                at: NOW - 50,
                kind: "key_rotated".into(),
                data: serde_json::json!({"kind": "key_rotated"}),
            },
        ];
        let records = Records {
            created_at: (NOW - 1_000) as i64,
            tip: Some(800),
            movements: vec![],
            totals: Totals::default(),
            locks: vec![],
            forwards: vec![ForwardRecord {
                lock: pay,
                request: "lnbc".into(),
                amount: Msat::sats(22),
                expiry: 900,
                state: "paid".into(),
                reason: None,
                created_at: NOW - 400,
                resolved_at: Some(NOW - 300),
            }],
            events,
            receipts: Some(vec![Receipt {
                amount: 40,
                msat: 41_000,
                lock: None,
                state: "canceled".into(),
                created_at: (NOW - 450) as i64,
                done_at: Some((NOW - 250) as i64),
            }]),
            deposits: Some(vec![Deposit {
                amount: 1_000,
                pays: 1_010,
                confirmed: false,
                lock: None,
                state: "open".into(),
                created_at: (NOW - 350) as i64,
                done_at: None,
            }]),
            // Given up short of the hub's signatures.
            openings: vec![Summary {
                id: [7; 32],
                phase: None,
                mock: false,
                signed: false,
                abandoned: true,
                created_at: NOW - 700,
                updated_at: NOW - 150,
                terms: None,
            }],
        };

        let table = recent(&records, NOW as i64);
        assert!(table.in_range);
        let rows: Vec<_> = table
            .rows
            .iter()
            .map(|r| (r.at.unwrap(), r.tone, texts(r).join(" | ")))
            .collect();
        let now = NOW as i64;
        assert_eq!(
            rows,
            [
                (now - 50, Tone::Muted, "hub | key rotated |  | "),
                (now - 100, Tone::Warn, "hub | alert |  | low on collateral"),
                (now - 150, Tone::Muted, "contract | given up |  | 07070707"),
                (
                    now - 200,
                    Tone::Warn,
                    "lock | refunded | 50 | fee 1 sat (2.0%) of input"
                ),
                (
                    now - 200,
                    Tone::Normal,
                    "lock | locked | 50 | awaiting its preimage, expires at block 950"
                ),
                (
                    now - 250,
                    Tone::Muted,
                    "lightning in | unpaid | 41 | invoice canceled"
                ),
                (now - 300, Tone::Good, "lightning out | paid | 22 | "),
                (now - 350, Tone::Normal, "deposit | asked | 1010 | address"),
                (
                    now - 400,
                    Tone::Normal,
                    "lightning out | locked | 22 | to pay out, expires at block 900"
                ),
                (
                    now - 450,
                    Tone::Normal,
                    "lightning in | asked | 41 | invoice"
                ),
                (now - 500, Tone::Good, "transfer | released |  | fee 1 sat"),
                (now - 600, Tone::Muted, "hub | started |  | "),
                (
                    now - 700,
                    Tone::Normal,
                    "contract | opened |  | 07070707 given up"
                ),
            ]
            .map(|(at, tone, text)| (at, tone, text.to_owned()))
        );
    }

    #[test]
    fn the_reserves_read_the_value_the_ledger_knows_in_public() {
        let at = 1_800_000_000;
        let movement = |kind, sat| Movement {
            at,
            kind,
            amount: Msat::sats(sat),
        };
        let records = Records {
            created_at: at as i64 - 1_000,
            tip: None,
            movements: vec![
                movement(MovementKind::Issued, 100),
                movement(MovementKind::Fee, 1),
                movement(MovementKind::PaidOut, 120),
            ],
            totals: Totals {
                issued: Msat::sats(100),
                fees: Msat::sats(1),
                paid_out: Msat::sats(120),
                notes_issued: 3,
                notes_retired: 1,
                ..Totals::default()
            },
            locks: vec![],
            forwards: vec![],
            events: vec![],
            receipts: None,
            deposits: None,
            openings: vec![],
        };
        let report = pages::report(
            &records,
            at as i64,
            licash_dashboard::unasked(),
            Path::new("hub"),
        );
        let titles: Vec<_> = report.pages.iter().map(|p| p.title.as_str()).collect();
        assert!(titles.contains(&"Reserves") && !titles.contains(&"Privacy"));
        let reserves = report.pages.iter().find(|p| p.title == "Reserves");
        let shown = format!("{:?}", reserves.unwrap().rows);
        // 21 sat left beyond all issued, 2 notes outstanding.
        assert!(
            shown.contains("Excess") && shown.contains("21000"),
            "{shown}"
        );
        assert!(shown.contains("Some(2)"), "{shown}");
    }

    #[test]
    fn recent_events_are_the_latest_only() {
        let events = (1..=RECENT as u64 + 5)
            .map(|seq| {
                let message = format!("alert {seq}");
                event(seq, 1_000 + seq, Notice::Alert { message })
            })
            .collect();
        let records = Records {
            created_at: 0,
            tip: None,
            movements: vec![],
            totals: Totals::default(),
            locks: vec![],
            forwards: vec![],
            events,
            receipts: None,
            deposits: None,
            openings: vec![],
        };
        let table = recent(&records, 2_000);
        assert_eq!(table.rows.len(), RECENT);
        assert_eq!(table.rows[0].at, Some(1_000 + RECENT as i64 + 5));
        assert_eq!(table.rows[RECENT - 1].at, Some(1_006));
    }
}
