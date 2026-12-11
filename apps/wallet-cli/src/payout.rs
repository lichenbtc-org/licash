//! `licash-wallet pay` to an address on Bitcoin, and `history --kind payouts`: notes
//! paid out to an address on Bitcoin through a swap provider, which locks a
//! coin on chain for the wallet's lock, and the wallet's claims of those
//! coins.

use anyhow::{bail, Context};
use bitcoin::FeeRate;
use licash_chain_client::Source;
use licash_nostr::{
    wallet::{payout_providers, Announcements},
    Route,
};
use licash_transport::Http;
use licash_wallet::{Msat, Payout, PayoutQuote, PayoutState, Wallet};
use serde_json::json;

use crate::{onchain, say, show};

/// The payout's costs at most on top of its amount by default: 1% and
/// this, in sat, room for the coin's claim at a few times the fee rate.
const USUAL_MAX_FEE: u64 = 2_000;

/// What a payout of `amount` sat costs at most by default: 1% and
/// [`USUAL_MAX_FEE`].
pub(crate) fn usual_max_fee(amount: u64) -> Msat {
    Msat::from_sat((amount / 100).saturating_add(USUAL_MAX_FEE)).unwrap_or(Msat::MAX)
}

pub(crate) fn source(chain: &str) -> anyhow::Result<Source> {
    chain.parse().context("--chain")
}

/// The provider to pay out through: at its URL, or the one announced on
/// relays, reached through a route, asking least.
pub enum Provider {
    At(String),
    Announced(Vec<String>, Route),
}

/// Pay `amount` to `to` from notes at `from` through `provider`, the
/// claim budgeted at `fee_rate` or the chain's estimate, and take the
/// payout on once. Of providers announced, the next within the fees is
/// tried while one fails before its lock is made, as the app does. With
/// `any`, `from` only prices the payout: one the notes there cannot pay is
/// paid from the hubs that do together ([`from_any`]).
pub async fn pay(
    wallet: &Wallet<Http>,
    chain: &str,
    (provider, from, to): (Provider, &str, &str),
    amount: u64,
    (max_fee, fee_rate): (Option<Msat>, Option<u64>),
    (ask, json): (bool, bool),
    any: bool,
) -> anyhow::Result<()> {
    let source = source(chain)?;
    let rate = onchain::rate(&source, fee_rate).await?;
    let max_fee = max_fee.unwrap_or(usual_max_fee(amount));
    let quotes = quotes(wallet, provider, (from, to), amount, (max_fee, rate), json).await?;
    // One costing more than the limit was asked about already.
    let (first, costs) = (&quotes[0], quotes[0].costs());
    if costs <= max_fee {
        let what = format!(
            "Paying {} sat to {to} through {} from {from} costs {} in fees",
            say::grouped(amount),
            first.provider,
            say::fee_of(costs, Msat::sats(amount))
        );
        crate::pay::go_ahead(&what, costs, max_fee, ask, json)?;
    }
    let made = || -> anyhow::Result<Vec<Payout>> { Ok(wallet.payouts()?) };
    let before: Vec<String> = made()?.into_iter().map(|p| p.hash).collect();
    let locks = crate::parts::ids(wallet)?;
    let mut failed = None;
    for quote in &quotes {
        let quote = &match any {
            true => from_any(wallet, quote, to, amount, (max_fee, rate), json).await?,
            false => quote.clone(),
        };
        let payout = match wallet.payout(quote).await {
            // Asked again, its fee risen: quoted again within it, if accepted.
            Err(e @ licash_wallet::Error::FeeRose { .. }) => {
                let max_fee = crate::accept_raise(e, json)?;
                let (provider, from) = (&quote.provider, &quote.from);
                let again = match quote.parts.is_empty() {
                    true => {
                        wallet
                            .payout_quote(provider, from, to, amount, max_fee, rate)
                            .await
                    }
                    false => {
                        wallet
                            .payout_quote_from_any(provider, to, amount, max_fee, rate)
                            .await
                    }
                };
                wallet.payout(&again?).await?
            }
            Err(e) => {
                // A lock made (or perhaps made): the payout stands, to be
                // taken on, not made again elsewhere.
                let locked =
                    (made()?.into_iter()).any(|p| p.lock.is_some() && !before.contains(&p.hash));
                if locked {
                    return Err(e.into());
                }
                tracing::info!(provider = %quote.provider, "paying out failed, nothing locked: {e}");
                failed.get_or_insert(e);
                continue;
            }
            Ok(payout) => payout,
        };
        if let PayoutState::Failed(reason) = &payout.state {
            show(json, payout_json(&payout), payout_line(&payout));
            bail!("the payout failed ({reason}): its lock, if made, returns once expired");
        }
        let payout = follow(wallet, &source, &payout.hash).await?;
        let parts = crate::parts::since(wallet, &locks)?;
        let mut shown = payout_json(&payout);
        crate::parts::add_json(&mut shown, &parts);
        show(
            json,
            shown,
            format!(
                "{}{}\n`licash-wallet resume --chain` carries it on until done",
                payout_line(&payout),
                crate::parts::text(&parts)
            ),
        );
        return Ok(());
    }
    Err(failed.context("no provider pays out")?.into())
}

