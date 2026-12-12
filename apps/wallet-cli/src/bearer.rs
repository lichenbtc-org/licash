//! `licash-wallet bearer` and the taking of bearer notes by `receive`: money
//! as text, which whoever holds may take, made here, listed, shown again,
//! recovered, or taken from what someone handed over.

use std::{
    io::{IsTerminal, Write},
    time::Duration,
};

use anyhow::{bail, Context};
use licash_nostr::{
    mailbox::{fetch_drop, send_drop, DROP_KEPT},
    Route,
};
use licash_transport::Http;
use licash_wallet::{
    bearer_drop::drop_mailbox_secret, frames::FRAME_MS, in_lane, Bearer, BearerDrop, BearerNote,
    BearerRead, BearerReader, BearerState, Error, Lane, Msat, Taken, Wallet,
};
use serde_json::json;

use crate::{qr, say, show};

/// How a bearer note's text is handed over.
#[derive(clap::Args)]
pub struct Handover {
    /// Also draw it as a QR code on a terminal: one code if it fits, else
    /// the parts of an animated one, until Enter or Ctrl-C.
    #[arg(long)]
    qr: bool,
    /// Print the parts of its animated QR code, one a line (the one static
    /// code's text if it fits), instead of the text: for other tools.
    #[arg(long, conflicts_with = "qr")]
    frames: bool,
}

#[derive(clap::Subcommand)]
pub enum BearerCommand {
    /// Make a bearer note: money as text, to hand over.
    ///
    /// Pays AMOUNT to a throwaway address at a hub and prints only the text
    /// of the note on stdout, so that `licash-wallet bearer make 1000 |
    /// messenger` works; what it is goes to stderr. Anyone holding the text
    /// can take the money (`receive`), so hand it over as you would cash. It
    /// has no expiry and no cap: until someone takes it, `bearer recover`
    /// takes it back.
    Make {
        /// In satoshis.
        amount: Msat,
        /// The hub to make it at [default: the only hub trusted].
        #[arg(long)]
        hub: Option<String>,
        #[command(flatten)]
        handover: Handover,
    },
    /// The bearer notes made and taken, newest first.
    List {
        /// Ask the hubs first whether the notes made were taken.
        #[arg(long)]
        check: bool,
    },
    /// Print the text of a bearer note made, still waiting, again.
    Show {
        /// Its ID, or its first characters if they are enough.
        id: String,
        #[command(flatten)]
        handover: Handover,
    },
    /// Leave a bearer note made, encrypted, on its hub's mailbox relays.
    ///
    /// Prints a short code on stdout alone, which a small static QR code
    /// holds: `receive` takes the note from the relays with it, which never
    /// see the note. Each call uploads it again, for the same code. The
    /// relays keep it for about two weeks; whoever has the code can take
    /// the money until then, and the note's own text, QR code or NFC tag
    /// works without any relay.
    Drop {
        /// Its ID, or its first characters if they are enough.
        id: String,
        /// Also draw the code as a QR code, on a terminal.
        #[arg(long)]
        qr: bool,
    },
    /// Take back a bearer note made, if no one has taken it.
    Recover {
        /// Its ID, or its first characters if they are enough.
        id: String,
    },
}

