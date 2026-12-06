//! Encrypted backup files of the web wallet, in the format the Android core
//! writes to a synced folder and the desktop app saves
//! (`licash_mobile::snapshot`: the same functions pack, seal, open and unpack
//! them): a snapshot of the wallet's database, its contacts and its app file.
//! One file restores on Android or the desktop app, and one of theirs
//! here.
//!
//! The wallet's database is read and written through a scratch SQLite (the
//! worker's in-memory one, [`Scratch`]) and the bytes in between: the seed
//! the web keeps sealed under the person's password, never in the wallet's
//! file, is put into the copy that is exported (Android opens a wallet from
//! its file alone) and blanked from the one installed. A file is verified
//! whole, in the scratch, before anything is written.
//!
//! Vaults (contracts) are not run by the web wallet: a backup that holds
//! any is refused, to be restored where they can be.

use base64::{engine::general_purpose::STANDARD, Engine};
use licash::address::OwnerKeys;
use licash_mobile::{
    donations::Pinned,
    snapshot::{self, snapshot_name, Keys, HEADER, NONCE, SNAPSHOT, TAG},
};
use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::views::*;

/// The most a snapshot unpacks to in the worker's memory.
const MOST_UNPACKED: u64 = 512 * 1024 * 1024;

/// A file of a backup, with its name in the backup's folder, as the view
/// passes and receives them: its bytes in base64.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Staged {
    pub name: String,
    pub base64: String,
}

/// What `prepare_backup` answers: the step, and the files it says to write.
#[derive(Debug, Serialize)]
pub struct Prepared {
    pub step: Value,
    pub files: Vec<Staged>,
}

/// The newest backup found that restores whole (`BackupFound` in `types.ts`).
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Found {
    pub generation: u64,
    pub made_at: u64,
    pub newer_unusable: u32,
    pub writers: u32,
}

/// A database to work on in memory, apart from the wallet's file.
pub trait Scratch {
    /// A database holding `bytes`.
    fn open(&self, bytes: &[u8]) -> Result<Connection, Failure>;
    /// What the database `open` made holds, once its connection is closed.
    fn read(&self) -> Result<Vec<u8>, Failure>;
    /// Forget it.
    fn discard(&self);
}

fn invalid(error: impl std::fmt::Display) -> Failure {
    Failure::invalid(format!("{error:#}"))
}

/// What a snapshot is made of.
pub struct Making<'a> {
    pub seed: &'a [u8; 32],
    pub network: &'a str,
    /// The contacts as kept (a JSON array), if any.
    pub contacts: Option<&'a str>,
    /// The first block looked in for payments, and the donation provider
    /// kept (as JSON), as the app file says them.
    pub birthday: Option<u32>,
    pub donations: Option<&'a str>,
    pub generation: u64,
    /// Seconds since 1970.
    pub made_at: u64,
    pub writer: [u8; 4],
    pub nonce: [u8; NONCE],
}

/// The wallet's database `db` with its seed put in, as Android keeps it (the
/// file alone opens the wallet), and vacuumed: what a backup holds of it.
/// The copy is sealed or kept private, which the seed in it is no secret from.
fn injected(scratch: &impl Scratch, db: &[u8], seed: &[u8; 32]) -> Result<Vec<u8>, Failure> {
    let c = scratch.open(db)?;
    let owner = OwnerKeys::from_seed(seed).map_err(Failure::failed)?;
    let address: Vec<u8> = c
        .query_row("SELECT address FROM meta WHERE one = 1", [], |r| r.get(0))
        .map_err(invalid)?;
    if address != owner.address().to_bytes().as_slice() {
        return Err(Failure::invalid("not this wallet's seed"));
    }
    let changed = c
        .execute("UPDATE meta SET seed = ?1 WHERE one = 1", [seed.as_slice()])
        .map_err(invalid)?;
    if changed != 1 {
        return Err(Failure::failed("the wallet's file has no owner"));
    }
    // What the file holds of rows deleted since is not backed up.
    c.execute_batch("VACUUM").map_err(invalid)?;
    drop(c);
    let bytes = scratch.read()?;
    scratch.discard();
    Ok(bytes)
}

