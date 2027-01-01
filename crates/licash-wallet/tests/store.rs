//! The wallet's file: what it says it is, what it refuses, and what its
//! tables hold to.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use licash::spend::{lock_hash, ChainProfile};
use licash_api::SpendFee;
use licash_store::Kind;
use licash_wallet::{Phrase, Secret, Wallet};
use net::{Link, Net, HUB};
use rusqlite::Connection;

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

fn path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("wallet.sqlite")
}

#[test]
fn a_wallet_file_says_what_it_is_and_is_whole() {
    let dir = tempfile::tempdir().unwrap();
    drop(Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap());
    let db = Connection::open(path(&dir)).unwrap();
    let id: i64 = db
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    assert_eq!(id, 0x4C57_4C54);
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 15);
    let broken: Option<String> = db
        .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .ok()
        .filter(|ok| ok != "ok");
    assert_eq!(broken, None);
    let mut check = db.prepare("PRAGMA foreign_key_check").unwrap();
    assert!(check.query([]).unwrap().next().unwrap().is_none());
}

#[test]
fn a_file_of_an_earlier_layout_is_refused_and_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch("CREATE TABLE meta (one INTEGER); PRAGMA user_version = 16;")
            .unwrap();
    }
    let before = std::fs::read(path(&dir)).unwrap();
    let refused = Wallet::open(&path(&dir), Link(Net::new())).err().unwrap();
    assert!(refused.to_string().contains("earlier"), "{refused}");
    assert!(Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).is_err());
    assert_eq!(std::fs::read(path(&dir)).unwrap(), before);
}

/// A wallet of a build before value notes (schema 7) holds notes of
/// denominations; the ones before that (schema 6, 5) notes of earlier
/// formats still. This version reads none: each is refused and left byte
/// for byte, one of schema 7 naming the command that keeps its coins.
#[test]
fn a_wallet_of_the_builds_before_is_refused_and_left_as_it_is() {
    for schema in [5, 6, 7] {
        let dir = tempfile::tempdir().unwrap();
        drop(Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap());
        Connection::open(path(&dir))
            .unwrap()
            .execute(
                "UPDATE schema_versions SET version = ?1 WHERE component = 'wallet'",
                [schema],
            )
            .unwrap();
        let before = std::fs::read(path(&dir)).unwrap();
        let refused = Wallet::open(&path(&dir), Link(Net::new())).err().unwrap();
        let why = refused.to_string();
        let says = match schema {
            7 => "licash-wallet upgrade",
            _ => "earlier version",
        };
        assert!(
            why.contains(says)
                && !why.contains("beta-1")
                && why.contains(&format!("schema {schema}")),
            "{why}"
        );
        assert_eq!(std::fs::read(path(&dir)).unwrap(), before);
    }
}

/// A wallet file of the build before early releases (schema 8) is brought
/// to 9 at open: its rows kept, the table of releases made empty, so every
/// lock it holds counts as never released.
#[tokio::test]
async fn a_wallet_of_schema_8_steps_to_9_keeping_what_it_holds() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let lock = wallet
        .lock(
            HUB,
            &wallet.address(),
            Msat::sats(40),
            lock_hash(&[9; 32]),
            None,
        )
        .await
        .unwrap();
    let kept = wallet.balance().unwrap();
    drop(wallet);
    {
        // Schema 8 had neither the releases nor what 10 to 14 add.
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch(
            "DROP TABLE cold_privacy;
             DROP TABLE cold_plan;
             ALTER TABLE locks DROP COLUMN refused;
             ALTER TABLE locks DROP COLUMN void_refused;
             ALTER TABLE locks DROP COLUMN legacy;
                          DROP TABLE lock_releases;
             DROP TABLE lock_payees;
             DROP TABLE owed_tx_locks;
             DROP TABLE tx_evidence;
             ALTER TABLE locks DROP COLUMN tx_anchor;
             ALTER TABLE locks DROP COLUMN tx_bytes;
             DROP TABLE lock_parts;
             ALTER TABLE locks DROP COLUMN point;
             ALTER TABLE swaps DROP COLUMN tweak;
             ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 8 WHERE component = 'wallet';",
        )
        .unwrap();
    }
    let wallet = Wallet::open(&path(&dir), Link(net.clone())).unwrap();
    assert_eq!(wallet.balance().unwrap(), kept);
    assert_eq!(wallet.locks().unwrap()[0].id, lock.id);
    drop(wallet);
    let db = Connection::open(path(&dir)).unwrap();
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let released: i64 = db
        .query_row("SELECT COUNT(*) FROM lock_releases", [], |r| r.get(0))
        .unwrap();
    assert_eq!((version, released), (15, 0));
}

