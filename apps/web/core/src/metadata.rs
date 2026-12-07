//! Browser metadata, independent of the VFS used to access it.

use argon2::{Algorithm, Argon2, Params, Version};
use bip39::{Language, Mnemonic};
use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    XChaCha20Poly1305,
};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::views::{Failure, Network};

const APPLICATION_ID: u32 = u32::from_be_bytes(*b"LWEB");
const SCHEMA_VERSION: u32 = 1;
const FORMAT: u32 = 1;
const KDF: &str = "argon2id";
const COSTS: (u32, u32, u32) = (19_456, 2, 1);

pub fn words(seed: &[u8; 32]) -> Result<String, Failure> {
    Mnemonic::from_entropy_in(Language::English, seed)
        .map(|words| words.to_string())
        .map_err(Failure::failed)
}

pub fn seed_of(words: &str) -> Result<Zeroizing<[u8; 32]>, Failure> {
    let normalized = Zeroizing::new(words.split_whitespace().collect::<Vec<_>>().join(" "));
    let words =
        Mnemonic::parse_in_normalized(Language::English, &normalized).map_err(Failure::invalid)?;
    let (entropy, size) = words.to_entropy_array();
    let entropy = Zeroizing::new(entropy);
    let mut seed = Zeroizing::new([0; 32]);
    if size != seed.len() {
        return Err(Failure::invalid("a Licash phrase has 24 words"));
    }
    seed.copy_from_slice(&entropy[..size]);
    Ok(seed)
}

pub const SETTINGS_UNSUPPORTED: &str = "This version cannot read the wallet's settings file. Only \"Erase this wallet from this browser\" removes it. After erasing, your 24 words restore the keys, and Lightning/Licash balance must be collected again from hubs. Balances held only in the old database are lost.";
pub const WALLET_ONLY: &str = "Restore with your 24 words to bring access back with nothing lost.";
pub const NO_SEED: &str = "The wallet settings are incomplete. Use \"Erase this wallet from this browser\" to start again.";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stored {
    None,
    Locked,
    Partial,
    Open,
}

pub enum Metadata {
    Absent,
    Empty,
    Sealed(Sealed),
    Unsupported,
}

pub fn classify(metadata: &Metadata, wallet: bool) -> (Stored, Option<&'static str>) {
    match (metadata, wallet) {
        (Metadata::Absent, false) => (Stored::None, None),
        (Metadata::Sealed(_), _) => (Stored::Locked, None),
        (Metadata::Unsupported, _) => (Stored::Partial, Some(SETTINGS_UNSUPPORTED)),
        (Metadata::Absent | Metadata::Empty, true) => (Stored::Partial, Some(WALLET_ONLY)),
        (Metadata::Empty, false) => (Stored::Partial, Some(NO_SEED)),
    }
}

pub struct Sealed {
    format: u32,
    pub network: String,
    kdf: String,
    costs: (u32, u32, u32),
    salt: [u8; 16],
    nonce: [u8; 24],
    ciphertext: Vec<u8>,
    created_at: i64,
}

impl Sealed {
    fn aad(&self) -> String {
        format!("licash-web:{}:{}", self.format, self.network)
    }

