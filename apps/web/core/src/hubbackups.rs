//! Backups at the wallet's hubs, as the Android core serves them
//! (`licash_mobile::Wallet::hub_backup_round`, `hub_backup_status`,
//! `restore_from_hubs`), over the SDK's wallet on any transport: on unless
//! turned off, or unless the wallet's file stores no seed and its owner never
//! chose ([`due`]), written and read back by the page's rounds, each hub
//! having a time of day of its own, so a round is cheap whenever it is
//! called, and a round writes and reads at one hub at most (an urgent change
//! of a contract's record excepted), so that two hubs do not see the wallet
//! at once.

#[cfg(feature = "vaults")]
use licash_contracts::holder::backup::Brought;
use licash_wallet::{
    AuditOutcome, BackupOutcome, BackupRound, HubBackup, RestoredRecord, Transport, Wallet,
};
use serde::Serialize;

use crate::views::*;

/// A day, in seconds.
const DAY: i64 = 86_400;

/// What a round did, hub by hub, counted.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Round {
    pub written: u32,
    pub failed: u32,
    pub audited: u32,
    pub audit_failed: u32,
    /// The reasons the failures gave, once each.
    pub reasons: Vec<String>,
}

/// A hub keeping backups, and where the wallet's stand there.
#[derive(Debug, Serialize)]
pub struct Status {
    pub hub: String,
    /// What it asks to keep an object, in sats.
    pub price_sat: u64,
    pub kept_for_days: u32,
    pub last_written_at: Option<i64>,
    pub kept_until: Option<i64>,
    pub parts: u32,
    pub last_audit_at: Option<i64>,
    pub audit_ok: Option<bool>,
    pub audit_reason: Option<String>,
    pub last_reason: Option<String>,
    /// Why the last write of a contract's record there failed, until one is
    /// kept: the backup itself is written all the same.
    pub record_reason: Option<String>,
}

/// What a restore from the hubs found and did.
#[derive(Debug, Serialize)]
pub struct Restored {
    pub made_at: Option<u64>,
    pub from: Option<String>,
    pub hubs: u32,
    pub notes: u32,
    pub balance_msat: u64,
    pub unreachable: Vec<String>,
    pub problems: Vec<String>,
    /// The contracts taken from the checkpoint's records, held until their
    /// owner confirms this is the only copy in use unless their recovery
    /// came too.
    pub contracts: u32,
    /// The contracts' recoveries taken.
    pub recoveries: u32,
    /// The records of contracts that were refused or whose body no hub gave.
    pub contract_problems: Vec<String>,
}

/// Whether the wallet writes backups to its hubs: what its owner chose, else
/// on for a wallet whose file stores its seed and off for one that does not.
pub fn enabled<T: Transport>(wallet: &Wallet<T>) -> Result<bool, Failure> {
    Ok(wallet.hub_backups()?)
}

/// Whether the wallet's owner is yet to be asked: they never chose, so the
/// wallet writes no backups. False if it cannot be read.
pub fn due<T: Transport>(wallet: &Wallet<T>) -> bool {
    matches!(
        (wallet.hub_backups_chosen(), wallet.hub_backups()),
        (Ok(None), Ok(false))
    )
}

/// Turn the writes on or off. What was written stays at the hubs until they
/// forget it.
pub fn set_enabled<T: Transport>(wallet: &Wallet<T>, on: bool) -> Result<(), Failure> {
    Ok(wallet.set_hub_backups(on)?)
}

/// The backups at each hub that keeps them, by URL.
pub fn status<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<Status>, Failure> {
    Ok(wallet
        .backup_status()?
        .into_iter()
        .filter_map(status_of)
        .collect())
}

