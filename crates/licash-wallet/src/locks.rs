//! Timed locks pay on a hash preimage, point scalar or signature, or
//! return to the wallet once the lock expires unpaid.
//!
//! A lock is recorded before its hub hears of it, as a send is. Its hub
//! certifies it, then settles one branch: the pay branch once someone
//! reveals the preimage, the refund branch once the lock expired at depth
//! unactivated. The wallet keeps its notes of the branch settled, its
//! change or its refund. A lock its hub refused before certifying it may
//! yet be recorded there, for the request carries its owners' signatures:
//! its notes stay reserved, and the hub is asked to void the request,
//! which issues its refund branch at once. Only an input shown spent by
//! another proposal gives a lock up and frees its notes: also when its
//! void is refused as spent, which the hub's proof ends.
//!
//! A lock of several notes is asked about at its hub before it is signed,
//! and one over a note shown spent is not made (`Wallet::unspent_selection`).
//!
//! The wallet reveals the preimage of a lock that pays it only well before
//! the lock expires, while its hub must still pay it.

use bitcoin::hashes::{sha256, Hash};
use licash::{
    address::{self, Address, Ephemeral},
    amount::Msat,
    authorization::{Authorization, SignedProposal},
    claim::Branch,
    crypto::{Point, Signature},
    note::{Keyset, Note},
    receipt::{Invoice, Order},
    release::{covers_pay, Release},
    spend::{LockTerms, PointTerms, Proposal, ProposalId, SignatureTerms, TimedLock, TimedTerms},
    value::Issued as Issuance,
};
use licash_api::{
    swaps::{self, ReleaseRequest, Released, FEATURE_RELEASE, RELEASE},
    Code, Info, Issued, Locked, Problem, Refund, RefundReleased, Settle, Settled,
    FEATURE_LOCK_VOID, FEATURE_POINT_LOCKS, FEATURE_REFUND_RELEASED, REFUND_RELEASED,
};
use rusqlite::{params, OptionalExtension, Row};

mod private;
pub use private::PrivateDraft;
mod receipts;
pub use receipts::verify_receipt_proof;

use crate::{
    hub_url, inquiry::Shown, insert_note, invalid, market, now, outputs, payment_id, prove, sql,
    unavailable, Error, Received, Step, Transport, Wallet,
};

/// The terms of a hash, point or signature lock.
pub(crate) fn secret_terms(proposal: &Proposal) -> Result<&LockTerms, Error> {
    let terms = (proposal.lock())
        .ok_or_else(|| Error::Invalid("a lock of no terms".into()))?
        .terms();
    match terms {
        LockTerms::Tx(_) => Err(Error::Invalid(
            "a transaction lock is not a hash lock".into(),
        )),
        terms => Ok(terms),
    }
}

/// What a lock of `terms` (of [`secret_terms`]) is paid by, as its `hash`
/// column keeps it: the hash, point's x coordinate or signature commitment.
pub(crate) fn digest(terms: &LockTerms) -> [u8; 32] {
    match terms {
        LockTerms::Point(terms) => terms.point().x_only(),
        LockTerms::Signature(terms) => *terms.commitment(),
        LockTerms::Hash(terms) => *terms.hash(),
        LockTerms::Tx(terms) => *terms.txid(),
    }
}

/// The point of a lock of `terms`, if it is a point lock.
pub(crate) fn point_of(terms: &LockTerms) -> Option<[u8; 33]> {
    terms.point().map(|terms| terms.point().0)
}

/// The expiry and depth of a lock of `terms` (of [`secret_terms`]).
pub(crate) fn horizon(terms: &LockTerms) -> (u32, u32) {
    match terms {
        LockTerms::Hash(terms) => (terms.expiry(), terms.depth()),
        LockTerms::Point(terms) => (terms.expiry(), terms.depth()),
        LockTerms::Signature(terms) => (terms.expiry(), terms.depth()),
        LockTerms::Tx(terms) => (terms.expiry(), terms.depth()),
    }
}

/// Refuse a lock at the hub at `url`, of `info`, if it now asks a depth
/// above `most`, the one the lock was timed for.
pub(crate) fn within_depth(url: &str, info: &Info, most: u32) -> Result<(), Error> {
    match info.locks.as_ref().map(|l| l.min_depth.max(1)) {
        Some(asked) if asked > most => Err(Error::Invalid(format!(
            "hub {url} asks a lock depth of {asked}, more than the {most} the lock was timed for"
        ))),
        _ => Ok(()),
    }
}

/// The checkpoint's commitment a lock of `terms` (of [`secret_terms`])
/// names.
pub(crate) fn checkpoint_of(terms: &LockTerms) -> [u8; 32] {
    match terms {
        LockTerms::Hash(terms) => *terms.checkpoint(),
        LockTerms::Point(terms) => *terms.checkpoint(),
        LockTerms::Signature(terms) => *terms.checkpoint(),
        LockTerms::Tx(terms) => *terms.checkpoint(),
    }
}

/// What a lock is paid by, as its payer names it.
#[derive(Clone, Copy)]
pub(crate) enum Condition {
    /// The preimage of a hash.
    Hash([u8; 32]),
    /// The scalar of a point (graph 21 or later), at a hub naming
    /// [`FEATURE_POINT_LOCKS`].
    Point(Point),
    Signature([u8; 32], [u8; 32]),
}

impl From<[u8; 32]> for Condition {
    fn from(hash: [u8; 32]) -> Self {
        Self::Hash(hash)
    }
}

/// Blocks before its expiry after which the wallet no longer claims a
/// lock: its hub pays a claim only before the lock expires. Counted at
/// the higher of its hub's height and the chain's as the wallet knows it
/// of itself ([`Wallet::tip`]), if it does.
pub const CLAIM_MARGIN: u32 = 3;

/// Blocks before its expiry within which the wallet reveals no preimage of
/// a protected lock (a deposit's) that a contract of its claims
/// ([`Wallet::guard_reveals`]), at the higher of its hub's height and the
/// chain's as the wallet knows it of itself ([`Wallet::tip`]): should the
/// hub not issue its notes, the wallet still activates the lock on Bitcoin
/// in time for that contract's recovery to claim them, from the 12 blocks
/// before its expiry an activation is made from, with a few blocks' slack
/// for the round that makes it. A lock shown later is left to expire. A
/// wallet that does not know the chain's height of itself reveals none,
/// as its hub's word is no protection from its hub: the lock waits until
/// it does.
pub const PROTECTED_MARGIN: u32 = 15;

/// Why a lock's protection could not be told ([`Wallet::protection_known`]).
enum Unprotected {
    /// Contracts protect notes at its hub and none claims the lock.
    Unclaimable,
    /// The wallet was never told a chain of its own to check its checkpoint
    /// against.
    NoChain,
    Unknown,
}

/// How a claim reveals its preimage to the lock's hub.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reveal {
    /// Only with [`CLAIM_MARGIN`] blocks left.
    Margin,
    /// As its contracts allow ([`Wallet::guard_reveals`]): where one
    /// claims the lock, only with [`PROTECTED_MARGIN`] blocks left.
    Protected,
    /// Public already: as late as the hub pays.
    Public,
    /// Settled by its hub with a preimage it made, its notes claimed
    /// otherwise should they never come: as late as the hub pays, and
    /// never owed ([`Wallet::claim_issued`]).
    Issued,
}

/// A lock made, and where it stands.
#[derive(Clone, Debug)]
pub struct Lock {
    pub id: String,
    pub hub: String,
    pub payee: Address,
    /// Of a transaction lock ([`Lock::tx`]), the transaction's id; of a
    /// point lock ([`Lock::point`]), its point's x coordinate. For a
    /// signature lock this is the application commitment.
    pub hash: [u8; 32],
    /// Of a point lock ([`Wallet::lock_point`]), the compressed point whose
    /// scalar pays it: none of a hash lock.
    pub point: Option<[u8; 33]>,
    /// Whether this lock pays on a signature. Its paid value is the
    /// digest of the signature kept by [`Wallet::signature_for_lock`].
    pub signature_lock: bool,
    /// Whether it waits for a transaction ([`Wallet::lock_tx`]), not for
    /// the preimage of `hash`; its [`LockState::Paid`] names the
    /// transaction's id.
    pub tx: bool,
    /// Paid to the payee.
    pub amount: Msat,
    /// Paid to the hub on top, in the pay branch.
    pub fee: Msat,
    /// The height from which, at its depth, the lock is refunded unpaid.
    pub expiry: u32,
    pub state: LockState,
    /// The Lightning invoice a swap provider pays for the lock, if any.
    pub via: Option<Via>,
    /// Why the provider failed or refused to pay the invoice:
    /// the lock is refunded, once expired if paying a provider.
    pub failure: Option<String>,
    /// What it cost this wallet once settled: the notes it spent less those
    /// its branch returned, what it paid included; for a refund, the hub's
    /// refund fee.
    pub cost: Option<Msat>,
    pub created_at: i64,
}

/// A Lightning invoice a swap provider pays from its own node for a lock to
/// it, which it claims with the preimage the payment buys.
#[derive(Clone, PartialEq, Eq)]
pub struct Via {
    /// The provider's URL.
    pub provider: String,
    /// The BOLT11 invoice it is asked to pay.
    pub invoice: String,
    /// The Lightning address the invoice was fetched for, as
    /// `lightning_address` reads it: kept in this wallet alone, sent to no
    /// one, and left out of its `Debug`. None of a payment made to an
    /// invoice itself, of one made before it was kept, and of a wallet file
    /// that keeps it as no build here reads.
    pub lightning_address: Option<String>,
}

impl std::fmt::Debug for Via {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Via")
            .field("provider", &self.provider)
            .field("invoice", &self.invoice)
            .field(
                "lightning_address",
                &self.lightning_address.as_ref().map(|_| ".."),
            )
            .finish()
    }
}

/// Where Lightning addresses are kept, apart from the routes: a label that
/// a file of another version, or a failure to keep it, leaves out without
/// touching the payment.
mod address_book {
    use licash::spend::ProposalId;
    use rusqlite::{Connection, OptionalExtension, Transaction};

    const COMPONENT: &str = "lock_addresses";
    const VERSION: i64 = 1;

    /// No foreign keys, indexes or triggers: nothing an earlier build
    /// writing the wallet's tables could ever trip over.
    const SCHEMA: &str = "
-- The Lightning address a lock paying an invoice through a provider was
-- made for, by lock id: a lock has a row only if it was made for one.
CREATE TABLE lock_addresses (
    lock BLOB PRIMARY KEY,
    address TEXT NOT NULL
) STRICT;
";

    /// Keep `address` for the lock `id` in `tx`, if this build writes the
    /// component, as one step of it that the payment's transaction never
    /// fails for.
    pub(super) fn record(tx: &Transaction<'_>, id: &ProposalId, address: &str) {
        if tx.execute_batch("SAVEPOINT lock_address").is_err() {
            return;
        }
        let closed = match write(tx, id, address) {
            Ok(()) => "RELEASE lock_address",
            Err(_) => {
                tracing::debug!("a lightning address not kept");
                "ROLLBACK TO lock_address; RELEASE lock_address"
            }
        };
        let _ = tx.execute_batch(closed);
    }

