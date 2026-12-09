//! `licash-wallet device`: notes of a wallet without contracts (on a
//! phone, say) handed to another wallet of the same owner's that has them
//! (this one, on a laptop or a server), for its recoveries to claim should
//! their hub stop cooperating.

use anyhow::{bail, Context};
use clap::Subcommand;
use licash_transport::Http;
use licash_wallet::{Pairing, Wallet};
use serde_json::json;

use crate::{
    bridge::{discarded_text, imported_json, imported_text, show_imported},
    say, show, show_qr,
};

#[derive(Subcommand)]
pub enum DeviceCommand {
    /// A pairing code for another wallet of yours to export its notes to:
    /// a new one each time, kept nowhere, as this wallet's key for it
    /// derives from its seed.
    Pair {
        /// Draw it as a QR code, on a terminal.
        #[arg(long)]
        qr: bool,
    },
    /// Freeze this wallet's notes at HUB and export them to the wallet
    /// that showed the pairing CODE, written to --out for it to import.
    /// Frozen, the wallet spends nothing at HUB and refreshes nothing there,
    /// until unfrozen; it still receives. The same again, to the same
    /// code, exports what was received meanwhile too.
    Export {
        hub: String,
        #[arg(long = "to")]
        code: String,
        #[arg(long)]
        out: std::path::PathBuf,
        /// Freezing it is until `device unfreeze`.
        #[arg(long)]
        yes: bool,
    },
    /// Import the notes another wallet of yours exported to this one from
    /// FILE, for this wallet's recoveries to claim at their hub.
    Import { file: std::path::PathBuf },
    /// The notes imported, by the pairing or bridge they came from.
    Imported,
    /// Forget the notes imported under SOURCE, as `device imported` lists
    /// it, for the wallet they came from to be unfrozen: refused while a
    /// recovery not yet over (done or lost) claims some. Those a finished
    /// one claimed stay, that wallet's no longer.
    Discard { source: String },
    /// The hubs this wallet's notes were exported at, frozen.
    Exported,
    /// Unfreeze HUB, to spend its notes here again: only once the wallet
    /// they were exported to discarded them (`device discard`), else its
    /// recovery may claim notes spent here, or both wallets claim the same
    /// notes, voiding them for both.
    Unfreeze {
        hub: String,
        /// That wallet discarded them.
        #[arg(long)]
        yes: bool,
    },
}

pub async fn run(wallet: &Wallet<Http>, command: DeviceCommand, json: bool) -> anyhow::Result<()> {
    match command {
        DeviceCommand::Pair { qr } => {
            let code = wallet.pairing()?.code();
            show_qr(qr && !json, &code);
            show(json, json!({ "pairing": code }), code);
        }
        DeviceCommand::Export {
            hub,
            code,
            out,
            yes,
        } => {
            if !yes {
                bail!(
                    "this wallet spends nothing at {hub} once exported, until `device unfreeze`: \
                     --yes says so"
                );
            }
            let pairing = Pairing::parse(&code)?;
            let sealed = wallet.export_hub(&hub, &pairing)?;
            std::fs::write(&out, format!("{}\n", hex::encode(&sealed.sealed)))
                .with_context(|| format!("{}: not written", out.display()))?;
            let mut text = format!(
                "{} notes worth {} at {hub} exported to {}",
                sealed.notes,
                say::sat(sealed.amount),
                out.display()
            );
            if sealed.locks > 0 {
                text += &format!(
                    ", and the refunds of {} payments stuck, worth {}",
                    sealed.locks,
                    say::sat(sealed.locked)
                );
            }
            text += &format!(
                ": `licash-wallet device import` on the other wallet. {hub} is frozen here \
                 until `device unfreeze`; a backup made before now does not know it"
            );
            show(
                json,
                json!({
                    "hub": hub,
                    "file": out,
                    "notes": sealed.notes,
                    "amount": say::json_sat(sealed.amount),
                    "locks": sealed.locks,
                    "locked": say::json_sat(sealed.locked),
                }),
                text,
            );
        }
        DeviceCommand::Import { file } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("{}: not read", file.display()))?;
            let export = hex::decode(text.trim())
                .map_err(|_| anyhow::anyhow!("{}: not an export of notes", file.display()))?;
            let imported = wallet.import_notes(&export)?;
            show(json, imported_json(&imported), imported_text(&imported));
        }
        DeviceCommand::Imported => show_imported(wallet, json)?,
        DeviceCommand::Discard { source } => {
            let gone = licash_contracts::holder::recovery::discard_import(wallet, &source)?;
            show(
                json,
                json!({ "discarded": gone }),
                discarded_text(wallet, &source, gone, "their wallet may unfreeze")?,
            );
        }
        DeviceCommand::Exported => {
            let hubs = wallet.exported_hubs()?;
            let text = match hubs.is_empty() {
                true => "no hub frozen".to_owned(),
                false => (hubs.iter())
                    .map(|h| format!("{}  frozen since {}", h.hub, h.frozen_at))
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            let rows: Vec<_> = (hubs.iter())
                .map(|h| {
                    json!({
                        "hub": h.hub,
                        "pairing": h.pairing.code(),
                        "frozen_at": h.frozen_at,
                    })
                })
                .collect();
            show(json, json!(rows), text);
        }
        DeviceCommand::Unfreeze { hub, yes } => {
            if !yes {
                bail!(
                    "unfreeze only once the wallet the notes went to discarded them \
                     (`device discard`): --yes says it did"
                );
            }
            let was = wallet.unfreeze_hub(&hub)?;
            let text = match was {
                true => format!("{hub} unfrozen"),
                false => format!("{hub} was not frozen"),
            };
            show(json, json!({ "unfrozen": was }), text);
        }
    }
    Ok(())
}
