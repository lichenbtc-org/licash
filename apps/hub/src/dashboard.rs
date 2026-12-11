//! The hub's dashboard (`licash-hub dashboard`): what its files in its
//! data directory recorded, read only, beside the running hub or without
//! it, into a [`Report`] for its operator. History comes from the records
//! themselves: the ledger's movements of public value and events, and the
//! openings. Nothing is written anywhere.

mod pages;

use std::path::Path;

use anyhow::{Context as _, Result};
use licash::amount::Msat;
use licash_contracts::hub::Summary;
use licash_dashboard::{Probe, Report, Series, Unit};
use licash_hub::{Event, Ledger, LockRecord, Movement, MovementKind, Notice, Settled, Totals};

/// The kinds of payment, as the dashboard labels them.
const TRANSFER: &str = "transfers";
const LOCK: &str = "locks";
const CONTRACT: &str = "contracts";

/// The most events the overview lists.
const RECENT: usize = 100;

/// Everything the hub's files say, read at one moment each.
struct Records {
    created_at: i64,
    tip: Option<u32>,
    /// What the ledger knows of value, in public: its notes' amounts are
    /// hidden from it.
    movements: Vec<Movement>,
    totals: Totals,
    locks: Vec<LockRecord>,
    events: Vec<Event>,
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
        events,
        openings: licash_contracts::hub::openings(data).context("read the openings")?,
    })
}

/// `amount` as the dashboard counts millisatoshis.
fn msat(amount: Msat) -> i64 {
    i64::try_from(amount.msat()).unwrap_or(i64::MAX)
}

/// `sat` as the dashboard counts millisatoshis.
fn of_sat(sat: u64) -> i64 {
    msat(Msat::from_sat(sat).unwrap_or(Msat::MAX))
}

/// The series of what the hub's records say happened, of millisatoshis.
fn flows(r: &Records) -> Vec<Series> {
    let mut volume = Series::flow("volume", "Volume", Unit::Msat);
    let mut fees = Series::flow("fees", "Fees", Unit::Msat);
    let mut failures = Series::flow("failures", "Failed payments", Unit::Msat);
    let mut openings = Series::flow("openings", "Openings", Unit::Count);
    for kind in [TRANSFER, LOCK] {
        volume.label(kind);
        fees.label(kind);
    }
    for e in &r.events {
        let at = e.at as i64;
        match e.notice() {
            Some(Notice::Released { fee, .. }) => {
                // What moved is hidden from the hub: counted, not summed.
                volume.add(at, TRANSFER, 0);
                fees.add(at, TRANSFER, msat(fee));
            }
            Some(Notice::Settled {
                amount,
                fee,
                branch,
                ..
            }) => {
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
    vec![volume, fees, failures, openings]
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
            events,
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
                    now - 300,
                    Tone::Good,
                    "lock | settled | 22 | fee 2 sat (9.1%) of input"
                ),
                (
                    now - 400,
                    Tone::Normal,
                    "lock | locked | 22 | awaiting its preimage, expires at block 900"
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
            events: vec![],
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
            events,
            openings: vec![],
        };
        let table = recent(&records, 2_000);
        assert_eq!(table.rows.len(), RECENT);
        assert_eq!(table.rows[0].at, Some(1_000 + RECENT as i64 + 5));
        assert_eq!(table.rows[RECENT - 1].at, Some(1_006));
    }
}
