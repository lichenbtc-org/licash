//! Checkpoints: what a wallet needs to restore from its seed alone, sealed
//! into uniform objects and kept at the hubs it trusts ([`licash_api::backups`]).
//!
//! A checkpoint holds the notes the wallet can spend (those unspent, and
//! those reserved by a payment under way, which go back as unspent: the hub
//! tells which of them it spent), the keysets they are of, each hub's URLs,
//! address, trust, inbox cursor and next deposit number, the number the next
//! one-time owner takes and the extra codes' labels. Not carried: the
//! history of payments, payments, locks, swaps, invoices, deposits and
//! payouts under way, bridges, contracts, payment notes, exports and
//! imports, bearers, the cold wallet and the silent payment scan.
//!
//! It is CBOR, versioned, cut into chunks of [`CHUNK`] bytes, one an object
//! (at most [`MOST_PARTS`] of them), each sealed with XChaCha20-Poly1305 into
//! exactly [`OBJECT`] bytes: a 24-byte random nonce, a plaintext of fixed
//! size (magic, when it was made, which part of how many, the chunk, zeros),
//! and a tag, the object's id as the associated data, so that a hub cannot
//! hand an object back under another id. The keys derive from the seed and
//! the network, so that a restore needs nothing else.
//!
//! An object's id is a hash of an id key, the hub's identity
//! ([`HubId`], not its URL), the day, a slot and the part: written once, on
//! one day, at one hub, and never again under the same id, whatever the
//! hub could link of two objects. The slot tells the writes of one day
//! apart (a write after another that day, or after an id found taken). A
//! hub may keep an object for [`licash_api::backups::Terms::kept_for`]; the
//! wallet writes again before it ends.
//!
//! [`Wallet::backup_round`] writes, when a hub's own time of the day (random,
//! from the id key) has come, if the checkpoint changed since the last write
//! there and none was written today, if the newest write expires within
//! [`RENEW_WITHIN`], or if its last audit failed ([`Wallet::backup_audit`],
//! which reads back an object at random each day and compares it). Each
//! part is paid before its write, as the public fee of a spend beyond what
//! the spend owes ([`Wallet::pay_hub`]), under a key of its own, and the
//! write is recorded before any is paid, so that an interrupted one is
//! finished, not repeated: the bodies are built after the payments (they
//! carry the change), kept in the wallet's file until the hub kept them, and
//! posted again with the same payment if an answer was lost. Whether the
//! checkpoint changed ignores the payments that wrote it, which would
//! change it for ever, even once their write is forgotten (their keys are
//! kept in a component of its own, "checkpoint_paid"). It also ignores the
//! wallet's places in the hubs' inboxes, which anyone's payment there moves.
//!
//! [`Wallet::backup_round_now`] and [`Wallet::backup_audit_now`] do the same
//! without waiting for a hub's time of the day.
//!
//! [`Wallet::backup_turn`] is the apps' scheduled round, and keeps the hubs
//! apart: a round of [`Wallet::backup_round`] after the hubs' times passed
//! writes at all of them in one pass, and two hubs seeing the wallet's
//! backups at the same moment could tie its notes together by timing. A
//! turn writes at the first hub where a write was attempted, and audits
//! only that one; the others wait for a later turn. If none wrote, it
//! audits at the first hub that is asked. A hub where an urgent change of
//! a record is not yet in a checkpoint is written all the same, safety
//! coming before privacy, and as in a round the bodies are written at
//! every hub before any checkpoint, so that the first lists them all.
//!
//! The writes are on unless [`Wallet::set_hub_backups`] turns them off; a
//! wallet whose file stores no seed writes only once it turned them on.
//! A hub asking more than [`MOST_PRICE`] an object, or a wallet holding less
//! than [`BALANCE_PER_PRICE`] prices there, is passed over.
//!
//! [`Wallet::restore_from_hubs`] restores a wallet made of the seed alone:
//! from the hubs it is given it reads, for each that keeps backups, the
//! newest day (back as far as the hub keeps objects) holding a write of
//! the seed's, its newest whole slot, and takes the newest of all hubs'
//! that opens and decodes (an object that does not open counts as absent).
//! It adds the hubs the checkpoint names (each at the first URL that proves
//! the identity it carries), keeps its notes and raises the counters (never
//! lowering what the wallet holds, so that it may be run again once a hub
//! unreachable answers), then checks the notes against their hubs until
//! they ask no more, and looks through the inboxes from the cursors it
//! carries. It records the slots it found taken today, so that the next
//! write goes past them and is made another day, not paid for an id taken.
//!
//! Its own component of the wallet's file, which a wallet that never wrote
//! one has not made: the writes, the audits and the last reason a hub was
//! passed over or refused.
//!
//! Records are what the app layer hands in ([`Wallet::set_backup_records`]),
//! whose meaning the wallet does not know: a key, a body (large, rarely
//! changed), a status (at most [`MOST_STATUS`] bytes, small) and whether a
//! change is urgent. The set the app gives is the current one, kept in a
//! component of its own ("checkpoint_records", bodies included, for a round
//! may run when the app does not). A body is written once, as a group of
//! objects of its own (at most [`MOST_RECORD_PARTS`], each paid) at every
//! hub that keeps backups, under ids of their own domain and a slot counter
//! of their own, and written again only when the newest copy at a hub
//! expires within [`RENEW_WITHIN`]. The checkpoint lists each record: its
//! key, the digest and length of its body, its status, and where the body
//! is kept (hub address, day, slot, kept until), so that a status change or
//! a new location changes the checkpoint and so writes it, while the body is
//! not written again. A round writes the bodies at every hub before any
//! checkpoint, so that the first lists them all. A body is written at the
//! hub's time of the day, unless
//! its record is urgent: then a change of its body or status is written
//! at once, the checkpoint too, though one was written today (a new slot,
//! once for each change at each hub).
//!
//! A body that cannot be written at a hub (refused, say) does not stop the
//! checkpoint there: the round warns, [`HubBackup::body_reason`] says why
//! until one is written, and no other body is begun there that day. The
//! checkpoint lists only the places written.
//!
//! Restoring returns each listed record ([`RestoredRecord`]): its status and
//! its body, read from the locations that still hold it and checked against
//! the digest, none if no location does. The restored wallet keeps every
//! listed record as a carried entry, with its locations, and lists it in its
//! own checkpoints until its objects expire, whether the app sets it or not,
//! so that one unreadable or not yet importable does not silently expire; a
//! record the app sets with the same key replaces it. A location where no
//! read found the body is listed but not trusted: the next round writes the
//! body there, from the app's record or from the carried entry's own copy
//! (kept, when it was read), and a carried body is written only where no
//! copy seen whole is kept, never to renew one.
//!
//! Notes a contract's recovery claimed ([`Wallet::claim_notes`]) are carried
//! with the id of the contract that claimed them, and restored claimed, not
//! spendable, for the contract layer to find with [`Wallet::claimed_notes`].

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    Key, XChaCha20Poly1305, XNonce,
};
use licash::{amount::Msat, crypto::tagged_hash, spend::ChainProfile};
use licash_api::{
    backups::{self, Kept, Put, Stored, Terms, OBJECT},
    Code, Hex, Info,
};
use minicbor::{data::Type, Decoder, Encoder};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    bridges::stored, code::HubId, codes, exports, in_lane, invalid, receive_owners, Error, Lane,
    Transport, Wallet,
};

mod restore;

pub use restore::{Restored, RestoredRecord};

/// The most objects one checkpoint is kept in.
pub const MOST_PARTS: usize = 16;

/// The most objects one record's body is kept in.
pub const MOST_RECORD_PARTS: usize = 64;

/// The most bytes of a record's status, which rides in the checkpoint.
pub const MOST_STATUS: usize = 4096;

/// The most a hub may ask for an object, and still be paid.
pub const MOST_PRICE: Msat = Msat::sats(5);

/// How many prices a wallet holds at a hub for it to be paid there.
pub const BALANCE_PER_PRICE: u64 = 1000;

/// The seconds before the newest write expires that the wallet writes again.
pub const RENEW_WITHIN: i64 = 30 * 24 * 60 * 60;

const DAY: u64 = 24 * 60 * 60;
const KEPT_AUDITS: i64 = 90 * 24 * 60 * 60;
const STALE: i64 = 7 * 24 * 60 * 60;
const SLOT_TRIES: usize = 3;
const FORMAT: u64 = 2;
const MAGIC: &[u8; 4] = b"LCK1";
const NONCE: usize = 24;
const TAG: usize = 16;
const PLAIN: usize = OBJECT - NONCE - TAG;
const HEADER: usize = 4 + 8 + 1 + 1 + 4;

/// The bytes of a checkpoint an object holds.
pub const CHUNK: usize = PLAIN - HEADER;

const COMPONENT: &str = "checkpoints";
const VERSION: i64 = 1;

const PAID: &str = "checkpoint_paid";
const PAID_VERSION: i64 = 1;

const PAID_SCHEMA: &str = "
-- The payment keys of checkpoint writes forgotten once kept out their time,
-- or given up, for ever: what paid for a write is no change of the wallet.
CREATE TABLE backup_paid (
    pay_key BLOB PRIMARY KEY CHECK (length(pay_key) = 32)
) STRICT, WITHOUT ROWID;
";

const RECORDS: &str = "checkpoint_records";
const RECORDS_VERSION: i64 = 1;

const RECORDS_SCHEMA: &str = "
-- The app's records, as it last set them, and those a restore carried: the
-- key, the digest and length of the body, its parts, the status, the body
-- (none for a carried one that could not be read). urgent_rev is the number
-- of the newest urgent change of it; carried is 1 for one a restore listed
-- that the app did not set since.
CREATE TABLE records (
    key BLOB PRIMARY KEY CHECK (length(key) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    len INTEGER NOT NULL,
    parts INTEGER NOT NULL,
    status BLOB NOT NULL,
    body BLOB,
    urgent_rev INTEGER NOT NULL DEFAULT 0,
    carried INTEGER NOT NULL CHECK (carried IN (0, 1))
) STRICT;
-- The writes of bodies, as the writes of checkpoints: content is the digest
-- of the body, from the day it is recorded. unverified is 1 for a place a
-- restore listed that no read found the body at: listed, not trusted.
CREATE TABLE record_writes (
    object BLOB PRIMARY KEY CHECK (length(object) = 32),
    hub BLOB NOT NULL CHECK (length(hub) = 16),
    day INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    part INTEGER NOT NULL,
    parts INTEGER NOT NULL,
    pay_key BLOB NOT NULL CHECK (length(pay_key) = 32),
    created_at INTEGER NOT NULL,
    made_at INTEGER,
    body BLOB,
    sealed BLOB,
    content BLOB,
    kept_until INTEGER,
    done_at INTEGER,
    retired INTEGER NOT NULL DEFAULT 0 CHECK (retired IN (0, 1)),
    unverified INTEGER NOT NULL DEFAULT 0 CHECK (unverified IN (0, 1)),
    UNIQUE (hub, day, slot, part)
) STRICT;
-- The hubs records are kept at: the address a checkpoint lists them by, the
-- newest urgent change a checkpoint written there held, and why the last
-- write of a body there failed, and when (none once one was written).
CREATE TABLE record_hubs (
    hub BLOB PRIMARY KEY CHECK (length(hub) = 16),
    address BLOB NOT NULL,
    urgent_done INTEGER NOT NULL DEFAULT 0,
    body_reason TEXT,
    body_reason_at INTEGER
) STRICT;
";

const SCHEMA: &str = "
-- What its owner chose of the writes of backups to hubs. Absent, the wallet
-- writes them if its file stores its seed, and does not if it stores none.
CREATE TABLE settings (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
) STRICT;
-- The objects written, each under an id of its own, recorded before it is
-- paid for: the hub by its identity, the day and slot and part its id
-- derives from, the parts the write has, the key its payment is found by.
-- The sealed body is kept from its sealing until the hub kept it; sealed is
-- its hash, content the hash of the checkpoint it carries (made_at left
-- out). kept_until is the hub's, once it kept it. A retired write is given
-- up, its slot used for good.
CREATE TABLE writes (
    object BLOB PRIMARY KEY CHECK (length(object) = 32),
    hub BLOB NOT NULL CHECK (length(hub) = 16),
    day INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    part INTEGER NOT NULL,
    parts INTEGER NOT NULL,
    pay_key BLOB NOT NULL CHECK (length(pay_key) = 32),
    created_at INTEGER NOT NULL,
    made_at INTEGER,
    body BLOB,
    sealed BLOB,
    content BLOB,
    kept_until INTEGER,
    done_at INTEGER,
    retired INTEGER NOT NULL DEFAULT 0 CHECK (retired IN (0, 1)),
    UNIQUE (hub, day, slot, part)
) STRICT;
-- The objects read back to check the hub still keeps them.
CREATE TABLE audits (
    id INTEGER PRIMARY KEY,
    hub BLOB NOT NULL,
    at INTEGER NOT NULL,
    ok INTEGER NOT NULL CHECK (ok IN (0, 1)),
    reason TEXT
) STRICT;
-- Why a hub was last passed over or refused a write: none once one was kept.
CREATE TABLE reasons (
    hub BLOB PRIMARY KEY,
    at INTEGER NOT NULL,
    reason TEXT NOT NULL
) STRICT;
";

type Enc = Encoder<Vec<u8>>;
type EncErr = minicbor::encode::Error<std::convert::Infallible>;
type DecErr = minicbor::decode::Error;

/// A hub of a checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HubState {
    pub urls: Vec<String>,
    pub address: Vec<u8>,
    pub trusted: bool,
    pub inbox_after: Option<u64>,
    pub deposit_next: Option<u64>,
}

