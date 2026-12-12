//! Notes paid out to addresses on Bitcoin through swap providers announced
//! on Nostr: how the app pays an address, or cashes out a hub's notes.

use std::sync::Arc;

use licash_nostr::wallet::{hub_relays, payout_providers_refused};
use licash_wallet::PayoutState;

use super::Wallet;
use crate::{
    chain::Chain,
    history::payout_activity,
    payouts::{self, claim_rate, max_fee, Asked},
    Activity, ChainSource, LicashError, PayoutQuote, PayoutRange,
};

/// How long [`Wallet::payout_range`] waits on the providers: it only says what
/// would be paid out, after a quote found none, which waited on them already.
const RANGE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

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
        let (asked, found, refused) = self.payout_found(&address, amount, hub)?;
        let Some(best) = found.into_iter().next() else {
            return Err(payouts::no_provider_because(asked.first, &refused));
        };
        self.payout_offer(&asked, best)
    }

    /// What [`Wallet::payout_quote`] may pay out to `address` from `hub`,
    /// else the hub trusted holding the most: the least and the most of the
    /// swap providers kept, by their own terms, the most no more than all
    /// the notes there pay. None if none kept pays out from there. Asked
    /// once none pays an amount out, to say what would be.
    pub fn payout_range(
        &self,
        address: String,
        hub: Option<String>,
    ) -> Result<Option<PayoutRange>, LicashError> {
        let _timed = crate::log::timed("payout_range");
        let hub = payouts::hub_of(&self.wallet, hub)?;
        let relays = hub_relays(&self.wallet)?;
        let asking = self.announced.infos(&self.wallet, &relays);
        let infos = self.operation(async { tokio::time::timeout(RANGE_WAIT, asking).await });
        let infos = infos.unwrap_or_else(|_| Ok(Vec::new()))?;
        payouts::range(&self.wallet, &infos, &hub, &address)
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
        let (asked, found, refused) = self.payout_found(&address, amount, hub)?;
        let mut offers = Vec::new();
        for provider in found {
            let url = provider.url.clone();
            match self.payout_offer(&asked, provider) {
                Ok(quote) => offers.push(quote),
                Err(e) => tracing::info!(%url, "no payout offer: {e}"),
            }
        }
        match offers.is_empty() {
            true => Err(payouts::no_provider_because(asked.first, &refused)),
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

    /// The payout asked for, the providers announced that quote it, the one
    /// to prefer first, and what the others said refusing it.
    fn payout_found(
        &self,
        address: &str,
        amount: Option<u64>,
        hub: Option<String>,
    ) -> Result<
        (
            Asked,
            Vec<licash_nostr::wallet::PayoutProvider>,
            Vec<licash_wallet::Error>,
        ),
        LicashError,
    > {
        let asked = payouts::asked(&self.wallet, address, amount, hub)?;
        let relays = hub_relays(&self.wallet)?;
        if relays.is_empty() {
            return Err(LicashError::invalid(
                "no hub you trust names relays to find swap providers on",
            ));
        }
        let limits = (max_fee(asked.first), claim_rate());
        let found = payout_providers_refused(
            &self.wallet,
            &self.announced,
            &relays,
            &self.route,
            (&asked.hub, &asked.address),
            asked.first,
            limits,
        );
        let (found, refused) = self
            .operation(found)
            .map_err(|e| LicashError::from_any(e, |reason| LicashError::Unavailable { reason }))?;
        Ok((asked, found, refused))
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
        // The others found as they are for any payout, blocking on the
        // wallet's runtime from within the future it runs.
        let others = |address: String, asked: Option<u64>, hub: String| async move {
            tokio::task::block_in_place(|| self.payout_offers(address, asked, Some(hub)))
        };
        self.operation(payouts::pay_out_recorded(
            &self.wallet,
            quote,
            asked,
            record,
            others,
        ))
    }
}
