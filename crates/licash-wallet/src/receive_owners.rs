//! One-time owners: what a swap provider is asked to pay is never the
//! wallet's reusable address, which would link every payment it routes to
//! it. Each request (an invoice asked of a provider, a swap, a deposit)
//! takes the next owner, a complete set of keys of its own derived from
//! the seed and the owner's number, so that a restored wallet derives the
//! same ones again; the notes received under it are held under its keys.
//!
//! The numbers live in the component `receive_owners`, made when first
//! written: a file without it has received nothing under a one-time
//! owner, and every request, lock and note in it is the main owner's.
//! Absent records prove nothing but that: the main owner is what is
//! assumed, never work to do. A request takes its number in the
//! transaction that writes its row, before its provider is asked, and its
//! stored body carries the address: a retry sends the same one.

use std::borrow::Cow;

use licash::{
    address::{Address, OwnerKeys},
    crypto::tagged_hash,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{Error, Transport, Wallet};

const COMPONENT: &str = "receive_owners";
const VERSION: i64 = 1;
const SCHEMA: &str = "
-- The owner each request of a provider was made to, by the request's hash
-- (an invoice's, a swap's, a deposit's): the owner's number, from 0, each
-- once. The next is the greatest plus one.
CREATE TABLE request_owners (
    request BLOB PRIMARY KEY,
    owner INTEGER NOT NULL UNIQUE CHECK (owner >= 0),
    created_at INTEGER NOT NULL
) STRICT;
-- The owner of each lock claimed, by its id: what its owed claim opens.
CREATE TABLE lock_owners (
    lock BLOB PRIMARY KEY,
    owner INTEGER NOT NULL CHECK (owner >= 0)
) STRICT;
-- The owner of each note held under a one-time owner, by its `y`.
CREATE TABLE note_owners (
    note BLOB PRIMARY KEY,
    owner INTEGER NOT NULL CHECK (owner >= 0)
) STRICT;
";

fn made(c: &Connection) -> Result<bool, Error> {
    let version =
        licash_store::component_version(c, COMPONENT).map_err(|e| Error::Setup(e.to_string()))?;
    Ok(version.is_some())
}

/// The one-time owner the request of `hash` was made to: none if it was
/// made to the main owner, as every one of a file without records was.
pub(crate) fn request_owner(c: &Connection, hash: &[u8; 32]) -> Result<Option<u32>, Error> {
    owner_in(c, "request_owners", "request", hash)
}

/// The one-time owner the lock `id` was claimed under, if any.
pub(crate) fn lock_owner(c: &Connection, id: &[u8]) -> Result<Option<u32>, Error> {
    owner_in(c, "lock_owners", "lock", id)
}

/// The one-time owner the note `y` is held under, if any.
pub(crate) fn note_owner(c: &Connection, y: &[u8]) -> Result<Option<u32>, Error> {
    owner_in(c, "note_owners", "note", y)
}

fn owner_in(c: &Connection, table: &str, key: &str, id: &[u8]) -> Result<Option<u32>, Error> {
    if !made(c)? {
        return Ok(None);
    }
    Ok(c.query_row(
        &format!("SELECT owner FROM {table} WHERE {key} = ?1"),
        [id],
        |r| r.get(0),
    )
    .optional()?)
}

/// Record the lock `id` claimed under `owner`, if one-time.
pub(crate) fn record_lock(
    tx: &Transaction<'_>,
    id: &[u8],
    owner: Option<u32>,
) -> Result<(), Error> {
    if let Some(owner) = owner {
        tx.execute(
            "INSERT INTO lock_owners (lock, owner) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            params![id, owner],
        )?;
    }
    Ok(())
}

/// Record the note `y` held under `owner`, if one-time.
pub(crate) fn record_note(tx: &Transaction<'_>, y: &[u8], owner: Option<u32>) -> Result<(), Error> {
    if let Some(owner) = owner {
        tx.execute(
            "INSERT INTO note_owners (note, owner) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            params![y, owner],
        )?;
    }
    Ok(())
}

impl<T: Transport> Wallet<T> {
    /// The address to ask a provider to pay for the request of `hash`: a
    /// one-time owner's, taking the next number and recording it in `tx`,
    /// which writes the request's row. The main address for a wallet of an
    /// extra code, which hands its own out as it is.
    pub(crate) fn address_for_request(
        &self,
        tx: &Transaction<'_>,
        hash: &[u8; 32],
    ) -> Result<Address, Error> {
        if !self.one_time_receives {
            return Ok(self.address());
        }
        licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA)
            .map_err(|e| Error::Setup(e.to_string()))?;
        let owner: u32 = tx.query_row(
            "SELECT COALESCE(MAX(owner) + 1, 0) FROM request_owners",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO request_owners (request, owner, created_at) VALUES (?1, ?2, ?3)",
            params![hash, owner, crate::now()],
        )?;
        Ok(self.owner_keys(Some(owner))?.address())
    }

    /// The one-time owner the request of `hash` was made to, if any.
    pub(crate) fn owner_of_request(&self, hash: &[u8; 32]) -> Result<Option<u32>, Error> {
        self.store.read(|c| request_owner(c, hash))
    }

    /// The keys of `owner`: the main owner's if none, else the one-time
    /// owner's of that number, kept once derived.
    pub(crate) fn owner_keys(&self, owner: Option<u32>) -> Result<Cow<'_, OwnerKeys>, Error> {
        let Some(number) = owner else {
            return Ok(Cow::Borrowed(&self.owner));
        };
        let mut kept = self.one_time.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(keys) = kept.get(&number) {
            return Ok(Cow::Owned(keys.clone()));
        }
        let seed = tagged_hash(
            "licash/receive/owner",
            &[&self.keys.receive, &number.to_be_bytes()],
        );
        let keys = OwnerKeys::from_seed(&seed)?;
        kept.insert(number, keys.clone());
        Ok(Cow::Owned(keys))
    }
}
