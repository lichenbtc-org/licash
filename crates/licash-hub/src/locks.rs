//! Timed locks and the view of Bitcoin that decides them.
//!
//! A lock's notes pay its outputs on the preimage of its hash (a hash lock)
//! or the scalar of its point (a point lock, admitted once every contract
//! reads them: [`crate::Reads::point_locks`]), or refund the payer once it
//! expired unactivated. The hub owes one branch only: it pays unless it
//! refunded, and refunds only once its scan shows the lock expired at depth
//! with no activation of its secret between the lock's checkpoint and its
//! expiry, on any branch of the chain it ever scanned. An activation reveals
//! 32 bytes: the preimage of a hash, or the scalar of a point. A signature
//! lock (admitted once every contract reads them:
//! [`crate::Reads::signature_locks`]) is paid by a signature instead, which
//! an activation publishes with no id: the hub keeps each one it scans and
//! records it for the lock whose terms it satisfies for the lock's proposal.
//! Its settlement and signature are kept in `signature_locks`, never as a
//! preimage in `locks`.

use std::time::{Duration, Instant};

use bitcoin::{
    block::Header,
    consensus::deserialize,
    hashes::Hash,
    secp256k1::{self, Secp256k1, VerifyOnly, XOnlyPublicKey},
    Block,
};
use licash::{
    address::{self, Ephemeral, REFUND_INDEX},
    amount::Msat,
    authorization::{Authorization, SignedProposal},
    chain::{activation_secret, activation_signature, Checkpoint},
    claim::Branch,
    crypto::{self, Point, Signature},
    note::Message,
    recovery::{evidence_from_bytes, evidence_to_bytes, voids_note},
    release::{covers_pay, Release},
    route::Hop,
    source::Certificate,
    spend::{
        lock_hash, ChainProfile, FundedOutput, LockTerms, Output, PointTerms, Proposal, ProposalId,
        SignatureTerms, SpendWitness, TimedLock, TimedTerms,
    },
    value::{own_lock_context, public_verify, Issued, PublicProof, RANGE_BITS},
};
use rusqlite::{params, Connection, OptionalExtension, Savepoint};
use serde::{Deserialize, Serialize};

use crate::citable::Citable;
use crate::txlocks;
use crate::{claims, count_fee, notify, now, retire, sql, Error, Hub, Notice, Refusal};

/// The timing of the locks a hub admits, in blocks unless named.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    /// The blocks a lock lives at most from its admission: its expiry,
    /// depth and the hub's reaction fit within them. A refund is owed on
    /// Bitcoin only once its lock expired at depth (under a v4 Base), so
    /// this bounds how long the hub holds a lock open, not a response.
    pub window: u32,
    /// Blocks the hub needs to produce and confirm a response.
    pub reaction: u32,
    /// Least activation depth of a lock. Above 1 on mainnet: forks the
    /// hub never saw are covered by depth only.
    pub min_depth: u32,
    /// Least depth of a transaction lock, which no preimage can show
    /// early: above `min_depth` on mainnet, where a transaction's burial
    /// is all the hub reads of it.
    pub tx_min_depth: u32,
    /// Header budget of the hub's contracts from their checkpoint, within
    /// which every lock is decided.
    pub max_headers: u32,
    /// Confirmations of a checkpoint before locks may name it.
    pub bury: u32,
    /// Seconds since the scan last reached the chain's tip after which
    /// the hub admits no lock.
    pub max_lag: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            window: 144,
            reaction: 6,
            min_depth: 3,
            tx_min_depth: 6,
            max_headers: 4032,
            bury: 6,
            max_lag: 120,
        }
    }
}

/// The branch of a lock the hub issued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settled {
    Pay,
    Refund,
}

impl Settled {
    fn parse(text: &str) -> Result<Self, Error> {
        match text {
            "pay" => Ok(Self::Pay),
            "refund" => Ok(Self::Refund),
            _ => Err(Error::Halted),
        }
    }
}

/// A lock as the hub holds it.
#[derive(Clone, Debug)]
pub struct Lock {
    pub proposal: Proposal,
    pub certificate: Certificate,
    pub settled: Option<Settled>,
    /// Once known, from a settlement or an activation on Bitcoin.
    pub preimage: Option<[u8; 32]>,
    /// Of a signature lock, once known, from a settlement or an activation
    /// on Bitcoin: the signature its terms require of its proposal.
    pub signature: Option<Signature>,
    /// Whether the hub locked notes it issued itself ([`Hub::lock_own`]).
    pub own: bool,
}

impl Lock {
    /// Its hash terms, of a lock the hub mints or makes of its own
    /// notes: those it holds only of a hash lock, so for a point lock
    /// ([`Lock::lock_terms`]) it panics.
    pub fn terms(&self) -> &TimedTerms {
        (self.proposal.lock())
            .and_then(|lock| lock.terms().hash())
            .expect("a hash lock")
    }

    /// Its terms, a hash, point or signature lock's: the hub holds no other
    /// kind in a lock ([`Hub::decide`] serves the transaction locks).
    pub fn lock_terms(&self) -> &LockTerms {
        (self.proposal.lock())
            .map(|lock| lock.terms())
            .expect("a lock")
    }

    /// The commitment of the checkpoint its terms name.
    pub fn checkpoint(&self) -> &[u8; 32] {
        self.timed().checkpoint()
    }

    pub(crate) fn timed(&self) -> Timed<'_> {
        Timed::of(self.lock_terms()).expect("a hash, point or signature lock")
    }
}

/// The terms of a lock paid by what an activation reveals: all the hub
/// reads of when it expires and which activations are its.
#[derive(Clone, Copy)]
pub(crate) enum Timed<'a> {
    Hash(&'a TimedTerms),
    Point(&'a PointTerms),
    Signature(&'a SignatureTerms),
}

impl<'a> From<&'a SignatureTerms> for Timed<'a> {
    fn from(terms: &'a SignatureTerms) -> Self {
        Self::Signature(terms)
    }
}

impl<'a> From<&'a TimedTerms> for Timed<'a> {
    fn from(terms: &'a TimedTerms) -> Self {
        Self::Hash(terms)
    }
}

impl<'a> From<&'a PointTerms> for Timed<'a> {
    fn from(terms: &'a PointTerms) -> Self {
        Self::Point(terms)
    }
}

impl<'a> Timed<'a> {
    /// The terms of a hash, point or signature lock, none of a transaction
    /// lock.
    pub(crate) fn of(terms: &'a LockTerms) -> Option<Self> {
        match terms {
            LockTerms::Hash(terms) => Some(Self::Hash(terms)),
            LockTerms::Point(terms) => Some(Self::Point(terms)),
            LockTerms::Signature(terms) => Some(Self::Signature(terms)),
            LockTerms::Tx(_) => None,
        }
    }

    pub(crate) fn checkpoint(&self) -> &'a [u8; 32] {
        match self {
            Self::Hash(terms) => terms.checkpoint(),
            Self::Point(terms) => terms.checkpoint(),
            Self::Signature(terms) => terms.checkpoint(),
        }
    }

    fn profile(&self) -> ChainProfile {
        match self {
            Self::Hash(terms) => terms.profile(),
            Self::Point(terms) => terms.profile(),
            Self::Signature(terms) => terms.profile(),
        }
    }

    pub(crate) fn expiry(&self) -> u32 {
        match self {
            Self::Hash(terms) => terms.expiry(),
            Self::Point(terms) => terms.expiry(),
            Self::Signature(terms) => terms.expiry(),
        }
    }

    fn depth(&self) -> u32 {
        match self {
            Self::Hash(terms) => terms.depth(),
            Self::Point(terms) => terms.depth(),
            Self::Signature(terms) => terms.depth(),
        }
    }

    /// The `locks` columns that key it: its hash, and its point if it has
    /// one. A point lock's hash is [`point_key`], and a signature lock's
    /// [`signature_key`] of its id, which no activation's hash is, so that
    /// nothing finding locks by a hash finds them.
    fn keys(&self, id: &ProposalId) -> ([u8; 32], Option<[u8; 33]>) {
        match self {
            Self::Hash(terms) => (*terms.hash(), None),
            Self::Point(terms) => (point_key(terms.point()), Some(terms.point().0)),
            Self::Signature(_) => (signature_key(id), None),
        }
    }

    /// The secret an activation the hub scanned revealed for it, if any: a
    /// signature lock's is a signature, not read here.
    fn revealed(&self, c: &Connection) -> Result<Option<[u8; 32]>, Error> {
        Ok(match self {
            Self::Signature(_) => return Ok(None),
            Self::Hash(terms) => c.query_row(
                "SELECT secret FROM activations WHERE hash = ?1 LIMIT 1",
                [terms.hash()],
                |r| r.get(0),
            ),
            Self::Point(terms) => c.query_row(
                "SELECT secret FROM activations WHERE point = ?1 LIMIT 1",
                [&terms.point().0[..]],
                |r| r.get(0),
            ),
        }
        .optional()?)
    }
}

