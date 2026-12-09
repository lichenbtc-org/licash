//! What the hubs charge, against what the wallet agreed to pay them: the
//! Android core's `fees_raised` and `approve_fees`
//! (`apps/mobile/core/src/wallet/fees.rs`), here over the SDK wallet and, for
//! what the vaults agreed, the holder in the wallet's file.
//!
//! The ceilings a hub is held to come from the wallet's vaults
//! ([`licash_contracts::holder::fees::agree`]): a build without vaults has
//! none, so no hub is ever found charging more, and there is nothing to
//! approve.

use std::path::Path;

use licash_mobile::{Fees, FeesRaised, Rate};
use licash_wallet::{Msat, Transport, Wallet};

use crate::views::Failure;

/// The hubs trusted charging more than agreed, as the wallet last heard
/// each, with what was agreed.
pub fn raised<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<FeesRaised>, Failure> {
    let mut raised = Vec::new();
    for (url, info) in wallet.hubs()? {
        match wallet.fee_ceilings(&url)? {
            Some(agreed) if info.fees.above(&agreed) => raised.push(FeesRaised {
                hub: url,
                charged: shown(&info.fees),
                agreed: shown(&agreed),
            }),
            _ => {}
        }
    }
    Ok(raised)
}

/// Agree to pay `hub` up to `charged`, what [`raised`] showed of it: kept
/// with the wallet's vaults there, `file` being the wallet's, `tip` the
/// chain's height if known.
pub fn approve<T: Transport>(
    wallet: &Wallet<T>,
    file: &Path,
    tip: Option<u32>,
    hub: &str,
    charged: Fees,
) -> Result<(), Failure> {
    let hub = hub.trim().trim_end_matches('/');
    if wallet.hub_urls(hub)?.is_empty() {
        return Err(Failure::invalid(format!("{hub} is no hub you use")));
    }
    let fees = licash_api::Fees {
        spend: fee(charged.spend),
        lock: fee(charged.lock),
        refund: fee(charged.refund),
        output_msat: Msat::from_msat(charged.output_msat),
    };
    approved(wallet, file, tip, hub, &fees)
}

#[cfg(feature = "vaults")]
fn approved<T: Transport>(
    wallet: &Wallet<T>,
    file: &Path,
    tip: Option<u32>,
    hub: &str,
    fees: &licash_api::Fees,
) -> Result<(), Failure> {
    licash_contracts::holder::fees::approve(wallet, file, hub, fees, tip)
        .map_err(|error| Failure::failed(format!("{error:#}")))
}

#[cfg(not(feature = "vaults"))]
fn approved<T: Transport>(
    _: &Wallet<T>,
    _: &Path,
    _: Option<u32>,
    _: &str,
    _: &licash_api::Fees,
) -> Result<(), Failure> {
    Err(Failure::invalid(
        "this build keeps no contracts, so no fees were agreed",
    ))
}

fn shown(fees: &licash_api::Fees) -> Fees {
    // A hub's fees on notes are flat: no part per million.
    let rate = |fee: licash_api::SpendFee| Rate {
        base_msat: fee.base.msat(),
        ppm: 0,
    };
    Fees {
        spend: rate(fees.spend),
        lock: rate(fees.lock),
        refund: rate(fees.refund),
        output_msat: fees.output_msat.msat(),
    }
}

fn fee(rate: Rate) -> licash_api::SpendFee {
    licash_api::SpendFee {
        base: Msat::from_msat(rate.base_msat),
    }
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use serde_json::json;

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

    #[test]
    fn a_wallet_without_hubs_has_no_fees_raised_and_approves_none() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        assert!(raised(&wallet).unwrap().is_empty());
        let charged = shown(&licash_api::Fees::default());
        let refused = approve(
            &wallet,
            &dir.path().join("wallet.sqlite"),
            None,
            "https://hub.test/",
            charged,
        );
        assert!(refused.is_err());
    }

    #[test]
    fn the_records_serialize_as_the_desktop_host_answers_them() {
        let charged = shown(&licash_api::Fees::default());
        let raised = FeesRaised {
            hub: "https://hub.test".into(),
            charged,
            agreed: charged,
        };
        let rate = json!({"base_msat": 0, "ppm": 0});
        assert_eq!(
            serde_json::to_value(raised).unwrap(),
            json!({
                "hub": "https://hub.test",
                "charged": {"spend": rate, "lock": rate, "refund": rate, "output_msat": 0},
                "agreed": {"spend": rate, "lock": rate, "refund": rate, "output_msat": 0},
            })
        );
    }
}