/// The files of a backup of the wallet: its database, its contacts and what
/// the app file says of it.
fn kept_files(
    scratch: &impl Scratch,
    db: &[u8],
    making: &Making<'_>,
) -> Result<Vec<(String, Vec<u8>)>, Failure> {
    let wallet = injected(scratch, db, making.seed)?;
    let mut files = vec![("wallet.sqlite".to_owned(), wallet)];
    if let Some(contacts) = making.contacts {
        crate::contacts::load(Some(contacts))?;
        files.push(("contacts.json".to_owned(), contacts.as_bytes().to_vec()));
    }
    let mut app = serde_json::Map::new();
    if let Some(birthday) = making.birthday {
        app.insert("birthday".into(), json!(birthday));
    }
    if let Some(pin) = making
        .donations
        .and_then(|text| serde_json::from_str::<Pinned>(text).ok())
    {
        app.insert("donations".into(), json!(pin));
    }
    if !app.is_empty() {
        let text = serde_json::to_vec(&app).map_err(Failure::failed)?;
        files.push(("app.json".to_owned(), text));
    }
    Ok(files)
}

/// The backup of the wallet whose database is `db`, as files to keep.
pub fn export(scratch: &impl Scratch, db: &[u8], making: &Making<'_>) -> Result<Prepared, Failure> {
    let files = kept_files(scratch, db, making)?;
    let plain = snapshot::pack(
        &files,
        making.network,
        making.generation,
        making.made_at,
        Vec::new(),
    )
    .map_err(invalid)?;
    let keys = Keys::of(making.seed, making.network);
    let sealed = keys
        .seal_with(
            SNAPSHOT,
            making.generation,
            making.writer,
            making.nonce,
            &plain,
        )
        .map_err(invalid)?;
    let name = snapshot_name(making.generation, &making.writer);
    Ok(Prepared {
        step: json!({"type": "write", "run": {
            "folder": keys.folder(), "generation": making.generation,
            "write": [name], "delete": [],
        }}),
        files: vec![Staged {
            name,
            base64: STANDARD.encode(sealed),
        }],
    })
}

fn decoded(files: &[Staged]) -> Result<Vec<(String, Vec<u8>)>, Failure> {
    files
        .iter()
        .map(|f| {
            let bytes = STANDARD.decode(f.base64.trim()).map_err(invalid)?;
            Ok((f.name.clone(), bytes))
        })
        .collect()
}

/// The snapshots of `keys` among `files`, newest first, by their headers
/// whatever their names: generation, file and writer.
fn snapshots(keys: &Keys, files: &[(String, Vec<u8>)]) -> Vec<(u64, usize, [u8; 4])> {
    let mut found: Vec<_> = (files.iter().enumerate())
        .filter_map(|(i, (_, bytes))| {
            let head = bytes.get(..HEADER + NONCE + TAG)?;
            match keys.peek(head)? {
                (SNAPSHOT, generation, writer) => Some((generation, i, writer)),
                _ => None,
            }
        })
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found
}

/// The snapshot `bytes` opened whole and checked, apart from any file: it is
/// of this wallet and network, holds no vault, and its database is the
/// wallet's own, readable and sound. The scratch holds the database.
fn checked(
    scratch: &impl Scratch,
    keys: &Keys,
    network: &str,
    seed: &[u8; 32],
    bytes: &[u8],
) -> Result<snapshot::Unpacked, Failure> {
    let unpacked = snapshot::unpack(keys, bytes, network, MOST_UNPACKED).map_err(invalid)?;
    if !unpacked.manifest.detached.is_empty() {
        return Err(vaults());
    }
    verified(scratch, &unpacked.files, network, seed)?;
    Ok(unpacked)
}