/// A wallet file of the build before transaction locks (schema 9) is
/// brought to 10 at open, and on to 14: its locks kept, none of them a
/// transaction's, the new tables empty.
#[tokio::test]
async fn a_wallet_of_schema_9_steps_to_10_keeping_what_it_holds() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let lock = wallet
        .lock(
            HUB,
            &wallet.address(),
            Msat::sats(40),
            lock_hash(&[9; 32]),
            None,
        )
        .await
        .unwrap();
    let kept = wallet.balance().unwrap();
    drop(wallet);
    {
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch(
            "DROP TABLE cold_privacy;
             DROP TABLE cold_plan;
             ALTER TABLE locks DROP COLUMN refused;
             ALTER TABLE locks DROP COLUMN void_refused;
             ALTER TABLE locks DROP COLUMN legacy;
                          DROP TABLE lock_payees;
             DROP TABLE owed_tx_locks;
             DROP TABLE tx_evidence;
             ALTER TABLE locks DROP COLUMN tx_anchor;
             ALTER TABLE locks DROP COLUMN tx_bytes;
             DROP TABLE lock_parts;
             ALTER TABLE locks DROP COLUMN point;
             ALTER TABLE swaps DROP COLUMN tweak;
             ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 9 WHERE component = 'wallet';",
        )
        .unwrap();
    }
    let wallet = Wallet::open(&path(&dir), Link(net.clone())).unwrap();
    assert_eq!(wallet.balance().unwrap(), kept);
    let locks = wallet.locks().unwrap();
    assert_eq!(
        (locks[0].id.as_str(), locks[0].tx),
        (lock.id.as_str(), false)
    );
    assert!(wallet.owed_tx_locks().unwrap().is_empty());
    drop(wallet);
    let db = Connection::open(path(&dir)).unwrap();
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let (payees, owed): (i64, i64) = (
        db.query_row("SELECT COUNT(*) FROM lock_payees", [], |r| r.get(0))
            .unwrap(),
        db.query_row("SELECT COUNT(*) FROM owed_tx_locks", [], |r| r.get(0))
            .unwrap(),
    );
    assert_eq!((version, payees, owed), (15, 0, 0));
}

