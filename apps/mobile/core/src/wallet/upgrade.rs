//! Giving up the notes of a wallet of a build before value notes, to keep
//! its coins on Bitcoin ([`licash_wallet::give_up_notes`]), as an app
//! offers it: only when its owner asks, with what is given up shown first
//! ([`upgrade_summary`]).
//!
//! The files the app keeps beside the wallet that belong to the old wallet
//! go aside with it: the record of its automatic backups, so that the
//! wallet made of it starts as a writer of its own and never prunes the
//! snapshots the old one left off the device, and the marker of its
//! contracts' change.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;

use super::wallet_file;
use crate::LicashError;

/// The files the app keeps beside the wallet that go aside with it.
const ASIDE: [&str; 2] = ["autobackup.json", "contracts-change"];

/// The notes of a wallet at one hub, of the build before: given up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, uniffi::Record)]
pub struct UpgradeHub {
    pub hub: String,
    pub count: u64,
    pub msat: u64,
}

/// A number of things worth `total` satoshis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, uniffi::Record)]
pub struct UpgradeCount {
    pub count: u64,
    pub total: u64,
}

/// What a wallet of the build before holds and has under way: what
/// [`give_up_notes`] keeps or gives up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, uniffi::Record)]
pub struct UpgradeSummary {
    pub network: String,
    /// Given up: its notes not spent, by hub.
    pub notes: Vec<UpgradeHub>,
    /// Given up: contracts not known to be ended, by their value.
    pub contracts: UpgradeCount,
    /// Given up: payouts, deposits and locks owed not done.
    pub payouts: u64,
    pub deposits: u64,
    pub owed_locks: u64,
    /// Kept, to broadcast again: its transactions not in a block.
    pub unconfirmed_spends: u64,
    /// Kept: its unspent coins on Bitcoin.
    pub coins: UpgradeCount,
    /// Kept: its cold storage, if it has one, and the coins found there.
    pub cold: Option<UpgradeCount>,
    /// Whether giving its notes up gives up something worth something or
    /// under way: the owner confirms it twice.
    pub pending: bool,
}

impl From<licash_wallet::Counted> for UpgradeCount {
    fn from(c: licash_wallet::Counted) -> Self {
        Self {
            count: c.count,
            total: c.total,
        }
    }
}

impl From<licash_wallet::UpgradeSummary> for UpgradeSummary {
    fn from(s: licash_wallet::UpgradeSummary) -> Self {
        Self {
            pending: s.pending(),
            network: s.network,
            notes: s
                .notes
                .into_iter()
                .map(|n| UpgradeHub {
                    hub: n.hub,
                    count: n.count,
                    msat: n.msat,
                })
                .collect(),
            contracts: s.contracts.into(),
            payouts: s.payouts,
            deposits: s.deposits,
            owed_locks: s.owed_locks,
            unconfirmed_spends: s.unconfirmed_spends,
            coins: s.coins.into(),
            cold: s.cold.map(Into::into),
        }
    }
}

/// What the wallet in `dir` holds and has under way if it is of the build
/// before value notes, read as it is; none if it is of this build's. A
/// wallet of any other schema is refused.
#[uniffi::export]
pub fn upgrade_summary(dir: String) -> Result<Option<UpgradeSummary>, LicashError> {
    let summary = licash_wallet::upgrade_summary(&wallet_file(Path::new(&dir)))?;
    Ok(summary.map(Into::into))
}

/// Give up the notes of the wallet in `dir`, which keeps its coins on
/// Bitcoin: its path as of the build before, with what went with it, is in
/// the directory returned, beside the wallet's.
#[uniffi::export]
pub fn give_up_notes(dir: String) -> Result<String, LicashError> {
    let dir = Path::new(&dir);
    let aside = licash_wallet::give_up_notes(&wallet_file(dir))?;
    if let Err(e) = move_aside(dir, &aside) {
        tracing::warn!(error = %e, "the old wallet's backup record stays beside the wallet");
        return Err(LicashError::failed(e));
    }
    Ok(aside.display().to_string())
}

fn move_aside(dir: &Path, aside: &Path) -> std::io::Result<()> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for name in ASIDE {
        let from = dir.join(name);
        if fs::symlink_metadata(&from).is_err() {
            continue;
        }
        let to = aside.join(name);
        if let Err(e) = fs::rename(&from, &to) {
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            return Err(e);
        }
        moved.push((from, to));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::Wallet;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/licash-wallet/tests/fixtures/wallet-v7.sqlite")
    }

    fn old_wallet() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::copy(fixture(), dir.path().join("wallet.sqlite")).unwrap();
        dir
    }

    fn path(dir: &tempfile::TempDir) -> String {
        dir.path().display().to_string()
    }

    #[test]
    fn the_summary_tells_what_is_kept_and_given_up() {
        let dir = old_wallet();
        let summary = upgrade_summary(path(&dir)).unwrap().unwrap();
        let library = licash_wallet::upgrade_summary(&dir.path().join("wallet.sqlite"))
            .unwrap()
            .unwrap();
        assert_eq!(summary.pending, library.pending());
        assert_eq!(summary.notes.len(), library.notes.len());
        assert_eq!(summary.coins.total, library.coins.total);
        assert_eq!(summary.network, library.network);
    }

    #[test]
    fn a_wallet_of_this_build_has_nothing_to_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        Wallet::create(path(&dir), crate::Network::Regtest, 1, None).unwrap();
        assert_eq!(upgrade_summary(path(&dir)).unwrap(), None);
        assert!(give_up_notes(path(&dir)).is_err());
    }

    #[test]
    fn no_wallet_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(upgrade_summary(path(&dir)).is_err());
    }

    #[test]
    fn giving_up_moves_the_backup_record_aside_and_the_wallet_opens() {
        let dir = old_wallet();
        fs::write(dir.path().join("autobackup.json"), b"{}").unwrap();
        fs::write(dir.path().join("contracts-change"), b"1").unwrap();
        fs::write(dir.path().join("contacts.json"), b"[]").unwrap();

        let aside = PathBuf::from(give_up_notes(path(&dir)).unwrap());

        assert!(aside.join("wallet.sqlite").is_file());
        assert!(aside.join("autobackup.json").is_file());
        assert!(aside.join("contracts-change").is_file());
        assert!(!dir.path().join("autobackup.json").exists());
        assert!(!dir.path().join("contracts-change").exists());
        assert!(dir.path().join("contacts.json").is_file());
        assert_eq!(upgrade_summary(path(&dir)).unwrap(), None);
        Wallet::open(path(&dir), None).unwrap();
    }

    #[test]
    fn giving_up_with_no_backup_record_works() {
        let dir = old_wallet();
        let aside = PathBuf::from(give_up_notes(path(&dir)).unwrap());
        assert!(aside.join("wallet.sqlite").is_file());
        Wallet::open(path(&dir), None).unwrap();
    }
}
