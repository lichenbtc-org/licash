//! Giving up the notes of a wallet of the build before value notes
//! (schema 7), keeping its coins on Bitcoin.
//!
//! `fixtures/wallet-v7.sqlite` is a wallet file written once by the code
//! of commit e97e7cc3, the last before value notes, and checkpointed: a
//! wallet of seed `[7; 32]` on regtest with a hub, ten notes of
//! denominations (one of them gone), the tables of the contracts component
//! with two contracts (one not ended, one dead) and of another component,
//! a deposit and two payouts (one failed), four silent payment coins (one
//! free, one reserved by a transaction the wallet made, one by an owner
//! unknown, one spent in a block), cold storage with two coins, and where
//! it scanned. It is never regenerated: it stands for the files in the
//! field.

#[allow(dead_code)]
mod net;
use std::path::{Path, PathBuf};

use licash::spend::ChainProfile;
use licash_store::Kind;
use licash_wallet::{
    give_up_notes, give_up_notes_in_place, upgrade_stamp, upgrade_summary, Counted, HubNotes,
    UpgradeSummary, Wallet,
};
use net::{Link, Net};
use rusqlite::{types::Value, Connection};

const FIXTURE: &[u8] = include_bytes!("fixtures/wallet-v7.sqlite");
const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

fn path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("wallet.sqlite")
}

/// A directory with the fixture as its `wallet.sqlite`.
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(path(&dir), FIXTURE).unwrap();
    dir
}

