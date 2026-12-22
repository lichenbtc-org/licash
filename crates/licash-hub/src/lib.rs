//! The Licash hub engine: a hub's operations over its durable ledger.
//!
//! A hub holds one secret, a 32-byte seed in a file of its own, and derives
//! from it its value keyset ([`IssuerKeys::from_seed`]), the unlock of each
//! grant it offers, its own address, the key it announces itself under on
//! Nostr ([`Hub::nostr_secret`]) and those it claims deposits on Bitcoin
//! with ([`Hub::deposit_secret`]). The database holds no secret: what the
//! hub offered, which identities it retired, which outputs it issued, what
//! it earned and what it answered. Every operation commits one transaction
//! before it replies.
//!
//! Notes are value notes (`docs/value-notes.md`): their amounts are hidden
//! from the hub, which checks a spend's witness ([`SpendWitness`]) before it
//! grants, records or locks anything, and retires its inputs by their
//! identity `P ‖ Q`. A branch of a spend or a lock owes the hub a flat
//! public fee ([`Policy`]), which the hub counts: its income is a counter,
//! not notes.
//!
//! Timed locks ([`Hub::lock`]) pay on a preimage or refund once expired,
//! as the hub's scan of Bitcoin decides ([`Hub::observe`]).
//!
//! Against a holder's recovery claim, the ledger yields its evidence
//! ([`Hub::evidence`]): the spends that retired the claimed notes and the
//! branch each claimed lock was not settled on.
//!
//! [`Ledger`] reads the database beside a running hub, for monitoring.

mod citable;
mod claims;
mod evidence;
pub mod generation;
mod locks;
mod minted;
mod notices;
mod records;
mod store;
mod txlocks;

use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    path::Path,
    sync::{atomic::AtomicBool, Arc, Mutex, OnceLock, PoisonError},
    time::Instant,
};

use licash::{
    address::{Address, OwnerKeys},
    amount::Msat,
    authorization::{Grant, PreparedGrant, SignedProposal, Unlock},
    chain::Checkpoint,
    claim::Branch,
    crypto::{scalar_from_hash, schnorr_sign, tagged_hash, ScalarBytes, Signature},
    note::{IssuerKeys, Keyset, Message},
    spend::{Output, Proposal, ProposalId, SpendWitness, LEGACY_MAX_OUTPUTS, MAX_OUTPUTS},
};
use licash_api::Code;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Savepoint};
use serde::{Deserialize, Serialize};
use store::{now, setup_io, Store};

pub use citable::MAX_EVIDENCE_BYTES;
pub use evidence::Found;
pub use licash::value::{own_lock_context, OWN_LOCK_PURPOSE};
pub use locks::{Lock, Settled, Timing};
pub use minted::Minted;
pub use records::{LockRecord, Movement, MovementKind, Totals};
pub use store::{released_payment, ReleasedPayment};
pub use txlocks::Decision;

/// The most grants a hub process makes for one note: a payer abandoning a
/// spend and trying again needs a few; anyone holding a note could
/// otherwise have it offered endlessly, each grant a row kept. Counted
/// whether the note is spent or not, a release included, as an offer its
/// owner did not sign is answered as if it were not. As many again of
/// offers its owner signed ([`Hub::offer_held`]), which no one else knowing
/// the note, its payer say, can use up.
pub const MAX_OFFERS: u8 = 8;

/// How long, in seconds, a grant left unreleased is kept: a day. Then it
/// is deleted with its proposal, unless a double spend of it was refused,
/// and its payer releasing it after is refused as an unknown offer, to
/// offer the spend again: no row is kept for good of a spend never made.
pub const UNRELEASED_FOR: i64 = 24 * 3600;

/// How often at most offers delete the grants left unreleased too long.
const FORGET_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

/// Why the hub did not serve a request, or could not.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The request is valid but the hub will not serve it.
    #[error("refused: {0}")]
    Refused(#[from] Refusal),
    /// The request does not verify.
    #[error("invalid: {0}")]
    Invalid(#[from] licash::Error),
    /// The hub's files are missing, exist already or do not match.
    #[error("setup: {0}")]
    Setup(String),
    /// The database changed under the running hub, which serves nothing
    /// more. Restart it once the database is the one it should be.
    #[error("halted: the hub database changed under it")]
    Halted,
    #[error("storage: {0}")]
    Storage(#[source] StorageError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// A database error, opaque so that the storage engine stays private.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct StorageError(rusqlite::Error);

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Storage(StorageError(e))
    }
}

/// Why the hub will not serve a valid request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    #[error("unknown keyset")]
    UnknownKeyset,
    #[error("a timed spend is served as a lock")]
    Timed,
    #[error("not a plainly authorized timed lock")]
    NotALock,
    #[error("a transaction lock is not served here: only a hash or a point lock is")]
    TxLock,
    /// The hub's contracts do not all read transaction locks yet
    /// ([`Reads::tx_lock_bytes`]).
    #[error(
        "the hub's contracts read no transaction lock yet: not every one is of graph 20 or later"
    )]
    TxLockClosed,
    /// The hub's contracts do not all read point locks yet
    /// ([`Reads::point_locks`]).
    #[error("the hub's contracts read no point lock yet: not every one is of graph 21 or later")]
    PointLockClosed,
    /// The hub quotes no graph that reads signature locks
    /// ([`Reads::signature_locks`]).
    #[error("the hub reads no signature lock: it quotes no graph 22 or later")]
    SignatureLockClosed,
    #[error("not the signature the lock's terms require of this proposal")]
    Signature,
    /// A lock notice that does not verify ([`Hub::post_notice`]).
    #[error("lock notice: {0}")]
    Notice(&'static str),
    /// The lock has another notice already ([`Hub::post_notice`]).
    #[error("the lock has another notice")]
    NoticeTaken,
    #[error("transaction lock: {0}")]
    TxTransaction(&'static str),
    #[error("checkpoint: {0}")]
    Checkpoint(&'static str),
    #[error("lock timing: {0}")]
    Timing(&'static str),
    #[error("the hub's view of Bitcoin is behind")]
    Unsynced,
    #[error("the hub follows no chain yet: add a checkpoint")]
    NoChain,
    #[error("block: {0}")]
    Block(&'static str),
    #[error("unknown lock")]
    UnknownLock,
    #[error("not the preimage of the lock's hash, nor the scalar of its point")]
    Preimage,
    #[error("the lock was settled the other way")]
    Settled,
    #[error("the hub admitted this lock: it is no longer voidable")]
    Admitted,
    #[error("the lock expired: it is refunded")]
    LockExpired,
    #[error("the lock has not expired at depth")]
    Unexpired,
    #[error("the lock was activated in time: it pays")]
    Activated,
    #[error("an own lock under this hash exists")]
    Exists,
    #[error("a note offered in too many spends not released: release or wait for a restart")]
    Offered,
    #[error("an input is already spent")]
    Spent,
    #[error("an output is already issued")]
    Reissued,
    /// The spend paid for another of the hub's services already
    /// ([`Hub::release_for`]).
    #[error("the spend paid for another of the hub's services")]
    AlreadyPaid,
    /// More than a contract's statement reads of one spend: the hub could
    /// never cite it against a claim of its notes ([`MAX_EVIDENCE_BYTES`]).
    #[error(
        "a spend larger than a dispute can cite: at most {} notes and {} bytes",
        licash::spend::MAX_INPUTS,
        MAX_EVIDENCE_BYTES
    )]
    TooLarge,
    /// A branch of more outputs than the hub accepts now
    /// ([`Hub::max_outputs`]).
    #[error("a branch of more than {most} outputs: the hub accepts no more")]
    Outputs { most: usize },
    #[error("fee {paid} below {due}")]
    Fee { due: Msat, paid: Msat },
    #[error("no offer for this proposal")]
    UnknownOffer,
    #[error("cannot refund on a release: {0}")]
    NotReleasable(&'static str),
    /// Minting more would take what the hub minted past `bound`
    /// ([`Hub::mint`]).
    #[error("the hub minted {minted} already, which this would take past {bound}")]
    Allowance { minted: Msat, bound: Msat },
}

impl Refusal {
    /// The code the API answers this refusal with.
    pub fn code(&self) -> Code {
        match self {
            Self::UnknownKeyset => Code::UnknownKeyset,
            Self::Timed => Code::Timed,
            Self::Spent => Code::Spent,
            Self::Reissued => Code::Reissued,
            Self::Fee { .. } => Code::Fee,
            Self::UnknownOffer => Code::UnknownOffer,
            Self::NotALock | Self::TxLock => Code::NotALock,
            Self::Checkpoint(_) => Code::Checkpoint,
            Self::Timing(_) => Code::Timing,
            Self::Unsynced
            | Self::NoChain
            | Self::TxLockClosed
            | Self::PointLockClosed
            | Self::SignatureLockClosed => Code::Unavailable,
            Self::UnknownLock => Code::UnknownLock,
            Self::Preimage | Self::Signature => Code::Preimage,
            Self::Settled => Code::Settled,
            Self::NoticeTaken | Self::AlreadyPaid => Code::Taken,
            Self::Admitted => Code::Admitted,
            Self::LockExpired => Code::LockExpired,
            Self::Unexpired => Code::Unexpired,
            Self::Activated => Code::Activated,
            Self::Block(_)
            | Self::Exists
            | Self::Offered
            | Self::TooLarge
            | Self::Outputs { .. }
            | Self::TxTransaction(_)
            | Self::Notice(_)
            | Self::NotReleasable(_)
            | Self::Allowance { .. } => Code::Invalid,
        }
    }
}

/// A fee, as the hub advertises it: what it charges is what payers compute.
pub use licash_api::{Fee, SpendFee};

/// What the hub charges and the locks it admits. A spend names its fee
/// publicly in its proposal ([`Proposal::fee`]), a lock in each branch: flat,
/// whatever the amounts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub spend: SpendFee,
    /// In a lock's pay branch.
    pub lock: SpendFee,
    /// In a lock's refund branch.
    pub refund: SpendFee,
    /// Charged besides for each output a spend or a branch of a lock makes.
    pub output_msat: Msat,
    pub timing: Timing,
}

impl Policy {
    /// The fees of this policy, as the hub advertises them: what it
    /// charges is computed from them, as payers do.
    pub fn fees(&self) -> licash_api::Fees {
        licash_api::Fees {
            spend: self.spend,
            lock: self.lock,
            refund: self.refund,
            output_msat: self.output_msat,
        }
    }
}

/// What the hub publishes of itself.
#[derive(Clone, Debug)]
pub struct Info {
    pub keysets: Vec<Keyset>,
    pub address: Address,
    pub policy: Policy,
}

/// Something a hub operator may want to hear about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Notice {
    /// The hub started.
    Started { boot: String },
    /// A spend was released, paying the hub `fee`: what moved is hidden.
    Released { proposal: String, fee: Msat },
    /// The owners of inputs another spend retired signed `proposal`. Once
    /// per proposal.
    DoubleSpend { proposal: String, spent_by: String },
    /// A lock until `expiry` was admitted, paying `fee` to the hub if it
    /// pays; `own` if the hub locked notes it issued itself. Its `amount` is
    /// known of those, and of one that pays the hub alone.
    Locked {
        proposal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<Msat>,
        fee: Msat,
        expiry: u32,
        own: bool,
    },
    /// A lock was paid or refunded, `fee` of it to the hub.
    Settled {
        proposal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<Msat>,
        fee: Msat,
        branch: Settled,
    },
    /// The preimage of a lock was published on Bitcoin at `height`, in
    /// time: the lock pays. If the hub `refunded` it already, after a
    /// reorganization, it owes both branches.
    Activated {
        proposal: String,
        height: u32,
        refunded: bool,
    },
    /// Bitcoin reorganized at `height`, at or below a checkpoint: the hub
    /// scans no more until its operator acts.
    Reorg { height: u32 },
    /// Something the operator must look at, from a service on the hub.
    Alert { message: String },
}

impl Notice {
    /// Its kind, as its [`Event`] names it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Started { .. } => "started",
            Self::Released { .. } => "released",
            Self::DoubleSpend { .. } => "double_spend",
            Self::Locked { .. } => "locked",
            Self::Settled { .. } => "settled",
            Self::Activated { .. } => "activated",
            Self::Reorg { .. } => "reorg",
            Self::Alert { .. } => "alert",
        }
    }
}

