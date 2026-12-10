//! How the wallet says amounts, fees and times to a person: amounts
//! grouped and in sat, fees as a percentage, times in local time. JSON
//! keeps the raw numbers.

use licash_wallet::Msat;

/// Human output must not execute control sequences supplied by a peer,
/// nor reorder or hide what it shows: bidirectional overrides and
/// isolates, and characters of no width, are shown escaped as controls
/// are. Preserve the layout's newlines and tabs, and ordinary Unicode text.
pub fn terminal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if (c.is_control() && c != '\n' && c != '\t') || unseen(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `c` changes the order text shows in, or shows as nothing.
fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// The text tracing formatter writes UTF-8 chunks. Keep warnings visible
/// without allowing peer-supplied fields to execute terminal controls.
pub struct TerminalWriter<W>(pub W);

impl<W: std::io::Write> std::io::Write for TerminalWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let text = std::str::from_utf8(bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        self.0.write_all(terminal(text).as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod terminal_tests {
    #[test]
    fn peer_controls_are_literal_but_unicode_and_layout_survive() {
        assert_eq!(super::terminal("José\n\tpaid"), "José\n\tpaid");
        assert_eq!(
            super::terminal("\u{1b}[2J\r\u{7}\u{9b}"),
            "\\u{1b}[2J\\r\\u{7}\\u{9b}"
        );
    }

    #[test]
    fn text_reordered_or_unseen_is_shown_escaped() {
        assert_eq!(
            super::terminal("pay \u{202e}tas 0001\u{202c} to a\u{200b}b\u{2067}c\u{feff}"),
            "pay \\u{202e}tas 0001\\u{202c} to a\\u{200b}b\\u{2067}c\\u{feff}"
        );
        assert_eq!(
            super::terminal("שלום مرحبا 1 000 sat"),
            "שלום مرحبا 1 000 sat"
        );
    }

    #[test]
    fn diagnostic_text_is_escaped_without_suppressing_warnings() {
        use std::io::Write;
        let mut writer = super::TerminalWriter(Vec::new());
        writer
            .write_all("WARN José: \u{1b}[2J\u{9b}clear\n".as_bytes())
            .unwrap();
        writer.flush().unwrap();
        assert_eq!(
            String::from_utf8(writer.0).unwrap(),
            "WARN José: \\u{1b}[2J\\u{9b}clear\n"
        );
    }

    #[test]
    fn tracing_display_fields_pass_through_the_terminal_writer() {
        use std::io::{Read, Seek, SeekFrom};

        let mut file = tempfile::tempfile().unwrap();
        let output = file.try_clone().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_target(false)
            .with_writer(move || super::TerminalWriter(output.try_clone().unwrap()))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let reason = "José: \u{1b}[2J\u{9b}clear";
            tracing::warn!(%reason, "payment needs attention");
        });
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert!(text.contains("WARN"), "{text:?}");
        assert!(text.contains("payment needs attention"), "{text:?}");
        assert!(text.contains("José: \\u{1b}[2J\\u{9b}clear"), "{text:?}");
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{9b}'),
            "{text:?}"
        );
    }
}

/// `12,345`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// An amount the wallet says: whole satoshis as a `u64` (on chain), or
/// ecash's [`Msat`], of millisatoshis.
pub trait Amount: Copy {
    fn in_msat(self) -> u128;
}

impl Amount for u64 {
    fn in_msat(self) -> u128 {
        u128::from(self) * 1_000
    }
}

impl Amount for Msat {
    fn in_msat(self) -> u128 {
        u128::from(self.msat())
    }
}

/// Grouped satoshis, and the millisatoshis below one as up to three
/// decimals: `12,345`, `1,000.5`.
fn number(amount: impl Amount) -> String {
    let msat = amount.in_msat();
    let whole = grouped(u64::try_from(msat / 1_000).unwrap_or(u64::MAX));
    match msat % 1_000 {
        0 => whole,
        rest => format!("{whole}.{}", format!("{rest:03}").trim_end_matches('0')),
    }
}

/// `12,345 sat`, `0.5 sat`.
pub fn sat(amount: impl Amount) -> String {
    format!("{} sat", number(amount))
}

/// An amount in JSON, in sat as it always was: an integer if whole,
/// else with the millisatoshis as up to three decimals (`0.5`).
pub fn json_sat(amount: Msat) -> serde_json::Value {
    match amount.is_whole_sat() {
        true => amount.sat_floor().into(),
        // Exact to the msat in any amount below 2^53 msat.
        false => (amount.msat() as f64 / 1_000.0).into(),
    }
}

