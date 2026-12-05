//! Notes paid out to addresses on Bitcoin through swap providers announced
//! on Nostr: how the app pays an address, or cashes out a hub's notes.

use std::sync::Arc;

use licash_nostr::wallet::{hub_relays, payout_providers_with};
use licash_wallet::PayoutState;

use super::Wallet;
use crate::{
    chain::Chain,
    history::payout_activity,
    payouts::{self, claim_rate, max_fee, Asked},
    Activity, ChainSource, LicashError, PayoutQuote,
};

/// Payouts on Bitcoin.
#[uniffi::export]
impl Wallet {
    /// What paying `amount` to `address`, on Bitcoin, costs from notes at
    /// `hub`, else at the hub trusted holding the most, through the swap
    /// provider announced on the relays the hubs name that asks least: of
    /// all the notes there, what they pay out once its fees are paid if
    /// `amount` is none. Refused unless the notes there pay it all.
    pub fn payout_quote(
        &self,
        address: String,
        amount: Option<u64>,
        hub: Option<String>,
    ) -> Result<PayoutQuote, LicashError> {
        let _timed = crate::log::timed("payout_quote");
        let (asked, found) = self.payout_found(&address, amount, hub)?;
        let Some(best) = found.into_iter().next() else {
            return Err(payouts::no_provider(asked.first));
        };
        self.payout_offer(&asked, best)
    }

    /// About the most [`Wallet::payout_quote`] pays out to `address` from
    /// `hub`, else the hub trusted holding the most: the most of the swap
    /// providers kept, by their own terms, and no more than all the notes
    /// there pay. None if none kept pays out from there. Asked once none
    /// pays an amount out, to offer the most instead.
    pub fn payout_most(
        &self,
        address: String,
        hub: Option<String>,
    ) -> Result<Option<u64>, LicashError> {
        let _timed = crate::log::timed("payout_most");
        let hub = payouts::hub_of(&self.wallet, hub)?;
        let relays = hub_relays(&self.wallet)?;
        let infos = self.operation(self.announced.infos(&self.wallet, &relays))?;
        payouts::most(&self.wallet, &infos, &hub, &address)
    }

    /// The quotes of [`Wallet::payout_quote`] through each swap provider
    /// that pays it out, in the order it prefers them: to choose from.
    /// Those that cannot are left out; refused if none can.
    pub fn payout_offers(
        &self,
        address: String,
        amount: Option<u64>,
        hub: Option<String>,
    ) -> Result<Vec<PayoutQuote>, LicashError> {
        let _timed = crate::log::timed("payout_offers");
        let (asked, found) = self.payout_found(&address, amount, hub)?;
        let mut offers = Vec::new();
        for provider in found {
            let url = provider.url.clone();
            match self.payout_offer(&asked, provider) {
                Ok(quote) => offers.push(quote),
                Err(e) => tracing::info!(%url, "no payout offer: {e}"),
            }
        }
        match offers.is_empty() {
            true => Err(payouts::no_provider(asked.first)),
            false => Ok(offers),
        }
    }

    /// Pay out as `quote` says, costing at most its fee: the payout, under
    /// way until [`Wallet::follow_payouts`] finds its claim confirmed. A
    /// payout whose lock was made but which fails gets its notes back once
    /// the lock expires.
    pub fn pay_out(&self, quote: PayoutQuote) -> Result<Activity, LicashError> {
        let _timed = crate::log::timed("pay_out");
        let ticketed = self.ticketed(&quote)?;
        self.pay_ticketed(&ticketed)
    }

    /// Pay out as `quote` says, as [`Wallet::pay_out`]; if its provider
    /// fails before the wallet's notes are locked to it, through the next
    /// found paying `asked` (all the notes, if none) from the same hub to
    /// the same address for no more in fees, and so on: never once a lock
    /// was made, whose notes come back only once it expires.
    pub fn pay_out_or_another(
        &self,
        quote: PayoutQuote,
        asked: Option<u64>,
    ) -> Result<Activity, LicashError> {
        let _timed = crate::log::timed("pay_out_or_another");
        self.pay_out_recorded(quote, asked, &|_| Ok(()))
    }