/// What a point lock's `hash` column holds: a tagged hash of its point, of
/// no preimage's hash.
fn point_key(point: &Point) -> [u8; 32] {
    crypto::tagged_hash("licash/hub/point-lock-key/v1", &[&point.0])
}

/// What a signature lock's `hash` column holds: a tagged hash of its id,
/// of no preimage's hash.
fn signature_key(id: &ProposalId) -> [u8; 32] {
    crypto::tagged_hash("licash/hub/signature-lock-key/v1", &[id.as_bytes()])
}

/// The point `t*G` of the 32 bytes `secret`, compressed, empty if they are
/// no nonzero scalar.
fn point_of(secret: &[u8; 32]) -> Vec<u8> {
    match crypto::ScalarBytes(*secret).to_nonzero() {
        Ok(t) => Point::from_projective(&crypto::generator_mul(&t))
            .0
            .to_vec(),
        Err(_) => Vec::new(),
    }
}

/// Read the point of every activation that holds none, as those scanned
/// before point locks do: once, when the first point lock is admitted.
fn read_points(tx: &Savepoint<'_>) -> Result<(), Error> {
    let unread: Vec<(i64, [u8; 32])> = tx
        .prepare("SELECT rowid, secret FROM activations WHERE point IS NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (row, secret) in unread {
        tx.execute(
            "UPDATE activations SET point = ?2 WHERE rowid = ?1",
            params![row, point_of(&secret)],
        )?;
    }
    Ok(())
}

/// A signature an activation output published, as scanned.
struct Published {
    block: [u8; 32],
    txid: [u8; 32],
    output: u32,
    height: u32,
    signature: Signature,
}

/// Whether signatures pay one signature lock. An activation names no lock, so
/// each is checked against every lock whose window it is in: libsecp256k1
/// tells the many that do not pay it, and the terms decide the rest
/// ([`SignatureTerms::pays`]).
struct Payable {
    id: ProposalId,
    terms: SignatureTerms,
    key: XOnlyPublicKey,
    digest: secp256k1::Message,
}

impl Payable {
    fn new(id: ProposalId, terms: SignatureTerms) -> Result<Self, Error> {
        Ok(Self {
            key: XOnlyPublicKey::from_slice(terms.key()).map_err(|_| Error::Halted)?,
            digest: secp256k1::Message::from_digest(terms.digest(&id)),
            id,
            terms,
        })
    }

    fn by(&self, secp: &Secp256k1<VerifyOnly>, signature: &Signature) -> bool {
        secp256k1::schnorr::Signature::from_slice(&signature.0)
            .is_ok_and(|s| secp.verify_schnorr(&s, &self.digest, &self.key).is_ok())
            && self.terms.pays(&self.id, signature)
    }
}

/// A signature lock not paid: its id and its terms' bytes.
type Unpaid = ([u8; 32], Vec<u8>);

/// Keep `signed`, the signatures a block at `height` publishes, before the
/// block counts as scanned: a lock admitted from now on reads them itself
/// ([`unread_signatures`]). The signature locks admitted so far, unpaid,
/// whose window `height` is in are returned, to check them against.
fn publish(tx: &Savepoint<'_>, height: u32, signed: &[Published]) -> Result<Vec<Unpaid>, Error> {
    for p in signed {
        tx.execute(
            "INSERT INTO signature_activations (block, txid, output, height, signature)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
            params![p.block, p.txid, p.output, p.height, &p.signature.0[..]],
        )?;
    }
    let locks = tx
        .prepare(
            "SELECT l.id, s.terms
             FROM signature_locks s JOIN locks l ON l.id = s.id
             JOIN checkpoints c ON c.commitment = l.checkpoint
             WHERE c.height < ?1 AND ?1 < l.expiry_height AND s.settled IS NOT 'pay'",
        )?
        .query_map([height], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(locks)
}

/// Record that `published` pays signature lock `id`, unless it was paid since
/// it was read. Whether the lock was refunded, if this is new and the owners
/// of its Pay outputs did not give them up: it is then told
/// ([`Hub::observe`]).
fn activate_signature(
    tx: &Savepoint<'_>,
    id: &ProposalId,
    published: &Published,
) -> Result<Option<bool>, Error> {
    let settled = settled_of(tx, id)?;
    if settled == Some(Settled::Pay) || !keep_signature(tx, id, published)? {
        return Ok(None);
    }
    let released: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM releases WHERE lock = ?1)",
        [id.as_bytes()],
        |r| r.get(0),
    )?;
    if released {
        return Ok(None);
    }
    let refunded = settled == Some(Settled::Refund);
    notify(
        tx,
        &Notice::Activated {
            proposal: hex::encode(id.as_bytes()),
            height: published.height,
            refunded,
        },
    )?;
    Ok(Some(refunded))
}

/// Keep `published` as one of lock `id`'s signatures, which is then known to
/// it: whether it was not kept yet.
fn keep_signature(
    tx: &Savepoint<'_>,
    id: &ProposalId,
    published: &Published,
) -> Result<bool, Error> {
    let signature = &published.signature.0[..];
    let new = tx.execute(
        "INSERT INTO signature_records (proposal, block, txid, output, height, signature)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
        params![
            id.as_bytes(),
            published.block,
            published.txid,
            published.output,
            published.height,
            signature
        ],
    )?;
    tx.execute(
        "UPDATE signature_locks SET signature = ?2 WHERE id = ?1 AND signature IS NULL",
        params![id.as_bytes(), signature],
    )?;
    Ok(new > 0)
}

/// The signatures kept after row `read` strictly between the checkpoint of
/// `terms` and its expiry, and the last row kept: those a lock of `terms` must
/// be checked against before it is admitted.
fn unread_signatures(
    c: &Connection,
    terms: &SignatureTerms,
    read: i64,
) -> Result<(Vec<Published>, i64), Error> {
    let anchor = checkpoint_of(c, terms.checkpoint())?
        .ok_or(Refusal::Checkpoint("unknown"))?
        .height();
    let unread = c
        .prepare(
            "SELECT block, txid, output, height, signature FROM signature_activations
             WHERE height > ?1 AND height < ?2 AND rowid > ?3",
        )?
        .query_map(params![anchor, terms.expiry(), read], |r| {
            Ok(Published {
                block: r.get(0)?,
                txid: r.get(1)?,
                output: r.get(2)?,
                height: r.get(3)?,
                signature: Signature(r.get(4)?),
            })
        })?
        .collect::<Result<_, _>>()?;
    let last = c.query_row(
        "SELECT coalesce(max(rowid), 0) FROM signature_activations",
        [],
        |r| r.get(0),
    )?;
    Ok((unread, last))
}

/// Whether `block`, of parent `prev`, extends the scanned tip at `height`:
/// false if it is scanned already.
fn extends(c: &Connection, height: u32, block: &[u8; 32], prev: &[u8; 32]) -> Result<bool, Error> {
    let (top, top_hash) = tip(c)?.ok_or(Refusal::NoChain)?;
    if height <= top {
        return match block_at(c, height)? {
            Some(seen) if seen == *block => Ok(false),
            _ => Err(Refusal::Block("another block at its height: rewind first").into()),
        };
    }
    if height != top + 1 || *prev != top_hash {
        return Err(Refusal::Block("does not extend the scanned tip").into());
    }
    Ok(true)
}

/// What a lock's admission came to.
enum Admission {
    /// Its certificate, and whether it is new.
    Locked(Box<Certificate>, bool),
    /// Signatures to check it against first, and the last row kept.
    Unread(Vec<Published>, i64),
}

/// A lock with what deciding it needs.
struct Row {
    lock: Lock,
    keyset: [u8; 32],
    /// The height of its checkpoint.
    anchor: u32,
}

/// The hub's view of Bitcoin.
impl Hub {
    /// Name `checkpoint` in locks from now on. The first checkpoint starts
    /// the scan at its block, as the operator's backend reports it; a later
    /// one must be a scanned block with [`Timing::bury`] confirmations.
    pub fn add_checkpoint(&self, checkpoint: &Checkpoint) -> Result<(), Error> {
        let header: Header = deserialize(checkpoint.header()).expect("a checkpoint's header");
        let hash = header.block_hash().to_byte_array();
        let prev = header.prev_blockhash.to_byte_array();
        let height = checkpoint.height();
        let added = self.store.write(|tx| {
            let commitment = checkpoint.commitment();
            if checkpoint_of(tx, &commitment)?.is_some() {
                return Ok(false);
            }
            if let Some(other) = newest_checkpoint(tx)? {
                if other.profile() != checkpoint.profile() {
                    return Err(Refusal::Checkpoint("another chain").into());
                }
            }
            match tip(tx)? {
                None => {
                    tx.execute(
                        "INSERT INTO blocks (height, hash, prev) VALUES (?1, ?2, ?3)",
                        params![height, hash, prev],
                    )?;
                }
                Some((top, _)) => {
                    if block_at(tx, height)? != Some(hash) {
                        return Err(Refusal::Checkpoint("not in the scanned chain").into());
                    }
                    if top - height + 1 < self.policy.timing.bury {
                        return Err(Refusal::Checkpoint("not buried").into());
                    }
                }
            }
            tx.execute(
                "INSERT INTO checkpoints (commitment, height, bytes, added_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![commitment, height, checkpoint.to_bytes(), now()],
            )?;
            Ok(true)
        })?;
        if added {
            tracing::info!(height, "checkpoint added");
            let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
            if newest.as_ref().is_none_or(|c| c.height() < height) {
                *newest = Some(checkpoint.clone());
            }
        }
        Ok(())
    }

