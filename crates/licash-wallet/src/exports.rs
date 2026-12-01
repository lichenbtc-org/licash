//! This wallet's notes at a hub handed to another wallet of the same
//! owner, one with contracts (on a laptop or a server, say), for its
//! recoveries to claim should the hub stop cooperating: a wallet without
//! contracts of its own (on a phone, say) protected all the same.
//!
//! The other wallet pairs first ([`Wallet::pairing`]): a random id and
//! its key for that id, the key of the seed and the id as a bridge's
//! ([`Wallet::bridge_secret`]), so it imports the export as it would a
//! bridge's ([`Wallet::import_notes`]) and keeps nothing of the pairing.
//! This wallet exports its notes at one hub sealed to that key
//! ([`Wallet::export_hub`]), as a bridge does ([`Wallet::export_notes`]).
//!
//! A hold key signing claims in two contracts voids its note in both, and
//! a note spent at its hub is one a claim no longer recovers: so the hub
//! is frozen here first, recorded before the export is read. Frozen, the
//! wallet hands none of its notes there to the hub, to pay, lock, unlink,
//! renew or remake ([`frozen`]), and none of its own recoveries claims
//! them; it still receives there. Unfrozen ([`Wallet::unfreeze_hub`]) once
//! the other wallet forgot them ([`Wallet::discard_imported`]). The same
//! export again, to the same pairing, adds what was received meanwhile.
//!
//! Kept in a table of its own (`exports`, version [`VERSION`]), made as
//! the first export is: absent, nothing was exported. A file of a later
//! version of it may name any hub frozen: this build hands no note to any
//! hub then. A build before this one reads no freeze at all, nor does a
//! copy of the file from before the export: restored from one, the wallet
//! may spend notes the other wallet holds, so its backups are made anew
//! after an export.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{hub_url, Error, SealedNotes, Transport, Wallet};

const COMPONENT: &str = "exports";
const VERSION: i64 = 1;

/// No foreign keys, indexes or triggers, as the codes' tables.
const SCHEMA: &str = "
-- The hubs frozen, by id: the pairing their notes were exported to, the
-- id and the other wallet's key for it, and when they were first.
CREATE TABLE exports (
    hub INTEGER PRIMARY KEY,
    source BLOB NOT NULL,
    key BLOB NOT NULL,
    frozen_at INTEGER NOT NULL
) STRICT;
";

/// What a pairing code starts with.
const PREFIX: &str = "licash-pairing:";

/// A wallet's pairing ([`Wallet::pairing`]): an id, and that wallet's key
/// for it, x-only, which an export to it is sealed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pairing {
    pub source: [u8; 32],
    pub key: [u8; 32],
}

impl Pairing {
    /// As shown, to type, paste or scan: [`PREFIX`], then the id and the
    /// key in hex.
    pub fn code(&self) -> String {
        format!(
            "{PREFIX}{}{}",
            hex::encode(self.source),
            hex::encode(self.key)
        )
    }

    /// The pairing `code` shows ([`Pairing::code`]).
    pub fn parse(code: &str) -> Result<Self, Error> {
        let bad = || Error::Invalid("not a pairing code".into());
        let hex = code.trim().strip_prefix(PREFIX).ok_or_else(bad)?;
        let mut bytes = [0u8; 64];
        hex::decode_to_slice(hex, &mut bytes).map_err(|_| bad())?;
        let (source, key) = bytes.split_at(32);
        let key: [u8; 32] = key.try_into().map_err(|_| bad())?;
        // A key of the curve, else nothing could ever open the export.
        crate::imports::lifted(&key).map_err(|_| bad())?;
        Ok(Self {
            source: source.try_into().map_err(|_| bad())?,
            key,
        })
    }
}

/// A hub this wallet exported its notes at ([`Wallet::export_hub`]),
/// frozen until unfrozen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportedHub {
    /// The URL the wallet reaches it at.
    pub hub: String,
    /// What it was exported to.
    pub pairing: Pairing,
    /// When it was first, in Unix seconds.
    pub frozen_at: i64,
}

