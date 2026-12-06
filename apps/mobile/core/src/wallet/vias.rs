//! Lightning invoices paid through swap providers announced on Nostr: the
//! provider pays an invoice from its own node for a lock of the wallet's
//! notes at a hub, and claims the lock with the preimage the payment buys.
//! The app pays through the one the market ranks first; hubs pay no
//! invoices. A payment through a
//! provider that fails returns its notes only once its lock expires, which
//! the quote tells.
//!
//! And invoices the wallet is paid with through providers taking them, at
//! a hub trusted: the provider's node makes the invoice, and once paid
//! locks its notes to the wallet.

use licash_nostr::wallet::{
    deposit_providers_with, hub_relays, invoice_providers_with, rank_deposit, rank_receive,
    receive_providers_with, receiving_through, DepositProvider, InvoiceProvider, ReceiveProvider,
};
use licash_wallet::{Msat, Payable, ProviderKind, ProviderOffer};

use super::Wallet;
use crate::{Activity, InvoiceQuote, LicashError, LnurlPay, ViaProvider};

/// LNURL-pay codes and Lightning Addresses: an invoice asked of the
/// payee's service, then paid as any.
#[uniffi::export]
impl Wallet {
    /// What the payee of the LNURL-pay code or Lightning Address `text`
    /// takes, its service asked, over Tor if the wallet is.
    pub fn lnurl_pay(&self, text: String) -> Result<LnurlPay, LicashError> {
        let _timed = crate::log::timed("lnurl_pay");
        let asked = self.wallet.lnurl_pay_request(&text);
        Ok(LnurlPay::of(self.runtime.block_on(asked)?))
    }

    /// An invoice of `amount_msat` from the service of `pay`, checked to
    /// ask exactly that, of the wallet's network, for what it showed: to
    /// pay as any ([`Wallet::invoice_quote`]).
    pub fn lnurl_invoice(&self, pay: LnurlPay, amount_msat: u64) -> Result<String, LicashError> {
        let _timed = crate::log::timed("lnurl_invoice");
        let pay = pay.request();
        let asked = self.wallet.lnurl_invoice(&pay, crate::msat(amount_msat));
        Ok(self.runtime.block_on(asked)?)
    }
}

/// Lightning invoices through providers.
#[uniffi::export]
impl Wallet {
    /// The ways to pay the Lightning invoice `text` with the notes held
    /// now: through each swap provider announced on the relays the hubs
    /// name that pays it for a lock at a hub holding enough, in the order
    /// the market ranks them, the first the one to take.
    /// Refused if none can: hubs pay no invoices.
    pub fn invoice_offers(&self, text: String) -> Result<Vec<InvoiceQuote>, LicashError> {
        let _timed = crate::log::timed("invoice_offers");
        let invoice = self.wallet.read_invoice(&text)?;
        let offers = self.provider_offers(&invoice)?;
        if offers.is_empty() {
            return Err(LicashError::invalid(super::NO_PAYER));
        }
        Ok(offers)
    }

    /// Pay the Lightning invoice `text` through the swap provider at
    /// `provider`, from notes at `hub`, its fee at most `max_fee_msat` and
    /// the hub's on the lock at most `lock_fee_msat` more in all, as
    /// [`Wallet::invoice_offers`] quoted them ([`crate::ViaProvider`]):
    /// under way until [`Wallet::resume`] finds its lock paid, or refunded
    /// once expired if the payment failed. Should it fail before any lock
    /// is made, the market is told it declined and the other ways to pay it
    /// costing no more in all are tried, in the order it ranks them, as
    /// quoted from the providers' terms kept: its fee risen is the owner's
    /// to accept instead.
    pub fn pay_invoice_via(
        &self,
        text: String,
        hub: String,
        provider: String,
        max_fee_msat: u64,
        lock_fee_msat: u64,
    ) -> Result<Activity, LicashError> {
        let _timed = crate::log::timed("pay_invoice_via");
        let invoice = self.wallet.read_invoice(&text)?;
        let max_fee = crate::msat(max_fee_msat);
        let most = max_fee.saturating_add(crate::msat(lock_fee_msat));
        let locked = || -> Result<Vec<String>, LicashError> {
            Ok(self.wallet.locks()?.into_iter().map(|l| l.id).collect())
        };
        let before = locked()?;
        let pay = |provider: &str, hub: &str, max_fee| {
            let request = &invoice.request;
            let pay =
                (self.wallet).pay_invoice_via_within(provider, hub, request, max_fee, Some(most));
            self.operation(pay)
        };
        let e = match pay(&provider, &hub, max_fee) {
            Ok(lock) => return Ok(crate::history::lightning_activity(&lock, &invoice.request)),
            Err(e) => e,
        };
        if matches!(e, licash_wallet::Error::FeeRose { .. }) || locked()? != before {
            return Err(e.into());
        }
        tracing::info!(%provider, "paying the invoice failed, nothing locked: {e}");
        self.declined(&provider);
        let others = self.invoice_offers(text).unwrap_or_default();
        let others = others
            .into_iter()
            .filter(|o| o.fee_msat <= most.msat())
            .filter(|o| o.provider.url != provider || o.hub != hub);
        for other in others {
            match pay(
                &other.provider.url,
                &other.hub,
                crate::msat(other.provider.fee_msat),
            ) {
                Ok(lock) => return Ok(crate::history::lightning_activity(&lock, &invoice.request)),
                Err(again) if locked()? != before => return Err(again.into()),
                Err(again) => {
                    let through = &other.provider.url;
                    tracing::info!(%through, "paying the invoice failed, nothing locked: {again}");
                    self.declined(through);
                }
            }
        }
        Err(e.into())
    }
}