    /// The checkpoint of `commitment`, one locks named, if the hub added it.
    pub fn checkpoint_named(&self, commitment: &[u8; 32]) -> Result<Option<Checkpoint>, Error> {
        self.store.read(|c| checkpoint_of(c, commitment))
    }

    /// The newest checkpoint, which new locks should name.
    pub fn checkpoint(&self) -> Option<Checkpoint> {
        self.newest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The scanned tip: its height and block hash, in Bitcoin's byte order.
    pub fn scanned(&self) -> Result<Option<(u32, [u8; 32])>, Error> {
        self.store.read(tip)
    }

    /// The hash of the scanned block at `height`.
    pub fn scanned_at(&self, height: u32) -> Result<Option<[u8; 32]>, Error> {
        self.store.read(|c| block_at(c, height))
    }

    /// Scan `block`, which must extend the scanned tip at `height`. The
    /// activations it carries are kept for good, and give the secret of
    /// the locks they pay: the preimage of a hash, the scalar of a point. A block scanned already is ignored.
    /// Its signatures are kept first and checked against the signature locks
    /// with the ledger free, before the block counts as scanned.
    pub fn observe(&self, height: u32, block: &Block) -> Result<(), Error> {
        if !block.check_merkle_root() {
            return Err(Refusal::Block("merkle root").into());
        }
        let hash = block.block_hash().to_byte_array();
        let prev = block.header.prev_blockhash.to_byte_array();
        let mut found = Vec::new();
        let mut signed = Vec::new();
        for tx in &block.txdata {
            for (output, out) in (0u32..).zip(&tx.output) {
                let script = out.script_pubkey.as_bytes();
                if let Some(secret) = activation_secret(script) {
                    found.push((tx.compute_txid().to_byte_array(), output, secret));
                } else if let Some(signature) = activation_signature(script) {
                    signed.push(Published {
                        block: hash,
                        txid: tx.compute_txid().to_byte_array(),
                        output,
                        height,
                        signature,
                    });
                }
            }
        }
        let mut paying = Vec::new();
        if !signed.is_empty() {
            let locks = self.store.write(|tx| {
                if !extends(tx, height, &hash, &prev)? {
                    return Ok(Vec::new());
                }
                publish(tx, height, &signed)
            })?;
            let secp = Secp256k1::verification_only();
            for (id, terms) in locks {
                let terms = SignatureTerms::from_bytes(&terms).map_err(|_| Error::Halted)?;
                let lock = Payable::new(ProposalId::from_bytes(id), terms)?;
                paying.extend(
                    (signed.iter().enumerate())
                        .filter(|(_, p)| lock.by(&secp, &p.signature))
                        .map(|(at, p)| (at, lock.id, p)),
                );
            }
            // Told in the block's order.
            paying.sort_by_key(|(at, ..)| *at);
        }
        let activated = self.store.write(|tx| {
            if !extends(tx, height, &hash, &prev)? {
                return Ok(Vec::new());
            }
            tx.execute(
                "INSERT INTO blocks (height, hash, prev) VALUES (?1, ?2, ?3)",
                params![height, hash, prev],
            )?;
            txlocks::observe(tx, height, &hash, block)?;
            let mut activated = Vec::new();
            for (txid, output, secret) in &found {
                let lock = lock_hash(secret);
                let point = point_of(secret);
                let new = tx.execute(
                    "INSERT INTO activations (block, txid, output, hash, secret, height, point)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT DO NOTHING",
                    params![hash, txid, output, lock, secret, height, point],
                )?;
                tx.execute(
                    "UPDATE locks SET preimage = ?2
                     WHERE (hash = ?1 OR point = ?3) AND preimage IS NULL",
                    params![lock, secret, point],
                )?;
                if new == 0 {
                    continue;
                }
                // The locks it makes pay: a refunded one is owed twice,
                // unless the owners of its Pay outputs gave them up.
                let hit: Vec<([u8; 32], bool)> = tx
                    .prepare(
                        "SELECT l.id, l.settled IS 'refund' FROM locks l
                         JOIN checkpoints c ON c.commitment = l.checkpoint
                         WHERE (l.hash = ?1 OR l.point = ?3) AND c.height < ?2
                           AND ?2 < l.expiry_height
                           AND l.settled IS NOT 'pay'
                           AND NOT EXISTS (SELECT 1 FROM releases r WHERE r.lock = l.id)",
                    )?
                    .query_map(params![lock, height, point], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                for (id, refunded) in hit {
                    let proposal = hex::encode(id);
                    notify(
                        tx,
                        &Notice::Activated {
                            proposal,
                            height,
                            refunded,
                        },
                    )?;
                    activated.push((id, refunded));
                }
            }
            for (_, id, published) in &paying {
                if let Some(refunded) = activate_signature(tx, id, published)? {
                    activated.push((*id.as_bytes(), refunded));
                }
            }
            Ok(activated)
        })?;
        for (id, refunded) in activated {
            let proposal = hex::encode(id);
            if refunded {
                tracing::error!(%proposal, height, "a refunded lock was activated in time");
            } else {
                tracing::warn!(%proposal, height, "lock activated on Bitcoin");
            }
        }
        Ok(())
    }

    /// Forget the scanned blocks from `height` on, which left the best
    /// chain. Their activations are kept. A reorganization of a checkpoint
    /// is refused and alerted: the operator must decide what follows.
    pub fn rewind(&self, height: u32) -> Result<(), Error> {
        let deep = self.store.write(|tx| {
            let anchored: Option<u32> =
                tx.query_row("SELECT max(height) FROM checkpoints", [], |r| r.get(0))?;
            if anchored.is_some_and(|a| height <= a) {
                if !self
                    .reorg_alerted
                    .swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    notify(tx, &Notice::Reorg { height })?;
                }
                return Ok(true);
            }
            tx.execute("DELETE FROM blocks WHERE height >= ?1", [height])?;
            txlocks::rewind(tx, height)?;
            Ok(false)
        })?;
        if deep {
            *self.synced_at.lock().unwrap_or_else(|e| e.into_inner()) = None;
            tracing::error!(height, "Bitcoin reorganized a checkpoint: the scan stops");
            return Err(Refusal::Block("a reorganization of a checkpoint").into());
        }
        tracing::warn!(height, "rewound the scan");
        Ok(())
    }

    /// The operator's backend has its best chain's tip at `height`, block
    /// `hash`: the scan is synced while it reached that tip, for at most
    /// [`Timing::max_lag`], and while that block stays scanned, and not at
    /// all otherwise. Whether it reached it.
    pub fn synced(&self, height: u32, hash: &[u8; 32]) -> Result<bool, Error> {
        let reached = self.store.read(tip)? == Some((height, *hash));
        let until = Instant::now() + Duration::from_secs(self.policy.timing.max_lag);
        let synced = reached.then_some(SyncedTip {
            until,
            height,
            hash: *hash,
        });
        *self.synced_at.lock().unwrap_or_else(|e| e.into_inner()) = synced;
        Ok(reached)
    }

    /// The tip the scan last reached, to tell whether it is synced in the
    /// transaction deciding by it ([`SyncedTip::holds`]).
    pub(crate) fn synced_tip(&self) -> Option<SyncedTip> {
        *self.synced_at.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The chain's tip the scan reached, as the operator's backend said:
/// synced while it is still scanned, the scan rewound below it never, and
/// until [`Timing::max_lag`] after.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SyncedTip {
    until: Instant,
    height: u32,
    hash: [u8; 32],
}

impl SyncedTip {
    /// Whether `tip` holds in `c`, the transaction that decides by it: a
    /// rewind that took its block meanwhile is seen.
    pub(crate) fn holds(tip: Option<Self>, c: &Connection) -> Result<bool, Error> {
        let Some(tip) = tip.filter(|t| Instant::now() <= t.until) else {
            return Ok(false);
        };
        Ok(block_at(c, tip.height)? == Some(tip.hash))
    }
}

/// Timed locks.
impl Hub {
    /// The certificate of the timed lock `signed`, of a hash or (at a hub
    /// whose contracts all read them, [`Refusal::PointLockClosed`] and
    /// [`Refusal::SignatureLockClosed`]) a point or a signature, makes of
    /// the notes its
    /// `witness` shows issued and balanced in both branches, plainly
    /// authorized: its inputs are retired and both branches' outputs
    /// reserved. Its pay branch owes the hub [`crate::Policy::lock`], its
    /// refund branch [`crate::Policy::refund`], as the public fee each
    /// names. The same lock gets the same certificate.
    pub fn lock(
        &self,
        signed: &SignedProposal,
        witness: &SpendWitness,
    ) -> Result<Certificate, Error> {
        let proposal = signed.proposal();
        let (keys, keyset) = self.keys(proposal.keyset_id())?;
        let timed = proposal.lock().ok_or(Refusal::NotALock)?;
        let terms = Timed::of(timed.terms()).ok_or(Refusal::TxLock)?;
        if !matches!(signed.authorization(), Authorization::Plain) {
            return Err(Refusal::NotALock.into());
        }
        let id = proposal.id();
        // Admitted under whatever policy held then.
        if let Some(row) = self.store.read(|c| self.row(c, &id))? {
            return Ok(row.lock.certificate);
        }
        if self.store.read(|c| is_voided(c, &id))? {
            return Err(Refusal::Settled.into());
        }
        if matches!(terms, Timed::Point(_)) && !self.reads().point_locks {
            return Err(Refusal::PointLockClosed.into());
        }
        if matches!(terms, Timed::Signature(_)) && !self.reads().signature_locks {
            return Err(Refusal::SignatureLockClosed.into());
        }
        // The count of its outputs and its fees, which need no witness.
        for outputs in [proposal.outputs().len(), timed.refund().len()] {
            self.check_outputs(outputs)?;
        }
        self.check_fees(proposal, timed)?;
        // Its inputs issued, its outputs in range, each branch balanced.
        witness.verify(keys.value(), proposal)?;
        // Verified as it would be cited, by its owners' signatures.
        let citable = Citable::check(keyset, signed, None)?;
        let amount = self.pays_hub(proposal)?;
        let certificate = Certificate::attest(keys, signed)?;
        let mut spent_by = None;
        // The signatures scanned are checked with the ledger free: the write
        // that admits it finds none kept since.
        let (mut published, mut read) = (Vec::new(), 0);
        let mut admit = |published: &[Published], read: i64| {
            self.store.write(|tx| {
                if let Some(row) = self.row(tx, &id)? {
                    return Ok(Admission::Locked(Box::new(row.lock.certificate), false));
                }
                if is_voided(tx, &id)? {
                    return Err(Refusal::Settled.into());
                }
                let decide_by = self.admit(tx, terms)?;
                if let Timed::Signature(terms) = terms {
                    let (unread, last) = unread_signatures(tx, terms, read)?;
                    if !unread.is_empty() {
                        return Ok(Admission::Unread(unread, last));
                    }
                }
                self.record(tx, signed, &certificate, amount, decide_by, false)?;
                for published in published {
                    keep_signature(tx, &id, published)?;
                }
                if let Some(by) = retire(tx, &id, &citable)? {
                    spent_by = Some(by);
                    return Err(Refusal::Spent.into());
                }
                notify(
                    tx,
                    &Notice::Locked {
                        proposal: hex::encode(id.as_bytes()),
                        amount,
                        fee: proposal.fee(),
                        expiry: terms.expiry(),
                        own: false,
                    },
                )?;
                Ok(Admission::Locked(Box::new(certificate.clone()), true))
            })
        };
        let locked = loop {
            match admit(&published, read) {
                Ok(Admission::Locked(certificate, new)) => break Ok((*certificate, new)),
                Ok(Admission::Unread(unread, last)) => {
                    let Timed::Signature(terms) = terms else {
                        return Err(Error::Halted);
                    };
                    let lock = Payable::new(id, terms.clone())?;
                    let secp = Secp256k1::verification_only();
                    published.extend(unread.into_iter().filter(|p| lock.by(&secp, &p.signature)));
                    read = last;
                }
                Err(e) => break Err(e),
            }
        };
        if let Some(by) = spent_by {
            let (proposal, spent_by) = (hex::encode(id.as_bytes()), hex::encode(by));
            tracing::warn!(%proposal, %spent_by, "double spend refused");
        }
        let (certificate, new) = locked?;
        if new {
            let expiry = terms.expiry();
            tracing::info!(proposal = %hex::encode(id.as_bytes()), expiry, "locked");
        }
        Ok(certificate)
    }

    /// The issuances of the refund branch of the lock request `signed`, which
    /// the hub never admitted and now never will: its owners signed that
    /// branch with the rest, so issuing it makes no signature of theirs. Its
    /// inputs are retired, as the spend its owners signed, and cited against
    /// any claim of them ([`Hub::found`]). It pays no payee: no pay branch of
    /// a lock the hub did not certify is ever issued. So it is checked as
    /// [`Hub::lock`] checks a request, but for the hub's timing, checkpoint
    /// and sync, which a request it never admits has no use of, and for the
    /// fee of its pay branch, which it never owes: only the fee of its refund
    /// branch, which the hub earns. A lock it admitted, whatever its state,
    /// is [`Refusal::Admitted`]; once voided, the request is no more admitted
    /// ([`Refusal::Settled`]), and asked again it answers the same issuances
    /// and commits nothing. A transaction lock's request is voided the same:
    /// its transaction is not read.
    pub fn void_lock(
        &self,
        signed: &SignedProposal,
        witness: &SpendWitness,
    ) -> Result<Vec<Issued>, Error> {
        let proposal = signed.proposal();
        let (keys, keyset) = self.keys(proposal.keyset_id())?;
        let timed = proposal.lock().ok_or(Refusal::NotALock)?;
        if !matches!(signed.authorization(), Authorization::Plain) {
            return Err(Refusal::NotALock.into());
        }
        let id = proposal.id();
        match self.store.read(|c| standing(c, &id))? {
            Standing::Admitted => return Err(Refusal::Admitted.into()),
            Standing::Voided => return self.store.read(|c| issued_branch(c, &id, Branch::Refund)),
            Standing::Unknown => {}
        }
        for outputs in [proposal.outputs().len(), timed.refund().len()] {
            self.check_outputs(outputs)?;
        }
        let paid = timed.fee();
        let due = self.policy.fees().refunding().due(timed.refund().len());
        if paid < due {
            return Err(Refusal::Fee { due, paid }.into());
        }
        witness.verify(keys.value(), proposal)?;
        let citable = Citable::check(keyset, signed, None)?;
        let issuances = issue_all(keys, &id, Branch::Refund, timed.refund())?;
        let mut spent_by = None;
        let voided = self.store.write(|tx| {
            match standing(tx, &id)? {
                Standing::Admitted => return Err(Refusal::Admitted.into()),
                Standing::Voided => return Ok(false),
                Standing::Unknown => {}
            }
            tx.execute(
                "INSERT INTO proposals (id, keyset, created_at) VALUES (?1, ?2, ?3)",
                params![id.as_bytes(), proposal.keyset_id(), now()],
            )?;
            reserve_outputs(tx, proposal, Branch::Refund, timed.refund())?;
            if let Some(by) = retire(tx, &id, &citable)? {
                spent_by = Some(by);
                return Err(Refusal::Spent.into());
            }
            issue(tx, &id, timed.refund(), &issuances)?;
            count_fee(tx, &id, Branch::Refund, paid)?;
            tx.execute(
                "INSERT INTO voided (id, signed, voided_at) VALUES (?1, ?2, ?3)",
                params![id.as_bytes(), signed.to_bytes(), now()],
            )?;
            notify(
                tx,
                &Notice::Settled {
                    proposal: hex::encode(id.as_bytes()),
                    amount: None,
                    fee: paid,
                    branch: Settled::Refund,
                },
            )?;
            Ok(true)
        });
        if let Some(by) = spent_by {
            let (proposal, spent_by) = (hex::encode(id.as_bytes()), hex::encode(by));
            tracing::warn!(%proposal, %spent_by, "double spend refused");
        }
        if voided? {
            tracing::info!(proposal = %hex::encode(id.as_bytes()), "lock request voided");
        }
        self.store.read(|c| issued_branch(c, &id, Branch::Refund))
    }

    /// Lock notes the hub issues itself to `pay` under `terms`, with
    /// `ephemeral` the payee derived `pay` with: each output's amount is
    /// public, and proven so under [`own_lock_context`] at its position
    /// (`value::public_prove`). The refund branch returns to the hub, which
    /// issues nothing on it, and neither branch pays a fee. The outputs
    /// carry `pay`'s masked amounts, as the payee made them
    /// ([`licash::note::mask_amount`]), so that it finds its notes as it
    /// finds any: the hub does not check them, and a wrong mask only keeps
    /// the payee that built the output from finding its note. The notes are
    /// backed by what the caller holds for the hash, such as an accepted
    /// HTLC, which it must keep until the lock is settled or refunded. One own lock per hash, ever: the same request
    /// gets it again, settled or not, so that no retry backs a second
    /// payment with what the caller holds.
    pub fn lock_own(
        &self,
        keyset: &[u8; 32],
        ephemeral: Point,
        pay: Vec<(FundedOutput, u64, PublicProof)>,
        terms: TimedTerms,
    ) -> Result<Lock, Error> {
        let (_, keyset) = self.keys(keyset)?;
        let context = own_lock_context(terms.hash());
        let mut outputs = Vec::new();
        for (position, (output, masked, proof)) in pay.iter().enumerate() {
            let amount = output.amount();
            if amount.is_zero() || amount.msat() >> RANGE_BITS != 0 {
                return Err(Error::Invalid(licash::Error::Protocol(
                    "an output of 1 msat to 2^48 - 1 msat".into(),
                )));
            }
            let index = u32::try_from(position)
                .map_err(|_| licash::Error::Protocol("outputs out of range".into()))?;
            public_verify(
                keyset.value(),
                &context,
                index,
                amount.msat(),
                &output.commitment(),
                proof,
            )?;
            outputs.push((Output::new(output.commitment(), *masked)?, amount));
        }
        let keyset = *keyset.id();
        self.lock_own_with(&keyset, ephemeral, outputs, terms, |_, _, _| Ok(()))
    }

    /// [`Hub::lock_own`] of `pay` outputs whose amounts the caller knows,
    /// `within` called in the transaction that makes a new lock, with its id
    /// and amount, and refusing it if it fails.
    pub(crate) fn lock_own_with(
        &self,
        keyset: &[u8; 32],
        ephemeral: Point,
        pay: Vec<(Output, Msat)>,
        terms: TimedTerms,
        within: impl FnOnce(&Savepoint<'_>, &ProposalId, Msat) -> Result<(), Error>,
    ) -> Result<Lock, Error> {
        let (keys, keyset) = self.keys(keyset)?;
        let outputs: Vec<Output> = pay.iter().map(|(output, _)| *output).collect();
        let same = |lock: &Lock| {
            lock.proposal.keyset_id() == keyset.id()
                && lock.proposal.ephemeral() == ephemeral
                && lock.proposal.outputs() == outputs.as_slice()
                && *lock.terms() == terms
        };
        let existing = self.store.read(|c| self.own_lock(c, terms.hash()))?;
        if let Some(lock) = existing {
            return if same(&lock) {
                Ok(lock)
            } else {
                Err(Refusal::Exists.into())
            };
        }
        let owner = &self.secrets()?.owner;
        let address = self.address;
        let (minting, back) = (Ephemeral::random(), Ephemeral::random());
        // Inputs of the hub's: identities no one else holds, never issued
        // nor shown. The lock is the hub's word, certified by its key.
        let (mut inputs, mut owners, mut refund) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (_, amount)) in pay.iter().enumerate() {
            let d = minting.derive(&address, *amount, Branch::Pay, i)?;
            inputs.push(d.message().clone());
            owners.push(d.ownership().owner_secret(owner.spend_secret())?);
            let r = back.derive(&address, *amount, Branch::Refund, i)?;
            refund.push(Output::from_derivation(keyset, &r)?);
        }
        let amount = pay
            .iter()
            .fold(Msat::ZERO, |sum, (_, a)| sum.saturating_add(*a));
        let expiry = terms.expiry();
        let lock = TimedLock::new(terms.clone(), refund, Msat::ZERO)?;
        let proposal = Proposal::new(
            keyset,
            inputs,
            ephemeral,
            outputs.clone(),
            Msat::ZERO,
            Some(lock),
        )?;
        let signed = SignedProposal::sign(keyset, proposal, Authorization::Plain, &owners)?;
        let citable = Citable::check(keyset, &signed, None)?;
        let certificate = Certificate::attest(keys, &signed)?;
        let id = signed.proposal().id();
        let lock = self.store.write(|tx| {
            if let Some(lock) = self.own_lock(tx, terms.hash())? {
                return if same(&lock) {
                    Ok(lock)
                } else {
                    Err(Refusal::Exists.into())
                };
            }
            let decide_by = self.admit(tx, Timed::from(&terms))?;
            within(tx, &id, amount)?;
            self.record(tx, &signed, &certificate, Some(amount), decide_by, true)?;
            if retire(tx, &id, &citable)?.is_some() {
                // Fresh notes: a spent one would be a broken ledger.
                return Err(Error::Halted);
            }
            let proposal = hex::encode(id.as_bytes());
            notify(
                tx,
                &Notice::Locked {
                    proposal,
                    amount: Some(amount),
                    fee: Msat::ZERO,
                    expiry,
                    own: true,
                },
            )?;
            Ok(self.row(tx, &id)?.ok_or(Error::Halted)?.lock)
        })?;
        tracing::info!(proposal = %hex::encode(id.as_bytes()), amount = %amount, expiry, "locked own notes");
        Ok(lock)
    }

    /// The issuances of the pay branch of lock `id`, for the preimage of
    /// its hash, unless the hub refunded it. Where the payee is not the
    /// hub, only while the lock has not expired or once an activation
    /// published the preimage in time: the payer may count on a refund.
    pub fn settle(&self, id: &ProposalId, preimage: &[u8; 32]) -> Result<Vec<Issued>, Error> {
        self.pay(id, Paid::Preimage(preimage))
    }

    /// The issuances of the pay branch of signature lock `id`, for the
    /// signature its terms require of its proposal ([`SignatureTerms::pays`]),
    /// as [`Hub::settle`] gives them for a preimage: unless the hub refunded
    /// it, and where the payee is not the hub, only while the lock has not
    /// expired or once an activation published a signature of it in time.
    /// The signature is kept with the settlement. A preimage, or the
    /// signature of another proposal or lock, is [`Refusal::Signature`]; a
    /// lock of another kind is too.
    pub fn settle_signature(
        &self,
        id: &ProposalId,
        signature: &Signature,
    ) -> Result<Vec<Issued>, Error> {
        self.pay(id, Paid::Signature(signature))
    }

    fn pay(&self, id: &ProposalId, paid: Paid<'_>) -> Result<Vec<Issued>, Error> {
        let Row {
            lock,
            keyset,
            anchor,
        } = self
            .store
            .read(|c| self.row(c, id))?
            .ok_or_else(|| self.not_a_hash_lock(id))?;
        let pays = match paid {
            Paid::Preimage(preimage) => lock.lock_terms().pays(preimage),
            Paid::Signature(signature) => {
                (lock.lock_terms().signature()).is_some_and(|terms| terms.pays(id, signature))
            }
        };
        if !pays {
            return Err(match paid {
                Paid::Preimage(_) => Refusal::Preimage,
                Paid::Signature(_) => Refusal::Signature,
            }
            .into());
        }
        let (keys, _) = self.keys(&keyset)?;
        // A replay issues nothing and commits nothing: the write below
        // stays the authority, should it race a first settlement.
        match self.store.read(|c| settled_of(c, id))? {
            Some(Settled::Pay) => return self.store.read(|c| issued_branch(c, id, Branch::Pay)),
            Some(Settled::Refund) => return Err(Refusal::Settled.into()),
            None => {}
        }
        let outputs = lock.proposal.outputs();
        let hub_payee = self.pays_hub(&lock.proposal)?.is_some();
        let issuances = issue_all(keys, id, Branch::Pay, outputs)?;
        let synced = self.synced_tip();
        let settled = self.store.write(|tx| {
            match settled_of(tx, id)? {
                Some(Settled::Pay) => return Ok(None),
                Some(Settled::Refund) => return Err(Refusal::Settled.into()),
                None => {}
            }
            if !hub_payee && !activated(tx, id, lock.timed(), anchor)? {
                let (top, _) = tip(tx)?.ok_or(Refusal::NoChain)?;
                if top >= lock.timed().expiry() {
                    return Err(Refusal::LockExpired.into());
                }
                // It may have expired on a chain the hub has not scanned.
                if !SyncedTip::holds(synced, tx)? {
                    return Err(Refusal::Unsynced.into());
                }
            }
            issue(tx, id, outputs, &issuances)?;
            let updated = match paid {
                Paid::Preimage(preimage) => tx.execute(
                    "UPDATE locks SET preimage = ?2, settled = 'pay', settled_at = ?3 WHERE id = ?1",
                    params![id.as_bytes(), preimage, now()],
                )?,
                Paid::Signature(signature) => tx.execute(
                    "UPDATE signature_locks SET signature = ?2, settled = 'pay', settled_at = ?3
                     WHERE id = ?1",
                    params![id.as_bytes(), &signature.0[..], now()],
                )?,
            };
            if updated != 1 {
                return Err(Error::Halted);
            }
            let fee = if lock.own {
                Msat::ZERO
            } else {
                lock.proposal.fee()
            };
            count_fee(tx, id, Branch::Pay, fee)?;
            let proposal = hex::encode(id.as_bytes());
            let amount = lock_amount(tx, id)?;
            notify(
                tx,
                &Notice::Settled {
                    proposal,
                    amount,
                    fee,
                    branch: Settled::Pay,
                },
            )?;
            Ok(Some(()))
        })?;
        if settled.is_some() {
            tracing::info!(proposal = %hex::encode(id.as_bytes()), "lock paid");
        }
        self.store.read(|c| issued_branch(c, id, Branch::Pay))
    }

    /// The issuances of the refund branch of lock `id`, once the scan shows
    /// it expired at depth unactivated, unless the hub paid it. An own lock's refund
    /// returns to the hub, which issues nothing.
    pub fn refund(&self, id: &ProposalId) -> Result<Vec<Issued>, Error> {
        self.refund_as(id, Why::Expired)
    }

    /// The issuances of the refund branch of lock `id` at once, before it
    /// expires: `releases`, with the owners of each of its Pay outputs
    /// giving it up ([`licash::release`]), cover them all. Refused for a
    /// lock of the hub's own notes and one that pays the hub; settled the
    /// other way, it is [`Refusal::Settled`]; a note given up that a claim on
    /// Bitcoin holds is [`Refusal::Spent`], for the lock may be paid there.
    /// The releases are kept, and cited against any claim filed since of the
    /// notes they gave up ([`Hub::found`]). Asked
    /// again once refunded, it answers the refund's issuances and commits
    /// nothing.
    pub fn refund_released(
        &self,
        id: &ProposalId,
        releases: &[Release],
    ) -> Result<Vec<Issued>, Error> {
        let Row { lock, keyset, .. } = self
            .store
            .read(|c| self.row(c, id))?
            .ok_or(Refusal::UnknownLock)?;
        if lock.own {
            return Err(Refusal::NotReleasable("the hub's own lock").into());
        }
        if self.pays_hub(&lock.proposal)?.is_some() {
            return Err(Refusal::NotReleasable("the lock pays the hub").into());
        }
        let decoded = self.keyset_of(&keyset)?;
        covers_pay(decoded, &lock.proposal, releases)?;
        for release in releases {
            let evidence = release.to_evidence();
            let read = evidence_from_bytes(
                decoded,
                licash::recovery::WIDE_FROM,
                &evidence_to_bytes(std::slice::from_ref(&evidence)),
            )?;
            let voids = read.len() == 1
                && release
                    .identities()
                    .all(|y| voids_note(decoded, y, &read[0]).unwrap_or(false));
            if !voids {
                return Err(Refusal::NotReleasable("a release the statement does not read").into());
            }
        }
        self.refund_as(id, Why::Released(releases))
    }

    fn refund_as(&self, id: &ProposalId, why: Why<'_>) -> Result<Vec<Issued>, Error> {
        let Row {
            lock,
            keyset,
            anchor,
        } = self
            .store
            .read(|c| self.row(c, id))?
            .ok_or_else(|| self.not_a_hash_lock(id))?;
        let (keys, _) = self.keys(&keyset)?;
        // As in `settle`.
        match self.store.read(|c| settled_of(c, id))? {
            Some(Settled::Refund) => {
                return self.store.read(|c| issued_branch(c, id, Branch::Refund));
            }
            Some(Settled::Pay) => return Err(Refusal::Settled.into()),
            None => {}
        }
        let timed = lock.proposal.lock().expect("a lock");
        let outputs = timed.refund();
        let issuances = if lock.own {
            Vec::new()
        } else {
            issue_all(keys, id, Branch::Refund, outputs)?
        };
        let refunded = self.store.write(|tx| {
            match settled_of(tx, id)? {
                Some(Settled::Refund) => return Ok(false),
                Some(Settled::Pay) => return Err(Refusal::Settled.into()),
                None => {}
            }
            match why {
                Why::Expired => expired_at_depth(tx, id, lock.timed(), anchor)?,
                Why::Released(releases) => keep_releases(tx, id, releases)?,
            }
            if !lock.own {
                issue(tx, id, outputs, &issuances)?;
            }
            let table = match lock.lock_terms() {
                LockTerms::Signature(_) => "signature_locks",
                _ => "locks",
            };
            let updated = tx.execute(
                &format!("UPDATE {table} SET settled = 'refund', settled_at = ?2 WHERE id = ?1"),
                params![id.as_bytes(), now()],
            )?;
            if updated != 1 {
                return Err(Error::Halted);
            }
            let proposal = hex::encode(id.as_bytes());
            let amount = lock_amount(tx, id)?;
            let fee = if lock.own { Msat::ZERO } else { timed.fee() };
            count_fee(tx, id, Branch::Refund, fee)?;
            notify(
                tx,
                &Notice::Settled {
                    proposal,
                    amount,
                    fee,
                    branch: Settled::Refund,
                },
            )?;
            Ok(true)
        })?;
        if refunded {
            tracing::info!(proposal = %hex::encode(id.as_bytes()), "lock refunded");
        }
        self.store.read(|c| issued_branch(c, id, Branch::Refund))
    }

    /// The hub's own locks it may yet pay ([`Hub::lock_own`]), whose
    /// backing must be kept until they are settled: unsettled, and not
    /// refundable, expired at depth unactivated on every block scanned.
    pub fn live_own_locks(&self) -> Result<Vec<Lock>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM locks WHERE own = 1 AND settled IS NULL ORDER BY expiry_height, id",
            )?;
            let ids = stmt.query_map([], |r| r.get::<_, [u8; 32]>(0))?;
            let ids: Vec<[u8; 32]> = ids.collect::<Result<_, _>>()?;
            let mut live = Vec::new();
            for id in ids {
                let Some(Row { lock, anchor, .. }) = self.row(c, &ProposalId::from_bytes(id))?
                else {
                    continue;
                };
                match expired_at_depth(c, &lock.proposal.id(), lock.timed(), anchor) {
                    Ok(()) => {}
                    // Not known refundable, as with a gap in the scan: live.
                    Err(
                        Error::Refused(Refusal::Unexpired | Refusal::Activated) | Error::Halted,
                    ) => live.push(lock),
                    Err(e) => return Err(e),
                }
            }
            Ok(live)
        })
    }

    /// Lock `id` as the hub holds it.
    pub fn locked(&self, id: &ProposalId) -> Result<Lock, Error> {
        let row = self.store.read(|c| self.row(c, id))?;
        Ok(row.ok_or(Refusal::UnknownLock)?.lock)
    }

    /// What a hash-lock path says of `id`, which it holds none of: a
    /// transaction lock, which only [`Hub::decide`] serves, or unknown.
    fn not_a_hash_lock(&self, id: &ProposalId) -> Error {
        match self.store.read(|c| txlocks::is_tx_lock(c, id)) {
            Ok(true) => Refusal::TxLock.into(),
            Ok(false) => Refusal::UnknownLock.into(),
            Err(e) => e,
        }
    }

    /// The owner signatures the lock `id` was made with, for its payee to
    /// prove it on Bitcoin with its certificate: the hub's own too (a
    /// deposit's or a Lightning receipt's, [`Hub::lock_own`]), Plain as
    /// any, for its payee to activate it should the hub keep its notes.
    pub fn lock_signatures(&self, id: &ProposalId) -> Result<Vec<Signature>, Error> {
        let signed: Option<Vec<u8>> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT signed FROM locks WHERE id = ?1
                 UNION ALL SELECT signed FROM tx_locks WHERE id = ?1",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let signed = signed.ok_or(Refusal::UnknownLock)?;
        Ok(SignedProposal::plain_signatures(&signed)?)
    }

    /// The hub's own lock under `hash`, if any ([`Hub::lock_own`]).
    pub fn own_lock_of(&self, hash: &[u8; 32]) -> Result<Option<Lock>, Error> {
        self.store.read(|c| self.own_lock(c, hash))
    }
}