/// A [`Notice`] in the hub's outbox, in order of `seq`: its kind and its
/// JSON as stored, which a hub of another version may have written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    /// Unix seconds.
    pub at: u64,
    pub kind: String,
    pub data: serde_json::Value,
}

impl Event {
    /// The notice, if this version knows it.
    pub fn notice(&self) -> Option<Notice> {
        serde_json::from_value(self.data.clone()).ok()
    }
}

/// Counts over a hub's ledger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub offers: u64,
    pub released: u64,
    pub locks: u64,
    /// Locks neither paid nor refunded.
    pub open_locks: u64,
    /// Identities retired.
    pub spent: u64,
    /// Outputs issued.
    pub issued: u64,
    /// The fees counted: the hub's income.
    pub income: Msat,
    /// The last event's `seq`.
    pub events: u64,
}

/// A read-only view of a hub's database, beside the running hub or
/// without one. It needs no seed, takes no lock and writes nothing.
pub struct Ledger {
    conn: Connection,
}

impl Ledger {
    /// The hub's database at `db`, read-only.
    pub fn open(db: &Path) -> Result<Self, Error> {
        Ok(Self {
            conn: store::inspect(db)?,
        })
    }

    /// The events after `after`, oldest first, at most `limit`.
    pub fn events(&self, after: u64, limit: u32) -> Result<Vec<Event>, Error> {
        events(&self.conn, after, limit)
    }

    /// The last event's `seq`, or 0: [`Stats::events`] without the counts.
    pub fn last_event(&self) -> Result<u64, Error> {
        Ok(self
            .conn
            .query_row(LAST_EVENT, [], |r| r.get::<_, i64>(0))? as u64)
    }

    /// The columns `settled` and `settled_at` of the locks `l`, and what to
    /// join to read them: a signature lock's settlement is kept apart, in
    /// a file whose hub has made its table.
    pub(crate) fn settlement(&self) -> Result<(&'static str, &'static str, &'static str), Error> {
        let made = licash_store::component_version(&self.conn, store::SIGNATURE_LOCKS)
            .map_err(store::setup)?
            .is_some();
        Ok(if made {
            (
                "LEFT JOIN signature_locks s ON s.id = l.id",
                "coalesce(l.settled, s.settled)",
                "coalesce(l.settled_at, s.settled_at)",
            )
        } else {
            ("", "l.settled", "l.settled_at")
        })
    }

    /// Counts over the ledger.
    pub fn stats(&self) -> Result<Stats, Error> {
        let count = |sql: &str| -> Result<u64, Error> {
            Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as u64)
        };
        let (join, settled, _) = self.settlement()?;
        Ok(Stats {
            offers: count("SELECT count(*) FROM grants")?,
            released: count("SELECT count(*) FROM grants WHERE released_at IS NOT NULL")?,
            locks: count("SELECT count(*) FROM locks")?,
            open_locks: count(&format!(
                "SELECT count(*) FROM locks l {join} WHERE {settled} IS NULL"
            ))?,
            spent: count("SELECT count(*) FROM spent")?,
            issued: count("SELECT count(*) FROM issued WHERE issued_at IS NOT NULL")?,
            income: Msat::from_msat(count("SELECT coalesce(sum(fee), 0) FROM fees")?),
            events: count(LAST_EVENT)?,
        })
    }
}

const LAST_EVENT: &str = "SELECT coalesce(max(seq), 0) FROM events";

fn events(conn: &Connection, after: u64, limit: u32) -> Result<Vec<Event>, Error> {
    let mut rows = conn
        .prepare("SELECT seq, at, kind, json FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2")?;
    let rows = rows.query_map(params![sql(after)?, limit], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (seq, at, kind, json) = row?;
        Ok(Event {
            seq: seq as u64,
            at: at as u64,
            kind,
            data: serde_json::from_str(&json).unwrap_or(serde_json::Value::String(json)),
        })
    })
    .collect()
}