/// A wallet file of the build before point locks (schema 10) is brought to
/// 11 at open: its locks kept, each a hash lock, and the wallet makes a
/// point lock on the file.
#[tokio::test]
async fn a_wallet_of_schema_10_steps_to_11_keeping_its_locks_hash_locks() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    net.open_point_locks(HUB);
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let lock = wallet
        .lock(
            HUB,
            &wallet.address(),
            Msat::sats(40),
            lock_hash(&[9; 32]),
            None,
        )
        .await
        .unwrap();
    let kept = wallet.balance().unwrap();
    drop(wallet);
    {
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch(
            "DROP TABLE cold_privacy;
             DROP TABLE cold_plan;
             ALTER TABLE locks DROP COLUMN refused;
             ALTER TABLE locks DROP COLUMN void_refused;
             ALTER TABLE locks DROP COLUMN legacy;
                          DROP TABLE lock_parts;
             ALTER TABLE locks DROP COLUMN point;
             ALTER TABLE swaps DROP COLUMN tweak;
             ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 10 WHERE component = 'wallet';",
        )
        .unwrap();
        db.execute(
            "INSERT INTO swaps (hash, provider, preimage, from_hub, to_hub, amount, fee, created_at)
             SELECT zeroblob(32), 'http://swaps.test', zeroblob(32), id, id, 5000, 1000, 1
             FROM hubs",
            [],
        )
        .unwrap();
    }
    let wallet = Wallet::open(&path(&dir), Link(net.clone())).unwrap();
    assert_eq!(wallet.balance().unwrap(), kept);
    let swaps = wallet.swaps().unwrap();
    assert_eq!(swaps.len(), 1);
    assert_eq!(swaps[0].state, licash_wallet::SwapState::Open);
    let locks = wallet.locks().unwrap();
    assert_eq!(
        (locks[0].id.as_str(), locks[0].point, locks[0].hash),
        (lock.id.as_str(), None, lock_hash(&[9; 32]))
    );
    let t = licash::crypto::ScalarBytes([9; 32]).to_nonzero().unwrap();
    let point = licash::crypto::Point::from_projective(&licash::crypto::generator_mul(&t));
    let made = wallet
        .lock_point(HUB, &wallet.address(), Msat::sats(10), &point, None)
        .await
        .unwrap();
    assert_eq!(made.point, Some(point.0));
    assert_eq!(wallet.locks().unwrap()[0].point, Some(point.0));
    drop(wallet);
    let db = Connection::open(path(&dir)).unwrap();
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 15);
    let tweak: Option<Vec<u8>> = db
        .query_row("SELECT tweak FROM swaps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tweak, None);
    let parts: i64 = db
        .query_row("SELECT COUNT(*) FROM lock_parts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(parts, 0);
}

/// A wallet file of the build before refused locks (schema 12) is brought
/// to 13 at open: its locks kept, none of them refused, voided or marked
/// as given up by an earlier version, and its new columns usable.
#[tokio::test]
async fn a_wallet_of_schema_12_steps_to_13_keeping_its_locks_unrefused() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let lock = wallet
        .lock(
            HUB,
            &wallet.address(),
            Msat::sats(40),
            lock_hash(&[9; 32]),
            None,
        )
        .await
        .unwrap();
    let kept = wallet.balance().unwrap();
    drop(wallet);
    {
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch(
            "ALTER TABLE locks DROP COLUMN refused;
             ALTER TABLE locks DROP COLUMN void_refused;
             ALTER TABLE locks DROP COLUMN legacy;
             ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 12 WHERE component = 'wallet';",
        )
        .unwrap();
    }
    let wallet = Wallet::open(&path(&dir), Link(net.clone())).unwrap();
    assert_eq!(wallet.balance().unwrap(), kept);
    let locks = wallet.locks().unwrap();
    assert_eq!(
        (locks[0].id.as_str(), &locks[0].state),
        (lock.id.as_str(), &licash_wallet::LockState::Locked)
    );
    drop(wallet);
    let db = Connection::open(path(&dir)).unwrap();
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let (refused, void_refused, legacy): (Option<String>, Option<String>, i64) = db
        .query_row("SELECT refused, void_refused, legacy FROM locks", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(
        (version, refused, void_refused, legacy),
        (15, None, None, 0)
    );
}

/// A wallet file of the build before signed receipts (schema 13) is brought
/// forward at open: the three receipt tables exist, empty, and are what a
/// fresh wallet's are, with no foreign keys.
#[test]
fn a_wallet_of_schema_13_steps_forward_with_empty_receipt_tables() {
    let dir = tempfile::tempdir().unwrap();
    drop(Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap());
    let fresh = receipt_tables(&Connection::open(path(&dir)).unwrap());
    assert_eq!(fresh.len(), 5);
    {
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch(
            "DROP TABLE receipt_invoices;
             DROP TABLE receipt_offers;
             DROP TABLE receipt_cursors;
             DROP TABLE receipt_orders;
             DROP TABLE receipt_acceptances;
             ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 13 WHERE component = 'wallet';",
        )
        .unwrap();
    }
    drop(Wallet::open(&path(&dir), Link(Net::new())).unwrap());
    let db = Connection::open(path(&dir)).unwrap();
    let version: i64 = db
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'wallet'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 15);
    assert_eq!(receipt_tables(&db), fresh);
    for table in ["receipt_invoices", "receipt_orders", "receipt_acceptances"] {
        let rows: i64 = db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "{table}");
        let keys: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM pragma_foreign_key_list('{table}')"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(keys, 0, "{table}");
    }
    db.execute(
        "INSERT INTO receipt_invoices VALUES (x'01', zeroblob(64), NULL)",
        [],
    )
    .unwrap();
    assert!(db
        .execute(
            "INSERT INTO receipt_invoices VALUES (x'02', zeroblob(63), NULL)",
            []
        )
        .is_err());
    assert!(db
        .execute(
            "INSERT INTO receipt_invoices VALUES (x'03', zeroblob(64), zeroblob(31))",
            []
        )
        .is_err());
    assert!(db
        .execute("INSERT INTO receipt_orders VALUES (zeroblob(31), x'')", [])
        .is_err());
    assert!(db
        .execute(
            "INSERT INTO receipt_acceptances VALUES (zeroblob(32), zeroblob(63))",
            []
        )
        .is_err());
}