/// `quote`, if the notes at its hub pay it, else the quote of paying it
/// from the hubs that do together ([`Wallet::payout_quote_from_any`]), its
/// fees within `max_fee` or the larger fee agreed to.
async fn from_any(
    wallet: &Wallet<Http>,
    quote: &PayoutQuote,
    to: &str,
    amount: u64,
    (max_fee, rate): (Msat, FeeRate),
    json: bool,
) -> anyhow::Result<PayoutQuote> {
    let at = quote.from.trim_end_matches('/');
    let held = (wallet.balance()?.into_iter())
        .find(|b| b.hub.trim_end_matches('/') == at)
        .map_or(Msat::ZERO, |b| b.available);
    if held >= quote.costs().saturating_add(Msat::sats(amount)) {
        return Ok(quote.clone());
    }
    let quoting =
        |max_fee| wallet.payout_quote_from_any(&quote.provider, to, amount, max_fee, rate);
    Ok(match quoting(max_fee.max(quote.costs())).await {
        Err(e @ licash_wallet::Error::FeeRose { .. }) => {
            quoting(crate::accept_raise(e, json)?).await?
        }
        quote => quote?,
    })
}

/// The quote of paying `amount` to `to` from notes at `from` through
/// `provider`, within `max_fee`, the claim budgeted at `rate`
/// ([`quotes`]'s first).
pub(crate) async fn quote(
    wallet: &Wallet<Http>,
    provider: Provider,
    (from, to): (&str, &str),
    amount: u64,
    (max_fee, rate): (Msat, FeeRate),
    json: bool,
) -> anyhow::Result<PayoutQuote> {
    let mut quotes = quotes(wallet, provider, (from, to), amount, (max_fee, rate), json).await?;
    Ok(quotes.swap_remove(0))
}

/// The quotes of paying `amount` to `to` from notes at `from` through
/// `provider`, within `max_fee`, the claim budgeted at `rate`, the one to
/// pay through first: a provider's at its URL asked again within a risen
/// fee, if accepted; of those announced, each within it in the order
/// [`payout_providers`] ranks them, else the first ranked beyond it, if
/// agreed.
/// Never empty.
async fn quotes(
    wallet: &Wallet<Http>,
    provider: Provider,
    (from, to): (&str, &str),
    amount: u64,
    (max_fee, rate): (Msat, FeeRate),
    json: bool,
) -> anyhow::Result<Vec<PayoutQuote>> {
    Ok(match provider {
        Provider::At(url) => {
            let quoting = |max_fee| wallet.payout_quote(&url, from, to, amount, max_fee, rate);
            vec![match quoting(max_fee).await {
                Err(e @ licash_wallet::Error::FeeRose { .. }) => {
                    quoting(crate::accept_raise(e, json)?).await?
                }
                quote => quote?,
            }]
        }
        Provider::Announced(relays, route) => {
            let relays = relays_or_hubs(wallet, relays)?;
            let limits = (max_fee, rate);
            let found = payout_providers(wallet, &relays, &route, (from, to), amount, limits);
            let found = found.await?;
            let Some(first) = found.first() else {
                // None within it: the first ranked beyond it, if agreed.
                let any = (Msat::MAX, rate);
                let found = payout_providers(wallet, &relays, &route, (from, to), amount, any);
                let found = found.await?.into_iter().next();
                let Some(found) = found else {
                    let announced = Provider::Announced(relays, route);
                    let why = why_none(wallet, &announced, (from, to), rate).await;
                    bail!("no provider announced pays {amount} sat out from {from}{why}");
                };
                let costs = found.quote.costs();
                let what = format!(
                    "Paying {} sat to {to} through {} from {from} costs {} in fees",
                    say::grouped(amount),
                    found.url,
                    say::fee_of(costs, Msat::sats(amount))
                );
                crate::pay::go_ahead(&what, costs, max_fee, false, json)?;
                let quote = wallet.payout_quote(&found.url, from, to, amount, costs, rate);
                return Ok(vec![quote.await?]);
            };
            let costs = first.quote.costs();
            tracing::info!(provider = %first.url, %costs, "provider found");
            found.into_iter().map(|p| p.quote).collect()
        }
    })
}

