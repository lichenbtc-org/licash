//! The recovery device's side of a protected wallet, as the Android core does
//! it (`licash_mobile::devices`, over `licash_wallet`'s own tables): a pairing
//! code for another wallet of the owner's to export its notes here; a hub's
//! notes exported, and the hub frozen here, for the code of a wallet with
//! contracts to claim them; the hubs frozen, and unfrozen again once that
//! wallet discarded them. No vault is needed: it is the wallet's notes that are
//! handed over.

use licash_mobile::devices::{exported, frozen, FrozenHub, HubExport};
use licash_wallet::{Pairing, Transport, Wallet};

use crate::views::*;

/// A pairing code of this wallet's, for another wallet to export its notes
/// to: a new one each time, kept nowhere.
pub fn pairing_code<T: Transport>(wallet: &Wallet<T>) -> Result<String, Failure> {
    Ok(wallet.pairing()?.code())
}

/// Freeze the hub at `hub`, then export this wallet's notes there, and the
/// refunds of its payments stuck there, to the wallet that showed `code`.
/// The same again, to the same code, exports what was received meanwhile too.
pub fn export_hub<T: Transport>(
    wallet: &Wallet<T>,
    hub: String,
    code: &str,
) -> Result<HubExport, Failure> {
    let pairing = Pairing::parse(code)?;
    let sealed = wallet.export_hub(&hub, &pairing)?;
    Ok(exported(hub, sealed))
}

/// The hubs frozen, by URL.
pub fn exported_hubs<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<FrozenHub>, Failure> {
    Ok(frozen(wallet.exported_hubs()?))
}

/// Unfreeze the hub at `hub`: only once the other wallet discarded its
/// notes. Whether it was frozen.
pub fn unfreeze_hub<T: Transport>(wallet: &Wallet<T>, hub: &str) -> Result<bool, Failure> {
    Ok(wallet.unfreeze_hub(hub)?)
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    fn wallet(dir: &tempfile::TempDir, name: &str, seed: u8) -> Wallet<Fake> {
        Wallet::create(
            &dir.path().join(name),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap()
    }

    #[test]
    fn a_pairing_code_is_new_each_time_and_a_bad_one_is_refused_before_anything_is_frozen() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        let (one, two) = (
            pairing_code(&wallet).unwrap(),
            pairing_code(&wallet).unwrap(),
        );
        assert_ne!(one, two);
        assert!(Pairing::parse(&one).is_ok());
        // Nothing frozen: none, and unfreezing says it was not.
        assert!(exported_hubs(&wallet).unwrap().is_empty());
        assert!(!unfreeze_hub(&wallet, "http://hub.test").unwrap());
        for bad in ["", "not a code", &one[..one.len() - 2]] {
            let refused = export_hub(&wallet, "http://hub.test".into(), bad)
                .unwrap_err()
                .json();
            assert_eq!(refused["kind"], "invalid", "{bad:?}");
        }
        assert!(exported_hubs(&wallet).unwrap().is_empty());
    }

    #[test]
    fn a_hub_not_added_is_not_exported() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        let device = wallet_code(&dir);
        let refused = export_hub(&wallet, "http://hub.test".into(), &device)
            .unwrap_err()
            .json();
        assert_eq!(refused["kind"], "invalid");
        assert!(exported_hubs(&wallet).unwrap().is_empty());
    }

    /// The pairing code of another wallet, the device's.
    fn wallet_code(dir: &tempfile::TempDir) -> String {
        pairing_code(&wallet(dir, "device.sqlite", 9)).unwrap()
    }
}
