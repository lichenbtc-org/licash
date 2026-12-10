//! Notes paid out to addresses on Bitcoin through swap providers: what a
//! payout may cost, which hub it is paid from, the quote of paying all a
//! hub's notes out, fitted to what its lock spends, and the quotes the app
//! shows. Over the SDK's wallet on any transport, for the native wallet
//! (`crate::Wallet`) and the browser's to share; how the providers are
//! found, and the payouts followed, are the app's.

use std::future::Future;

use bitcoin::FeeRate;
use licash_api::swaps::Info;
use licash_wallet::{payout_depth, Msat, Payout, PayoutState, Transport};

use crate::{
    history::payout_activity, insufficient, onchain, Activity, LicashError, PayoutQuote,
    PayoutRange,
};

/// The fee rate a claim confirms at soon, in sat/vB, as the app judges it
/// knowing no estimates: a claim is budgeted at a few times this or the
/// provider's rate, the higher.
const CLAIM_RATE: u64 = 2;

/// Quotes fitted again at most, to pay out all a hub's notes pay.
const FIT_ROUNDS: usize = 6;

pub fn claim_rate() -> FeeRate {
    FeeRate::from_sat_per_vb(CLAIM_RATE).expect("a rate")
}

/// What a payout of `amount` may cost on top to be quoted at all: 5% and
/// 5000 sat. The user sees what it costs before paying.
pub fn max_fee(amount: u64) -> Msat {
    onchain(amount / 20 + 5_000)
}

/// A first guess at what `held` pays out, in whole sat, fees aside: 2% and
/// 2000 less.
fn all_but_fees(held: Msat) -> u64 {
    let held = held.sat_floor();
    held.saturating_sub(held / 50 + 2_000)
}

/// What the lock of a payout quoted pays its provider: the coin's value
/// and the provider's fee.
fn locked(quote: &licash_wallet::PayoutQuote) -> Msat {
    onchain(quote.value()).saturating_add(quote.fee)
}

/// A payout asked for.
pub struct Asked {
    pub address: String,
    pub amount: Option<u64>,
    pub hub: String,
    pub held: Msat,
    /// What the providers were asked to pay out first: `amount`, else all
    /// the notes pay, fees aside.
    pub first: u64,
}

/// The payout of `amount` (all the notes at the hub, if none) to `address`
/// from notes at `hub`, else at the hub trusted holding the most: refused
/// as insufficient if the hub's notes pay nothing.
pub fn asked<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    address: &str,
    amount: Option<u64>,
    hub: Option<String>,
) -> Result<Asked, LicashError> {
    let hub = hub_of(wallet, hub)?;
    let held = held(wallet, &hub)?;
    let first = amount.unwrap_or_else(|| all_but_fees(held));
    if first == 0 {
        return Err(insufficient(held));
    }
    Ok(Asked {
        address: address.trim().to_owned(),
        amount,
        hub,
        held,
        first,
    })
}

pub fn no_provider(amount: u64) -> LicashError {
    LicashError::invalid(format!(
        "no swap provider found pays {amount} sat out on Bitcoin now"
    ))
}

/// Why no swap provider found pays `amount` sat out, as far as the
/// providers said so, `refused` by each: a contract that ends too soon for
/// any lock, else the amount outside the range they pay out, the widest of
/// theirs; else as [`no_provider`].
pub fn no_provider_because(amount: u64, refused: &[licash_wallet::Error]) -> LicashError {
    use licash_wallet::Error as E;
    if let Some(hub) = refused.iter().find_map(|e| match e {
        E::ContractEndsSoon { hub } => Some(hub.clone()),
        _ => None,
    }) {
        return LicashError::ContractEndsSoon { hub };
    }
    let ranges = refused.iter().filter_map(|e| match e {
        E::OutsideRange { least, most, .. } => Some((*least, *most)),
        _ => None,
    });
    let range = ranges.reduce(|(least, most), (l, m)| (least.min(l), most.max(m)));
    match range {
        Some((least, most)) => LicashError::OutsideRange { least, most },
        None => no_provider(amount),
    }
}