impl Hub {
    /// Refuse a lock whose branches pay the hub less than its fees, or take
    /// more outputs than its contracts read: both need no witness.
    pub(crate) fn check_cost(&self, proposal: &Proposal, timed: &TimedLock) -> Result<(), Error> {
        for outputs in [proposal.outputs().len(), timed.refund().len()] {
            self.check_outputs(outputs)?;
        }
        self.check_fees(proposal, timed)
    }

    fn check_fees(&self, proposal: &Proposal, timed: &TimedLock) -> Result<(), Error> {
        let fees = self.policy.fees();
        for (paid, due) in [
            (proposal.fee(), fees.locking().due(proposal.outputs().len())),
            (timed.fee(), fees.refunding().due(timed.refund().len())),
        ] {
            if paid < due {
                return Err(Refusal::Fee { due, paid }.into());
            }
        }
        Ok(())
    }

    /// Check `terms` against the hub's chain and timing: the height by
    /// which it decides the lock, expired at depth, with its reaction.
    fn admit(&self, tx: &Savepoint<'_>, terms: Timed<'_>) -> Result<u32, Error> {
        self.admit_window(
            tx,
            terms.checkpoint(),
            terms.profile(),
            (terms.expiry(), terms.depth()),
            (self.policy.timing.min_depth, None),
        )
    }