    fn write(tx: &Transaction<'_>, id: &ProposalId, address: &str) -> Result<(), String> {
        let found = licash_store::component_version(tx, COMPONENT).map_err(|e| e.to_string())?;
        match found {
            Some(VERSION) => {}
            Some(_) => return Ok(()),
            None => licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA)
                .map_err(|e| e.to_string())?,
        }
        tx.execute(
            "INSERT OR IGNORE INTO lock_addresses (lock, address) VALUES (?1, ?2)",
            rusqlite::params![id.as_bytes(), address],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The address kept for the lock `id`: none unless the component is of
    /// [`VERSION`], and none if it cannot be read.
    pub(super) fn of(c: &Connection, id: &[u8; 32]) -> Option<String> {
        let found = licash_store::component_version(c, COMPONENT).ok()?;
        if found != Some(VERSION) {
            return None;
        }
        c.query_row(
            "SELECT address FROM lock_addresses WHERE lock = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }
}

/// The Lightning address `text` is, as it is kept: `name@domain` as
/// [`crate::lnurl_pay_target`] reads it, in lower case, none if `text` is
/// an LNURL, a URL, a host or anything else, or longer than an address
/// goes. A label to the payer, never checked against the invoice.
pub(crate) fn lightning_address(
    text: &str,
    network: licash::spend::ChainProfile,
) -> Option<String> {
    let (url, named) = crate::lnurl_pay_target(text, network)?;
    let (name, _) = named.split_once('@')?;
    (named.len() <= 320 && url.ends_with(&format!("/.well-known/lnurlp/{name}"))).then_some(named)
}

impl Lock {
    /// This lock with the Lightning address kept for it, if any.
    fn addressed(mut self, c: &rusqlite::Connection) -> Lock {
        let id = hex::decode(&self.id)
            .ok()
            .and_then(|id| <[u8; 32]>::try_from(id).ok());
        if let (Some(via), Some(id)) = (&mut self.via, id) {
            via.lightning_address = address_book::of(c, &id);
        }
        self
    }
}

/// Who pays the Lightning invoice a lock is made for, if any, once the
/// lock is certified.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Pays<'a> {
    Nothing,
    Receipt {
        max_fee: Msat,
        max_locked: Msat,
    },
    /// The swap provider at `provider`, to which it pays.
    Via {
        provider: &'a str,
        invoice: &'a str,
        lightning_address: Option<&'a str>,
    },
}

/// A lock at a hub that pays this wallet, as its hub holds it: certified,
/// so that its hub owes one branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    pub id: String,
    pub hub: String,
    /// What its pay branch pays this wallet.
    pub amount: Msat,
    /// Of a point lock ([`Incoming::point`]), its point's x coordinate.
    /// Of a signature lock, the application commitment.
    pub hash: [u8; 32],
    /// Of a point lock, the compressed point whose scalar pays it, which
    /// [`Wallet::claim`] takes as its secret: none of a hash lock.
    pub point: Option<[u8; 33]>,
    pub expiry: u32,
    /// The height its hub scanned to.
    pub height: u32,
    /// The branch its hub issued, if any.
    pub settled: Option<Settled>,
    /// Known once it was paid or activated on Bitcoin; of a point lock,
    /// its point's scalar.
    pub preimage: Option<[u8; 32]>,
}

/// Where a lock the wallet made stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LockState {
    /// Not certified yet: its hub may refuse it, which frees nothing, for
    /// it may hold its owners' signatures.
    Requested,
    /// Certified: it pays on the preimage, or is refunded once expired.
    Locked,
    /// Paid on this preimage, and its change kept.
    Paid([u8; 32]),
    /// Refunded, and the refund kept.
    Refunded,
    /// Refused by its hub, which did not void it (and why, with the
    /// refusal of the void if any): never asked again, its notes stay
    /// reserved, for the hub may hold its signatures. A recovery claims
    /// its refund once it expired at depth.
    Refused(String),
    /// Refused by its hub, which issued its refund branch at once, the
    /// refund kept: refused for good, its notes spent for that refund
    /// (and why it was refused).
    Voided(String),
    /// Given up by an earlier version, its notes freed, and why.
    Abandoned(String),
}

/// The branch a hub issued, its issuances and the preimage it paid on.
type Settlement = (Branch, Issued, Option<[u8; 32]>);

/// Whether `void`, the recorded text of a refused void, is a refusal as
/// spent ([`Code::Spent`], as `Problem` displays it).
fn void_refused_as_spent(void: &str) -> bool {
    void.starts_with(&format!("{:?}: ", Code::Spent))
}

/// What asking a hub to void the lock request it refused came to.
pub(crate) enum Voiding {
    /// Its refund kept: the lock is refused for good.
    Voided,
    /// The hub admitted the lock after all, and its certificate is kept.
    Certified,
    /// The hub refused to void the request, and the lock is given up, its
    /// notes freed, for the reason given: a lock an earlier version gave up,
    /// which was taken on again for it, as before; or a lock whose void was
    /// refused as spent, while the hub proves an input of it spent by
    /// another proposal, which is dropped.
    Released(String),
    /// Nothing changed that ends the refusal: not asked, refused, not
    /// answered, or taken on elsewhere.
    Waiting,
}

/// A signed lock not yet recorded or sent. The selected notes are taken
/// in the same transaction as its record, optionally alongside the
/// operation that owns it.
pub(crate) struct PreparedLock {
    pub(crate) id: ProposalId,
    hub: i64,
    payee: Vec<u8>,
    hash: [u8; 32],
    point: Option<[u8; 33]>,
    expiry: u32,
    amount: Msat,
    pub(crate) fee: Msat,
    /// The hub's fee on the split made for it, at most: none if none was.
    pub(crate) split: Msat,
    request: String,
    via: Option<Via>,
    inputs: Vec<[u8; 64]>,
    height: u32,
}

impl PreparedLock {
    pub(crate) fn record(&self, tx: &rusqlite::Transaction<'_>) -> Result<(), Error> {
        // The secret of a lock paid reveals itself to whoever pays it, and
        // a public one voids the refund of a lock its hub refused and may
        // hold: no lock is made under the secret of one.
        let refused: Option<[u8; 32]> = tx
            .query_row(
                "SELECT l.id FROM locks l
                 WHERE l.hash = ?1 AND l.refused IS NOT NULL AND l.certificate IS NULL
                    AND l.abandoned IS NULL
                    AND l.id NOT IN (SELECT id FROM lock_settlements)
                 LIMIT 1",
                [self.hash],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = refused {
            return Err(Error::Invalid(format!(
                "lock {} under the same secret was refused by its hub, which may still hold it: \
                 a lock under it would void its refund",
                hex::encode(id)
            )));
        }
        // One lock pays an invoice, however often or concurrently asked: a
        // second under its hash would pay it twice on its one preimage.
        if self.via.is_some() {
            let paying: Option<[u8; 32]> = tx
                .query_row(
                    "SELECT l.id FROM locks l
                     LEFT JOIN lock_settlements s ON s.id = l.id
                     LEFT JOIN lock_routes v ON v.id = l.id
                     WHERE l.hash = ?1 AND v.id IS NOT NULL
                        AND l.abandoned IS NULL AND s.branch IS NOT 'refund'
                     LIMIT 1",
                    [self.hash],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = paying {
                return Err(Error::Invalid(format!(
                    "the invoice is being paid already, by lock {}",
                    hex::encode(id)
                )));
            }
        }
        tx.execute(
            "INSERT INTO locks
                (id, hub, payee, hash, expiry_height, amount, fee, request, created_at, point)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                self.id.as_bytes(),
                self.hub,
                self.payee,
                self.hash,
                self.expiry,
                sql(self.amount)?,
                sql(self.fee)?,
                self.request,
                now(),
                self.point
            ],
        )?;
        if let Some(via) = &self.via {
            tx.execute(
                "INSERT INTO lock_routes (id, provider, invoice) VALUES (?1, ?2, ?3)",
                params![self.id.as_bytes(), via.provider, via.invoice],
            )?;
            if let Some(address) = &via.lightning_address {
                address_book::record(tx, &self.id, address);
            }
        }
        crate::take(tx, &self.id, crate::Spender::Lock, &self.inputs)
    }
}

/// Timed locks.
impl<T: Transport> Wallet<T> {
    /// Lock `amount` to `payee` through the hub at `url`, paid on the
    /// preimage of `hash` until `expiry`, by default the latest its hub
    /// admits. The pay branch pays the hub its flat lock fee and returns
    /// the change; the refund branch pays it its refund fee and returns the
    /// rest, one note each. A lock to the hub itself pays the hub, which
    /// can then settle it at any time.
    pub async fn lock(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        hash: [u8; 32],
        expiry: Option<u32>,
    ) -> Result<Lock, Error> {
        self.lock_on(url, payee, amount, Condition::Hash(hash), expiry, None)
            .await
    }

    /// [`Wallet::lock`] refused, with nothing recorded or sent, if its hub
    /// now asks a depth above `most_depth`: a caller timed its lock for
    /// that depth and no deeper.
    pub async fn lock_within(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        hash: [u8; 32],
        expiry: Option<u32>,
        most_depth: u32,
    ) -> Result<Lock, Error> {
        let condition = Condition::Hash(hash);
        self.lock_on(url, payee, amount, condition, expiry, Some(most_depth))
            .await
    }

    /// [`Wallet::lock_point`] refused as [`Wallet::lock_within`] is.
    pub async fn lock_point_within(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        point: &Point,
        expiry: Option<u32>,
        most_depth: u32,
    ) -> Result<Lock, Error> {
        let condition = Condition::Point(*point);
        self.lock_on(url, payee, amount, condition, expiry, Some(most_depth))
            .await
    }

    /// [`Wallet::lock`] paid by the scalar of `point` instead of the
    /// preimage of a hash: refused unless the hub names
    /// [`FEATURE_POINT_LOCKS`], as its contracts all read such a lock. Paid
    /// by [`Wallet::claim`] of the payee with the scalar, refunded once
    /// expired at depth, or at once on its payee's release
    /// ([`Wallet::refund_released`]), as a hash lock is.
    pub async fn lock_point(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        point: &Point,
        expiry: Option<u32>,
    ) -> Result<Lock, Error> {
        self.lock_on(url, payee, amount, Condition::Point(*point), expiry, None)
            .await
    }

    /// Pay `payee` if the BIP340 key `signer` approves this proposal and
    /// `commitment`. The signer can be independent of both wallets. Pass
    /// the returned lock id to the payee and signer. `expiry` is an
    /// absolute block height, defaulting to the latest allowed refund.
    pub async fn lock_signature(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        signer: [u8; 32],
        commitment: [u8; 32],
        expiry: Option<u32>,
    ) -> Result<Lock, Error> {
        self.lock_on(
            url,
            payee,
            amount,
            Condition::Signature(signer, commitment),
            expiry,
            None,
        )
        .await
    }

    /// Read the certified terms even when the signer receives no outputs.
    /// Check the agreed key, commitment, deadline and proposal id before
    /// signing [`SignatureTerms::digest`]. Only a payee with the scan
    /// secret can check its own amount with [`Wallet::incoming`].
    pub async fn signature_terms(
        &self,
        url: &str,
        id: &str,
    ) -> Result<(ProposalId, SignatureTerms), Error> {
        let id = payment_id(id)?;
        let (_, _, _, view) = self.lock_view(&hub_url(url)?, &id).await?;
        let terms = secret_terms(&view.proposal)?
            .signature()
            .cloned()
            .ok_or_else(|| Error::Invalid("expected a signature lock".into()))?;
        Ok((id, terms))
    }

    /// Collect exactly `amount` with the signer's approval of `id`.
    /// Applies the same protection and timing checks as a signed receipt.
    /// Without a protective contract or guard this trusts the hub to issue.
    pub async fn claim_signature(
        &self,
        url: &str,
        id: &str,
        amount: Msat,
        signature: &Signature,
    ) -> Result<Received, Error> {
        self.claim_proof(
            url,
            id,
            receipts::Proof::Signature(*signature),
            Reveal::Margin,
            Some(amount),
            0,
            None,
        )
        .await
    }