/// A keyset a note of a checkpoint is of, its hub's number in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeysetState {
    pub hub: u32,
    pub bytes: Vec<u8>,
}

/// A note, with what [`crate::insert_note`] and a held note's derivation
/// need to make it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NoteState {
    pub keyset: u32,
    pub id: Vec<u8>,
    pub amount: u64,
    pub blinding: Vec<u8>,
    pub issuance: Vec<u8>,
    pub proposal: Vec<u8>,
    pub ephemeral: Vec<u8>,
    pub branch: u8,
    pub position: u32,
    pub known_to_hub: bool,
    pub owner: Option<u32>,
    /// The contract whose recovery claimed it.
    pub claim: Option<[u8; 32]>,
}

/// Where a record's body is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocationState {
    pub address: Vec<u8>,
    pub day: u32,
    pub slot: u8,
    pub kept_until: i64,
}

/// A record of a checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecordState {
    pub key: [u8; 32],
    pub digest: [u8; 32],
    pub len: u64,
    pub parts: u8,
    pub status: Vec<u8>,
    pub locations: Vec<LocationState>,
}

/// What a checkpoint holds, in an order that does not depend on the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Checkpoint {
    pub network: String,
    pub made_at: u64,
    pub hubs: Vec<HubState>,
    pub keysets: Vec<KeysetState>,
    pub notes: Vec<NoteState>,
    pub owners_next: u32,
    pub codes: Vec<(u32, String)>,
    pub records: Vec<RecordState>,
}

/// A record the app keeps backed up ([`Wallet::set_backup_records`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupRecord {
    pub key: [u8; 32],
    pub body: Vec<u8>,
    pub status: Vec<u8>,
    /// Write a change of its body or status at once, not at the hub's time.
    pub urgent: bool,
}

fn digest_of(body: &[u8]) -> [u8; 32] {
    tagged_hash("licash/checkpoint/body", &[body])
}

fn arr(d: &mut Decoder<'_>, n: u64) -> Result<(), DecErr> {
    match d.array()? {
        Some(len) if len == n => Ok(()),
        _ => Err(DecErr::message("a list of another length")),
    }
}

fn list(d: &mut Decoder<'_>) -> Result<u64, DecErr> {
    d.array()?
        .ok_or_else(|| DecErr::message("a list of no length"))
}

fn opt(e: &mut Enc, v: Option<u64>) -> Result<(), EncErr> {
    match v {
        Some(v) => e.u64(v)?,
        None => e.null()?,
    };
    Ok(())
}

fn opt_of(d: &mut Decoder<'_>) -> Result<Option<u64>, DecErr> {
    if d.datatype()? == Type::Null {
        d.null()?;
        return Ok(None);
    }
    Ok(Some(d.u64()?))
}

fn fixed(d: &mut Decoder<'_>) -> Result<[u8; 32], DecErr> {
    d.bytes()?
        .try_into()
        .map_err(|_| DecErr::message("a hash of another length"))
}

impl RecordState {
    fn write(&self, e: &mut Enc) -> Result<(), EncErr> {
        e.array(6)?
            .bytes(&self.key)?
            .bytes(&self.digest)?
            .u64(self.len)?
            .u8(self.parts)?
            .bytes(&self.status)?;
        e.array(self.locations.len() as u64)?;
        for at in &self.locations {
            e.array(4)?
                .bytes(&at.address)?
                .u32(at.day)?
                .u8(at.slot)?
                .i64(at.kept_until)?;
        }
        Ok(())
    }

    fn read(d: &mut Decoder<'_>) -> Result<Self, DecErr> {
        arr(d, 6)?;
        let (key, digest, len) = (fixed(d)?, fixed(d)?, d.u64()?);
        let parts = d.u8()?;
        let status = d.bytes()?.to_vec();
        if parts == 0 || usize::from(parts) > MOST_RECORD_PARTS || status.len() > MOST_STATUS {
            return Err(DecErr::message("a record of a size not written"));
        }
        let mut locations = Vec::new();
        for _ in 0..list(d)? {
            arr(d, 4)?;
            locations.push(LocationState {
                address: d.bytes()?.to_vec(),
                day: d.u32()?,
                slot: d.u8()?,
                kept_until: d.i64()?,
            });
        }
        Ok(Self {
            key,
            digest,
            len,
            parts,
            status,
            locations,
        })
    }
}

impl Checkpoint {
    fn write(&self, e: &mut Enc) -> Result<(), EncErr> {
        e.array(9)?
            .u64(FORMAT)?
            .str(&self.network)?
            .u64(self.made_at)?;
        e.array(self.hubs.len() as u64)?;
        for hub in &self.hubs {
            e.array(5)?.array(hub.urls.len() as u64)?;
            for url in &hub.urls {
                e.str(url)?;
            }
            e.bytes(&hub.address)?.bool(hub.trusted)?;
            opt(e, hub.inbox_after)?;
            opt(e, hub.deposit_next)?;
        }
        e.array(self.keysets.len() as u64)?;
        for keyset in &self.keysets {
            e.array(2)?.u32(keyset.hub)?.bytes(&keyset.bytes)?;
        }
        e.array(self.notes.len() as u64)?;
        for note in &self.notes {
            e.array(12)?
                .u32(note.keyset)?
                .bytes(&note.id)?
                .u64(note.amount)?
                .bytes(&note.blinding)?
                .bytes(&note.issuance)?
                .bytes(&note.proposal)?
                .bytes(&note.ephemeral)?
                .u8(note.branch)?
                .u32(note.position)?
                .bool(note.known_to_hub)?;
            opt(e, note.owner.map(u64::from))?;
            match &note.claim {
                Some(by) => e.bytes(by)?,
                None => e.null()?,
            };
        }
        e.u32(self.owners_next)?;
        e.array(self.codes.len() as u64)?;
        for (index, label) in &self.codes {
            e.array(2)?.u32(*index)?.str(label)?;
        }
        e.array(self.records.len() as u64)?;
        for record in &self.records {
            record.write(e)?;
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut e = Encoder::new(Vec::new());
        self.write(&mut e)
            .map_err(|e| Error::Invalid(format!("a checkpoint: {e}")))?;
        Ok(e.into_writer())
    }

    fn read(d: &mut Decoder<'_>) -> Result<Self, DecErr> {
        let declared = list(d)?;
        let format = d.u64()?;
        if (format, declared) != (1, 7) && (format, declared) != (FORMAT, 9) {
            return Err(DecErr::message("a checkpoint of another format"));
        }
        let network = d.str()?.to_owned();
        let made_at = d.u64()?;
        let mut hubs = Vec::new();
        for _ in 0..list(d)? {
            arr(d, 5)?;
            let mut urls = Vec::new();
            for _ in 0..list(d)? {
                urls.push(d.str()?.to_owned());
            }
            hubs.push(HubState {
                urls,
                address: d.bytes()?.to_vec(),
                trusted: d.bool()?,
                inbox_after: opt_of(d)?,
                deposit_next: opt_of(d)?,
            });
        }
        let mut keysets = Vec::new();
        for _ in 0..list(d)? {
            arr(d, 2)?;
            keysets.push(KeysetState {
                hub: d.u32()?,
                bytes: d.bytes()?.to_vec(),
            });
        }
        let mut notes = Vec::new();
        for _ in 0..list(d)? {
            arr(d, if format == 1 { 11 } else { 12 })?;
            notes.push(NoteState {
                keyset: d.u32()?,
                id: d.bytes()?.to_vec(),
                amount: d.u64()?,
                blinding: d.bytes()?.to_vec(),
                issuance: d.bytes()?.to_vec(),
                proposal: d.bytes()?.to_vec(),
                ephemeral: d.bytes()?.to_vec(),
                branch: d.u8()?,
                position: d.u32()?,
                known_to_hub: d.bool()?,
                owner: match opt_of(d)? {
                    Some(owner) => Some(
                        u32::try_from(owner).map_err(|_| DecErr::message("an owner too large"))?,
                    ),
                    None => None,
                },
                claim: match format {
                    1 => None,
                    _ if d.datatype()? == Type::Null => {
                        d.null()?;
                        None
                    }
                    _ => Some(fixed(d)?),
                },
            });
        }
        let owners_next = d.u32()?;
        let mut codes = Vec::new();
        for _ in 0..list(d)? {
            arr(d, 2)?;
            codes.push((d.u32()?, d.str()?.to_owned()));
        }
        let mut records = Vec::new();
        if format >= 2 {
            for _ in 0..list(d)? {
                records.push(RecordState::read(d)?);
            }
        }
        Ok(Self {
            network,
            made_at,
            hubs,
            keysets,
            notes,
            owners_next,
            codes,
            records,
        })
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut d = Decoder::new(bytes);
        let checkpoint =
            Self::read(&mut d).map_err(|e| Error::Invalid(format!("a checkpoint: {e}")))?;
        if d.position() != bytes.len() {
            return Err(Error::Invalid("a checkpoint with bytes after it".into()));
        }
        for note in &checkpoint.notes {
            if note.keyset as usize >= checkpoint.keysets.len() {
                return Err(Error::Invalid("a note of a keyset not listed".into()));
            }
        }
        for keyset in &checkpoint.keysets {
            if keyset.hub as usize >= checkpoint.hubs.len() {
                return Err(Error::Invalid("a keyset of a hub not listed".into()));
            }
        }
        Ok(checkpoint)
    }

    /// The hash of what it holds, when it was made left out.
    pub(crate) fn digest(&self) -> Result<[u8; 32], Error> {
        let mut same = self.clone();
        same.made_at = 0;
        Ok(tagged_hash("licash/checkpoint/content", &[&same.encode()?]))
    }

    /// What the wallet's file holds: of notes spendable, or, if `logical`,
    /// as they would be had no write of a checkpoint paid anything and
    /// with no place in a hub's inbox, which others' payments move, for the
    /// hash of what changed.
    fn of(c: &Connection, network: &str, made_at: u64, logical: bool) -> Result<Self, Error> {
        let ours = match (logical && made(c)?, paid_made(c)?) {
            (true, true) => {
                "(SELECT s.id FROM sends s WHERE s.key IN
                    (SELECT pay_key FROM writes UNION ALL SELECT pay_key FROM backup_paid))"
            }
            (true, false) => {
                "(SELECT s.id FROM sends s WHERE s.key IN (SELECT pay_key FROM writes))"
            }
            (false, _) => "(SELECT NULL WHERE 0)",
        };
        let mut stmt = c.prepare(&format!(
            "SELECT n.id, n.keyset, n.amount, n.blinding, n.issuance, n.proposal, n.ephemeral,
                n.branch, n.position, n.known_to_hub,
                CASE WHEN n.spent_kind = 'recovery' THEN n.spent_by END
             FROM notes n
             WHERE n.gone_at IS NULL
                AND n.proposal NOT IN {ours}
                AND (n.spent_by IS NULL
                    OR n.spent_kind = 'recovery'
                    OR n.spent_by IN {ours}
                    OR (n.spent_kind = 'send' AND n.spent_by IN
                        (SELECT id FROM sends WHERE done_at IS NULL AND abandoned IS NULL)))
             ORDER BY n.id"
        ))?;
        type Row = (
            Vec<u8>,
            Vec<u8>,
            i64,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            u8,
            u32,
            bool,
            Option<Vec<u8>>,
        );
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
            ))
        })?;
        let rows: Vec<Row> = rows.collect::<Result<_, _>>()?;
        let mut listed: Vec<(i64, Vec<u8>, Vec<u8>)> = Vec::new();
        let mut hub_ids: Vec<i64> = Vec::new();
        let mut keyset_ids: Vec<Vec<u8>> = rows.iter().map(|r| r.1.clone()).collect();
        keyset_ids.sort();
        keyset_ids.dedup();
        let mut keyset_stmt = c.prepare("SELECT hub, bytes FROM keysets WHERE id = ?1")?;
        for id in &keyset_ids {
            let (hub, bytes): (i64, Vec<u8>) =
                keyset_stmt.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if !hub_ids.contains(&hub) {
                hub_ids.push(hub);
            }
            listed.push((hub, id.clone(), bytes));
        }
        let mut hubs = Vec::new();
        let mut hub_stmt =
            c.prepare("SELECT id, info, trusted, inbox_after, deposit_next FROM hubs ORDER BY id")?;
        let found = hub_stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })?;
        let mut numbers = Vec::new();
        for hub in found {
            let (id, info, trusted, inbox_after, deposit_next) = hub?;
            if !trusted && !hub_ids.contains(&id) {
                continue;
            }
            let info: Info = serde_json::from_str(&info).map_err(invalid)?;
            let mut urls = c.prepare("SELECT url FROM hub_urls WHERE hub = ?1 ORDER BY rowid")?;
            let urls = urls.query_map([id], |r| r.get(0))?;
            numbers.push(id);
            hubs.push(HubState {
                urls: urls.collect::<Result<_, _>>()?,
                address: info.address.to_bytes().to_vec(),
                trusted,
                inbox_after: inbox_after
                    .filter(|_| !logical)
                    .and_then(|v| u64::try_from(v).ok()),
                deposit_next: deposit_next.and_then(|v| u64::try_from(v).ok()),
            });
        }
        let keysets: Vec<KeysetState> = listed
            .iter()
            .map(|(hub, _, bytes)| KeysetState {
                hub: numbers.iter().position(|n| n == hub).unwrap_or(0) as u32,
                bytes: bytes.clone(),
            })
            .collect();
        let mut notes = Vec::new();
        for (
            id,
            keyset,
            amount,
            blinding,
            issuance,
            proposal,
            ephemeral,
            branch,
            position,
            known,
            claim,
        ) in rows
        {
            notes.push(NoteState {
                keyset: keyset_ids.iter().position(|k| *k == keyset).unwrap_or(0) as u32,
                owner: receive_owners::note_owner(c, &id)?,
                claim: claim.and_then(|by| by.try_into().ok()),
                id,
                amount: u64::try_from(amount).map_err(invalid)?,
                blinding,
                issuance,
                proposal,
                ephemeral,
                branch,
                position,
                known_to_hub: known,
            });
        }
        Ok(Self {
            network: network.to_owned(),
            made_at,
            hubs,
            keysets,
            notes,
            owners_next: receive_owners::next_owner(c)?,
            codes: codes::listed(c)?,
            records: listed_records(c, made_at)?,
        })
    }

    /// The chunks of its bytes, one an object, at least one.
    fn parts(bytes: &[u8]) -> Vec<&[u8]> {
        match bytes.is_empty() {
            true => vec![bytes],
            false => bytes.chunks(CHUNK).collect(),
        }
    }
}

