//! The locks one payment is made of when no single hub covered it: a swap,
//! an invoice or a payout paid from several hubs at once. A payment from
//! one hub makes one lock, and shows no parts.

use licash_transport::Http;
use licash_wallet::{Lock, Wallet};
use serde_json::{json, Value};

use crate::say;

/// The ids of the locks the wallet holds now, to tell what a payment made.
pub fn ids(wallet: &Wallet<Http>) -> anyhow::Result<Vec<String>> {
    Ok(wallet.locks()?.into_iter().map(|l| l.id).collect())
}

/// The locks made since `before` ([`ids`]), oldest first: none unless
/// there are several, as when one hub paid alone.
pub fn since(wallet: &Wallet<Http>, before: &[String]) -> anyhow::Result<Vec<Lock>> {
    let mut made: Vec<Lock> = (wallet.locks()?.into_iter())
        .filter(|l| !before.contains(&l.id))
        .collect();
    made.reverse();
    Ok(if made.len() > 1 { made } else { Vec::new() })
}

/// What `parts` pay, hub by hub, as JSON: added to a payment's under
/// `parts` if there are any.
pub fn add_json(shown: &mut Value, parts: &[Lock]) {
    if parts.is_empty() {
        return;
    }
    shown["parts"] = parts
        .iter()
        .map(|l| json!({"hub": l.hub, "amount": say::json_sat(l.amount), "lock": l.id}))
        .collect();
}

/// What `parts` pay, a line to each hub, to follow a payment's text.
pub fn text(parts: &[Lock]) -> String {
    let lines: Vec<String> = (parts.iter())
        .map(|l| format!("\n  {} at {}", say::sat(l.amount), l.hub))
        .collect();
    lines.concat()
}