/// The least `provider` pays out to `to`, the wallet's own, from notes at
/// `from`, the claim budgeted at `rate` ([`Wallet::payout_least`]): of
/// those announced, the least any does. A payout to herself raised to it
/// is one a provider makes, as one of what she needs may not be: a coin of
/// a contract's price and her part was refused on Mutinynet, its smallest
/// coin risen with fees. None if no provider says.
pub(crate) async fn least(
    wallet: &Wallet<Http>,
    provider: &Provider,
    (from, to): (&str, &str),
    rate: FeeRate,
) -> anyhow::Result<Option<u64>> {
    let infos = infos(wallet, provider).await?;
    let mut least = None;
    for info in &infos {
        if let Some(one) = wallet.payout_least(info, from, to, rate)? {
            least = Some(least.map_or(one, |l: u64| l.min(one)));
        }
    }
    Ok(least)
}

/// What `provider` pays out to `to` from notes at `from`, the claim
/// budgeted at `rate`: the least and the most of those announced that pay
/// out from there, by their own terms ([`Wallet::payout_least`],
/// [`Wallet::payout_most`]). None if none does.
pub(crate) async fn range(
    wallet: &Wallet<Http>,
    provider: &Provider,
    (from, to): (&str, &str),
    rate: FeeRate,
) -> anyhow::Result<Option<(u64, u64)>> {
    let mut range: Option<(u64, u64)> = None;
    for info in &infos(wallet, provider).await? {
        let least = wallet.payout_least(info, from, to, rate)?;
        let most = wallet.payout_most(info, from, to, rate)?;
        if let (Some(least), Some(most)) = (least, most) {
            let (l, m) = range.unwrap_or((least, most));
            range = Some((l.min(least), m.max(most)));
        }
    }
    Ok(range)
}

/// The providers' info `provider` names: its own, or those announced.
async fn infos(
    wallet: &Wallet<Http>,
    provider: &Provider,
) -> anyhow::Result<Vec<licash_api::swaps::Info>> {
    Ok(match provider {
        Provider::At(url) => vec![wallet.provider_info(url).await?],
        Provider::Announced(relays, route) => {
            let relays = relays_or_hubs(wallet, relays.clone())?;
            let announced = Announcements::default();
            (announced.refresh(&relays, route, wallet.network().name())).await?;
            announced.infos(wallet, &relays).await?
        }
    })
}

/// Why no provider pays out from `from` to `to`, in words: what
/// they pay out now if some do, else that none does.
async fn why_none(
    wallet: &Wallet<Http>,
    provider: &Provider,
    (from, to): (&str, &str),
    rate: FeeRate,
) -> String {
    // A failure to ask is no reason to say.
    match range(wallet, provider, (from, to), rate).await {
        Ok(Some((least, most))) => format!(
            "; providers pay out {} to {} now",
            say::grouped(least),
            say::sat(most)
        ),
        _ => String::new(),
    }
}

/// `relays`, or those the trusted hubs name if none: refused if neither.
pub(crate) fn relays_or_hubs(
    wallet: &Wallet<Http>,
    relays: Vec<String>,
) -> anyhow::Result<Vec<String>> {
    let relays = match relays {
        relays if !relays.is_empty() => relays,
        _ => licash_nostr::wallet::hub_relays(wallet)?,
    };
    if relays.is_empty() {
        bail!("no relay to find a provider on: name one with --relay, or a provider");
    }
    Ok(relays)
}

/// Take the payout `hash` on, then broadcast the wallet's claims.
async fn follow(wallet: &Wallet<Http>, source: &Source, hash: &str) -> anyhow::Result<Payout> {
    let blocks = onchain::Blocks(source.clone());
    let followed = wallet.follow_payout(hash, &blocks).await;
    broadcast(wallet, source).await?;
    match followed {
        Ok(payout) => Ok(payout),
        Err(licash_wallet::Error::Pending { reason, .. }) => {
            tracing::info!(hash, reason, "payout pending");
            let payouts = wallet.payouts()?;
            Ok(payouts
                .into_iter()
                .find(|p| p.hash == hash)
                .context("the payout is not recorded")?)
        }
        Err(e) => Err(e.into()),
    }
}