    /// [`Hub::admit`] of a lock on `checkpoint`, of `profile`, living to
    /// `expiry` and buried `depth` deep, of at least `least` depth, and, of
    /// a transaction lock, starting at the height given, not below the
    /// scanned tip.
    pub(crate) fn admit_window(
        &self,
        tx: &Savepoint<'_>,
        checkpoint: &[u8; 32],
        profile: licash::spend::ChainProfile,
        (expiry, depth): (u32, u32),
        (least, start): (u32, Option<u32>),
    ) -> Result<u32, Error> {
        let t = self.policy.timing;
        let checkpoint = checkpoint_of(tx, checkpoint)?.ok_or(Refusal::Checkpoint("unknown"))?;
        if checkpoint.profile() != profile {
            return Err(Refusal::Checkpoint("another chain").into());
        }
        if depth < least {
            return Err(Refusal::Timing("depth below the hub's least").into());
        }
        if !SyncedTip::holds(self.synced_tip(), tx)? {
            return Err(Refusal::Unsynced.into());
        }
        let (now, _) = tip(tx)?.ok_or(Refusal::NoChain)?;
        if start.is_some_and(|start| start < now) {
            return Err(Refusal::Timing("start below the block the hub scanned").into());
        }
        let hop = Hop {
            window: t.window,
            confirm: 0,
            detect: 0,
            margin: 0,
            depth,
            reaction: t.reaction,
        };
        if !hop.admits(now, expiry) {
            return Err(Refusal::Timing("expiry outside the hub's response window").into());
        }
        // Admitted, so this sum fits.
        let decide_by = expiry + depth + t.reaction;
        if u64::from(decide_by) > u64::from(checkpoint.height()) + u64::from(t.max_headers) {
            return Err(Refusal::Timing("beyond the checkpoint's header budget").into());
        }
        Ok(decide_by)
    }

