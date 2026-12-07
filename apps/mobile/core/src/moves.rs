//! Notes moved between the wallet's own hubs, through a swap provider: the
//! provider takes the wallet's lock at one hub and locks as much to it at
//! the other, less its fee. What a move is asked of, how it is quoted and
//! fitted to all of a hub's notes, and taken with a provider after another
//! that fails before any lock is made: over the SDK's wallet on any
//! transport, for the native wallet (`crate::Wallet`) and the browser's to
//! share; how the providers are found is the app's.

use licash_wallet::{Msat, Swap, SwapLimits, SwapQuote, SwapState, Transport};

use crate::{history::swap_activity, insufficient, Activity, LicashError, MoveQuote};

/// Rounds of asking a provider again to fit a move of all the notes at a
/// hub to what its lock spends there.
const FIT_ROUNDS: usize = 4;

/// A move asked for.
pub struct Asked {
    pub from: String,
    pub to: String,
    pub held: Msat,
    pub amount: Option<Msat>,
    /// What the providers are asked to move first: `amount`, else all the
    /// notes at `from` less the usual fee.
    pub first: Msat,
}

/// The move of `amount_msat` (all the notes at `from`, if none) from hub
/// `from` to hub `to`, both trusted: refused if they are one, or `from`
/// holds nothing to move.
pub fn asked<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    from: &str,
    to: &str,
    amount_msat: Option<u64>,
) -> Result<Asked, LicashError> {
    let amount = amount_msat.map(crate::msat);
    if from == to {
        return Err(LicashError::invalid("a move is between two hubs"));
    }
    crate::payouts::held(wallet, to)?;
    let held = crate::payouts::held(wallet, from)?;
    let first = amount.unwrap_or_else(|| held.saturating_sub(SwapLimits::usual(held).fee));
    if first.is_zero() {
        return Err(insufficient(held));
    }
    Ok(Asked {
        from: from.to_owned(),
        to: to.to_owned(),
        held,
        amount,
        first,
    })
}

/// The quote of moving as `asked` through the provider at `url`, called
/// `name`, whose own quote is `quote`: all the notes `held` at `from` move,
/// fitted to them, if no amount was asked.
pub async fn offer<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    asked: &Asked,
    (url, name): (String, Option<String>),
    quote: SwapQuote,
) -> Result<MoveQuote, LicashError> {
    let (from, to) = (&asked.from, &asked.to);
    let quote = match asked.amount {
        Some(_) => quote,
        None => fit(wallet, &url, (from, to), asked.held, quote).await?,
    };
    let lock_fee = wallet.lock_fee(from, quote.amount.saturating_add(quote.fee))?;
    Ok(MoveQuote {
        from: from.clone(),
        to: to.clone(),
        amount_msat: quote.amount.msat(),
        fee_msat: quote.fee.saturating_add(lock_fee).msat(),
        lock_fee_msat: lock_fee.msat(),
        margin: quote.margin,
        provider: url,
        provider_name: name,
    })
}

/// The quote of `provider` moving the most the notes `held` at `from` pay
/// with its fees: from `quote`, asked again to fit what the lock spends.
async fn fit<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    provider: &str,
    (from, to): (&str, &str),
    held: Msat,
    mut quote: SwapQuote,
) -> Result<SwapQuote, LicashError> {
    let mut best: Option<SwapQuote> = None;
    let mut short = None;
    for _ in 0..FIT_ROUNDS {
        let locked = quote.amount.saturating_add(quote.fee);
        let amount = match wallet.lock_fee(from, locked) {
            Ok(lock_fee) => {
                let room = held.saturating_sub(locked.saturating_add(lock_fee));
                if best.as_ref().is_none_or(|b| b.amount < quote.amount) {
                    best = Some(quote.clone());
                }
                quote.amount + room
            }
            Err(licash_wallet::Error::Insufficient { needed, available }) => {
                short = Some(licash_wallet::Error::Insufficient { needed, available });
                let over = needed.saturating_sub(available).max(Msat::from_msat(1));
                quote.amount.saturating_sub(over)
            }
            Err(e) => return Err(e.into()),
        };
        let fitting = best.as_ref().is_some_and(|b| b.amount >= amount);
        if amount == quote.amount || amount.is_zero() || fitting {
            break;
        }
        let asked = wallet.swap_quote(provider, from, to, amount, SwapLimits::usual(amount));
        quote = match asked.await {
            Ok(quote) => quote,
            Err(e) if best.is_some() => {
                tracing::debug!(%amount, %e, "moving all: no more");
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

/// Move as the first of `offers` says, costing at most its fee. If its
/// provider fails before the wallet's notes are locked to it, through the
/// next that costs no more, and so on: never once a lock was made, whose
/// notes come back only once it expires. The move, under way until the
/// wallet holds the notes at the other hub. The caller holds off any other
/// move meanwhile.
pub async fn take<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    offers: &[MoveQuote],
) -> Result<Activity, LicashError> {
    let Some(chosen) = offers.first() else {
        return Err(LicashError::invalid("no move offer to take"));
    };
    let most = chosen.fee_msat;
    let mut last = None;
    for offer in offers.iter().filter(|o| o.fee_msat <= most) {
        let before: Vec<String> = wallet.swaps()?.into_iter().map(|s| s.hash).collect();
        let limits = SwapLimits {
            fee: crate::msat(offer.fee_msat.saturating_sub(offer.lock_fee_msat)),
            margin: offer.margin,
            spare: None,
        };
        // Held to what was confirmed in all, the hub's lock fee too.
        let moving = wallet.swap_within(
            &offer.provider,
            &offer.from,
            &offer.to,
            crate::msat(offer.amount_msat),
            limits,
            Some(crate::msat(most)),
        );
        match moving.await {
            Ok(swap) => return Ok(swap_activity(&swap, lock_fee(wallet, &swap)?)),
            Err(e) => {
                // Newest first: the one this attempt recorded, if any.
                let swaps = wallet.swaps()?;
                let made = swaps.into_iter().find(|s| !before.contains(&s.hash));
                match made {
                    // Under way: it is followed, never replaced.
                    Some(swap) if swap.state == SwapState::Open => {
                        tracing::info!(hash = %swap.hash, "moving, pending: {e}");
                        return Ok(swap_activity(&swap, lock_fee(wallet, &swap)?));
                    }
                    // A lock made: its notes are tied up until it
                    // expires, so the move is not tried again.
                    Some(swap) if swap.lock.is_some() => return Err(e.into()),
                    _ => {
                        tracing::info!(provider = %offer.provider, "moving failed, nothing locked: {e}");
                        // The chosen provider's fee rising is the user's to
                        // accept, said over what failed after.
                        let rose = matches!(last, Some(licash_wallet::Error::FeeRose { .. }));
                        if !rose {
                            last = Some(e);
                        }
                    }
                }
            }
        }
    }
    Err(last.map_or_else(|| LicashError::invalid("no move offer to take"), Into::into))
}

/// The hub's fee on the lock of `swap`, once made.
pub fn lock_fee<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    swap: &Swap,
) -> Result<Msat, LicashError> {
    let Some(id) = &swap.lock else {
        return Ok(Msat::ZERO);
    };
    let locks = wallet.locks()?;
    Ok(locks
        .iter()
        .find(|l| &l.id == id)
        .map_or(Msat::ZERO, |l| l.fee))
}
