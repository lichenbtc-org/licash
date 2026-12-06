//! Notes moved between the wallet's own hubs through a swap provider, as the
//! Android core does it (`licash_mobile::moves`: the rules, the quotes and
//! taking a move), here asking the swap providers the wallet is given rather
//! than finding them on relays.

use licash_mobile::moves::{self as shared};
use licash_mobile::MoveQuote;
use licash_wallet::{ProviderKind, ProviderOffer, SwapLimits, Transport, Wallet};

use crate::views::*;

/// What moving `amount_msat` (all the notes at `from` less the usual fee,
/// if none) from hub `from` to hub `to` costs through each of `providers`
/// that moves it, those it moved through before first, then the cheapest:
/// refused if none does.
pub async fn offers<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    from: &str,
    to: &str,
    amount_msat: Option<u64>,
) -> Result<Vec<MoveQuote>, Failure> {
    let asked = shared::asked(wallet, from, to, amount_msat)?;
    // A quote judges a lock by the height its hubs last said they followed:
    // each is asked again what it says first. A hub that does not answer
    // keeps what it said.
    let _ = wallet.refresh_hub(from).await;
    let _ = wallet.refresh_hub(to).await;
    let limits = SwapLimits::usual(asked.first);
    let mut found = Vec::new();
    for url in providers {
        if let Ok(quote) = wallet.swap_quote(url, from, to, asked.first, limits).await {
            found.push((url.clone(), quote));
        }
    }
    let offer = |(url, quote): &(String, licash_wallet::SwapQuote)| ProviderOffer::swap(url, quote);
    let scope = format!(
        "{}>{}",
        from.trim_end_matches('/'),
        to.trim_end_matches('/')
    );
    let found = wallet.rank_providers(ProviderKind::Swap, &scope, asked.first, found, offer)?;
    let mut offers = Vec::new();
    for (url, quote) in found {
        // One that cannot be fitted is left out.
        if let Ok(offer) = shared::offer(wallet, &asked, (url, None), quote).await {
            offers.push(offer);
        }
    }
    if offers.is_empty() {
        return Err(Failure::invalid(format!(
            "no swap provider found moves {} from {from} to {to} now",
            asked.first
        )));
    }
    Ok(offers)
}

/// Move as the first of `offers` says, costing at most its fee: the move,
/// under way until the wallet holds the notes at the other hub.
pub async fn take<T: Transport>(
    wallet: &Wallet<T>,
    offers: &[MoveQuote],
) -> Result<Activity, Failure> {
    Ok(shared::take(wallet, offers).await?)
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    #[tokio::test]
    async fn a_move_needs_two_hubs_the_wallet_trusts_and_holds_nothing_without_them() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        let providers = ["https://provider.test".to_string()];
        let said = |result: Result<Vec<MoveQuote>, Failure>| {
            let refused = result.unwrap_err().json();
            assert_eq!(refused["kind"], "invalid");
            refused["message"].as_str().unwrap().to_owned()
        };
        let one = offers(
            &wallet,
            &providers,
            "https://a.test",
            "https://a.test",
            None,
        )
        .await;
        assert_eq!(said(one), "a move is between two hubs");
        let none = offers(
            &wallet,
            &providers,
            "https://a.test",
            "https://b.test",
            Some(5_000),
        )
        .await;
        assert_eq!(said(none), "no hub trusted is https://b.test");
        // Nothing held, nothing shown, as the page reads it.
        assert!(licash_mobile::holdings::holdings(&wallet)
            .unwrap()
            .is_empty());
        assert!(licash_mobile::holdings::visited(&wallet)
            .unwrap()
            .is_empty());
        assert!(licash_mobile::holdings::notes(&wallet).unwrap().is_empty());
        let taken = take(&wallet, &[]).await.unwrap_err().json();
        assert_eq!(taken["message"], "no move offer to take");
    }
}