/// `hub`, else the hub trusted holding the most.
pub fn hub_of<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hub: Option<String>,
) -> Result<String, LicashError> {
    match hub {
        Some(hub) => Ok(hub),
        None => richest(wallet),
    }
}

/// The hub trusted holding the most.
pub fn richest<T: Transport>(wallet: &licash_wallet::Wallet<T>) -> Result<String, LicashError> {
    let balance = wallet.balance()?.into_iter();
    let richest = balance.max_by_key(|b| b.available).map(|b| b.hub);
    richest.ok_or_else(|| LicashError::invalid("no hub trusted holds notes"))
}

/// What the wallet holds at `hub` to pay with.
pub fn held<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hub: &str,
) -> Result<Msat, LicashError> {
    let balance = wallet.balance()?.into_iter();
    let held = balance.filter(|b| b.hub == hub).map(|b| b.available);
    held.max()
        .ok_or_else(|| LicashError::invalid(format!("no hub trusted is {hub}")))
}

/// What a payout to `address` from `hub` may be: the least of the
/// providers saying `infos` of themselves and the most, by their own terms,
/// the most no more than all the notes there pay. None if none pays out from
/// there, or the notes there pay less than the least.
pub fn range<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    infos: &[Info],
    hub: &str,
    address: &str,
) -> Result<Option<PayoutRange>, LicashError> {
    let held = all_but_fees(held(wallet, hub)?);
    let address = address.trim();
    let mut each = Vec::new();
    for info in infos {
        let least = wallet.payout_least(info, hub, address, claim_rate())?;
        let most = wallet.payout_most(info, hub, address, claim_rate())?;
        each.extend(least.zip(most));
    }
    Ok(span(&each, held))
}

/// The range from the least of the `each` providers' leasts to the most of
/// their mosts, the most no more than `held`: none if none, or `held` pays
/// less than the least.
fn span(each: &[(u64, u64)], held: u64) -> Option<PayoutRange> {
    let least = each.iter().map(|(least, _)| *least).min()?;
    let most = each.iter().map(|(_, most)| *most).max()?.min(held);
    (most > 0 && least <= most).then_some(PayoutRange { least, most })
}

/// The wallet's quote of `quote`, asked again, under a ticket of its own:
/// what pays it out, once.
pub async fn ticketed<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    quote: &PayoutQuote,
) -> Result<licash_wallet::PayoutQuote, LicashError> {
    Ok(wallet
        .payout_quote(
            &quote.provider,
            &quote.hub,
            &quote.address,
            quote.amount,
            crate::msat(quote.fee_msat),
            claim_rate(),
        )
        .await?)
}

/// Paying out as `quote` says, its hash told `record` first: the payout,
/// under way, else why it failed with nothing locked, to try another
/// provider. Refused if it failed once a lock was made, or if not recorded,
/// nothing paid.
pub async fn try_pay_out<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    quote: &PayoutQuote,
    record: &dyn Fn(&str) -> Result<(), LicashError>,
) -> Result<Result<Activity, LicashError>, LicashError> {
    let ticketed = match ticketed(wallet, quote).await {
        Ok(ticketed) => ticketed,
        // Nothing recorded, nothing locked.
        Err(e) => {
            tracing::info!(provider = %quote.provider, "paying out failed, not quoted: {e}");
            return Ok(Err(e));
        }
    };
    record(&ticketed.ticket)?;
    let paid = async {
        let payout = wallet.payout(&ticketed).await?;
        tracing::info!(hash = %payout.hash, address = %payout.address, "paying out");
        Ok::<_, LicashError>(payout_activity(&payout, lock_fee(wallet, &payout)?))
    };
    let e = match paid.await {
        Ok(paying) => return Ok(Ok(paying)),
        Err(e) => e,
    };
    // The one this attempt recorded, by its ticket, if any.
    let payouts = wallet.payouts()?;
    match payouts.into_iter().find(|p| p.hash == ticketed.ticket) {
        // Under way: it is followed, never replaced.
        Some(payout) if matches!(payout.state, PayoutState::Open | PayoutState::Claimed) => {
            tracing::info!(hash = %payout.hash, "paying out, pending: {e}");
            Ok(Ok(payout_activity(&payout, lock_fee(wallet, &payout)?)))
        }
        Some(payout) if payout.lock.is_some() => Err(e),
        _ => {
            tracing::info!(provider = %quote.provider, "paying out failed, nothing locked: {e}");
            Ok(Err(e))
        }
    }
}