/// The keys of a seed's checkpoints on a network.
pub(crate) struct Keys {
    seal: [u8; 32],
    id: [u8; 32],
}

impl Keys {
    pub(crate) fn new(seed: &[u8; 32], network: &str) -> Self {
        let parts: [&[u8]; 2] = [seed, network.as_bytes()];
        Self {
            seal: tagged_hash("licash/checkpoint/key", &parts),
            id: tagged_hash("licash/checkpoint/id", &parts),
        }
    }

    /// The id of the part `part` of the write of `slot` on `day` at `hub`.
    pub(crate) fn object(&self, hub: &HubId, day: u32, slot: u8, part: u8) -> [u8; 32] {
        tagged_hash(
            "licash/checkpoint/object",
            &[&self.id, &hub.0, &day.to_be_bytes(), &[slot], &[part]],
        )
    }

    /// The id of the part `part` of the write of a record's body of `slot`
    /// on `day` at `hub`: of a domain of its own.
    pub(crate) fn record(&self, hub: &HubId, day: u32, slot: u8, part: u8) -> [u8; 32] {
        tagged_hash(
            "licash/checkpoint/record",
            &[&self.id, &hub.0, &day.to_be_bytes(), &[slot], &[part]],
        )
    }

    /// The second of `day` a hub's turn at `tag` comes: its own, as random
    /// as the id key.
    fn offset(&self, tag: &str, hub: &HubId, day: u32) -> u64 {
        let hash = tagged_hash(tag, &[&self.id, &hub.0, &day.to_be_bytes()]);
        u64::from(u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]])) % DAY
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(Key::from_slice(&self.seal))
    }
}

/// An object opened.
pub(crate) struct Opened {
    pub made_at: u64,
    pub part: u8,
    pub parts: u8,
    pub chunk: Vec<u8>,
}

/// The [`OBJECT`] bytes of `chunk`, the part `part` of `parts`, made at
/// `made_at`, sealed for the id `id`.
pub(crate) fn seal(
    keys: &Keys,
    id: &[u8; 32],
    made_at: u64,
    part: u8,
    parts: u8,
    chunk: &[u8],
) -> Result<Vec<u8>, Error> {
    if chunk.len() > CHUNK {
        return Err(Error::Invalid("a chunk too large for an object".into()));
    }
    let mut plain = vec![0u8; PLAIN];
    plain[..4].copy_from_slice(MAGIC);
    plain[4..12].copy_from_slice(&made_at.to_be_bytes());
    plain[12] = part;
    plain[13] = parts;
    plain[14..18].copy_from_slice(&(chunk.len() as u32).to_be_bytes());
    plain[HEADER..HEADER + chunk.len()].copy_from_slice(chunk);
    let mut nonce = [0u8; NONCE];
    OsRng.fill_bytes(&mut nonce);
    let sealed = keys
        .cipher()
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plain,
                aad: id,
            },
        )
        .map_err(|_| Error::Invalid("a checkpoint that does not seal".into()))?;
    let mut object = nonce.to_vec();
    object.extend_from_slice(&sealed);
    debug_assert_eq!(object.len(), OBJECT);
    Ok(object)
}

/// What `object` holds, sealed for the id `id`: refused if it is another's,
/// of another id, or altered.
pub(crate) fn open(keys: &Keys, id: &[u8; 32], object: &[u8]) -> Result<Opened, Error> {
    let refused = || Error::Invalid("not an object of this wallet's, at this id".into());
    if object.len() != OBJECT {
        return Err(refused());
    }
    let (nonce, sealed) = object.split_at(NONCE);
    let plain = keys
        .cipher()
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: sealed,
                aad: id,
            },
        )
        .map_err(|_| refused())?;
    if plain.len() != PLAIN || plain[..4] != MAGIC[..] {
        return Err(refused());
    }
    let size = u32::from_be_bytes([plain[14], plain[15], plain[16], plain[17]]) as usize;
    if size > CHUNK {
        return Err(refused());
    }
    let mut made_at = [0u8; 8];
    made_at.copy_from_slice(&plain[4..12]);
    Ok(Opened {
        made_at: u64::from_be_bytes(made_at),
        part: plain[12],
        parts: plain[13],
        chunk: plain[HEADER..HEADER + size].to_vec(),
    })
}

/// The checkpoint the parts of one write make, in any order.
pub(crate) fn reassemble(parts: Vec<Opened>) -> Result<Checkpoint, Error> {
    Checkpoint::decode(&joined(parts)?)
}

/// The bytes the parts of one write hold, in any order.
pub(crate) fn joined(mut parts: Vec<Opened>) -> Result<Vec<u8>, Error> {
    parts.sort_by_key(|p| p.part);
    let torn = || Error::Invalid("the parts of a checkpoint do not fit".into());
    let first = parts.first().ok_or_else(torn)?;
    let (made_at, count) = (first.made_at, first.parts);
    let fits = parts.len() == usize::from(count)
        && parts
            .iter()
            .enumerate()
            .all(|(i, p)| p.made_at == made_at && p.parts == count && usize::from(p.part) == i);
    if !fits {
        return Err(torn());
    }
    Ok(parts.into_iter().flat_map(|p| p.chunk).collect())
}

/// What a checkpoint holds, as far as tests ask.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupView {
    pub digest: [u8; 32],
    pub bytes: usize,
    pub hubs: usize,
    pub keysets: usize,
    pub notes: usize,
    pub inbox_after: Vec<Option<u64>>,
    /// Each record: its key, its status and the places its body is kept.
    pub records: Vec<([u8; 32], Vec<u8>, usize)>,
    /// The notes a recovery claimed, with the contract that did.
    pub claimed: Vec<[u8; 32]>,
}

fn viewed(checkpoint: &Checkpoint, bytes: usize) -> Result<BackupView, Error> {
    Ok(BackupView {
        digest: checkpoint.digest()?,
        bytes,
        hubs: checkpoint.hubs.len(),
        keysets: checkpoint.keysets.len(),
        notes: checkpoint.notes.len(),
        inbox_after: checkpoint.hubs.iter().map(|h| h.inbox_after).collect(),
        records: (checkpoint.records.iter())
            .map(|r| (r.key, r.status.clone(), r.locations.len()))
            .collect(),
        claimed: checkpoint.notes.iter().filter_map(|n| n.claim).collect(),
    })
}

/// The checkpoint the objects of one write hold, each with its id: for
/// tests, until a restore opens them.
#[doc(hidden)]
pub fn open_backup(
    seed: &[u8; 32],
    network: ChainProfile,
    objects: &[([u8; 32], Vec<u8>)],
) -> Result<BackupView, Error> {
    let keys = Keys::new(seed, network.name());
    let opened = objects
        .iter()
        .map(|(id, object)| open(&keys, id, object))
        .collect::<Result<Vec<_>, _>>()?;
    let size = opened.iter().map(|p| p.chunk.len()).sum();
    viewed(&reassemble(opened)?, size)
}

/// How a hub fared in [`Wallet::backup_round`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupOutcome {
    /// Nothing to write now.
    NotDue,
    /// Written: `parts` objects, kept until `kept_until`.
    Wrote { parts: usize, kept_until: i64 },
    /// Passed over, and why.
    Skipped(String),
    /// Not written, and why: tried again by the next round.
    Failed(String),
}

/// What [`Wallet::backup_round`] did, hub by hub (by URL), the hubs that
/// keep backups only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupRound {
    pub hubs: Vec<(String, BackupOutcome)>,
    pub warnings: Vec<String>,
}

/// What [`Wallet::backup_turn`] did: the round, and the audits made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupTurn {
    pub round: BackupRound,
    pub audits: Vec<(String, AuditOutcome)>,
}

/// How a hub fared in [`Wallet::backup_audit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditOutcome {
    /// Its time has not come, or it was audited today.
    NotDue,
    /// It keeps nothing the wallet could read back.
    Nothing,
    /// An object read back as written.
    Passed,
    /// An object missing or altered: the next round writes again.
    Failed(String),
    /// The hub did not answer: nothing is known.
    Unreachable(String),
}