fn component_version(c: &Connection) -> Result<Option<i64>, Error> {
    licash_store::component_version(c, COMPONENT).map_err(stored)
}

fn stored(e: licash_store::Error) -> Error {
    match e {
        licash_store::Error::Sqlite(e) => Error::Storage(e),
        e => Error::Setup(e.to_string()),
    }
}

fn writable(tx: &Transaction) -> Result<(), Error> {
    match component_version(tx)? {
        Some(VERSION) => Ok(()),
        Some(_) => Err(later()),
        None => licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored),
    }
}

fn later() -> Error {
    Error::Invalid(
        "notes exported, the wallet's file keeping them as a later version does: \
         this build spends none"
            .into(),
    )
}

/// Refused if the note `y` is of a hub frozen ([`Wallet::export_hub`]):
/// what each path handing a note to its hub asks first, in the
/// transaction recording it. Every note is, to a file whose exports a
/// later version keeps.
pub(crate) fn frozen(c: &Connection, y: &[u8; 33]) -> Result<(), Error> {
    match component_version(c)? {
        None => Ok(()),
        Some(VERSION) => {
            let hub: Option<String> = c
                .query_row(
                    "SELECT r.url FROM notes n
                     JOIN keysets k ON k.id = n.keyset
                     JOIN exports e ON e.hub = k.hub
                     JOIN reach r ON r.hub = k.hub
                     WHERE n.y = ?1",
                    [y.as_slice()],
                    |r| r.get(0),
                )
                .optional()?;
            match hub {
                Some(hub) => Err(Error::Invalid(format!(
                    "the notes at {hub} are exported to another wallet: \
                     unfrozen once it discarded them"
                ))),
                None => Ok(()),
            }
        }
        Some(_) => Err(later()),
    }
}

/// Whether the hub of id `hub` is frozen: what work the wallet does by
/// itself skips quietly. Every hub is, to a file whose exports a later
/// version keeps.
pub(crate) fn frozen_hub(c: &Connection, hub: i64) -> Result<bool, Error> {
    Ok(match component_version(c)? {
        None => false,
        Some(VERSION) => c.query_row(
            "SELECT EXISTS (SELECT 1 FROM exports WHERE hub = ?1)",
            [hub],
            |r| r.get(0),
        )?,
        Some(_) => true,
    })
}

/// The SQL condition on a hub's id, the column or expression `hub`, that
/// it is not frozen, of the file `c` reads: as [`frozen_hub`], for a
/// query choosing notes.
pub(crate) fn thawed_sql(c: &Connection, hub: &str) -> Result<String, Error> {
    Ok(match component_version(c)? {
        None => "1".into(),
        Some(VERSION) => format!("{hub} NOT IN (SELECT hub FROM exports)"),
        Some(_) => "0".into(),
    })
}

impl<T: Transport> Wallet<T> {
    /// A new pairing of this wallet, for another wallet of its owner's to
    /// export its notes to ([`Wallet::export_hub`]): kept nowhere, as this
    /// wallet's key for its id derives from its seed. A restore of this
    /// wallet imports what was exported to it all the same.
    pub fn pairing(&self) -> Result<Pairing, Error> {
        let mut source = [0u8; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut source);
        let secret = licash::crypto::ScalarBytes(self.bridge_secret(&source))
            .to_scalar()
            .map_err(|_| Error::Setup("no pairing key from this seed".into()))?;
        Ok(Pairing {
            source,
            key: licash::crypto::x_only_pub(&secret),
        })
    }