    /// Record lock `signed` and reserve its outputs, before its inputs are
    /// retired. Its preimage is known if an activation published it; a
    /// signature lock's signature is its caller's to keep.
    fn record(
        &self,
        tx: &Savepoint<'_>,
        signed: &SignedProposal,
        certificate: &Certificate,
        amount: Option<Msat>,
        decide_by: u32,
        own: bool,
    ) -> Result<(), Error> {
        let proposal = signed.proposal();
        let timed = proposal.lock().expect("a lock");
        let terms = Timed::of(timed.terms()).ok_or(Refusal::TxLock)?;
        let id = proposal.id();
        tx.execute(
            "INSERT INTO proposals (id, keyset, created_at) VALUES (?1, ?2, ?3)",
            params![id.as_bytes(), proposal.keyset_id(), now()],
        )?;
        self.reserve(tx, proposal, timed)?;
        if matches!(terms, Timed::Point(_)) {
            read_points(tx)?;
        }
        let preimage = terms.revealed(tx)?;
        let (hash, point) = terms.keys(&id);
        tx.execute(
            "INSERT INTO locks (id, hash, checkpoint, expiry_height, depth, decide_by_height, proposal, signed,
                                certificate, amount, own, preimage, point)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id.as_bytes(),
                hash,
                terms.checkpoint(),
                terms.expiry(),
                terms.depth(),
                decide_by,
                proposal.commitment_bytes(),
                signed.to_bytes(),
                certificate.to_bytes(),
                amount.map(|a| sql(a.msat())).transpose()?,
                own,
                preimage,
                point,
            ],
        )?;
        if let Timed::Signature(terms) = terms {
            tx.execute(
                "INSERT INTO signature_locks (id, terms) VALUES (?1, ?2)",
                params![id.as_bytes(), terms.to_bytes()],
            )?;
        }
        Ok(())
    }

    /// Reserve the outputs of both branches of lock `proposal`, once each.
    pub(crate) fn reserve(
        &self,
        tx: &Savepoint<'_>,
        proposal: &Proposal,
        timed: &TimedLock,
    ) -> Result<(), Error> {
        reserve_outputs(tx, proposal, Branch::Pay, proposal.outputs())?;
        reserve_outputs(tx, proposal, Branch::Refund, timed.refund())
    }

    fn row(&self, c: &Connection, id: &ProposalId) -> Result<Option<Row>, Error> {
        type Raw = (
            [u8; 32],
            Vec<u8>,
            Vec<u8>,
            u32,
            bool,
            Option<[u8; 32]>,
            Option<String>,
            Option<[u8; 64]>,
            Option<Vec<u8>>,
            Option<String>,
        );
        let raw: Option<Raw> = c
            .query_row(
                "SELECT p.keyset, l.proposal, l.certificate, c.height, l.own, l.preimage,
                        coalesce(l.settled, s.settled), s.signature, s.terms, l.settled
                 FROM locks l JOIN proposals p ON p.id = l.id
                 JOIN checkpoints c ON c.commitment = l.checkpoint
                 LEFT JOIN signature_locks s ON s.id = l.id
                 WHERE l.id = ?1",
                [id.as_bytes()],
                |r| {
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
                    ))
                },
            )
            .optional()?;
        let Some((
            keyset,
            proposal,
            certificate,
            anchor,
            own,
            preimage,
            settled,
            signature,
            extension,
            locked_settled,
        )) = raw
        else {
            return Ok(None);
        };
        let decoded = self.keyset_of(&keyset)?;
        let proposal = Proposal::from_commitment_bytes(&proposal)?;
        // A signature lock has its extension row, of its terms, and only it
        // is settled there: any other state is a ledger damaged, which
        // settles nothing.
        let kept = match proposal.lock().map(|lock| lock.terms()) {
            Some(LockTerms::Signature(terms)) => {
                locked_settled.is_none()
                    && preimage.is_none()
                    && extension.as_deref() == Some(&terms.to_bytes()[..])
            }
            _ => extension.is_none() && signature.is_none(),
        };
        if !kept {
            return Err(Error::Halted);
        }
        let lock = Lock {
            proposal,
            certificate: Certificate::from_bytes(decoded, &certificate)?,
            settled: settled.as_deref().map(Settled::parse).transpose()?,
            preimage,
            signature: signature.map(Signature),
            own,
        };
        Ok(Some(Row {
            lock,
            keyset,
            anchor,
        }))
    }

    fn own_lock(&self, c: &Connection, hash: &[u8; 32]) -> Result<Option<Lock>, Error> {
        let id: Option<[u8; 32]> = c
            .query_row(
                "SELECT id FROM locks WHERE hash = ?1 AND own = 1",
                [hash],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = id else { return Ok(None) };
        Ok(self
            .row(c, &ProposalId::from_bytes(id))?
            .map(|row| row.lock))
    }

    /// What `proposal`, a lock, pays the hub if its pay branch is the hub's
    /// alone: every output of it is one the hub's address derived at its
    /// position and, unmasking the amount it carries, finds in the
    /// commitment. The hub learns nothing else of a lock's amounts.
    pub(crate) fn pays_hub(&self, proposal: &Proposal) -> Result<Option<Msat>, Error> {
        let keyset = self.keyset_of(proposal.keyset_id())?;
        let received = self.secrets()?.owner.scan_key().receive(keyset, proposal)?;
        let pay: Vec<_> = received
            .iter()
            .filter(|r| r.branch == Branch::Pay)
            .collect();
        if pay.is_empty() || pay.len() != proposal.outputs().len() {
            return Ok(None);
        }
        Ok(Some(pay.iter().fold(Msat::ZERO, |sum, r| {
            sum.saturating_add(r.derivation.amount())
        })))
    }
}