    async fn lock_on(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        condition: Condition,
        expiry: Option<u32>,
        most_depth: Option<u32>,
    ) -> Result<Lock, Error> {
        let url = hub_url(url)?;
        if amount.is_zero() {
            return Err(Error::Invalid("nothing to lock".into()));
        }
        let (hub, info) = self.refresh_info(&url).await?;
        if let Some(most) = most_depth {
            within_depth(&url, &info, most)?;
        }
        self.lock_paying(
            (&url, hub, &info),
            payee,
            amount,
            condition,
            expiry,
            Pays::Nothing,
        )
        .await
    }

    /// [`Wallet::lock`] at the hub `hub` reached at `url`, `info` what it
    /// just said of itself, then asked to pay as `pays` says once
    /// certified.
    pub(crate) async fn lock_paying(
        &self,
        (url, hub, info): (&str, i64, &Info),
        payee: &Address,
        amount: Msat,
        condition: impl Into<Condition>,
        expiry: Option<u32>,
        pays: Pays<'_>,
    ) -> Result<Lock, Error> {
        let condition = condition.into();
        let prepared = self
            .prepare_lock(
                (url, hub, info),
                payee,
                amount,
                condition,
                expiry,
                pays,
                None,
            )
            .await?;
        self.store.write(|tx| {
            prepared.record(tx)?;
            if matches!(condition, Condition::Signature(..)) {
                receipts::record_condition(tx, &prepared.id, receipts::SIGNATURE_ONLY)?;
            }
            Ok(())
        })?;
        self.send_lock(url, &prepared).await
    }

    /// Send `prepared`, recorded, to its hub at `url`: where it stands.
    pub(crate) async fn send_lock(
        &self,
        url: &str,
        prepared: &PreparedLock,
    ) -> Result<Lock, Error> {
        let id = prepared.id;
        let (amount, fee, expiry) = (prepared.amount, prepared.fee, prepared.expiry);
        tracing::info!(id = %hex::encode(id.as_bytes()), %url, %amount, %fee, expiry, "locking");
        self.advance_lock(&id, Some(prepared.height)).await
    }

    /// Prepare locally, without recording or admitting the lock. A split
    /// before it (see below) is the one spend this makes, and only within
    /// `most`, if any: what the hub may charge in all for the lock and the
    /// split. Past it the lock is made without a split, its change in it,
    /// and its fee is what its caller then compares with its ceiling: a lock
    /// refused for its fee has paid nothing.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn prepare_lock(
        &self,
        (url, hub, info): (&str, i64, &Info),
        payee: &Address,
        amount: Msat,
        condition: impl Into<Condition>,
        expiry: Option<u32>,
        pays: Pays<'_>,
        most: Option<Msat>,
    ) -> Result<PreparedLock, Error> {
        crate::progress::stage("Preparing funds to lock");
        if amount.is_zero() {
            return Err(Error::Invalid("nothing to lock".into()));
        }
        let condition = condition.into();
        if matches!(condition, Condition::Signature(..))
            && !info
                .features
                .iter()
                .any(|f| f == licash_api::FEATURE_SIGNATURE_LOCKS)
        {
            return Err(Error::Invalid(
                "hub does not support signature locks".into(),
            ));
        }
        if matches!(condition, Condition::Point(_))
            && !info.features.iter().any(|f| f == FEATURE_POINT_LOCKS)
        {
            return Err(Error::Invalid(format!(
                "hub {url} takes no point locks ({FEATURE_POINT_LOCKS})"
            )));
        }
        let fees = self.agreed_fees(hub, url, info)?;
        let locks = info.locks.as_ref().ok_or_else(|| {
            Error::Invalid(format!("hub {url} follows no chain: it takes no locks"))
        })?;
        let checkpoint = locks.checkpoint().map_err(|p| unavailable(url, p))?;
        let depth = locks.min_depth.max(1);
        let expiry = self.lock_expiry(url, locks, depth, expiry)?;
        let terms: LockTerms = match condition {
            Condition::Signature(key, commitment) => SignatureTerms::new(
                checkpoint.profile(),
                checkpoint.commitment(),
                expiry,
                depth,
                key,
                commitment,
            )?
            .into(),
            Condition::Hash(hash) => TimedTerms::new(
                checkpoint.profile(),
                checkpoint.commitment(),
                expiry,
                depth,
                hash,
            )?
            .into(),
            Condition::Point(point) => PointTerms::new(
                checkpoint.profile(),
                checkpoint.commitment(),
                expiry,
                depth,
                point,
            )?
            .into(),
        };
        // A lock freezes all the notes it spends until it settles, change
        // included: the pay branch has no output outside the lock. So it
        // spends one note of the amount and its fee exactly, which the
        // wallet makes with a payment to itself (a split, whose change is
        // free at once) when it holds none, and when the change it would
        // freeze is worth more than the split costs, and the split's fee
        // fits `most` with the lock's. A change that is not rides in the
        // lock, as one note of its pay branch. The hub settles
        // a lock that pays it alone whenever it learns the preimage: none
        // of its outputs is the wallet's change, so for it the note is
        // always exact. The split is a spend like any, recorded and
        // recovered as one: if the lock fails after it, the note is
        // there for the retry.
        let want = amount.saturating_add(fees.locking().due(1));
        let direct = self
            .unspent_selection(url, || {
                self.direct_lock(hub, amount, *payee == info.address, &fees, most)
            })
            .await?;
        let limits = match pays {
            Pays::Receipt {
                max_fee,
                max_locked,
            } => Some((max_fee, max_locked)),
            _ => None,
        };
        let (keyset, selection, split) = match direct {
            Some((keyset, selected)) => (keyset, selected, Msat::ZERO),
            None => {
                crate::progress::stage("Separating the payment from your change");
                tracing::info!(%url, %amount, "making an exact note to lock");
                let split_fee = if let Some((max_fee, max_locked)) = limits {
                    if want > max_locked || fees.locking().due(1) > max_fee {
                        return Err(review_again());
                    }
                    Box::pin(self.reshape_once(url, &[want], Some(max_fee - fees.locking().due(1))))
                        .await?
                        .1
                } else {
                    Box::pin(self.reshape(url, &[want])).await?;
                    fees.spending().due(2)
                };
                let (keyset, id) = self.exact(hub, want)?.ok_or(Error::Insufficient {
                    needed: want,
                    available: Msat::ZERO,
                })?;
                (
                    keyset,
                    exact_selection(id, amount, want, fees.locking().due(1)),
                    split_fee,
                )
            }
        };
        if limits.is_some_and(|(fee, locked)| {
            selection.total > locked || selection.fee.saturating_add(split) > fee
        }) {
            return Err(review_again());
        }
        let (inputs, total, fee) = (selection.inputs.clone(), selection.total, selection.fee);
        // The refund branch returns all but its flat fee, in one note.
        let refund_fee = fees.refunding().due(1);
        let returned = total
            .checked_sub(refund_fee)
            .filter(|returned| !returned.is_zero())
            .ok_or(Error::Insufficient {
                needed: refund_fee.saturating_add(Msat::from_msat(1)),
                available: total,
            })?;
        let notes = self.notes_of(&keyset, &inputs)?;
        let me = self.address();
        let ephemeral = Ephemeral::random();
        let mut pay = vec![(*payee, amount)];
        if !selection.change().is_zero() {
            pay.push((me, selection.change()));
        }
        let (hash, point) = (digest(&terms), point_of(&terms));
        let refund = outputs(&keyset, &ephemeral, Branch::Refund, &[(me, returned)])?;
        let pay = outputs(&keyset, &ephemeral, Branch::Pay, &pay)?;
        let timed = TimedLock::new(terms, refund.outputs, refund_fee)?;
        let proposal = Proposal::new(
            &keyset,
            notes.iter().map(|n| n.message().clone()).collect(),
            ephemeral.public(),
            pay.outputs,
            fee,
            Some(timed),
        )?;
        let id = proposal.id();
        let openings: Vec<_> = pay.openings.into_iter().chain(refund.openings).collect();
        let witness = prove(&keyset, &proposal, &notes, &openings)?;
        let signed = self.sign_as_owner(&keyset, proposal, Authorization::Plain)?;
        let request =
            serde_json::to_string(&licash_api::Lock::new(&signed, &witness)).map_err(invalid)?;
        Ok(PreparedLock {
            id,
            hub,
            payee: payee.to_bytes().to_vec(),
            hash,
            point,
            expiry,
            amount,
            fee,
            split,
            request,
            via: match pays {
                Pays::Via {
                    provider,
                    invoice,
                    lightning_address,
                } => Some(Via {
                    provider: provider.to_owned(),
                    invoice: invoice.to_owned(),
                    lightning_address: lightning_address.map(str::to_owned),
                }),
                _ => None,
            },
            inputs,
            height: locks.height,
        })
    }

    /// What `pick` selects to lock or pay, asked about at the hub at `url` before
    /// it is signed if it spends more than one note: a request carries the
    /// signature of every input, which its hub may keep, so a note spent
    /// already by another proposal must not be signed along with others.
    /// A note the hub shows so is dropped and `pick` made again, once; a
    /// second selection that shows one too, or an inquiry that fails, ends
    /// it with nothing signed.
    pub(crate) async fn unspent_selection(
        &self,
        url: &str,
        mut pick: impl FnMut() -> Result<Option<LockInputs>, Error>,
    ) -> Result<Option<LockInputs>, Error> {
        for attempt in 0..2 {
            let picked = pick()?;
            let Some((_, selection)) = &picked else {
                return Ok(picked);
            };
            if selection.inputs.len() < 2 || self.all_unspent(url, &selection.inputs).await? {
                return Ok(picked);
            }
            tracing::warn!(%url, attempt, "a note about to be signed is spent by another proposal");
        }
        Err(unavailable(
            url,
            "notes to spend are shown spent by another proposal: try again",
        ))
    }

    fn direct_lock(
        &self,
        hub: i64,
        amount: Msat,
        to_hub: bool,
        fees: &licash_api::Fees,
        most: Option<Msat>,
    ) -> Result<Option<LockInputs>, Error> {
        let fee = fees.locking().due(1);
        let want = amount.saturating_add(fee);
        if let Some((keyset, id)) = self.exact(hub, want)? {
            return Ok(Some((keyset, exact_selection(id, amount, want, fee))));
        }
        if to_hub {
            return Ok(None);
        }
        let selected = self.select(hub, amount, 1, &fees.locking())?;
        let split = fees.spending().due(2);
        let keep_change =
            selected.1.change() <= split || most.is_some_and(|m| fee.saturating_add(split) > m);
        Ok(keep_change.then_some(selected))
    }

    /// What a lock of `amount` costs in the hub's fees at `hub`: its own,
    /// and the fee of the split before it if the notes held would need
    /// one (`prepare_lock`).
    pub(crate) fn lock_cost(
        &self,
        hub: i64,
        fees: &licash_api::Fees,
        amount: Msat,
    ) -> Result<(Msat, Msat), Error> {
        let want = amount.saturating_add(fees.locking().due(1));
        if self.exact(hub, want)?.is_some() {
            return Ok((fees.locking().due(1), Msat::ZERO));
        }
        let (_, selected) = self.select(hub, amount, 1, &fees.locking())?;
        let split = fees.spending().due(2);
        Ok(match selected.change() > split {
            true => (fees.locking().due(1), split),
            false => (selected.fee, Msat::ZERO),
        })
    }

    /// A note of one keyset of `hub` worth `amount` exactly, if the wallet
    /// holds and can spend one.
    fn exact(&self, hub: i64, amount: Msat) -> Result<Option<(Keyset, [u8; 64])>, Error> {
        for keyset in self.keysets(hub)? {
            let held = self.spendable(&keyset)?;
            if let Some((_, id)) = held.into_iter().find(|(held, _)| *held == amount) {
                return Ok(Some((keyset, id)));
            }
        }
        Ok(None)
    }