/// A hub's last audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubAudit {
    pub at: i64,
    pub ok: bool,
    pub reason: Option<String>,
}

/// A hub's backups of the wallet ([`Wallet::backup_status`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubBackup {
    pub hub: String,
    /// What the hub asks to keep an object: none if it keeps none.
    pub terms: Option<Terms>,
    /// When the newest write was made.
    pub last_write: Option<i64>,
    /// When the oldest object of the newest write is forgotten.
    pub kept_until: Option<i64>,
    pub parts: usize,
    pub last_audit: Option<HubAudit>,
    /// Why the hub was last passed over or refused a write, until one is kept.
    pub reason: Option<String>,
    /// Why the last write of a record's body there failed, until one is kept.
    /// The checkpoint is written all the same.
    pub body_reason: Option<String>,
}

/// Whose time of the day a round or an audit waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The hub's own, random from the id key.
    Hub,
    /// None: any time of the day will do.
    Any,
}

/// A hub the wallet may write backups to.
struct Candidate {
    id: HubId,
    address: Vec<u8>,
    url: String,
    terms: Terms,
}

/// What a write holds: the checkpoint, or the body of a record, each with
/// its own table, its own ids and slots, and its own most objects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Checkpoint,
    Record,
}

impl Kind {
    fn table(self) -> &'static str {
        match self {
            Kind::Checkpoint => "writes",
            Kind::Record => "record_writes",
        }
    }

    fn most_parts(self) -> usize {
        match self {
            Kind::Checkpoint => MOST_PARTS,
            Kind::Record => MOST_RECORD_PARTS,
        }
    }

    fn id(self, keys: &Keys, hub: &HubId, day: u32, slot: u8, part: u8) -> [u8; 32] {
        match self {
            Kind::Checkpoint => keys.object(hub, day, slot, part),
            Kind::Record => keys.record(hub, day, slot, part),
        }
    }

    fn made(self, c: &Connection) -> Result<bool, Error> {
        match self {
            Kind::Checkpoint => made(c),
            Kind::Record => records_made(c),
        }
    }

    fn writable(self, tx: &Connection) -> Result<(), Error> {
        match self {
            Kind::Checkpoint => writable(tx),
            Kind::Record => writable_records(tx),
        }
    }
}

/// Where a write is recorded: its kind, hub and day, and the digest of the
/// body if it is a record's.
struct Place {
    kind: Kind,
    hub: HubId,
    day: u32,
    content: Option<[u8; 32]>,
}

/// A write: the objects of one slot of one day.
struct Group {
    kind: Kind,
    day: u32,
    slot: u8,
    created_at: i64,
    content: Option<[u8; 32]>,
    rows: Vec<Row>,
}

struct Row {
    object: [u8; 32],
    part: u8,
    pay_key: [u8; 32],
    body: Option<Vec<u8>>,
    done: bool,
}

/// What the newest complete write at a hub says.
struct Last {
    content: [u8; 32],
    made_at: i64,
    kept_until: i64,
    parts: usize,
}

fn made(c: &Connection) -> Result<bool, Error> {
    Ok(licash_store::component_version(c, COMPONENT).map_err(stored)? == Some(VERSION))
}

fn paid_made(c: &Connection) -> Result<bool, Error> {
    Ok(licash_store::component_version(c, PAID).map_err(stored)? == Some(PAID_VERSION))
}

fn writable_paid(tx: &Connection) -> Result<(), Error> {
    match licash_store::component_version(tx, PAID).map_err(stored)? {
        Some(PAID_VERSION) => Ok(()),
        Some(_) => Err(Error::Invalid(
            "backup payments, the wallet's file keeping them as a later version does".into(),
        )),
        None => licash_store::component_in(tx, PAID, PAID_VERSION, PAID_SCHEMA).map_err(stored),
    }
}

fn records_made(c: &Connection) -> Result<bool, Error> {
    Ok(licash_store::component_version(c, RECORDS).map_err(stored)? == Some(RECORDS_VERSION))
}

fn writable_records(tx: &Connection) -> Result<(), Error> {
    match licash_store::component_version(tx, RECORDS).map_err(stored)? {
        Some(RECORDS_VERSION) => Ok(()),
        Some(_) => Err(Error::Invalid(
            "backed up records, the wallet's file keeping them as a later version does".into(),
        )),
        None => {
            licash_store::component_in(tx, RECORDS, RECORDS_VERSION, RECORDS_SCHEMA).map_err(stored)
        }
    }
}

/// The records of the wallet's file as a checkpoint lists them at `now`: each
/// with the places its body is kept whole until after `now`.
fn listed_records(c: &Connection, now: u64) -> Result<Vec<RecordState>, Error> {
    if !records_made(c)? {
        return Ok(Vec::new());
    }
    let mut stmt = c.prepare("SELECT key, digest, len, parts, status FROM records ORDER BY key")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Vec<u8>>(0)?,
            r.get::<_, Vec<u8>>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, u8>(3)?,
            r.get::<_, Vec<u8>>(4)?,
        ))
    })?;
    let mut at = c.prepare(
        "SELECT h.address, w.day, w.slot, MIN(w.kept_until)
         FROM record_writes w JOIN record_hubs h ON h.hub = w.hub
         WHERE w.content = ?1 AND w.retired = 0
         GROUP BY w.hub, w.day, w.slot
         HAVING COUNT(*) = COUNT(w.done_at) AND COUNT(*) = MAX(w.parts)
                AND MIN(w.kept_until) > ?2
         ORDER BY h.address, w.day, w.slot",
    )?;
    let mut records = Vec::new();
    for row in rows {
        let (key, digest, len, parts, status) = row?;
        let locations = at.query_map(params![digest, secs(now)], |r| {
            Ok(LocationState {
                address: r.get(0)?,
                day: r.get(1)?,
                slot: r.get(2)?,
                kept_until: r.get(3)?,
            })
        })?;
        records.push(RecordState {
            key: key.try_into().map_err(|_| invalid("a record key"))?,
            digest: digest.try_into().map_err(|_| invalid("a record digest"))?,
            len: u64::try_from(len).map_err(invalid)?,
            parts,
            status,
            locations: locations.collect::<Result<_, _>>()?,
        });
    }
    Ok(records)
}

fn pay_key(object: &[u8; 32]) -> [u8; 32] {
    tagged_hash("licash/checkpoint/payment", &[object])
}

fn shuffled<A>(mut items: Vec<A>) -> Vec<A> {
    for i in (1..items.len()).rev() {
        items.swap(i, (OsRng.next_u64() % (i as u64 + 1)) as usize);
    }
    items
}

fn day_of(now: u64) -> u32 {
    u32::try_from(now / DAY).unwrap_or(u32::MAX)
}

fn secs(now: u64) -> i64 {
    i64::try_from(now).unwrap_or(i64::MAX)
}

impl<T: Transport> Wallet<T> {
    /// What its owner chose of the writes of backups to hubs: none while
    /// never set ([`Wallet::set_hub_backups`]).
    pub fn hub_backups_chosen(&self) -> Result<Option<bool>, Error> {
        self.store.read(|c| {
            if !made(c)? {
                return Ok(None);
            }
            Ok(
                c.query_row("SELECT enabled FROM settings", [], |r| r.get(0))
                    .optional()?,
            )
        })
    }

    /// Whether the wallet writes backups to its hubs: what its owner chose
    /// if they did, else on for a wallet whose file stores its seed and off
    /// for one whose file does not ([`Wallet::create_without_seed`]), which
    /// never wrote any before, so that nothing says its owner agreed to pay.
    pub fn hub_backups(&self) -> Result<bool, Error> {
        match self.hub_backups_chosen()? {
            Some(chosen) => Ok(chosen),
            None => self
                .store
                .read(|c| Ok(c.query_row("SELECT seed IS NOT NULL FROM meta", [], |r| r.get(0))?)),
        }
    }

    /// Turn the writes of backups to hubs on or off, for good: a choice is
    /// kept as it is. Objects written stay where they are until their hubs
    /// forget them.
    pub fn set_hub_backups(&self, on: bool) -> Result<(), Error> {
        self.store.write(|tx| {
            writable(tx)?;
            tx.execute(
                "INSERT INTO settings (one, enabled) VALUES (1, ?1)
                 ON CONFLICT (one) DO UPDATE SET enabled = excluded.enabled",
                [on],
            )?;
            Ok(())
        })
    }