    /// Freeze the hub at `url`, then seal every note of this wallet's
    /// there that is free, and the refund of each of its locks there not
    /// settled, to the wallet of `pairing`, for its recoveries to claim
    /// ([`Wallet::import_notes`]). Frozen first, for good until
    /// [`Wallet::unfreeze_hub`]: see the module. Refused while the hub is
    /// frozen for another pairing: a note claimed by two wallets is lost
    /// to both. The same again exports what was received meanwhile too.
    pub fn export_hub(&self, url: &str, pairing: &Pairing) -> Result<SealedNotes, Error> {
        let url = hub_url(url)?;
        let hub = self.store.write(|tx| {
            let hub: i64 = tx
                .query_row(
                    "SELECT u.hub FROM hub_urls u JOIN hubs h ON h.id = u.hub
                     WHERE u.url = ?1 AND h.trusted = 1",
                    [&url],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| Error::Invalid(format!("no hub {url} added")))?;
            writable(tx)?;
            let kept: Option<(Vec<u8>, Vec<u8>)> = tx
                .query_row(
                    "SELECT source, key FROM exports WHERE hub = ?1",
                    [hub],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match kept {
                Some((source, key)) if source == pairing.source && key == pairing.key => {}
                Some(_) => {
                    return Err(Error::Invalid(format!(
                        "the notes at {url} are exported to another pairing: \
                         unfrozen first, once that wallet discarded them"
                    )))
                }
                None => {
                    tx.execute(
                        "INSERT INTO exports (hub, source, key, frozen_at) VALUES (?1, ?2, ?3, ?4)",
                        params![hub, pairing.source, pairing.key, licash_store::now()],
                    )?;
                }
            }
            Ok(hub)
        })?;
        let sealed = self.seal_notes(&pairing.source, &pairing.key, Some(hub))?;
        tracing::info!(
            hub = %url, notes = sealed.notes, amount = %sealed.amount, locks = sealed.locks,
            locked = %sealed.locked, "notes exported"
        );
        Ok(sealed)
    }

    /// The hubs frozen ([`Wallet::export_hub`]), by URL.
    pub fn exported_hubs(&self) -> Result<Vec<ExportedHub>, Error> {
        self.store.read(|c| {
            match component_version(c)? {
                None => return Ok(Vec::new()),
                Some(VERSION) => {}
                Some(_) => return Err(later()),
            }
            let mut stmt = c.prepare(
                "SELECT r.url, e.source, e.key, e.frozen_at FROM exports e
                 JOIN reach r ON r.hub = e.hub ORDER BY r.url",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(ExportedHub {
                    hub: r.get(0)?,
                    pairing: Pairing {
                        source: r.get(1)?,
                        key: r.get(2)?,
                    },
                    frozen_at: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Unfreeze the hub at `url`, for this wallet to spend its notes there
    /// again: only once the wallet they were exported to forgot them
    /// ([`Wallet::discard_imported`]), which this wallet cannot tell, else
    /// a recovery of that wallet's may claim notes spent here, or this
    /// wallet's own claim them too, voiding them in both. Whether it was
    /// frozen.
    pub fn unfreeze_hub(&self, url: &str) -> Result<bool, Error> {
        let url = hub_url(url)?;
        self.store.write(|tx| {
            match component_version(tx)? {
                None => return Ok(false),
                Some(VERSION) => {}
                Some(_) => return Err(later()),
            }
            let gone = tx.execute(
                "DELETE FROM exports WHERE hub = (SELECT hub FROM hub_urls WHERE url = ?1)",
                [&url],
            )?;
            if gone > 0 {
                tracing::info!(hub = %url, "hub unfrozen");
            }
            Ok(gone > 0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_code_reads_back_and_refuses_garbage() {
        let secret = licash::crypto::ScalarBytes([3; 32]).to_scalar().unwrap();
        let pairing = Pairing {
            source: [7; 32],
            key: licash::crypto::x_only_pub(&secret),
        };
        let code = pairing.code();
        assert!(code.starts_with(PREFIX));
        assert_eq!(Pairing::parse(&format!(" {code}\n")).unwrap(), pairing);
        assert!(Pairing::parse(&code[PREFIX.len()..]).is_err());
        assert!(Pairing::parse(&code[..code.len() - 2]).is_err());
        assert!(Pairing::parse(&format!("{code}00")).is_err());
        // No point of the curve has x = 0.
        let off = Pairing {
            key: [0; 32],
            ..pairing
        };
        assert!(Pairing::parse(&off.code()).is_err());
    }
}