fn receipt_tables(db: &Connection) -> Vec<String> {
    let mut stmt = db
        .prepare("SELECT sql FROM sqlite_schema WHERE type = 'table' AND name GLOB 'receipt_*' ORDER BY name")
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A wallet file of schema 12 whose lock an earlier version gave up opens
/// with it as it was: no work is done at open, the hub is not asked, and
/// its notes stay free.
#[tokio::test]
async fn a_wallet_of_schema_12_with_a_given_up_lock_opens_with_it_unchanged() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    wallet
        .lock(
            HUB,
            &wallet.address(),
            Msat::sats(40),
            lock_hash(&[9; 32]),
            None,
        )
        .await
        .unwrap();
    drop(wallet);
    let rows = |db: &Connection| -> (Option<String>, i64, i64) {
        db.query_row(
            "SELECT abandoned, (SELECT COUNT(*) FROM notes WHERE spent_by IS NULL AND gone_at IS NULL),
                (SELECT COUNT(*) FROM notes WHERE spent_kind = 'lock') FROM locks",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    {
        let db = Connection::open(path(&dir)).unwrap();
        db.execute_batch(
            "UPDATE locks SET abandoned = 'Timing: refused', certificate = NULL;
             UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_kind = 'lock';
             ALTER TABLE locks DROP COLUMN refused;
             ALTER TABLE locks DROP COLUMN void_refused;
             ALTER TABLE locks DROP COLUMN legacy;
             ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 12 WHERE component = 'wallet';",
        )
        .unwrap();
    }
    let asked = net.asked.lock().unwrap().len();
    let wallet = Wallet::open(&path(&dir), Link(net.clone())).unwrap();
    drop(wallet);
    assert_eq!(net.asked.lock().unwrap().len(), asked);
    let db = Connection::open(path(&dir)).unwrap();
    let (abandoned, free, reserved) = rows(&db);
    assert_eq!(abandoned.as_deref(), Some("Timing: refused"));
    assert!(free > 0 && reserved == 0);
    let (refused, void_refused, legacy): (Option<String>, Option<String>, i64) = db
        .query_row("SELECT refused, void_refused, legacy FROM locks", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!((refused, void_refused, legacy), (None, None, 0));
}

/// A wallet file of a later build is refused, and left byte for byte.
#[test]
fn a_wallet_of_a_later_schema_is_refused_and_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    drop(Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap());
    Connection::open(path(&dir))
        .unwrap()
        .execute(
            "UPDATE schema_versions SET version = 16 WHERE component = 'wallet'",
            [],
        )
        .unwrap();
    let before = std::fs::read(path(&dir)).unwrap();
    let refused = Wallet::open(&path(&dir), Link(Net::new())).err().unwrap();
    assert!(
        refused.to_string().contains("wallet schema 16"),
        "{refused}"
    );
    assert_eq!(std::fs::read(path(&dir)).unwrap(), before);
}

#[test]
fn a_file_of_another_actor_or_without_a_wallet_in_it_is_no_wallet() {
    let dir = tempfile::tempdir().unwrap();
    drop(licash_store::create(&path(&dir), Kind::Hub).unwrap());
    let refused = Wallet::open(&path(&dir), Link(Net::new())).err().unwrap();
    assert!(refused.to_string().contains("hub database"), "{refused}");

    let other = dir.path().join("other.sqlite");
    drop(licash_store::create(&other, Kind::Wallet).unwrap());
    let refused = Wallet::open(&other, Link(Net::new())).err().unwrap();
    assert!(refused.to_string().contains("no wallet in"), "{refused}");
}

#[tokio::test]
async fn a_note_is_spent_by_a_kind_of_payment_or_by_none() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let db = Connection::open(path(&dir)).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let take = |set: &str| db.execute(&format!("UPDATE notes SET {set} WHERE amount = 100000"), []);
    assert!(take("spent_by = x'01'").is_err());
    assert!(take("spent_kind = 'send'").is_err());
    assert!(take("spent_by = x'01', spent_kind = 'refund'").is_err());
    assert_eq!(take("spent_by = x'01', spent_kind = 'lock'").unwrap(), 1);
    assert!(take("spent_by = NULL").is_err());
    assert_eq!(take("spent_by = NULL, spent_kind = NULL").unwrap(), 1);
}