    /// Take lock `id` on: have its hub certify it, then keep the wallet's
    /// notes of the branch its hub settled, asking for the refund once the
    /// lock expired at depth. Where it stands: a lock waiting on its payee
    /// or its expiry is [`LockState::Locked`].
    pub async fn follow_lock(&self, id: &str) -> Result<Lock, Error> {
        self.advance_lock(&payment_id(id)?, None).await
    }

    /// [`Wallet::follow_lock`]: `height`, the height its hub said it was at
    /// in this same step, if known, spares asking it again whether the lock
    /// expired at depth; a height behind only puts the refund off to the
    /// next step.
    pub(crate) async fn advance_lock(
        &self,
        id: &ProposalId,
        height: Option<u32>,
    ) -> Result<Lock, Error> {
        let pending = |e: Error| match e {
            Error::Refused { .. } | Error::Pending { .. } | Error::Abandoned { .. } => e,
            e => Error::Pending {
                id: hex::encode(id.as_bytes()),
                reason: e.to_string(),
            },
        };
        self.advance_lock_from(id, height).await.map_err(pending)?;
        self.lock_record(id)
    }

    async fn advance_lock_from(&self, id: &ProposalId, height: Option<u32>) -> Result<(), Error> {
        if self.is_tx_lock(id)? {
            return self.advance_tx_lock(id).await;
        }
        type Row = (
            i64,
            String,
            String,
            bool,
            bool,
            Option<String>,
            Option<(String, String)>,
            bool,
        );
        let row: Row = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT l.hub, r.url, l.request, l.certificate IS NOT NULL,
                    s.id IS NOT NULL, l.abandoned,
                    CASE WHEN l.failure IS NULL THEN v.provider END, v.invoice,
                    l.refused IS NOT NULL
                 FROM locks l JOIN reach r ON r.hub = l.hub
                 LEFT JOIN lock_settlements s ON s.id = l.id
                 LEFT JOIN lock_routes v ON v.id = l.id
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
                        r.get::<_, Option<String>>(6)?.zip(r.get(7)?),
                        r.get(8)?,
                    ))
                },
            )?)
        })?;
        let (hub, url, request, certified, done, abandoned, via, refused) = row;
        if let Some(reason) = abandoned {
            let id = hex::encode(id.as_bytes());
            return Err(Error::Abandoned { id, reason });
        }
        if done || self.refund_claimed(id)? {
            return Ok(());
        }
        let keysets = self.keysets(hub)?;
        let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
        let request: licash_api::Lock = serde_json::from_str(&request).map_err(invalid)?;
        let (signed, _) = request.decode(lookup).map_err(invalid)?;
        let keyset = lookup(signed.proposal().keyset_id())
            .ok_or_else(|| Error::Invalid("a lock under a keyset its hub no longer has".into()))?;
        if !certified && refused {
            // Never asked again: the void is, until the hub answers it.
            match self
                .void_request(&url, id, &request, keyset, &signed)
                .await?
            {
                Voiding::Voided => return Ok(()),
                Voiding::Waiting => {
                    // Settled all the same, as its hub shows whoever asks: it
                    // had admitted it, whatever it answered.
                    let view = match self.lock_view(&url, id).await {
                        Ok((_, _, _, view)) => view,
                        Err(_) => return Ok(()),
                    };
                    if view.settled.is_none()
                        && view.preimage.is_none()
                        && view.acceptance.is_none()
                    {
                        return Ok(());
                    }
                    let certificate = licash_api::Hex(view.certificate.to_bytes().to_vec());
                    self.keep_certificate(&url, id, keyset, &signed, Locked { certificate })?;
                }
                Voiding::Released(reason) => {
                    let id = hex::encode(id.as_bytes());
                    return Err(Error::Abandoned { id, reason });
                }
                Voiding::Certified => {}
            }
        } else if !certified {
            crate::progress::stage("Locking funds at the hub");
            match self.post::<Locked>(&url, licash_api::LOCK, &request).await {
                Ok(locked) => self.keep_certificate(&url, id, keyset, &signed, locked)?,
                Err(Error::Refused { problem, .. }) => {
                    let refused = self
                        .lock_refused(&url, id, &request, keyset, &signed, problem)
                        .await?;
                    return Err(refused);
                }
                Err(e) => return Err(e),
            }
            tracing::info!(id = %hex::encode(id.as_bytes()), %url, "locked");
        }
        // Each step until it settles: the provider answers where its
        // payment stands, and learns of it if it never heard.
        if let Some((provider, invoice)) = via {
            self.ask_provider(&url, &provider, id, &invoice).await?;
        }
        let horizon = horizon(secret_terms(signed.proposal())?);
        crate::progress::stage("Checking the lock at the hub");
        let state: licash_api::LockState = self.get(&url, &licash_api::lock_state(id)).await?;
        let view = state.decode(lookup).map_err(|p| unavailable(&url, p))?;
        if view.proposal.id() != *id {
            return Err(unavailable(&url, "it answered with another lock"));
        }
        let settled = match (view.settled, view.preimage) {
            (Some(Settled::Refund), _) => self.refund_lock(&url, id).await?,
            (settled, None) if view.acceptance.is_some() => {
                let signature = view.acceptance.expect("matched");
                let digest = self
                    .store
                    .write(|tx| receipts::record_acceptance(tx, id, signature))?;
                match self
                    .post::<Issued>(
                        &url,
                        licash_api::ACCEPT,
                        &licash_api::Accept::new(id, signature),
                    )
                    .await
                {
                    Ok(issued) => Some((Branch::Pay, issued, Some(digest))),
                    Err(Error::Refused { problem, .. })
                        if settled.is_none() && problem.code == Code::LockExpired =>
                    {
                        self.refund_deep(&url, id, horizon, height).await?
                    }
                    Err(e) => return Err(e),
                }
            }
            (settled, Some(preimage)) => {
                let settle = Settle::new(id, &preimage);
                crate::progress::stage("Settling with the hub");
                match self.post::<Issued>(&url, licash_api::SETTLE, &settle).await {
                    Ok(issued) => Some((Branch::Pay, issued, Some(preimage))),
                    // Revealed too late, past its expiry unactivated: the
                    // lock is refunded once expired at depth.
                    Err(Error::Refused { problem, .. })
                        if settled.is_none() && problem.code == Code::LockExpired =>
                    {
                        self.refund_deep(&url, id, horizon, height).await?
                    }
                    Err(Error::Refused { problem, .. }) => return Err(unavailable(&url, problem)),
                    Err(e) => return Err(e),
                }
            }
            (Some(Settled::Pay), None) => {
                return Err(unavailable(&url, "a lock paid without its preimage"));
            }
            (None, None) => match self.refund_deep(&url, id, horizon, height).await? {
                Some(settlement) => Some(settlement),
                None => {
                    self.release_failed_route(id).await;
                    None
                }
            },
        };
        let Some(settlement) = settled else {
            return Ok(());
        };
        self.keep_settlement(&url, keyset, signed.proposal(), settlement)
    }

    /// Keep the certificate `locked` its hub issued for lock `id`, which
    /// no refusal of it stands against any more.
    pub(crate) fn keep_certificate(
        &self,
        url: &str,
        id: &ProposalId,
        keyset: &Keyset,
        signed: &SignedProposal,
        locked: Locked,
    ) -> Result<(), Error> {
        let certificate = locked
            .decode(keyset, signed)
            .map_err(|p| unavailable(url, p))?;
        self.store.write(|tx| {
            tx.execute(
                "UPDATE locks SET certificate = ?2, refused = NULL, void_refused = NULL
                 WHERE id = ?1 AND certificate IS NULL",
                params![id.as_bytes(), certificate.to_bytes()],
            )?;
            Ok(())
        })
    }

    /// Lock `id` (`request`, signed as `signed`) was refused by its hub at
    /// `url` with `problem`. Its hub may hold the owners' signatures of it,
    /// so that word frees nothing: but an input it proves spent by another
    /// proposal gives the lock up, and one it shows the lock itself
    /// spending leaves it pending. Else the refusal is recorded, with the
    /// notes still the lock's, and the hub is asked to void the request
    /// ([`Wallet::void_request`]): the refusal is then never asked again.
    /// The error to answer with: the refusal, unless the hub admitted the
    /// lock after all.
    pub(crate) async fn lock_refused(
        &self,
        url: &str,
        id: &ProposalId,
        request: &licash_api::Lock,
        keyset: &Keyset,
        signed: &SignedProposal,
        problem: Problem,
    ) -> Result<Error, Error> {
        let shown = match problem.code == Code::Spent {
            true => self.spent_inputs(url, id).await,
            false => Shown::default(),
        };
        let pending = |reason: String| Error::Pending {
            id: hex::encode(id.as_bytes()),
            reason,
        };
        if shown.locks.iter().any(|(lock, _)| lock == id) {
            return Ok(pending(format!(
                "hub {url} refused it, showing it made: {problem}"
            )));
        }
        let gone = shown.elsewhere(id);
        if !gone.is_empty() {
            return self.given_up(url, id, problem, Step::Lock, &gone, &shown.locks);
        }
        let reason = problem.to_string();
        let recorded = self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE locks SET refused = COALESCE(refused, ?2)
                 WHERE id = ?1 AND certificate IS NULL AND abandoned IS NULL
                    AND claimed_by IS NULL AND id NOT IN (SELECT id FROM lock_settlements)",
                params![id.as_bytes(), reason],
            )? == 1)
        })?;
        if !recorded {
            // Another process took it on, claimed it or gave it up, meanwhile.
            return Ok(pending(format!(
                "hub {url} refused it, which a lock taken on elsewhere keeps: {problem}"
            )));
        }
        tracing::warn!(id = %hex::encode(id.as_bytes()), %url, %reason, "lock refused, its notes kept");
        match self.void_request(url, id, request, keyset, signed).await {
            Ok(Voiding::Certified) => Ok(pending(format!(
                "hub {url} refused it, then admitted it: {problem}"
            ))),
            Ok(_) => Ok(Error::Refused {
                hub: url.to_owned(),
                problem,
            }),
            Err(e) => {
                tracing::info!(%url, error = %e, "a refused lock not voided yet");
                Ok(Error::Refused {
                    hub: url.to_owned(),
                    problem,
                })
            }
        }
    }

    /// Ask the hub at `url` to void the request of lock `id` it refused,
    /// which this wallet never asks it for again, if it names
    /// [`FEATURE_LOCK_VOID`]. Not for a lock claimed on Bitcoin, certified
    /// or settled, nor once the hub refused to void it. Its answer:
    /// - the refund branch: kept, the lock refused for good
    ///   ([`LockState::Voided`]), unless a recovery claimed the lock
    ///   meanwhile, which owns its refund, as the hub's issuance is not
    ///   kept then;
    /// - [`Code::Admitted`]: its certificate, asked as for any lock;
    /// - any other refusal: recorded, and the void never asked again; of a
    ///   lock an earlier version gave up, which [`crate::legacy`] took on
    ///   again, that gives it up as before ([`Voiding::Released`]). A
    ///   refusal as spent is then asked about the lock's inputs, once, and
    ///   once more on each later call: the lock is given up, only on the
    ///   hub's proof of an input spent by another proposal, which frees its
    ///   other inputs (`give_up_refused`).
    ///
    /// Nothing else answered leaves the lock as it was, for the next step.
    pub(crate) async fn void_request(
        &self,
        url: &str,
        id: &ProposalId,
        request: &licash_api::Lock,
        keyset: &Keyset,
        signed: &SignedProposal,
    ) -> Result<Voiding, Error> {
        let (refused, void_refused): (Option<String>, Option<String>) = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT CASE WHEN certificate IS NULL AND claimed_by IS NULL
                        AND abandoned IS NULL AND id NOT IN (SELECT id FROM lock_settlements)
                    THEN refused END, void_refused
                 FROM locks WHERE id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        let Some(refused) = refused else {
            return Ok(Voiding::Waiting);
        };
        if let Some(void) = void_refused {
            return match void_refused_as_spent(&void) {
                true => self.give_up_refused(url, id, &refused, &void).await,
                false => Ok(Voiding::Waiting),
            };
        }
        let (_, info) = self.refresh_info(url).await?;
        if !info.features.iter().any(|f| f == FEATURE_LOCK_VOID) {
            return Ok(Voiding::Waiting);
        }
        crate::progress::stage("Voiding the refused lock at the hub");
        match self
            .post::<Issued>(url, licash_api::LOCK_VOID, request)
            .await
        {
            Ok(issued) => {
                let settlement = (Branch::Refund, issued, None);
                match self.keep_branch(url, keyset, signed.proposal(), settlement, true)? {
                    true => Ok(Voiding::Voided),
                    false => Ok(Voiding::Waiting),
                }
            }
            Err(Error::Refused { problem, .. }) if problem.code == Code::Admitted => {
                match self.post::<Locked>(url, licash_api::LOCK, request).await {
                    Ok(locked) => {
                        self.keep_certificate(url, id, keyset, signed, locked)?;
                        Ok(Voiding::Certified)
                    }
                    Err(Error::Refused { problem, .. }) => Err(unavailable(url, problem)),
                    Err(e) => Err(e),
                }
            }
            Err(Error::Refused { problem, .. }) => {
                let reason = problem.to_string();
                let released = self.store.write(|tx| {
                    tx.execute(
                        "UPDATE locks SET void_refused = ?2
                         WHERE id = ?1 AND refused IS NOT NULL AND certificate IS NULL
                            AND void_refused IS NULL",
                        params![id.as_bytes(), reason],
                    )?;
                    crate::legacy::release(tx, id)
                })?;
                tracing::warn!(id = %hex::encode(id.as_bytes()), %url, %reason, "refused lock not voided");
                match released {
                    Some(reason) => Ok(Voiding::Released(reason)),
                    None if problem.code == Code::Spent => {
                        self.give_up_refused(url, id, &refused, &reason).await
                    }
                    None => Ok(Voiding::Waiting),
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Lock `id`, refused as `refused`, whose void its hub at `url` refused
    /// as spent (`void`): given up, its other inputs freed, if the hub
    /// proves an input of it spent by another proposal. Nothing short of
    /// that proof frees them: a hub that shows none, or cannot be asked,
    /// or shows the lock itself spending its inputs, leaves it as it is.
    async fn give_up_refused(
        &self,
        url: &str,
        id: &ProposalId,
        refused: &str,
        void: &str,
    ) -> Result<Voiding, Error> {
        let shown = self.spent_inputs(url, id).await;
        let gone = shown.elsewhere(id);
        if gone.is_empty() || shown.locks.iter().any(|(lock, _)| lock == id) {
            return Ok(Voiding::Waiting);
        }
        let reason = format!("{refused}; its void: {void}");
        match self.give_up(Step::Lock, id, &reason, &gone, &shown.locks)? {
            true => Ok(Voiding::Released(reason)),
            false => Ok(Voiding::Waiting),
        }
    }

    /// Keep the wallet's notes of the branch its hub `settlement` issued
    /// for lock `proposal`, and record the lock settled.
    pub(crate) fn keep_settlement(
        &self,
        url: &str,
        keyset: &Keyset,
        proposal: &Proposal,
        settlement: Settlement,
    ) -> Result<(), Error> {
        self.keep_branch(url, keyset, proposal, settlement, false)
            .map(|_| ())
    }

    /// [`Wallet::keep_settlement`], and whether it kept: with `voided`,
    /// the refund of a request its hub voided, only while the lock is
    /// still refused, uncertified, unsettled and not claimed on Bitcoin.
    fn keep_branch(
        &self,
        url: &str,
        keyset: &Keyset,
        proposal: &Proposal,
        (branch, issued, preimage): Settlement,
        voided: bool,
    ) -> Result<bool, Error> {
        let id = &proposal.id();
        let issued = issued.decode().map_err(|p| unavailable(url, p))?;
        let ours = self.opened_branch(url, keyset, proposal, branch, &issued, None)?;
        let ephemeral = proposal.ephemeral();
        let settled = match branch {
            Branch::Pay => "pay",
            Branch::Refund => "refund",
        };
        let kept = self.store.write(|tx| {
            if voided {
                let open: bool = tx.query_row(
                    "SELECT refused IS NOT NULL AND certificate IS NULL AND claimed_by IS NULL
                        AND abandoned IS NULL AND id NOT IN (SELECT id FROM lock_settlements)
                     FROM locks WHERE id = ?1",
                    [id.as_bytes()],
                    |r| r.get(0),
                )?;
                if !open {
                    return Ok(false);
                }
            }
            for (r, note) in &ours {
                insert_note(
                    tx, keyset, note, id, &ephemeral, r.branch, r.position, false,
                )?;
            }
            let settled_now = tx.execute(
                "INSERT INTO lock_settlements (id, branch, preimage, settled_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                params![id.as_bytes(), settled, preimage, now()],
            )?;
            if settled_now == 1 {
                market::route_settled(tx, id.as_bytes(), branch == Branch::Pay)?;
            }
            Ok(true)
        })?;
        match kept {
            true => tracing::info!(id = %hex::encode(id.as_bytes()), %url, settled, "lock settled"),
            false => tracing::info!(
                id = %hex::encode(id.as_bytes()), %url,
                "a voided lock's refund not kept: its lock was taken on elsewhere"
            ),
        }
        Ok(kept)
    }

    /// The refund of lock `id`, of the expiry and depth given, once its hub scanned past its
    /// expiry at depth: at `height`, if just learned, else as it says now.
    async fn refund_deep(
        &self,
        url: &str,
        id: &ProposalId,
        (expiry, depth): (u32, u32),
        height: Option<u32>,
    ) -> Result<Option<Settlement>, Error> {
        let height = match height {
            Some(height) => height,
            None => self
                .refresh_info(url)
                .await?
                .1
                .locks
                .map_or(0, |l| l.height),
        };
        if height >= expiry.saturating_add(depth) {
            self.refund_lock(url, id).await
        } else {
            Ok(None)
        }
    }

    /// The refund of lock `id`: none while the hub does not owe it yet, or
    /// owes the pay branch instead.
    async fn refund_lock(&self, url: &str, id: &ProposalId) -> Result<Option<Settlement>, Error> {
        match self
            .post::<Issued>(url, licash_api::REFUND, &Refund::new(id))
            .await
        {
            Ok(issued) => Ok(Some((Branch::Refund, issued, None))),
            Err(Error::Refused { problem, .. })
                if matches!(problem.code, Code::Unexpired | Code::Activated) =>
            {
                Ok(None)
            }
            // A refusal here gives nothing up: the hub owes one branch.
            Err(Error::Refused { problem, .. }) => Err(unavailable(url, problem)),
            Err(e) => Err(e),
        }
    }

    /// The wallet's notes of `branch` of `proposal`, opened from the hub's
    /// `issued` for that branch, each verified in the lock's context.
    pub(crate) fn opened_branch(
        &self,
        url: &str,
        keyset: &Keyset,
        proposal: &Proposal,
        branch: Branch,
        issued: &[Issuance],
        owner: Option<u32>,
    ) -> Result<Vec<(licash::address::Received, Note)>, Error> {
        self.received(keyset, proposal, owner)?
            .into_iter()
            .filter(|r| r.branch == branch)
            .map(|r| {
                let issued = issued
                    .get(r.position as usize)
                    .ok_or_else(|| unavailable(url, "it issued fewer outputs than locked"))?;
                let index = address::index(branch, r.position as usize)?;
                let ctx = *proposal.id().as_bytes();
                let note = Note::new(keyset, r.derivation.opening(), ctx, index, *issued)
                    .map_err(|e| unavailable(url, format!("its issuance: {e}")))?;
                Ok((r, note))
            })
            .collect()
    }

    /// Whether the receipt or deposit this wallet asked has `lock` as its
    /// lock, of the hub's own notes: their amounts are public to the hub.
    fn asked_in_public(&self, lock: &ProposalId) -> Result<bool, Error> {
        self.store.read(|c| {
            for table in ["invoices", "deposits"] {
                let sql = format!("SELECT 1 FROM {table} WHERE lock = ?1");
                if c.query_row(&sql, [lock.as_bytes()], |_| Ok(()))
                    .optional()?
                    .is_some()
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// The lock `id` at the hub at `url`, as its hub holds it: what its
    /// pay branch pays this wallet, under which hash, until when, and where
    /// it stands. [`Error::PaysNothing`] unless it pays this wallet.
    pub async fn incoming(&self, url: &str, id: &str) -> Result<Incoming, Error> {
        self.incoming_for(url, id, None).await
    }

    /// [`Wallet::incoming`] of what the lock pays the one-time `owner`,
    /// or the main owner if none.
    pub(crate) async fn incoming_for(
        &self,
        url: &str,
        id: &str,
        owner: Option<u32>,
    ) -> Result<Incoming, Error> {
        self.read_incoming(url, id, owner, None).await
    }

    /// Read a provider request, checking the private payout capability
    /// before looking for a receipt or reporting any amount.
    pub async fn provider_incoming(
        &self,
        url: &str,
        id: &str,
        key: Option<[u8; 32]>,
    ) -> Result<Incoming, Error> {
        self.read_incoming(url, id, None, Some(key)).await
    }

    async fn read_incoming(
        &self,
        url: &str,
        id: &str,
        owner: Option<u32>,
        access: Option<Option<[u8; 32]>>,
    ) -> Result<Incoming, Error> {
        let url = hub_url(url)?;
        let id = payment_id(id)?;
        let (_, info, keyset, view) = self.lock_view(&url, &id).await?;
        let proposal = &view.proposal;
        if let Some(key) = access {
            let expected = if private_payout(proposal) {
                let shared = self.owner.scan_key().shared(&proposal.ephemeral())?;
                Some(licash_api::swaps::private::capability(&shared, &id))
            } else {
                None
            };
            let digest = |k: [u8; 32]| licash::crypto::tagged_hash("licash/swaps/access", &[&k]);
            if expected.map(digest) != key.map(digest) {
                return Err(Error::PaysNothing);
            }
        }
        let received = self.received(&keyset, proposal, owner)?;
        let amount = (received.iter().filter(|r| r.branch == Branch::Pay))
            .map(|r| r.derivation.amount())
            .try_fold(Msat::ZERO, Msat::checked_add)
            .ok_or_else(|| Error::Invalid("a lock paying more than any amount".into()))?;
        if amount.is_zero() {
            return Err(Error::PaysNothing);
        }
        let terms = secret_terms(proposal)?;
        Ok(Incoming {
            id: hex::encode(id.as_bytes()),
            hub: url,
            amount,
            hash: digest(terms),
            point: point_of(terms),
            expiry: horizon(terms).0,
            height: info.locks.map_or(0, |l| l.height),
            settled: view.settled,
            preimage: view.preimage,
        })
    }

    /// The lock `id` as the hub at `url` holds it, decoded and checked, with
    /// its keyset and the hub's id and what it says of itself.
    pub(crate) async fn lock_view(
        &self,
        url: &str,
        id: &ProposalId,
    ) -> Result<(i64, licash_api::Info, Keyset, licash_api::LockView), Error> {
        let (hub, info) = self.refresh_info(url).await?;
        let keysets = self.keysets(hub)?;
        let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
        let state: licash_api::LockState = self.get(url, &licash_api::lock_state(id)).await?;
        let view = state.decode(lookup).map_err(|p| unavailable(url, p))?;
        if view.proposal.id() != *id {
            return Err(unavailable(url, "it answered with another lock"));
        }
        let keyset = lookup(view.proposal.keyset_id()).expect("decoded under it");
        Ok((hub, info, keyset.clone(), view))
    }

    /// Give up, for its payer's refund before the lock expires, the notes
    /// the lock `id` at the hub at `url` pays this wallet: its
    /// [`Release`], to hand to the payer. Recorded before it is returned,
    /// and then the wallet never claims the lock, nor files it in a
    /// recovery: it gave it up. Asked again, it returns the same release.
    /// Refused once the lock is settled, or was claimed by the wallet, and
    /// with [`Error::Reused`] where an output of the lock has the identity
    /// of a note the wallet ever held, which the release would void.
    pub async fn release_incoming(&self, url: &str, id: &str) -> Result<Release, Error> {
        let url = hub_url(url)?;
        let id = payment_id(id)?;
        if let Some(bytes) = self.released(&id)? {
            return Ok(Release::from_bytes(&bytes)?);
        }
        let (_, _, keyset, view) = self.lock_view(&url, &id).await?;
        if view.settled.is_some() {
            return Err(Error::Invalid("the lock is settled already".into()));
        }
        let proposal = &view.proposal;
        if private_payout(proposal) {
            return Err(Error::PaysNothing);
        }
        let mut pay = self.received(&keyset, proposal, None)?;
        pay.retain(|r| r.branch == Branch::Pay);
        if pay.is_empty() {
            return Err(Error::PaysNothing);
        }
        let spend = *self.owner_keys(None)?.spend_secret();
        let release = Release::sign(&keyset, proposal, &spend, &pay)?;
        let bytes = self.store.write(|tx| {
            let claimed: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM owed_locks WHERE id = ?1)
                     OR EXISTS (SELECT 1 FROM notes WHERE proposal = ?1)",
                [id.as_bytes()],
                |r| r.get(0),
            )?;
            if claimed {
                return Err(Error::Invalid("the wallet claimed the lock already".into()));
            }
            for r in &pay {
                let held = tx
                    .query_row(
                        "SELECT 1 FROM notes WHERE id = ?1",
                        [r.derivation.message().to_bytes()],
                        |_| Ok(()),
                    )
                    .optional()?;
                if held.is_some() {
                    return Err(Error::Reused);
                }
            }
            tx.execute(
                "INSERT INTO lock_releases (id, release, created_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT DO NOTHING",
                params![id.as_bytes(), release.to_bytes(), now()],
            )?;
            Ok(tx.query_row(
                "SELECT release FROM lock_releases WHERE id = ?1",
                [id.as_bytes()],
                |r| r.get::<_, Vec<u8>>(0),
            )?)
        })?;
        tracing::info!(id = %hex::encode(id.as_bytes()), %url, "lock released early");
        Ok(Release::from_bytes(&bytes)?)
    }

    /// Whether the wallet gave the lock `id` up early
    /// ([`Wallet::release_incoming`]), and so never claims it.
    pub fn gave_up(&self, id: &str) -> Result<bool, Error> {
        Ok(self.released(&payment_id(id)?)?.is_some())
    }

    /// The early release the wallet gave of the lock `id`, as
    /// [`Release::to_bytes`] writes it, if it gave one.
    fn released(&self, id: &ProposalId) -> Result<Option<Vec<u8>>, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT release FROM lock_releases WHERE id = ?1",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Have the hub refund lock `id`, which this wallet made, at once, before
    /// it expires: `releases` are the other owners' releases of its Pay
    /// outputs ([`Wallet::release_incoming`]), to which the wallet adds its
    /// own of the change it has in that branch. Refused unless the hub
    /// names [`FEATURE_REFUND_RELEASED`], and unless the releases give up
    /// every Pay output of the lock. The refund is kept as any refund of the
    /// lock is. Asked again, or after a stop between the hub's answer and
    /// its record, it finishes the same.
    pub async fn refund_released(&self, id: &str, releases: Vec<Release>) -> Result<Lock, Error> {
        let id = payment_id(id)?;
        type Row = (
            i64,
            String,
            String,
            bool,
            Option<String>,
            Option<String>,
            bool,
        );
        let (hub, url, request, certified, branch, abandoned, claimed): Row = self
            .store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT l.hub, r.url, l.request, l.certificate IS NOT NULL, s.branch,
                        l.abandoned, l.claimed_by IS NOT NULL
                     FROM locks l JOIN reach r ON r.hub = l.hub
                     LEFT JOIN lock_settlements s ON s.id = l.id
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
                        ))
                    },
                )
                .optional()?)
            })?
            .ok_or_else(|| Error::UnknownPayment(hex::encode(id.as_bytes())))?;
        if let Some(reason) = abandoned {
            let id = hex::encode(id.as_bytes());
            return Err(Error::Abandoned { id, reason });
        }
        match branch.as_deref() {
            Some("refund") => return self.lock_record(&id),
            Some(_) => return Err(Error::Invalid("the lock was paid".into())),
            None => {}
        }
        if !certified {
            return Err(Error::Invalid(
                "the lock is not certified yet: follow it first".into(),
            ));
        }
        if claimed {
            return Err(Error::Invalid(
                "the lock's refund is claimed on Bitcoin".into(),
            ));
        }
        let (_, info) = self.refresh_info(&url).await?;
        if !info.features.iter().any(|f| f == FEATURE_REFUND_RELEASED) {
            return Err(Error::Invalid(format!(
                "hub {url} does not refund locks on their release ({FEATURE_REFUND_RELEASED})"
            )));
        }
        let keysets = self.keysets(hub)?;
        let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
        let request: licash_api::Lock = serde_json::from_str(&request).map_err(invalid)?;
        let (signed, _) = request.decode(lookup).map_err(invalid)?;
        let keyset = lookup(signed.proposal().keyset_id())
            .ok_or_else(|| Error::Invalid("a lock under a keyset its hub no longer has".into()))?;
        let proposal = signed.proposal();
        let mut own = self.received(keyset, proposal, None)?;
        own.retain(|r| r.branch == Branch::Pay);
        let mut releases = releases;
        if !own.is_empty() {
            let spend = *self.owner_keys(None)?.spend_secret();
            releases.push(Release::sign(keyset, proposal, &spend, &own)?);
        }
        covers_pay(keyset, proposal, &releases)?;
        let issued: Issued = self
            .post(&url, REFUND_RELEASED, &RefundReleased::new(&id, &releases))
            .await?;
        self.keep_settlement(&url, keyset, proposal, (Branch::Refund, issued, None))?;
        self.lock_record(&id)
    }

    /// Have the lock `id`, certified and unsettled, refunded at once: the
    /// provider at `provider`, which will not use it, gives up its part
    /// ([`swaps::FEATURE_RELEASE`]), and the hub refunds on that and the
    /// wallet's own ([`Wallet::refund_released`]). The refunded lock, or
    /// `None` if the lock is not waiting, the provider or the hub does not
    /// know the feature, or any step failed: the lock then waits for its
    /// expiry, as before.
    pub(crate) async fn release_early(&self, id: &ProposalId, provider: &str) -> Option<Lock> {
        let key = hex::encode(id.as_bytes());
        match self.try_release_early(id, provider).await {
            Ok(refunded) => refunded,
            Err(e) => {
                tracing::debug!(id = %key, %provider, error = %e, "no early release");
                None
            }
        }
    }

    async fn try_release_early(
        &self,
        id: &ProposalId,
        provider: &str,
    ) -> Result<Option<Lock>, Error> {
        let lock = self.lock_record(id)?;
        if lock.state != LockState::Locked {
            return Ok(None);
        }
        let (_, hub) = self.hub(&lock.hub)?;
        if !hub.features.iter().any(|f| f == FEATURE_REFUND_RELEASED) {
            return Ok(None);
        }
        let knows = |info: &swaps::Info| match info.features.iter().any(|f| f == FEATURE_RELEASE) {
            true => Ok(()),
            false => Err(Error::Invalid(format!(
                "provider {provider} does not release locks ({FEATURE_RELEASE})"
            ))),
        };
        if self.quoted_terms(provider, knows).await.is_err() {
            return Ok(None);
        }
        let asked = ReleaseRequest::new(&hub.address, id);
        let released: Released = self.post(provider, RELEASE, &asked).await?;
        let release = released.decode().map_err(|p| unavailable(provider, p))?;
        let refunded = self.refund_released(&lock.id, vec![release]).await?;
        tracing::info!(id = %lock.id, %provider, "lock refunded on its early release");
        Ok(Some(refunded))
    }

    /// [`Wallet::release_early`] for the lock `id` whose provider failed it
    /// ([`Lock::failure`] of a route through one), if it did.
    pub(crate) async fn release_failed_route(&self, id: &ProposalId) -> Option<Lock> {
        let provider: Option<String> = self
            .store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT v.provider FROM lock_routes v JOIN locks l ON l.id = v.id
                     WHERE v.id = ?1 AND l.failure IS NOT NULL",
                    [id.as_bytes()],
                    |r| r.get(0),
                )
                .optional()?)
            })
            .ok()?;
        self.release_parts(id, &provider?).await
    }

    /// Take the notes the lock `id` at the hub at `url` pays this wallet,
    /// revealing `preimage`, the preimage of its hash, or the scalar of its
    /// point if it is a point lock. Refused without revealing it within
    /// [`CLAIM_MARGIN`] blocks of the lock's expiry, as the hub could then
    /// refund the lock and keep what the secret buys; a point lock's
    /// scalar, besides, where contracts of the wallet's protect notes at the
    /// hub and none of graph 21 or later claims the lock; where the wallet
    /// has no contract there, or no guard, it is revealed on trust of the
    /// hub ([`Wallet::guard_point_locks`]).
    pub async fn claim(&self, url: &str, id: &str, preimage: &[u8; 32]) -> Result<Received, Error> {
        self.claim_with(url, id, preimage, Reveal::Margin, None, 0, None)
            .await
    }

    /// [`Wallet::claim`], the chain at `seen` at least, as another hub
    /// says it is: one the lock's hub, saying it is behind, does not
    /// overrule.
    pub(crate) async fn claim_seen(
        &self,
        url: &str,
        id: &str,
        preimage: &[u8; 32],
        seen: u32,
        owner: Option<u32>,
    ) -> Result<Received, Error> {
        (self.claim_with(url, id, preimage, Reveal::Margin, None, seen, owner)).await
    }

    /// Claim only if this verified proposal pays at least the promised
    /// amount: deposits and invoices must not disclose their preimage for
    /// a smaller, otherwise valid lock. Check on retries and paid views too.
    pub(crate) async fn claim_paying(
        &self,
        url: &str,
        id: &str,
        preimage: &[u8; 32],
        least: Msat,
        owner: Option<u32>,
    ) -> Result<Received, Error> {
        self.claim_with(url, id, preimage, Reveal::Margin, Some(least), 0, owner)
            .await
    }

    /// [`Wallet::claim_paying`], only once the wallet knows the chain's
    /// height of itself ([`Wallet::tip`]), revealing the preimage only as
    /// its contracts allow ([`Wallet::guard_reveals`]).
    pub(crate) async fn claim_protected(
        &self,
        url: &str,
        id: &str,
        preimage: &[u8; 32],
        least: Msat,
        owner: Option<u32>,
    ) -> Result<Received, Error> {
        self.claim_with(url, id, preimage, Reveal::Protected, Some(least), 0, owner)
            .await
    }

    /// [`Wallet::claim`], within [`CLAIM_MARGIN`] blocks of the lock's
    /// expiry too, until its hub refuses: for a preimage public already,
    /// such as one read from a claim on chain, which claiming late reveals
    /// to no one new.
    pub async fn claim_revealed(
        &self,
        url: &str,
        id: &str,
        preimage: &[u8; 32],
    ) -> Result<Received, Error> {
        self.claim_with(url, id, preimage, Reveal::Public, None, 0, None)
            .await
    }

    /// [`Wallet::claim_revealed`] of a lock its hub settled itself with a
    /// preimage it made, whose notes a claim of the wallet's names
    /// otherwise should the hub never issue them (a contract's funded
    /// notes): not recorded as owed, for a recovery not to claim them
    /// twice.
    pub async fn claim_issued(
        &self,
        url: &str,
        id: &str,
        preimage: &[u8; 32],
    ) -> Result<Received, Error> {
        self.claim_with(url, id, preimage, Reveal::Issued, None, 0, None)
            .await
    }

    /// The lock `id` claimed as the notes it pays the owner `owner` (a
    /// one-time owner's number: the main owner's if none) are, which the
    /// request of a provider it answers was made to.
    #[allow(clippy::too_many_arguments)]
    async fn claim_with(
        &self,
        url: &str,
        id: &str,
        preimage: &[u8; 32],
        reveal: Reveal,
        least: Option<Msat>,
        seen: u32,
        owner: Option<u32>,
    ) -> Result<Received, Error> {
        self.claim_proof(
            url,
            id,
            receipts::Proof::Secret(*preimage),
            reveal,
            least,
            seen,
            owner,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn claim_proof(
        &self,
        url: &str,
        id: &str,
        proof: receipts::Proof<'_>,
        reveal: Reveal,
        least: Option<Msat>,
        seen: u32,
        owner: Option<u32>,
    ) -> Result<Received, Error> {
        let url = hub_url(url)?;
        let id = payment_id(id)?;
        if self.released(&id)?.is_some() {
            return Err(Error::Invalid(
                "the wallet released the lock early: it does not claim it".into(),
            ));
        }
        let (hub, info, keyset, view) = self.lock_view(&url, &id).await?;
        let keyset = &keyset;
        let proposal = &view.proposal;
        let terms = secret_terms(proposal)?;
        let preimage = proof.check(proposal, terms)?;
        if terms.signature().is_none() && !terms.pays(&preimage) {
            return Err(Error::Invalid(match terms {
                LockTerms::Point(_) => "not the scalar of the lock's point".into(),
                _ => "not the preimage of the lock's hash".into(),
            }));
        }
        let (expiry, depth) = horizon(terms);
        let ours = self.received(keyset, proposal, owner)?;
        if !ours.iter().any(|r| r.branch == Branch::Pay) {
            return Err(Error::PaysNothing);
        }
        if let Some(least) = least {
            let amount = ours
                .iter()
                .filter(|r| r.branch == Branch::Pay)
                .try_fold(Msat::ZERO, |sum, r| sum.checked_add(r.derivation.amount()))
                .ok_or_else(|| Error::Invalid("its lock's amount overflows".into()))?;
            if amount < least || (proof.exact() && amount != least) {
                return Err(Error::Invalid(format!("its lock pays {amount} of {least}")));
            }
        }
        // Before its hub learns the preimage: what proves the lock on
        // Bitcoin, should it not issue it, its checkpoint the one it names.
        let anchor = view.checkpoint.clone();
        match view.settled {
            Some(Settled::Refund) => {
                return Err(Error::Invalid("the lock was refunded".into()));
            }
            // Revealed already, as the preimage its hub shows proves.
            Some(Settled::Pay) if view.preimage.is_some() || view.acceptance.is_some() => {}
            _ if matches!(reveal, Reveal::Public | Reveal::Issued) => {}
            // Revealed to it already, its answer lost: no one new learns it.
            _ if self.owes(&id)? => {}
            // Never revealed without the proof, whatever the hub says of it.
            _ if view.signatures.is_none() || anchor.is_none() => {
                return Err(unavailable(
                    &url,
                    "no proof of the lock on Bitcoin to reveal its preimage against",
                ));
            }
            _ => {
                let hub = info.locks.as_ref().map_or(u32::MAX, |l| l.height);
                // A hub behind the chain as the wallet knows it of itself,
                // or as another hub says it is, is not believed.
                let own = self.tip()?;
                let height = hub.max(own.unwrap_or(0)).max(seen);
                // A point lock is asked of the wallet's contracts as well:
                // where none is at its hub (or the wallet has no guard) it
                // is claimed as a hash lock of the same reveal is, on trust;
                // where one claims it, as a protected lock is.
                let point = terms.point().is_some();
                let guarded = reveal == Reveal::Protected || point || terms.signature().is_some();
                // Protected by what the wallet does on Bitcoin in the
                // blocks left, which only a height of its own counts.
                if reveal == Reveal::Protected && own.is_none() {
                    return Err(Error::Chain(
                        "the chain's height is not known to the wallet itself, to reveal \
                         a protected lock's preimage against: tell it, or scan"
                            .into(),
                    ));
                }
                let too_late = |margin: u32| {
                    (height.saturating_add(margin) >= expiry).then(|| {
                        Error::Invalid(format!(
                            "too late to claim: the lock expires at {expiry}, the chain is at {height}"
                        ))
                    })
                };
                if let Some(late) = too_late(CLAIM_MARGIN) {
                    return Err(late);
                }
                if guarded {
                    let anchor = anchor.as_ref().expect("checked above");
                    let guard = match point {
                        _ if terms.signature().is_some() => self
                            .signature_guard
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                        true => self.point_lock_guard(),
                        false => self.reveal_guard(),
                    };
                    let protected = self
                        .protects(&url, keyset, anchor, (expiry, depth), height, guard)
                        .await?;
                    if protected {
                        if own.is_none() {
                            return Err(Error::Chain(
                                "the chain's height is not known to the wallet itself, to \
                                 reveal a protected lock's preimage against: tell it, or scan"
                                    .into(),
                            ));
                        }
                        if let Some(late) = too_late(PROTECTED_MARGIN.saturating_sub(1)) {
                            return Err(late);
                        }
                    }
                }
            }
        }
        if let Some(signatures) = (view.signatures.as_ref()).filter(|_| reveal != Reveal::Issued) {
            self.owe(
                hub, keyset, &view, signatures, &preimage, anchor, owner, &proof,
            )?;
        } else if proof.exact() {
            return Err(Error::Invalid("missing receipt lock evidence".into()));
        }
        let issued: Issued = match proof {
            receipts::Proof::Signature(signature) => {
                self.post(
                    &url,
                    licash_api::ACCEPT,
                    &licash_api::Accept::new(&id, signature),
                )
                .await?
            }
            _ => {
                self.post(&url, licash_api::SETTLE, &Settle::new(&id, &preimage))
                    .await?
            }
        };
        let issued = issued.decode().map_err(|p| unavailable(&url, p))?;
        let ours = self.opened_branch(&url, keyset, proposal, Branch::Pay, &issued, owner)?;
        // Asked in public, or issued by its hub at the amounts of a
        // contract's terms, it knows what the notes are worth.
        let public = reveal == Reveal::Issued || self.asked_in_public(&id)?;
        self.keep(keyset, url, proposal, &ours, None, owner, public)
    }

    /// Whether a contract of the wallet's (of `guard`) claims the lock of
    /// the expiry and depth given at the hub at `url`, anchored at `anchor`,
    /// at `tip`, should its hub keep
    /// its notes once its preimage is revealed ([`Wallet::guard_reveals`]):
    /// false where none protects notes there, the hub trusted with them.
    /// Refused, retried later, where contracts protect notes there and
    /// none claims it, where its checkpoint is not found of the chain as
    /// the application sees it, or where it cannot be told.
    async fn protects(
        &self,
        url: &str,
        keyset: &Keyset,
        anchor: &licash::chain::Checkpoint,
        terms: (u32, u32),
        tip: u32,
        guard: Option<crate::RevealGuard>,
    ) -> Result<bool, Error> {
        self.protection_known(url, keyset, anchor, terms, tip, guard)
            .await
            .map_err(|(_, error)| error)
    }

    /// As [`Wallet::protects`], with what kept it from telling in the
    /// error's place.
    async fn protection_known(
        &self,
        url: &str,
        keyset: &Keyset,
        anchor: &licash::chain::Checkpoint,
        (expiry, depth): (u32, u32),
        tip: u32,
        guard: Option<crate::RevealGuard>,
    ) -> Result<bool, (Unprotected, Error)> {
        let Some(guard) = guard else {
            return Ok(false);
        };
        let urls = self.hub_urls(url).map_err(|e| (Unprotected::Unknown, e))?;
        let lock = crate::Revealing {
            urls: &urls,
            keyset: *keyset.id(),
            anchor,
            expiry,
            depth,
            tip,
            tx: None,
        };
        let unrevealed =
            |why: String| unavailable(url, format!("its preimage not revealed: {why}"));
        let unknown = |e: Error| (Unprotected::Unknown, e);
        match guard(&lock)
            .map_err(|e| unknown(unrevealed(format!("its protection is unknown, {e}"))))?
        {
            crate::Protection::NoContract => Ok(false),
            crate::Protection::Unclaimable(why) => Err((Unprotected::Unclaimable, unrevealed(why))),
            crate::Protection::Claimable => {
                let Some(checkpoints) = self.chain_checkpoints() else {
                    return Err((
                        Unprotected::NoChain,
                        Error::Chain(
                            "no chain of the wallet's own to check the lock's checkpoint \
                             against, to reveal its preimage: tell it the chain"
                                .into(),
                        ),
                    ));
                };
                let ours = checkpoints(anchor.height())
                    .await
                    .map_err(|e| unknown(Error::Chain(e)))?;
                if ours.commitment() != anchor.commitment() {
                    return Err(unknown(unrevealed(format!(
                        "the lock's checkpoint, block {}, is not of the chain",
                        anchor.height()
                    ))));
                }
                Ok(true)
            }
        }
    }

    /// Whether the lock `id` waits for a transaction ([`Wallet::lock_tx`]).
    fn is_tx_lock(&self, id: &ProposalId) -> Result<bool, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT tx_bytes IS NOT NULL FROM locks WHERE id = ?1",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
        })
    }

    /// Whether the lock `id` is owed to the wallet, its preimage revealed.
    fn owes(&self, id: &ProposalId) -> Result<bool, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT 1 FROM owed_locks WHERE id = ?1",
                [id.as_bytes()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
        })
    }

    /// Record the lock of `view` at hub `hub` owed to the wallet, as its
    /// preimage is revealed ([`crate::OwedLock`]): once, with the one-time
    /// `owner` it pays, if any.
    #[allow(clippy::too_many_arguments)]
    fn owe(
        &self,
        hub: i64,
        keyset: &Keyset,
        view: &licash_api::LockView,
        signatures: &[licash::crypto::Signature],
        preimage: &[u8; 32],
        anchor: Option<licash::chain::Checkpoint>,
        owner: Option<u32>,
        proof: &receipts::Proof<'_>,
    ) -> Result<(), Error> {
        let proposal = &view.proposal;
        let (expiry, depth) = horizon(secret_terms(proposal)?);
        let signatures: Vec<u8> = signatures.iter().flat_map(|s| s.0).collect();
        self.store.write(|t| {
            let released = t
                .query_row(
                    "SELECT 1 FROM lock_releases WHERE id = ?1",
                    [proposal.id().as_bytes()],
                    |_| Ok(()),
                )
                .optional()?;
            if released.is_some() {
                return Err(Error::Invalid(
                    "the wallet released the lock early: it does not claim it".into(),
                ));
            }
            proof.record(t, &proposal.id())?;
            t.execute(
                "INSERT INTO owed_locks (id, hub, keyset, proposal, certificate, signatures,
                    preimage, expiry_height, depth, anchor, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT DO NOTHING",
                rusqlite::params![
                    proposal.id().as_bytes(),
                    hub,
                    keyset.id(),
                    proposal.commitment_bytes(),
                    view.certificate.to_bytes(),
                    signatures,
                    preimage,
                    expiry,
                    depth,
                    anchor.map(|a| a.to_bytes()),
                    crate::now(),
                ],
            )?;
            crate::receive_owners::record_lock(t, proposal.id().as_bytes(), owner)?;
            Ok(())
        })
    }

    /// Whether a contract's recovery claims lock `id`'s refund on Bitcoin
    /// ([`crate::LockClaim`]): then it is settled there, not asked of its
    /// hub, until the recovery is given up.
    fn refund_claimed(&self, id: &ProposalId) -> Result<bool, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT claimed_by IS NOT NULL FROM locks WHERE id = ?1",
                [id.as_bytes()],
                |r| r.get(0),
            )?)
        })
    }

    /// The locks made, newest first.
    pub fn locks(&self) -> Result<Vec<Lock>, Error> {
        self.store.read(|c| {
            let mut stmt =
                c.prepare(&format!("{LOCKS} ORDER BY l.created_at DESC, l.rowid DESC"))?;
            let rows = stmt.query_map([], lock_of)?;
            rows.map(|row| Ok(row??.addressed(c))).collect()
        })
    }

    /// The depth signed into the lock `id`: the confirmations its refund
    /// needs, as its hub asked when it was made, whatever it asks now.
    pub fn lock_depth(&self, id: &ProposalId) -> Result<u32, Error> {
        let (hub, request): (i64, String) = self.store.read(|c| {
            c.query_row(
                "SELECT hub, request FROM locks WHERE id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| Error::UnknownPayment(hex::encode(id.as_bytes())))
        })?;
        let keysets = self.keysets(hub)?;
        let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
        let request: licash_api::Lock = serde_json::from_str(&request).map_err(invalid)?;
        let (signed, _) = request.decode(lookup).map_err(invalid)?;
        Ok(horizon(secret_terms(signed.proposal())?).1)
    }

    /// The lock `id`, as [`Wallet::locks`] lists it.
    pub fn lock_record(&self, id: &ProposalId) -> Result<Lock, Error> {
        self.store.read(|c| {
            c.query_row(
                &format!("{LOCKS} WHERE l.id = ?1"),
                [id.as_bytes()],
                lock_of,
            )
            .optional()?
            .ok_or_else(|| Error::UnknownPayment(hex::encode(id.as_bytes())))?
            .map(|lock| lock.addressed(c))
        })
    }
}