/// Reserve `outputs`, the `branch` of lock `proposal`'s, once each: an
/// output issued or reserved before is [`Refusal::Reissued`].
fn reserve_outputs(
    tx: &Savepoint<'_>,
    proposal: &Proposal,
    branch: Branch,
    outputs: &[Output],
) -> Result<(), Error> {
    let id = proposal.id();
    for (i, output) in outputs.iter().enumerate() {
        let inserted = tx.execute(
            "INSERT INTO issued (commitment, keyset, proposal, position)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
            params![
                &output.commitment().0,
                proposal.keyset_id(),
                id.as_bytes(),
                address::index(branch, i)?,
            ],
        )?;
        if inserted == 0 {
            return Err(Refusal::Reissued.into());
        }
    }
    Ok(())
}

/// What the hub holds of the lock request `id`.
enum Standing {
    /// Admitted as a hash, point or transaction lock, in any state.
    Admitted,
    /// Voided ([`Hub::void_lock`]).
    Voided,
    Unknown,
}

fn standing(c: &Connection, id: &ProposalId) -> Result<Standing, Error> {
    if is_hash_lock(c, id)? || txlocks::is_tx_lock(c, id)? {
        Ok(Standing::Admitted)
    } else if is_voided(c, id)? {
        Ok(Standing::Voided)
    } else {
        Ok(Standing::Unknown)
    }
}