#[tokio::test]
async fn a_lock_settles_once_on_a_branch_and_a_pay_names_its_preimage() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(net.clone())).unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 100))
        .unwrap();
    let lock = wallet
        .lock(
            HUB,
            &wallet.address(),
            Msat::sats(40),
            lock_hash(&[9; 32]),
            None,
        )
        .await
        .unwrap();
    let id = hex::decode(&lock.id).unwrap();
    let db = Connection::open(path(&dir)).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let settle = |branch: &str, preimage: Option<&[u8]>| {
        db.execute(
            "INSERT INTO lock_settlements (id, branch, preimage, settled_at)
             VALUES (?1, ?2, ?3, 1)",
            rusqlite::params![id, branch, preimage],
        )
    };
    assert!(settle("pay", None).is_err());
    assert!(settle("paid", Some(&[9; 32])).is_err());
    assert!(settle("pay", Some(&[9; 5])).is_err());
    assert_eq!(settle("refund", None).unwrap(), 1);
    assert!(settle("refund", None).is_err());
    // No lock settles that was never made.
    let unknown = db.execute(
        "INSERT INTO lock_settlements (id, branch, settled_at) VALUES (x'00', 'refund', 1)",
        [],
    );
    assert!(unknown.is_err());
}

#[test]
fn one_backup_holds_the_tables_of_every_component_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap();
    // Another module of the process, with a connection of its own.
    let mut other = licash_store::open(&path(&dir), Kind::Wallet).unwrap();
    licash_store::component(
        &mut other,
        "elsewhere",
        1,
        "CREATE TABLE elsewhere_things (n INTEGER) STRICT;",
    )
    .unwrap();
    licash_store::write(&mut other, |tx| {
        tx.execute("INSERT INTO elsewhere_things VALUES (42)", [])?;
        Ok::<_, licash_store::Error>(())
    })
    .unwrap();
    let to = dir.path().join("copy.sqlite");
    wallet.backup_to(&to).unwrap();
    let copy = licash_store::open(&to, Kind::Wallet).unwrap();
    let n: i64 = copy
        .query_row("SELECT n FROM elsewhere_things", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 42);
    assert_eq!(
        licash_store::component_version(&copy, "wallet").unwrap(),
        Some(15)
    );
}

