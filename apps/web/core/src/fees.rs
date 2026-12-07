//! What the hubs charge, against what the wallet agreed to pay them, and the
//! note optimization at those fees: the Android core's `fees_raised`,
//! `approve_fees`, `optimization_quote` and `optimize_notes`
//! (`apps/mobile/core/src/wallet/fees.rs` and `shaping.rs`), here over the
//! SDK wallet and, for what the vaults agreed, the holder in the wallet's
//! file.
//!
//! The ceilings a hub is held to come from the wallet's vaults
//! ([`licash_contracts::holder::fees::agree`]): a build without vaults has
//! none, so no hub is ever found charging more, and there is nothing to
//! approve.

use std::path::Path;

use licash_mobile::{Fees, FeesRaised, NoteOptimization, Rate};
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

/// A possible optimization at `hub`, as it last advertised its fees: no
/// work started.
pub fn optimization_quote<T: Transport>(
    wallet: &Wallet<T>,
    file: &Path,
    tip: Option<u32>,
    hub: &str,
) -> Result<Option<NoteOptimization>, Failure> {
    agree(wallet, file, tip);
    Ok(wallet
        .optimization_quote(hub)?
        .map(|quote| optimization(quote, None)))
}

/// Optimize the notes at `hub` for at most `max_fee_msat`. None if no
/// improvement is available or another optimization is pending.
pub async fn optimize_notes<T: Transport>(
    wallet: &Wallet<T>,
    file: &Path,
    tip: Option<u32>,
    hub: &str,
    max_fee_msat: u64,
) -> Result<Option<NoteOptimization>, Failure> {
    agree(wallet, file, tip);
    let done = wallet
        .optimize_notes(hub, Msat::from_msat(max_fee_msat))
        .await?;
    Ok(done.map(|done| optimization(done.quote, Some(done.id))))
}

/// Hold each hub to what the wallet's vaults agreed before its fees are
/// judged, as the Android core does as it works the notes. Vaults that
/// cannot be read hold every hub to no fee: a refusal then, not a failure
/// here.
#[cfg(feature = "vaults")]
fn agree<T: Transport>(wallet: &Wallet<T>, file: &Path, tip: Option<u32>) {
    let _ = licash_contracts::holder::fees::agree(wallet, file, tip);
}

#[cfg(not(feature = "vaults"))]
fn agree<T: Transport>(_: &Wallet<T>, _: &Path, _: Option<u32>) {}

fn optimization(quote: licash_wallet::OptimizationQuote, id: Option<String>) -> NoteOptimization {
    NoteOptimization {
        id,
        hub: quote.hub,
        value_msat: quote.value.msat(),
        fee_msat: quote.fee.msat(),
        notes_before: quote.notes_before as u64,
        notes_after: quote.notes_after as u64,
    }
}

fn shown(fees: &licash_api::Fees) -> Fees {
    let rate = |fee: licash_api::Fee| Rate {
        base_msat: fee.base.msat(),
        ppm: fee.ppm,
    };
    Fees {
        spend: rate(fees.spend),
        lock: rate(fees.lock),
        refund: rate(fees.refund),
        output_msat: fees.output_msat.msat(),
    }
}

fn fee(rate: Rate) -> licash_api::Fee {
    licash_api::Fee {
        base: Msat::from_msat(rate.base_msat),
        ppm: rate.ppm,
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
    fn a_hub_unknown_has_no_optimization_to_quote() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        let file = dir.path().join("wallet.sqlite");
        assert!(optimization_quote(&wallet, &file, None, "https://hub.test").is_err());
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
        let quote = optimization(
            licash_wallet::OptimizationQuote {
                hub: "https://hub.test".into(),
                value: Msat::from_msat(5_000),
                fee: Msat::from_msat(7),
                notes_before: 4,
                notes_after: 2,
            },
            None,
        );
        assert_eq!(
            serde_json::to_value(quote).unwrap(),
            json!({"id": null, "hub": "https://hub.test", "value_msat": 5000,
                   "fee_msat": 7, "notes_before": 4, "notes_after": 2})
        );
    }
}