const LOCKS: &str = "SELECT l.id, r.url, l.payee, l.hash, l.amount, l.fee, l.expiry_height,
    l.certificate IS NOT NULL, s.branch, s.preimage, s.id IS NOT NULL, l.abandoned,
    l.created_at, l.failure, v.provider, v.invoice,
    (SELECT SUM(n.amount) FROM notes n WHERE n.spent_by = l.id),
    (SELECT COALESCE(SUM(n.amount), 0) FROM notes n WHERE n.proposal = l.id),
    l.tx_bytes IS NOT NULL, l.point, l.refused, l.void_refused,
    l.point IS NULL AND EXISTS (SELECT 1 FROM receipt_orders o WHERE o.id = l.id)
    FROM locks l JOIN reach r ON r.hub = l.hub
    LEFT JOIN lock_settlements s ON s.id = l.id
    LEFT JOIN lock_routes v ON v.id = l.id";

pub(crate) type LockInputs = (Keyset, crate::selection::Selection<[u8; 64]>);

fn private_payout(p: &Proposal) -> bool {
    p.outputs().len() >= licash_api::swaps::private::MIN_OUTPUTS
        && p.lock().is_some_and(|l| l.terms().point().is_some())
}

pub(crate) fn review_again() -> Error {
    Error::Invalid("The cost or amount locked changed. Review the payment again.".into())
}

