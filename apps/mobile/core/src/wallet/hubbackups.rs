//! Backups at the wallet's hubs ([`licash_wallet::Wallet::backup_turn`]):
//! on unless turned off, written and read back by the app's periodic
//! rounds. Each hub has a time of day of its own, so a round is cheap
//! whenever it is called, and a round writes and reads at one hub at most
//! (an urgent change of a contract's record excepted), so that two hubs do
//! not see the wallet at once. A hub frozen is passed over by the wallet
//! itself, as it spends nothing there.
//!
//! The other way, [`Wallet::restore_from_hubs`]: the newest checkpoint the
//! given hubs keep of the wallet, merged into it, for a wallet made of its
//! words alone.

use std::time::{SystemTime, UNIX_EPOCH};

use licash_wallet::{AuditOutcome, BackupOutcome, HubBackup};

use super::Wallet;
use crate::LicashError;

/// A day, in seconds.
const DAY: i64 = 86_400;

/// What a round did, hub by hub, counted.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct HubBackupRound {
    /// Hubs a backup was written to.
    pub written: u32,
    /// Hubs a write failed or was passed over at: tried again by the next round.
    pub failed: u32,
    /// Hubs an object was read back from.
    pub audited: u32,
    /// Hubs that lost an object or could not be asked.
    pub audit_failed: u32,
    /// The reasons the failures gave, once each.
    pub reasons: Vec<String>,
}

/// What [`Wallet::restore_from_hubs`] found and did.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct HubRestore {
    /// When the checkpoint restored from was made, in Unix seconds: none if
    /// no hub asked kept one.
    pub made_at: Option<u64>,
    /// The hub it was read from.
    pub from: Option<String>,
    /// The hubs of the checkpoint the wallet knows now.
    pub hubs: u32,
    /// The notes taken from it, not held already.
    pub notes: u32,
    /// What the wallet can spend now at its hubs.
    pub balance_msat: u64,
    /// The hubs of the checkpoint not reached: a restore again, once they
    /// answer, takes their notes.
    pub unreachable: Vec<String>,
    /// What else went wrong, hub by hub.
    pub problems: Vec<String>,
    /// The contracts brought back, held until she confirms this is the only
    /// copy in use.
    pub contracts: u32,
    /// The recoveries brought back with them: their contracts are held no
    /// longer.
    pub recoveries: u32,
    /// The contract records refused or whose body no hub holds.
    pub contract_problems: Vec<String>,
}

/// A hub keeping backups, and where the wallet's stand there.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct HubBackupStatus {
    pub hub: String,
    /// What it asks to keep an object, in sats.
    pub price_sat: u64,
    pub kept_for_days: u32,
    /// When the newest write was made, in Unix seconds.
    pub last_written_at: Option<i64>,
    /// When the oldest object of that write is forgotten.
    pub kept_until: Option<i64>,
    pub parts: u32,
    pub last_audit_at: Option<i64>,
    /// Whether the last audit found the object as written.
    pub audit_ok: Option<bool>,
    pub audit_reason: Option<String>,
    /// Why the hub was last passed over or refused a write, until one is kept.
    pub last_reason: Option<String>,
    /// Why the last write of a contract's record there failed, until one is
    /// kept: the backup itself is written all the same.
    #[uniffi(default = None)]
    pub record_reason: Option<String>,
}

#[uniffi::export]
impl Wallet {
    /// Whether the wallet writes backups to its hubs: on unless turned off.
    pub fn hub_backups(&self) -> Result<bool, LicashError> {
        Ok(self.wallet.hub_backups()?)
    }

    /// Turn the writes of backups to hubs on or off. What was written stays
    /// at its hubs until they forget it.
    pub fn set_hub_backups(&self, on: bool) -> Result<(), LicashError> {
        Ok(self.wallet.set_hub_backups(on)?)
    }

    /// Write a backup at the first hub whose time of day has come and that
    /// needs one (the others wait for a later round, unless an urgent change
    /// of a contract's record is not yet written there), then read one back
    /// at that hub, or, if none was written, at the first whose audit is
    /// due: what the app's periodic rounds call. Nothing is done while the
    /// backups are off.
    pub fn hub_backup_round(&self) -> Result<HubBackupRound, LicashError> {
        self.hub_backup_round_at(now())
    }

    /// Restore from the checkpoints the hubs at `urls` keep of this wallet:
    /// the newest whole one is merged in (its hubs added, its notes taken
    /// and checked against their hubs, the mailboxes looked through from
    /// where it was). Run again, it only adds: a hub unreachable at first is
    /// taken by a later call. Her funded contracts the hubs keep records of
    /// are imported too, held until she confirms this is the only copy in
    /// use. Nothing found is no error.
    pub fn restore_from_hubs(&self, urls: Vec<String>) -> Result<HubRestore, LicashError> {
        let restored = self
            .runtime
            .block_on(self.wallet.restore_from_hubs(&urls, now()))?;
        let brought =
            licash_contracts::holder::backup::import_restored(&self.wallet, &restored.records);
        Ok(HubRestore {
            contracts: brought.contracts,
            recoveries: brought.recoveries,
            contract_problems: brought.problems,
            made_at: restored.made_at,
            from: restored.from,
            hubs: u32::try_from(restored.hubs).unwrap_or(u32::MAX),
            notes: u32::try_from(restored.notes).unwrap_or(u32::MAX),
            balance_msat: restored.balance.msat(),
            unreachable: restored.unreachable,
            problems: restored.problems,
        })
    }