pub async fn run(
    wallet: &Wallet<Http>,
    route: &Route,
    command: BearerCommand,
    json: bool,
) -> anyhow::Result<()> {
    match command {
        BearerCommand::Make {
            amount,
            hub,
            handover,
        } => {
            let url = match hub {
                Some(url) => url,
                None => crate::only_hub(wallet)?,
            };
            let before = held(wallet)?;
            let made = in_lane(Lane::Operation, wallet.make_bearer(&url, amount)).await?;
            let fee = before
                .checked_sub(held(wallet)?)
                .and_then(|spent| spent.checked_sub(amount));
            hand_over(&made, fee, &handover, json).await
        }
        BearerCommand::List { check } => {
            let bearers = match check {
                true => in_lane(Lane::Operation, wallet.check_bearers()).await?,
                false => wallet.bearers()?,
            };
            let now = now();
            let rows = bearers.iter().map(row_json);
            let lines: Vec<String> = bearers.iter().map(|b| line(b, now)).collect();
            let lines = match lines.is_empty() {
                true => "no bearer notes: `licash-wallet bearer make AMOUNT` makes one".into(),
                false => lines.join("\n"),
            };
            show(json, json!({ "bearers": rows.collect::<Vec<_>>() }), lines);
            Ok(())
        }
        BearerCommand::Show { id, handover } => {
            let id = resolve(&wallet.bearers()?, &id)?;
            let found = wallet.bearers()?.into_iter().find(|b| b.id == id);
            let Some(bearer) = found.filter(|b| b.made && b.text.is_some()) else {
                bail!("bearer note {id}: no text to show, it is not waiting any more");
            };
            hand_over(&bearer, None, &handover, json).await
        }
        BearerCommand::Drop { id, qr } => {
            let id = resolve(&wallet.bearers()?, &id)?;
            drop_off(wallet, route, &id, qr, json).await
        }
        BearerCommand::Recover { id } => {
            let id = resolve(&wallet.bearers()?, &id)?;
            let taken = in_lane(Lane::Operation, wallet.recover_bearer(&id)).await;
            let taken = match taken {
                Err(Error::BearerClaimed) => {
                    bail!("bearer note {id} is taken already: nothing is left to take back")
                }
                taken => taken?,
            };
            took(wallet, taken, json).await;
            Ok(())
        }
    }
}

/// Leave the bearer note `id` (in full) on the mailbox relays of its hub and
/// print the code that finds it: on stdout alone, or an object with `--json`.
async fn drop_off(
    wallet: &Wallet<Http>,
    route: &Route,
    id: &str,
    qr: bool,
    json: bool,
) -> anyhow::Result<()> {
    let note = wallet.bearer_to_drop(id)?;
    let hub = wallet.hub_info(&note.url()).await?;
    let relays = hub.mailbox_relays(wallet.network());
    if relays.is_empty() {
        bail!("bearer note {id}: its hub names no mailbox relay to leave it on");
    }
    let secret = drop_mailbox_secret(&note);
    let took = send_drop(&secret, &note.to_string(), &relays, route).await?;
    let code = BearerDrop::new(&note, &took)?;
    let text = code.to_string();
    let until = now().saturating_add_unsigned(DROP_KEPT.as_secs());
    if json {
        let object = json!({
            "id": id, "code": text, "relays": code.relays(), "expires_at": until,
        });
        crate::show(true, object, String::new());
        return Ok(());
    }
    eprintln!(
        "{}",
        licash_api::text::terminal(&format!(
            "bearer note {id} left on {}, kept until about {}\nanyone holding this code can \
             take the money while the note waits; `licash-wallet bearer recover {id}` takes it \
             back until someone does. The note's own text still works without the relays.",
            code.relays().join(", "),
            say::when(until)
        ))
    );
    crate::show_qr(qr, &text.to_ascii_uppercase());
    println!("{text}");
    Ok(())
}

/// Take the bearer note a drop `code` leads to, from the relays it names,
/// into this wallet, trusting its hub if `trust` and it is not trusted yet.
pub async fn take_drop(
    wallet: &Wallet<Http>,
    route: &Route,
    code: &BearerDrop,
    trust: bool,
    json: bool,
) -> anyhow::Result<()> {
    code.check(wallet.network())?;
    let contents = fetch_drop(&code.mailbox_secret(), code.relays(), route).await?;
    let note = code.open(&contents).map_err(|_| {
        anyhow::anyhow!(
            "the relays hold no bearer note for this code: it may have expired, two weeks \
             after it was left"
        )
    })?;
    take(wallet, note, trust, json).await
}

/// Take the bearer note `note` handed over, into this wallet, trusting its
/// hub if `trust` and it is not trusted yet.
pub async fn take(
    wallet: &Wallet<Http>,
    note: BearerNote,
    trust: bool,
    json: bool,
) -> anyhow::Result<()> {
    let taken = match in_lane(Lane::Operation, wallet.take_bearer(&note)).await {
        Err(Error::UnknownHub(hub)) if trust => {
            wallet.add_hub(&hub).await?;
            in_lane(Lane::Operation, wallet.take_bearer(&note)).await?
        }
        Err(e @ Error::UnknownHub(_)) => bail!("{e}, or receive with --trust"),
        Err(Error::BearerClaimed) => {
            bail!("this bearer note is taken already: nothing is left to take")
        }
        taken => taken?,
    };
    took(wallet, taken, json).await;
    Ok(())
}

