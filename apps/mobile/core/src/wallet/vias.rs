//! Lightning invoices paid through swap providers announced on Nostr: the
//! provider pays an invoice from its own node for a lock of the wallet's
//! notes at a hub, and claims the lock with the preimage the payment buys.
//! The app pays the cheapest; hubs pay no invoices. A payment through a
//! provider that fails returns its notes only once its lock expires, which
//! the quote tells.
//!
//! And invoices the wallet is paid with through providers taking them, at
//! a hub trusted: the provider's node makes the invoice, and once paid
//! locks its notes to the wallet.

use licash_nostr::wallet::{
    deposit_providers_with, hub_relays, invoice_providers_with, receive_providers_with,
    DepositProvider, ReceiveProvider,
};
use licash_wallet::{Msat, Payable};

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
    /// now, the cheapest first: through each swap provider announced on
    /// the relays the hubs name that pays it for a lock at a hub holding
    /// enough, those that failed to lately ([`FAILED_LATELY`]) last.
    /// Refused if none can: hubs pay no invoices.
    pub fn invoice_offers(&self, text: String) -> Result<Vec<InvoiceQuote>, LicashError> {
        let _timed = crate::log::timed("invoice_offers");
        let invoice = self.wallet.read_invoice(&text)?;
        let mut offers = self.provider_offers(&invoice)?;
        let failed = self.failed_lately();
        offers.sort_by_key(|o| (failed.contains(&o.provider.url), o.fee_msat));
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
    /// is made, the other ways to pay it costing no more in all are tried,
    /// the cheapest first, as quoted from the providers' terms kept: its
    /// fee risen is the owner's to accept instead.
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
            Ok(lock) => return Ok(super::lightning_activity(&lock, &invoice.request)),
            Err(e) => e,
        };
        if matches!(e, licash_wallet::Error::FeeRose { .. }) || locked()? != before {
            return Err(e.into());
        }
        tracing::info!(%provider, "paying the invoice failed, nothing locked: {e}");
        self.failed_via(&provider);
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
                Ok(lock) => return Ok(super::lightning_activity(&lock, &invoice.request)),
                Err(again) if locked()? != before => return Err(again.into()),
                Err(again) => {
                    let through = &other.provider.url;
                    tracing::info!(%through, "paying the invoice failed, nothing locked: {again}");
                    self.failed_via(through);
                }
            }
        }
        Err(e.into())
    }
}

/// How long a provider that failed to pay an invoice, locking nothing, is
/// quoted after those that did not: a provider declining whom it cannot
/// pay, such as a payee at a hub it does not trust, is passed over by the
/// next payments too.
const FAILED_LATELY: std::time::Duration = std::time::Duration::from_secs(3600);

impl Wallet {
    /// The provider at `url` failed to pay an invoice, locking nothing.
    fn failed_via(&self, url: &str) {
        let mut failed =
            (self.failed_vias.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        failed.retain(|_, at| at.elapsed() < FAILED_LATELY);
        failed.insert(url.to_owned(), std::time::Instant::now());
    }

    /// The providers that failed to pay an invoice lately, by URL.
    fn failed_lately(&self) -> std::collections::HashSet<String> {
        let failed = (self.failed_vias.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        (failed.iter())
            .filter(|(_, at)| at.elapsed() < FAILED_LATELY)
            .map(|(url, _)| url.clone())
            .collect()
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
        let mut offers = Vec::new();
        for balance in self.wallet.balance()? {
            if balance.available <= invoice.amount {
                continue;
            }
            let found = invoice_providers_with(
                &self.wallet,
                &self.announced,
                (&relays, &self.route),
                &balance.hub,
                &invoice.request,
                max_fee,
            );
            let found = match self.operation(found) {
                Ok(found) => found,
                Err(e) => {
                    tracing::info!(hub = %balance.hub, "no provider pays the invoice: {e:#}");
                    continue;
                }
            };
            offers.extend(found.into_iter().map(|p| InvoiceQuote {
                hub: balance.hub.clone(),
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
            }));
        }
        Ok(offers)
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
        // hub, through which.
        let mut offers: Vec<(Msat, bool, Msat, String, String)> = Vec::new();
        for (hub, provider) in self.receive_offers()? {
            let (terms, max) = (&provider.offer.terms, provider.offer.max);
            let paid = match invoiced {
                true => super::before_fee(&terms.fee, amount),
                false => amount,
            };
            if paid.is_zero() || !(terms.min..=max).contains(&paid) {
                continue;
            }
            let fee = terms.fee.due(paid);
            offers.push((fee, provider.offer.notes, paid, hub, provider.url));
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

/// Which of the offers to have `amount` paid, each its fee and whether its
/// provider pays its own invoices there in notes, to take: the cheapest
/// paid in notes costing at most 1% of the amount and 100 sat more than
/// the cheapest, a payer through any provider then paying it in notes or
/// over Lightning alike, else the cheapest. The first among equals.
pub(crate) fn receiving_through(offers: &[(Msat, bool)], amount: Msat) -> Option<usize> {
    let cheapest = (0..offers.len()).min_by_key(|&i| offers[i].0)?;
    let within = offers[cheapest]
        .0
        .saturating_add(Msat::from_msat(amount.msat() / 100))
        .saturating_add(Msat::sats(100));
    let in_notes = (0..offers.len())
        .filter(|&i| offers[i].1 && offers[i].0 <= within)
        .min_by_key(|&i| offers[i].0);
    Some(in_notes.unwrap_or(cheapest))
}

#[cfg(test)]
mod tests {
    use super::{receiving_through, Msat};

    /// Offers of fees in sat.
    fn sats(offers: &[(u64, bool)]) -> Vec<(Msat, bool)> {
        offers.iter().map(|&(f, n)| (Msat::sats(f), n)).collect()
    }

    #[test]
    fn a_wallet_is_paid_through_a_provider_paying_in_notes_costing_little_more() {
        assert_eq!(receiving_through(&[], Msat::sats(10_000)), None);
        // The cheapest, paid in notes or not, if none is.
        assert_eq!(
            receiving_through(&sats(&[(30, false), (20, false)]), Msat::sats(10_000)),
            Some(1)
        );
        // Paid in notes within 1% and 100 sat: 10,000 sat allow 200 more.
        assert_eq!(
            receiving_through(&sats(&[(20, false), (220, true)]), Msat::sats(10_000)),
            Some(1)
        );
        assert_eq!(
            receiving_through(&sats(&[(20, false), (221, true)]), Msat::sats(10_000)),
            Some(0)
        );
        // The cheapest of those paid in notes, and the first among equals.
        let offers = [(20, false), (90, true), (50, true), (50, true)];
        assert_eq!(
            receiving_through(&sats(&offers), Msat::sats(10_000)),
            Some(2)
        );
        // Fees of under a sat count to the msat.
        let m = Msat::from_msat;
        let within = [(m(20), false), (m(100_025), true)];
        assert_eq!(receiving_through(&within, m(500)), Some(1));
        let beyond = [(m(20), false), (m(100_026), true)];
        assert_eq!(receiving_through(&beyond, m(500)), Some(0));
        assert_eq!(
            receiving_through(&sats(&[(5, true), (5, true)]), Msat::sats(1)),
            Some(0)
        );
    }
}