    fn cipher(&self, password: &str) -> Result<XChaCha20Poly1305, Failure> {
        // This is the only supported parameter set for format 1. Its
        // persisted values are checked before allocating KDF memory.
        if self.format != FORMAT || self.kdf != KDF || self.costs != COSTS {
            return Err(Failure::invalid(SETTINGS_UNSUPPORTED));
        }
        let (m, t, p) = self.costs;
        let params = Params::new(m, t, p, Some(32)).map_err(Failure::failed)?;
        let mut key = Zeroizing::new([0; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &self.salt, key.as_mut())
            .map_err(Failure::failed)?;
        Ok(XChaCha20Poly1305::new((&*key).into()))
    }

    pub fn seal(
        seed: &[u8; 32],
        network: Network,
        password: &str,
        created_at: i64,
    ) -> Result<Self, Failure> {
        if password.chars().count() < 8 {
            return Err(Failure::invalid("use a password of at least 8 characters"));
        }
        let mut blob = Self {
            format: FORMAT,
            network: network.name().into(),
            kdf: KDF.into(),
            costs: COSTS,
            salt: [0; 16],
            nonce: [0; 24],
            ciphertext: Vec::new(),
            created_at,
        };
        OsRng
            .try_fill_bytes(&mut blob.salt)
            .and_then(|()| OsRng.try_fill_bytes(&mut blob.nonce))
            .map_err(Failure::failed)?;
        let cipher = blob.cipher(password)?;
        let mut bytes = Zeroizing::new(seed.to_vec());
        cipher
            .encrypt_in_place((&blob.nonce).into(), blob.aad().as_bytes(), &mut *bytes)
            .map_err(|_| Failure::failed("could not seal the wallet seed"))?;
        blob.ciphertext = std::mem::take(&mut *bytes);
        Ok(blob)
    }

    pub fn unseal(&self, password: &str) -> Result<Zeroizing<[u8; 32]>, Failure> {
        let cipher = self.cipher(password)?;
        let mut bytes = Zeroizing::new(self.ciphertext.clone());
        cipher
            .decrypt_in_place((&self.nonce).into(), self.aad().as_bytes(), &mut *bytes)
            .map_err(|_| Failure::invalid("wrong password"))?;
        let mut seed = Zeroizing::new([0; 32]);
        if bytes.len() != seed.len() {
            return Err(Failure::failed("invalid sealed seed length"));
        }
        seed.copy_from_slice(&bytes);
        Ok(seed)
    }
}

pub fn inspect(path: &str, exists: bool) -> Metadata {
    if !exists {
        return Metadata::Absent;
    }
    let read = || -> rusqlite::Result<Option<Sealed>> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        verify(&conn)?;
        // Also refuse files whose settings table cannot be read.
        conn.prepare("SELECT value FROM settings WHERE key = 'chain'")?;
        conn.query_row(
            "SELECT format, network, kdf, m, t, p, salt, nonce, ciphertext, created_at
             FROM sealed WHERE id = 1",
            [],
            |r| {
                Ok(Sealed {
                    format: r.get(0)?,
                    network: r.get(1)?,
                    kdf: r.get(2)?,
                    costs: (r.get(3)?, r.get(4)?, r.get(5)?),
                    salt: r.get(6)?,
                    nonce: r.get(7)?,
                    ciphertext: r.get(8)?,
                    created_at: r.get(9)?,
                })
            },
        )
        .optional()
    };
    match read() {
        Ok(Some(blob)) => Metadata::Sealed(blob),
        Ok(None) => Metadata::Empty,
        Err(_) => Metadata::Unsupported,
    }
}