/// A wallet's `files` apart from where they came from: of `network`, the
/// wallet of `seed`, holding no vault, and its database readable and sound.
/// The scratch holds the database.
fn verified(
    scratch: &impl Scratch,
    files: &BTreeMap<String, Vec<u8>>,
    network: &str,
    seed: &[u8; 32],
) -> Result<(), Failure> {
    // Vaults live in files of their own, or in the database's tables.
    if files
        .keys()
        .any(|name| name == "contracts-change" || name.starts_with("contracts/"))
    {
        return Err(vaults());
    }
    let c = scratch.open(&files["wallet.sqlite"])?;
    let sound: String = c
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|_| Failure::invalid("a backup whose database is not readable"))?;
    if sound != "ok" {
        return Err(Failure::invalid("a backup whose database is not sound"));
    }
    let tables: Vec<String> = {
        let mut names = c
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")
            .map_err(invalid)?;
        let rows = names.query_map([], |r| r.get(0)).map_err(invalid)?;
        rows.collect::<Result<_, _>>().map_err(invalid)?
    };
    if tables.len() > 1_024 {
        return Err(Failure::invalid("a backup with too many tables"));
    }
    for table in &tables {
        let query = format!("SELECT * FROM \"{}\"", table.replace('"', "\"\""));
        let mut stmt = c.prepare(&query).map_err(invalid)?;
        let mut rows = stmt.query([]).map_err(invalid)?;
        while rows.next().map_err(invalid)?.is_some() {}
    }
    let (address, found): (Vec<u8>, String) = c
        .query_row("SELECT address, network FROM meta WHERE one = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|_| Failure::invalid("a backup of no wallet"))?;
    let owner = OwnerKeys::from_seed(seed).map_err(Failure::failed)?;
    if found != network || address != owner.address().to_bytes().as_slice() {
        return Err(Failure::invalid("a backup of another wallet"));
    }
    for table in ["contracts", "contract_recoveries"] {
        if !tables.iter().any(|t| t == table) {
            continue;
        }
        let held: i64 = c
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .map_err(invalid)?;
        if held > 0 {
            return Err(vaults());
        }
    }
    Ok(())
}

fn vaults() -> Failure {
    Failure::invalid(
        "this backup holds vaults, which the web wallet cannot run: restore it in the Android or desktop app",
    )
}

/// The newest backup in `files` of the wallet of `seed` on `network` that
/// restores whole: none if none does.
pub fn find(
    scratch: &impl Scratch,
    files: &[Staged],
    seed: &[u8; 32],
    network: &str,
) -> Result<Option<Found>, Failure> {
    let keys = Keys::of(seed, network);
    let files = decoded(files)?;
    let found = snapshots(&keys, &files);
    let writers = found
        .iter()
        .map(|s| s.2)
        .collect::<std::collections::BTreeSet<_>>();
    let mut newer_unusable = 0;
    for (generation, i, _) in &found {
        let checked = checked(scratch, &keys, network, seed, &files[*i].1);
        scratch.discard();
        match checked {
            Ok(unpacked) => {
                return Ok(Some(Found {
                    generation: *generation,
                    made_at: unpacked.manifest.made_at,
                    newer_unusable,
                    writers: u32::try_from(writers.len()).unwrap_or(u32::MAX),
                }))
            }
            // Vaults are said, not passed over for an older backup that has none.
            Err(Failure::Invalid { reason }) if reason.contains("vaults") => {
                return Err(Failure::invalid(reason))
            }
            Err(_) => newer_unusable += 1,
        }
    }
    Ok(None)
}

/// What a backup restores: the wallet's database, the seed blanked from it,
/// and what the web keeps beside it.
#[derive(Debug)]
pub struct Restored {
    pub db: Vec<u8>,
    pub contacts: Option<String>,
    pub donations: Option<String>,
}