    /// Take the payouts under way on, on `chain`: claim each provider's
    /// coin once confirmed, then broadcast through `chain` the claims of
    /// those not done, again each time, as a claim dropped loses its coin
    /// once it times out. Whether any is under way still.
    pub fn follow_payouts(&self, chain: Arc<dyn ChainSource>) -> Result<bool, LicashError> {
        let _timed = crate::log::timed("follow_payouts");
        let followed = self.runtime.block_on(
            self.wallet
                .follow_payouts(&Chain(chain.clone(), self.wallet.network())),
        );
        // Whatever the follow made, even if it failed after.
        for claim in self.wallet.payout_claims()? {
            if let Err(e) = chain.broadcast(bitcoin::consensus::serialize(&claim)) {
                tracing::debug!(txid = %claim.compute_txid(), %e, "broadcasting a claim");
            }
        }
        let (payouts, pending) = followed?;
        for (id, reason) in pending {
            tracing::info!(%id, %reason, "payout pending");
        }
        Ok(payouts
            .iter()
            .any(|p| matches!(p.state, PayoutState::Open | PayoutState::Claimed)))
    }
}

impl Wallet {
    /// The wallet's quote of `quote`, asked again, under a ticket of its
    /// own: what pays it out, once.
    pub(super) fn ticketed(
        &self,
        quote: &PayoutQuote,
    ) -> Result<licash_wallet::PayoutQuote, LicashError> {
        self.operation(payouts::ticketed(&self.wallet, quote))
    }

    fn pay_ticketed(&self, quote: &licash_wallet::PayoutQuote) -> Result<Activity, LicashError> {
        let payout = self.operation(self.wallet.payout(quote))?;
        tracing::info!(hash = %payout.hash, address = %payout.address, "paying out");
        Ok(payout_activity(
            &payout,
            payouts::lock_fee(&self.wallet, &payout)?,
        ))
    }

    /// The payout asked for, and the providers announced that quote it,
    /// the one to prefer first.
    fn payout_found(
        &self,
        address: &str,
        amount: Option<u64>,
        hub: Option<String>,
    ) -> Result<(Asked, Vec<licash_nostr::wallet::PayoutProvider>), LicashError> {
        let asked = payouts::asked(&self.wallet, address, amount, hub)?;
        let relays = hub_relays(&self.wallet)?;
        if relays.is_empty() {
            return Err(LicashError::invalid(
                "no hub you trust names relays to find swap providers on",
            ));
        }
        let limits = (max_fee(asked.first), claim_rate());
        let found = payout_providers_with(
            &self.wallet,
            &self.announced,
            &relays,
            &self.route,
            (&asked.hub, &asked.address),
            asked.first,
            limits,
        );
        let found = self
            .operation(found)
            .map_err(|e| LicashError::from_any(e, |reason| LicashError::Unavailable { reason }))?;
        Ok((asked, found))
    }

    /// The quote of paying out as `asked` through `provider`: all the notes
    /// at the hub pay, fitted to them, if no amount was asked.
    fn payout_offer(
        &self,
        asked: &Asked,
        provider: licash_nostr::wallet::PayoutProvider,
    ) -> Result<PayoutQuote, LicashError> {
        let named = (provider.url, provider.name);
        self.operation(payouts::offer(&self.wallet, asked, named, provider.quote))
    }