/// A hub at work: its keys, derived from its seed, over its database,
/// which it holds for itself while open. Or a standby
/// ([`Hub::open_standby`]): a copy that holds no seed, and so issues
/// nothing, spends nothing of the hub's and claims no deposit, but reads
/// the ledger, retires what claims give up and cites its evidence as the
/// hub does, to answer its contracts' disputes.
pub struct Hub {
    store: Store,
    /// Each keyset the ledger names: what the hub publishes of it.
    keysets: BTreeMap<[u8; 32], Keyset>,
    /// The id of the keyset of [`Hub::issuing`].
    issuing: [u8; 32],
    /// The address the hub is paid at.
    address: Address,
    /// The key the hub signs what its contract witnesses keep with.
    witness: [u8; 32],
    /// What its seed alone derives: none in a standby.
    secrets: Option<Secrets>,
    /// This process's public boot id, never stored.
    boot: [u8; 16],
    /// How many grants this process made for each note of an offer its
    /// owner did not sign, its identity's bytes: [`MAX_OFFERS`] at most,
    /// kept when the note is spent. Never stored, so nothing old is
    /// refused, and a restart forgets.
    offers: Mutex<HashMap<[u8; 64], u8>>,
    /// The same of the offers their notes' owners signed, forgotten when
    /// the note is spent.
    held_offers: Mutex<HashMap<[u8; 64], u8>>,
    /// When this process last deleted the grants left unreleased too long.
    forgotten_at: Mutex<Option<Instant>>,
    policy: Policy,
    /// The newest checkpoint, as stored.
    newest: Mutex<Option<Checkpoint>>,
    /// The chain's tip the scan last reached, and until when that holds.
    synced_at: Mutex<Option<locks::SyncedTip>>,
    /// Whether this process alerted a reorganization of a checkpoint.
    reorg_alerted: AtomicBool,
    /// The identity it last proved, and the proof: the same while it is.
    proved: Mutex<Option<([u8; 32], Signature)>>,
    /// What the contracts it opened read, as told now ([`Hub::read_with`]).
    reads: OnceLock<Arc<ReadLimit>>,
}

/// What the contracts of a hub read, as it takes requests: the graphs from
/// [`licash::recovery::WIDE_FROM`] (the same as [`licash::recovery::TX_LOCK_FROM`])
/// read a branch of up to [`licash::spend::MAX_OUTPUTS`] outputs and a
/// transaction lock. One a graph before reads neither, and so does one whose
/// graph cannot be read: the hub takes what every contract not ended reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reads {
    /// The most outputs of a branch, [`licash::spend::LEGACY_MAX_OUTPUTS`]
    /// at least.
    pub outputs: usize,
    /// The most bytes of a transaction a transaction lock may name, if every
    /// contract reads such a lock: none while any does not.
    pub tx_lock_bytes: Option<usize>,
    /// Whether every contract reads point locks, from graph
    /// [`licash::recovery::POINT_LOCKS_FROM`]: none while any does not.
    pub point_locks: bool,
    /// Whether the hub admits signature locks: it quotes a graph from
    /// [`licash::recovery::SIGNATURE_LOCKS_FROM`]. Holders of contracts of
    /// earlier graphs can't claim their funds on Bitcoin.
    pub signature_locks: bool,
}

impl Reads {
    /// What a contract of a graph before wide reads: no more outputs than
    /// `outputs`, and no transaction lock nor point lock.
    pub fn outputs(outputs: usize) -> Self {
        Self {
            outputs,
            tx_lock_bytes: None,
            point_locks: false,
            signature_locks: false,
        }
    }

    /// What every contract of a wide graph reads, of transactions of at
    /// most `tx_lock_bytes`.
    pub fn wide(tx_lock_bytes: usize) -> Self {
        Self {
            outputs: MAX_OUTPUTS,
            tx_lock_bytes: Some(tx_lock_bytes),
            point_locks: false,
            signature_locks: false,
        }
    }

    /// These reads, of contracts that read signature locks too.
    pub fn with_signature_locks(mut self) -> Self {
        self.signature_locks = true;
        self
    }

    /// These reads, of contracts that read point locks too.
    pub fn with_point_locks(mut self) -> Self {
        self.point_locks = true;
        self
    }
}

/// What the hub's contracts read now ([`Reads`]).
pub type ReadLimit = dyn Fn() -> Reads + Send + Sync;

/// What a hub derives from its seed and a standby does without: the keys it
/// issues notes with, those of its own notes and identity, and the secrets
/// of its grants' unlocks, its Nostr key and its deposits.
struct Secrets {
    issuers: BTreeMap<[u8; 32], IssuerKeys>,
    owner: OwnerKeys,
    unlock: [u8; 32],
    /// The Nostr key's secret, and its public key, x-only in hex.
    nostr: ([u8; 32], String),
    /// What each deposit's key derives from.
    deposit: [u8; 32],
}

/// What a standby holds in place of the hub's seed
/// ([`write_standby_keys`]): the hub's keysets and address, which it
/// publishes, and its witness key, the one secret among them. Whoever
/// holds it, with a copy of the ledger, answers the contracts' disputes as
/// the hub (docs/hub.md, The standby), but mints no note: no key here
/// issues one, opens a grant not released or claims a deposit.
struct StandbyKeys {
    keysets: Vec<Keyset>,
    address: Address,
    witness: [u8; 32],
}

/// [`StandbyKeys`] as their file holds them, in hex.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StandbyFile {
    /// The file's format: 1.
    standby: u32,
    keysets: Vec<String>,
    address: String,
    witness: String,
}