/// Refresh what `taken` brought, and say what came: the note's `amount`, the
/// `fee` taking it cost, and the `net` that reached the wallet.
async fn took(wallet: &Wallet<Http>, taken: Taken, json: bool) {
    let refreshed = crate::refresh(wallet).await;
    let (bearer, received, fee) = (&taken.bearer, &taken.received, taken.fee());
    show(
        json,
        json!({
            "id": bearer.id, "hub": received.hub, "amount": say::json_sat(bearer.amount),
            "fee": say::json_sat(fee), "net": say::json_sat(received.amount),
            "recovered": bearer.made, "refreshed": refreshed,
        }),
        took_line(bearer, fee),
    );
}

/// `received a bearer note of 20 sat (1 sat in fees)`.
fn took_line(bearer: &Bearer, fee: Msat) -> String {
    let verb = match bearer.made {
        true => "recovered",
        false => "received",
    };
    let note = format!("{verb} a bearer note of {}", say::sat(bearer.amount));
    match fee {
        Msat::ZERO => note,
        fee => format!("{note} ({} in fees)", say::sat(fee)),
    }
}

/// What the wallet holds, available or pending.
fn held(wallet: &Wallet<Http>) -> anyhow::Result<Msat> {
    Ok(wallet
        .balance()?
        .iter()
        .map(|b| b.available + b.pending)
        .sum())
}

/// The text of `bearer` on stdout alone (its parts, one a line, with
/// `--frames`), or an object with `--json`; what it is on stderr.
async fn hand_over(
    bearer: &Bearer,
    fee: Option<Msat>,
    how: &Handover,
    json: bool,
) -> anyhow::Result<()> {
    let text = bearer
        .text
        .as_deref()
        .context("a bearer note with no text")?;
    let frames = text.parse::<BearerNote>()?.qr_frames()?;
    if json {
        let mut object = json!({
            "id": bearer.id, "text": text, "hub": bearer.url,
            "amount": say::json_sat(bearer.amount), "state": bearer.state.name(),
            "fee": fee.map(say::json_sat),
        });
        if how.frames {
            object["frames"] = json!(frames);
        }
        crate::show(true, object, String::new());
        return Ok(());
    }
    eprintln!("{}", licash_api::text::terminal(&summary(bearer, fee)));
    if how.qr && std::io::stdout().is_terminal() {
        match frames.as_slice() {
            [one] => crate::show_qr(true, one),
            _ => animate(&frames).await?,
        }
    }
    match how.frames {
        true => println!("{}", frames.join("\n")),
        false => println!("{text}"),
    }
    Ok(())
}

/// What a person handing a note over should know.
fn summary(bearer: &Bearer, fee: Option<Msat>) -> String {
    let fee = match fee {
        Some(fee) => format!(", fee {}", say::sat(fee)),
        None => String::new(),
    };
    format!(
        "bearer note {}: {}{fee}\nanyone holding its text can take the money; `licash-wallet \
         bearer recover {}` takes it back until someone does. It never expires.",
        bearer.id,
        say::sat(bearer.amount),
        bearer.id
    )
}

/// Draw `frames` one after the other in place, [`FRAME_MS`] each, until
/// Enter or Ctrl-C; then leave the terminal as it was.
async fn animate(frames: &[String]) -> anyhow::Result<()> {
    if !std::io::stdin().is_terminal() {
        eprintln!("warning: no animated QR code without a terminal to stop it on: see --frames");
        return Ok(());
    }
    let drawings = frames
        .iter()
        .map(|frame| qr::draw(frame))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    // Detached: a read nobody answers does not hold the process.
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_line(&mut String::new());
        let _ = stop.send(());
    });
    eprintln!("animated QR code: Enter or Ctrl-C when scanned");
    let interrupt = tokio::signal::ctrl_c();
    let mut interrupt = std::pin::pin!(interrupt);
    let mut shown = 0;
    for drawing in drawings.iter().cycle() {
        let mut out = std::io::stdout().lock();
        write!(out, "{}", redraw(shown, drawing))?;
        out.flush()?;
        shown = drawing.lines().count();
        let pause = tokio::time::sleep(Duration::from_millis(FRAME_MS.into()));
        tokio::select! {
            _ = &mut stopped => break,
            _ = &mut interrupt => break,
            () = pause => {}
        }
    }
    let mut out = std::io::stdout().lock();
    write!(out, "{}", redraw(shown, ""))?;
    out.flush()?;
    Ok(())
}

