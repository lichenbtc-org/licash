//! The ways of paying a payment code, as `pay_offers` and `choose_pay_offer`
//! answer them. The web wallet pays at a hub the code names that it trusts
//! and holds enough at, never after a swap bringing what it lacks there
//! first: so there is one way to pay, through no provider, and none through
//! a provider chosen. The view reads the shape the desktop host gives.

use licash_wallet::{Msat, PaymentCode, Transport, Wallet};
use serde::Serialize;

use crate::views::{Failure, PayQuote};

/// A way of paying (`PayOffer` in `types.ts`): through the swap provider at
/// `provider`, if a swap brings the notes first.
#[derive(Serialize)]
pub struct Offer {
    provider: Option<String>,
    provider_name: Option<String>,
    known: bool,
    quote: PayQuote,
}

/// The one way the web wallet pays, as `quote` says.
pub fn direct(quote: PayQuote) -> Vec<Offer> {
    vec![Offer {
        provider: None,
        provider_name: None,
        known: false,
        quote,
    }]
}

/// What paying `amount_msat`, or what the code asks, to `code` costs in fees
/// at a hub it names that the wallet trusts and holds enough at, in msat: the
/// fee a payment pays there as things stand (`pay_fee`). None if the code
/// does not say what it asks and no amount is given, or no such hub: asks
/// nothing of the network.
pub fn fee<T: Transport>(
    wallet: &Wallet<T>,
    code: &str,
    amount_msat: Option<u64>,
) -> Result<Option<u64>, Failure> {
    let code: PaymentCode = code.trim().parse().map_err(Failure::invalid)?;
    code.check(wallet.network()).map_err(Failure::invalid)?;
    let amount = amount_msat.map(Msat::from_msat);
    let (Some(licash), Some(amount)) = (&code.licash, amount.or(code.amount)) else {
        return Ok(None);
    };
    match wallet.hub_to_pay(licash, amount)? {
        Some(hub) => Ok(Some(wallet.send_fee(&hub, amount)?.msat())),
        None => Ok(None),
    }
}

/// What paying through `provider` is refused with: no swap is made here.
pub fn no_swap(provider: &str) -> Failure {
    Failure::invalid(format!("{provider} offers no swap for this payment now"))
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use serde_json::json;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    #[test]
    fn a_text_that_is_no_code_is_refused_by_the_fee_asked() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        let refused = fee(&wallet, "not a code", Some(1_000)).unwrap_err().json();
        assert_eq!(refused["kind"], "invalid");
    }

    #[test]
    fn the_one_way_is_through_no_provider_and_a_provider_chosen_is_refused() {
        let quote = PayQuote {
            hub: "https://hub.test".into(),
            amount_msat: 5_000,
            fee_msat: 7,
            trusted: true,
            ..PayQuote::default()
        };
        assert_eq!(
            serde_json::to_value(direct(quote)).unwrap(),
            json!([{
                "provider": null, "provider_name": null, "known": false,
                "quote": {
                    "hub": "https://hub.test", "amount_msat": 5000, "fee_msat": 7,
                    "swap_from": null, "swapped_msat": 0, "swap_fee_msat": 0, "trusted": true,
                },
            }])
        );
        let refused = no_swap("https://swaps.test").json();
        assert_eq!(refused["kind"], "invalid");
        assert_eq!(
            refused["message"],
            "https://swaps.test offers no swap for this payment now"
        );
    }
}