impl StandbyKeys {
    fn read(path: &Path) -> Result<Self, Error> {
        let bad = |why: &str| Error::Setup(format!("standby keys {}: {why}", path.display()));
        let text = std::fs::read_to_string(path).map_err(|e| bad(&e.to_string()))?;
        warn_if_shared(path, "the standby keys are")?;
        let file: StandbyFile = serde_json::from_str(&text).map_err(|e| bad(&e.to_string()))?;
        if file.standby != 1 {
            return Err(bad("not of format 1"));
        }
        let keysets = (file.keysets.iter())
            .map(|k| {
                let bytes = hex::decode(k).map_err(|_| bad("a keyset not in hex"))?;
                Keyset::from_bytes(&bytes).map_err(|e| bad(&e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let address = hex::decode(&file.address).map_err(|_| bad("an address not in hex"))?;
        let address = Address::from_bytes(&address).map_err(|e| bad(&e.to_string()))?;
        let mut witness = [0; 32];
        hex::decode_to_slice(&file.witness, &mut witness)
            .map_err(|_| bad("a witness key not of 32 hex bytes"))?;
        Ok(Self {
            keysets,
            address,
            witness,
        })
    }

    fn write(&self, path: &Path) -> Result<(), Error> {
        let file = StandbyFile {
            standby: 1,
            keysets: (self.keysets.iter())
                .map(|k| hex::encode(k.to_bytes()))
                .collect(),
            address: hex::encode(self.address.to_bytes()),
            witness: hex::encode(self.witness),
        };
        let text = serde_json::to_string_pretty(&file)
            .map_err(|e| Error::Setup(format!("standby keys: {e}")))?;
        write_secret(path, &format!("{text}\n"))
    }
}

impl Hub {
    /// Create a hub: a fresh seed at `seed` and its ledger at `db`, with
    /// keyset 0. Neither may exist: a ledger is never made again for a seed,
    /// whose spent notes it would accept as unspent.
    pub fn init(seed: &Path, db: &Path) -> Result<(), Error> {
        if db.exists() {
            return Err(Error::Setup(format!("{} exists", db.display())));
        }
        let mut secret = [0; 32];
        OsRng.fill_bytes(&mut secret);
        let keys = IssuerKeys::from_seed(&secret, 0);
        write_seed(seed, &secret)?;
        let created = Store::create(db, |tx| {
            tx.execute(
                "INSERT INTO keysets (id, idx, created_at) VALUES (?1, 0, ?2)",
                params![keys.id(), now()],
            )?;
            Ok(())
        });
        if created.is_err() {
            // Nothing was issued under this seed.
            let _ = std::fs::remove_file(seed);
        }
        created
    }

    /// The hub that [`Hub::init`] created at `seed` and `db`.
    pub fn open(seed: &Path, db: &Path, policy: Policy) -> Result<Self, Error> {
        let secret = read_seed(seed)?;
        let store = Store::open(db)?;
        let (public, issuers, owner) = derived(&secret, &keyset_rows(&store)?)?;
        let secrets = Secrets {
            issuers,
            owner,
            unlock: tagged_hash("licash-hub/unlock", &[&secret]),
            nostr: nostr_key(tagged_hash("licash-hub/nostr", &[&secret]))?,
            deposit: tagged_hash("licash-hub/deposit", &[&secret]),
        };
        let hub = Self::over(store, public, Some(secrets), policy)?;
        hub.keep_unlocks()?;
        hub.started()
    }

    /// A standby on the copy of the hub's ledger at `db`, with the keys
    /// its hub wrote at `keys` ([`write_standby_keys`]) in place of
    /// its seed. Refused unless the keys are of every keyset the ledger
    /// names, and the ledger keeps the unlock of each grant released, as
    /// one a hub of this release started on does: a standby cites a
    /// released spend by it, and a claim of notes whose spend it could not
    /// cite would be paid for them.
    pub fn open_standby(keys: &Path, db: &Path, policy: Policy) -> Result<Self, Error> {
        let keys = StandbyKeys::read(keys)?;
        let store = Store::open(db)?;
        let named = keyset_rows(&store)?;
        let held = |id: &[u8; 32]| keys.keysets.iter().any(|k| k.id() == id);
        if keys.keysets.len() != named.len() || !named.iter().all(|(id, _)| held(id)) {
            return Err(Error::Setup(
                "the standby keys do not match the database".into(),
            ));
        }
        let unkept = store.read(|c| {
            if licash_store::component_version(c, store::UNLOCKS).map_err(store::setup)?
                != Some(store::UNLOCKS_VERSION)
            {
                return Ok(None);
            }
            let unkept: i64 = c.query_row(
                "SELECT count(*) FROM grants g WHERE g.released_at IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM released_unlocks u WHERE u.id = g.id)",
                [],
                |r| r.get(0),
            )?;
            Ok(Some(unkept))
        })?;
        if unkept != Some(0) {
            let which = match unkept {
                Some(n) => format!("{n} spends it released have none kept"),
                None => "it is of a release that kept none".into(),
            };
            return Err(Error::Setup(format!(
                "this copy of the ledger does not keep the unlock of every spend released \
                 ({which}): start the hub of this release on its ledger with its seed, then \
                 copy the ledger again"
            )));
        }
        Self::over(store, keys, None, policy)?.started()
    }

    /// Whether this is a standby ([`Hub::open_standby`]), which holds no
    /// seed.
    pub fn standby(&self) -> bool {
        self.secrets.is_none()
    }

    fn over(
        store: Store,
        public: StandbyKeys,
        secrets: Option<Secrets>,
        policy: Policy,
    ) -> Result<Self, Error> {
        // By index: the first is the one it issues under.
        let issuing = keyset_rows(&store)?.first().map(|(id, _)| *id);
        let issuing = issuing.ok_or_else(|| Error::Setup("the database has no keyset".into()))?;
        let newest = store.read(locks::newest_checkpoint)?;
        let mut boot = [0; 16];
        OsRng.fill_bytes(&mut boot);
        Ok(Self {
            store,
            keysets: (public.keysets.into_iter())
                .map(|keyset| (*keyset.id(), keyset))
                .collect(),
            issuing,
            address: public.address,
            witness: public.witness,
            secrets,
            boot,
            offers: Mutex::default(),
            held_offers: Mutex::default(),
            forgotten_at: Mutex::default(),
            policy,
            newest: Mutex::new(newest),
            synced_at: Mutex::default(),
            reorg_alerted: AtomicBool::default(),
            proved: Mutex::default(),
            reads: OnceLock::new(),
        })
    }

    fn started(self) -> Result<Self, Error> {
        let boot = hex::encode(self.boot);
        let standby = self.standby();
        tracing::info!(keysets = self.keysets.len(), %boot, standby, "hub started");
        self.store.write(|tx| {
            notices::start_numbers(tx)?;
            notify(tx, &Notice::Started { boot })
        })?;
        Ok(self)
    }

    /// What the hub's seed derives, which a standby does without: refused
    /// there, whatever asked for it.
    fn secrets(&self) -> Result<&Secrets, Error> {
        self.secrets.as_ref().ok_or_else(|| {
            Error::Setup(
                "a standby holds no seed: it answers its contracts' disputes and no more".into(),
            )
        })
    }

    /// Keep the unlock of each grant released that the ledger does not
    /// hold yet (`store::UNLOCKS`), derived as each was: all of them in a
    /// ledger of before unlocks were kept, in the transaction that makes
    /// their tables, and those a release of before left out if it ran on
    /// this file since. None in a ledger this release alone wrote, which
    /// keeps each at its release. So a ledger a hub of this release
    /// started on holds the unlock of every grant released.
    fn keep_unlocks(&self) -> Result<(), Error> {
        let kept = self.store.write(|tx| {
            store::unlocks_in(tx)?;
            let mut missing = tx.prepare(
                "SELECT g.id, p.keyset, g.salt FROM grants g JOIN proposals p ON p.id = g.id
                 WHERE g.released_at IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM released_unlocks u WHERE u.id = g.id)",
            )?;
            let missing = missing
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<([u8; 32], [u8; 32], [u8; 32])>, _>>()?;
            for (id, keyset, salt) in &missing {
                let unlock = self.unlock(keyset, &ProposalId::from_bytes(*id), salt)?;
                keep_unlock(tx, id, &unlock)?;
            }
            Ok(missing.len())
        })?;
        if kept > 0 {
            tracing::info!(kept, "unlocks of grants released before kept in the ledger");
        }
        Ok(())
    }

    /// Whether the hub stopped serving ([`Error::Halted`]): a restart
    /// serves the database as it then is.
    pub fn halted(&self) -> bool {
        self.store.halted()
    }

    /// The secret key the hub signs its Nostr announcements with: its
    /// public key is the `nostr` of [`Hub::advertise`]. None in a standby.
    pub fn nostr_secret(&self) -> Result<[u8; 32], Error> {
        Ok(self.secrets()?.nostr.0)
    }

    /// The secret key the hub signs each entry its contract witnesses keep
    /// with, and they check: of its seed alone, the same across restores,
    /// and of no use but to them; a standby's is its hub's, from its keys.
    /// Not a valid key, by chance of about one in 2^128, is the caller's
    /// to refuse.
    pub fn witness_secret(&self) -> [u8; 32] {
        self.witness
    }

    /// The secret key the hub claims a deposit on Bitcoin under `hash`
    /// with, each deposit's its own: not a valid key, by chance of about
    /// one in 2^128, is the caller's to refuse. None in a standby.
    pub fn deposit_secret(&self, hash: &[u8; 32]) -> Result<[u8; 32], Error> {
        let deposit = &self.secrets()?.deposit;
        Ok(tagged_hash("licash-hub/deposit-key", &[deposit, hash]))
    }

    /// What the hub publishes of itself.
    pub fn info(&self) -> Info {
        Info {
            keysets: self.keysets.values().cloned().collect(),
            address: self.address,
            policy: self.policy,
        }
    }

    /// Take what its contracts read from `reads`, as it answers now: a hub
    /// accepts no more than [`licash::spend::LEGACY_MAX_OUTPUTS`] outputs of
    /// a branch and no transaction lock until told, since its contracts may
    /// be of a graph that reads no more.
    pub fn read_with(&self, reads: Arc<ReadLimit>) {
        let _ = self.reads.set(reads);
    }

    /// What the contracts read now.
    pub(crate) fn reads(&self) -> Reads {
        let mut reads = self
            .reads
            .get()
            .map_or(Reads::outputs(LEGACY_MAX_OUTPUTS), |f| f());
        reads.outputs = reads.outputs.clamp(LEGACY_MAX_OUTPUTS, MAX_OUTPUTS);
        reads
    }

    /// The most outputs of a branch of a spend, offer or lock the hub
    /// accepts now, which it advertises ([`licash_api::Info::max_outputs`]).
    pub fn max_outputs(&self) -> usize {
        self.reads().outputs
    }

    /// Refuse a branch of `outputs` of more than [`Hub::max_outputs`].
    fn check_outputs(&self, outputs: usize) -> Result<(), Error> {
        if outputs <= LEGACY_MAX_OUTPUTS {
            return Ok(());
        }
        let most = self.max_outputs();
        match outputs <= most {
            true => Ok(()),
            false => Err(Refusal::Outputs { most }.into()),
        }
    }

    /// What the hub says of itself at [`licash_api::INFO`]: with the locks
    /// it admits once it follows a chain, and then the proof of its
    /// identity on that chain's network. Not a standby's to say: it serves
    /// no wallet.
    pub fn advertise(&self) -> Result<licash_api::Info, Error> {
        let secrets = self.secrets()?;
        let info = self.info();
        let (policy, timing) = (info.policy, info.policy.timing);
        let fees = policy.fees();
        let locks = match (self.checkpoint(), self.scanned()?) {
            (Some(checkpoint), Some((height, _))) => Some(licash_api::Locks {
                checkpoint: licash_api::Hex(checkpoint.to_bytes()),
                height,
                window: timing.window,
                reaction: timing.reaction,
                min_depth: timing.min_depth,
                max_headers: timing.max_headers,
                tx_min_depth: Some(timing.tx_min_depth),
            }),
            _ => None,
        };
        let mut advertised = licash_api::Info::new(&info.keysets, info.address, fees, locks);
        advertised.nostr = Some(secrets.nostr.1.clone());
        if self.reads().tx_lock_bytes.is_some() {
            advertised
                .features
                .push(licash_api::FEATURE_TX_LOCKS.into());
        }
        if self.reads().point_locks {
            advertised
                .features
                .push(licash_api::FEATURE_POINT_LOCKS.into());
        }
        if self.reads().signature_locks {
            advertised
                .features
                .push(licash_api::FEATURE_SIGNATURE_LOCKS.into());
        }
        advertised
            .features
            .push(licash_api::FEATURE_DUST_DONATIONS.into());
        advertised.max_outputs =
            Some(self.max_outputs() as u32).filter(|&n| n as usize > LEGACY_MAX_OUTPUTS);
        if let Some(checkpoint) = self.checkpoint() {
            let identity = advertised
                .identity(checkpoint.profile())
                .map_err(|p| Error::Setup(format!("the hub's identity: {p}")))?;
            let mut proved = self.proved.lock().unwrap_or_else(PoisonError::into_inner);
            let signature = match &*proved {
                Some((digest, signature)) if *digest == identity => *signature,
                _ => {
                    let signature = schnorr_sign(secrets.owner.spend_secret(), &identity)?;
                    *proved = Some((identity, signature));
                    signature
                }
            };
            advertised.proof = Some(licash_api::Hex(signature.0.to_vec()));
        }
        Ok(advertised)
    }

    /// The keyset the hub issues under where it is the one to choose, as
    /// for the contracts it opens: of the lowest index, the only one it
    /// makes for now. A wallet names the keyset of what it asks for, and
    /// [`Hub::info`] lists them all, ordered by id.
    pub fn issuing(&self) -> &Keyset {
        &self.keysets[&self.issuing]
    }

    /// The hub's keyset `id`, to decode requests under.
    pub fn keyset(&self, id: &[u8; 32]) -> Option<&Keyset> {
        self.keysets.get(id)
    }

    /// The events after `seq`, oldest first, at most `limit`.
    pub fn events(&self, after: u64, limit: u32) -> Result<Vec<Event>, Error> {
        self.store.read(|c| events(c, after, limit))
    }

    /// Tell the operator `message`, through the notification outbox.
    pub fn alert(&self, message: &str) -> Result<(), Error> {
        tracing::error!("alert: {message}");
        self.store.write(|tx| {
            notify(
                tx,
                &Notice::Alert {
                    message: message.to_owned(),
                },
            )
        })
    }

    /// The keyset `id` with the keys the hub issues its notes with: a
    /// standby has none.
    fn keys(&self, id: &[u8; 32]) -> Result<(&IssuerKeys, &Keyset), Error> {
        let keyset = self.keyset_of(id)?;
        let keys = self.secrets()?.issuers.get(id);
        Ok((keys.ok_or(Refusal::UnknownKeyset)?, keyset))
    }

    /// The keyset `id`, to read under what the ledger keeps: a standby's
    /// as well.
    pub(crate) fn keyset_of(&self, id: &[u8; 32]) -> Result<&Keyset, Error> {
        Ok(self.keysets.get(id).ok_or(Refusal::UnknownKeyset)?)
    }

    /// The unlock of the grant of `proposal`: a scalar of the hub's secret,
    /// derived again for its payee, its key in the grant
    /// ([`licash::authorization::Grant::unlock_key`]), and kept in the
    /// ledger once released for the evidence that cites it
    /// ([`keep_unlock`]). Zero with negligible odds, which
    /// [`PreparedGrant::derive`] refuses.
    fn unlock(
        &self,
        keyset: &[u8; 32],
        proposal: &ProposalId,
        salt: &[u8; 32],
    ) -> Result<Unlock, Error> {
        let hash = tagged_hash(
            "licash-hub/grant-unlock",
            &[&self.secrets()?.unlock, keyset, proposal.as_bytes(), salt],
        );
        Ok(ScalarBytes::from_scalar(&scalar_from_hash(&hash)).0)
    }
}

/// Keep `unlock`, the released grant `id`'s, in the ledger: once, the
/// same if kept already.
fn keep_unlock(tx: &Savepoint<'_>, id: &[u8; 32], unlock: &Unlock) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO released_unlocks (id, unlock) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
        params![id, unlock],
    )?;
    Ok(())
}

fn notify(tx: &Savepoint<'_>, notice: &Notice) -> Result<(), Error> {
    let json = serde_json::to_string(notice).expect("notices serialize");
    tx.execute(
        "INSERT INTO events (at, kind, json) VALUES (?1, ?2, ?3)",
        params![now(), notice.kind(), json],
    )?;
    Ok(())
}

/// The microseconds since `at`, `at` moved on to now: a request's stages
/// timed one after another, for diagnostics.
fn lap(at: &mut Instant) -> u64 {
    let now = Instant::now();
    let us = now.duration_since(*at).as_micros();
    *at = now;
    u64::try_from(us).unwrap_or(u64::MAX)
}

/// `value` as an SQLite integer: an error beyond it, not a lesser amount.
fn sql(value: u64) -> Result<i64, Error> {
    Ok(licash_store::sat(value)?)
}

/// `secret`, and its x-only public key in hex, as Nostr names keys.
fn nostr_key(secret: [u8; 32]) -> Result<([u8; 32], String), Error> {
    use bitcoin::secp256k1::{Keypair, Secp256k1};
    let pair = Keypair::from_seckey_slice(&Secp256k1::signing_only(), &secret)
        .map_err(|e| Error::Setup(format!("the Nostr key: {e}")))?;
    Ok((secret, hex::encode(pair.x_only_public_key().0.serialize())))
}

fn write_seed(path: &Path, seed: &[u8; 32]) -> Result<(), Error> {
    write_secret(path, &format!("{}\n", hex::encode(seed)))
}

/// `text` in a new file at `path`, its owner's alone to read, and synced.
fn write_secret(path: &Path, text: &str) -> Result<(), Error> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| setup_io(path, e))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// The hub's witness key ([`Hub::witness_secret`]) of its seed's secret.
fn witness_of(secret: &[u8; 32]) -> [u8; 32] {
    tagged_hash("licash-hub/witness", &[secret])
}

/// The ledger at `db` held as no hub runs on it, until the file returned is
/// dropped: refused while one runs. For a command that must not run beside
/// the hub.
pub fn stopped(db: &Path) -> Result<std::fs::File, Error> {
    store::lock(db)
}

/// The hub's witness key ([`Hub::witness_secret`]) of the seed at `seed`,
/// without opening its ledger: for a command run beside the hub, or with
/// it stopped.
pub fn witness_secret_of(seed: &Path) -> Result<[u8; 32], Error> {
    Ok(witness_of(&read_seed(seed)?))
}

/// The key the hub's operator authenticates what it asks the running hub
/// to mint with ([`Hub::mint`]), of the seed at `seed`: whoever only
/// writes the hub's data directory has it not.
pub fn mint_key_of(seed: &Path) -> Result<[u8; 32], Error> {
    Ok(tagged_hash("licash-hub/mint", &[&read_seed(seed)?]))
}

/// The hub's witness key in the standby keys at `keys`
/// ([`write_standby_keys`]), without opening a ledger: as
/// [`witness_secret_of`] of a seed.
pub fn standby_witness_secret(keys: &Path) -> Result<[u8; 32], Error> {
    Ok(StandbyKeys::read(keys)?.witness)
}

/// Write at `path`, which must not exist, the keys a standby of the hub of
/// the seed at `seed` and the ledger at `db` opens a copy of that ledger
/// with ([`Hub::open_standby`]), readable by its owner alone: they hold
/// the hub's witness key. Beside the running hub or with it stopped: the
/// ledger is read, not written.
pub fn write_standby_keys(seed: &Path, db: &Path, path: &Path) -> Result<(), Error> {
    let secret = read_seed(seed)?;
    let conn = store::inspect(db)?;
    let (public, _, _) = derived(&secret, &keyset_rows_in(&conn)?)?;
    public.write(path)
}

/// What [`derived`] gives.
type Derived = (StandbyKeys, BTreeMap<[u8; 32], IssuerKeys>, OwnerKeys);

/// What the seed `secret` derives for the ledger's keysets `rows`
/// ([`keyset_rows`]): what the hub publishes with its witness key, the
/// keys it issues with by keyset, and those of its own notes. Refused
/// unless each keyset is the seed's.
fn derived(secret: &[u8; 32], rows: &[([u8; 32], u32)]) -> Result<Derived, Error> {
    let mut issuers = BTreeMap::new();
    let mut keysets = Vec::new();
    for (id, index) in rows {
        let keys = IssuerKeys::from_seed(secret, *index);
        if keys.id() != id {
            return Err(Error::Setup("the seed does not match the database".into()));
        }
        keysets.push(keys.keyset().clone());
        issuers.insert(*id, keys);
    }
    let owner = OwnerKeys::from_seed(&tagged_hash("licash-hub/owner", &[secret]))?;
    let public = StandbyKeys {
        keysets,
        address: owner.address(),
        witness: witness_of(secret),
    };
    Ok((public, issuers, owner))
}

/// The ledger's keysets, by index: their ids and indices.
fn keyset_rows(store: &Store) -> Result<Vec<([u8; 32], u32)>, Error> {
    store.read(keyset_rows_in)
}

fn keyset_rows_in(conn: &rusqlite::Connection) -> Result<Vec<([u8; 32], u32)>, Error> {
    let mut rows = conn.prepare("SELECT id, idx FROM keysets ORDER BY idx")?;
    let rows = rows
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Err(Error::Setup("the database has no keyset".into()));
    }
    Ok(rows)
}