fn offer(provider: &str, cost: u64) -> licash_wallet::ProviderOffer {
    licash_wallet::ProviderOffer {
        provider: provider.into(),
        cost: Msat::from_msat(cost),
        terms: vec![cost],
    }
}

fn market_made(path: &std::path::Path) -> bool {
    let db = Connection::open(path).unwrap();
    let made: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM schema_versions WHERE component = 'market'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    made == 1
}

/// A file made before the market kept nothing of it, and ranking reads it
/// as empty without making it: a wallet that only looks changes no file.
#[test]
fn ranking_reads_a_file_without_the_market_as_empty_and_makes_nothing() {
    use licash_wallet::ProviderKind;
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap();
    let offers = [offer("http://a.test/", 0), offer("http://b.test", 1_000)];
    let order = wallet
        .rank_offers(ProviderKind::Swap, "x>y", &offers, Msat::sats(1_000))
        .unwrap();
    assert_eq!(order.len(), 2);
    assert!(!market_made(&path(&dir)));
}

/// A refusal seen before any lock makes the table, ends what was chosen
/// for any scope, and leaves the provider last for a minute.
#[test]
fn a_refusal_makes_the_market_and_the_provider_waits_and_is_not_kept() {
    use licash_wallet::ProviderKind;
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(&path(&dir), &[7; 32], REGTEST, Link(Net::new())).unwrap();
    let offers = [offer("http://a.test", 0), offer("http://b.test", 5_000)];
    let kind = ProviderKind::Payout;
    // What is chosen first, with none proven, is kept while it holds.
    let first = wallet
        .rank_offers(kind, "http://hub.test", &offers, Msat::sats(1_000))
        .unwrap()[0];
    for _ in 0..20 {
        let again = wallet
            .rank_offers(kind, "http://hub.test", &offers, Msat::sats(1_000))
            .unwrap();
        assert_eq!(again[0], first);
    }
    // A refusal ends the choice, and the provider waits, last.
    let chosen = &offers[first].provider;
    wallet.provider_declined(kind, chosen).unwrap();
    assert!(market_made(&path(&dir)));
    let order = wallet
        .rank_offers(kind, "http://hub.test", &offers, Msat::sats(1_000))
        .unwrap();
    assert_eq!(offers[order[1]].provider, *chosen);
    assert_ne!(order[0], first);
    // Another kind has its own records and choice.
    let other = wallet
        .rank_offers(ProviderKind::Swap, "a>b", &offers, Msat::sats(1_000))
        .unwrap();
    assert_eq!(other.len(), 2);
}

fn columns(db: &Connection) -> Vec<(String, String, bool)> {
    db.prepare("PRAGMA table_info(meta)")
        .unwrap()
        .query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The wallet's file as the build before 12 words wrote it (schema 14).
fn before_words(path: &std::path::Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE meta DROP COLUMN words;
             UPDATE schema_versions SET version = 14 WHERE component = 'wallet';",
        )
        .unwrap();
}

