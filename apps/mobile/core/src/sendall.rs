//! Paying all the notes at one hub to a payment code: which hub, and the
//! amount that leaves the least behind once its fee is paid. Over the SDK's
//! wallet on any transport, for the native wallet (`crate::Wallet`) and the
//! browser's to share.
//!
//! Only the notes at one hub are spent, never swapped from another. A
//! payment with no change makes just one output. Try that exact amount
//! first, then fit a smaller payment if the notes cannot be spent together.

use licash_wallet::{HubId, Msat, PaymentCode, Transport, Wallet};

use crate::{insufficient, payouts, LicashError};

/// The most amounts tried, each from the fee the last paid.
const ROUNDS: usize = 8;

/// All the notes at `hub` pay to a code: `amount`, and `fee` on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct All {
    pub hub: String,
    pub amount: Msat,
    pub fee: Msat,
}

/// What paying all the notes the wallet holds at one hub the code names,
/// the one holding the most, takes: `amount` in millisatoshis, the most the
/// notes pay with the fee. Refused if the code asks for an amount
/// already, names no hub the wallet trusts, or its notes pay no fee.
pub fn all<T: Transport>(wallet: &Wallet<T>, code: &PaymentCode) -> Result<All, LicashError> {
    code.check(wallet.network())?;
    let Some(licash) = &code.licash else {
        return Err(LicashError::invalid("not a Licash code"));
    };
    if let Some(asked) = code.amount {
        return Err(LicashError::invalid(format!(
            "the code asks for {asked}: nothing to choose"
        )));
    }
    let mut richest: Option<(String, Msat)> = None;
    for (url, info) in wallet.hubs()? {
        if !licash.hubs.contains(&HubId::of(&info.address)) {
            continue;
        }
        let held = payouts::held(wallet, &url)?;
        if richest.as_ref().is_none_or(|(_, most)| held > *most) {
            richest = Some((url, held));
        }
    }
    let Some((hub, held)) = richest else {
        return Err(LicashError::invalid(
            "no hub the code names is one you trust",
        ));
    };
    let (amount, fee) = fit(wallet, &hub, held)?;
    Ok(All { hub, amount, fee })
}

/// The most of `held` a payment at `hub` pays with its fee: from
/// a first guess that surely fits, then each time what the fee paid leaves
/// added, until nothing whole is left; shortened where the notes lack.
/// The best that fitted, as the fee is not exactly a function of the
/// amount (it counts the notes made).
fn fit<T: Transport>(
    wallet: &Wallet<T>,
    hub: &str,
    held: Msat,
) -> Result<(Msat, Msat), LicashError> {
    let (_, info) = wallet
        .hubs()?
        .into_iter()
        .find(|(url, _)| url == hub)
        .ok_or_else(|| LicashError::invalid(format!("no hub trusted is {hub}")))?;
    let spending = wallet.code_spending(&info);
    let exact = held.saturating_sub(spending.due(1));
    if !exact.is_zero() {
        match wallet.send_fee(hub, exact) {
            Ok(fee) if fee == held.saturating_sub(exact) => return Ok((exact, fee)),
            Ok(_) | Err(licash_wallet::Error::Insufficient { .. }) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let most = spending.due(2);
    let sats = |n: u64| Msat::from_sat(n).unwrap_or(Msat::ZERO);
    let mut amount = sats(held.saturating_sub(most).sat_floor());
    let mut best: Option<(Msat, Msat)> = None;
    for _ in 0..ROUNDS {
        if amount.is_zero() {
            break;
        }
        let next = match wallet.send_fee(hub, amount) {
            Ok(fee) if amount.saturating_add(fee) <= held => {
                if best.is_none_or(|(b, _)| b < amount) {
                    best = Some((amount, fee));
                }
                let room = held.saturating_sub(amount).saturating_sub(fee);
                amount.saturating_add(sats(room.sat_floor()))
            }
            // The fee left less than the amount: shortened by what it lacks.
            Ok(fee) => {
                let over = amount.saturating_add(fee).saturating_sub(held);
                amount.saturating_sub(sats(over.sat_ceil().max(1)))
            }
            Err(licash_wallet::Error::Insufficient { needed, available }) => {
                let over = needed.saturating_sub(available).sat_ceil().max(1);
                amount.saturating_sub(sats(over))
            }
            Err(e) => return Err(e.into()),
        };
        // Nothing more to find: what fits already pays as much.
        if next == amount || best.is_some_and(|(b, _)| b >= next) {
            break;
        }
        amount = next;
    }
    best.ok_or_else(|| insufficient(held))
}