/// Whether the lock request `id` was voided ([`Hub::void_lock`]).
pub(crate) fn is_voided(c: &Connection, id: &ProposalId) -> Result<bool, Error> {
    Ok(c.query_row(
        "SELECT 1 FROM voided WHERE id = ?1",
        [id.as_bytes()],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

/// What a lock is paid on.
#[derive(Clone, Copy)]
enum Paid<'a> {
    Preimage(&'a [u8; 32]),
    Signature(&'a Signature),
}

/// Why a lock is refunded.
#[derive(Clone, Copy)]
enum Why<'a> {
    /// It expired at depth unactivated.
    Expired,
    /// The owners of its Pay outputs gave them up.
    Released(&'a [Release]),
}

/// Keep `releases` of lock `id`, and the identities each gave up. Refused if
/// a claim on Bitcoin holds one of them: it may have been answered already,
/// with no release to cite.
fn keep_releases(tx: &Savepoint<'_>, id: &ProposalId, releases: &[Release]) -> Result<(), Error> {
    for release in releases {
        let ys: Vec<[u8; 64]> = release.identities().map(Message::to_bytes).collect();
        if claims::claimed(tx, &ys)? {
            tracing::warn!(proposal = %hex::encode(id.as_bytes()), "a release of claimed notes refused");
            return Err(Refusal::Spent.into());
        }
        let release_id = release.id();
        tx.execute(
            "INSERT INTO releases (id, lock, bytes, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT DO NOTHING",
            params![
                release_id.as_bytes(),
                id.as_bytes(),
                release.to_bytes(),
                now()
            ],
        )?;
        for y in release.identities() {
            tx.execute(
                "INSERT INTO released (y, release) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                params![y.to_bytes(), release_id.as_bytes()],
            )?;
        }
    }
    Ok(())
}

/// The issuances of `outputs`, the `branch` of lock `id`'s, each at the
/// lock's id and its position: the same whenever the hub makes them, so
/// that a hub that stopped before storing them issues the same.
pub(crate) fn issue_all(
    keys: &licash::note::IssuerKeys,
    id: &ProposalId,
    branch: Branch,
    outputs: &[Output],
) -> Result<Vec<Issued>, Error> {
    outputs
        .iter()
        .enumerate()
        .map(|(i, output)| {
            Ok(keys.value().issue(
                id.as_bytes(),
                address::index(branch, i)?,
                &output.commitment(),
            )?)
        })
        .collect()
}

/// Fill the reserved `outputs` of lock `id` with their `issuances`.
pub(crate) fn issue(
    tx: &Savepoint<'_>,
    id: &ProposalId,
    outputs: &[Output],
    issuances: &[Issued],
) -> Result<(), Error> {
    for (output, issuance) in outputs.iter().zip(issuances) {
        let updated = tx.execute(
            "UPDATE issued SET issued_at = ?3, issuance = ?4
             WHERE commitment = ?1 AND proposal = ?2 AND issued_at IS NULL",
            params![
                &output.commitment().0,
                id.as_bytes(),
                now(),
                issuance.to_bytes()
            ],
        )?;
        if updated != 1 {
            return Err(Error::Halted);
        }
    }
    Ok(())
}

/// The stored issuances of `branch` of lock `id`, in output order.
pub(crate) fn issued_branch(
    c: &Connection,
    id: &ProposalId,
    branch: Branch,
) -> Result<Vec<Issued>, Error> {
    let range = match branch {
        Branch::Pay => (0, i64::from(REFUND_INDEX)),
        Branch::Refund => (i64::from(REFUND_INDEX), i64::MAX),
    };
    let mut rows = c.prepare(
        "SELECT issuance FROM issued
         WHERE proposal = ?1 AND position >= ?2 AND position < ?3 AND issuance IS NOT NULL
         ORDER BY position",
    )?;
    let rows = rows.query_map(params![id.as_bytes(), range.0, range.1], |r| {
        r.get::<_, Vec<u8>>(0)
    })?;
    rows.map(|bytes| Ok(Issued::from_bytes(&bytes?)?)).collect()
}

pub(crate) fn tip(c: &Connection) -> Result<Option<(u32, [u8; 32])>, Error> {
    Ok(c.query_row(
        "SELECT height, hash FROM blocks ORDER BY height DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?)
}

fn block_at(c: &Connection, height: u32) -> Result<Option<[u8; 32]>, Error> {
    Ok(
        c.query_row("SELECT hash FROM blocks WHERE height = ?1", [height], |r| {
            r.get(0)
        })
        .optional()?,
    )
}

pub(crate) fn checkpoint_of(
    c: &Connection,
    commitment: &[u8; 32],
) -> Result<Option<Checkpoint>, Error> {
    let bytes: Option<Vec<u8>> = c
        .query_row(
            "SELECT bytes FROM checkpoints WHERE commitment = ?1",
            [commitment],
            |r| r.get(0),
        )
        .optional()?;
    bytes.map(|b| Ok(Checkpoint::from_bytes(&b)?)).transpose()
}

pub(crate) fn newest_checkpoint(c: &Connection) -> Result<Option<Checkpoint>, Error> {
    let bytes: Option<Vec<u8>> = c
        .query_row(
            "SELECT bytes FROM checkpoints ORDER BY height DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    bytes.map(|b| Ok(Checkpoint::from_bytes(&b)?)).transpose()
}

/// Whether `id` is a hash lock of the hub's.
pub(crate) fn is_hash_lock(c: &Connection, id: &ProposalId) -> Result<bool, Error> {
    Ok(
        c.query_row("SELECT 1 FROM locks WHERE id = ?1", [id.as_bytes()], |_| {
            Ok(())
        })
        .optional()?
        .is_some(),
    )
}

pub(crate) fn settled_of(c: &Connection, id: &ProposalId) -> Result<Option<Settled>, Error> {
    let settled: Option<String> = c.query_row(
        "SELECT coalesce(l.settled, s.settled) FROM locks l
         LEFT JOIN signature_locks s ON s.id = l.id WHERE l.id = ?1",
        [id.as_bytes()],
        |r| r.get(0),
    )?;
    settled.as_deref().map(Settled::parse).transpose()
}

/// Whether the timed source `id` of `terms`, unsettled, is one the hub
/// would refund now ([`Hub::refund`]): its checkpoint known, of its chain,
/// and the lock expired at depth unactivated on every block scanned. False whenever that is not known, as with a
/// gap in the scan.
pub(crate) fn refundable(c: &Connection, id: &ProposalId, terms: Timed<'_>) -> Result<bool, Error> {
    let Some(checkpoint) = checkpoint_of(c, terms.checkpoint())? else {
        return Ok(false);
    };
    if checkpoint.profile() != terms.profile() {
        return Ok(false);
    }
    match expired_at_depth(c, id, terms, checkpoint.height()) {
        Ok(()) => Ok(true),
        Err(Error::Refused(Refusal::Unexpired | Refusal::Activated) | Error::Halted) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Check that a lock of `terms` from the checkpoint at `anchor` expired at
/// depth unactivated on every block scanned.
fn expired_at_depth(
    c: &Connection,
    id: &ProposalId,
    terms: Timed<'_>,
    anchor: u32,
) -> Result<(), Error> {
    let decided = terms.expiry().checked_add(terms.depth());
    let (top, _) = tip(c)?.ok_or(Error::Halted)?;
    if decided.is_none_or(|at| top < at) {
        return Err(Refusal::Unexpired.into());
    }
    // Every block from the checkpoint to the tip was scanned.
    let scanned: u32 = c.query_row(
        "SELECT count(*) FROM blocks WHERE height > ?1 AND height <= ?2",
        params![anchor, top],
        |r| r.get(0),
    )?;
    if scanned != top - anchor {
        return Err(Error::Halted);
    }
    if activated(c, id, terms, anchor)? {
        return Err(Refusal::Activated.into());
    }
    Ok(())
}

/// Whether an activation of the lock's secret (of its hash, or of its
/// point) or of a signature its terms require of lock `id`'s proposal was
/// ever scanned between its checkpoint and its expiry, on any branch.
fn activated(
    c: &Connection,
    id: &ProposalId,
    terms: Timed<'_>,
    anchor: u32,
) -> Result<bool, Error> {
    let (by, key): (&str, Vec<u8>) = match terms {
        Timed::Hash(terms) => ("hash", terms.hash().to_vec()),
        Timed::Point(terms) => ("point", terms.point().0.to_vec()),
        Timed::Signature(_) => {
            return Ok(c
                .query_row(
                    "SELECT 1 FROM signature_records
                     WHERE proposal = ?1 AND height > ?2 AND height < ?3 LIMIT 1",
                    params![id.as_bytes(), anchor, terms.expiry()],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        }
    };
    Ok(c.query_row(
        &format!(
            "SELECT 1 FROM activations WHERE {by} = ?1 AND height > ?2 AND height < ?3 LIMIT 1"
        ),
        params![key, anchor, terms.expiry()],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

/// The amount of lock `id`, if the hub knows it ([`Hub::pays_hub`]).
fn lock_amount(c: &Connection, id: &ProposalId) -> Result<Option<Msat>, Error> {
    let msat = c.query_row(
        "SELECT amount FROM locks WHERE id = ?1",
        [id.as_bytes()],
        |r| r.get::<_, Option<i64>>(0),
    )?;
    Ok(msat.map(|m| Msat::from_msat(m as u64)))
}