/// A wallet from before 12 words keeps its seed and address, and has no
/// words, whether its file holds the seed or its application does.
#[test]
fn a_wallet_of_schema_14_opens_as_before_with_no_words() {
    let dir = tempfile::tempdir().unwrap();
    let link = || Link(Net::new());
    let address = Wallet::create(&path(&dir), &[7; 32], REGTEST, link())
        .unwrap()
        .address();
    let fresh = columns(&Connection::open(path(&dir)).unwrap());
    before_words(&path(&dir));
    {
        let db = Connection::open(path(&dir)).unwrap();
        assert_eq!(
            Secret::in_file(&db).unwrap().unwrap(),
            Secret::of_seed(&[7; 32]),
            "read as it is"
        );
    }
    let wallet = Wallet::open(&path(&dir), link()).unwrap();
    assert_eq!(wallet.address(), address);
    assert_eq!(wallet.backup_seed().unwrap(), [7; 32]);
    assert!(!wallet.has_words().unwrap());
    let refused = wallet.backup_words().unwrap_err().to_string();
    assert!(refused.contains("new wallet"), "{refused}");
    drop(wallet);
    assert_eq!(columns(&Connection::open(path(&dir)).unwrap()), fresh);

    let apart = dir.path().join("apart.sqlite");
    drop(Wallet::create_without_seed(&apart, &[7; 32], REGTEST, link()).unwrap());
    before_words(&apart);
    let wallet = Wallet::open_with_seed(&apart, &[7; 32], link()).unwrap();
    assert_eq!(wallet.address(), address);
    assert!(wallet.backup_seed().is_err());
}

#[test]
fn a_wallet_shows_its_words_again_and_opens_from_them() {
    let dir = tempfile::tempdir().unwrap();
    let link = || Link(Net::new());
    let words = Phrase::generate();
    let wallet = Wallet::create_of(&path(&dir), &words, REGTEST, link()).unwrap();
    let address = wallet.address();
    let copy = dir.path().join("copy.sqlite");
    wallet.backup_to(&copy).unwrap();
    drop(wallet);
    for file in [path(&dir), copy] {
        let wallet = Wallet::open(&file, link()).unwrap();
        assert_eq!(wallet.address(), address);
        assert!(wallet.has_words().unwrap());
        assert_eq!(wallet.backup_words().unwrap(), words);
    }
    let again = Phrase::parse(&words.words()).unwrap();
    let wallet = Wallet::create_of(&dir.path().join("again"), &again, REGTEST, link()).unwrap();
    assert_eq!(wallet.address(), address);
}

#[test]
fn words_that_are_not_of_the_seed_are_not_shown() {
    let dir = tempfile::tempdir().unwrap();
    let link = || Link(Net::new());
    drop(Wallet::create_of(&path(&dir), &Phrase::generate(), REGTEST, link()).unwrap());
    Connection::open(path(&dir))
        .unwrap()
        .execute("UPDATE meta SET words = zeroblob(16)", [])
        .unwrap();
    let wallet = Wallet::open(&path(&dir), link()).unwrap();
    assert!(!wallet.has_words().unwrap());
}

/// A build from before the words takes out the seed alone: refused, so
/// that the words never stay behind it. This one takes out both, of files
/// before them too, leaving no byte of either.
#[test]
fn the_words_never_outlive_the_seed_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let link = || Link(Net::new());
    let words = Phrase::generate();
    drop(Wallet::create_of(&path(&dir), &words, REGTEST, link()).unwrap());
    let words = Secret::from(words);
    let db = Connection::open(path(&dir)).unwrap();
    assert!(db.execute("UPDATE meta SET seed = NULL", []).is_err());
    Secret::blank_in_file(&db).unwrap();
    assert_eq!(Secret::in_file(&db).unwrap(), None);
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    let bytes = std::fs::read(path(&dir)).unwrap();
    for secret in [words.bytes(), words.seed().as_slice()] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret));
    }
    words.put_in_file(&db).unwrap();
    assert_eq!(Secret::in_file(&db).unwrap(), Some(words));
    drop(db);

    let old = dir.path().join("old.sqlite");
    drop(Wallet::create(&old, &[7; 32], REGTEST, link()).unwrap());
    before_words(&old);
    let db = Connection::open(&old).unwrap();
    Secret::blank_in_file(&db).unwrap();
    assert_eq!(Secret::in_file(&db).unwrap(), None);
}