impl Wallet {
    /// The provider at `url` failed to pay an invoice, locking nothing: the
    /// market keeps it last for a while, doubling each time it does again.
    fn declined(&self, url: &str) {
        if let Err(e) = self.wallet.provider_declined(ProviderKind::Invoice, url) {
            tracing::warn!(%url, "not recorded that the provider declined: {e}");
        }
    }

    /// What paying `invoice` costs through each swap provider announced
    /// that pays it, from each hub trusted holding at least what it asks:
    /// none if no hub names relays, or none answers. Whatever their fees:
    /// the owner sees each before paying, one above the usual
    /// ([`crate::usual_fee_msat`]) said so, and pays no more than she agreed.
    fn provider_offers(&self, invoice: &Payable) -> Result<Vec<InvoiceQuote>, LicashError> {
        let relays = hub_relays(&self.wallet)?;
        if relays.is_empty() {
            return Ok(Vec::new());
        }
        let max_fee = Msat::MAX;
        let mut found = Vec::new();
        for balance in self.wallet.balance()? {
            if balance.available <= invoice.amount {
                continue;
            }
            let providers = invoice_providers_with(
                &self.wallet,
                &self.announced,
                (&relays, &self.route),
                &balance.hub,
                &invoice.request,
                max_fee,
            );
            match self.operation(providers) {
                Ok(providers) => {
                    found.extend(providers.into_iter().map(|p| (balance.hub.clone(), p)))
                }
                Err(e) => tracing::info!(hub = %balance.hub, "no provider pays the invoice: {e:#}"),
            }
        }
        // All the hubs' together: a provider at none of them waits last.
        let offer = |(_, p): &(String, InvoiceProvider)| ProviderOffer::invoice(&p.url, &p.quote);
        let ranked = (self.wallet).rank_providers(
            ProviderKind::Invoice,
            "",
            invoice.amount,
            found,
            offer,
        )?;
        Ok(ranked
            .into_iter()
            .map(|(hub, p)| InvoiceQuote {
                hub,
                amount_msat: invoice.amount.msat(),
                fee_msat: p.quote.costs().msat(),
                description: invoice.description.clone(),
                provider: ViaProvider {
                    url: p.url,
                    name: p.name,
                    fee_msat: p.quote.fee.msat(),
                    lock_fee_msat: p.quote.lock_fee.msat(),
                    refund_blocks: p.quote.refund_blocks,
                },
            })
            .collect())
    }
}

/// Getting paid through providers.
#[uniffi::export]
impl Wallet {
    /// Whether a swap provider announced has the wallet paid over Lightning
    /// at a hub trusted now ([`Wallet::ask_invoice`]): asked of the relays
    /// the hubs name, and each provider.
    pub fn provider_takes_lightning(&self) -> Result<bool, LicashError> {
        let _timed = crate::log::timed("provider_takes_lightning");
        Ok(!self.receive_offers()?.is_empty())
    }
}

impl Wallet {
    /// Each swap provider announced that has the wallet paid over Lightning
    /// now, at each hub trusted: none if no hub names relays.
    fn receive_offers(&self) -> Result<Vec<(String, ReceiveProvider)>, LicashError> {
        let relays = hub_relays(&self.wallet)?;
        let mut offers = Vec::new();
        if relays.is_empty() {
            return Ok(offers);
        }
        for (hub, _) in self.wallet.hubs()? {
            let found =
                receive_providers_with(&self.wallet, &self.announced, (&relays, &self.route), &hub);
            match self.operation(found) {
                Ok(found) => offers.extend(found.into_iter().map(|p| (hub.clone(), p))),
                Err(e) => {
                    tracing::info!(%hub, "no provider takes payments over Lightning: {e:#}");
                }
            }
        }
        Ok(offers)
    }

