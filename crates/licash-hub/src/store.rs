//! The hub's ledger, the component `ledger` of `hub.sqlite`: one SQLite
//! connection, writes committed together ([`Store::write`]), and a write
//! counter, bumped by each commit, that halts the hub if its database is
//! replaced while it runs. Other modules of the hub keep their tables in
//! the same file, as components of their own, through connections of
//! their own.
//!
//! The file is of one layout: an older version is brought to [`VERSION`]
//! at open by the [`STEPS`] from it, in one transaction; a version without
//! one, or a newer one, is refused, untouched.

use std::{
    any::Any,
    fs::{File, OpenOptions, TryLockError},
    panic::{AssertUnwindSafe, Location},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use licash_store::Kind;
use rusqlite::{Connection, OptionalExtension, Savepoint, Transaction};

use crate::Error;

pub(crate) use licash_store::now;

/// The component the ledger's tables are, and its version. 6 issues value
/// notes (`docs/value-notes.md`): notes of any amount hidden in a
/// commitment, spent by their identity `P ‖ Q`, flat fees counted in a table
/// of their own. A ledger of 5 or before holds notes of fixed denominations
/// and their unlinking: it is refused, untouched, and a hub of the build
/// that wrote it finishes it. 7 adds the early releases of locks: two
/// tables, empty for every lock settled before. 8 adds point locks: a
/// nullable `point` to `locks` (absent: a hash lock) and to `activations`
/// (absent: not read yet), which no row written before holds.
pub(crate) const COMPONENT: &str = "ledger";
pub(crate) const VERSION: i64 = 8;

/// The tables of the early releases of locks, which the fresh schema and
/// the step from 6 both make.
macro_rules! releases_ddl {
    () => {
        "
-- Each early release a lock was refunded on: the owners' signatures of her
-- Pay outputs given up, as `licash::release::Release::to_bytes` writes it.
-- Never deleted: it is evidence against any claim of what it gave up.
CREATE TABLE releases (
    id BLOB PRIMARY KEY CHECK (length(id) = 32),
    lock BLOB NOT NULL REFERENCES locks (id),
    bytes BLOB NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX releases_lock ON releases (lock);
-- Each note a release gave up, by its identity `P ‖ Q`, with that release.
CREATE TABLE released (
    y BLOB NOT NULL CHECK (length(y) = 64),
    release BLOB NOT NULL REFERENCES releases (id),
    PRIMARY KEY (y, release)
) STRICT;
"
    };
}

/// The step from 7: the columns of point locks, and the indexes that find
/// a lock or an activation by its point. Nothing is read or rewritten.
const POINT_LOCKS_DDL: &str = "
ALTER TABLE locks ADD COLUMN point BLOB CHECK (point IS NULL OR length(point) = 33);
ALTER TABLE activations ADD COLUMN point BLOB;
CREATE INDEX locks_point ON locks (point) WHERE point IS NOT NULL;
CREATE INDEX activations_point ON activations (point) WHERE point IS NOT NULL;
";

/// The steps forward to [`VERSION`], one from each version a build since
/// value notes wrote (docs/releases.md, Compatibility).
const STEPS: &[licash_store::Step] = &[
    licash_store::Step {
        from: 6,
        run: licash_store::Run::Sql(releases_ddl!()),
    },
    licash_store::Step {
        from: 7,
        run: licash_store::Run::Sql(POINT_LOCKS_DDL),
    },
];

const SCHEMA: &str = concat!(
    "
CREATE TABLE meta (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    -- Bumped by every write, and checked against the running hub's count.
    seq INTEGER NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE keysets (
    id BLOB PRIMARY KEY,
    idx INTEGER NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
) STRICT;
-- Every proposal the hub served: a grant or a lock.
CREATE TABLE proposals (
    id BLOB PRIMARY KEY,
    keyset BLOB NOT NULL REFERENCES keysets (id),
    created_at INTEGER NOT NULL,
    -- When a spend of its inputs by another proposal was first refused.
    double_spent_at INTEGER
) STRICT;
-- Offered grants. The unlock derives from the seed and the salt. Released
-- once signed: both or neither.
CREATE TABLE grants (
    id BLOB PRIMARY KEY REFERENCES proposals (id),
    offer BLOB NOT NULL,
    salt BLOB NOT NULL,
    signed BLOB,
    released_at INTEGER,
    CHECK ((signed IS NULL) = (released_at IS NULL))
) STRICT;
-- Checkpoints the terms of a lock may name.
CREATE TABLE checkpoints (
    commitment BLOB PRIMARY KEY,
    height INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    added_at INTEGER NOT NULL
) STRICT;
-- The best chain as scanned, each block linked to the one before, from
-- the first checkpoint's.
CREATE TABLE blocks (
    height INTEGER PRIMARY KEY,
    hash BLOB NOT NULL,
    prev BLOB NOT NULL
) STRICT;
-- Every activation ever scanned, in the best chain or not: a holder may
-- prove one on any chain from a checkpoint. Never deleted. Its block has no
-- row of `blocks` to refer to: one of a chain no longer the best has none.
-- `point` is the point its secret is the scalar of: empty if it is no
-- scalar, absent if not read yet (a row of before point locks, read when
-- the first point lock is admitted).
CREATE TABLE activations (
    block BLOB NOT NULL,
    txid BLOB NOT NULL,
    output INTEGER NOT NULL,
    hash BLOB NOT NULL,
    secret BLOB NOT NULL,
    height INTEGER NOT NULL,
    point BLOB,
    PRIMARY KEY (block, txid, output)
) STRICT;
CREATE INDEX activations_hash ON activations (hash);
CREATE INDEX activations_point ON activations (point) WHERE point IS NOT NULL;
-- Timed locks: their pay branch is issued on the preimage, their refund
-- branch once they expired unactivated. `own` locks spend notes the hub
-- issued itself, backed by what the caller holds (an HTLC). Settled on one
-- branch, with the time: both or neither, and a pay with its preimage.
CREATE TABLE locks (
    id BLOB PRIMARY KEY REFERENCES proposals (id),
    hash BLOB NOT NULL CHECK (length(hash) = 32),
    checkpoint BLOB NOT NULL REFERENCES checkpoints (commitment),
    expiry_height INTEGER NOT NULL,
    depth INTEGER NOT NULL,
    -- Height by which the hub answers a refund request: expiry, depth and
    -- its reaction at the time it was admitted.
    decide_by_height INTEGER NOT NULL,
    proposal BLOB NOT NULL,
    signed BLOB NOT NULL,
    certificate BLOB NOT NULL,
    -- In millisatoshis, as every amount here: known of a lock the hub makes
    -- of its own notes and of one that pays the hub alone, else hidden.
    amount INTEGER CHECK (amount IS NULL OR amount >= 0),
    own INTEGER NOT NULL CHECK (own IN (0, 1)),
    preimage BLOB,
    settled TEXT CHECK (settled IN ('pay', 'refund')),
    settled_at INTEGER,
    -- Of a point lock, its point T, paid by a scalar t with t*G = T, which
    -- is its `preimage` once known; its `hash` is then the key
    -- `locks::point_key` makes of T, which no activation's hash is.
    point BLOB CHECK (point IS NULL OR length(point) = 33),
    CHECK ((settled IS NULL) = (settled_at IS NULL)),
    CHECK (settled IS NOT 'pay' OR preimage IS NOT NULL)
) STRICT;
CREATE INDEX locks_hash ON locks (hash);
CREATE INDEX locks_point ON locks (point) WHERE point IS NOT NULL;
CREATE UNIQUE INDEX own_locks ON locks (hash) WHERE own = 1;
-- The own locks not settled yet, by expiry: those the hub may yet pay.
CREATE INDEX live_own_locks ON locks (expiry_height, id) WHERE own = 1 AND settled IS NULL;
-- Each retired input, by its identity `P ‖ Q`, with the spend that retired
-- it. A second spend of an identity is refused.
CREATE TABLE spent (
    y BLOB PRIMARY KEY CHECK (length(y) = 64),
    proposal BLOB NOT NULL REFERENCES proposals (id),
    position INTEGER NOT NULL
) STRICT;
CREATE INDEX spent_proposal ON spent (proposal, position);
-- Each output the hub issued or, without `issued_at`, reserved for a lock's
-- branch; a lock's with its issuance. A commitment is issued once under any
-- keyset, to a spend or a lock: one made again, as by an ephemeral key used
-- twice, is the same note.
CREATE TABLE issued (
    commitment BLOB PRIMARY KEY CHECK (length(commitment) = 33),
    keyset BLOB NOT NULL REFERENCES keysets (id),
    proposal BLOB NOT NULL REFERENCES proposals (id),
    position INTEGER NOT NULL,
    issued_at INTEGER,
    issuance BLOB CHECK (issuance IS NULL OR issued_at IS NOT NULL)
) STRICT;
CREATE INDEX issued_proposal ON issued (proposal, position);
-- What the hub earned: the public fee of a branch of a spend or a lock it
-- served, counted once the branch is issued. Branch 0 pays, 1 refunds.
CREATE TABLE fees (
    proposal BLOB NOT NULL REFERENCES proposals (id),
    branch INTEGER NOT NULL CHECK (branch IN (0, 1)),
    fee INTEGER NOT NULL CHECK (fee >= 0),
    at INTEGER NOT NULL,
    PRIMARY KEY (proposal, branch)
) STRICT;
-- What the hub paid out on Bitcoin, as its operator told it: a contract's
-- claims or its cooperative close, once each.
CREATE TABLE payouts (
    contract BLOB NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('claim', 'fold')),
    amount INTEGER NOT NULL CHECK (amount >= 0),
    at INTEGER NOT NULL,
    PRIMARY KEY (contract, kind)
) STRICT;
-- Payments the hub makes outside its ledger, such as over Lightning, for a
-- lock that pays it only, settled by the preimage they buy. A pending one
-- keeps its lock from a refund; a failed one refunded it. One live
-- payment per hash, which a lock's own hash is: its expiry is its lock's.
CREATE TABLE forwards (
    lock BLOB PRIMARY KEY REFERENCES locks (id),
    hash BLOB NOT NULL CHECK (length(hash) = 32),
    request TEXT NOT NULL,
    node TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount >= 0),
    state TEXT NOT NULL CHECK (state IN ('pending', 'paid', 'failed')),
    preimage BLOB,
    reason TEXT,
    created_at INTEGER NOT NULL,
    resolved_at INTEGER,
    CHECK (state <> 'pending' OR (preimage IS NULL AND reason IS NULL AND resolved_at IS NULL)),
    CHECK (state <> 'paid' OR (preimage IS NOT NULL AND resolved_at IS NOT NULL)),
    CHECK (state <> 'failed' OR (reason IS NOT NULL AND resolved_at IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX live_forwards ON forwards (hash) WHERE state IN ('pending', 'paid');
-- The notification outbox.
CREATE TABLE events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    json TEXT NOT NULL
) STRICT;
-- Each note a holder's claim on Bitcoin names, by contract, with its hold
-- key's signature of the claim: retired, spent by nothing else, and cited
-- against any other claim of it. Never deleted.
CREATE TABLE claimed (
    contract BLOB NOT NULL,
    y BLOB NOT NULL CHECK (length(y) = 64),
    context BLOB NOT NULL,
    message BLOB NOT NULL,
    sig BLOB NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (contract, y)
) STRICT;
CREATE INDEX claimed_y ON claimed (y);
",
    releases_ddl!()
);

/// The locks holders' claims showed the hub, a component of their own
/// beside the ledger's: a hub's file of before it has none, which says
/// that none was shown it since, and nothing of the claims read before.
/// Made empty the first time such a file is opened, and no work with it.
pub(crate) const SHOWN: &str = "shown";
pub(crate) const SHOWN_VERSION: i64 = 1;

const SHOWN_SCHEMA: &str = "
-- Each lock of her own notes that the hub never served and a holder's
-- claim on Bitcoin took the refund of, as its filing showed it, signed by
-- the owners of the notes it spends: the evidence of that spend, as cited
-- against any other claim of them. Never deleted, never settled.
CREATE TABLE shown_locks (
    id BLOB PRIMARY KEY,
    keyset BLOB NOT NULL,
    contract BLOB NOT NULL,
    evidence BLOB NOT NULL,
    at INTEGER NOT NULL
) STRICT;
-- Each note such a claim gave up by its lock alone, its hold key having
-- signed nothing: retired, spent by nothing else, with the first lock
-- shown of it.
CREATE TABLE shown_inputs (
    y BLOB PRIMARY KEY CHECK (length(y) = 64),
    lock BLOB NOT NULL REFERENCES shown_locks (id)
) STRICT;
";

/// The grants not yet released, indexed apart, a component of its own
/// beside the ledger's: so that those left unreleased a day are found
/// among them alone, not among every grant ever made, the ledger held
/// meanwhile. A file of before has none: made when it is opened, from the
/// grants' rows, which their blobs are not read for.
pub(crate) const UNRELEASED: &str = "unreleased";
pub(crate) const UNRELEASED_VERSION: i64 = 1;

const UNRELEASED_SCHEMA: &str = "
CREATE INDEX IF NOT EXISTS unreleased_grants ON grants (id) WHERE released_at IS NULL;
";

/// The grants made before `?1` and never released nor refused as a double
/// spend: found by [`UNRELEASED`]'s index.
pub(crate) const UNRELEASED_BEFORE: &str = "
SELECT g.id FROM grants g JOIN proposals p ON p.id = g.id
WHERE g.released_at IS NULL AND p.double_spent_at IS NULL AND p.created_at < ?1";

/// The unlock of each grant released, a component of its own beside the
/// ledger's: kept, not derived from the hub's seed again, so that a copy
/// of the ledger without the seed cites a released spend against a claim
/// as the hub does. No secret: its payee has it from the release on. A
/// ledger with these tables holds the unlock of every grant released;
/// one without is of a hub of before, whose first start with its seed
/// makes and fills them in one transaction ([`unlocks_in`]).
pub(crate) const UNLOCKS: &str = "unlocks";
pub(crate) const UNLOCKS_VERSION: i64 = 1;

const UNLOCKS_SCHEMA: &str = "
-- The unlock of the grant `id`, written in the transaction that releases
-- it. Never deleted: a released grant is not.
CREATE TABLE released_unlocks (
    id BLOB PRIMARY KEY,
    unlock BLOB NOT NULL
) STRICT;
";

/// The permanent ledger fields of a released payment.
pub struct ReleasedPayment {
    pub keyset: Vec<u8>,
    pub signed: Vec<u8>,
    pub unlock: Vec<u8>,
}

/// Look up a release in the inbox's transaction. A standalone inbox
/// without the ledger and its unlocks has no releases to reference.
pub fn released_payment(
    conn: &Connection,
    id: &[u8; 32],
) -> Result<Option<ReleasedPayment>, licash_store::Error> {
    let ledger = licash_store::component_version(conn, COMPONENT)? == Some(VERSION);
    let unlocks = licash_store::component_version(conn, UNLOCKS)? == Some(UNLOCKS_VERSION);
    if !(ledger && unlocks) {
        return Ok(None);
    }
    let released = conn
        .query_row(
            "SELECT p.keyset, g.signed, u.unlock FROM grants g
             JOIN proposals p ON p.id = g.id JOIN released_unlocks u ON u.id = g.id
             WHERE g.id = ?1 AND g.signed IS NOT NULL",
            [id],
            |r| {
                Ok(ReleasedPayment {
                    keyset: r.get(0)?,
                    signed: r.get(1)?,
                    unlock: r.get(2)?,
                })
            },
        )
        .optional()?;
    Ok(released)
}

/// The notes the hub issued its operator's payees against what it lent
/// ([`crate::Hub::mint`]), a component of its own beside the ledger's: a
/// file of before has none, made empty when it is opened, for no release
/// before minted so.
pub(crate) const MINTED: &str = "minted";
pub(crate) const MINTED_VERSION: i64 = 1;

const MINTED_SCHEMA: &str = "
-- Each own lock the hub minted for its operator, written in the
-- transaction that locks it, with the preimage that settles it. Never
-- deleted: what it minted counts against what it may mint, for good.
CREATE TABLE minted (
    hash BLOB PRIMARY KEY,
    lock BLOB NOT NULL UNIQUE,
    amount INTEGER NOT NULL,
    preimage BLOB NOT NULL,
    at INTEGER NOT NULL
) STRICT;
";

/// The locks of the terms of a Bitcoin transaction, a component of their
/// own beside the ledger's: a file of before has none, made empty when it is
/// opened, for no release before admitted one. A hash lock stays in `locks`,
/// untouched, which no query of it reads a transaction lock's row from.
pub(crate) const TX_LOCKS: &str = "tx_locks";
pub(crate) const TX_LOCKS_VERSION: i64 = 1;

const TX_LOCKS_SCHEMA: &str = "
-- A lock that pays on the transaction `txid` (`transaction`, its bytes
-- without witnesses) and refunds on a conflict of it, as the hub holds it,
-- settled on one branch with the time: both or neither.
CREATE TABLE tx_locks (
    id BLOB PRIMARY KEY REFERENCES proposals (id),
    txid BLOB NOT NULL CHECK (length(txid) = 32),
    checkpoint BLOB NOT NULL REFERENCES checkpoints (commitment),
    start_height INTEGER NOT NULL,
    expiry_height INTEGER NOT NULL,
    depth INTEGER NOT NULL,
    -- Height by which the hub decides it: expiry, depth and its reaction.
    decide_by_height INTEGER NOT NULL,
    -- The most bytes of a transaction its contracts read when it was admitted:
    -- what a conflict may take to be cited.
    max_bytes INTEGER NOT NULL,
    transaction_bytes BLOB NOT NULL,
    proposal BLOB NOT NULL,
    signed BLOB NOT NULL,
    certificate BLOB NOT NULL,
    amount INTEGER CHECK (amount IS NULL OR amount >= 0),
    settled TEXT CHECK (settled IN ('pay', 'refund')),
    settled_at INTEGER,
    CHECK ((settled IS NULL) = (settled_at IS NULL))
) STRICT;
CREATE INDEX tx_locks_expiry ON tx_locks (expiry_height);
-- The outpoints the transaction spends, to find a conflict of it in a block.
CREATE TABLE tx_lock_inputs (
    lock BLOB NOT NULL REFERENCES tx_locks (id),
    prev_txid BLOB NOT NULL,
    prev_vout INTEGER NOT NULL,
    PRIMARY KEY (lock, prev_txid, prev_vout)
) STRICT, WITHOUT ROWID;
-- What the scan saw of a lock's window: the transaction itself
-- (`included`) or another that spends one of its inputs (`conflict`), in a
-- block of the best chain, with the evidence of it the hub cites. Chain
-- facts, unlike activations: deleted when a rewind takes their block.
CREATE TABLE tx_sightings (
    lock BLOB NOT NULL REFERENCES tx_locks (id),
    kind TEXT NOT NULL CHECK (kind IN ('included', 'conflict')),
    height INTEGER NOT NULL,
    block BLOB NOT NULL,
    txid BLOB NOT NULL,
    evidence BLOB NOT NULL,
    PRIMARY KEY (lock, kind, block, txid)
) STRICT;
CREATE INDEX tx_sightings_height ON tx_sightings (height);
";

/// The lock requests the hub voided ([`crate::Hub::void_lock`]), a component
/// of their own beside the ledger's: a file of before has none, made empty
/// when it is opened, for no release before voided one. It touches no row
/// of the ledger, and the ledger's version stays.
pub(crate) const VOIDED: &str = "voided";
pub(crate) const VOIDED_VERSION: i64 = 1;

const VOIDED_SCHEMA: &str = "
-- A lock request the hub never admitted, whose refund branch it issued at
-- once, as its owners signed it: kept as signed, and cited against any claim
-- of the notes it retired. Never deleted. A request of an id in this table
-- is never admitted as a lock.
CREATE TABLE voided (
    id BLOB PRIMARY KEY REFERENCES proposals (id),
    signed BLOB NOT NULL,
    voided_at INTEGER NOT NULL
) STRICT;
";

/// The notices of point and signature locks ([`crate::Hub::post_notice`]), a
/// component of its own beside the ledger's: a file of before has none, made
/// empty when it is opened, and nothing is scanned or filled into it. It
/// reads no keyset, and of the ledger only the settlement, expiry and depth
/// of a notice's lock, to refuse a notice of a dead lock and delete those
/// of locks settled or expired at depth: its sequence numbers only grow, as
/// `AUTOINCREMENT` keeps them, deletions included, and each opening raises
/// them above the clock (`notices::start_numbers`).
pub(crate) const NOTICES: &str = "notices";
pub(crate) const NOTICES_VERSION: i64 = 1;

const NOTICES_SCHEMA: &str = "
CREATE TABLE notices (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id BLOB NOT NULL UNIQUE CHECK (length(id) = 32),
    ephemeral BLOB NOT NULL UNIQUE CHECK (length(ephemeral) = 33),
    sealed BLOB NOT NULL CHECK (length(sealed) = 1536),
    signature BLOB NOT NULL CHECK (length(signature) = 64)
) STRICT;
";

/// The hub's service each spend paid for ([`crate::Hub::release_for`]), a
/// component of its own beside the ledger's: a file of before has none, made
/// empty when it is opened, so that no spend released before is taken. It
/// touches no row of the ledger, and the ledger's version stays. The service
/// names are the callers', kept as given. Never deleted.
pub(crate) const PAID_FOR: &str = "paid_for";
pub(crate) const PAID_FOR_VERSION: i64 = 1;

const PAID_FOR_SCHEMA: &str = "
-- The service a spend was taken as payment for, once, by the first to ask.
CREATE TABLE paid_for (
    proposal BLOB PRIMARY KEY,
    service TEXT NOT NULL
) STRICT;
";

/// The settlement of signature locks and the signatures scanned for them, a
/// component of its own beside the ledger's: a file of before has none, made
/// empty when it is opened, for no release before admitted a signature lock.
/// A signature lock's row of `locks` is never settled itself, which would
/// need a preimage it has none of: its settlement is kept here.
pub(crate) const SIGNATURE_LOCKS: &str = "signature_locks";
pub(crate) const SIGNATURE_LOCKS_VERSION: i64 = 1;

const SIGNATURE_LOCKS_SCHEMA: &str = "
-- The extension of each signature lock's row of `locks`: its terms, the
-- signature once known (shown by its payee or by an activation in its
-- window) and the branch it was settled on, with the time: both or neither,
-- and a pay with its signature.
CREATE TABLE signature_locks (
    id BLOB PRIMARY KEY REFERENCES locks (id),
    terms BLOB NOT NULL,
    signature BLOB CHECK (signature IS NULL OR length(signature) = 64),
    settled TEXT CHECK (settled IN ('pay', 'refund')),
    settled_at INTEGER,
    CHECK ((settled IS NULL) = (settled_at IS NULL)),
    CHECK (settled IS NOT 'pay' OR signature IS NOT NULL)
) STRICT;
-- Every signature an activation output was scanned to publish, in the best
-- chain or not, whichever lock it signs for, if any: never deleted, as
-- `activations` is.
CREATE TABLE signature_activations (
    block BLOB NOT NULL,
    txid BLOB NOT NULL,
    output INTEGER NOT NULL,
    height INTEGER NOT NULL,
    signature BLOB NOT NULL CHECK (length(signature) = 64),
    PRIMARY KEY (block, txid, output)
) STRICT;
CREATE INDEX signature_activations_height ON signature_activations (height);
-- Each activation that published the signature a lock's terms require of
-- its proposal, by the lock and the height it was scanned at. Never deleted.
CREATE TABLE signature_records (
    proposal BLOB NOT NULL REFERENCES signature_locks (id),
    block BLOB NOT NULL,
    txid BLOB NOT NULL,
    output INTEGER NOT NULL,
    height INTEGER NOT NULL,
    signature BLOB NOT NULL CHECK (length(signature) = 64),
    PRIMARY KEY (proposal, block, txid, output)
) STRICT;
CREATE INDEX signature_records_height ON signature_records (proposal, height);
";

/// Make the unlocks' tables in `tx` unless the file has them: whether it
/// made them, for the hub to fill them in `tx` with the unlock of each
/// grant it released before. Another version of them is refused.
pub(crate) fn unlocks_in(tx: &Connection) -> Result<bool, Error> {
    let made = licash_store::component_version(tx, UNLOCKS)
        .map_err(setup)?
        .is_none();
    licash_store::component_in(tx, UNLOCKS, UNLOCKS_VERSION, UNLOCKS_SCHEMA).map_err(setup)?;
    Ok(made)
}

/// The most writes committed together: past it, the batch is committed
/// with the write that filled it, those waiting to write after it.
pub(crate) const MAX_BATCH: usize = 64;

/// The longest a batch stays open past its first write's end: a write
/// ending past it commits it, those waiting to write after it.
pub(crate) const BATCH_TIME: Duration = Duration::from_millis(10);

pub(crate) struct Store {
    inner: Mutex<Inner>,
    /// The writes asked and not yet run: while any is, the batch open is
    /// left for it to commit ([`Store::write`]).
    pending: AtomicUsize,
    /// The write count of the batch committed last, for those waiting on
    /// theirs ([`Store::settled`]), woken by `done`, as on a halt.
    committed: Mutex<i64>,
    done: Condvar,
    /// [`BATCH_TIME`], but in tests.
    batch_time: Duration,
    halted: AtomicBool,
    /// Held for the life of the hub: one hub per database.
    _lock: File,
}

struct Inner {
    conn: Connection,
    /// The write count: the open batch's, else the batch committed last's.
    seq: i64,
    open: Option<Batch>,
}

/// The writes run in the transaction open, not yet committed, since the
/// first ended.
struct Batch {
    writes: usize,
    since: Instant,
}

/// How a write ran in its batch ([`Store::run`]).
enum Ran<T> {
    Done(Result<T, Error>),
    /// Its op panicked: undone, the panic resumed once the batch is left.
    Panicked(Box<dyn Any + Send>),
    /// The batch can't be committed: the ledger contradicts itself, or
    /// its transaction is gone.
    Broken(String),
}

/// A write counted in [`Store::pending`] until it ran, or failed first.
struct Pending<'a>(Option<&'a AtomicUsize>);

impl<'a> Pending<'a> {
    fn new(pending: &'a AtomicUsize) -> Self {
        pending.fetch_add(1, Ordering::SeqCst);
        Pending(Some(pending))
    }

    /// Counted no more: how many writes are pending still.
    fn ran(mut self) -> usize {
        let pending = self.0.take().expect("counted until it ran");
        pending.fetch_sub(1, Ordering::SeqCst) - 1
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if let Some(pending) = self.0.take() {
            pending.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Store {
    /// A new ledger in a new file at `path`, filled by `init` in the
    /// transaction that creates the schema. On an error nothing is left
    /// behind.
    pub(crate) fn create(
        path: &Path,
        init: impl FnOnce(&Transaction<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut conn = licash_store::create(path, Kind::Hub).map_err(setup)?;
        let created = licash_store::write(&mut conn, |tx| {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(setup)?;
            licash_store::component_in(tx, SHOWN, SHOWN_VERSION, SHOWN_SCHEMA).map_err(setup)?;
            licash_store::component_in(tx, UNRELEASED, UNRELEASED_VERSION, UNRELEASED_SCHEMA)
                .map_err(setup)?;
            licash_store::component_in(tx, MINTED, MINTED_VERSION, MINTED_SCHEMA).map_err(setup)?;
            licash_store::component_in(tx, TX_LOCKS, TX_LOCKS_VERSION, TX_LOCKS_SCHEMA)
                .map_err(setup)?;
            licash_store::component_in(tx, VOIDED, VOIDED_VERSION, VOIDED_SCHEMA).map_err(setup)?;
            licash_store::component_in(
                tx,
                SIGNATURE_LOCKS,
                SIGNATURE_LOCKS_VERSION,
                SIGNATURE_LOCKS_SCHEMA,
            )
            .map_err(setup)?;
            licash_store::component_in(tx, NOTICES, NOTICES_VERSION, NOTICES_SCHEMA)
                .map_err(setup)?;
            licash_store::component_in(tx, PAID_FOR, PAID_FOR_VERSION, PAID_FOR_SCHEMA)
                .map_err(setup)?;
            // Nothing released yet: every unlock kept from the first.
            unlocks_in(tx)?;
            tx.execute(
                "INSERT INTO meta (one, seq, created_at) VALUES (1, 0, ?1)",
                [now()],
            )?;
            init(tx)
        });
        if created.is_err() {
            drop(conn);
            for file in [
                path.to_owned(),
                suffixed(path, "-wal"),
                suffixed(path, "-shm"),
            ] {
                let _ = std::fs::remove_file(file);
            }
        }
        created
    }

    /// The ledger at `path`, as [`Store::create`] made it, locked
    /// ([`lock`]).
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        if !path.is_file() {
            return Err(Error::Setup(format!(
                "no hub database at {}",
                path.display()
            )));
        }
        let lock = lock(path)?;
        let mut conn = licash_store::open(path, Kind::Hub).map_err(setup)?;
        licash_store::step_forward(&mut conn, COMPONENT, VERSION, STEPS).map_err(setup)?;
        check_version(&conn)?;
        // A file of before claims showed locks: the tables, empty.
        licash_store::component(&mut conn, SHOWN, SHOWN_VERSION, SHOWN_SCHEMA).map_err(setup)?;
        licash_store::component(&mut conn, UNRELEASED, UNRELEASED_VERSION, UNRELEASED_SCHEMA)
            .map_err(setup)?;
        // A file of before minted nothing: the table, empty.
        licash_store::component(&mut conn, MINTED, MINTED_VERSION, MINTED_SCHEMA).map_err(setup)?;
        // A file of before admitted no transaction lock: the tables, empty.
        licash_store::component(&mut conn, TX_LOCKS, TX_LOCKS_VERSION, TX_LOCKS_SCHEMA)
            .map_err(setup)?;
        // A file of before voided no lock request: the table, empty.
        licash_store::component(&mut conn, VOIDED, VOIDED_VERSION, VOIDED_SCHEMA).map_err(setup)?;
        // A file of before admitted no signature lock: the tables, empty.
        licash_store::component(
            &mut conn,
            SIGNATURE_LOCKS,
            SIGNATURE_LOCKS_VERSION,
            SIGNATURE_LOCKS_SCHEMA,
        )
        .map_err(setup)?;
        // A file of before kept no notice: the table, empty.
        licash_store::component(&mut conn, NOTICES, NOTICES_VERSION, NOTICES_SCHEMA)
            .map_err(setup)?;
        // A file of before took no spend for a service: the table, empty.
        licash_store::component(&mut conn, PAID_FOR, PAID_FOR_VERSION, PAID_FOR_SCHEMA)
            .map_err(setup)?;
        let seq = conn.query_row("SELECT seq FROM meta", [], |r| r.get(0))?;
        Ok(Self {
            inner: Mutex::new(Inner {
                conn,
                seq,
                open: None,
            }),
            pending: AtomicUsize::new(0),
            committed: Mutex::new(seq),
            done: Condvar::new(),
            batch_time: BATCH_TIME,
            halted: AtomicBool::new(false),
            _lock: lock,
        })
    }

    /// Run `op` in a savepoint of its own, in the batch of writes open
    /// (an IMMEDIATE transaction, begun if none is), and answer once its
    /// batch is committed: `op`'s error undoes its own writes alone, and
    /// is answered once its batch is committed too, as it may have read
    /// those of others in it; its panic undoes them alike, resumed at
    /// once. The write ending with no other asked, or at [`MAX_BATCH`] or
    /// [`BATCH_TIME`] past the batch's first, commits the batch, with one
    /// fsync for all of them; others wait for it. Those asked while it
    /// commits make the next batch.
    ///
    /// An [`Error::Halted`] from `op`, a batch whose transaction ends
    /// under it or fails to commit, or a database whose write count is
    /// not this hub's halts the hub, the batch rolled back and every write
    /// in it answered halted: none was answered yet, and one read in it
    /// may have told of any.
    ///
    /// Told at debug level, as `ledger written` (target
    /// `licash_hub::ledger`): where it was asked from, how long it waited
    /// for the ledger, ran, took to commit its batch and waited for
    /// another write to commit it, in µs (`waited_us`, `ran_us`,
    /// `committed_us`, `settled_us`), and the writes of the batch it
    /// committed, if it did (`batch`).
    #[track_caller]
    pub(crate) fn write<T>(
        &self,
        op: impl FnOnce(&Savepoint<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (at, asked) = (Location::caller(), Instant::now());
        let pending = Pending::new(&self.pending);
        let mut inner = self.lock()?;
        // Counted no more before the ledger is let go of, on any return:
        // a batch is left open only while a write counted will commit it.
        let pending = pending;
        let waited = asked.elapsed();
        // A write of this thread's open on another connection of the file
        // would wait for itself: refused at once in debug builds.
        let _held = licash_store::hold(&inner.conn);
        if inner.open.is_none() {
            self.begin(&mut inner)?;
        }
        let epoch = inner.seq;
        let ran = run(&mut inner.conn, op);
        let ran_us = asked.elapsed() - waited;
        let left = pending.ran();
        if let Ran::Broken(why) = ran {
            return Err(self.fail(&mut inner, &why));
        }
        let batch = inner.open.as_mut().expect("open while it ran");
        if batch.writes == 0 {
            batch.since = Instant::now();
        }
        batch.writes += 1;
        let writes = batch.writes;
        let commits = left == 0 || writes >= MAX_BATCH || batch.since.elapsed() >= self.batch_time;
        let before = Instant::now();
        let settled = if commits {
            let committed = self.commit(&mut inner);
            drop(inner);
            committed
        } else {
            drop(inner);
            match ran {
                // Its writes undone: nothing of it to wait for.
                Ran::Panicked(_) => Ok(()),
                _ => self.settled(epoch),
            }
        };
        let (committed_us, settled_us) = match commits {
            true => (before.elapsed(), Duration::ZERO),
            false => (Duration::ZERO, before.elapsed()),
        };
        tracing::debug!(
            target: "licash_hub::ledger",
            %at,
            waited_us = waited.as_micros() as u64,
            ran_us = ran_us.as_micros() as u64,
            committed_us = committed_us.as_micros() as u64,
            settled_us = settled_us.as_micros() as u64,
            batch = if commits { writes as u64 } else { 0 },
            "ledger written"
        );
        match ran {
            Ran::Done(value) => settled.and(value),
            Ran::Panicked(panic) => std::panic::resume_unwind(panic),
            Ran::Broken(_) => unreachable!("failed before"),
        }
    }

    /// Begin a batch in `inner`, its write count bumped.
    fn begin(&self, inner: &mut Inner) -> Result<(), Error> {
        inner.conn.execute_batch("BEGIN IMMEDIATE")?;
        let bumped = inner
            .conn
            .execute("UPDATE meta SET seq = seq + 1 WHERE seq = ?1", [inner.seq]);
        if !matches!(bumped, Ok(1)) {
            let _ = inner.conn.execute_batch("ROLLBACK");
        }
        match bumped {
            Ok(1) => {}
            Ok(_) => return Err(self.halt("the database changed under the running hub")),
            Err(e) => return Err(e.into()),
        }
        inner.seq += 1;
        inner.open = Some(Batch {
            writes: 0,
            since: Instant::now(),
        });
        Ok(())
    }

    /// Commit the batch open in `inner`, telling those waiting on it.
    fn commit(&self, inner: &mut Inner) -> Result<(), Error> {
        if let Err(e) = inner.conn.execute_batch("COMMIT") {
            return Err(self.fail(inner, &format!("the ledger failed to commit: {e}")));
        }
        inner.open = None;
        *self
            .committed
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = inner.seq;
        self.done.notify_all();
        Ok(())
    }

    /// Once the batch of write count `epoch` is committed: halted if it
    /// never is.
    fn settled(&self, epoch: i64) -> Result<(), Error> {
        let committed = self
            .committed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let committed = self
            .done
            .wait_while(committed, |c| *c < epoch && !self.halted())
            .unwrap_or_else(PoisonError::into_inner);
        match *committed >= epoch {
            true => Ok(()),
            false => Err(Error::Halted),
        }
    }

    /// Run `op` on the ledger, answered once what it read is committed:
    /// the batch open as it ran, if any. Told as [`Self::write`] is, as
    /// `ledger read`, with no commit.
    #[track_caller]
    pub(crate) fn read<T>(
        &self,
        op: impl FnOnce(&Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (at, asked) = (Location::caller(), Instant::now());
        let inner = self.lock()?;
        let waited = asked.elapsed();
        let open = inner.open.as_ref().map(|_| inner.seq);
        let value = op(&inner.conn);
        drop(inner);
        read_told(at, asked, waited);
        if let Some(epoch) = open {
            self.settled(epoch)?;
        }
        value
    }

    /// [`Self::read`], halting the hub as [`Self::write`] would should the
    /// database's write count not be this hub's: for a refusal made on a
    /// read alone, which must not answer from a database changed under it.
    #[track_caller]
    pub(crate) fn read_current<T>(
        &self,
        op: impl FnOnce(&Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (at, asked) = (Location::caller(), Instant::now());
        let mut inner = self.lock()?;
        let waited = asked.elapsed();
        let seq: i64 = inner
            .conn
            .query_row("SELECT seq FROM meta", [], |r| r.get(0))?;
        if seq != inner.seq {
            return Err(self.fail(&mut inner, "the database changed under the running hub"));
        }
        let open = inner.open.as_ref().map(|_| inner.seq);
        let value = op(&inner.conn);
        drop(inner);
        read_told(at, asked, waited);
        if let Some(epoch) = open {
            self.settled(epoch)?;
        }
        value
    }

    pub(crate) fn halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, Error> {
        // A panic under the ledger, but in a write's op, is a read's: the
        // batch open, if any, as it was, its writer counted to commit it.
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if self.halted() {
            return Err(Error::Halted);
        }
        Ok(inner)
    }

    /// Halt the hub, the batch open in `inner` rolled back.
    fn fail(&self, inner: &mut Inner, why: &str) -> Error {
        if inner.open.take().is_some() {
            let _ = inner.conn.execute_batch("ROLLBACK");
        }
        self.halt(why)
    }

    /// Halt the hub, those waiting on a batch told. With no batch open.
    fn halt(&self, why: &str) -> Error {
        self.halted.store(true, Ordering::SeqCst);
        tracing::error!("{why}: the hub serves nothing more");
        let _committed = self
            .committed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.done.notify_all();
        Error::Halted
    }
}

/// `op` run in a savepoint of `conn`'s open batch, released if it
/// succeeds, else rolled back to.
fn run<T>(conn: &mut Connection, op: impl FnOnce(&Savepoint<'_>) -> Result<T, Error>) -> Ran<T> {
    let ran = Savepoint::with_name(conn, "write").map(|savepoint| {
        let value = std::panic::catch_unwind(AssertUnwindSafe(|| op(&savepoint)));
        let ended = match value {
            Ok(Ok(_)) => savepoint.commit(),
            // Rolled back to, and released.
            _ => savepoint.finish(),
        };
        (value, ended)
    });
    if conn.is_autocommit() {
        return Ran::Broken("the ledger's transaction ended under it".into());
    }
    match ran {
        Ok((Ok(Err(Error::Halted)), _)) => Ran::Broken("the ledger contradicts itself".into()),
        Ok((_, Err(e))) => Ran::Broken(format!("a write to the ledger failed to end: {e}")),
        Ok((Ok(value), Ok(()))) => Ran::Done(value),
        Ok((Err(panic), Ok(()))) => Ran::Panicked(panic),
        // None begun: the batch as it was.
        Err(e) => Ran::Done(Err(e.into())),
    }
}

/// A read of the ledger asked at `at` told: how long it waited for the
/// ledger and ran.
fn read_told(at: &Location<'_>, asked: Instant, waited: Duration) {
    tracing::debug!(
        target: "licash_hub::ledger",
        %at,
        waited_us = waited.as_micros() as u64,
        ran_us = (asked.elapsed() - waited).as_micros() as u64,
        "ledger read"
    );
}

/// A connection to the ledger at `path` that cannot write it.
pub(crate) fn inspect(path: &Path) -> Result<Connection, Error> {
    let conn = licash_store::inspect(path, Kind::Hub)
        .map_err(setup)?
        .ok_or_else(|| Error::Setup(format!("no hub database at {}", path.display())))?;
    check_version(&conn)?;
    Ok(conn)
}

fn check_version(conn: &Connection) -> Result<(), Error> {
    match licash_store::component_version(conn, COMPONENT).map_err(setup)? {
        Some(VERSION) => Ok(()),
        Some(v) if v < VERSION => Err(Error::Setup(format!(
            "database schema {v}, this hub reads {VERSION}: a ledger of a hub before value \
             notes, left as it is. A hub of the build that wrote it must finish it: run that \
             build until its contracts close, then make a hub anew with init in a new data \
             directory (docs/value-notes.md)"
        ))),
        Some(v) => Err(Error::Setup(format!(
            "database schema {v}, this hub reads {VERSION}"
        ))),
        None => Err(Error::Setup("no ledger in the hub's database".into())),
    }
}

pub(crate) fn setup(e: licash_store::Error) -> Error {
    match e {
        licash_store::Error::Sqlite(e) => e.into(),
        e => Error::Setup(e.to_string()),
    }
}

pub(crate) fn setup_io(path: &Path, e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::AlreadyExists {
        Error::Setup(format!("{} exists", path.display()))
    } else {
        e.into()
    }
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The lock of the ledger at `path`, held while it is open: refused while
/// a hub holds it. One lock per file, by whatever path the hub is given.
pub(crate) fn lock(path: &Path) -> Result<std::fs::File, Error> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(suffixed(&path.canonicalize()?, ".lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(Error::Setup(format!(
            "another hub is running on {}",
            path.display()
        ))),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use super::*;

    fn made() -> (tempfile::TempDir, PathBuf, Arc<Store>) {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        crate::Hub::init(&seed, &db).unwrap();
        let mut store = Store::open(&db).unwrap();
        // Batches cut by their writes alone, however slowly they run.
        store.batch_time = Duration::from_secs(3600);
        (dir, db, Arc::new(store))
    }

    /// The write count and the events kept, as another connection sees
    /// them: what is committed.
    fn committed(db: &Path) -> (i64, Vec<String>) {
        let conn = Connection::open(db).unwrap();
        let seq = conn
            .query_row("SELECT seq FROM meta", [], |r| r.get(0))
            .unwrap();
        let mut kinds = conn
            .prepare("SELECT kind FROM events ORDER BY seq")
            .unwrap();
        let kinds = kinds.query_map([], |r| r.get(0)).unwrap();
        (seq, kinds.collect::<Result<_, _>>().unwrap())
    }

    fn event(tx: &Connection, kind: &str) -> Result<(), Error> {
        tx.execute(
            "INSERT INTO events (at, kind, json) VALUES (0, ?1, '{}')",
            [kind],
        )?;
        Ok(())
    }

    /// Once `store` has `n` writes asked and not yet run.
    fn pending(store: &Store, n: usize) {
        let until = Instant::now() + Duration::from_secs(10);
        while store.pending.load(Ordering::SeqCst) != n {
            assert!(Instant::now() < until, "never {n} pending");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// `op` written on a thread of its own, once it began running.
    fn writing<T: Send + 'static>(
        store: &Arc<Store>,
        op: impl FnOnce(&Store, &Savepoint<'_>) -> Result<T, Error> + Send + 'static,
    ) -> thread::JoinHandle<Result<T, Error>> {
        let (began, running) = std::sync::mpsc::channel();
        let ran = store.clone();
        let writing = thread::spawn(move || {
            ran.write(|tx| {
                began.send(()).unwrap();
                op(&ran, tx)
            })
        });
        running.recv().unwrap();
        writing
    }

    /// Writes asked while one runs are committed with it, in one batch: the
    /// write count bumped once, each answered once it is committed.
    #[test]
    fn writes_asked_together_are_committed_together() {
        let (_dir, db, store) = made();
        let (seq, _) = committed(&db);
        let first = writing(&store, |store, tx| {
            pending(store, 1 + 8);
            event(tx, "first")
        });
        let others: Vec<_> = (0..8)
            .map(|_| {
                let store = store.clone();
                thread::spawn(move || store.write(|tx| event(tx, "other")))
            })
            .collect();
        first.join().unwrap().unwrap();
        for other in others {
            other.join().unwrap().unwrap();
        }
        let (now, kinds) = committed(&db);
        assert_eq!(now, seq + 1);
        assert_eq!(kinds.len(), 9);
        // Alone, each is a batch of its own.
        store.write(|tx| event(tx, "alone")).unwrap();
        assert_eq!(committed(&db).0, seq + 2);
    }

    /// A write refused in a batch undoes its own writes alone; a write
    /// after another in its batch sees its rows, as a spend after another
    /// of the same note would, and is refused on them.
    #[test]
    fn a_refusal_in_a_batch_undoes_itself_alone() {
        let (_dir, db, store) = made();
        let insert = |tx: &Connection, kind: &str| -> Result<(), Error> {
            tx.execute(
                "INSERT INTO events (seq, at, kind, json) VALUES (1000, 0, ?1, '{}')",
                [kind],
            )?;
            Ok(())
        };
        let first = writing(&store, move |store, tx| {
            pending(store, 2);
            insert(tx, "first")
        });
        let second = store.write(|tx| {
            event(tx, "undone")?;
            insert(tx, "second")
        });
        assert!(matches!(second, Err(Error::Storage(_))), "{second:?}");
        first.join().unwrap().unwrap();
        assert_eq!(committed(&db).1, ["first"]);
        assert!(!store.halted());
    }

    /// A write halting the hub in a batch rolls the batch back, every write
    /// in it answered halted.
    #[test]
    fn a_halt_in_a_batch_undoes_it_all() {
        let (_dir, db, store) = made();
        let before = committed(&db);
        let first = writing(&store, |store, tx| {
            pending(store, 2);
            event(tx, "first")
        });
        let second = store.write(|tx| {
            event(tx, "second")?;
            Err::<(), _>(Error::Halted)
        });
        assert!(matches!(second, Err(Error::Halted)));
        assert!(matches!(first.join().unwrap(), Err(Error::Halted)));
        assert!(store.halted());
        assert_eq!(committed(&db), before);
        assert!(matches!(store.read(|_| Ok(())), Err(Error::Halted)));
    }

    /// A batch whose transaction ends under it halts the hub alike.
    #[test]
    fn a_batch_ended_under_it_halts() {
        let (_dir, db, store) = made();
        let before = committed(&db);
        let first = writing(&store, |store, tx| {
            pending(store, 2);
            event(tx, "first")
        });
        let second = store.write(|tx| Ok(tx.execute_batch("ROLLBACK")?));
        assert!(matches!(second, Err(Error::Halted)), "{second:?}");
        assert!(matches!(first.join().unwrap(), Err(Error::Halted)));
        assert_eq!(committed(&db), before);
    }

    /// A write panicking in a batch undoes its own writes alone, the batch
    /// committed and the panic resumed.
    #[test]
    fn a_panic_in_a_batch_undoes_itself_alone() {
        let (_dir, db, store) = made();
        let first = writing(&store, |store, tx| {
            pending(store, 2);
            event(tx, "first")
        });
        let panicking = store.clone();
        let second = thread::spawn(move || {
            panicking.write(|tx| -> Result<(), Error> {
                event(tx, "second")?;
                panic!("a write's bug");
            })
        });
        assert!(second.join().is_err());
        first.join().unwrap().unwrap();
        assert_eq!(committed(&db).1, ["first"]);
        assert!(!store.halted());
        store.write(|tx| event(tx, "after")).unwrap();
        assert_eq!(committed(&db).1, ["first", "after"]);
    }

    /// A read between the writes of a batch sees them, and is answered
    /// once they are committed, not before: what it tells is durable. The
    /// write count checked meanwhile is the batch's.
    #[test]
    fn a_read_in_a_batch_is_answered_once_it_is_committed() {
        let (_dir, db, store) = made();
        // A write asked, not yet run: the batch is left open for it.
        let coming = Pending::new(&store.pending);
        let first = writing(&store, |_, tx| event(tx, "first"));
        pending(&store, 1);
        let reading = |current: bool| {
            let (read, reads) = std::sync::mpsc::channel();
            let store = store.clone();
            let reading = thread::spawn(move || {
                let count = |c: &Connection| -> Result<i64, Error> {
                    let count = c.query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
                    read.send(()).unwrap();
                    Ok(count)
                };
                match current {
                    true => store.read_current(count),
                    false => store.read(count),
                }
            });
            reads.recv().unwrap();
            reading
        };
        let (read, current) = (reading(false), reading(true));
        thread::sleep(Duration::from_millis(50));
        assert!(!first.is_finished() && !read.is_finished() && !current.is_finished());
        assert!(committed(&db).1.is_empty());
        drop(coming);
        store.write(|tx| event(tx, "last")).unwrap();
        first.join().unwrap().unwrap();
        assert_eq!(read.join().unwrap().unwrap(), 1);
        assert_eq!(current.join().unwrap().unwrap(), 1);
        assert_eq!(committed(&db).1, ["first", "last"]);
        assert!(!store.halted());
    }

    /// A batch that can't begin, the file's writer another, is refused to
    /// the write alone, no batch left open, nothing halted: the next write
    /// commits.
    #[test]
    fn a_batch_that_cannot_begin_fails_its_write_alone() {
        let (_dir, db, store) = made();
        store
            .inner
            .lock()
            .unwrap()
            .conn
            .busy_timeout(Duration::ZERO)
            .unwrap();
        let other = Connection::open(&db).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let busy = store.write(|tx| event(tx, "busy"));
        assert!(matches!(busy, Err(Error::Storage(_))), "{busy:?}");
        assert_eq!(store.pending.load(Ordering::SeqCst), 0);
        assert!(store.inner.lock().unwrap().open.is_none());
        assert!(!store.halted());
        other.execute_batch("ROLLBACK").unwrap();
        store.write(|tx| event(tx, "after")).unwrap();
        assert_eq!(committed(&db).1, ["after"]);
    }

    /// The grants left unreleased are found by their index, the grants
    /// released never read.
    #[test]
    fn grants_left_unreleased_are_found_by_their_index() {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        crate::Hub::init(&seed, &db).unwrap();
        let store = Store::open(&db).unwrap();
        let plan = store
            .read(|conn| {
                let mut plan = conn.prepare(&format!("EXPLAIN QUERY PLAN {UNRELEASED_BEFORE}"))?;
                let steps = plan.query_map([0], |r| r.get::<_, String>(3))?;
                Ok(steps.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("unreleased_grants")),
            "{plan:?}"
        );
    }

    /// A ledger written at version 6 opens at 8 with its rows, and its new
    /// tables are those a fresh ledger has.
    #[test]
    fn a_ledger_of_version_6_steps_to_8_keeping_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        crate::Hub::init(&seed, &db).unwrap();
        let tables = |conn: &Connection| -> Vec<(String, String)> {
            conn.prepare(
                "SELECT name, sql FROM sqlite_master
                 WHERE name IN ('releases', 'released', 'releases_lock') ORDER BY name",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        let version = |conn: &Connection| -> i64 {
            licash_store::component_version(conn, COMPONENT)
                .unwrap()
                .unwrap()
        };
        let fresh = Connection::open(&db).unwrap();
        assert_eq!(version(&fresh), 8);
        let made = tables(&fresh);
        assert_eq!(made.len(), 3);
        fresh
            .execute_batch(
                "DROP TABLE released; DROP TABLE releases;
                 DROP INDEX locks_point; DROP INDEX activations_point;
                 ALTER TABLE locks DROP COLUMN point;
                 ALTER TABLE activations DROP COLUMN point;
                 UPDATE schema_versions SET version = 6 WHERE component = 'ledger';",
            )
            .unwrap();
        let rows = |conn: &Connection| -> (i64, i64) {
            let count = |table: &str| {
                conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap()
            };
            (count("keysets"), count("meta"))
        };
        let before = rows(&fresh);
        assert!(before.0 > 0);
        assert!(tables(&fresh).is_empty());
        drop(fresh);

        let store = Store::open(&db).unwrap();
        drop(store);
        let stepped = Connection::open(&db).unwrap();
        assert_eq!(version(&stepped), 8);
        assert_eq!(rows(&stepped), before);
        assert_eq!(tables(&stepped), made);
    }

    /// A ledger written at version 7 opens at 8 with its rows, each
    /// activation's point unread and each lock a hash lock, and the columns
    /// and indexes a fresh ledger has.
    #[test]
    fn a_ledger_of_version_7_steps_to_8_keeping_its_rows_and_reading_none() {
        let dir = tempfile::tempdir().unwrap();
        let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
        crate::Hub::init(&seed, &db).unwrap();
        let shape = |conn: &Connection| -> Vec<(String, String, String)> {
            let mut shape = Vec::new();
            for table in ["locks", "activations"] {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT name, type, \"notnull\" FROM pragma_table_info('{table}')"
                    ))
                    .unwrap();
                let columns = stmt
                    .query_map([], |r| {
                        Ok((
                            table.to_owned(),
                            r.get::<_, String>(0)?,
                            format!("{} {}", r.get::<_, String>(1)?, r.get::<_, i64>(2)?),
                        ))
                    })
                    .unwrap();
                shape.extend(columns.map(Result::unwrap));
            }
            let mut stmt = conn
                .prepare(
                    "SELECT name, sql FROM sqlite_master
                     WHERE name IN ('locks_point', 'activations_point') ORDER BY name",
                )
                .unwrap();
            let indexes = stmt
                .query_map([], |r| {
                    Ok((
                        "index".to_owned(),
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                    ))
                })
                .unwrap();
            shape.extend(indexes.map(Result::unwrap));
            shape
        };
        let fresh = Connection::open(&db).unwrap();
        let made = shape(&fresh);
        assert!(made.iter().any(|(t, c, _)| t == "locks" && c == "point"));
        assert!(made
            .iter()
            .any(|(t, c, _)| t == "activations" && c == "point"));
        fresh
            .execute_batch(
                "DROP INDEX locks_point; DROP INDEX activations_point;
                 ALTER TABLE locks DROP COLUMN point;
                 ALTER TABLE activations DROP COLUMN point;
                 INSERT INTO activations (block, txid, output, hash, secret, height)
                 VALUES (x'01', x'02', 0, x'03', x'04', 5);
                 UPDATE schema_versions SET version = 7 WHERE component = 'ledger';",
            )
            .unwrap();
        assert_ne!(shape(&fresh), made);
        drop(fresh);

        drop(Store::open(&db).unwrap());
        let stepped = Connection::open(&db).unwrap();
        assert_eq!(
            licash_store::component_version(&stepped, COMPONENT).unwrap(),
            Some(8)
        );
        assert_eq!(shape(&stepped), made);
        let unread: (i64, i64) = stepped
            .query_row("SELECT count(*), count(point) FROM activations", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(unread, (1, 0));
    }
}
