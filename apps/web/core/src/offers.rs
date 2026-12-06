//! The ways of paying a payment code, as `pay_offers` and `choose_pay_offer`
//! answer them. The web wallet pays at a hub the code names that it trusts
//! and holds enough at, never after a swap bringing what it lacks there
//! first: so there is one way to pay, through no provider, and none through
//! a provider chosen. The view reads the shape the desktop host gives.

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

/// What paying through `provider` is refused with: no swap is made here.
pub fn no_swap(provider: &str) -> Failure {
    Failure::invalid(format!("{provider} offers no swap for this payment now"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