/// What draws `drawing` over the `shown` lines drawn before, and clears
/// what is left below it.
fn redraw(shown: usize, drawing: &str) -> String {
    let up = match shown {
        0 => String::new(),
        n => format!("\x1b[{n}A"),
    };
    format!("{up}{drawing}\x1b[J")
}

/// The full ID of the one bearer note `given` starts, else `given` as is:
/// the wallet says if it is none.
fn resolve(bearers: &[Bearer], given: &str) -> anyhow::Result<String> {
    let given = given.trim().to_ascii_lowercase();
    let mut found = bearers.iter().filter(|b| b.id.starts_with(&given));
    match (found.next(), found.next()) {
        (Some(only), None) => Ok(only.id.clone()),
        (Some(_), Some(_)) => bail!("{given} starts more than one bearer note's ID: more of it"),
        (None, _) => Ok(given),
    }
}

/// How a bearer note stands, in words.
fn state_words(bearer: &Bearer) -> &'static str {
    match (bearer.state, bearer.made) {
        (BearerState::Making, _) => "making",
        (BearerState::Pending, _) => "waiting",
        (BearerState::Taking, _) => "taking",
        (BearerState::Taken, true) => "taken back",
        (BearerState::Taken, false) => "received",
        (BearerState::Claimed, _) => "claimed by someone",
        (BearerState::Failed, _) => "failed",
        _ => "unknown",
    }
}

/// The host of a hub's URL: `hub.example` of `https://hub.example:8080/x`.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    rest.rsplit_once('@').map_or(rest, |(_, host)| host)
}

