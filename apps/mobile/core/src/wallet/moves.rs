//! Notes moved between the wallet's own hubs, through a swap provider: the
//! provider takes the wallet's lock at one hub and locks as much to it at
//! the other, less its fee.

use std::sync::PoisonError;

use licash_nostr::wallet::{hub_relays, swap_providers_with, SwapProvider};
use licash_wallet::SwapLimits;

use super::Wallet;
use crate::{
    moves::{self, Asked},
    Activity, LicashError, MoveQuote,
};

/// Moves between the wallet's own hubs.
#[uniffi::export]
impl Wallet {
    /// What moving `amount_msat` of the notes at hub `from` to hub `to`, both
    /// trusted, costs through each swap provider announced on the relays
    /// the hubs name, in the order it prefers them (those it moved through
    /// before, then the cheapest): of all the notes at `from`, what reaches
    /// `to` once the fees are paid if `amount_msat` is none. Those that cannot
    /// are left out; refused if none can.
    pub fn move_offers(
        &self,
        from: String,
        to: String,
        amount_msat: Option<u64>,
    ) -> Result<Vec<MoveQuote>, LicashError> {
        let _timed = crate::log::timed("move_offers");
        let asked = moves::asked(&self.wallet, &from, &to, amount_msat)?;
        let relays = hub_relays(&self.wallet)?;
        if relays.is_empty() {
            return Err(LicashError::invalid(
                "no hub you trust names relays to find swap providers on",
            ));
        }
        let found = swap_providers_with(
            &self.wallet,
            &self.announced,
            &relays,
            &self.route,
            (&from, &to),
            asked.first,
            SwapLimits::usual(asked.first),
        );
        let found = self
            .operation(found)
            .map_err(|e| LicashError::from_any(e, |reason| LicashError::Unavailable { reason }))?;
        let mut offers = Vec::new();
        for provider in found {
            let url = provider.url.clone();
            match self.move_offer(&asked, provider) {
                Ok(offer) => offers.push(offer),
                Err(e) => tracing::info!(%url, "no move offer: {e}"),
            }
        }
        match offers.is_empty() {
            true => Err(LicashError::invalid(format!(
                "no swap provider found moves {} from {from} to {to} now",
                asked.first
            ))),
            false => Ok(offers),
        }
    }

    /// Move as the first of `offers` says, costing at most its fee. If its
    /// provider fails before the wallet's notes are locked to it, through
    /// the next that costs no more, and so on: never once a lock was made,
    /// whose notes come back only once it expires. The move, under way
    /// until the wallet holds the notes at the other hub.
    pub fn move_notes(&self, offers: Vec<MoveQuote>) -> Result<Activity, LicashError> {
        let _timed = crate::log::timed("move_notes");
        let _one_at_a_time = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        self.operation(moves::take(&self.wallet, &offers))
    }
}

impl Wallet {
    /// The quote of moving as `asked` through `provider`.
    fn move_offer(&self, asked: &Asked, provider: SwapProvider) -> Result<MoveQuote, LicashError> {
        let named = (provider.url, provider.name);
        self.operation(moves::offer(&self.wallet, asked, named, provider.quote))
    }
}