/// Pay out as `quote` says, its hash told `record` before it is made; if its
/// provider fails before the wallet's notes are locked to it, through the
/// next of `others` (asked once, for the address, the amount `asked`, all the
/// notes if none, and the hub of the quote) for no more in fees, and so on:
/// never once a lock was made, whose notes come back only once it expires.
pub async fn pay_out_recorded<T, O, F>(
    wallet: &licash_wallet::Wallet<T>,
    quote: PayoutQuote,
    asked: Option<u64>,
    record: &dyn Fn(&str) -> Result<(), LicashError>,
    others: O,
) -> Result<Activity, LicashError>
where
    T: Transport,
    O: FnOnce(String, Option<u64>, String) -> F,
    F: Future<Output = Result<Vec<PayoutQuote>, LicashError>>,
{
    let most = quote.fee_msat;
    let mut tried = vec![quote.provider.clone()];
    let mut last = match try_pay_out(wallet, &quote, record).await? {
        Ok(paying) => return Ok(paying),
        Err(e) => e,
    };
    let others = match others(quote.address.clone(), asked, quote.hub.clone()).await {
        Ok(others) => others,
        Err(e) => {
            tracing::info!("no other payout offer: {e}");
            return Err(last);
        }
    };
    // The chosen provider's fee rising is the user's to accept, said over
    // whatever failed after.
    let rose = matches!(last, LicashError::FeeRose { .. });
    for offer in others {
        if offer.fee_msat > most || tried.contains(&offer.provider) {
            continue;
        }
        tried.push(offer.provider.clone());
        match try_pay_out(wallet, &offer, record).await? {
            Ok(paying) => return Ok(paying),
            Err(e) if !rose => last = e,
            Err(e) => tracing::info!(provider = %offer.provider, "paying out failed: {e}"),
        }
    }
    Err(last)
}

/// The quote of paying out as `asked` through the provider at `url`, called
/// `name`, whose own quote is `quote`: all the notes at the hub pay, fitted
/// to them, if no amount was asked. Refused if it costs more than it may.
pub async fn offer<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    asked: &Asked,
    (url, name): (String, Option<String>),
    quote: licash_wallet::PayoutQuote,
) -> Result<PayoutQuote, LicashError> {
    let hub = &asked.hub;
    let mut quote = match asked.amount {
        Some(_) => quote,
        None => fit(wallet, &url, (hub, asked.held), &asked.address, quote).await?,
    };
    // The hub charges on the selected notes, which can exceed the value
    // locked to the provider. Include that fee before consent.
    let selected_fee = wallet.lock_fee(hub, locked(&quote))?;
    quote.lock_fee = quote.lock_fee.max(selected_fee);
    let fee = quote.costs();
    if fee > quote.max_fee {
        return Err(LicashError::invalid(format!(
            "payout costs {fee}, more than {}",
            quote.max_fee
        )));
    }
    Ok(PayoutQuote {
        address: asked.address.clone(),
        amount: quote.amount,
        fee_msat: fee.msat(),
        provider_fee_msat: quote.fee.msat(),
        claim_fee: quote.budget,
        lock_fee_msat: quote.lock_fee.msat(),
        hub: hub.clone(),
        provider: url,
        provider_name: name,
        depth: payout_depth(wallet.network()),
    })
}