    /// The least a swap provider announced pays out to `address`, the
    /// wallet's own, from `hub`, by their own terms: what a coin it pays
    /// itself, to open a contract on, is raised to, as a provider refused one
    /// of a contract's price and her part on Mutinynet, its smallest coin
    /// risen with fees. None if none answering pays out from there.
    pub(crate) fn payout_least(
        &self,
        address: &str,
        hub: &str,
    ) -> Result<Option<u64>, LicashError> {
        let relays = hub_relays(&self.wallet)?;
        if relays.is_empty() {
            return Ok(None);
        }
        let network = self.wallet.network().name();
        let refreshed = self.announced.refresh(&relays, &self.route, network);
        (self.operation(refreshed))
            .map_err(|e| LicashError::from_any(e, |reason| LicashError::Unavailable { reason }))?;
        let infos = self.operation(self.announced.infos(&self.wallet, &relays))?;
        let mut least = None;
        for info in &infos {
            if let Some(one) = (self.wallet).payout_least(info, hub, address, claim_rate())? {
                least = Some(least.map_or(one, |l: u64| l.min(one)));
            }
        }
        Ok(least)
    }

    /// [`Wallet::pay_out_or_another`], `record` told each payout's hash
    /// before it is made: none made unless recorded.
    pub(super) fn pay_out_recorded(
        &self,
        quote: PayoutQuote,
        asked: Option<u64>,
        record: &dyn Fn(&str) -> Result<(), LicashError>,
    ) -> Result<Activity, LicashError> {
        let most = quote.fee_msat;
        let mut tried = vec![quote.provider.clone()];
        let mut last = match self.try_pay_out(&quote, record)? {
            Ok(paying) => return Ok(paying),
            Err(e) => e,
        };
        let others = self.payout_offers(quote.address.clone(), asked, Some(quote.hub.clone()));
        let others = match others {
            Ok(others) => others,
            Err(e) => {
                tracing::info!("no other payout offer: {e}");
                return Err(last);
            }
        };
        // The chosen provider's fee rising is the user's to accept, said
        // over whatever failed after.
        let rose = matches!(last, LicashError::FeeRose { .. });
        for offer in others {
            if offer.fee_msat > most || tried.contains(&offer.provider) {
                continue;
            }
            tried.push(offer.provider.clone());
            match self.try_pay_out(&offer, record)? {
                Ok(paying) => return Ok(paying),
                Err(e) if !rose => last = e,
                Err(e) => tracing::info!(provider = %offer.provider, "paying out failed: {e}"),
            }
        }
        Err(last)
    }

    /// Paying out as `quote` says, its hash told `record` first: the
    /// payout, under way, else why it failed with nothing locked, to try
    /// another provider. Refused if it failed once a lock was made, or if
    /// not recorded, nothing paid.
    fn try_pay_out(
        &self,
        quote: &PayoutQuote,
        record: &dyn Fn(&str) -> Result<(), LicashError>,
    ) -> Result<Result<Activity, LicashError>, LicashError> {
        let ticketed = match self.ticketed(quote) {
            Ok(ticketed) => ticketed,
            // Nothing recorded, nothing locked.
            Err(e) => {
                tracing::info!(provider = %quote.provider, "paying out failed, not quoted: {e}");
                return Ok(Err(e));
            }
        };
        record(&ticketed.ticket)?;
        let e = match self.pay_ticketed(&ticketed) {
            Ok(paying) => return Ok(Ok(paying)),
            Err(e) => e,
        };
        // The one this attempt recorded, by its ticket, if any.
        let payouts = self.wallet.payouts()?;
        match payouts.into_iter().find(|p| p.hash == ticketed.ticket) {
            // Under way: it is followed, never replaced.
            Some(payout) if matches!(payout.state, PayoutState::Open | PayoutState::Claimed) => {
                tracing::info!(hash = %payout.hash, "paying out, pending: {e}");
                Ok(Ok(payout_activity(
                    &payout,
                    payouts::lock_fee(&self.wallet, &payout)?,
                )))
            }
            Some(payout) if payout.lock.is_some() => Err(e),
            _ => {
                tracing::info!(provider = %quote.provider, "paying out failed, nothing locked: {e}");
                Ok(Err(e))
            }
        }
    }
}