/// Warn of a secret file at `path` that others than its owner read.
fn warn_if_shared(path: &Path, what: &str) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
            tracing::warn!(path = %path.display(), "{what} readable by others than its owner");
        }
    }
    #[cfg(not(unix))]
    let _ = (path, what);
    Ok(())
}

fn read_seed(path: &Path) -> Result<[u8; 32], Error> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Setup(format!("seed {}: {e}", path.display())))?;
    warn_if_shared(path, "the seed is")?;
    let mut seed = [0; 32];
    hex::decode_to_slice(text.trim(), &mut seed)
        .map_err(|_| Error::Setup(format!("seed {}: not 32 hex bytes", path.display())))?;
    Ok(seed)
}

/// Whether any of `ys` is claimed on Bitcoin or spent by a proposal other
/// than `id`.
fn taken(c: &Connection, id: &ProposalId, ys: &[[u8; 64]]) -> Result<bool, Error> {
    let mut spent = claims::claimed(c, ys)?;
    for y in ys {
        let by: Option<[u8; 32]> = c
            .query_row("SELECT proposal FROM spent WHERE y = ?1", [y], |r| r.get(0))
            .optional()?;
        spent |= by.is_some_and(|by| &by != id.as_bytes());
    }
    Ok(spent)
}

/// Spends.
impl Hub {
    /// The grant for `proposal`, whose inputs `witness` shows issued and
    /// whose branches it shows balanced: the hub's offer to issue its
    /// outputs once their owners authorize it ([`Hub::release`]). The same
    /// proposal gets the same offer.
    pub fn offer(&self, proposal: &Proposal, witness: &SpendWitness) -> Result<Grant, Error> {
        self.offer_held(proposal, witness, None)
    }

