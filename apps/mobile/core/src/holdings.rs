//! What the wallet holds at each hub: its balances in notes there, those at
//! hubs it only visited, and how many notes of each denomination. Over the
//! SDK's wallet on any transport, for the native wallet (`crate::Wallet`)
//! and the browser's to share.

use licash_wallet::Transport;

use crate::{Holding, LicashError, Notes};

fn holding(b: licash_wallet::Balance) -> Holding {
    Holding {
        hub: b.hub,
        available_msat: b.available.msat(),
        pending_msat: b.pending.msat(),
    }
}

/// What the wallet holds at each hub it trusts.
pub fn holdings<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<Holding>, LicashError> {
    Ok(wallet.balance()?.into_iter().map(holding).collect())
}

/// What the wallet holds at hubs it only visited to pay a payee there, left
/// over from a swap: none of its balance until the owner adds the hub. Hubs
/// holding nothing are left out.
pub fn visited<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<Holding>, LicashError> {
    let held = wallet.visited_balance()?.into_iter();
    let held = held.filter(|b| !b.available.is_zero() || !b.pending.is_zero());
    Ok(held.map(holding).collect())
}

/// How many notes of each denomination it can pay with, at each hub.
pub fn notes<T: Transport>(wallet: &licash_wallet::Wallet<T>) -> Result<Vec<Notes>, LicashError> {
    Ok(wallet
        .notes()?
        .into_iter()
        .map(|n| Notes {
            hub: n.hub,
            denomination_msat: n.denomination.msat(),
            count: n.count,
        })
        .collect())
}
