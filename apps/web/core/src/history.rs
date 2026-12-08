//! The history of the web wallet, a line's details and its notes: the
//! Android core's (`licash_mobile::history`), so that the page reads the
//! records the desktop host serializes, over what the web wallet has.
//!
//! The web wallet keeps no contracts nor coins held aside for a challenge's
//! fee: those parts are empty. Its extra codes are its identities.

use std::collections::HashMap;

use licash_mobile::history::{self as mobile, DetailsParts, HistoryParts};
use licash_wallet::{Transport, Wallet};

use crate::{identities, onchain, views::*};

/// Everything paid and received, coins on Bitcoin not moved yet first, then
/// the newest first; `times` are the times of the blocks of the coins found.
pub fn history<T: Transport>(
    wallet: &Wallet<T>,
    times: &HashMap<u32, i64>,
) -> Result<Vec<Activity>, Failure> {
    let refund_found = |txid| onchain::refund_found(wallet, txid);
    let parts = HistoryParts {
        times: times.clone(),
        aside: Vec::new(),
        returning: HashMap::new(),
        contracts: Vec::new(),
        code_lines: identities::code_lines(wallet)?,
        funded: Vec::new(),
        deposits: Vec::new(),
        refund_found: &refund_found,
    };
    Ok(mobile::history(wallet, parts)?)
}

/// More of the line of the history of `kind` and `id`; `tip` is the height
/// of the chain as last seen, 0 if not seen.
pub fn details<T: Transport>(
    wallet: &Wallet<T>,
    kind: Kind,
    id: String,
    tip: u32,
) -> Result<Details, Failure> {
    let parts = DetailsParts {
        tip,
        aside: &|| Ok(Vec::new()),
        contract: &|_| Ok(None),
    };
    Ok(mobile::details(wallet, kind, id, parts)?)
}

/// The notes the line of the history of `kind` and `id` spent and made.
pub fn notes_of<T: Transport>(
    wallet: &Wallet<T>,
    kind: Kind,
    id: String,
) -> Result<NotesOf, Failure> {
    Ok(mobile::notes_of(wallet, kind, id)?)
}