    /// The backups at each hub that keeps them, by URL.
    pub fn hub_backup_status(&self) -> Result<Vec<HubBackupStatus>, LicashError> {
        Ok(self
            .wallet
            .backup_status()?
            .into_iter()
            .filter_map(status_of)
            .collect())
    }
}

impl Wallet {
    /// [`Wallet::hub_backup_round`] at `now`, in Unix seconds: for tests,
    /// which cannot wait for a hub's time of day.
    #[doc(hidden)]
    pub fn hub_backup_round_at(&self, now: u64) -> Result<HubBackupRound, LicashError> {
        self.set_contract_records();
        let mut done = HubBackupRound::default();
        let turn = self.runtime.block_on(self.wallet.backup_turn(now))?;
        for (_, outcome) in turn.round.hubs {
            match outcome {
                BackupOutcome::NotDue => {}
                BackupOutcome::Wrote { .. } => done.written += 1,
                BackupOutcome::Skipped(why) | BackupOutcome::Failed(why) => {
                    done.failed += 1;
                    done.reasons.push(why);
                }
            }
        }
        for (_, outcome) in turn.audits {
            match outcome {
                AuditOutcome::NotDue | AuditOutcome::Nothing => {}
                AuditOutcome::Passed => done.audited += 1,
                AuditOutcome::Failed(why) | AuditOutcome::Unreachable(why) => {
                    done.audited += 1;
                    done.audit_failed += 1;
                    done.reasons.push(why);
                }
            }
        }
        done.reasons.sort();
        done.reasons.dedup();
        for why in &done.reasons {
            tracing::warn!(%why, "a hub backup did not go through");
        }
        Ok(done)
    }

    /// Hand the wallet its contracts' records to back up, as of the chain's
    /// tip. None if backups are off or she has no contract (her contracts
    /// store is not made for it); a failure leaves the last set as it was.
    fn set_contract_records(&self) {
        let sent = (|| -> anyhow::Result<()> {
            if self.wallet.hub_backups()? {
                licash_contracts::holder::backup::publish(&self.wallet, self.tip())?;
            }
            Ok(())
        })();
        if let Err(e) = sent {
            tracing::warn!("contract backup records not set: {e:#}");
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What the SDK keeps of one hub's backups, as the apps read it: none where
/// the hub keeps none.
fn status_of(b: HubBackup) -> Option<HubBackupStatus> {
    let terms = b.terms?;
    Some(HubBackupStatus {
        hub: b.hub,
        price_sat: terms.price.sat_ceil(),
        kept_for_days: u32::try_from(terms.kept_for / DAY).unwrap_or(u32::MAX),
        last_written_at: b.last_write,
        kept_until: b.kept_until,
        parts: u32::try_from(b.parts).unwrap_or(u32::MAX),
        last_audit_at: b.last_audit.as_ref().map(|a| a.at),
        audit_ok: b.last_audit.as_ref().map(|a| a.ok),
        audit_reason: b.last_audit.and_then(|a| a.reason),
        last_reason: b.reason,
        record_reason: b.body_reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backup(reason: Option<&str>, body_reason: Option<&str>) -> HubBackup {
        HubBackup {
            hub: "https://hub.test".into(),
            terms: Some(licash_api::backups::Terms {
                price: licash::amount::Msat::sats(2),
                kept_for: 90 * DAY,
            }),
            last_write: Some(5),
            kept_until: None,
            parts: 1,
            last_audit: None,
            reason: reason.map(Into::into),
            body_reason: body_reason.map(Into::into),
        }
    }

    #[test]
    fn the_sdks_record_reason_is_told_beside_the_reason_of_a_later_write() {
        let both = status_of(backup(Some("it asks 5 sat"), Some("refused"))).unwrap();
        assert_eq!(both.last_written_at, Some(5));
        assert_eq!(both.last_reason.as_deref(), Some("it asks 5 sat"));
        assert_eq!(both.record_reason.as_deref(), Some("refused"));
        let none = status_of(backup(None, None)).unwrap();
        assert_eq!((none.last_reason, none.record_reason), (None, None));
    }

    #[test]
    fn a_hub_that_keeps_no_backups_has_no_status() {
        let keeps_none = HubBackup {
            terms: None,
            ..backup(None, Some("refused"))
        };
        assert!(status_of(keeps_none).is_none());
    }
}