fn rows(db: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut stmt = db.prepare(sql).unwrap();
    let columns = stmt.column_count();
    let rows = stmt
        .query_map([], |r| {
            (0..columns)
                .map(|i| r.get::<_, Value>(i))
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap();
    rows.map(Result::unwrap).collect()
}

fn id(byte: u8) -> String {
    hex::encode([byte; 32])
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

#[test]
fn a_wallet_of_schema_7_is_refused_by_open_and_left_as_it_is() {
    let dir = fixture();
    let refused = Wallet::open(&path(&dir), Link(Net::new())).err().unwrap();
    let why = refused.to_string();
    assert!(
        why.contains("schema 7")
            && why.contains("licash-wallet upgrade")
            && why.contains("docs/wallet-cli.md")
            && !why.contains("beta-1"),
        "{why}"
    );
    assert_eq!(std::fs::read(path(&dir)).unwrap(), FIXTURE);
}

#[test]
fn the_summary_tells_what_is_given_up_and_what_is_kept_and_writes_nothing() {
    let dir = fixture();
    let summary = upgrade_summary(&path(&dir)).unwrap().unwrap();
    assert_eq!(
        summary,
        UpgradeSummary {
            network: "regtest".to_owned(),
            notes: vec![HubNotes {
                hub: "http://hub.test".to_owned(),
                count: 9,
                msat: 348_000,
            }],
            contracts: Counted {
                count: 1,
                total: 40_000
            },
            payouts: 1,
            deposits: 1,
            owed_locks: 0,
            unconfirmed_spends: 1,
            coins: Counted {
                count: 3,
                total: 100_000
            },
            cold: Some(Counted {
                count: 1,
                total: 70_000
            }),
        }
    );
    assert!(summary.pending());
    assert_eq!(std::fs::read(path(&dir)).unwrap(), FIXTURE);
    assert!(!dir.path().join("wallet.sqlite-wal").exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_wallet_of_schema_7_with_nothing_under_way_has_nothing_pending() {
    let dir = fixture();
    let db = Connection::open(path(&dir)).unwrap();
    db.execute_batch(
        "DELETE FROM contracts; DELETE FROM payouts; DELETE FROM deposits;
         DELETE FROM notes; DELETE FROM silent_spends;
         UPDATE silent_coins SET spent_by = NULL WHERE spent_height IS NULL;",
    )
    .unwrap();
    drop(db);
    let summary = upgrade_summary(&path(&dir)).unwrap().unwrap();
    assert!(!summary.pending(), "{summary:?}");
    assert_eq!(summary.coins.total, 100_000);
}

#[test]
fn the_wallet_is_of_this_build_with_its_coins_and_nothing_else() {
    let dir = fixture();
    let original = tempfile::tempdir().unwrap();
    std::fs::write(path(&original), FIXTURE).unwrap();
    let before = Connection::open(path(&original)).unwrap();
    let aside = give_up_notes(&path(&dir)).unwrap();
    assert!(aside.starts_with(dir.path().join("wallet.sqlite.before-value-notes")));

    let db = Connection::open(path(&dir)).unwrap();
    let fresh = tempfile::tempdir().unwrap();
    drop(Wallet::create(&path(&fresh), &[7; 32], REGTEST, Link(Net::new())).unwrap());
    let made = Connection::open(path(&fresh)).unwrap();
    let schema = "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name";
    assert_eq!(rows(&db, schema), rows(&made, schema));
    let versions = "SELECT component, version FROM schema_versions";
    assert_eq!(rows(&db, versions), rows(&made, versions));
    let integrity: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    assert!(db
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query([])
        .unwrap()
        .next()
        .unwrap()
        .is_none());

    for kept in [
        "meta",
        "silent_scan",
        "silent_blocks",
        "silent_spends",
        "silent_fallback",
        "cold",
        "cold_coins",
    ] {
        let all = format!("SELECT * FROM {kept} ORDER BY rowid");
        assert_eq!(rows(&db, &all), rows(&before, &all), "{kept}");
    }
    let coins = "SELECT txid, vout, value, output, tweak, label, height, spent_by, spent_height
                 FROM silent_coins ORDER BY txid";
    let mut expected = rows(&before, coins);
    assert_eq!(expected.len(), 4);
    let reserved: Vec<_> = expected
        .iter()
        .map(|c| match &c[7] {
            Value::Blob(by) => by[0],
            _ => 0,
        })
        .collect();
    assert_eq!(reserved, [0, 0x99, 0xC3, 0xD4]);
    expected[1][7] = Value::Null;
    assert_eq!(rows(&db, coins), expected);

    let wallet = Wallet::open(&path(&dir), Link(Net::new())).unwrap();
    let again = Wallet::create(
        &path(&fresh).with_extension("x"),
        &[7; 32],
        REGTEST,
        Link(Net::new()),
    )
    .unwrap();
    assert_eq!(wallet.address(), again.address());
    assert!(wallet
        .balance()
        .unwrap()
        .iter()
        .all(|b| b.available.msat() == 0));
    let coins = wallet.silent_coins().unwrap();
    assert_eq!(coins.iter().map(|c| c.value).sum::<u64>(), 100_000);
    assert_eq!(coins.iter().filter(|c| c.spending.is_some()).count(), 1);
}

#[test]
fn what_the_wallet_gave_up_is_kept_aside_for_the_build_before_to_read() {
    let dir = fixture();
    let beside = dir.path();
    write(&beside.join("wallet.sqlite.bearer/a.sqlite"), "bearer");
    write(&beside.join("wallet.sqlite.codes/1.sqlite"), "code");
    write(&beside.join("wallet.sqlite.collect"), "collect");
    write(&beside.join("contracts").join(id(0x11)).join("1"), "one");
    write(&beside.join("contracts").join(id(0x22)).join("2"), "two");
    write(
        &beside.join("contracts").join(id(0x33)).join("3"),
        "other's",
    );
    write(&beside.join("other.sqlite"), "another wallet");

    let aside = give_up_notes(&path(&dir)).unwrap();

    for gone in [
        "wallet.sqlite.bearer",
        "wallet.sqlite.codes",
        "wallet.sqlite.collect",
    ] {
        assert!(!beside.join(gone).exists(), "{gone}");
    }
    assert!(!beside.join("contracts").join(id(0x11)).exists());
    assert!(!beside.join("contracts").join(id(0x22)).exists());
    assert_eq!(
        std::fs::read_to_string(beside.join("contracts").join(id(0x33)).join("3")).unwrap(),
        "other's"
    );
    assert!(beside.join("other.sqlite").exists());
    assert_eq!(
        std::fs::read_to_string(aside.join("wallet.sqlite.bearer/a.sqlite")).unwrap(),
        "bearer"
    );
    assert_eq!(
        std::fs::read_to_string(aside.join("wallet.sqlite.codes/1.sqlite")).unwrap(),
        "code"
    );
    assert_eq!(
        std::fs::read_to_string(aside.join("wallet.sqlite.collect")).unwrap(),
        "collect"
    );
    assert_eq!(
        std::fs::read_to_string(aside.join("contracts").join(id(0x11)).join("1")).unwrap(),
        "one"
    );
    assert_eq!(
        std::fs::read_to_string(aside.join("contracts").join(id(0x22)).join("2")).unwrap(),
        "two"
    );

    let copy = licash_store::inspect(&aside.join("wallet.sqlite"), Kind::Wallet)
        .unwrap()
        .unwrap();
    assert_eq!(
        licash_store::component_version(&copy, "wallet").unwrap(),
        Some(7)
    );
    let original = tempfile::tempdir().unwrap();
    std::fs::write(path(&original), FIXTURE).unwrap();
    let before = Connection::open(path(&original)).unwrap();
    let schema = "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name";
    assert_eq!(rows(&copy, schema), rows(&before, schema));
    for table in [
        "notes",
        "sends",
        "contracts",
        "silent_coins",
        "payouts",
        "other_things",
    ] {
        let all = format!("SELECT * FROM {table} ORDER BY rowid");
        assert_eq!(rows(&copy, &all), rows(&before, &all), "{table}");
    }
    assert_eq!(
        rows(&copy, "SELECT COUNT(*) FROM notes"),
        [[Value::Integer(10)]]
    );
}

#[cfg(unix)]
#[test]
fn the_directory_aside_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture();
    let aside = give_up_notes(&path(&dir)).unwrap();
    for private in [aside.clone(), aside.parent().unwrap().to_owned()] {
        let mode = std::fs::metadata(&private).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{}", private.display());
    }
    let mode = std::fs::metadata(aside.join("wallet.sqlite"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0);
}

#[test]
fn an_upgraded_wallet_has_nothing_to_give_up() {
    let dir = fixture();
    give_up_notes(&path(&dir)).unwrap();
    assert_eq!(upgrade_summary(&path(&dir)).unwrap(), None);
    let refused = give_up_notes(&path(&dir)).unwrap_err().to_string();
    assert!(refused.contains("already upgraded"), "{refused}");
    Wallet::open(&path(&dir), Link(Net::new())).unwrap();
}

#[test]
fn a_wallet_of_an_earlier_schema_or_none_is_refused_and_left_as_it_is() {
    let dir = fixture();
    Connection::open(path(&dir))
        .unwrap()
        .execute(
            "UPDATE schema_versions SET version = 6 WHERE component = 'wallet'",
            [],
        )
        .unwrap();
    let before = std::fs::read(path(&dir)).unwrap();
    let summary = upgrade_summary(&path(&dir)).unwrap_err().to_string();
    let given = give_up_notes(&path(&dir)).unwrap_err().to_string();
    for why in [summary, given] {
        assert!(why.contains("schema 6") && !why.contains("beta-1"), "{why}");
    }
    assert_eq!(std::fs::read(path(&dir)).unwrap(), before);
    assert!(!dir.path().join("wallet.sqlite.before-value-notes").exists());

    let missing = dir.path().join("missing.sqlite");
    assert!(upgrade_summary(&missing).is_err());
    assert!(give_up_notes(&missing).is_err());
}

#[test]
fn a_failed_upgrade_leaves_the_wallet_and_the_files_beside_it_as_they_were() {
    let dir = fixture();
    Connection::open(path(&dir))
        .unwrap()
        .execute_batch("DROP TABLE cold_coins")
        .unwrap();
    write(&dir.path().join("wallet.sqlite.collect"), "collect");
    write(
        &dir.path().join("contracts").join(id(0x11)).join("1"),
        "one",
    );
    let before = Connection::open(path(&dir)).unwrap();
    let all = "SELECT * FROM notes ORDER BY rowid";
    let notes = rows(&before, all);
    drop(before);

    assert!(give_up_notes(&path(&dir)).is_err());

    assert_eq!(
        std::fs::read_to_string(dir.path().join("wallet.sqlite.collect")).unwrap(),
        "collect"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("contracts").join(id(0x11)).join("1")).unwrap(),
        "one"
    );
    let db = Connection::open(path(&dir)).unwrap();
    assert_eq!(rows(&db, all), notes);
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 7);
}

#[test]
fn giving_up_in_place_makes_the_same_wallet_and_moves_nothing() {
    let dir = fixture();
    write(&dir.path().join("wallet.sqlite.collect"), "collect");
    let apart = fixture();
    give_up_notes(&path(&apart)).unwrap();

    give_up_notes_in_place(&path(&dir)).unwrap();

    assert_eq!(
        std::fs::read_to_string(dir.path().join("wallet.sqlite.collect")).unwrap(),
        "collect"
    );
    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["wallet.sqlite", "wallet.sqlite.collect"]);
    let (here, there) = (
        Connection::open(path(&dir)).unwrap(),
        Connection::open(path(&apart)).unwrap(),
    );
    for sql in [
        "SELECT type, name, sql FROM sqlite_schema ORDER BY type, name",
        "SELECT component, version FROM schema_versions",
        "SELECT * FROM meta",
        "SELECT * FROM silent_coins ORDER BY txid",
        "SELECT * FROM cold_coins ORDER BY rowid",
    ] {
        assert_eq!(rows(&here, sql), rows(&there, sql), "{sql}");
    }
    assert_eq!(upgrade_summary(&path(&dir)).unwrap(), None);
    Wallet::open(&path(&dir), Link(Net::new())).unwrap();
    let again = give_up_notes_in_place(&path(&dir)).unwrap_err().to_string();
    assert!(again.contains("already upgraded"), "{again}");
}

#[test]
fn giving_up_in_place_leaves_a_wallet_it_cannot_upgrade_as_it_was() {
    let dir = fixture();
    Connection::open(path(&dir))
        .unwrap()
        .execute_batch("DROP TABLE cold_coins")
        .unwrap();
    let before = std::fs::read(path(&dir)).unwrap();
    assert!(give_up_notes_in_place(&path(&dir)).is_err());
    assert_eq!(std::fs::read(path(&dir)).unwrap(), before);
    assert!(give_up_notes_in_place(&dir.path().join("missing.sqlite")).is_err());
}

#[test]
fn a_stamp_names_the_copy_a_caller_keeps() {
    assert_eq!(upgrade_stamp(1_700_000_000), "20231114T221320Z");
}
