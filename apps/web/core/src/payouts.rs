//! Notes paid out to addresses on Bitcoin, as the Android core does it
//! (`licash_mobile::payouts`: the rules and the quotes), here asking the
//! swap providers the wallet is given (the person's, the deploy's, those
//! announced on Nostr) rather than finding them on relays, and following the
//! payouts under way on the chain source's Esplora: the provider's coin is
//! claimed once confirmed, and the claim broadcast through it.

use licash_mobile::history::payout_activity;
use licash_mobile::payouts::{self as shared, claim_rate, max_fee, Asked};
use licash_wallet::{PayoutState, ProviderKind, ProviderOffer, Transport, Wallet};

use crate::{
    esplora::{Esplora, Wire},
    views::*,
};

/// The providers' quotes of paying out as `asked`, in the order the market
/// ranks them ([`licash_wallet::Wallet::rank_offers`]): each that pays it
/// out, as it answers now, and what those that refused it said of it.
async fn found<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    asked: &Asked,
) -> Result<(Vec<licash_wallet::PayoutQuote>, Vec<licash_wallet::Error>), Failure> {
    let mut found = Vec::new();
    let mut refused = Vec::new();
    for provider in providers {
        let quote = wallet.payout_quote(
            provider,
            &asked.hub,
            &asked.address,
            asked.first,
            max_fee(asked.first),
            claim_rate(),
        );
        // One that does not pay it out, or does not answer, is left out.
        match quote.await {
            Ok(quote) => found.push(quote),
            Err(e) => refused.push(e),
        }
    }
    let amount = licash_wallet::Msat::from_sat(asked.first).unwrap_or(licash_wallet::Msat::MAX);
    let offer = |q: &licash_wallet::PayoutQuote| ProviderOffer::payout(&q.provider, q);
    let ranked = wallet.rank_providers(ProviderKind::Payout, &asked.hub, amount, found, offer)?;
    Ok((ranked, refused))
}

/// What paying `amount` (all the notes there pay, if none) to `address`
/// costs from notes at `hub`, else the hub holding the most, through each
/// provider that pays it out, in the order the market ranks them: refused if
/// none does.
pub async fn offers<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    address: &str,
    amount: Option<u64>,
    hub: Option<String>,
) -> Result<Vec<PayoutQuote>, Failure> {
    let asked = shared::asked(wallet, address, amount, hub)?;
    let mut offers = Vec::new();
    let (found, refused) = found(wallet, providers, &asked).await?;
    for quote in found {
        let provider = (quote.provider.clone(), None);
        // One that cannot be fitted is left out.
        if let Ok(offer) = shared::offer(wallet, &asked, provider, quote).await {
            offers.push(offer);
        }
    }
    if offers.is_empty() {
        return Err(shared::no_provider_because(asked.first, &refused).into());
    }
    Ok(offers)
}

/// The first of [`offers`]: the one to prefer.
pub async fn quote<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    address: &str,
    amount: Option<u64>,
    hub: Option<String>,
) -> Result<PayoutQuote, Failure> {
    let offers = offers(wallet, providers, address, amount, hub).await?;
    Ok(offers.into_iter().next().expect("some offers"))
}

/// The least and the most paid out to `address` from `hub`, else the hub
/// holding the most, by the providers' own terms: none if none pays out from
/// there.
pub async fn range<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    address: &str,
    hub: Option<String>,
) -> Result<Option<PayoutRange>, Failure> {
    let hub = shared::hub_of(wallet, hub)?;
    let mut infos = Vec::new();
    for provider in providers {
        if let Ok(info) = wallet.provider_info(provider).await {
            infos.push(info);
        }
    }
    Ok(shared::range(wallet, &infos, &hub, address)?)
}

/// Pay out as `quote` says, costing at most its fee: the payout, under way
/// until [`follow`] finds its claim confirmed.
pub async fn pay_out<T: Transport>(
    wallet: &Wallet<T>,
    quote: &PayoutQuote,
) -> Result<Activity, Failure> {
    let ticketed = shared::ticketed(wallet, quote).await?;
    let payout = wallet.payout(&ticketed).await?;
    Ok(payout_activity(&payout, shared::lock_fee(wallet, &payout)?))
}

/// Whether any payout is under way: to follow on the chain.
pub fn under_way<T: Transport>(wallet: &Wallet<T>) -> Result<bool, Failure> {
    Ok(wallet
        .payouts()?
        .iter()
        .any(|p| matches!(p.state, PayoutState::Open | PayoutState::Claimed)))
}

/// Take the payouts under way on, reading Bitcoin through `chain`: claim each
/// provider's coin once confirmed, then broadcast the claims of those not
/// done, again each time, as a claim dropped loses its coin once it times
/// out. The chain's height, and whether any is under way still.
pub async fn follow<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
) -> Result<(Option<u32>, bool), Failure> {
    let followed = wallet.follow_payouts(chain).await;
    // Whatever the follow made, even if it failed after.
    for claim in wallet.payout_claims()? {
        let _ = chain.broadcast(&claim).await;
    }
    let (payouts, _pending) = followed?;
    let more = payouts
        .iter()
        .any(|p| matches!(p.state, PayoutState::Open | PayoutState::Claimed));
    Ok((chain.cached_tip(), more))
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    fn wallet(dir: &tempfile::TempDir) -> Wallet<Fake> {
        Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_wallet_with_no_notes_pays_nothing_out_and_follows_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        // An existing wallet has no payouts: nothing is followed.
        assert!(!under_way(&wallet).unwrap());
        assert!(wallet.payouts().unwrap().is_empty());
        let providers = ["https://provider.test".to_string()];
        let address = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080";
        for refused in [
            quote(&wallet, &providers, address, Some(5_000), None)
                .await
                .map(|_| ()),
            offers(&wallet, &providers, address, None, None)
                .await
                .map(|_| ()),
            range(&wallet, &providers, address, None).await.map(|_| ()),
        ] {
            let refused = refused.unwrap_err().json();
            assert_eq!(refused["kind"], "invalid");
            assert_eq!(refused["message"], "no hub trusted holds notes");
        }
    }
}