/// The backup of `generation` in `files` of the wallet of `seed` on
/// `network`, verified whole: nothing is written for the caller to do before
/// it returns.
pub fn restore(
    scratch: &impl Scratch,
    files: &[Staged],
    seed: &[u8; 32],
    network: &str,
    generation: u64,
) -> Result<Restored, Failure> {
    let keys = Keys::of(seed, network);
    let files = decoded(files)?;
    let (_, i, _) = snapshots(&keys, &files)
        .into_iter()
        .find(|(g, ..)| *g == generation)
        .ok_or_else(|| Failure::invalid("no backup of that generation there"))?;
    let unpacked = checked(scratch, &keys, network, seed, &files[i].1);
    let unpacked = match unpacked {
        Ok(unpacked) => unpacked,
        Err(e) => {
            scratch.discard();
            return Err(e);
        }
    };
    restored_of(scratch, &unpacked.files)
}

/// What the verified `files` of a backup restore: the database with the seed
/// blanked from it (the wallet's file never holds it here: sealed under the
/// password), and what the web keeps beside it.
fn restored_of(
    scratch: &impl Scratch,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Restored, Failure> {
    let db = {
        let c = scratch.open(&files["wallet.sqlite"])?;
        c.execute_batch("PRAGMA secure_delete = ON; UPDATE meta SET seed = NULL; VACUUM")
            .map_err(invalid)?;
        drop(c);
        let db = scratch.read()?;
        scratch.discard();
        db
    };
    let contacts = files
        .get("contacts.json")
        .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
        .filter(|text| crate::contacts::load(Some(text)).is_ok());
    let donations = files
        .get("app.json")
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .and_then(|app| app.get("donations").cloned())
        .and_then(|pin| serde_json::from_value::<Pinned>(pin).ok())
        .and_then(|pin| serde_json::to_string(&pin).ok());
    Ok(Restored {
        db,
        contacts,
        donations,
    })
}

/// A state bundle as the view passes it: its name and its bytes in base64
/// (`StateBundle` in `types.ts`).
#[derive(Debug, Serialize)]
pub struct Bundle {
    pub name: String,
    pub base64: String,
}

/// The full backup of the wallet whose database is `db`, as the desktop's
/// "Backup file" and Android's full backup are: one plain tar of its files,
/// not encrypted, its database holding the seed.
pub fn export_bundle(
    scratch: &impl Scratch,
    db: &[u8],
    making: &Making<'_>,
) -> Result<Bundle, Failure> {
    let files = kept_files(scratch, db, making)?;
    let tar = snapshot::pack_bundle(&files, making.network).map_err(invalid)?;
    Ok(Bundle {
        name: format!("licash-state-{}.bundle", making.network),
        base64: STANDARD.encode(tar),
    })
}

/// The wallet of the state bundle `base64`, verified whole before the caller
/// writes anything: it is of a network, holds a seed of its own that its
/// address is of, holds no vault, and its database is readable and sound.
/// The seed and the network it says, and what it restores.
pub fn restore_bundle(
    scratch: &impl Scratch,
    base64: &str,
) -> Result<([u8; 32], String, Restored), Failure> {
    let bytes = STANDARD.decode(base64.trim()).map_err(invalid)?;
    let (manifest, files) = snapshot::unpack_bundle(&bytes, MOST_UNPACKED).map_err(invalid)?;
    // Its seed is in its file, as Android and the desktop keep it.
    let seed: Option<Vec<u8>> = {
        let c = scratch.open(&files["wallet.sqlite"])?;
        let seed = c
            .query_row("SELECT seed FROM meta WHERE one = 1", [], |r| r.get(0))
            .map_err(|_| Failure::invalid("a bundle of no wallet"))?;
        drop(c);
        scratch.discard();
        seed
    };
    let seed: [u8; 32] = seed
        .and_then(|seed| seed.try_into().ok())
        .ok_or_else(|| Failure::invalid("a bundle whose wallet keeps its seed elsewhere"))?;
    if let Err(e) = verified(scratch, &files, &manifest.network, &seed) {
        scratch.discard();
        return Err(e);
    }
    let restored = restored_of(scratch, &files)?;
    Ok((seed, manifest.network, restored))
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use licash_wallet::Wallet;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    const SEED: [u8; 32] = [7; 32];
    const NETWORK: &str = "regtest";

    /// A scratch database in a file of a temporary directory.
    struct Temporary(tempfile::TempDir);

    impl Scratch for Temporary {
        fn open(&self, bytes: &[u8]) -> Result<Connection, Failure> {
            let path = self.0.path().join("scratch.sqlite");
            std::fs::write(&path, bytes).map_err(Failure::failed)?;
            Ok(Connection::open(path)?)
        }

        fn read(&self) -> Result<Vec<u8>, Failure> {
            std::fs::read(self.0.path().join("scratch.sqlite")).map_err(Failure::failed)
        }

        fn discard(&self) {
            let _ = std::fs::remove_file(self.0.path().join("scratch.sqlite"));
        }
    }

    fn scratch() -> Temporary {
        Temporary(tempfile::tempdir().unwrap())
    }

    /// The database of a wallet kept as the web keeps it (no seed in it),
    /// or as Android keeps it (the seed in the file).
    fn database(seed_kept: bool) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.sqlite");
        let (profile, fake) = (ChainProfile::Core30DefaultRegtest, Fake::new(Chain::new(3)));
        let wallet = if seed_kept {
            Wallet::create(&path, &SEED, profile, fake)
        } else {
            Wallet::create_without_seed(&path, &SEED, profile, fake)
        }
        .unwrap();
        drop(wallet);
        std::fs::read(path).unwrap()
    }

    fn making<'a>(contacts: Option<&'a str>) -> Making<'a> {
        Making {
            seed: &SEED,
            network: NETWORK,
            contacts,
            birthday: Some(12),
            donations: None,
            generation: 1_700_000_000_000,
            made_at: 1_700_000_000,
            writer: [1, 2, 3, 4],
            nonce: [5; NONCE],
        }
    }

    fn opened(db: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.sqlite");
        std::fs::write(&path, db).unwrap();
        (dir, path)
    }

    #[test]
    fn a_web_backup_is_what_android_restores_and_the_web_reads_back() {
        let contacts = r#"[{"name":"Bob","code":"licash:x"}]"#;
        let made = export(&scratch(), &database(false), &making(Some(contacts))).unwrap();
        assert_eq!(made.files.len(), 1);
        let name = &made.files[0].name;
        assert_eq!(name, "s-00000001700000000000-01020304.lcb");
        assert_eq!(made.step["run"]["write"][0], name.as_str());
        assert_eq!(
            made.step["run"]["folder"],
            Keys::of(&SEED, NETWORK).folder()
        );

        // As Android reads the file: by the shared functions, the database
        // holding the seed, which opens the wallet from the file alone.
        let sealed = STANDARD.decode(&made.files[0].base64).unwrap();
        let unpacked =
            snapshot::unpack(&Keys::of(&SEED, NETWORK), &sealed, NETWORK, 1 << 30).unwrap();
        assert_eq!(unpacked.manifest.made_at, 1_700_000_000);
        assert!(unpacked.manifest.detached.is_empty());
        assert_eq!(unpacked.files["contacts.json"], contacts.as_bytes());
        let app: Value = serde_json::from_slice(&unpacked.files["app.json"]).unwrap();
        assert_eq!(app, json!({"birthday": 12}));
        let (_dir, path) = opened(&unpacked.files["wallet.sqlite"]);
        let wallet = Wallet::open(&path, Fake::new(Chain::new(3))).unwrap();
        assert_eq!(wallet.backup_seed().unwrap(), SEED);

        // Read back here: found, restored with the seed blanked, its contacts kept.
        let found = find(&scratch(), &made.files, &SEED, NETWORK).unwrap();
        assert_eq!(
            found,
            Some(Found {
                generation: 1_700_000_000_000,
                made_at: 1_700_000_000,
                newer_unusable: 0,
                writers: 1
            })
        );
        let restored = restore(&scratch(), &made.files, &SEED, NETWORK, 1_700_000_000_000).unwrap();
        assert_eq!(restored.contacts.as_deref(), Some(contacts));
        let (_dir, path) = opened(&restored.db);
        let fake = || Fake::new(Chain::new(3));
        assert!(Wallet::open(&path, fake()).is_err(), "no seed in the file");
        let wallet = Wallet::open_with_seed(&path, &SEED, fake()).unwrap();
        assert!(wallet.backup_seed().is_err());
        assert!(wallet.hubs().unwrap().is_empty());
    }

    #[test]
    fn a_backup_android_wrote_restores_here_with_its_seed_blanked() {
        // As the Android core makes one: its database keeps the seed, the files
        // packed and sealed by the same functions.
        let files = vec![
            ("wallet.sqlite".to_owned(), database(true)),
            ("contacts.json".to_owned(), b"[]".to_vec()),
        ];
        let plain = snapshot::pack(&files, NETWORK, 5, 9, Vec::new()).unwrap();
        let keys = Keys::of(&SEED, NETWORK);
        let sealed = keys
            .seal_with(SNAPSHOT, 5, [9, 9, 9, 9], [1; NONCE], &plain)
            .unwrap();
        let staged = [Staged {
            name: "whatever-it-is-called.lcb".into(),
            base64: STANDARD.encode(sealed),
        }];
        assert_eq!(
            find(&scratch(), &staged, &SEED, NETWORK)
                .unwrap()
                .unwrap()
                .generation,
            5
        );
        let restored = restore(&scratch(), &staged, &SEED, NETWORK, 5).unwrap();
        let (_dir, path) = opened(&restored.db);
        let wallet = Wallet::open_with_seed(&path, &SEED, Fake::new(Chain::new(3))).unwrap();
        assert!(wallet.backup_seed().is_err());
        // Not a byte of the seed is left in the file.
        assert!(!restored.db.windows(32).any(|w| w == SEED));
    }

    #[test]
    fn a_file_of_another_wallet_network_or_altered_is_refused_and_vaults_are_said() {
        let made = export(&scratch(), &database(false), &making(None)).unwrap();
        let other = [8; 32];
        assert_eq!(
            find(&scratch(), &made.files, &other, NETWORK).unwrap(),
            None
        );
        assert_eq!(
            find(&scratch(), &made.files, &SEED, "signet").unwrap(),
            None
        );
        assert!(restore(&scratch(), &made.files, &SEED, NETWORK, 1).is_err());
        let mut altered = STANDARD.decode(&made.files[0].base64).unwrap();
        let last = altered.len() - 1;
        altered[last] ^= 1;
        let altered = [Staged {
            name: "a.lcb".into(),
            base64: STANDARD.encode(altered),
        }];
        assert_eq!(find(&scratch(), &altered, &SEED, NETWORK).unwrap(), None);
        assert!(restore(&scratch(), &altered, &SEED, NETWORK, 1_700_000_000_000).is_err());

        // A vault in the database: said, never restored.
        let held = {
            let (_dir, path) = opened(&database(true));
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE contracts (id BLOB PRIMARY KEY, state BLOB); INSERT INTO contracts VALUES (x'01', x'02');",
            )
            .unwrap();
            drop(c);
            std::fs::read(path).unwrap()
        };
        let files = vec![("wallet.sqlite".to_owned(), held)];
        let plain = snapshot::pack(&files, NETWORK, 3, 9, Vec::new()).unwrap();
        let sealed = Keys::of(&SEED, NETWORK)
            .seal_with(SNAPSHOT, 3, [1; 4], [2; NONCE], &plain)
            .unwrap();
        let vault = [Staged {
            name: "s.lcb".into(),
            base64: STANDARD.encode(sealed),
        }];
        let said = find(&scratch(), &vault, &SEED, NETWORK).unwrap_err();
        assert!(said.to_string().contains("holds vaults"), "{said}");
        assert!(restore(&scratch(), &vault, &SEED, NETWORK, 3).is_err());
    }

    #[test]
    fn a_web_state_bundle_is_what_android_restores_and_the_web_reads_back() {
        let contacts = r#"[{"name":"Bob","code":"licash:x"}]"#;
        let made = export_bundle(&scratch(), &database(false), &making(Some(contacts))).unwrap();
        assert_eq!(made.name, "licash-state-regtest.bundle");
        let tar = STANDARD.decode(&made.base64).unwrap();
        // As Android reads it, by the shared functions: its database holding
        // the seed, which opens the wallet from the file alone.
        let (manifest, files) = snapshot::unpack_bundle(&tar, 1 << 30).unwrap();
        assert_eq!(manifest.network, "regtest");
        assert_eq!(files["contacts.json"], contacts.as_bytes());
        let (_dir, path) = opened(&files["wallet.sqlite"]);
        let wallet = Wallet::open(&path, Fake::new(Chain::new(3))).unwrap();
        assert_eq!(wallet.backup_seed().unwrap(), SEED);

        // Read back here: its seed from its file, then blanked from the copy installed.
        let (seed, network, restored) = restore_bundle(&scratch(), &made.base64).unwrap();
        assert_eq!((seed, network.as_str()), (SEED, "regtest"));
        assert_eq!(restored.contacts.as_deref(), Some(contacts));
        let (_dir, path) = opened(&restored.db);
        assert!(Wallet::open(&path, Fake::new(Chain::new(3))).is_err());
        let wallet = Wallet::open_with_seed(&path, &SEED, Fake::new(Chain::new(3))).unwrap();
        assert!(wallet.backup_seed().is_err());
        assert!(!restored.db.windows(32).any(|w| w == SEED));
    }

    #[test]
    fn a_state_bundle_android_wrote_restores_and_one_with_vaults_or_no_seed_does_not() {
        let bundle = |files: &[(String, Vec<u8>)]| {
            STANDARD.encode(snapshot::pack_bundle(files, NETWORK).unwrap())
        };
        let wallet = ("wallet.sqlite".to_owned(), database(true));
        let ok = bundle(&[wallet.clone(), ("contacts.json".to_owned(), b"[]".to_vec())]);
        let (seed, _, restored) = restore_bundle(&scratch(), &ok).unwrap();
        assert_eq!(seed, SEED);
        assert!(!restored.db.windows(32).any(|w| w == SEED));
        // Where vaults keep their state, or a wallet whose seed is kept elsewhere.
        let change = bundle(&[
            wallet.clone(),
            ("contracts-change".to_owned(), b"1".to_vec()),
        ]);
        assert!(restore_bundle(&scratch(), &change)
            .unwrap_err()
            .to_string()
            .contains("holds vaults"));
        let held = {
            let (_dir, path) = opened(&wallet.1);
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE contracts (id BLOB PRIMARY KEY, state BLOB); INSERT INTO contracts VALUES (x'01', x'02');",
            )
            .unwrap();
            drop(c);
            std::fs::read(path).unwrap()
        };
        let vault = bundle(&[("wallet.sqlite".to_owned(), held)]);
        assert!(restore_bundle(&scratch(), &vault)
            .unwrap_err()
            .to_string()
            .contains("holds vaults"));
        let elsewhere = bundle(&[("wallet.sqlite".to_owned(), database(false))]);
        assert!(restore_bundle(&scratch(), &elsewhere)
            .unwrap_err()
            .to_string()
            .contains("seed elsewhere"));
        // Not a bundle, or altered.
        assert!(restore_bundle(&scratch(), "bm90IGEgYnVuZGxl").is_err());
        let mut altered = STANDARD.decode(&ok).unwrap();
        altered[600] ^= 1;
        assert!(restore_bundle(&scratch(), &STANDARD.encode(altered)).is_err());
    }
}