    /// [`Hub::offer`], signed by each input's hold key if `holds`, one for
    /// each in their order ([`licash::offer`]): its owner's offer, counted
    /// apart from those of anyone else knowing the notes. Refused if one is
    /// not its note's.
    ///
    /// The outputs' count and the fee, which need no witness, are refused
    /// first ([`Refusal::Outputs`], [`Refusal::Fee`]); the witness and the
    /// holds are verified before any spent state is consulted. An offer signed by its notes' hold keys is refused
    /// [`Refusal::Spent`] if one is spent by another proposal. One that is
    /// not never consults whether a note is spent: it is answered as if no
    /// note were, so that its answer (grant, [`Refusal::Fee`],
    /// [`Refusal::Reissued`] or [`Refusal::Offered`] once its notes' offers
    /// are used up) and what is recorded for it are those of an unspent
    /// note. Its release, which needs its notes' owners' signatures, is
    /// what is refused ([`Hub::release`]).
    pub fn offer_held(
        &self,
        proposal: &Proposal,
        witness: &SpendWitness,
        holds: Option<&[Signature]>,
    ) -> Result<Grant, Error> {
        let mut at = Instant::now();
        let (keys, keyset) = self.keys(proposal.keyset_id())?;
        if proposal.lock().is_some() {
            return Err(Refusal::Timed.into());
        }
        self.check_outputs(proposal.outputs().len())?;
        let due = self.policy.fees().spending().due(proposal.outputs().len());
        if proposal.fee() < due && !self.is_dust_donation(proposal)? {
            return Err(Refusal::Fee {
                due,
                paid: proposal.fee(),
            }
            .into());
        }
        let id = proposal.id();
        witness.verify(keys.value(), proposal)?;
        let ys: Vec<[u8; 64]> = proposal.inputs().iter().map(Message::to_bytes).collect();
        if let Some(holds) = holds {
            if holds.len() != ys.len() {
                let why = "an offer's holds are not one for each note";
                return Err(licash::Error::Protocol(why.into()).into());
            }
            for (note, sig) in proposal.inputs().iter().zip(holds) {
                licash::offer::verify(&id, note, sig)?;
            }
        }
        let verified_us = lap(&mut at);
        // A held offer's note spent by another proposal is refused before
        // any work on it, only once the offer is verified: checked again
        // once the grant is made, as a spend may race. An unheld offer
        // never reads spent state, before or in the write below, so that
        // no answer or time of it depends on whether a note is spent.
        if holds.is_some() && self.spent_by_other(&id, &ys)? {
            return Err(Refusal::Spent.into());
        }
        if let Some(grant) = self.granted(&id, holds.map(|_| ys.as_slice()))? {
            tracing::debug!(
                inputs = ys.len(),
                outputs = proposal.outputs().len(),
                new = false,
                verified_us,
                "offer timed"
            );
            return Ok(grant);
        }
        let checked_us = lap(&mut at);
        let counted = match holds {
            Some(_) => &self.held_offers,
            None => &self.offers,
        };
        let full = |offers: &HashMap<[u8; 64], u8>| {
            ys.iter()
                .any(|y| offers.get(y).is_some_and(|n| *n >= MAX_OFFERS))
        };
        self.forget_unreleased()?;
        // Refused before its grant is made, unless offered before: its
        // grant then, as kept.
        let was_full = full(&counted.lock().unwrap_or_else(PoisonError::into_inner));
        if was_full && !self.offered(&id)? {
            return Err(Refusal::Offered.into());
        }
        let admitted_us = lap(&mut at);
        let mut salt = [0; 32];
        OsRng.fill_bytes(&mut salt);
        let unlock = self.unlock(keyset.id(), &id, &salt)?;
        let grant = PreparedGrant::derive(keys, proposal, unlock)?.offer();
        let offer = grant.to_bytes()?;
        let derived_us = lap(&mut at);
        let (grant, new) = self.store.write(|tx| {
            if holds.is_some() && taken(tx, &id, &ys)? {
                return Err(Refusal::Spent.into());
            }
            let offered: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT offer FROM grants WHERE id = ?1",
                    [id.as_bytes()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(offered) = offered {
                return Ok((Grant::from_bytes(&offered)?, false));
            }
            // Counted in the write, as the ledger's writes run one at a
            // time: racing offers of a note count to the most, and offers
            // of others are committed together, none waiting on this one.
            let mut offers = counted.lock().unwrap_or_else(PoisonError::into_inner);
            if full(&offers) {
                return Err(Refusal::Offered.into());
            }
            for output in proposal.outputs() {
                if issued(tx, output)? {
                    return Err(Refusal::Reissued.into());
                }
            }
            tx.execute(
                "INSERT INTO proposals (id, keyset, created_at) VALUES (?1, ?2, ?3)",
                params![id.as_bytes(), keyset.id(), now()],
            )?;
            tx.execute(
                "INSERT INTO grants (id, offer, salt) VALUES (?1, ?2, ?3)",
                params![id.as_bytes(), offer, salt],
            )?;
            // Its rows written: counted once its batch is, or the hub halts.
            for y in &ys {
                *offers.entry(*y).or_default() += 1;
            }
            Ok((grant, true))
        })?;
        // Counts and times alone: nothing that tells the spend apart.
        tracing::debug!(
            inputs = ys.len(),
            outputs = proposal.outputs().len(),
            new,
            checked_us,
            verified_us,
            admitted_us,
            derived_us,
            written_us = lap(&mut at),
            "offer timed"
        );
        Ok(grant)
    }

    /// The grant already made for proposal `id`, read without a write or
    /// a derivation, and from a database only this hub changed: one a replayed offer is answered with. `held` is the
    /// notes of an offer signed by their hold keys, which is not answered
    /// if one is spent by another proposal or claimed on Bitcoin; an
    /// unheld offer's read touches no spent state. Not a grant left
    /// unreleased [`UNRELEASED_FOR`] and due to be deleted
    /// ([`Hub::forget_unreleased`]), which the offer then goes on to find
    /// gone or kept.
    fn granted(&self, id: &ProposalId, held: Option<&[[u8; 64]]>) -> Result<Option<Grant>, Error> {
        let before = now() - UNRELEASED_FOR;
        let offered: Option<Vec<u8>> = self.store.read_current(|c| {
            if let Some(ys) = held {
                if taken(c, id, ys)? {
                    return Ok(None);
                }
            }
            Ok(c.prepare_cached(
                "SELECT g.offer FROM grants g LEFT JOIN proposals p ON p.id = g.id
                 WHERE g.id = ?1 AND (g.released_at IS NOT NULL
                   OR p.double_spent_at IS NOT NULL OR p.created_at >= ?2)",
            )?
            .query_row(params![id.as_bytes(), before], |r| r.get(0))
            .optional()?)
        })?;
        offered
            .map(|offered| Ok(Grant::from_bytes(&offered)?))
            .transpose()
    }

    /// Delete the grants left unreleased [`UNRELEASED_FOR`], with their
    /// proposals, at most once each [`FORGET_EVERY`]. One released never
    /// has rows elsewhere: its issuance and inputs are kept at release.
    fn forget_unreleased(&self) -> Result<(), Error> {
        {
            let mut at = self
                .forgotten_at
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if at.is_some_and(|at| at.elapsed() < FORGET_EVERY) {
                return Ok(());
            }
            *at = Some(Instant::now());
        }
        let before = now() - UNRELEASED_FOR;
        let forgotten = self.store.write(|tx| {
            let ids = tx
                .prepare(store::UNRELEASED_BEFORE)?
                .query_map([before], |r| r.get::<_, Vec<u8>>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for id in &ids {
                tx.execute("DELETE FROM grants WHERE id = ?1", [id])?;
                tx.execute("DELETE FROM proposals WHERE id = ?1", [id])?;
            }
            Ok(ids.len())
        })?;
        if forgotten > 0 {
            tracing::info!(forgotten, "offers left unreleased for a day deleted");
        }
        Ok(())
    }

    /// Whether proposal `id` was offered.
    fn offered(&self, id: &ProposalId) -> Result<bool, Error> {
        self.store.read(|c| {
            Ok(c.prepare_cached("SELECT 1 FROM grants WHERE id = ?1")?
                .exists([id.as_bytes()])?)
        })
    }

    /// The unlock of the offer `signed` authorizes, once the owners of its
    /// inputs signed it and `witness` shows it issued and balanced: their
    /// identities are retired and its outputs issued first. A released spend
    /// gets its unlock again.
    pub fn release(
        &self,
        signed: &SignedProposal,
        witness: &SpendWitness,
    ) -> Result<Unlock, Error> {
        self.release_as(signed, witness, None)
    }

    /// [`Hub::release`] of a spend that pays for the hub's service named
    /// `service`: a spend pays for one service only. The first to ask for a
    /// spend takes it, in the write that releases it, or in the write that
    /// answers a spend released already (by [`Hub::release`], say, which
    /// takes nothing); the same service again gets the unlock again, any
    /// other [`Refusal::AlreadyPaid`] with nothing released. A release that
    /// is refused takes nothing.
    pub fn release_for(
        &self,
        signed: &SignedProposal,
        witness: &SpendWitness,
        service: &str,
    ) -> Result<Unlock, Error> {
        self.release_as(signed, witness, Some(service))
    }

    fn release_as(
        &self,
        signed: &SignedProposal,
        witness: &SpendWitness,
        service: Option<&str>,
    ) -> Result<Unlock, Error> {
        let mut at = Instant::now();
        let proposal = signed.proposal();
        let (keys, keyset) = self.keys(proposal.keyset_id())?;
        let id = proposal.id();
        let offered: Option<(Vec<u8>, [u8; 32])> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT offer, salt FROM grants WHERE id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let (offer, salt) = offered.ok_or(Refusal::UnknownOffer)?;
        let unlock = self.unlock(keyset.id(), &id, &salt)?;
        let read_us = lap(&mut at);
        Grant::from_bytes(&offer)?.verify_release(keyset, signed, &unlock)?;
        witness.verify(keys.value(), proposal)?;
        let verified_us = lap(&mut at);
        // One released gets its unlock again, whatever this release would
        // admit: answered with nothing written, once verified. Not for a
        // service's: whose claim is written first.
        if service.is_none() {
            let released_before: Option<i64> = self.store.read_current(|c| {
                Ok(c.query_row(
                    "SELECT released_at FROM grants WHERE id = ?1",
                    [id.as_bytes()],
                    |r| r.get(0),
                )
                .optional()?
                .flatten())
            })?;
            if released_before.is_some() {
                return Ok(unlock);
            }
        }
        // Refused once known not to be released already.
        let citable = citable::Citable::check(keyset, signed, Some(unlock));
        let citable_us = lap(&mut at);
        let ys: Vec<[u8; 64]> = proposal.inputs().iter().map(Message::to_bytes).collect();
        let fee = proposal.fee();
        let mut spent_by = None;
        let released = self.store.write(|tx| {
            // Deleted meanwhile, left unreleased too long: unknown now.
            let released: Option<i64> = tx
                .query_row(
                    "SELECT released_at FROM grants WHERE id = ?1",
                    [id.as_bytes()],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Refusal::UnknownOffer)?;
            if let Some(service) = service {
                tx.execute(
                    "INSERT INTO paid_for (proposal, service) VALUES (?1, ?2)
                     ON CONFLICT DO NOTHING",
                    params![id.as_bytes(), service],
                )?;
                let taken: String = tx.query_row(
                    "SELECT service FROM paid_for WHERE proposal = ?1",
                    [id.as_bytes()],
                    |r| r.get(0),
                )?;
                if taken != service {
                    return Err(Refusal::AlreadyPaid.into());
                }
            }
            if released.is_some() {
                return Ok(false);
            }
            if let Some(by) = retire(tx, &id, &citable?)? {
                spent_by = Some(by);
                return Err(Refusal::Spent.into());
            }
            for (position, output) in (0i64..).zip(proposal.outputs()) {
                let inserted = tx.execute(
                    "INSERT INTO issued (commitment, keyset, proposal, position, issued_at)
                     VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
                    params![
                        &output.commitment().0,
                        keyset.id(),
                        id.as_bytes(),
                        position,
                        now(),
                    ],
                )?;
                if inserted == 0 {
                    return Err(Refusal::Reissued.into());
                }
            }
            tx.execute(
                "UPDATE grants SET signed = ?2, released_at = ?3 WHERE id = ?1",
                params![id.as_bytes(), signed.to_bytes(), now()],
            )?;
            keep_unlock(tx, id.as_bytes(), &unlock)?;
            count_fee(tx, &id, Branch::Pay, fee)?;
            let proposal = hex::encode(id.as_bytes());
            notify(tx, &Notice::Released { proposal, fee })?;
            Ok(true)
        });
        if let Some(by) = spent_by {
            let (proposal, spent_by) = (hex::encode(id.as_bytes()), hex::encode(by));
            tracing::warn!(%proposal, %spent_by, "double spend refused");
            self.store.write(|tx| {
                let first = tx.execute(
                    "UPDATE proposals SET double_spent_at = ?2
                     WHERE id = ?1 AND double_spent_at IS NULL",
                    params![id.as_bytes(), now()],
                )?;
                if first == 1 {
                    notify(tx, &Notice::DoubleSpend { proposal, spent_by })?;
                }
                Ok(())
            })?;
        }
        // Counts and times alone: nothing that tells the spend apart.
        tracing::debug!(
            inputs = ys.len(),
            outputs = proposal.outputs().len(),
            read_us,
            verified_us,
            citable_us,
            written_us = lap(&mut at),
            "release timed"
        );
        if released? {
            tracing::info!(proposal = %hex::encode(id.as_bytes()), fee = %fee, "released");
            // Its notes spent: no held offer of one is counted, as each is
            // answered `Spent` first. Unheld offers stay counted, or the
            // answer to one would change when a note is spent.
            let mut offers = self
                .held_offers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for y in &ys {
                offers.remove(y);
            }
        }
        Ok(unlock)
    }

    /// Whether any of `ys` is spent by a proposal other than `id`. Only for
    /// an offer verified and signed by its notes' hold keys
    /// ([`Hub::offer_held`]): whether a note is spent goes to no one else.
    fn spent_by_other(&self, id: &ProposalId, ys: &[[u8; 64]]) -> Result<bool, Error> {
        self.store.read_current(|c| {
            let mut stmt = c.prepare_cached("SELECT proposal FROM spent WHERE y = ?1")?;
            for y in ys {
                let by: Option<[u8; 32]> = stmt.query_row([y], |r| r.get(0)).optional()?;
                if by.is_some_and(|by| &by != id.as_bytes()) {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// Whether each of the notes with these identities is spent: retired by
    /// a released spend, a lock or a claim on Bitcoin. For the operator and
    /// for tests: the hub serves it to no one, since anyone who knew a
    /// note's identity could learn its state. A holder is shown only
    /// evidence of her own notes ([`Hub::inquire`]).
    pub fn spent(&self, identities: &[Message]) -> Result<Vec<bool>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare_cached("SELECT 1 FROM spent WHERE y = ?1")?;
            identities
                .iter()
                .map(|message| {
                    let y = message.to_bytes();
                    Ok(stmt.exists([y])? || claims::is_claimed(c, &y)?)
                })
                .collect()
        })
    }

    /// Whether `proposal`, whose fee is below what the hub asks, is a dust
    /// donation, which the hub takes whatever its fee: a wallet's way to give
    /// it a remainder too small to pay out. A fee of 0 is no donation, for
    /// the hub records no fee of it (`count_fee` skips a zero fee) and a
    /// spend with none would be free and unrecorded. One output bounds what is scanned
    /// before the witness is verified. That output pays the hub's own address
    /// 0 msat, so the whole value of the inputs, which the witness proves
    /// balanced, is the fee the hub counts as income.
    fn is_dust_donation(&self, proposal: &Proposal) -> Result<bool, Error> {
        Ok(proposal.fee() > Msat::ZERO
            && proposal.outputs().len() == 1
            && self.pays_hub(proposal)? == Some(Msat::ZERO))
    }

    /// What `proposal`, no lock, pays the hub: its public fee.
    pub fn fee_paid(&self, proposal: &Proposal) -> Result<Msat, Error> {
        Ok(proposal.fee())
    }

    /// What `proposal` pays the hub beyond the fee the hub asks for the
    /// spend itself ([`Hub::offer`]): what it pays for something else.
    /// Nothing of one with a lock, whose branches owe their own.
    pub fn paid_beyond_fee(&self, proposal: &Proposal) -> Result<Msat, Error> {
        if proposal.lock().is_some() {
            return Ok(Msat::ZERO);
        }
        let due = self.policy.fees().spending().due(proposal.outputs().len());
        Ok(proposal.fee().saturating_sub(due))
    }

    /// Record that the hub paid `amount` out on Bitcoin for `contract`, as
    /// its operator learned it from the claim it answered or the cooperative
    /// close it signed: once for each kind, the first told kept. The ledger
    /// cannot read these amounts itself, and its totals ([`Ledger::totals`])
    /// watch for more paid out than ever issued.
    pub fn record_payout(
        &self,
        contract: &[u8; 32],
        kind: Payout,
        amount: Msat,
    ) -> Result<(), Error> {
        let kind = match kind {
            Payout::Claim => "claim",
            Payout::Fold => "fold",
        };
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO payouts (contract, kind, amount, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT DO NOTHING",
                params![contract, kind, sql(amount.msat())?, now()],
            )?;
            Ok(())
        })
    }
}

/// What a payout the hub made on Bitcoin was for ([`Hub::record_payout`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payout {
    /// A claim a holder filed.
    Claim,
    /// The cooperative close of a contract.
    Fold,
}

/// Count `fee`, the public fee of the `branch` of the proposal `id`, as the
/// hub's income, once: in the transaction that issues the branch.
pub(crate) fn count_fee(
    tx: &Savepoint<'_>,
    id: &ProposalId,
    branch: Branch,
    fee: Msat,
) -> Result<(), Error> {
    if fee.is_zero() {
        return Ok(());
    }
    let branch = match branch {
        Branch::Pay => 0,
        Branch::Refund => 1,
    };
    tx.execute(
        "INSERT INTO fees (proposal, branch, fee, at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT DO NOTHING",
        params![id.as_bytes(), branch, sql(fee.msat())?, now()],
    )?;
    Ok(())
}

/// Whether `output` was issued or reserved before, under any keyset.
fn issued(tx: &Savepoint<'_>, output: &Output) -> Result<bool, Error> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM issued WHERE commitment = ?1",
            [&output.commitment().0],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Retire the inputs of proposal `id`, a spend its contracts can cite:
/// none, or the proposal that retired one of them first. Refused if a
/// claim on Bitcoin holds one of them. The one way notes are retired by a
/// spend, so that none is retired by a spend no dispute could cite.
fn retire(
    tx: &Savepoint<'_>,
    id: &ProposalId,
    spend: &citable::Citable,
) -> Result<Option<[u8; 32]>, Error> {
    let ys = spend.ys();
    if claims::claimed(tx, ys)? {
        tracing::warn!(proposal = %hex::encode(id.as_bytes()), "a spend of claimed notes refused");
        return Err(Refusal::Spent.into());
    }
    for (position, y) in (0i64..).zip(ys) {
        let inserted = tx.execute(
            "INSERT INTO spent (y, proposal, position) VALUES (?1, ?2, ?3)
             ON CONFLICT DO NOTHING",
            params![y, id.as_bytes(), position],
        )?;
        if inserted == 0 {
            return Ok(Some(tx.query_row(
                "SELECT proposal FROM spent WHERE y = ?1",
                [y],
                |r| r.get(0),
            )?));
        }
    }
    Ok(None)
}