/// A selection of the one note `id`, worth `want`: the `amount` and the
/// `fee`, no change.
fn exact_selection(
    id: [u8; 64],
    amount: Msat,
    want: Msat,
    fee: Msat,
) -> crate::selection::Selection<[u8; 64]> {
    crate::selection::Selection {
        inputs: vec![id],
        total: want,
        amount,
        fee,
    }
}

fn lock_of(r: &Row<'_>) -> rusqlite::Result<Result<Lock, Error>> {
    let id: [u8; 32] = r.get(0)?;
    let payee: Vec<u8> = r.get(2)?;
    let (amount, fee): (i64, i64) = (r.get(4)?, r.get(5)?);
    let certified: bool = r.get(7)?;
    let settled: Option<String> = r.get(8)?;
    let preimage: Option<[u8; 32]> = r.get(9)?;
    let done: bool = r.get(10)?;
    let abandoned: Option<String> = r.get(11)?;
    let refused: Option<String> = r.get(20)?;
    let void_refused: Option<String> = r.get(21)?;
    let state = match (abandoned, done, settled.as_deref(), preimage, refused) {
        (Some(reason), ..) => LockState::Abandoned(reason),
        (None, true, Some("pay"), Some(preimage), _) => LockState::Paid(preimage),
        (None, true, Some("refund"), _, Some(reason)) => LockState::Voided(reason),
        (None, true, Some("refund"), _, None) => LockState::Refunded,
        (None, _, _, _, Some(reason)) if !certified => LockState::Refused(match void_refused {
            Some(void) => format!("{reason}; its void: {void}"),
            None => reason,
        }),
        _ if certified => LockState::Locked,
        _ => LockState::Requested,
    };
    let (spent, kept): (Option<i64>, i64) = (r.get(16)?, r.get(17)?);
    let via: Option<String> = r.get(14)?;
    let via = via.zip(r.get(15)?).map(|(provider, invoice)| Via {
        provider,
        invoice,
        lightning_address: None,
    });
    let cost = match state {
        LockState::Paid(_) | LockState::Refunded | LockState::Voided(_) => {
            spent.map(|s| crate::store::msat(s.saturating_sub(kept)))
        }
        _ => None,
    };
    let Ok(payee) = Address::from_bytes(&payee) else {
        return Ok(Err(Error::Invalid("a lock to no address".into())));
    };
    Ok(Ok(Lock {
        id: hex::encode(id),
        hub: r.get(1)?,
        payee,
        hash: r.get(3)?,
        point: r.get(19)?,
        signature_lock: r.get(22)?,
        tx: r.get(18)?,
        amount: crate::store::msat(amount),
        fee: crate::store::msat(fee),
        expiry: r.get(6)?,
        state,
        via,
        failure: r.get(13)?,
        cost,
        created_at: r.get(12)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Response;
    use licash::spend::ChainProfile;

    #[test]
    fn a_void_refusal_is_read_as_spent_by_the_text_a_problem_displays() {
        let void = |code| Problem::new(code, "refused: an input is already spent").to_string();
        assert!(void_refused_as_spent(&void(Code::Spent)));
        assert!(!void_refused_as_spent(&void(Code::Fee)));
        assert!(!void_refused_as_spent("an input is Spent: "));
    }

    struct Idle;

    impl Transport for Idle {
        async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
            Err("no network".into())
        }
    }

    fn prepared(wallet: &Wallet<Idle>, id: u8, via: Option<Via>) -> PreparedLock {
        PreparedLock {
            id: ProposalId::from_bytes([id; 32]),
            hub: 1,
            payee: wallet.address().to_bytes().to_vec(),
            hash: [id; 32],
            point: None,
            expiry: 100,
            amount: Msat::sats(1),
            fee: Msat::ZERO,
            split: Msat::ZERO,
            request: String::new(),
            via,
            inputs: Vec::new(),
            height: 0,
        }
    }

    fn via(address: Option<&str>) -> Via {
        Via {
            provider: "https://provider.test".into(),
            invoice: "lnbc1".into(),
            lightning_address: address.map(str::to_owned),
        }
    }

    fn wallet(dir: &tempfile::TempDir) -> Wallet<Idle> {
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Idle,
        )
        .unwrap();
        wallet
            .store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO hubs (id, info, updated_at) VALUES (1, '{}', 0)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO hub_urls (url, hub) VALUES ('https://hub.test', 1)",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        wallet
    }

    fn record(wallet: &Wallet<Idle>, locks: &[(u8, Option<Via>)]) {
        wallet
            .store
            .write(|tx| {
                for (id, via) in locks {
                    prepared(wallet, *id, via.clone()).record(tx)?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn via_of(wallet: &Wallet<Idle>, id: u8) -> Option<Via> {
        let id = hex::encode([id; 32]);
        let locks = wallet.locks().unwrap();
        locks.iter().find(|l| l.id == id).unwrap().via.clone()
    }

    fn component(wallet: &Wallet<Idle>) -> Option<i64> {
        wallet
            .store
            .read(|c| Ok(licash_store::component_version(c, "lock_addresses").unwrap()))
            .unwrap()
    }

    #[test]
    fn a_lock_for_an_address_records_it_and_one_for_an_invoice_records_none() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        assert_eq!(component(&wallet), None);
        record(
            &wallet,
            &[
                (1, Some(via(Some("alice@example.com")))),
                (2, Some(via(None))),
                (3, None),
            ],
        );
        assert_eq!(component(&wallet), Some(1));
        assert_eq!(via_of(&wallet, 1), Some(via(Some("alice@example.com"))));
        assert_eq!(via_of(&wallet, 2), Some(via(None)));
        assert_eq!(via_of(&wallet, 3), None);
        let id = wallet.locks().unwrap()[0].id.clone();
        let one = ProposalId::from_bytes(<[u8; 32]>::try_from(hex::decode(id).unwrap()).unwrap());
        assert!(wallet.lock_record(&one).is_ok());
    }

    #[test]
    fn a_wallet_with_no_addresses_lists_its_payments_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        record(&wallet, &[(1, Some(via(None)))]);
        assert_eq!(component(&wallet), None);
        assert_eq!(via_of(&wallet, 1), Some(via(None)));
    }

    #[test]
    fn a_component_of_another_version_keeps_and_shows_nothing_and_the_payment_stands() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        record(&wallet, &[(1, Some(via(Some("alice@example.com"))))]);
        wallet
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE schema_versions SET version = 2 WHERE component = 'lock_addresses'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(via_of(&wallet, 1), Some(via(None)));
        record(&wallet, &[(2, Some(via(Some("bob@example.com"))))]);
        assert_eq!(via_of(&wallet, 2), Some(via(None)));
        let kept: i64 = wallet
            .store
            .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM lock_addresses", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[test]
    fn a_label_that_cannot_be_kept_never_fails_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        wallet
            .store
            .write(|tx| {
                licash_store::component_in(
                    tx,
                    "lock_addresses",
                    1,
                    "CREATE TABLE lock_addresses (lock BLOB PRIMARY KEY, other TEXT NOT NULL) STRICT;",
                )
                .map_err(|e| Error::Setup(e.to_string()))?;
                Ok(())
            })
            .unwrap();
        record(&wallet, &[(1, Some(via(Some("alice@example.com"))))]);
        assert_eq!(via_of(&wallet, 1), Some(via(None)));
    }

    #[test]
    fn only_a_lightning_address_is_kept_as_one_and_never_shown_by_debug() {
        let net = ChainProfile::Core30Signet;
        let kept = |text| lightning_address(text, net);
        assert_eq!(
            kept(" Alice@Example.com "),
            Some("alice@example.com".into())
        );
        assert_eq!(
            kept("lightning:bob@example.com"),
            Some("bob@example.com".into())
        );
        for not in [
            "example.com",
            "lnbc1",
            "lnurlp://example.com/pay",
            "https://example.com/.well-known/lnurlp/alice",
            "alice@localhost",
            "",
        ] {
            assert_eq!(kept(not), None, "{not}");
        }
        let long = format!("alice@{}.com", "a".repeat(330));
        assert_eq!(kept(&long), None);
        let shown = format!("{:?}", via(Some("alice@example.com")));
        assert!(!shown.contains("alice"), "{shown}");
        assert!(shown.contains("provider.test"), "{shown}");
    }
}
