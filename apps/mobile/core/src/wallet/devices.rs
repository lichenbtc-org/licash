//! The phone's notes at a hub handed to another wallet of its owner's,
//! one with contracts on a laptop or a server, for that wallet's
//! recoveries to claim should the hub stop cooperating: the phone needs
//! no contract of its own there ([`licash_wallet::Wallet::export_hub`]).
//! The hub is frozen on the phone meanwhile: it spends nothing there and
//! refreshes nothing, and still receives. The other direction, notes
//! another wallet exported to this one, is imported as a bridge's are
//! ([`Wallet::import_notes`]).
//!
//! What a hub's export and a frozen hub are shown as is over the SDK's
//! wallet on any transport, for the browser's to share; the wallet's calls
//! are native.

use licash_wallet::{ExportedHub, SealedNotes};

#[cfg(feature = "native")]
use licash_wallet::Pairing;

#[cfg(feature = "native")]
use super::Wallet;
#[cfg(feature = "native")]
use crate::LicashError;

/// Notes exported at a hub ([`Wallet::export_hub`]): the export in hex,
/// for the other wallet to import, and what it holds.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct HubExport {
    pub hub: String,
    pub export: String,
    pub notes: u32,
    pub amount_msat: u64,
    /// The refunds of payments stuck, and what they are worth.
    pub locks: u32,
    pub locked_msat: u64,
}

/// A hub frozen ([`Wallet::exported_hubs`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct FrozenHub {
    pub hub: String,
    /// The pairing code its notes were exported to.
    pub pairing: String,
    /// When it was frozen, in Unix seconds.
    pub frozen_at: i64,
}

/// What `sealed`, the notes of `hub` exported, is shown as.
pub fn exported(hub: String, sealed: SealedNotes) -> HubExport {
    HubExport {
        hub,
        export: hex::encode(&sealed.sealed),
        notes: count(sealed.notes),
        amount_msat: sealed.amount.msat(),
        locks: count(sealed.locks),
        locked_msat: sealed.locked.msat(),
    }
}

/// The hubs frozen, as they are shown.
pub fn frozen(hubs: Vec<ExportedHub>) -> Vec<FrozenHub> {
    (hubs.into_iter())
        .map(|h| FrozenHub {
            hub: h.hub,
            pairing: h.pairing.code(),
            frozen_at: h.frozen_at,
        })
        .collect()
}

#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// A pairing code of this wallet's, for another wallet of its owner's
    /// to export its notes to: a new one each time, kept nowhere.
    pub fn pairing_code(&self) -> Result<String, LicashError> {
        Ok(self.wallet.pairing()?.code())
    }

    /// Freeze the hub at `hub`, then export the phone's notes there, and
    /// the refunds of its payments stuck there, to the wallet that showed
    /// the pairing `code`. The same again, to the same code, exports what
    /// was received meanwhile too.
    pub fn export_hub(&self, hub: String, code: String) -> Result<HubExport, LicashError> {
        let _timed = crate::log::timed("export_hub");
        let pairing = Pairing::parse(&code)?;
        let sealed = self.wallet.export_hub(&hub, &pairing)?;
        Ok(exported(hub, sealed))
    }

    /// The hubs frozen, by URL.
    pub fn exported_hubs(&self) -> Result<Vec<FrozenHub>, LicashError> {
        Ok(frozen(self.wallet.exported_hubs()?))
    }

    /// Unfreeze the hub at `hub`, for the phone to spend its notes there
    /// again: only once the other wallet discarded them. Whether it was
    /// frozen.
    pub fn unfreeze_hub(&self, hub: String) -> Result<bool, LicashError> {
        Ok(self.wallet.unfreeze_hub(&hub)?)
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
