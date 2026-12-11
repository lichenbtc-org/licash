//! `licash-wallet upgrade`: a wallet of a build before value notes (schema
//! 7), its notes given up, its coins on Bitcoin kept.

use std::path::Path;

use anyhow::bail;
use licash_wallet::{give_up_notes, upgrade_summary, Counted, Msat, UpgradeSummary};
use serde_json::json;

use crate::say;

/// Tell what the wallet at `path` holds, or, with `give_up`, give its notes
/// up: with what is under way or worth something only if `yes`.
pub fn run(path: &Path, give_up: bool, yes: bool, json: bool) -> anyhow::Result<()> {
    let summary = upgrade_summary(path)?;
    let Some(summary) = summary else {
        match json {
            true => println!("{}", json!({ "summary": null })),
            false => println!("The wallet is of this build's schema already: nothing to upgrade."),
        }
        return Ok(());
    };
    match json {
        true => println!("{}", json!({ "summary": summary })),
        false => print_summary(&summary),
    }
    if !give_up {
        if !json {
            println!();
            println!(
                "`upgrade --give-up-notes` gives up what is listed as given up and keeps the \
                 rest, asking for --yes if anything is listed that is under way or worth \
                 something. The wallet as it is, with the files beside it, is set aside."
            );
        }
        return Ok(());
    }
    if summary.pending() && !yes {
        bail!(
            "giving up its notes gives up what is listed as given up: the notes, the contracts \
             not known to be ended and what is under way; add --yes to give it up"
        );
    }
    let aside = give_up_notes(path)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match json {
        true => println!("{}", json!({ "aside": aside })),
        false => {
            println!("Notes given up: the wallet keeps its coins on Bitcoin.");
            println!(
                "The wallet as it was, and the files beside it that went with it, are in {}: \
                 a build before value notes reads the copy there as {}.",
                aside.display(),
                aside.join(name).display()
            );
        }
    }
    Ok(())
}

fn print_summary(summary: &UpgradeSummary) {
    println!(
        "The wallet is of a build before value notes, on {}.",
        summary.network
    );
    println!("Given up:");
    if summary.notes.is_empty() {
        println!("  notes: none");
    }
    for hub in &summary.notes {
        println!(
            "  notes at {}: {}, {}",
            say::terminal(&hub.hub),
            hub.count,
            say::sat(Msat::from_msat(hub.msat))
        );
    }
    println!(
        "  contracts not known to be ended: {}",
        counted(summary.contracts)
    );
    println!("  payouts under way: {}", summary.payouts);
    println!("  deposits under way: {}", summary.deposits);
    println!("  locks owed: {}", summary.owed_locks);
    println!("Kept:");
    println!("  coins on Bitcoin: {}", counted(summary.coins));
    println!(
        "  transactions to broadcast again: {}",
        summary.unconfirmed_spends
    );
    match summary.cold {
        Some(coins) => println!("  cold storage, coins: {}", counted(coins)),
        None => println!("  cold storage: none"),
    }
}

fn counted(counted: Counted) -> String {
    format!("{}, {}", counted.count, say::sat(counted.total))
}