/// The quote of `provider` paying out the most the notes `held` at `hub`
/// pay with its fees: from `quote`, fitted again to what the lock spends.
async fn fit<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    provider: &str,
    (hub, held): (&str, Msat),
    address: &str,
    mut quote: licash_wallet::PayoutQuote,
) -> Result<licash_wallet::PayoutQuote, LicashError> {
    let mut best: Option<licash_wallet::PayoutQuote> = None;
    let mut short = None;
    for _ in 0..FIT_ROUNDS {
        let amount = match wallet.lock_fee(hub, locked(&quote)) {
            Ok(lock_fee) => {
                let spends = locked(&quote).saturating_add(lock_fee);
                // On Bitcoin, in whole sat.
                let room = held.saturating_sub(spends).sat_floor();
                if best.as_ref().is_none_or(|b| b.amount < quote.amount) {
                    best = Some(quote.clone());
                }
                quote.amount + room
            }
            Err(licash_wallet::Error::Insufficient { needed, available }) => {
                short = Some(licash_wallet::Error::Insufficient { needed, available });
                let over = needed.saturating_sub(available).sat_ceil().max(1);
                quote.amount.saturating_sub(over)
            }
            Err(e) => return Err(e.into()),
        };
        // No more to find: what fits already pays as much.
        let fitting = best.as_ref().is_some_and(|b| b.amount >= amount);
        if amount == quote.amount || amount == 0 || fitting {
            break;
        }
        let asked = wallet.payout_quote(
            provider,
            hub,
            address,
            amount,
            max_fee(amount),
            claim_rate(),
        );
        quote = match asked.await {
            Ok(quote) => quote,
            // Past what the provider pays out, say.
            Err(e) if best.is_some() => {
                tracing::debug!(amount, %e, "paying out all: no more");
                break;
            }
            Err(e) => return Err(e.into()),
        };
    }
    match (best, short) {
        (Some(best), _) => Ok(best),
        (None, Some(short)) => Err(short.into()),
        (None, None) => Err(insufficient(held)),
    }
}

/// The hub's fee on the lock of `payout`, once made.
pub fn lock_fee<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    payout: &Payout,
) -> Result<Msat, LicashError> {
    let Some(id) = &payout.lock else {
        return Ok(Msat::ZERO);
    };
    let locks = wallet.locks()?;
    Ok(locks
        .iter()
        .find(|l| &l.id == id)
        .map_or(Msat::ZERO, |l| l.fee))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_spans_the_providers_and_stops_at_what_the_notes_pay() {
        let each = [(38_400, 10_000_000), (50_000, 20_000_000)];
        let range = |held| span(&each, held);
        let both = PayoutRange {
            least: 38_400,
            most: 20_000_000,
        };
        assert_eq!(range(30_000_000), Some(both));
        // No more than all the notes pay.
        let held = range(100_000).unwrap();
        assert_eq!((held.least, held.most), (38_400, 100_000));
        // Notes that pay less than the least pay nothing out.
        assert_eq!(range(38_399), None);
        assert_eq!(range(0), None);
        // No provider pays out from there.
        assert_eq!(span(&[], 30_000_000), None);
    }

    #[test]
    fn providers_refusing_say_why_no_one_pays_out() {
        use licash_wallet::Error as E;
        let outside = |least, most| E::OutsideRange {
            provider: "p".into(),
            least,
            most,
            asked: 5_000,
        };
        let ends = || E::ContractEndsSoon { hub: "h".into() };
        let said = |refused: &[E]| no_provider_because(5_000, refused);
        // The widest range of those that refused for it.
        match said(&[outside(38_400, 1_000_000), outside(32_300, 900_000)]) {
            LicashError::OutsideRange { least, most } => {
                assert_eq!((least, most), (32_300, 1_000_000))
            }
            other => panic!("{other:?}"),
        }
        // A contract ending too soon is the one to renew, whatever the range.
        assert!(matches!(
            said(&[outside(38_400, 1_000_000), ends()]),
            LicashError::ContractEndsSoon { hub } if hub == "h"
        ));
        // Nothing said: as before.
        let none = said(&[E::Invalid("down".into())]);
        assert!(
            matches!(none, LicashError::Invalid { reason } if reason.contains("no swap provider"))
        );
    }
}