fn verify(conn: &Connection) -> rusqlite::Result<()> {
    let id: u32 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if (id, version) == (APPLICATION_ID, SCHEMA_VERSION) {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}

pub fn save(path: &str, blob: &Sealed, create: bool) -> Result<(), Failure> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        // The worker verifies absence through the VFS under its busy
        // guard. The pool holds exclusive access to the OPFS files.
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let mut conn = Connection::open_with_flags(path, flags)?;
    if !create {
        verify(&conn)?;
    }
    durable(&conn)?;
    let tx = conn.transaction()?;
    if create {
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.execute_batch(
            "CREATE TABLE sealed (
                id INTEGER PRIMARY KEY CHECK(id = 1), format INTEGER NOT NULL,
                network TEXT NOT NULL, kdf TEXT NOT NULL, m INTEGER NOT NULL,
                t INTEGER NOT NULL, p INTEGER NOT NULL, salt BLOB NOT NULL,
                nonce BLOB NOT NULL, ciphertext BLOB NOT NULL, created_at INTEGER NOT NULL
            );
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
    }
    let (m, t, p) = blob.costs;
    tx.execute(
        "INSERT OR REPLACE INTO sealed VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            blob.format,
            blob.network,
            blob.kdf,
            m,
            t,
            p,
            blob.salt,
            blob.nonce,
            blob.ciphertext,
            blob.created_at
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn durable(conn: &Connection) -> Result<(), Failure> {
    let journal: String =
        conn.pragma_update_and_check(None, "journal_mode", "DELETE", |r| r.get(0))?;
    if !journal.eq_ignore_ascii_case("delete") {
        return Err(Failure::failed("cannot use a durable SQLite journal"));
    }
    conn.pragma_update(None, "synchronous", "FULL")?;
    Ok(())
}

/// The setting `key` of the wallet's settings file: none if never set.
pub fn setting(path: &str, key: &str) -> Result<Option<String>, Failure> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    verify(&conn)?;
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

/// Set the setting `key` durably, or unset it.
pub fn set_setting(path: &str, key: &str, value: Option<&str>) -> Result<(), Failure> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    verify(&conn)?;
    durable(&conn)?;
    match value {
        Some(value) => conn.execute(
            "INSERT OR REPLACE INTO settings VALUES (?1, ?2)",
            params![key, value],
        )?,
        None => conn.execute("DELETE FROM settings WHERE key = ?1", [key])?,
    };
    Ok(())
}

/// Whether the person is to be told once to write the birthday down, as the
/// wallet began looking from a block it chose: only if it was unknown
/// until now (`before`), the person did not name it (`named`, a restore's or
/// a rescan's), and the words are not still due, whose sheet shows it when
/// they are shown. Wallets that began looking before this existed never
/// reach it, and are not asked.
pub fn becomes_due(before: Option<u32>, words_due: bool, named: bool) -> bool {
    before.is_none() && !words_due && !named
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_birthday_is_asked_once_only_if_learned_by_looking_after_the_words() {
        // Learned by looking, the words shown already.
        assert!(becomes_due(None, false, false));
        // The words are still to be shown: their sheet says it.
        assert!(!becomes_due(None, true, false));
        // The person typed it in a restore or a rescan.
        assert!(!becomes_due(None, false, true));
        // Known already.
        assert!(!becomes_due(Some(10), false, false));
        assert!(!becomes_due(Some(10), true, true));
    }

    fn sealed() -> Sealed {
        Sealed::seal(&[19; 32], Network::Signet, "test password", 42).unwrap()
    }

    #[test]
    fn authenticated_seed() {
        let mut blob = sealed();
        assert_eq!(*blob.unseal("test password").unwrap(), [19; 32]);
        assert_eq!(
            blob.unseal("incorrect").unwrap_err().to_string(),
            "wrong password"
        );
        blob.network = "regtest".into();
        assert!(blob.unseal("test password").is_err());
        blob.network = "signet".into();
        blob.format += 1;
        assert!(blob.unseal("test password").is_err());
    }

    #[test]
    fn stored_state_classification() {
        assert_eq!(classify(&Metadata::Absent, false), (Stored::None, None));
        assert_eq!(
            classify(&Metadata::Absent, true),
            (Stored::Partial, Some(WALLET_ONLY))
        );
        assert_eq!(
            classify(&Metadata::Empty, true),
            (Stored::Partial, Some(WALLET_ONLY))
        );
        assert_eq!(
            classify(&Metadata::Empty, false),
            (Stored::Partial, Some(NO_SEED))
        );
        let sealed = Metadata::Sealed(sealed());
        for wallet in [false, true] {
            assert_eq!(classify(&sealed, wallet), (Stored::Locked, None));
            assert_eq!(
                classify(&Metadata::Unsupported, wallet),
                (Stored::Partial, Some(SETTINGS_UNSUPPORTED))
            );
        }
    }

    #[test]
    fn read_only_inspection_refuses_unsupported_database() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("settings.sqlite");
        let path = file.to_str().unwrap();
        assert!(matches!(inspect(path, false), Metadata::Absent));
        assert!(!file.exists());
        std::fs::write(&file, b"this is not SQLite").unwrap();
        assert!(matches!(inspect(path, true), Metadata::Unsupported));
        assert_eq!(std::fs::read(&file).unwrap(), b"this is not SQLite");
        std::fs::remove_file(&file).unwrap();
        let conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "application_id", 9).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        assert!(matches!(inspect(path, true), Metadata::Unsupported));
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert!(matches!(inspect(path, true), Metadata::Unsupported));
    }

    #[test]
    fn resealing_preserves_user_settings() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.sqlite");
        let path = path.to_str().unwrap();
        let mut blob = sealed();
        save(path, &blob, true).unwrap();
        set_setting(path, "chain", Some("https://esplora.example/api")).unwrap();
        let conn = Connection::open(path).unwrap();
        conn.execute("DELETE FROM sealed", []).unwrap();
        drop(conn);
        assert!(matches!(inspect(path, true), Metadata::Empty));
        blob.created_at += 1;
        save(path, &blob, false).unwrap();
        let Metadata::Sealed(saved) = inspect(path, true) else {
            panic!("missing sealed row")
        };
        assert_eq!(saved.created_at, blob.created_at);
        assert_eq!(
            setting(path, "chain").unwrap().as_deref(),
            Some("https://esplora.example/api")
        );
    }

    #[test]
    fn a_setting_is_kept_until_unset_beside_the_others() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.sqlite");
        let path = path.to_str().unwrap();
        save(path, &sealed(), true).unwrap();
        assert_eq!(setting(path, "chain").unwrap(), None);
        set_setting(path, "chain", Some("https://esplora.example/api")).unwrap();
        set_setting(path, "birthday", Some("1234")).unwrap();
        assert_eq!(
            setting(path, "chain").unwrap().as_deref(),
            Some("https://esplora.example/api")
        );
        assert_eq!(setting(path, "birthday").unwrap().as_deref(), Some("1234"));
        set_setting(path, "chain", None).unwrap();
        assert_eq!(setting(path, "chain").unwrap(), None);
        assert_eq!(setting(path, "birthday").unwrap().as_deref(), Some("1234"));
    }
}