/// `5 minutes ago`, `3 days ago`.
fn age(seconds: i64) -> String {
    let (n, unit) = match seconds {
        ..60 => return "just now".into(),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn line(bearer: &Bearer, now: i64) -> String {
    let kind = if bearer.made { "made" } else { "taken" };
    let why = match (&bearer.reason, bearer.state) {
        (Some(reason), BearerState::Failed) => format!(" ({})", licash_api::text::terminal(reason)),
        _ => String::new(),
    };
    format!(
        "{}  {kind}  {}{why}  {}  {}  {}",
        say::sat(bearer.amount),
        state_words(bearer),
        host(&bearer.url),
        age(now.saturating_sub(bearer.created_at)),
        bearer.id
    )
}

/// A bearer note as JSON: never its text, which is money.
fn row_json(bearer: &Bearer) -> serde_json::Value {
    json!({
        "id": bearer.id, "made": bearer.made, "hub": bearer.url,
        "amount": say::json_sat(bearer.amount), "state": bearer.state.name(),
        "created_at": bearer.created_at, "checked_at": bearer.checked_at,
        "settled_at": bearer.settled_at, "reason": bearer.reason,
    })
}

/// A line of what `resume` did to `bearer`.
pub fn resumed_line(bearer: &Bearer) -> String {
    format!(
        "bearer note {} ({}): {}",
        bearer.id,
        say::sat(bearer.amount),
        state_words(bearer)
    )
}

pub fn resumed_json(bearer: &Bearer) -> serde_json::Value {
    row_json(bearer)
}

/// The bearer note in what was handed over to `receive`: its text, or the
/// parts of its animated QR code, one a line, in any order.
pub fn note_from(text: &str) -> anyhow::Result<BearerNote> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if let [only] = lines[..] {
        return Ok(only.parse()?);
    }
    let mut reader = BearerReader::new();
    let mut percent = 0;
    for line in &lines {
        match reader.read(line) {
            BearerRead::Complete(note) => return Ok(note),
            BearerRead::Progress { percent: p } => percent = p,
            BearerRead::Invalid(e) => return Err(e.into()),
            BearerRead::NotAFrame => bail!(
                "not a part of a bearer note: {}",
                licash_api::text::terminal(line)
            ),
        }
    }
    match lines.is_empty() {
        true => bail!("nothing to read"),
        false => bail!("the parts of a bearer note are not all here: {percent}% of it read"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bearer(made: bool, state: BearerState) -> Bearer {
        Bearer {
            id: "ab".repeat(32),
            made,
            url: "https://hub.example:8080/api".into(),
            amount: Msat::sats(1_000),
            state,
            text: None,
            created_at: 1_000,
            checked_at: None,
            settled_at: None,
            reason: None,
            paid: None,
            swept: None,
        }
    }

    #[test]
    fn states_are_told_in_words() {
        let said = |made, state| state_words(&bearer(made, state));
        assert_eq!(said(true, BearerState::Pending), "waiting");
        assert_eq!(said(true, BearerState::Claimed), "claimed by someone");
        assert_eq!(said(true, BearerState::Taken), "taken back");
        assert_eq!(said(false, BearerState::Taken), "received");
        assert_eq!(said(true, BearerState::Failed), "failed");
        assert_eq!(said(true, BearerState::Making), "making");
        assert_eq!(said(false, BearerState::Taking), "taking");
    }

    #[test]
    fn a_list_line_has_amount_kind_state_host_age_and_id() {
        let waiting = bearer(true, BearerState::Pending);
        assert_eq!(
            line(&waiting, 1_000 + 3 * 86_400),
            format!(
                "1,000 sat  made  waiting  hub.example:8080  3 days ago  {}",
                waiting.id
            )
        );
        let mut failed = bearer(true, BearerState::Failed);
        failed.reason = Some("no money".into());
        assert!(line(&failed, 1_000).contains("failed (no money)  hub.example:8080  just now"));
    }

    #[test]
    fn hosts_and_ages() {
        assert_eq!(host("http://127.0.0.1:3000"), "127.0.0.1:3000");
        assert_eq!(host("https://u:p@hub.example/a?b"), "hub.example");
        assert_eq!(host("hub.example"), "hub.example");
        assert_eq!(age(59), "just now");
        assert_eq!(age(60), "1 minute ago");
        assert_eq!(age(7_200), "2 hours ago");
        assert_eq!(age(86_400), "1 day ago");
        assert_eq!(age(400 * 86_400), "400 days ago");
    }

    #[test]
    fn what_is_taken_is_told_with_its_fee() {
        let note = bearer(false, BearerState::Taken);
        assert_eq!(
            took_line(&note, Msat::sats(1)),
            "received a bearer note of 1,000 sat (1 sat in fees)"
        );
        assert_eq!(
            took_line(&note, Msat::ZERO),
            "received a bearer note of 1,000 sat"
        );
        let back = bearer(true, BearerState::Taken);
        assert!(took_line(&back, Msat::sats(1)).starts_with("recovered a bearer note of 1,000 sat"));
    }

    #[test]
    fn an_id_is_given_whole_or_by_its_start() {
        let mut other = bearer(true, BearerState::Pending);
        other.id = "ac".repeat(32);
        let both = [bearer(true, BearerState::Pending), other];
        assert_eq!(resolve(&both, "abab").unwrap(), "ab".repeat(32));
        assert_eq!(resolve(&both, "ACAC").unwrap(), "ac".repeat(32));
        assert!(resolve(&both, "a").is_err());
        assert_eq!(resolve(&both, "ff").unwrap(), "ff");
    }

    #[test]
    fn a_redraw_moves_up_over_the_last_drawing_and_clears_below() {
        assert_eq!(redraw(0, "x\n"), "x\n\x1b[J");
        assert_eq!(redraw(3, "x\n"), "\x1b[3Ax\n\x1b[J");
        assert_eq!(redraw(3, ""), "\x1b[3A\x1b[J");
    }

    #[test]
    fn nothing_or_noise_is_no_bearer_note() {
        assert!(note_from("").is_err());
        assert!(note_from("hello").is_err());
        let two = note_from("hello\nworld").unwrap_err().to_string();
        assert!(two.contains("not a part of a bearer note"), "{two}");
    }
}
