//! A vault paid for with notes: for a wallet with no coin on Bitcoin to
//! open one with, a payout of notes to her own address through a swap
//! provider makes the coin, and the contract opens on it once her wallet
//! found it ([`licash_contracts::holder::paid`], carried on by the worker's
//! rounds with the others). The desktop host's `paid_contract_quote` and
//! `open_paid_contract`, as the Android core answers them
//! (`apps/mobile/core/src/wallet/contracts.rs`), asking the swap providers
//! the web wallet is given.

use licash_contracts::holder::{self, Ask};
use licash_mobile::{
    contracts::{self, PaidContract, PaidContractQuote},
    payouts::{claim_rate, richest, ticketed},
};
use licash_wallet::{Transport, Wallet};

use crate::views::Failure;

/// What the coin that pays for a vault at `hub` costs, as `ask`ed: notes at
/// `from` (by default the hub holding the most) paid out to her own address
/// through the provider that asks least, a coin worth the price and a small
/// part of it hers, or `worth` sat at least. The smallest vault of `cap` at
/// least (by default, the smallest), closing `blocks` from now (by default,
/// half a year, within what the hub allows).
pub async fn quote<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    (hub, from): (&str, Option<String>),
    (cap, blocks, worth): (Option<u64>, Option<u32>, Option<u64>),
) -> Result<PaidContractQuote, Failure> {
    let (hub, terms) = contracts::contracting_hub(wallet, hub)?;
    let cap = cap
        .map(|c| u32::try_from(c).map_err(|_| Failure::invalid(format!("a cap of {c}"))))
        .transpose()?;
    let ask = Ask {
        blocks: blocks.unwrap_or(terms.range.suggested_blocks()),
        max_price: u64::MAX,
        cap,
        inbound: 0,
        deposit: None,
        setup: None,
    };
    // As large as a provider pays out at least, the rest hers.
    let to = wallet.fallback_address()?.to_string();
    let source = match &from {
        Some(from) => from.clone(),
        None => richest(wallet)?,
    };
    let floor = least(wallet, providers, &source, &to).await?;
    let floor = floor.unwrap_or(0).max(worth.unwrap_or(0));
    let coin = holder::paid::coin(wallet, &hub, ask.clone(), floor)
        .await
        .map_err(|e| Failure::from(contracts::unavailable(e)))?;
    let payout = crate::payouts::quote(wallet, providers, &coin.to, Some(coin.value), from).await?;
    Ok(PaidContractQuote {
        hub,
        blocks: ask.blocks,
        least: cap.map(u64::from),
        value: coin.value,
        price: coin.price,
        cap: u64::from(coin.fit.cap),
        funded: u64::from(coin.fit.funded),
        payout,
    })
}

/// The least a provider of `providers` pays out to `address` from `hub`, by
/// its own terms: none if none answering pays out from there.
async fn least<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    hub: &str,
    address: &str,
) -> Result<Option<u64>, Failure> {
    let mut least: Option<u64> = None;
    for provider in providers {
        // One that does not answer is left out.
        let Ok(info) = wallet.provider_info(provider).await else {
            continue;
        };
        if let Some(one) = wallet.payout_least(&info, hub, address, claim_rate())? {
            least = Some(least.map_or(one, |l| l.min(one)));
        }
    }
    Ok(least)
}

/// Pay for a vault as `quote` says, costing at most its payout's fee: the
/// payout made, under way as any, and the vault opened on its coin by the
/// rounds once the wallet found it; should it not, the coin stays the
/// wallet's. Refused if the hub's terms changed since: to be quoted again.
pub async fn open<T: Transport>(
    wallet: &Wallet<T>,
    quote: &PaidContractQuote,
) -> Result<PaidContract, Failure> {
    let (hub, _) = contracts::contracting_hub(wallet, &quote.hub)?;
    let ask = Ask {
        blocks: quote.blocks,
        max_price: quote.price,
        cap: quote.least.and_then(|c| u32::try_from(c).ok()),
        inbound: 0,
        deposit: None,
        setup: None,
    };
    // The coin quoted, of the contract quoted: the hub's terms the same.
    let coin = holder::paid::coin_worth(wallet, &hub, ask, quote.value)
        .await
        .map_err(|e| Failure::from(contracts::unavailable(e)))?;
    let fitted = (u64::from(coin.fit.cap), u64::from(coin.fit.funded));
    if fitted != (quote.cap, quote.funded) || coin.to != quote.payout.address {
        return Err(Failure::invalid(format!(
            "a coin of {} sat now opens a contract of {} sat, not {}: ask again",
            quote.value, fitted.0, quote.cap
        )));
    }
    let ticketed = ticketed(wallet, &quote.payout).await?;
    let paid = holder::paid::pay(wallet, wallet.path(), &coin, &ticketed)
        .await
        .map_err(|e| Failure::from(contracts::unavailable(e)))?;
    Ok(PaidContract {
        ticket: paid.ticket,
        hub,
        value: paid.value,
    })
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    /// A wallet that uses no hub quotes none and opens none: the same
    /// refusals as the desktop's, before any provider is asked.
    #[tokio::test]
    async fn a_wallet_with_no_hub_is_quoted_and_opens_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        let providers = ["https://provider.test".to_string()];
        let refused = quote(
            &wallet,
            &providers,
            ("https://nowhere.test", None),
            (None, None, None),
        )
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("no hub you use"), "{refused}");
        let asked = PaidContractQuote {
            hub: "https://nowhere.test".into(),
            blocks: 1_000,
            least: None,
            value: 10_000,
            price: 9_000,
            cap: 4_096,
            funded: 1_000,
            payout: licash_mobile::PayoutQuote {
                address: "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080".into(),
                amount: 10_000,
                fee_msat: 0,
                provider_fee_msat: 0,
                claim_fee: 0,
                lock_fee_msat: 0,
                hub: "https://nowhere.test".into(),
                provider: "https://provider.test".into(),
                provider_name: None,
                depth: 1,
            },
        };
        let refused = open(&wallet, &asked).await.unwrap_err();
        assert!(refused.to_string().contains("no hub you use"), "{refused}");
        assert!(wallet.payouts().unwrap().is_empty());
        assert!(contracts::paid(wallet.path()).unwrap().is_empty());
    }
}
