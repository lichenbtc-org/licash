//! `licash-wallet backup hub`: the sealed backups the wallet writes to the
//! hubs it trusts, which keep them, and the audits that read them back.

use clap::Subcommand;
use licash_contracts::holder::backup::import_restored;
use licash_nostr::Route;
use licash_transport::Http;
use licash_wallet::{AuditOutcome, BackupOutcome, HubBackup, Wallet};
use serde_json::{json, Value};

use crate::{background::Collection, restore, say, show};

const DAY: u64 = 86_400;

#[derive(Subcommand)]
pub enum BackupCommand {
    /// Show the recovery words of this wallet: 12, or 24 for one made before
    /// 12 were.
    ///
    /// Sensitive: whoever has them can restore this wallet and spend what
    /// it holds at its hubs. `init --restore` takes them back on stdin.
    Words,
    /// Backups kept at hubs: status, write now, turn on or off.
    ///
    /// The wallet seals what it needs to restore from its words (its notes
    /// and hubs, not its history) and pays hubs that keep backups to keep
    /// it: on by default, written once a day when it changed, and read back
    /// to check each day. `watch` does it as it runs.
    Hub {
        #[command(subcommand)]
        command: HubCommand,
    },
}

#[derive(Subcommand)]
pub enum HubCommand {
    /// Each hub's terms, last write, parts and last audit.
    Status,
    /// Write and audit now, where a write or an audit is due.
    ///
    /// Without waiting for the hub's own time of the day: a hub written to
    /// today, whose backup has not changed, is left alone.
    Now,
    /// Restore again from the backups hubs keep of this wallet's seed.
    ///
    /// Merges what the hubs hold into this wallet, as `init --restore` did:
    /// nothing it holds is changed, so it is safe to repeat, as for a hub
    /// that was unreachable the first time. The hubs asked are those of
    /// --hub, else the recommended ones, and the wallet's own.
    Restore {
        /// A hub to ask for backups. Repeat it for more.
        #[arg(long = "hub", value_name = "URL")]
        hubs: Vec<String>,
        /// Also ask the hubs announced on Nostr.
        #[arg(long)]
        discover: bool,
    },
    /// Write backups to hubs (the default).
    On,
    /// Write no backups, and audit none. What hubs keep stays until they
    /// forget it.
    Off,
}

pub async fn run(
    wallet: &Wallet<Http>,
    command: &BackupCommand,
    (background, route): (&Collection, &Route),
    json: bool,
) -> anyhow::Result<()> {
    let command = match command {
        BackupCommand::Hub { command } => command,
        BackupCommand::Words => {
            let words = wallet.backup_words()?.words().to_string();
            show(json, json!({ "words": words }), words);
            return Ok(());
        }
    };
    match command {
        HubCommand::Status => status(wallet, json)?,
        HubCommand::Now => {
            if !wallet.hub_backups()? {
                show(
                    json,
                    json!({ "enabled": false, "hubs": [], "warnings": [] }),
                    "hub backups are off: `licash-wallet backup hub on` turns them on".into(),
                );
                return Ok(());
            }
            let _turn = background.wait_for_turn().await;
            set_contract_records(wallet);
            let now = now();
            let round = wallet.backup_round_now(now).await?;
            let audits = wallet.backup_audit_now(now).await?;
            let (mut rows, mut lines) = (Vec::new(), Vec::new());
            for (url, outcome) in &round.hubs {
                let audit = audits.iter().find(|(u, _)| u == url).map(|(_, a)| a);
                let (written, said) = wrote(outcome);
                let (audited, audit_said) = audit.map_or((Value::Null, None), audited);
                lines.push(format!("{url}  {said}"));
                lines.extend(audit_said.map(|said| format!("{url}  {said}")));
                rows.push(json!({ "hub": url, "write": written, "audit": audited }));
            }
            lines.extend(round.warnings.iter().map(|w| format!("warning: {w}")));
            if round.hubs.is_empty() && round.warnings.is_empty() {
                lines.push("no trusted hub keeps backups".into());
            }
            show(
                json,
                json!({ "enabled": true, "hubs": rows, "warnings": round.warnings }),
                lines.join("\n"),
            );
        }
        HubCommand::Restore { hubs, discover } => {
            let _turn = background.wait_for_turn().await;
            let urls = restore::sources(hubs, *discover, wallet, route).await?;
            let restored = wallet.restore_from_hubs(&urls, now()).await?;
            let brought = import_restored(wallet, &restored.records);
            let (told, said) = restore::told(&restored, &brought);
            show(json, told, said);
        }
        HubCommand::On | HubCommand::Off => {
            let on = matches!(command, HubCommand::On);
            wallet.set_hub_backups(on)?;
            let said = match on {
                true => "hub backups on",
                false => "hub backups off: what hubs keep stays until they forget it",
            };
            show(json, json!({ "enabled": on }), said.into());
        }
    }
    Ok(())
}