/// Broadcast the claims of payouts not done: one the chain refuses is
/// broadcast again next time, as its coin may not be in the chain's view
/// yet.
async fn broadcast(wallet: &Wallet<Http>, source: &Source) -> anyhow::Result<()> {
    for claim in wallet.payout_claims()? {
        match source.broadcast(&claim).await {
            Ok(txid) => tracing::info!(%txid, "claim broadcast"),
            Err(e) => tracing::warn!(txid = %claim.compute_txid(), "claim not broadcast: {e:#}"),
        }
    }
    Ok(())
}

/// Take the payouts under way on, on `source`, and broadcast their claims.
pub async fn follow_all(wallet: &Wallet<Http>, source: &Source) -> anyhow::Result<()> {
    let (_, pending) = wallet
        .follow_payouts(&onchain::Blocks(source.clone()))
        .await?;
    for (hash, reason) in pending {
        tracing::info!(hash, reason, "payout pending");
    }
    broadcast(wallet, source).await
}

/// Pay `amount` out of notes at the richest hub to the wallet's own silent
/// payment address, through the provider announced on its hubs' relays,
/// reached through `route`, asking least within the usual fees: a coin for
/// a forced close's fees. Its claim made as the payouts are followed.
pub async fn for_fees(
    wallet: &Wallet<Http>,
    route: &Route,
    amount: u64,
    rate: bitcoin::FeeRate,
    record: impl FnOnce(&str) -> anyhow::Result<()>,
) -> anyhow::Result<Payout> {
    let balance = wallet.balance()?;
    let from = fees_from(balance.clone(), amount)?;
    let to = wallet.silent_keys().address().to_string();
    // As much as a provider pays out at least: the rest comes back as
    // change.
    let announced = Provider::Announced(Vec::new(), route.clone());
    let least = least(wallet, &announced, (&from, &to), rate).await?;
    let amount = raised(amount, least)?;
    fees_from(balance, amount)?;
    let limits = (usual_max_fee(amount), rate);
    recorded(wallet, route, (&from, &to), amount, limits, record).await
}

/// The most a payout to herself for fees is raised to the least any
/// provider announces it pays out: four times what she needs, or
/// [`RAISED_FLOOR`] if more. Its fee grows with it, paid to a provider
/// that says what its least is: past it, she pays none.
const RAISED_TIMES: u64 = 4;

/// Ten times a provider's least by default (`--payout-min`).
const RAISED_FLOOR: u64 = 100_000;

/// `amount`, a payout to herself for fees, raised to `least`, the least
/// any provider announced it pays out, if within [`RAISED_TIMES`].
fn raised(amount: u64, least: Option<u64>) -> anyhow::Result<u64> {
    let most = amount.saturating_mul(RAISED_TIMES).max(RAISED_FLOOR);
    match least {
        Some(least) if least > most => bail!(
            "no provider announced pays out less than {}, past {} for {} needed",
            crate::say::sat(least),
            crate::say::sat(most),
            crate::say::sat(amount)
        ),
        least => Ok(amount.max(least.unwrap_or(0))),
    }
}

/// The hub to pay `amount` out of for a forced close's fees: the one
/// holding most, refused before a provider is asked or a payout recorded
/// if it holds less than `amount`, as a wallet whose notes are all spent
/// would on every run, a failed payout made each time.
fn fees_from(balance: Vec<licash_wallet::Balance>, amount: u64) -> anyhow::Result<String> {
    let richest = balance.into_iter().max_by_key(|b| b.available);
    let richest = richest.context("no hub to pay at: `licash-wallet hub add URL` trusts one")?;
    if richest.available < Msat::from_sat(amount).unwrap_or(Msat::MAX) {
        bail!(
            "{} needed, {} available at {}, the most at any hub",
            crate::say::sat(amount),
            crate::say::sat(richest.available),
            richest.hub
        );
    }
    Ok(richest.hub)
}

/// Pay `amount` out of notes at `from` to `to` through the provider
/// announced on the wallet's hubs' relays, reached through `route`, asking
/// least within `max_fee`, its claim budgeted at `rate`; refused if it
/// failed at once. Its claim made as the payouts are followed.
pub async fn announced(
    wallet: &Wallet<Http>,
    route: &Route,
    (from, to): (&str, &str),
    amount: u64,
    limits: (Msat, bitcoin::FeeRate),
) -> anyhow::Result<Payout> {
    recorded(wallet, route, (from, to), amount, limits, |_| Ok(())).await
}

