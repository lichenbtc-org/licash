//! Explicit secret export and a consistent SQLite snapshot, including WAL.

use std::path::Path;

use crate::{phrase::NO_WORDS, Error, Phrase, Secret, Transport, Wallet};

impl<T: Transport> Wallet<T> {
    /// The recovery words, only for an explicitly requested private backup:
    /// refused of a wallet with none, and of one whose seed is kept apart.
    pub fn backup_words(&self) -> Result<Phrase, Error> {
        self.secret()?
            .words()
            .cloned()
            .ok_or_else(|| Error::Setup(NO_WORDS.into()))
    }

    /// Whether the wallet's file holds its recovery words.
    pub fn has_words(&self) -> Result<bool, Error> {
        Ok(self.secret()?.words().is_some())
    }

    /// The seed, only for a private backup.
    pub fn backup_seed(&self) -> Result<[u8; 32], Error> {
        Ok(*self.secret()?.seed())
    }

    fn secret(&self) -> Result<Secret, Error> {
        self.finish_setup();
        self.store.read(|c| {
            Secret::in_file(c)?
                .ok_or_else(|| Error::Setup("this wallet does not store its seed".into()))
        })
    }

    /// All committed state of the wallet's file, as [`Self::backup_to`]
    /// would copy it, in memory: where there is no file to copy it to, as in
    /// a browser.
    pub fn database_bytes(&self) -> Result<Vec<u8>, Error> {
        self.finish_setup();
        self.store.serialized()
    }

    /// Snapshot all committed state of the wallet's file under the
    /// connection lock: the wallet's own, pending payments and note
    /// reservations included, and the tables other components keep in the
    /// same file (contracts, a swap provider's), so that one copy is the
    /// whole of it. The destination must not exist. This never checkpoints
    /// or copies a live main file without its WAL.
    pub fn backup_to(&self, to: &Path) -> Result<(), Error> {
        self.finish_setup();
        self.store.read(|c| {
            licash_store::backup(c, to).map_err(|e| match e {
                licash_store::Error::Sqlite(e) => Error::Storage(e),
                e => Error::Setup(format!("a private backup: {e}")),
            })
        })
    }
}