/// An amount as an argument takes it: satoshis with up to three
/// decimals, ungrouped, no unit: `1500.25`.
pub fn arg(amount: Msat) -> String {
    let text = amount.to_string();
    text.trim_end_matches(" sat").to_owned()
}

/// An amount and its fee, with what the fee is of it: `10,000 + 12 sat
/// (0.12%)`.
pub fn plus<A: Amount>(amount: A, fee: A) -> String {
    match share(fee, amount) {
        Some(share) => format!("{} + {} ({share})", number(amount), sat(fee)),
        None => format!("{} + {}", number(amount), sat(fee)),
    }
}

/// A cost and its share of the payment, without suggesting it was received.
pub fn fee_of<A: Amount>(fee: A, amount: A) -> String {
    if fee.in_msat() == 0 {
        return "None".into();
    }
    match share(fee, amount) {
        Some(share) => format!("{} ({share})", sat(fee)),
        None => sat(fee),
    }
}

/// What `fee` is of `of`, to two significant digits: `0.24%`, `1.2%`,
/// `12%`, and as [`percent`] says a rate below 0.01%: `3 ppm`, `<1 ppm`.
/// Nothing for no fee, or a fee of nothing.
pub fn share<A: Amount>(fee: A, of: A) -> Option<String> {
    let (fee, of) = (fee.in_msat(), of.in_msat());
    if fee == 0 || of == 0 {
        return None;
    }
    let at = |scale: u128| u64::try_from((fee * scale + of / 2) / of).unwrap_or(u64::MAX);
    Some(match at(10_000) {
        _ if at(1_000_000) == 0 => "<1 ppm".into(),
        _ if at(1_000_000) < 100 => format!("{} ppm", at(1_000_000)),
        h if h < 100 => format!("0.{h:02}%"),
        _ => match at(1_000) {
            t if t < 100 && t % 10 > 0 => format!("{}.{}%", t / 10, t % 10),
            t if t < 100 => format!("{}%", t / 10),
            _ => format!("{}%", grouped(at(100))),
        },
    })
}

/// What a hub or provider takes: `1,000 to 4,000 sat`.
pub fn between<A: Amount>(min: A, max: A) -> String {
    format!("{} to {}", number(min), sat(max))
}

/// A fee of `base` and `ppm` parts per million of what it moves:
/// `1 sat + 0.01%`, either part alone if the other is nothing.
pub fn fee(base: Msat, ppm: u64) -> String {
    match (base.is_zero(), ppm) {
        (true, 0) => "free".into(),
        (false, 0) => sat(base),
        (true, ppm) => percent(ppm),
        (false, ppm) => format!("{} + {}", sat(base), percent(ppm)),
    }
}

/// The ways in and out of a hub as swap providers advertise them, for the
/// amount they were counted for: `in 3 providers up to 500,000 sat from 120
/// sat (0.12%)  out 2 providers up to 200,000 sat from 300 sat (0.3%)`.
pub fn ways(ways: &licash_wallet::HubWays) -> String {
    format!(
        "{}  {}",
        way("in", &ways.into, ways.amount),
        way("out", &ways.out, ways.amount)
    )
}

fn way(direction: &str, way: &licash_wallet::Way, amount: Msat) -> String {
    let providers = |n| format!("{n} provider{}", if n == 1 { "" } else { "s" });
    match (way.providers, way.most, way.fee) {
        (n, Some(most), Some(fee)) if n > 0 => {
            let cost = match fee.is_zero() {
                true => "free".to_owned(),
                false => fee_of(fee, amount),
            };
            format!(
                "{direction} {} up to {} from {cost}",
                providers(n),
                sat(most)
            )
        }
        (_, Some(most), _) => format!(
            "no way {direction} for {}, up to {}",
            sat(amount),
            sat(most)
        ),
        _ => format!("no way {direction} now"),
    }
}

/// What swap providers said of a hub's keysets before it was added: how
/// many keep those it showed this wallet, and how many say otherwise on
/// their own word. Nothing if none answered.
pub fn witnessed(w: &licash_wallet::Witnessed) -> Option<String> {
    if w.is_empty() {
        return None;
    }
    let confirmed = match w.confirmed.len() {
        0 => "no swap provider confirmed its keyset".to_owned(),
        1 => "its keyset confirmed by 1 swap provider".to_owned(),
        n => format!("its keyset confirmed by {n} swap providers"),
    };
    Some(match w.unproven.len() {
        0 => confirmed,
        n => format!("{confirmed}; {n} named another without the hub's proof, ignored"),
    })
}