/// What the SDK keeps of one hub's backups, as the view reads it: none where
/// the hub keeps none.
fn status_of(b: HubBackup) -> Option<Status> {
    let terms = b.terms?;
    Some(Status {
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

/// Hand the contracts of `wallet`, as of the chain's height `tip`, to the
/// backups as the whole current set of records. Nothing is set where the
/// wallet has no contracts: a restore's records, not yet held again, are
/// carried by the backups until their objects expire.
#[cfg(feature = "vaults")]
pub fn publish_contracts<T: Transport>(wallet: &Wallet<T>, tip: u32) -> Result<(), Failure> {
    licash_contracts::holder::backup::publish(wallet, tip)
        .map(drop)
        .map_err(|e| Failure::failed(format!("{e:#}")))
}

/// A build without vaults has no contracts to hand over.
#[cfg(not(feature = "vaults"))]
pub fn publish_contracts<T: Transport>(_: &Wallet<T>, _: u32) -> Result<(), Failure> {
    Ok(())
}

/// Keep the contracts the restore's `records` carry. The wallet's contracts
/// are not opened where no record has a body.
#[cfg(feature = "vaults")]
fn bring_back<T: Transport>(wallet: &Wallet<T>, records: &[RestoredRecord]) -> Brought {
    licash_contracts::holder::backup::import_restored(wallet, records)
}

/// What importing the records of a restore came to: the contracts and
/// recoveries kept, and what was not.
#[cfg(not(feature = "vaults"))]
#[derive(Debug, Default, PartialEq, Eq)]
struct Brought {
    contracts: u32,
    recoveries: u32,
    problems: Vec<String>,
}

#[cfg(not(feature = "vaults"))]
fn bring_back<T: Transport>(_: &Wallet<T>, records: &[RestoredRecord]) -> Brought {
    Brought {
        problems: records
            .iter()
            .map(|r| {
                format!(
                    "contract record {}: this build keeps no contracts",
                    hex::encode(&r.key[..4])
                )
            })
            .collect(),
        ..Brought::default()
    }
}

/// Count what a round of writes did into `done`: its warnings are reasons,
/// not failed writes.
fn count_writes(done: &mut Round, round: BackupRound) {
    for (_, outcome) in round.hubs {
        match outcome {
            BackupOutcome::NotDue => {}
            BackupOutcome::Wrote { .. } => done.written += 1,
            BackupOutcome::Skipped(why) | BackupOutcome::Failed(why) => {
                done.failed += 1;
                done.reasons.push(why);
            }
        }
    }
    done.reasons.extend(round.warnings);
}

/// Write a backup at the first hub whose time of day, as of `now` in Unix
/// seconds, has come and that needs one (the others wait for a later round,
/// unless an urgent change of a contract's record is not yet written there),
/// then read one back at that hub, or, if none was written, at the first
/// whose audit is due. Nothing is done while the backups are off.
pub async fn round<T: Transport>(wallet: &Wallet<T>, now: u64) -> Result<Round, Failure> {
    let mut done = Round::default();
    let turn = wallet.backup_turn(now).await?;
    count_writes(&mut done, turn.round);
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
    Ok(done)
}

/// Restore from the checkpoints the hubs at `urls` keep of this wallet, as of
/// `now`: the newest whole one merged in. Again, it only adds. Nothing found
/// is no error.
pub async fn restore<T: Transport>(
    wallet: &Wallet<T>,
    urls: &[String],
    now: u64,
) -> Result<Restored, Failure> {
    let restored = wallet.restore_from_hubs(urls, now).await?;
    let brought = bring_back(wallet, &restored.records);
    Ok(Restored {
        made_at: restored.made_at,
        from: restored.from,
        hubs: u32::try_from(restored.hubs).unwrap_or(u32::MAX),
        notes: u32::try_from(restored.notes).unwrap_or(u32::MAX),
        balance_msat: restored.balance.msat(),
        unreachable: restored.unreachable,
        problems: restored.problems,
        contracts: brought.contracts,
        recoveries: brought.recoveries,
        contract_problems: brought.problems,
    })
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

    #[tokio::test]
    async fn backups_are_on_by_default_turn_off_and_on_and_a_wallet_without_hubs_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        assert!(enabled(&wallet).unwrap());
        assert!(status(&wallet).unwrap().is_empty());
        assert_eq!(round(&wallet, 86_400 * 3).await.unwrap(), Round::default());
        set_enabled(&wallet, false).unwrap();
        assert!(!enabled(&wallet).unwrap());
        assert_eq!(round(&wallet, 86_400 * 3).await.unwrap(), Round::default());
        set_enabled(&wallet, true).unwrap();
        assert!(enabled(&wallet).unwrap());
    }

    fn seedless(dir: &tempfile::TempDir, name: &str, seed: u8) -> Wallet<Fake> {
        Wallet::create_without_seed(
            &dir.path().join(name),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_wallet_that_stores_no_seed_is_due_a_question_until_its_owner_chooses() {
        let dir = tempfile::tempdir().unwrap();
        let kept = wallet(&dir, "kept.sqlite", 7);
        assert!(enabled(&kept).unwrap());
        assert!(!due(&kept));

        let wallet = seedless(&dir, "seedless.sqlite", 7);
        assert!(!enabled(&wallet).unwrap());
        assert!(due(&wallet));
        assert_eq!(round(&wallet, 86_400 * 3).await.unwrap(), Round::default());
        assert!(due(&wallet));

        set_enabled(&wallet, true).unwrap();
        assert!(enabled(&wallet).unwrap());
        assert!(!due(&wallet));
        drop(wallet);
        let wallet = Wallet::open_with_seed(
            &dir.path().join("seedless.sqlite"),
            &[7; 32],
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        assert!(enabled(&wallet).unwrap());
        assert!(!due(&wallet));
        set_enabled(&wallet, false).unwrap();
        assert!(!enabled(&wallet).unwrap());
        assert!(!due(&wallet));
    }

    #[tokio::test]
    async fn a_seedless_wallet_turned_on_runs_its_round_without_warning_of_a_missing_seed() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = seedless(&dir, "seedless.sqlite", 7);
        set_enabled(&wallet, true).unwrap();
        assert_eq!(round(&wallet, 86_400 * 3).await.unwrap(), Round::default());
    }

    #[test]
    fn the_warnings_of_a_round_are_reasons_and_not_failed_writes() {
        let mut done = Round::default();
        count_writes(
            &mut done,
            BackupRound {
                hubs: vec![
                    (
                        "http://a.test".into(),
                        BackupOutcome::Wrote {
                            parts: 1,
                            kept_until: 9,
                        },
                    ),
                    ("http://b.test".into(), BackupOutcome::Failed("down".into())),
                    ("http://c.test".into(), BackupOutcome::NotDue),
                ],
                warnings: vec!["a slot was taken".into()],
            },
        );
        assert_eq!((done.written, done.failed), (1, 1));
        assert_eq!(done.reasons, ["down", "a slot was taken"]);
    }

    #[tokio::test]
    async fn a_restore_with_no_hub_finds_nothing_and_a_hub_that_answers_nothing_is_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        let none = restore(&wallet, &[], 86_400 * 3).await.unwrap();
        assert_eq!((none.made_at, none.notes, none.hubs), (None, 0, 0));
        assert!(none.problems.is_empty());
        let down = restore(&wallet, &["http://hub.test".into()], 86_400 * 3)
            .await
            .unwrap();
        assert_eq!(down.made_at, None);
        assert_eq!(down.problems.len(), 1, "{:?}", down.problems);
    }

    #[cfg(feature = "vaults")]
    #[test]
    fn contracts_are_handed_over_only_where_the_wallet_has_some() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        publish_contracts(&wallet, 100).unwrap();
        licash_contracts::holder::seed_contract(
            wallet.path(),
            "https://hub.example",
            &Default::default(),
        )
        .unwrap();
        publish_contracts(&wallet, 100).unwrap();
    }

    #[cfg(feature = "vaults")]
    #[test]
    fn records_of_a_restore_are_kept_or_said_why_not_and_none_opens_the_contracts() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        assert_eq!(bring_back(&wallet, &[]), Brought::default());
        let lost = RestoredRecord {
            key: [0xab; 32],
            status: Vec::new(),
            body: None,
        };
        let brought = bring_back(&wallet, std::slice::from_ref(&lost));
        assert_eq!(
            (brought.contracts, brought.recoveries, brought.problems),
            (
                0,
                0,
                vec!["contract record abababab: no hub holds its body".to_owned()]
            )
        );
        assert!(licash_contracts::holder::list(wallet.path())
            .unwrap()
            .is_empty());
        let garbage = RestoredRecord {
            body: Some(vec![9; 40]),
            ..lost
        };
        let brought = bring_back(&wallet, &[garbage]);
        assert_eq!((brought.contracts, brought.recoveries), (0, 0));
        assert_eq!(brought.problems.len(), 1, "{:?}", brought.problems);
        assert!(brought.problems[0].starts_with("contract record abababab: "));
    }

    #[tokio::test]
    async fn a_restore_is_told_with_its_contracts() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, "wallet.sqlite", 7);
        let none = restore(&wallet, &[], 86_400 * 3).await.unwrap();
        let shown = serde_json::to_value(none).unwrap();
        assert_eq!(shown["contracts"], 0);
        assert_eq!(shown["recoveries"], 0);
        assert_eq!(shown["contract_problems"], serde_json::json!([]));
    }

    #[test]
    fn a_status_is_told_as_the_view_reads_it() {
        let shown = serde_json::to_value(Status {
            hub: "http://hub.test".into(),
            price_sat: 2,
            kept_for_days: 90,
            last_written_at: Some(5),
            kept_until: None,
            parts: 1,
            last_audit_at: None,
            audit_ok: None,
            audit_reason: None,
            last_reason: Some("no room".into()),
            record_reason: None,
        })
        .unwrap();
        for key in [
            "hub",
            "price_sat",
            "kept_for_days",
            "last_written_at",
            "kept_until",
            "parts",
            "last_audit_at",
            "audit_ok",
            "audit_reason",
            "last_reason",
            "record_reason",
        ] {
            assert!(shown.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn the_sdks_record_reason_is_told_beside_the_reason_of_a_later_write() {
        let backup = |reason: Option<&str>, body_reason: Option<&str>| HubBackup {
            hub: "http://hub.test".into(),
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
        };
        let both = status_of(backup(Some("it asks 5 sat"), Some("refused"))).unwrap();
        assert_eq!(both.last_reason.as_deref(), Some("it asks 5 sat"));
        assert_eq!(both.record_reason.as_deref(), Some("refused"));
        let none = status_of(backup(None, None)).unwrap();
        assert_eq!((none.last_reason, none.record_reason), (None, None));
        let shown = serde_json::to_value(status_of(backup(None, None)).unwrap()).unwrap();
        assert_eq!(shown["record_reason"], serde_json::Value::Null);
        let keeps_none = HubBackup {
            terms: None,
            ..backup(None, None)
        };
        assert!(status_of(keeps_none).is_none());
    }
}