    /// Set the records the wallet backs up: the app's whole current set,
    /// which replaces the last (but for carried entries of a restore its
    /// keys are not in, which stay until their objects expire). Kept in the
    /// wallet's file, bodies too, for the next rounds to write, the body of
    /// a record once at each hub that keeps backups and the status in the
    /// checkpoint: see the module's rules. A change of a record with
    /// `urgent` set is written at once, once for each change. Refused: a
    /// status of more than [`MOST_STATUS`] bytes, a body of more than
    /// [`MOST_RECORD_PARTS`] objects, one key twice. Nothing is changed if
    /// one is.
    pub fn set_backup_records(&self, records: Vec<BackupRecord>) -> Result<(), Error> {
        let mut keys: Vec<&[u8; 32]> = records.iter().map(|r| &r.key).collect();
        keys.sort();
        keys.dedup();
        if keys.len() != records.len() {
            return Err(Error::Invalid("a record set twice".into()));
        }
        for record in &records {
            if record.status.len() > MOST_STATUS {
                return Err(Error::Invalid(format!(
                    "a status of {} bytes, more than the {MOST_STATUS} a record carries",
                    record.status.len()
                )));
            }
            let parts = Checkpoint::parts(&record.body).len();
            if parts > MOST_RECORD_PARTS {
                return Err(Error::Invalid(format!(
                    "a body needs {parts} objects, more than the {MOST_RECORD_PARTS} written"
                )));
            }
        }
        self.store.write(|tx| {
            writable_records(tx)?;
            let mut rev: i64 = tx.query_row(
                "SELECT COALESCE(MAX(urgent_rev), 0) FROM records",
                [],
                |r| r.get(0),
            )?;
            for record in &records {
                let digest = digest_of(&record.body);
                let old: Option<(Vec<u8>, Vec<u8>, i64)> = tx
                    .query_row(
                        "SELECT digest, status, urgent_rev FROM records WHERE key = ?1",
                        [record.key],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let changed = old
                    .as_ref()
                    .is_none_or(|(d, s, _)| d[..] != digest[..] || *s != record.status);
                let urgent_rev = match (record.urgent && changed, old) {
                    (true, _) => {
                        rev += 1;
                        rev
                    }
                    (false, Some((_, _, urgent_rev))) => urgent_rev,
                    (false, None) => 0,
                };
                tx.execute(
                    "INSERT INTO records (key, digest, len, parts, status, body, urgent_rev, carried)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)
                     ON CONFLICT (key) DO UPDATE SET digest = excluded.digest, len = excluded.len,
                        parts = excluded.parts, status = excluded.status, body = excluded.body,
                        urgent_rev = excluded.urgent_rev, carried = 0",
                    params![
                        record.key,
                        digest,
                        record.body.len() as i64,
                        Checkpoint::parts(&record.body).len() as i64,
                        record.status,
                        record.body,
                        urgent_rev
                    ],
                )?;
            }
            let held: Vec<[u8; 32]> = {
                let mut stmt = tx.prepare("SELECT key FROM records WHERE carried = 0")?;
                let rows = stmt.query_map([], |r| r.get(0))?;
                rows.collect::<Result<_, _>>()?
            };
            for key in held {
                if !records.iter().any(|r| r.key == key) {
                    tx.execute("DELETE FROM records WHERE key = ?1", [key])?;
                }
            }
            Ok(())
        })
    }

    fn checkpoint(&self, made_at: u64, logical: bool) -> Result<Checkpoint, Error> {
        self.store
            .read(|c| Checkpoint::of(c, self.network.name(), made_at, logical))
    }

    /// What the wallet would write now, as far as tests ask.
    #[doc(hidden)]
    pub fn backup_view(&self) -> Result<BackupView, Error> {
        let checkpoint = self.checkpoint(0, false)?;
        let bytes = checkpoint.encode()?.len();
        viewed(&checkpoint, bytes)
    }

    fn backup_hubs(&self) -> Result<Vec<Candidate>, Error> {
        let rows: Vec<(i64, String, String)> = self.store.read(|c| {
            let thawed = exports::thawed_sql(c, "h.id")?;
            let mut stmt = c.prepare(&format!(
                "SELECT h.id, r.url, h.info FROM hubs h JOIN reach r ON r.hub = h.id
                 WHERE h.trusted = 1 AND {thawed} ORDER BY r.url"
            ))?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut found = Vec::new();
        for (hub, url, info) in rows {
            let info: Info = serde_json::from_str(&info).map_err(invalid)?;
            if self.agreed_fees(hub, &url, &info).is_err() {
                continue;
            }
            if let Some(terms) = info.backups {
                found.push(Candidate {
                    id: HubId::of(&info.address),
                    address: info.address.to_bytes().to_vec(),
                    url,
                    terms,
                });
            }
        }
        Ok(found)
    }

    /// Write the checkpoint to the hubs that keep backups and are due one,
    /// at `now`, in unix seconds: see the module's rules. One hub failing
    /// does not stop the others. The apps' scheduled rounds use
    /// [`Wallet::backup_turn`], which keeps the hubs apart.
    pub async fn backup_round(&self, now: u64) -> Result<BackupRound, Error> {
        Ok(self.round(now, (Turn::Hub, false)).await?.0)
    }

    /// [`Wallet::backup_round`] without waiting for each hub's time of the
    /// day, for a wallet's owner asking for one: a hub written to today
    /// whose checkpoint did not change is left alone, as at any time.
    pub async fn backup_round_now(&self, now: u64) -> Result<BackupRound, Error> {
        Ok(self.round(now, (Turn::Any, false)).await?.0)
    }

    /// A scheduled round at `now`, in unix seconds, and the audit that goes
    /// with it, at one hub at most: the first where a write was attempted,
    /// or, if none, the first that is asked. The other hubs are not written
    /// to, and wait for a later turn, unless an urgent change of a record is
    /// not yet in a checkpoint there. See the module's rules.
    pub async fn backup_turn(&self, now: u64) -> Result<BackupTurn, Error> {
        let (round, hubs, taken) = self.round(now, (Turn::Hub, true)).await?;
        let mut turn = BackupTurn {
            round,
            audits: Vec::new(),
        };
        let audited = match taken {
            Some(i) => &hubs[i..=i],
            None => &hubs[..],
        };
        for hub in audited {
            let outcome = in_lane(
                Lane::Fresh,
                self.audit_at(&self.backup_keys, hub, now, Turn::Hub),
            )
            .await?;
            let asked = !matches!(outcome, AuditOutcome::NotDue | AuditOutcome::Nothing);
            turn.audits.push((hub.url.clone(), outcome));
            if asked {
                break;
            }
        }
        Ok(turn)
    }

    /// A round: the bodies at every hub before any checkpoint. With
    /// `one_hub`, once a hub has attempted a write (it takes the turn, and
    /// its index is returned) the hubs after it are left alone, as those
    /// before it that did not write, unless an urgent change of a record is
    /// not yet in a checkpoint there. The hubs are returned in the order
    /// they were gone through.
    async fn round(
        &self,
        now: u64,
        (turn, one_hub): (Turn, bool),
    ) -> Result<(BackupRound, Vec<Candidate>, Option<usize>), Error> {
        let mut round = BackupRound::default();
        if !self.hub_backups()? {
            return Ok((round, Vec::new(), None));
        }
        self.prune_backups(now)?;
        let hubs = shuffled(self.backup_hubs()?);
        let mut taken = None;
        let mut early = Vec::new();
        for (i, hub) in hubs.iter().enumerate() {
            if one_hub && taken.is_some() && !self.urgent_at(&hub.id)? {
                early.push(Some(BackupOutcome::NotDue));
                continue;
            }
            let bodies = in_lane(
                Lane::Fresh,
                self.bodies_at(&self.backup_keys, hub, (now, turn), &mut round.warnings),
            )
            .await;
            let (outcome, wrote) = match bodies {
                Ok((None, wrote)) => (None, wrote),
                Ok((Some(outcome), wrote)) => (Some(self.settled(hub, now, Ok(outcome))?), wrote),
                Err(e) => {
                    tracing::info!(url = %hub.url, %e, "a record body not written for now");
                    round
                        .warnings
                        .push(format!("{}: a record body not written: {e}", hub.url));
                    self.note_body_reason(hub, now, Some(&e.to_string()))?;
                    (None, true)
                }
            };
            if wrote && taken.is_none() {
                taken = Some(i);
            }
            early.push(outcome);
        }
        for (i, (hub, early)) in hubs.iter().zip(early).enumerate() {
            let outcome = match early {
                Some(outcome) => outcome,
                None if one_hub && taken.is_some_and(|t| t != i) && !self.urgent_at(&hub.id)? => {
                    BackupOutcome::NotDue
                }
                None => {
                    let written = in_lane(
                        Lane::Fresh,
                        self.backup_at(&self.backup_keys, hub, (now, turn), &mut round.warnings),
                    )
                    .await;
                    self.settled(hub, now, written)?
                }
            };
            if taken.is_none()
                && !matches!(outcome, BackupOutcome::NotDue | BackupOutcome::Skipped(_))
            {
                taken = Some(i);
            }
            round.hubs.push((hub.url.clone(), outcome));
        }
        Ok((round, hubs, taken))
    }

    /// What a round did at `hub`, given what it came to, with the reason it
    /// did not write noted.
    fn settled(
        &self,
        hub: &Candidate,
        now: u64,
        written: Result<BackupOutcome, Error>,
    ) -> Result<BackupOutcome, Error> {
        match written {
            Ok(BackupOutcome::Skipped(why)) => {
                self.note_reason(&hub.id, now, Some(&why))?;
                Ok(BackupOutcome::Skipped(why))
            }
            Ok(outcome) => Ok(outcome),
            Err(e) => {
                tracing::info!(url = %hub.url, %e, "a backup not written for now");
                self.note_reason(&hub.id, now, Some(&e.to_string()))?;
                Ok(BackupOutcome::Failed(e.to_string()))
            }
        }
    }

    /// Why `hub` is passed over, if it is: it asks too much, or the wallet
    /// holds too little there.
    fn passed_over(&self, hub: &Candidate) -> Result<Option<String>, Error> {
        let price = hub.terms.price;
        if price > MOST_PRICE {
            return Ok(Some(format!(
                "it asks {price} an object, more than the {MOST_PRICE} the wallet pays"
            )));
        }
        let held = (self.balance()?.into_iter())
            .find(|b| b.hub == hub.url)
            .map_or(Msat::ZERO, |b| b.available);
        let wanted = price.saturating_mul(BALANCE_PER_PRICE);
        Ok((held < wanted).then(|| {
            format!(
                "the wallet holds {held} there, less than the {wanted} that makes backups worth it"
            )
        }))
    }

    /// The first part of a round at `hub`: the bodies of the records, before
    /// the checkpoints that list where they are. The outcome if the hub is
    /// passed over, none to go on with the checkpoint, and whether a write
    /// was attempted.
    async fn bodies_at(
        &self,
        keys: &Keys,
        hub: &Candidate,
        at: (u64, Turn),
        warnings: &mut Vec<String>,
    ) -> Result<(Option<BackupOutcome>, bool), Error> {
        if let Some(why) = self.passed_over(hub)? {
            return Ok((Some(BackupOutcome::Skipped(why)), false));
        }
        let wrote = self.write_records(keys, hub, at, warnings).await?;
        Ok((None, wrote))
    }

    async fn backup_at(
        &self,
        keys: &Keys,
        hub: &Candidate,
        (now, turn): (u64, Turn),
        warnings: &mut Vec<String>,
    ) -> Result<BackupOutcome, Error> {
        let urgent = self.urgent_at(&hub.id)?;
        let group = match self.pending_fresh(Kind::Checkpoint, &hub.id, now)? {
            Some(group) => group,
            None => {
                if !self.backup_due(keys, hub, now, (turn, urgent))? {
                    return Ok(BackupOutcome::NotDue);
                }
                self.begin_group(keys, hub, now)?
            }
        };
        self.finish_group(keys, hub, group, now, warnings).await
    }

    /// Write the body of each record the hub keeps no copy of, or one that
    /// expires within [`RENEW_WITHIN`], at the hub's time of the day or, for
    /// an urgent change, at once; those begun before first, and no other
    /// the round one was. Whether any group was finished or begun.
    async fn write_records(
        &self,
        keys: &Keys,
        hub: &Candidate,
        (now, turn): (u64, Turn),
        warnings: &mut Vec<String>,
    ) -> Result<bool, Error> {
        let mut finished = false;
        while let Some(group) = self.pending_fresh(Kind::Record, &hub.id, now)? {
            self.finish_group(keys, hub, group, now, warnings).await?;
            finished = true;
        }
        if finished {
            self.note_body_reason(hub, now, None)?;
            return Ok(true);
        }
        if self.body_failed_today(&hub.id, now)? {
            return Ok(false);
        }
        let waiting = turn == Turn::Hub
            && now % DAY < keys.offset("licash/checkpoint/time", &hub.id, day_of(now));
        let mut begun = false;
        for (digest, parts, urgent) in self.bodies_due(&hub.id, now)? {
            if waiting && !urgent {
                continue;
            }
            begun = true;
            self.note_record_hub(hub, 0)?;
            let place = Place {
                kind: Kind::Record,
                hub: hub.id,
                day: day_of(now),
                content: Some(digest),
            };
            let group = self.begin(keys, &place, parts, now)?;
            self.finish_group(keys, hub, group, now, warnings).await?;
        }
        self.note_body_reason(hub, now, None)?;
        Ok(begun)
    }

    /// Whether a body written at `hub` failed today: no other is begun
    /// until tomorrow, so that a hub refusing them is not paid again each
    /// round.
    fn body_failed_today(&self, hub: &HubId, now: u64) -> Result<bool, Error> {
        self.store.read(|c| {
            if !records_made(c)? {
                return Ok(false);
            }
            let at: Option<Option<i64>> = c
                .query_row(
                    "SELECT body_reason_at FROM record_hubs WHERE hub = ?1 AND body_reason IS NOT NULL",
                    [hub.0],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(at.flatten().is_some_and(|at| at / DAY as i64 == i64::from(day_of(now))))
        })
    }

    /// Note why the last write of a body at `hub` failed, or, with none,
    /// that one did not.
    fn note_body_reason(
        &self,
        hub: &Candidate,
        now: u64,
        reason: Option<&str>,
    ) -> Result<(), Error> {
        self.store.write(|tx| {
            let Some(reason) = reason else {
                if records_made(tx)? {
                    tx.execute(
                        "UPDATE record_hubs SET body_reason = NULL, body_reason_at = NULL
                         WHERE hub = ?1",
                        [hub.id.0],
                    )?;
                }
                return Ok(());
            };
            writable_records(tx)?;
            tx.execute(
                "INSERT INTO record_hubs (hub, address, body_reason, body_reason_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (hub) DO UPDATE SET
                    body_reason = excluded.body_reason, body_reason_at = excluded.body_reason_at",
                params![hub.id.0, hub.address, reason, secs(now)],
            )?;
            Ok(())
        })
    }

    /// The bodies the hub needs written: the digest, the parts, and whether
    /// an urgent change of its record is not yet in a checkpoint there. A
    /// carried record's body, which the wallet read, goes where no copy
    /// seen whole is kept, not again to renew it.
    fn bodies_due(&self, hub: &HubId, now: u64) -> Result<Vec<([u8; 32], usize, bool)>, Error> {
        self.store.read(|c| {
            if !records_made(c)? {
                return Ok(Vec::new());
            }
            let done: i64 = c
                .query_row(
                    "SELECT urgent_done FROM record_hubs WHERE hub = ?1",
                    [hub.0],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            let mut stmt = c.prepare(
                "SELECT digest, parts, urgent_rev, carried FROM records
                 WHERE body IS NOT NULL ORDER BY key",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, [u8; 32]>(0)?,
                    r.get::<_, u8>(1)? as usize,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            })?;
            let mut due = Vec::new();
            for row in rows {
                let (digest, parts, rev, carried) = row?;
                let kept: Option<i64> = c.query_row(
                    "SELECT MAX(k) FROM (SELECT MIN(kept_until) AS k FROM record_writes
                     WHERE hub = ?1 AND content = ?2 AND retired = 0 AND unverified = 0
                     GROUP BY day, slot
                     HAVING COUNT(*) = COUNT(done_at) AND COUNT(*) = MAX(parts))",
                    params![hub.0, digest],
                    |r| r.get(0),
                )?;
                let renew = match carried {
                    true => 0,
                    false => RENEW_WITHIN,
                };
                if kept.is_none_or(|k| k - secs(now) < renew) {
                    due.push((digest, parts, rev > done));
                }
            }
            Ok(due)
        })
    }

    /// Record the hub's address (records are listed by it), and that a
    /// checkpoint written there held the urgent changes up to `urgent`.
    fn note_record_hub(&self, hub: &Candidate, urgent: i64) -> Result<(), Error> {
        self.store.write(|tx| {
            writable_records(tx)?;
            tx.execute(
                "INSERT INTO record_hubs (hub, address, urgent_done) VALUES (?1, ?2, ?3)
                 ON CONFLICT (hub) DO UPDATE SET
                    urgent_done = MAX(urgent_done, excluded.urgent_done)",
                params![hub.id.0, hub.address, urgent],
            )?;
            Ok(())
        })
    }

    /// Whether an urgent change of a record is not yet in a checkpoint
    /// written at `hub`.
    fn urgent_at(&self, hub: &HubId) -> Result<bool, Error> {
        self.store.read(|c| {
            if !records_made(c)? {
                return Ok(false);
            }
            Ok(c.query_row(
                "SELECT COALESCE(MAX(urgent_rev), 0) >
                    COALESCE((SELECT urgent_done FROM record_hubs WHERE hub = ?1), 0)
                 FROM records",
                [hub.0],
                |r| r.get(0),
            )?)
        })
    }

    /// The newest urgent change of a record.
    fn urgent_rev(&self) -> Result<i64, Error> {
        self.store.read(|c| {
            if !records_made(c)? {
                return Ok(0);
            }
            Ok(c.query_row(
                "SELECT COALESCE(MAX(urgent_rev), 0) FROM records",
                [],
                |r| r.get(0),
            )?)
        })
    }

    fn prune_backups(&self, now: u64) -> Result<(), Error> {
        self.store.write(|tx| {
            if made(tx)? {
                let forgotten = "(done_at IS NOT NULL AND kept_until <= ?1)
                        OR (retired = 1 AND day < ?2)";
                let any: bool = tx.query_row(
                    &format!("SELECT EXISTS (SELECT 1 FROM writes WHERE {forgotten})"),
                    params![secs(now), day_of(now)],
                    |r| r.get(0),
                )?;
                if any {
                    writable_paid(tx)?;
                    tx.execute(
                        &format!(
                            "INSERT OR IGNORE INTO backup_paid
                             SELECT pay_key FROM writes WHERE {forgotten}"
                        ),
                        params![secs(now), day_of(now)],
                    )?;
                }
                tx.execute(
                    &format!("DELETE FROM writes WHERE {forgotten}"),
                    params![secs(now), day_of(now)],
                )?;
                tx.execute(
                    "DELETE FROM audits WHERE at < ?1",
                    [secs(now) - KEPT_AUDITS],
                )?;
            }
            if records_made(tx)? {
                tx.execute(
                    "DELETE FROM record_writes
                     WHERE (done_at IS NOT NULL AND kept_until <= ?1)
                        OR (retired = 1 AND day < ?2)",
                    params![secs(now), day_of(now)],
                )?;
                tx.execute(
                    "DELETE FROM records WHERE carried = 1 AND NOT EXISTS (
                        SELECT 1 FROM record_writes w WHERE w.content = records.digest
                            AND w.retired = 0 AND w.done_at IS NOT NULL)",
                    [],
                )?;
            }
            Ok(())
        })
    }

    fn note_reason(&self, hub: &HubId, now: u64, reason: Option<&str>) -> Result<(), Error> {
        self.store.write(|tx| {
            if reason.is_none() && !made(tx)? {
                return Ok(());
            }
            writable(tx)?;
            match reason {
                Some(reason) => tx.execute(
                    "INSERT INTO reasons (hub, at, reason) VALUES (?1, ?2, ?3)
                     ON CONFLICT (hub) DO UPDATE SET at = excluded.at, reason = excluded.reason",
                    params![hub.0, secs(now), reason],
                )?,
                None => tx.execute("DELETE FROM reasons WHERE hub = ?1", [hub.0])?,
            };
            Ok(())
        })
    }

    /// The write of `kind` at `hub` begun and not finished, if any: given
    /// up first if begun more than [`STALE`] seconds before `now`.
    fn pending_fresh(&self, kind: Kind, hub: &HubId, now: u64) -> Result<Option<Group>, Error> {
        match self.pending_group(kind, hub)? {
            Some(group) if secs(now) - group.created_at > STALE => {
                self.retire(kind, hub, group.day, group.slot)?;
                Ok(None)
            }
            group => Ok(group),
        }
    }

    /// The write of `kind` at `hub` begun and not finished, if any.
    fn pending_group(&self, kind: Kind, hub: &HubId) -> Result<Option<Group>, Error> {
        let table = kind.table();
        self.store.read(|c| {
            if !kind.made(c)? {
                return Ok(None);
            }
            let at: Option<(u32, u8, i64, Option<[u8; 32]>)> = c
                .query_row(
                    &format!(
                        "SELECT day, slot, MIN(created_at), MAX(content) FROM {table}
                         WHERE hub = ?1 AND retired = 0 AND done_at IS NULL
                         GROUP BY day, slot ORDER BY day, slot LIMIT 1"
                    ),
                    [hub.0],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((day, slot, created_at, content)) = at else {
                return Ok(None);
            };
            let mut stmt = c.prepare(&format!(
                "SELECT object, part, pay_key, body, done_at IS NOT NULL FROM {table}
                 WHERE hub = ?1 AND day = ?2 AND slot = ?3 AND retired = 0 ORDER BY part"
            ))?;
            let rows = stmt.query_map(params![hub.0, day, slot], |r| {
                Ok(Row {
                    object: r.get(0)?,
                    part: r.get(1)?,
                    pay_key: r.get(2)?,
                    body: r.get(3)?,
                    done: r.get(4)?,
                })
            })?;
            Ok(Some(Group {
                kind,
                day,
                slot,
                created_at,
                content,
                rows: rows.collect::<Result<_, _>>()?,
            }))
        })
    }

    fn retire(&self, kind: Kind, hub: &HubId, day: u32, slot: u8) -> Result<(), Error> {
        let table = kind.table();
        self.store.write(|tx| {
            tx.execute(
                &format!(
                    "UPDATE {table} SET retired = 1, body = NULL
                     WHERE hub = ?1 AND day = ?2 AND slot = ?3"
                ),
                params![hub.0, day, slot],
            )?;
            Ok(())
        })
    }

    /// The newest write at `hub` that was kept whole.
    fn last_write(&self, hub: &HubId) -> Result<Option<Last>, Error> {
        self.store.read(|c| {
            if !made(c)? {
                return Ok(None);
            }
            let row: Option<(Vec<u8>, i64, i64, i64)> = c
                .query_row(
                    "SELECT content, MAX(made_at), MIN(kept_until), COUNT(*) FROM writes
                     WHERE hub = ?1 AND retired = 0
                     GROUP BY day, slot
                     HAVING COUNT(*) = COUNT(done_at) AND COUNT(*) = MAX(parts)
                     ORDER BY day DESC, slot DESC LIMIT 1",
                    [hub.0],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            row.map(|(content, made_at, kept_until, parts)| {
                Ok(Last {
                    content: content.try_into().map_err(|_| invalid("a content hash"))?,
                    made_at,
                    kept_until,
                    parts: usize::try_from(parts).unwrap_or(0),
                })
            })
            .transpose()
        })
    }

    fn last_audit(&self, hub: &HubId) -> Result<Option<HubAudit>, Error> {
        self.store.read(|c| {
            if !made(c)? {
                return Ok(None);
            }
            Ok(c.query_row(
                "SELECT at, ok, reason FROM audits WHERE hub = ?1 ORDER BY at DESC, id DESC LIMIT 1",
                [hub.0],
                |r| {
                    Ok(HubAudit {
                        at: r.get(0)?,
                        ok: r.get(1)?,
                        reason: r.get(2)?,
                    })
                },
            )
            .optional()?)
        })
    }

    fn backup_due(
        &self,
        keys: &Keys,
        hub: &Candidate,
        now: u64,
        (turn, urgent): (Turn, bool),
    ) -> Result<bool, Error> {
        let day = day_of(now);
        let last = self.last_write(&hub.id)?;
        let mut content = None;
        let urgent = urgent && {
            let digest = self.checkpoint(now, true)?.digest()?;
            content = Some(digest);
            last.as_ref().is_none_or(|l| l.content != digest)
        };
        if turn == Turn::Hub
            && !urgent
            && now % DAY < keys.offset("licash/checkpoint/time", &hub.id, day)
        {
            return Ok(false);
        }
        let written_today: bool = self.store.read(|c| {
            if !made(c)? {
                return Ok(false);
            }
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM writes WHERE hub = ?1 AND day = ?2)",
                params![hub.id.0, day],
                |r| r.get(0),
            )?)
        })?;
        let failed = self
            .last_audit(&hub.id)?
            .is_some_and(|a| !a.ok && last.as_ref().is_none_or(|l| l.made_at < a.at));
        if failed {
            return Ok(true);
        }
        let Some(last) = last else {
            return Ok(!written_today || urgent);
        };
        let content = match content {
            Some(content) => content,
            None => self.checkpoint(now, true)?.digest()?,
        };
        if last.content != content && (!written_today || urgent) {
            return Ok(true);
        }
        Ok(last.kept_until - secs(now) < RENEW_WITHIN)
    }

    /// Record a write of the parts the checkpoint needs now, before any is
    /// paid, in the next free slot of today.
    fn begin_group(&self, keys: &Keys, hub: &Candidate, now: u64) -> Result<Group, Error> {
        let bytes = self.checkpoint(now, false)?.encode()?;
        let place = Place {
            kind: Kind::Checkpoint,
            hub: hub.id,
            day: day_of(now),
            content: None,
        };
        self.begin(keys, &place, Checkpoint::parts(&bytes).len(), now)
    }

    /// Record a write of `parts` objects at `place`, in the next free slot,
    /// and give it back.
    fn begin(&self, keys: &Keys, place: &Place, parts: usize, now: u64) -> Result<Group, Error> {
        self.grow_group(keys, place, None, parts, now)?;
        self.pending_group(place.kind, &place.hub)?
            .ok_or_else(|| Error::Invalid("a write just recorded is not found".into()))
    }

    /// Record the parts of the write at `slot` (a new one if none) at
    /// `place` up to `parts`.
    fn grow_group(
        &self,
        keys: &Keys,
        place: &Place,
        slot: Option<u8>,
        parts: usize,
        now: u64,
    ) -> Result<(), Error> {
        let Place {
            kind,
            hub,
            day,
            content,
        } = place;
        let table = kind.table();
        let most = kind.most_parts();
        if parts > most {
            return Err(Error::Invalid(match kind {
                Kind::Checkpoint => {
                    format!("the checkpoint needs {parts} objects, more than the {most} written")
                }
                Kind::Record => {
                    format!("a record needs {parts} objects, more than the {most} written")
                }
            }));
        }
        self.store.write(|tx| {
            kind.writable(tx)?;
            let slot = match slot {
                Some(slot) => slot,
                None => {
                    let next: i64 = tx.query_row(
                        &format!(
                            "SELECT COALESCE(MAX(slot) + 1, 0) FROM {table}
                             WHERE hub = ?1 AND day = ?2"
                        ),
                        params![hub.0, day],
                        |r| r.get(0),
                    )?;
                    u8::try_from(next)
                        .map_err(|_| Error::Invalid("no slot left at this hub today".into()))?
                }
            };
            for part in 0..parts as u8 {
                let object = kind.id(keys, hub, *day, slot, part);
                tx.execute(
                    &format!(
                        "INSERT INTO {table}
                            (object, hub, day, slot, part, parts, pay_key, created_at, content)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT DO NOTHING"
                    ),
                    params![
                        object,
                        hub.0,
                        day,
                        slot,
                        part,
                        parts as i64,
                        pay_key(&object),
                        secs(now),
                        content
                    ],
                )?;
            }
            tx.execute(
                &format!("UPDATE {table} SET parts = ?4 WHERE hub = ?1 AND day = ?2 AND slot = ?3"),
                params![hub.0, day, slot, parts as i64],
            )?;
            Ok(())
        })
    }

    /// The payment for the object `object` made, or found made: its id.
    async fn pay_object(&self, url: &str, price: Msat, row: &Row) -> Result<String, Error> {
        match self.sent_by_key(&row.pay_key)? {
            Some(sent) => match sent.state {
                crate::State::Done => Ok(sent.id),
                crate::State::Abandoned(reason) => Err(Error::Abandoned {
                    id: sent.id,
                    reason,
                }),
                _ => Ok(self.finish_send(&sent.id).await?.id),
            },
            None => Ok(self.pay_hub(url, price, row.pay_key).await?.id),
        }
    }

    async fn finish_group(
        &self,
        keys: &Keys,
        hub: &Candidate,
        mut group: Group,
        now: u64,
        warnings: &mut Vec<String>,
    ) -> Result<BackupOutcome, Error> {
        let url = &hub.url;
        let kind = group.kind;
        for _ in 0..SLOT_TRIES {
            match self.seal_group(keys, hub, &mut group, now).await {
                Ok(()) => {}
                Err(e @ Error::Abandoned { .. }) => {
                    self.retire(kind, &hub.id, group.day, group.slot)?;
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
            match self.post_group(hub, &group, now).await {
                Ok(kept_until) => {
                    self.note_reason(&hub.id, now, None)?;
                    return Ok(BackupOutcome::Wrote {
                        parts: group.rows.len(),
                        kept_until,
                    });
                }
                Err(Error::Refused { problem, .. }) if problem.code == Code::Taken => {
                    warnings.push(format!(
                        "{url}: another device writes backups with this seed"
                    ));
                    self.retire(kind, &hub.id, group.day, group.slot)?;
                    let parts = match kind {
                        Kind::Checkpoint => {
                            Checkpoint::parts(&self.checkpoint(now, false)?.encode()?).len()
                        }
                        Kind::Record => group.rows.len(),
                    };
                    let place = Place {
                        kind,
                        hub: hub.id,
                        day: day_of(now),
                        content: group.content,
                    };
                    group = self.begin(keys, &place, parts, now)?;
                }
                Err(Error::Refused { problem, .. })
                    if matches!(problem.code, Code::Unpaid | Code::Invalid) =>
                {
                    self.retire(kind, &hub.id, group.day, group.slot)?;
                    return Err(Error::Refused {
                        hub: url.clone(),
                        problem,
                    });
                }
                Err(e) => return Err(e),
            }
        }
        Err(Error::Invalid(format!(
            "{url}: every slot tried today holds another object"
        )))
    }

    /// Pay for every object of `group`, then seal the checkpoint into them,
    /// built after the payments: more objects are recorded and paid if it
    /// grew past them.
    async fn seal_group(
        &self,
        keys: &Keys,
        hub: &Candidate,
        group: &mut Group,
        now: u64,
    ) -> Result<(), Error> {
        let kind = group.kind;
        for _ in 0..=kind.most_parts() {
            if group.rows.iter().all(|r| r.body.is_some() || r.done) {
                return Ok(());
            }
            for row in &group.rows {
                in_lane(Lane::Fresh, self.pay_object(&hub.url, hub.terms.price, row)).await?;
            }
            let urgent = match kind {
                Kind::Checkpoint => self.urgent_rev()?,
                Kind::Record => 0,
            };
            let (bytes, digest) = self.payload(group, now)?;
            let chunks = Checkpoint::parts(&bytes);
            if chunks.len() > group.rows.len() {
                let place = Place {
                    kind,
                    hub: hub.id,
                    day: group.day,
                    content: group.content,
                };
                self.grow_group(keys, &place, Some(group.slot), chunks.len(), now)?;
                *group = self
                    .pending_group(kind, &hub.id)?
                    .ok_or_else(|| Error::Invalid("a write just recorded is not found".into()))?;
                continue;
            }
            let count = group.rows.len() as u8;
            let mut sealed = Vec::new();
            for row in &group.rows {
                let chunk = chunks.get(usize::from(row.part)).copied().unwrap_or(&[]);
                let body = seal(keys, &row.object, now, row.part, count, chunk)?;
                sealed.push((row.object, body));
            }
            let table = kind.table();
            self.store.write(|tx| {
                for (object, body) in &sealed {
                    tx.execute(
                        &format!(
                            "UPDATE {table}
                             SET body = ?2, sealed = ?3, content = ?4, made_at = ?5
                             WHERE object = ?1"
                        ),
                        params![
                            object,
                            body,
                            tagged_hash("licash/checkpoint/sealed", &[body]),
                            digest,
                            secs(now)
                        ],
                    )?;
                }
                Ok(())
            })?;
            for (row, (_, body)) in group.rows.iter_mut().zip(sealed) {
                row.body = Some(body);
            }
            if urgent > 0 {
                self.note_record_hub(hub, urgent)?;
            }
        }
        Err(Error::Invalid("a checkpoint that keeps growing".into()))
    }

    /// The bytes a write of `group` seals, built now, and the hash of what
    /// they stand for: a checkpoint as it is after the payments, a record's
    /// body as the app gave it.
    fn payload(&self, group: &Group, now: u64) -> Result<(Vec<u8>, [u8; 32]), Error> {
        match group.kind {
            Kind::Checkpoint => {
                let digest = self.checkpoint(now, true)?.digest()?;
                Ok((self.checkpoint(now, false)?.encode()?, digest))
            }
            Kind::Record => {
                let digest = group
                    .content
                    .ok_or_else(|| Error::Invalid("a record's write without its digest".into()))?;
                let body: Option<Vec<u8>> = self.store.read(|c| {
                    Ok(c.query_row(
                        "SELECT body FROM records WHERE digest = ?1 AND body IS NOT NULL",
                        [digest],
                        |r| r.get(0),
                    )
                    .optional()?)
                })?;
                let body = body.ok_or_else(|| {
                    Error::Invalid("a record given up before its body was written".into())
                })?;
                Ok((body, digest))
            }
        }
    }

    /// Post the objects of `group` the hub does not keep yet: the least
    /// time they are kept until.
    async fn post_group(&self, hub: &Candidate, group: &Group, now: u64) -> Result<i64, Error> {
        let table = group.kind.table();
        let mut least = i64::MAX;
        for row in &group.rows {
            if row.done {
                continue;
            }
            let body = row
                .body
                .clone()
                .ok_or_else(|| Error::Invalid("an object of a write has no body to post".into()))?;
            let sent = (self.sent_by_key(&row.pay_key)?)
                .ok_or_else(|| Error::Invalid("an object written without its payment".into()))?;
            let put = Put {
                payment: backups::Payment::Spend(self.payment_release(&sent.id)?),
                object: Hex(body),
            };
            let path = backups::path(&row.object);
            let kept: Kept = in_lane(Lane::Fresh, self.post(&hub.url, &path, &put)).await?;
            self.store.write(|tx| {
                tx.execute(
                    &format!(
                        "UPDATE {table} SET kept_until = ?2, done_at = ?3, body = NULL
                         WHERE object = ?1"
                    ),
                    params![row.object, kept.kept_until, secs(now)],
                )?;
                Ok(())
            })?;
            least = least.min(kept.kept_until);
        }
        let kept_until = self.store.read(|c| {
            Ok(c.query_row(
                &format!(
                    "SELECT MIN(kept_until) FROM {table}
                     WHERE hub = ?1 AND day = ?2 AND slot = ?3 AND retired = 0"
                ),
                params![hub.id.0, group.day, group.slot],
                |r| r.get::<_, Option<i64>>(0),
            )?)
        })?;
        Ok(kept_until.unwrap_or(least))
    }

    /// Read back an object at each hub whose turn has come today, one
    /// audited a day: at `now`. A missing or altered one fails the audit,
    /// which the next [`Wallet::backup_round`] answers by writing again. The
    /// apps' scheduled audits are those of [`Wallet::backup_turn`], at one
    /// hub at most.
    pub async fn backup_audit(&self, now: u64) -> Result<Vec<(String, AuditOutcome)>, Error> {
        self.audit(now, Turn::Hub).await
    }

    /// [`Wallet::backup_audit`] without waiting for each hub's time of the
    /// day: a hub audited today is left alone, as at any time.
    pub async fn backup_audit_now(&self, now: u64) -> Result<Vec<(String, AuditOutcome)>, Error> {
        self.audit(now, Turn::Any).await
    }

    async fn audit(&self, now: u64, turn: Turn) -> Result<Vec<(String, AuditOutcome)>, Error> {
        let mut audited = Vec::new();
        if !self.hub_backups()? {
            return Ok(audited);
        }
        for hub in shuffled(self.backup_hubs()?) {
            let outcome = in_lane(
                Lane::Fresh,
                self.audit_at(&self.backup_keys, &hub, now, turn),
            )
            .await?;
            audited.push((hub.url, outcome));
        }
        Ok(audited)
    }

    async fn audit_at(
        &self,
        keys: &Keys,
        hub: &Candidate,
        now: u64,
        turn: Turn,
    ) -> Result<AuditOutcome, Error> {
        let day = day_of(now);
        if turn == Turn::Hub && now % DAY < keys.offset("licash/checkpoint/audit", &hub.id, day) {
            return Ok(AuditOutcome::NotDue);
        }
        let today =
            (self.last_audit(&hub.id)?).is_some_and(|a| a.at >= i64::from(day) * DAY as i64);
        if today {
            return Ok(AuditOutcome::NotDue);
        }
        let kept: Vec<([u8; 32], Vec<u8>)> = self.store.read(|c| {
            if !made(c)? {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare(
                "SELECT object, sealed FROM writes
                 WHERE hub = ?1 AND retired = 0 AND done_at IS NOT NULL AND kept_until > ?2
                    AND sealed IS NOT NULL",
            )?;
            let rows =
                stmt.query_map(params![hub.id.0, secs(now)], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let Some((object, sealed)) = shuffled(kept).into_iter().next() else {
            return Ok(AuditOutcome::Nothing);
        };
        let read: Result<Stored, Error> = self.get(&hub.url, &backups::path(&object)).await;
        let failure = match read {
            Ok(stored) => {
                let same = tagged_hash("licash/checkpoint/sealed", &[&stored.object.0])
                    == sealed[..]
                    && stored.object.0.len() == OBJECT;
                match same {
                    true => None,
                    false => Some("an object kept is not the one written".to_owned()),
                }
            }
            Err(Error::Refused { problem, .. }) if problem.code == Code::UnknownObject => {
                Some("an object not forgotten yet is gone".to_owned())
            }
            Err(e) => return Ok(AuditOutcome::Unreachable(e.to_string())),
        };
        self.store.write(|tx| {
            writable(tx)?;
            tx.execute(
                "INSERT INTO audits (hub, at, ok, reason) VALUES (?1, ?2, ?3, ?4)",
                params![hub.id.0, secs(now), failure.is_none(), failure],
            )?;
            if failure.is_some() {
                tx.execute(
                    "UPDATE writes SET retired = 1, body = NULL
                     WHERE hub = ?1 AND (day, slot) = (SELECT day, slot FROM writes WHERE object = ?2)",
                    params![hub.id.0, object],
                )?;
            }
            Ok(())
        })?;
        Ok(match failure {
            None => AuditOutcome::Passed,
            Some(why) => AuditOutcome::Failed(why),
        })
    }

    /// Where the backups at each hub the wallet trusts stand.
    pub fn backup_status(&self) -> Result<Vec<HubBackup>, Error> {
        let hubs: Vec<(String, String)> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT r.url, h.info FROM hubs h JOIN reach r ON r.hub = h.id
                 WHERE h.trusted = 1 ORDER BY r.url",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        hubs.into_iter()
            .map(|(url, info)| {
                let info: Info = serde_json::from_str(&info).map_err(invalid)?;
                let id = HubId::of(&info.address);
                let last = self.last_write(&id)?;
                let reason = self.store.read(|c| {
                    if !made(c)? {
                        return Ok(None);
                    }
                    Ok(
                        c.query_row("SELECT reason FROM reasons WHERE hub = ?1", [id.0], |r| {
                            r.get(0)
                        })
                        .optional()?,
                    )
                })?;
                let body_reason = self.store.read(|c| {
                    if !records_made(c)? {
                        return Ok(None);
                    }
                    let found: Option<Option<String>> = c
                        .query_row(
                            "SELECT body_reason FROM record_hubs WHERE hub = ?1",
                            [id.0],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(found.flatten())
                })?;
                Ok(HubBackup {
                    hub: url,
                    terms: info.backups,
                    last_write: last.as_ref().map(|l| l.made_at),
                    kept_until: last.as_ref().map(|l| l.kept_until),
                    parts: last.as_ref().map_or(0, |l| l.parts),
                    last_audit: self.last_audit(&id)?,
                    reason,
                    body_reason,
                })
            })
            .collect()
    }
}

fn writable(tx: &Connection) -> Result<(), Error> {
    match licash_store::component_version(tx, COMPONENT).map_err(stored)? {
        Some(VERSION) => Ok(()),
        Some(_) => Err(Error::Invalid(
            "backups, the wallet's file keeping them as a later version does".into(),
        )),
        None => licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(notes: usize) -> Checkpoint {
        Checkpoint {
            network: "regtest".into(),
            made_at: 1_700_000_000,
            hubs: vec![HubState {
                urls: vec!["https://hub.example".into()],
                address: vec![7; 99],
                trusted: true,
                inbox_after: Some(12),
                deposit_next: None,
            }],
            keysets: vec![KeysetState {
                hub: 0,
                bytes: vec![3; 500],
            }],
            notes: (0..notes)
                .map(|i| NoteState {
                    keyset: 0,
                    id: vec![i as u8; 64],
                    amount: 1000 + i as u64,
                    blinding: vec![1; 32],
                    issuance: vec![2; 100],
                    proposal: vec![4; 32],
                    ephemeral: vec![5; 33],
                    branch: (i % 2) as u8,
                    position: i as u32,
                    known_to_hub: i % 3 == 0,
                    owner: (i % 4 == 0).then_some(i as u32),
                    claim: (i % 5 == 0).then_some([i as u8; 32]),
                })
                .collect(),
            owners_next: 9,
            codes: vec![(1, "shop".into())],
            records: vec![RecordState {
                key: [6; 32],
                digest: [7; 32],
                len: 100_000,
                parts: 4,
                status: b"open".to_vec(),
                locations: vec![LocationState {
                    address: vec![7; 99],
                    day: 20_000,
                    slot: 1,
                    kept_until: 1_800_000_000,
                }],
            }],
        }
    }

    /// A checkpoint as the first format wrote it: no claims, no records, and
    /// a list of seven declared for the eight things it holds.
    fn version_one(c: &Checkpoint) -> Vec<u8> {
        let mut e = Encoder::new(Vec::new());
        e.array(7)
            .unwrap()
            .u64(1)
            .unwrap()
            .str(&c.network)
            .unwrap()
            .u64(c.made_at)
            .unwrap();
        e.array(c.hubs.len() as u64).unwrap();
        for hub in &c.hubs {
            e.array(5).unwrap().array(hub.urls.len() as u64).unwrap();
            for url in &hub.urls {
                e.str(url).unwrap();
            }
            e.bytes(&hub.address).unwrap().bool(hub.trusted).unwrap();
            opt(&mut e, hub.inbox_after).unwrap();
            opt(&mut e, hub.deposit_next).unwrap();
        }
        e.array(c.keysets.len() as u64).unwrap();
        for keyset in &c.keysets {
            e.array(2)
                .unwrap()
                .u32(keyset.hub)
                .unwrap()
                .bytes(&keyset.bytes)
                .unwrap();
        }
        e.array(c.notes.len() as u64).unwrap();
        for note in &c.notes {
            e.array(11)
                .unwrap()
                .u32(note.keyset)
                .unwrap()
                .bytes(&note.id)
                .unwrap()
                .u64(note.amount)
                .unwrap()
                .bytes(&note.blinding)
                .unwrap()
                .bytes(&note.issuance)
                .unwrap()
                .bytes(&note.proposal)
                .unwrap()
                .bytes(&note.ephemeral)
                .unwrap()
                .u8(note.branch)
                .unwrap()
                .u32(note.position)
                .unwrap()
                .bool(note.known_to_hub)
                .unwrap();
            opt(&mut e, note.owner.map(u64::from)).unwrap();
        }
        e.u32(c.owners_next).unwrap();
        e.array(c.codes.len() as u64).unwrap();
        for (index, label) in &c.codes {
            e.array(2).unwrap().u32(*index).unwrap().str(label).unwrap();
        }
        e.into_writer()
    }

    #[test]
    fn a_checkpoint_of_the_first_format_decodes_with_no_claims_and_no_records() {
        let mut checkpoint = sample(12);
        let bytes = version_one(&checkpoint);
        checkpoint.records.clear();
        for note in &mut checkpoint.notes {
            note.claim = None;
        }
        assert_eq!(Checkpoint::decode(&bytes).unwrap(), checkpoint);
        assert!(Checkpoint::decode(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn a_record_of_a_size_not_written_does_not_decode() {
        for mutate in [
            (|r: &mut RecordState| r.parts = 0) as fn(&mut RecordState),
            |r| r.parts = (MOST_RECORD_PARTS + 1) as u8,
            |r| r.status = vec![0; MOST_STATUS + 1],
        ] {
            let mut checkpoint = sample(1);
            mutate(&mut checkpoint.records[0]);
            assert!(Checkpoint::decode(&checkpoint.encode().unwrap()).is_err());
        }
    }

    #[test]
    fn the_digest_follows_a_status_and_a_location() {
        let a = sample(2);
        let mut status = a.clone();
        status.records[0].status = b"closed".to_vec();
        let mut moved = a.clone();
        moved.records[0].locations[0].slot = 2;
        let mut claimed = a.clone();
        claimed.notes[1].claim = Some([9; 32]);
        for other in [status, moved, claimed] {
            assert_ne!(a.digest().unwrap(), other.digest().unwrap());
        }
    }

    #[test]
    fn a_records_ids_are_of_a_domain_of_their_own() {
        let keys = keys();
        let hub = HubId([1; 16]);
        assert_ne!(keys.object(&hub, 5, 0, 0), keys.record(&hub, 5, 0, 0));
        assert_ne!(keys.record(&hub, 5, 0, 0), keys.record(&hub, 5, 1, 0));
        assert_ne!(keys.record(&hub, 5, 0, 0), keys.record(&hub, 5, 0, 1));
    }

    fn keys() -> Keys {
        Keys::new(&[1; 32], "regtest")
    }

    #[test]
    fn a_checkpoint_decodes_to_what_was_encoded_and_nothing_else() {
        let checkpoint = sample(40);
        let bytes = checkpoint.encode().unwrap();
        assert_eq!(Checkpoint::decode(&bytes).unwrap(), checkpoint);
        assert!(Checkpoint::decode(&bytes[..bytes.len() - 1]).is_err());
        let mut more = bytes.clone();
        more.push(0);
        assert!(Checkpoint::decode(&more).is_err());
        let mut later = checkpoint.clone();
        later.notes[0].keyset = 5;
        assert!(Checkpoint::decode(&later.encode().unwrap()).is_err());
    }

    #[test]
    fn the_digest_ignores_when_it_was_made_and_nothing_else() {
        let a = sample(3);
        let mut later = a.clone();
        later.made_at += 1;
        assert_eq!(a.digest().unwrap(), later.digest().unwrap());
        later.owners_next += 1;
        assert_ne!(a.digest().unwrap(), later.digest().unwrap());
    }

    #[test]
    fn parts_seal_to_one_size_and_reassemble_in_any_order() {
        let bytes: Vec<u8> = (0..CHUNK * 2 + 17).map(|i| (i % 251) as u8).collect();
        let chunks = Checkpoint::parts(&bytes);
        assert_eq!(chunks.len(), 3);
        let hub = HubId([9; 16]);
        let keys = keys();
        let mut opened = Vec::new();
        for (part, chunk) in chunks.iter().enumerate().rev() {
            let id = keys.object(&hub, 20_000, 0, part as u8);
            let object = seal(&keys, &id, 77, part as u8, 3, chunk).unwrap();
            assert_eq!(object.len(), OBJECT);
            opened.push(open(&keys, &id, &object).unwrap());
        }
        let joined: Vec<u8> = {
            opened.sort_by_key(|p| p.part);
            opened.iter().flat_map(|p| p.chunk.clone()).collect()
        };
        assert_eq!(joined, bytes);
        let small = seal(&keys, &[1; 32], 1, 0, 1, &[]).unwrap();
        assert_eq!(small.len(), OBJECT);
        assert_eq!(open(&keys, &[1; 32], &small).unwrap().chunk.len(), 0);
    }

    #[test]
    fn an_object_opens_only_at_its_id_under_its_keys_and_unaltered() {
        let keys = keys();
        let object = seal(&keys, &[1; 32], 5, 0, 1, b"notes").unwrap();
        assert_eq!(open(&keys, &[1; 32], &object).unwrap().chunk, b"notes");
        assert!(open(&keys, &[2; 32], &object).is_err(), "another id");
        assert!(open(&Keys::new(&[2; 32], "regtest"), &[1; 32], &object).is_err());
        assert!(open(&Keys::new(&[1; 32], "bitcoin"), &[1; 32], &object).is_err());
        let mut altered = object.clone();
        altered[100] ^= 1;
        assert!(open(&keys, &[1; 32], &altered).is_err());
        assert!(open(&keys, &[1; 32], &object[1..]).is_err());
        let again = seal(&keys, &[1; 32], 5, 0, 1, b"notes").unwrap();
        assert_ne!(object, again, "a nonce each time");
    }

    #[test]
    fn ids_differ_by_hub_day_slot_and_part_and_times_by_hub() {
        let keys = keys();
        let (a, b) = (HubId([1; 16]), HubId([2; 16]));
        let ids = [
            keys.object(&a, 5, 0, 0),
            keys.object(&b, 5, 0, 0),
            keys.object(&a, 6, 0, 0),
            keys.object(&a, 5, 1, 0),
            keys.object(&a, 5, 0, 1),
        ];
        for (i, x) in ids.iter().enumerate() {
            for y in &ids[i + 1..] {
                assert_ne!(x, y);
            }
        }
        let times: Vec<u64> = (0..20)
            .map(|h| keys.offset("licash/checkpoint/time", &HubId([h; 16]), 5))
            .collect();
        assert!(times.iter().all(|t| *t < DAY));
        assert!(times.windows(2).any(|w| w[0] != w[1]));
        assert_ne!(
            keys.offset("licash/checkpoint/time", &a, 5),
            keys.offset("licash/checkpoint/audit", &a, 5)
        );
    }

    #[test]
    fn the_parts_of_one_write_must_fit() {
        let part = |made_at, part, parts| Opened {
            made_at,
            part,
            parts,
            chunk: Vec::new(),
        };
        assert!(reassemble(vec![]).is_err());
        assert!(reassemble(vec![part(1, 0, 2)]).is_err());
        assert!(reassemble(vec![part(1, 0, 2), part(2, 1, 2)]).is_err());
        assert!(reassemble(vec![part(1, 0, 2), part(1, 0, 2)]).is_err());
    }
}