/// What a hub charges a payment: [`fee`] on what it moves and, if it
/// charges for the notes made, that for each: `1 sat + 0.01% + 0.1 sat a
/// note`.
pub fn payment_fee(fees: &licash_api::Fees) -> String {
    let on_value = fee(fees.spend.base, fees.spend.ppm);
    if fees.output_msat.is_zero() {
        return on_value;
    }
    let a_note = format!("{} a note", sat(fees.output_msat));
    match (fees.spend.base.is_zero(), fees.spend.ppm) {
        (true, 0) => a_note,
        _ => format!("{on_value} + {a_note}"),
    }
}

/// All a hub charges: [`payment_fee`], and its [`fee`] in each branch of
/// a lock.
pub fn fees(fees: &licash_api::Fees) -> String {
    format!(
        "{} a payment, {} a lock, {} a refund",
        payment_fee(fees),
        fee(fees.lock.base, fees.lock.ppm),
        fee(fees.refund.base, fees.refund.ppm)
    )
}

/// Parts per million as a percentage: `0.01%`, `1%`, `2.5%`; as ppm where
/// a percent cannot be read, below 0.01%: `3 ppm`.
pub fn percent(ppm: u64) -> String {
    let (whole, rest) = (ppm / 10_000, ppm % 10_000);
    match rest {
        _ if (1..100).contains(&ppm) => format!("{ppm} ppm"),
        0 => format!("{}%", grouped(whole)),
        _ => format!(
            "{}.{}%",
            grouped(whole),
            format!("{rest:04}").trim_end_matches('0')
        ),
    }
}

/// Unix seconds in the system timezone: `2026-11-15 13:00`.
pub fn when(at: i64) -> String {
    in_zone(at, jiff::tz::TimeZone::system())
}