/// [`announced`], `record` told the payout's hash before it is made: none
/// made unless recorded.
async fn recorded(
    wallet: &Wallet<Http>,
    route: &Route,
    (from, to): (&str, &str),
    amount: u64,
    (max_fee, rate): (Msat, bitcoin::FeeRate),
    record: impl FnOnce(&str) -> anyhow::Result<()>,
) -> anyhow::Result<Payout> {
    let relays = licash_nostr::wallet::hub_relays(wallet)?;
    if relays.is_empty() {
        bail!("no hub trusted names relays to find a swap provider on");
    }
    let limits = (max_fee, rate);
    let found = payout_providers(wallet, &relays, route, (from, to), amount, limits);
    let found = found.await?.into_iter().next().with_context(|| {
        format!("no provider announced pays {amount} out from {from} within {max_fee} of fees")
    })?;
    record(&found.quote.ticket)?;
    let payout = wallet.payout(&found.quote).await?;
    if let PayoutState::Failed(reason) = &payout.state {
        bail!("the payout failed ({reason}): its lock, if made, returns once expired");
    }
    Ok(payout)
}

/// The payouts, newest first (`resume --chain` takes them on).
pub fn list(wallet: &Wallet<Http>, json: bool) -> anyhow::Result<()> {
    let payouts = wallet.payouts()?;
    let lines: Vec<String> = payouts.iter().map(payout_line).collect();
    show(
        json,
        payouts.iter().map(payout_json).collect(),
        lines.join("\n"),
    );
    Ok(())
}

fn state(state: &PayoutState) -> String {
    match state {
        PayoutState::Open => "open".into(),
        PayoutState::Claimed => "claimed".into(),
        PayoutState::Done => "done".into(),
        PayoutState::Failed(reason) => format!("failed ({reason})"),
        _ => "unknown".into(),
    }
}

fn payout_json(payout: &Payout) -> serde_json::Value {
    json!({
        "hash": payout.hash, "provider": payout.provider, "from": payout.from,
        "address": payout.address, "amount": payout.amount, "budget": payout.budget,
        "fee": crate::say::json_sat(payout.fee), "lock": payout.lock,
        "funding": payout.funding.map(|o| o.to_string()),
        "claim": payout.claim.map(|t| t.to_string()),
        "state": state(&payout.state), "created_at": payout.created_at,
    })
}

fn payout_line(payout: &Payout) -> String {
    format!(
        "{}  payout {}  {}  {} → {}  {}",
        crate::say::when(payout.created_at),
        state(&payout.state),
        crate::say::plus(
            Msat::from_sat(payout.amount).unwrap_or(Msat::MAX),
            Msat::from_sat(payout.budget)
                .unwrap_or(Msat::MAX)
                .saturating_add(payout.fee)
        ),
        payout.from,
        payout.address,
        payout.hash
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash_wallet::Balance;

    /// A payout to herself for fees is raised to the least a provider
    /// pays out, but not to many times what she needs.
    #[test]
    fn a_payout_for_fees_is_raised_to_a_providers_least_within_bounds() {
        assert_eq!(raised(5_000, None).unwrap(), 5_000);
        assert_eq!(raised(5_000, Some(3_000)).unwrap(), 5_000);
        // A provider's default least, twice what she needs.
        assert_eq!(raised(5_000, Some(10_500)).unwrap(), 10_500);
        assert_eq!(raised(5_000, Some(RAISED_FLOOR)).unwrap(), RAISED_FLOOR);
        assert!(raised(5_000, Some(RAISED_FLOOR + 1)).is_err());
        assert_eq!(raised(50_000, Some(200_000)).unwrap(), 200_000);
        assert!(raised(50_000, Some(200_001)).is_err());
        assert!(raised(5_000, Some(u64::MAX)).is_err());
    }

    fn at(hub: &str, available: u64) -> Balance {
        Balance {
            hub: hub.into(),
            available: Msat::sats(available),
            pending: Msat::ZERO,
        }
    }

    /// A forced close's fees are paid out of the hub holding most, and
    /// asked of no provider when it holds less than they need: a wallet
    /// whose notes are spent once made a failed payout on every run.
    #[test]
    fn fees_are_paid_out_of_the_richest_hub_or_not_asked_for() {
        let two = vec![at("http://a.test", 30_000), at("http://b.test", 50_000)];
        assert_eq!(fees_from(two.clone(), 42_000).unwrap(), "http://b.test");
        assert_eq!(fees_from(two.clone(), 50_000).unwrap(), "http://b.test");
        let short = fees_from(two, 50_001).unwrap_err().to_string();
        assert!(
            short.contains("50,000 sat available at http://b.test"),
            "{short}"
        );
        assert!(fees_from(vec![at("http://a.test", 0)], 42_000).is_err());
        assert!(fees_from(Vec::new(), 42_000).is_err());
    }
}