/// One look of `watch`: write and audit what is due at one hub at most,
/// telling what was done and warning of what failed, never failing.
pub async fn cycle(wallet: &Wallet<Http>, background: &Collection, json: bool) {
    let now = now();
    let _turn = background.wait_for_turn().await;
    set_contract_records(wallet);
    match wallet.backup_turn(now).await {
        Ok(turn) => {
            for (url, outcome) in &turn.round.hubs {
                if !matches!(outcome, BackupOutcome::NotDue) {
                    let (written, said) = wrote(outcome);
                    show(
                        json,
                        json!({ "backup": { "hub": url, "write": written } }),
                        format!("{url}  {said}"),
                    );
                }
            }
            for warning in &turn.round.warnings {
                warn(warning);
            }
            for (url, outcome) in &turn.audits {
                if !matches!(outcome, AuditOutcome::NotDue) {
                    let (audited, said) = audited(outcome);
                    let said = said.unwrap_or_default();
                    show(
                        json,
                        json!({ "backup_audit": { "hub": url, "audit": audited } }),
                        format!("{url}  {said}"),
                    );
                }
            }
        }
        Err(e) => warn(&format!("backups not written ({e})")),
    }
}

fn warn(message: &str) {
    eprintln!("warning: {}", licash_api::text::terminal(message));
}

/// Hand the wallet its contracts' records to back up, as of the highest tip
/// its hubs said. None if backups are off or it has no contract (its
/// contracts store is not made for it); a failure is a warning and leaves
/// the last set as it was.
fn set_contract_records(wallet: &Wallet<Http>) {
    let sent = (|| -> anyhow::Result<()> {
        if wallet.hub_backups()? {
            let tip = crate::contract::hub_tip(wallet)?;
            licash_contracts::holder::backup::publish(wallet, tip)?;
        }
        Ok(())
    })();
    if let Err(e) = sent {
        warn(&format!("contract backups not set ({e:#})"));
    }
}

fn status(wallet: &Wallet<Http>, json: bool) -> anyhow::Result<()> {
    let on = wallet.hub_backups()?;
    let hubs = wallet.backup_status()?;
    let mut lines = vec![format!("hub backups {}", if on { "on" } else { "off" })];
    for hub in &hubs {
        lines.extend(status_lines(hub));
    }
    if hubs.is_empty() {
        lines.push("no trusted hubs".into());
    }
    show(
        json,
        json!({ "enabled": on, "hubs": hubs.iter().map(status_json).collect::<Vec<_>>() }),
        lines.join("\n"),
    );
    Ok(())
}

fn status_lines(hub: &HubBackup) -> Vec<String> {
    let Some(terms) = hub.terms else {
        return vec![format!("{}  keeps no backups", hub.hub)];
    };
    let mut lines = vec![format!(
        "{}  asks {} an object, keeps it {} days",
        hub.hub,
        say::sat(terms.price),
        terms.kept_for / DAY as i64
    )];
    lines.push(match (hub.last_write, hub.kept_until) {
        (Some(at), Some(until)) => format!(
            "  last write {}, kept until {}, {} {}",
            say::when(at),
            say::when(until),
            hub.parts,
            if hub.parts == 1 { "object" } else { "objects" }
        ),
        _ => "  nothing written yet".into(),
    });
    if let Some(audit) = &hub.last_audit {
        lines.push(match (audit.ok, &audit.reason) {
            (true, _) => format!("  last audit {}: passed", say::when(audit.at)),
            (false, why) => format!(
                "  last audit {}: failed{}",
                say::when(audit.at),
                why.as_ref().map(|w| format!(" ({w})")).unwrap_or_default()
            ),
        });
    }
    if let Some(reason) = &hub.reason {
        lines.push(format!("  last reason: {reason}"));
    }
    lines
}

fn status_json(hub: &HubBackup) -> Value {
    json!({
        "hub": hub.hub,
        "terms": hub.terms.map(|t| json!({
            "price": say::json_sat(t.price), "kept_for_secs": t.kept_for,
        })),
        "last_write": hub.last_write,
        "kept_until": hub.kept_until,
        "parts": hub.parts,
        "last_audit": hub.last_audit.as_ref().map(|a| json!({
            "at": a.at, "ok": a.ok, "reason": a.reason,
        })),
        "reason": hub.reason,
    })
}

fn wrote(outcome: &BackupOutcome) -> (Value, String) {
    match outcome {
        BackupOutcome::NotDue => (
            json!({ "status": "not_due" }),
            "nothing to write now".into(),
        ),
        BackupOutcome::Wrote { parts, kept_until } => (
            json!({ "status": "wrote", "parts": parts, "kept_until": kept_until }),
            format!(
                "wrote {parts} {}, kept until {}",
                if *parts == 1 { "object" } else { "objects" },
                say::when(*kept_until)
            ),
        ),
        BackupOutcome::Skipped(why) => (
            json!({ "status": "skipped", "reason": why }),
            format!("passed over: {why}"),
        ),
        BackupOutcome::Failed(why) => (
            json!({ "status": "failed", "reason": why }),
            format!("not written, tried again later: {why}"),
        ),
    }
}

fn audited(outcome: &AuditOutcome) -> (Value, Option<String>) {
    let (value, said) = match outcome {
        AuditOutcome::NotDue => (json!({ "status": "not_due" }), None),
        AuditOutcome::Nothing => (
            json!({ "status": "nothing" }),
            Some("audit: it keeps nothing to read back".to_owned()),
        ),
        AuditOutcome::Passed => (
            json!({ "status": "passed" }),
            Some("audit: passed".to_owned()),
        ),
        AuditOutcome::Failed(why) => (
            json!({ "status": "failed", "reason": why }),
            Some(format!("audit: failed ({why}), written again next")),
        ),
        AuditOutcome::Unreachable(why) => (
            json!({ "status": "unreachable", "reason": why }),
            Some(format!("audit: hub did not answer ({why})")),
        ),
    };
    (value, said)
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