    /// The swap providers announced on the relays the hubs name that take
    /// deposits on Bitcoin for notes at each hub trusted, with the hub: none
    /// if the hubs name no relays.
    pub(super) fn deposit_offers(&self) -> Result<Vec<(String, DepositProvider)>, LicashError> {
        let relays = hub_relays(&self.wallet)?;
        let mut offers = Vec::new();
        if relays.is_empty() {
            return Ok(offers);
        }
        for (hub, _) in self.wallet.hubs()? {
            let found =
                deposit_providers_with(&self.wallet, &self.announced, (&relays, &self.route), &hub);
            match self.operation(found) {
                Ok(found) => offers.extend(found.into_iter().map(|p| (hub.clone(), p))),
                Err(e) => {
                    tracing::info!(%hub, "no provider takes deposits on Bitcoin: {e:#}");
                }
            }
        }
        Ok(offers)
    }

    /// `providers` of [`Wallet::deposit_offers`] for a coin worth `value`
    /// sat, those of each hub in the order the market ranks them, the
    /// hubs in the order they were found.
    pub(super) fn ranked_deposits(
        &self,
        providers: Vec<(String, DepositProvider)>,
        value: u64,
    ) -> Result<Vec<(String, DepositProvider)>, LicashError> {
        let mut ranked = Vec::new();
        for (hub, found) in by_hub(providers) {
            let found = rank_deposit(&self.wallet, &hub, value, found).map_err(|e| {
                LicashError::from_any(e, |reason| LicashError::Unavailable { reason })
            })?;
            ranked.extend(found.into_iter().map(|p| (hub.clone(), p)));
        }
        Ok(ranked)
    }

    /// Ask the swap provider announced that has the wallet paid over
    /// Lightning at a hub trusted for least, or for a little more if it
    /// pays its own invoices there in notes ([`receiving_through`]), for an
    /// invoice paying the wallet `amount`, or, `invoiced`, asking the payer
    /// `amount`, its fee in it: None if no provider takes it. Paying extra
    /// code `code`, if given, whose address alone the provider learns.
    pub(super) fn provider_invoice(
        &self,
        amount: Msat,
        invoiced: bool,
        memo: Option<&str>,
        code: Option<u32>,
    ) -> Result<Option<Result<licash_wallet::Invoice, licash_wallet::Error>>, LicashError> {
        // Its fee, whether paid in notes, what it pays the wallet, at which
        // hub, through which: of each hub, the one the market ranks first.
        let mut offers: Vec<(Msat, bool, Msat, String, String)> = Vec::new();
        for (hub, found) in by_hub(self.receive_offers()?) {
            let usable: Vec<(ReceiveProvider, Msat)> = (found.into_iter())
                .filter_map(|provider| {
                    let (terms, max) = (&provider.offer.terms, provider.offer.max);
                    let paid = match invoiced {
                        true => super::before_fee(&terms.fee, amount),
                        false => amount,
                    };
                    let fits = !paid.is_zero() && (terms.min..=max).contains(&paid);
                    fits.then_some((provider, paid))
                })
                .collect();
            let paid_by: Vec<(String, Msat)> = usable
                .iter()
                .map(|(p, paid)| (p.url.clone(), *paid))
                .collect();
            let providers = usable.into_iter().map(|(p, _)| p).collect();
            let ranked = rank_receive(&self.wallet, &hub, amount, providers).map_err(|e| {
                LicashError::from_any(e, |reason| LicashError::Unavailable { reason })
            })?;
            if let Some(provider) = ranked.into_iter().next() {
                let paid = (paid_by.iter().find(|(url, _)| *url == provider.url)).map(|p| p.1);
                let paid = paid.unwrap_or(amount);
                let fee = provider.offer.terms.fee.due(paid);
                offers.push((fee, provider.offer.notes, paid, hub, provider.url));
            }
        }
        let fees: Vec<(Msat, bool)> = offers.iter().map(|o| (o.0, o.1)).collect();
        let Some(best) = receiving_through(&fees, amount) else {
            return Ok(None);
        };
        let (_, _, paid, hub, provider) = offers.swap_remove(best);
        let asked = match code {
            Some(index) => {
                let asked = self
                    .wallet
                    .invoice_at_code(index, &provider, &hub, paid, memo);
                self.operation(asked)
            }
            None => self.operation(self.wallet.invoice_through(&provider, &hub, paid, memo)),
        };
        Ok(Some(asked))
    }
}

/// `offers`, found by hub, grouped by hub, in the order each first appears.
fn by_hub<P>(offers: Vec<(String, P)>) -> Vec<(String, Vec<P>)> {
    let mut grouped: Vec<(String, Vec<P>)> = Vec::new();
    for (hub, provider) in offers {
        match grouped.iter_mut().find(|(h, _)| *h == hub) {
            Some((_, found)) => found.push(provider),
            None => grouped.push((hub, vec![provider])),
        }
    }
    grouped
}