fn in_zone(at: i64, zone: jiff::tz::TimeZone) -> String {
    match jiff::Timestamp::from_second(at) {
        Ok(at) => at
            .to_zoned_datetime(zone)
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => format!("{at} Unix seconds"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_grouped_and_in_sat() {
        assert_eq!(sat(0), "0 sat");
        assert_eq!(sat(999), "999 sat");
        assert_eq!(sat(1_000), "1,000 sat");
        assert_eq!(sat(1_234_567), "1,234,567 sat");
        assert_eq!(plus(10_000, 12), "10,000 + 12 sat (0.12%)");
        assert_eq!(plus(22, 0), "22 + 0 sat");
        assert_eq!(between(1_000, 4_000), "1,000 to 4,000 sat");
    }

    #[test]
    fn the_ways_in_and_out_of_a_hub_say_providers_limits_and_fees() {
        use licash_wallet::{HubWays, Rails, Way};
        let sats = Msat::sats;
        let ways_of = |into, out| HubWays {
            amount: sats(100_000),
            into,
            out,
            into_by: Rails::default(),
            out_by: Rails::default(),
        };
        let way = |providers: u32, most: u64, fee: Option<u64>| Way {
            providers,
            most: Some(sats(most)),
            fee: fee.map(sats),
        };
        let both = ways_of(way(3, 500_000, Some(120)), way(1, 200_000, Some(0)));
        assert_eq!(
            ways(&both),
            "in 3 providers up to 500,000 sat from 120 sat (0.12%)  \
             out 1 provider up to 200,000 sat from free"
        );
        let none = ways_of(Way::default(), way(0, 50_000, None));
        assert_eq!(
            ways(&none),
            "no way in now  no way out for 100,000 sat, up to 50,000 sat"
        );
    }

    #[test]
    fn millisatoshis_are_decimals_of_a_sat() {
        let msat = Msat::from_msat;
        assert_eq!(sat(msat(500)), "0.5 sat");
        assert_eq!(sat(msat(1_234_567_001)), "1,234,567.001 sat");
        assert_eq!(sat(Msat::sats(2_000)), "2,000 sat");
        assert_eq!(
            plus(msat(10_000_000), msat(12_500)),
            "10,000 + 12.5 sat (0.13%)"
        );
        assert_eq!(fee_of(msat(1), msat(1_000)), "0.001 sat (0.10%)");
        assert_eq!(fee_of(Msat::ZERO, msat(1_000)), "None");
        assert_eq!(between(msat(100), Msat::sats(4)), "0.1 to 4 sat");
        assert_eq!(arg(msat(1_500_250)), "1500.25");
        assert_eq!(json_sat(msat(1_500_000)), serde_json::json!(1500));
        assert_eq!(json_sat(msat(1_500_250)).to_string(), "1500.25");
        assert_eq!(json_sat(msat(1)).to_string(), "0.001");
        assert_eq!(arg(msat(1_500_250)).parse(), Ok(msat(1_500_250)));
    }

    #[test]
    fn a_fee_reads_as_a_share_of_what_it_is_on() {
        assert_eq!(fee_of(0, 42), "None");
        assert_eq!(fee_of(1, 42), "1 sat (2.4%)");
        assert_eq!(fee_of(5, 0), "5 sat");
        assert_eq!(share(0, 100), None);
        assert_eq!(share(5, 0), None);
        // Below 0.01% a share is ppm, as every rate is.
        assert_eq!(share(1, 1_000_000), Some("1 ppm".into()));
        assert_eq!(share(99, 1_000_000), Some("99 ppm".into()));
        assert_eq!(share(100, 1_000_000), Some("0.01%".into()));
        assert_eq!(share(1, 10_000_000), Some("<1 ppm".into()));
        assert_eq!(share(24, 10_000), Some("0.24%".into()));
        assert_eq!(share(1, 100), Some("1%".into()));
        assert_eq!(share(1, 20), Some("5%".into()));
        assert_eq!(share(12, 1_000), Some("1.2%".into()));
        assert_eq!(share(999, 10_000), Some("10%".into()));
        assert_eq!(share(1, 8), Some("13%".into()));
        assert_eq!(share(30, 1), Some("3,000%".into()));
    }

    #[test]
    fn fees_are_sat_and_a_percentage() {
        assert_eq!(fee(Msat::ZERO, 0), "free");
        assert_eq!(fee(Msat::sats(1), 0), "1 sat");
        assert_eq!(fee(Msat::ZERO, 100), "0.01%");
        assert_eq!(fee(Msat::sats(1), 10_000), "1 sat + 1%");
        assert_eq!(fee(Msat::from_msat(100), 100), "0.1 sat + 0.01%");
        let fees = |base, ppm, output_msat| licash_api::Fees {
            spend: licash_api::Fee {
                base: Msat::sats(base),
                ppm,
            },
            output_msat: Msat::from_msat(output_msat),
            ..Default::default()
        };
        assert_eq!(payment_fee(&fees(0, 0, 0)), "free");
        assert_eq!(payment_fee(&fees(1, 100, 0)), "1 sat + 0.01%");
        assert_eq!(
            payment_fee(&fees(1, 100, 100)),
            "1 sat + 0.01% + 0.1 sat a note"
        );
        assert_eq!(payment_fee(&fees(0, 0, 2_000)), "2 sat a note");
        assert_eq!(payment_fee(&fees(0, 0, 1_250)), "1.25 sat a note");
        let all = licash_api::Fees {
            lock: licash_api::Fee {
                base: Msat::sats(2),
                ppm: 0,
            },
            ..fees(1, 100, 100)
        };
        assert_eq!(
            super::fees(&all),
            "1 sat + 0.01% + 0.1 sat a note a payment, 2 sat a lock, free a refund"
        );
        assert_eq!(percent(25_000), "2.5%");
        assert_eq!(percent(1), "1 ppm");
        assert_eq!(percent(99), "99 ppm");
        assert_eq!(percent(100), "0.01%");
    }

    #[test]
    fn times_are_utc_dates() {
        let when = |at| in_zone(at, jiff::tz::TimeZone::UTC);
        assert_eq!(when(0), "1970-01-01 00:00");
        // 2026-11-15T13:05:00Z
        assert_eq!(when(1_794_700_800 + 13 * 3600 + 300), "2026-11-15 13:05");
        assert_eq!(when(951_782_400), "2000-02-29 00:00");
        assert_eq!(when(-1), "1969-12-31 23:59");
    }

    #[test]
    fn local_times_follow_daylight_saving() {
        let zone = jiff::tz::TimeZone::get("Europe/Madrid").unwrap();
        assert_eq!(in_zone(1_775_178_000, zone.clone()), "2026-04-03 03:00");
        assert_eq!(in_zone(1_768_014_000, zone), "2026-01-10 04:00");
    }
}
