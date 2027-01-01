//! A Licash wallet: an owner's notes at the hubs it trusts, and the
//! payments it makes and takes, in one SQLite file.
//!
//! A payment is recorded before its hub hears of it, and each step before
//! the next is asked for, so a wallet stopped at any point finishes or
//! gives it up on [`Wallet::resume`]: a hub answers the same offer and the
//! same release again. A send its hub refuses before it is signed is
//! given up and its notes freed; a signed one is only retried, unless its
//! hub shows it can never be released. Notes its hub shows spent by a copy
//! of the wallet are dropped.
//!
//! A note is of any amount, which its hub never sees: a payment spends
//! the notes that cover its amount and the hub's flat fee, and makes one
//! note for its payee and one of change, if any is left. A note whose
//! amount its hub does know (it was issued in public, in a deposit or a
//! receipt over Lightning) is paid to the wallet itself by
//! [`Wallet::refresh`]; [`Wallet::reshape`] turns notes into notes of the
//! amounts asked, to fit a contract's caps say. The wallet refuses an
//! output whose identity it ever held ([`Error::Reused`]).
//!
//! A timed lock pays a payee on the preimage of a hash, or returns to the
//! wallet once it expired unpaid: see [`Wallet::lock`] and
//! [`Wallet::claim`]. Through a swap provider, the wallet pays Lightning
//! invoices with locks and is paid with locks of the provider's notes: see
//! [`Wallet::pay_invoice_via`] and [`Wallet::invoice_through`]. It also
//! swaps notes at one hub for notes at another with a lock at each: see
//! [`Wallet::swap`]. Silent payments to its address are found
//! with a hub's tweaks and the application's light client: see
//! [`Wallet::scan_silent`].
//!
//! The wallet reaches hubs through the application's [`Transport`]: HTTP
//! over TCP or Tor, or a test. Its seed alone does not restore its notes:
//! back up its file.

mod backup;
pub mod bearer;
pub mod bearer_drop;
mod bearers;
mod bridges;
mod checkpoint;
mod claims;
mod code;
mod codes;
mod cold;
mod delivery;
mod deposits;
mod deposits_via;
mod disputes;
mod dust;
mod exports;
mod fold;
pub mod frames;
mod hub_ways;
mod imports;
mod inquiry;
mod journal;
mod lane;
mod legacy;
mod lightning;
mod lnurl;
mod locks;
mod market;
mod parts;
mod payment_note;
mod payouts;
mod phrase;
pub mod progress;
mod receive_owners;
mod remove;
mod reshape;
mod selection;
mod silent;
mod store;
mod swaps;
mod target;
pub mod timer;
mod txclaims;
mod txlocks;
mod upgrade;

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
    task::Poll,
};

use licash::{
    address::{Address, Ephemeral, OwnerKeys},
    authorization::{Authorization, Grant, SignedProposal, Unlock},
    claim::Branch,
    crypto::{Point, ScalarBytes},
    note::{Derivation, Keyset, Message, Note},
    spend::{ChainProfile, Output, Proposal, ProposalId, SpendWitness},
    value::Opening,
};
use licash_api::{Code, Info, Offer, Offered, Payment, Problem, Release};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{de::DeserializeOwned, Serialize};

pub use bearer::{BearerNote, BearerRead, BearerReader};
pub use bearer_drop::BearerDrop;
pub use bearers::{Bearer, BearerPreview, BearerQuote, BearerState, BearersResumed, Taken};
pub use bridges::{
    nostr_key_hex, npub, plain_http, AddedBridge, BridgeCandidate, BridgeRules, BridgeTopUp,
    MOST_CANDIDATES,
};
pub use checkpoint::{
    open_backup, AuditOutcome, BackupOutcome, BackupRecord, BackupRound, BackupTurn, BackupView,
    HubAudit, HubBackup, Restored, RestoredRecord, MOST_RECORD_PARTS, MOST_STATUS,
};
pub use claims::{ClaimNote, ClaimSlot, FundedNote, LockClaim, OwedLock, SlotPays, Uncertified};
pub use code::{
    donation_name, payment_memo, payment_reference, ContractSecrets, DonationAddress, HubId,
    LicashCode, PaymentCode, CODE_HUBS, MAX_HUBS, MAX_REFERENCE,
};
pub use codes::{CodeActivity, CodesCollected, ExtraCode, MAX_LABEL};
pub use cold::{
    Cold, ColdPlan, ColdPrivacy, ColdRules, ColdScript, ColdWithdrawal, GAP as COLD_GAP,
};
pub use delivery::{Delivery, Due, Inboxed, ACK_WITHIN, PAGES_AT_ONCE};
pub use deposits::{Deposit, DepositState, DepositTerms};
pub use deposits_via::DepositOffer;
pub use disputes::{Dispute, Witness, Witnessed};
pub use dust::{BridgeDust, DustState, HubDust};
pub use exports::{ExportedHub, Pairing};
pub use fold::{Consolidation, FoldPlan};
pub use hub_ways::{hub_ways, rank_hubs, HubWays, Rails, Way, REFERENCE_AMOUNT};
pub use imports::{Imported, ImportedSource, SealedNotes};
pub use inquiry::Checked;
pub use journal::{CoinSpan, Journal, NoteSpan};
pub use lane::{current_lane, in_background, in_background_now, in_lane, Background, Lane};
/// Amounts of notes, in millisatoshis.
pub use licash::amount::Msat;
pub use lightning::{
    refund_blocks, Invoice, InvoiceState, Payable, ReceiveOffer, ViaQuote, ROUTE_BLOCKS,
};
pub use lnurl::{pay_target as lnurl_pay_target, PayRequest as LnurlPayRequest};
pub use locks::{
    verify_receipt_proof, Incoming, Lock, LockState, PrivateDraft, Via, CLAIM_MARGIN,
    PROTECTED_MARGIN,
};
pub use market::{ProviderKind, ProviderOffer, FAILURE_COST_PPM, STRANGER_MOST};
pub use payment_note::{note_text, PaymentNote, MAX_NOTE};
pub use payouts::{
    checked_block, first_spend, payout_depth, Payout, PayoutPart, PayoutProgress, PayoutQuote,
    PayoutSettlement, PayoutState, CLAIM_ROOM, PAYOUT_WINDOW,
};
pub use phrase::{Phrase, Secret, NO_WORDS};
pub use selection::MAX_INPUTS;
pub use silent::{
    least_deposited_through, Blocks, Payee, Scanned, SilentCoin, SilentSpend, SilentTweaks,
};
use store::{msat, now, sql, Owner, Store};
pub use swaps::{
    Swap, SwapLimits, SwapQuote, SwapState, SWAP_CEILING, SWAP_ROOM, SWAP_SPARE, SWAP_WINDOW,
    TERMS_FRESH, TERMS_MAX_BYTES,
};
pub use target::Target;
pub use txclaims::{TxClaim, TxEvidence, TxWatch};
pub use txlocks::{TxExpected, TxHandover, TxLockTerms, TxOwed};
pub use upgrade::{
    give_up_notes, give_up_notes_in_place, stamp as upgrade_stamp, upgrade_summary, Counted,
    HubNotes, UpgradeSummary,
};

/// A hub's answer: its HTTP status and body.
#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// How the wallet reaches its hubs.
///
/// A hub, and anyone on the path to one reached over plain HTTP, says what
/// it answers: an implementation bounds the answers it reads, as it reads
/// them, refusing one larger than a few MiB, far above any of the wallet's
/// own (`licash-transport`'s takes 4 MiB), and one of a
/// [`Transport::download`] larger than its `max`. The wallet holds what it
/// is given.
pub trait Transport: Send + Sync {
    /// GET `url`, or POST `body` to it as JSON. `Err` when no answer came,
    /// so that the request may or may not have taken effect.
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl Future<Output = Result<Response, String>> + Send;

    /// GET `url`, an answer far larger than any of the wallet's own: of up
    /// to `max` bytes, given the time a download of it takes. As
    /// [`Transport::request`], and bounded as it is, unless the transport
    /// bounds such answers apart.
    fn download(
        &self,
        url: &str,
        max: usize,
    ) -> impl Future<Output = Result<Response, String>> + Send {
        let _ = max;
        self.request(url, None)
    }

    /// That the wallet stopped waiting on the answer from the host of
    /// `url`, another host having answered long before: a transport that
    /// passes over hosts that did not answer lately may count it as one
    /// that did not. Nothing by default.
    fn gave_up(&self, url: &str) {
        let _ = url;
    }
}

/// Why a wallet call failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The wallet file is missing, exists already or does not match.
    #[error("{0}")]
    Setup(String),
    /// The wallet file could not be read or written.
    #[error("wallet database: {0}")]
    Storage(#[from] rusqlite::Error),
    /// Data failed the protocol's checks.
    #[error("protocol: {0}")]
    Protocol(#[from] licash::Error),
    /// No answer, or none that makes sense: retry later.
    #[error("hub {hub} is unavailable: {reason}")]
    Unavailable { hub: String, reason: String },
    /// Nothing was paid: a payment its hub refused is given up, its notes
    /// freed, and may be made again.
    #[error("hub {hub} refused: {problem}")]
    Refused { hub: String, problem: Problem },
    /// The payment is recorded, its outcome unknown: [`Wallet::resume`]
    /// finishes it.
    #[error("payment {id} is pending ({reason}): resume finishes it")]
    Pending { id: String, reason: String },
    /// The payment was given up before, its notes freed: nothing was paid.
    #[error("payment {id} was given up: {reason}")]
    Abandoned { id: String, reason: String },
    /// Not a hub this wallet added. With a payment, the hub its payer
    /// names: add it only if the owner trusts it.
    #[error("unknown hub {0}: add it first")]
    UnknownHub(String),
    /// A payment naming a hub added, under a keyset it never showed this
    /// wallet: one of the hub before it was made anew, say, or of another
    /// hub its payer named wrong. Never taken: a hub's keysets are those it
    /// first proved, for good ([`Wallet::disputes`]).
    #[error("hub {0} never issued under this payment's keyset: it can't be taken")]
    ForeignKeyset(String),
    #[error("no payment {0}")]
    UnknownPayment(String),
    #[error("{needed} needed, {available} available in one payment")]
    Insufficient { needed: Msat, available: Msat },
    /// More than the wallet agreed to pay there
    /// ([`Wallet::set_fee_ceilings`]): its owner's to approve.
    #[error("hub {hub} charges more than agreed: approve its fees to pay there")]
    FeesRaised { hub: String },
    /// A swap provider `who` asks `asked` in
    /// fees where the quote agreed to at most `agreed`: nothing was
    /// locked. Its owner's to accept, asking for a quote again.
    #[error("{reason}")]
    FeeRose {
        who: String,
        agreed: Msat,
        asked: Msat,
        reason: String,
    },
    /// Another payment took a note meanwhile: nothing was paid.
    #[error("another payment took a note meanwhile: try again")]
    NoteTaken,
    /// An output whose identity the wallet held before, spent or not, is
    /// not taken: its payer reused it, and its hub records it spent.
    #[error("the payment reuses the identity of a note this wallet held before: not taken")]
    Reused,
    #[error("the payment is received already")]
    AlreadyReceived,
    #[error("the payment pays this wallet nothing")]
    PaysNothing,
    /// Someone swept the bearer note's notes already (or this wallet did):
    /// nothing is left to take.
    #[error("this bearer note was already claimed")]
    BearerClaimed,
    #[error("{0}")]
    Invalid(String),
    /// A payout of `asked` sat on Bitcoin, which the swap provider `provider`
    /// pays out not at all: it pays out `least` to `most` sat now, by its
    /// terms as said. Nothing was locked.
    #[error("provider {provider} pays out {least} to {most} sat now, not {asked}")]
    OutsideRange {
        provider: String,
        least: u64,
        most: u64,
        asked: u64,
    },
    /// No lock at the hub `hub` fits what the wallet's contracts there
    /// protect: they end too soon for a payout through a swap provider,
    /// whose coin needs a lock that lives longer. Renewing them lets it
    /// be made. Nothing was locked.
    #[error("a contract at hub {hub} ends too soon for a lock the payout needs: renew it first")]
    ContractEndsSoon { hub: String },
    /// None of the `found` bridges is an open one on `network`, reached as
    /// the wallet may: one is added by its URL.
    #[error(
        "no open bridge on {network} among the {found} found: `bridge add` adds one by its URL"
    )]
    NoBridge { network: String, found: usize },
    /// A provider's deposit for notes at the hub at `hub` could time out
    /// after block `horizon`, when her contracts there are closed, so that
    /// notes locked for it could not be claimed under their protection:
    /// nothing was paid, the deposit canceled.
    #[error(
        "a deposit at {hub} could be claimed only after block {horizon}, when her contracts \
         there are closed: it would be unprotected"
    )]
    Unprotected { hub: String, horizon: u32 },
    /// The hub at `hub` keeps no note with a payment it keeps, so its payee
    /// may take the payment without its note: nothing was paid. Its
    /// owner's to pay without the note, or elsewhere.
    #[error("hub {hub} keeps no note with a payment: pay without the note")]
    NoteUnkept { hub: String },
    /// The application's view of Bitcoin failed, or served a block that
    /// is not the one asked for: retry later.
    #[error("chain source failed: {0}")]
    Chain(String),
    /// The hub at `hub` proved two lists of keysets, one to this wallet
    /// and another to it later or to a swap provider: it may be telling
    /// its users apart by the keysets their notes are of. Not added, paid
    /// at or contracted with; its notes held stay spendable
    /// ([`Wallet::disputes`]).
    #[error(
        "hub {hub} showed different keysets to different parties, and may be \
         telling its users apart by them: it is no longer used to receive"
    )]
    Disputed { hub: String },
}

impl Error {
    /// [`Error::Insufficient`] of coins on Bitcoin, worth whole satoshis.
    pub(crate) fn insufficient_sats(needed: u64, available: u64) -> Self {
        let sats = |sat| Msat::from_sat(sat).unwrap_or(Msat::MAX);
        Self::Insufficient {
            needed: sats(needed),
            available: sats(available),
        }
    }
}

/// `run` on each of `items`, at most `most` under way at once: what each
/// made, in no particular order. Once one failed, no other is started,
/// and those under way are finished: its error then.
async fn each_at_most<I, T, E, F>(
    most: usize,
    items: impl IntoIterator<Item = I>,
    run: impl Fn(I) -> F,
) -> Result<Vec<T>, E>
where
    F: Future<Output = Result<T, E>>,
{
    let mut items = items.into_iter();
    let mut running: Vec<Pin<Box<F>>> = Vec::new();
    let (mut made, mut failed) = (Vec::new(), None);
    std::future::poll_fn(|cx| {
        loop {
            if failed.is_none() {
                let room = most.max(1) - running.len();
                running.extend(items.by_ref().take(room).map(|item| Box::pin(run(item))));
            }
            if running.is_empty() {
                return Poll::Ready(());
            }
            let before = running.len();
            running.retain_mut(|one| match one.as_mut().poll(cx) {
                Poll::Ready(Ok(one)) => {
                    made.push(one);
                    false
                }
                Poll::Ready(Err(e)) => {
                    failed.get_or_insert(e);
                    false
                }
                Poll::Pending => true,
            });
            // Each still under way woken when it can go on.
            if running.len() == before {
                return Poll::Pending;
            }
        }
    })
    .await;
    failed.map_or(Ok(made), Err)
}

/// `a` and `b` under way at once, each to its end: what each made.
async fn both<A: Future, B: Future>(a: A, b: B) -> (A::Output, B::Output) {
    let (mut a, mut b) = (std::pin::pin!(a), std::pin::pin!(b));
    let (mut made_a, mut made_b) = (None, None);
    std::future::poll_fn(|cx| {
        if made_a.is_none() {
            if let Poll::Ready(made) = a.as_mut().poll(cx) {
                made_a = Some(made);
            }
        }
        if made_b.is_none() {
            if let Poll::Ready(made) = b.as_mut().poll(cx) {
                made_b = Some(made);
            }
        }
        match (made_a.is_some(), made_b.is_some()) {
            (true, true) => Poll::Ready((made_a.take().unwrap(), made_b.take().unwrap())),
            _ => Poll::Pending,
        }
    })
    .await
}

/// All of `futures` together, their outputs in their order.
async fn all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut made: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        for (future, made) in futures.iter_mut().zip(made.iter_mut()) {
            if made.is_none() {
                if let Poll::Ready(output) = future.as_mut().poll(cx) {
                    *made = Some(output);
                }
            }
        }
        match made.iter().all(Option::is_some) {
            true => Poll::Ready(made.iter_mut().map(|m| m.take().unwrap()).collect()),
            false => Poll::Pending,
        }
    })
    .await
}

fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Invalid(e.to_string())
}

/// Whether the hub `hub` is trusted, and what it last said of itself.
fn kept_hub(tx: &rusqlite::Transaction, hub: i64) -> Result<(bool, Info), Error> {
    let (trusted, info): (bool, String) =
        tx.query_row("SELECT trusted, info FROM hubs WHERE id = ?1", [hub], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok((trusted, serde_json::from_str(&info).map_err(invalid)?))
}

/// The keysets the hub said of itself in `kept` and in `info`, each with
/// its proof, if they differ, compared without their order: none if they
/// do not. Refused if they differ and either says them without a proof,
/// as a file of an earlier version may hold: no dispute to keep of them.
fn changed_keysets(
    kept: &Info,
    info: &Info,
) -> Result<Option<(licash_api::Pinned, licash_api::Pinned)>, Error> {
    let ids = |i: &Info| -> Result<std::collections::BTreeSet<[u8; 32]>, Error> {
        let keysets = i.keysets().map_err(|p| Error::Invalid(p.message))?;
        Ok(keysets.iter().map(|k| *k.id()).collect())
    };
    if ids(kept)? == ids(info)? {
        return Ok(None);
    }
    let pinned = |i: &Info| licash_api::Pinned::of(i).map_err(|p| Error::Invalid(p.message));
    match (pinned(kept)?, pinned(info)?) {
        (Some(before), Some(now)) => Ok(Some((before, now))),
        _ => Err(Error::Invalid(
            "the hub's keysets changed: a wallet keeps those it first took".into(),
        )),
    }
}

/// How [`Wallet::keep_info`] keeps what a hub says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keep {
    /// Trusted from now on: the owner added it.
    Add,
    /// Visited, unless added already: it proved it is the hub of this id.
    Visit(HubId),
    /// As it was kept; a hub new to the wallet trusted, as one the owner
    /// named.
    Refresh,
    /// As [`Keep::Refresh`], of a hub trusted already: refused for any
    /// other, one visited, removed or new, and so never trusting one.
    Trusted,
}

/// What the wallet holds at one hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Balance {
    pub hub: String,
    /// Spendable now.
    pub available: Msat,
    /// Held by payments and locks under way.
    pub pending: Msat,
}

/// A note the wallet can spend at one hub ([`Wallet::notes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notes {
    pub hub: String,
    pub amount: Msat,
    /// Whether the hub knows its amount: [`Wallet::refresh`] pays it to the
    /// wallet itself.
    pub known_to_hub: bool,
}

/// A payment made, and where it stands.
#[derive(Clone, Debug)]
pub struct Sent {
    pub id: String,
    pub hub: String,
    pub payee: Address,
    pub amount: Msat,
    pub fee: Msat,
    pub state: State,
    pub created_at: i64,
    /// Whether it was the wallet's notes paid to itself to keep them in
    /// shape ([`Wallet::refresh`], [`Wallet::reshape`]), which nobody asked for.
    pub maintenance: bool,
    /// Whether it paid its hub a price for a service the hub sells
    /// ([`Wallet::pay_hub`]): keeping an object of the wallet's backup, or
    /// checking a contract's setup. [`Sent::fee`] is the price and the
    /// hub's due on the spend.
    pub paid_hub: bool,
    /// Whether it was a dust donation to its hub ([`Wallet::donate_dust`]):
    /// notes of no worth to pay out, all taken as its fee, nothing paid to
    /// anyone.
    pub dust_donation: bool,
}

/// Where a payment stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum State {
    /// Not signed yet: its hub may refuse it, which frees its notes.
    Offered,
    /// Signed, waiting for its hub's release.
    Signed,
    /// Released by its hub: paid.
    Done,
    /// Given up, its notes freed, and why.
    Abandoned(String),
}

/// A payment made, by its id, with the payment to hand its payee.
#[derive(Clone, Debug)]
pub struct Paid {
    pub id: String,
    pub payment: Payment,
    /// Whether its hub keeps it for its payee to collect there
    /// ([`Wallet::pay_code`]): not yet collected.
    pub kept: bool,
}

/// A payment's notes paying the wallet, opened ([`Wallet::receive`]): of
/// a keyset of the hub at `url`.
struct Opened {
    keyset: Keyset,
    url: String,
    signed: SignedProposal,
    ours: Vec<(licash::address::Received, Note)>,
}

impl Opened {
    /// What it pays this wallet.
    fn amount(&self) -> Result<Msat, Error> {
        (self.ours.iter())
            .try_fold(Msat::ZERO, |sum, (_, note)| sum.checked_add(note.amount()))
            .ok_or_else(|| Error::Invalid("a payment's amount overflows".into()))
    }
}

/// A payment taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub id: String,
    pub hub: String,
    pub amount: Msat,
    pub received_at: i64,
}

/// The notes one payment, lock or receipt of the wallet spent, and those
/// it made the wallet's: its change, its settled branch, or what it was
/// paid ([`Wallet::operation_notes`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OperationNotes {
    pub spent: Vec<NoteRecord>,
    pub made: Vec<NoteRecord>,
}

/// Part of what the notes a payment or lock of the wallet spent paid
/// ([`Wallet::operation_parts`]): to whom, and in which notes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Part {
    pub to: PartTo,
    pub amount: Msat,
}

/// Whom a [`Part`] pays.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PartTo {
    /// The payment's payee, which may be the wallet itself.
    Payee(Address),
    /// Its hub, as its fee.
    Hub,
    /// The wallet, as its change or its refund.
    Kept,
}

/// A note the wallet holds or held, as an application shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoteRecord {
    /// Its identity `P ‖ Q`, which its hub records spent: in hex.
    pub id: String,
    pub hub: String,
    pub amount: Msat,
    /// The payment, lock or receipt that made it, in hex.
    pub made_by: String,
    /// The payment or lock that spends it, from when it chose it, in hex.
    pub spent_by: Option<String>,
    /// Whether its hub knows its amount ([`Wallet::refresh`]).
    pub known_to_hub: bool,
    /// Spent by a copy of the wallet, as its hub showed: never here.
    pub gone: bool,
    pub added_at: i64,
}

/// What [`Wallet::resume`] did with the payments and locks under way.
#[derive(Debug, Default)]
pub struct Resumed {
    pub paid: Vec<Paid>,
    /// Locks taken on, where each stands now.
    pub locks: Vec<Lock>,
    /// Invoices taken on, where each stands now.
    pub invoices: Vec<Invoice>,
    /// Swaps taken on, where each stands now.
    pub swaps: Vec<Swap>,
    /// Deposits taken on, where each stands now.
    pub deposits: Vec<Deposit>,
    /// Given up or refused by their hubs, by id and why: the notes of a
    /// lock refused stay reserved until its hub voids it or it is
    /// recovered. A lock an earlier version gave up is taken on again to
    /// have its request voided, and is listed here if its hub refuses to,
    /// its notes free as before.
    pub abandoned: Vec<(String, String)>,
    /// Still under way, by id and why.
    pub pending: Vec<(String, String)>,
}

/// The step of a payment its hub refused, past which it is not given up:
/// a send unsigned, a send signed or a lock its hub has not certified,
/// whose hub proves an input spent by another proposal. Their owners'
/// signatures may be at the hub, so its word alone frees none of them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Offer,
    Release,
    Lock,
}

impl Step {
    /// Give the payment `?1` up for reason `?2`.
    fn give_up(self) -> &'static str {
        match self {
            Self::Offer => {
                "UPDATE sends SET abandoned = ?2
                 WHERE id = ?1 AND done_at IS NULL AND abandoned IS NULL AND release IS NULL"
            }
            Self::Release => {
                "UPDATE sends SET abandoned = ?2
                 WHERE id = ?1 AND done_at IS NULL AND abandoned IS NULL"
            }
            // A lock a recovery claims the refund of is its own.
            Self::Lock => {
                "UPDATE locks SET abandoned = ?2
                 WHERE id = ?1 AND certificate IS NULL AND abandoned IS NULL
                 AND claimed_by IS NULL AND id NOT IN (SELECT id FROM lock_settlements)"
            }
        }
    }

    /// Why the payment `?1` was given up, if it was.
    fn abandoned(self) -> &'static str {
        match self {
            Self::Offer | Self::Release => "SELECT abandoned FROM sends WHERE id = ?1",
            Self::Lock => "SELECT abandoned FROM locks WHERE id = ?1",
        }
    }
}

/// An owner's wallet: its keys, derived from its seed, and its notes and
/// payments, in one SQLite file. It reaches hubs and swap providers
/// through `T`, the application's [`Transport`].
pub struct Wallet<T> {
    store: Store,
    owner: OwnerKeys,
    keys: code::CodeKeys,
    /// The keys of its hub backups, from the seed it was made or opened
    /// with, whether or not its file stores that seed.
    backup_keys: checkpoint::Keys,
    network: ChainProfile,
    transport: T,
    unpublished: AtomicBool,
    /// The hubs reached over plain HTTP asked over HTTPS since opened.
    asked_secure: Mutex<HashSet<i64>>,
    /// The coins of payouts as their providers told of them since opened,
    /// confirmed or not, and their blocks if confirmed: by payout hash.
    told_coins: Mutex<HashMap<[u8; 32], Told>>,
    /// The most each hub may charge ([`Wallet::set_fee_ceilings`]).
    ceilings: Mutex<HashMap<i64, licash_api::Fees>>,
    /// What keeps its locks claimable ([`Wallet::guard_locks`]).
    horizon: Mutex<Option<LockHorizon>>,
    /// What tells whether a contract claims a lock paying it before its
    /// preimage is revealed ([`Wallet::guard_reveals`]).
    reveals: Mutex<Option<RevealGuard>>,
    /// What tells whether a contract of graph 21 or later claims a point
    /// lock paying the wallet ([`Wallet::guard_point_locks`]).
    point_guard: Mutex<Option<RevealGuard>>,
    signature_guard: Mutex<Option<RevealGuard>>,
    /// The chain's checkpoints as its application sees them
    /// ([`Wallet::see_checkpoints`]).
    checkpoints: Mutex<Option<ChainCheckpoints>>,
    /// The chain's height as its application told it since opened, the
    /// highest ([`Wallet::saw_tip`]): 0 if never.
    told_tip: AtomicU32,
    /// Why each deposit under way last waited, by hash, while it does
    /// ([`Wallet::deposit_waiting`]).
    waiting: Mutex<std::collections::HashMap<[u8; 32], String>>,
    /// Whether the wallet's extra codes are being collected
    /// ([`Wallet::collect_codes`]): once at a time.
    collecting_codes: std::sync::atomic::AtomicBool,
    /// Held while an extra code's wallet is used, each opened anew: one
    /// caller at a time, its invoices never advanced by two
    /// ([`Wallet::invoice_at_code`]).
    code_wallets: tokio::sync::Mutex<()>,
    /// The bearer notes being made or taken, by id: one caller each at a
    /// time ([`Wallet::make_bearer`], [`Wallet::take_bearer`]).
    bearing: Mutex<std::collections::BTreeSet<[u8; 32]>>,
    /// The invoices being advanced, each by one caller at a time
    /// ([`Wallet::advance_invoice`]): by hash.
    advancing: Mutex<HashMap<[u8; 32], std::sync::Arc<tokio::sync::Mutex<()>>>>,
    /// Each swap provider's terms as it last answered, and when, by URL:
    /// what quotes read for as long as they are kept ([`Wallet::keep_terms`]),
    /// in memory only, and bounded ([`swaps::KeptTerms`]).
    terms: Mutex<swaps::KeptTerms>,
    /// How long quotes read terms kept, in seconds: 0, asked each time,
    /// unless the application keeps them.
    terms_for: std::sync::atomic::AtomicU64,
    /// Whether payments to codes leave out what hubs ask to keep them
    /// ([`Wallet::skip_keeping`]): not by default.
    unkept: std::sync::atomic::AtomicBool,
    /// The least a payment collected pays, in msat
    /// ([`Wallet::set_collect_minimum`]): 0 until set.
    collect_least: std::sync::atomic::AtomicU64,
    /// The provider chosen for each scope of each kind of service, with
    /// its terms and when ([`Wallet::rank_offers`]), in memory only.
    chosen: Mutex<HashMap<(ProviderKind, String), market::Chosen>>,
    /// The blocks looked in for a deposit's payment since opened, none
    /// found, by the deposit's hash and the block's: not read again
    /// ([`Wallet::find_deposit_payments`]), in memory only.
    looked: Mutex<HashSet<([u8; 32], bitcoin::BlockHash)>>,
    /// The keys of the one-time owners derived since opened, by number
    /// ([`Wallet::owner_keys`]).
    one_time: Mutex<HashMap<u32, OwnerKeys>>,
    /// Whether what providers are asked to pay is a one-time owner's
    /// address: not in the wallet of an extra code, which hands its own out.
    one_time_receives: bool,
}

/// The height by which a lock at the hub reached at any of the URLs given,
/// at the chain's height given, must have expired at depth for its refund
/// to be claimed on Bitcoin, by the contracts protecting its payer there
/// ([`Wallet::guard_locks`]): none if none does. An error refuses the
/// lock.
pub type LockHorizon =
    std::sync::Arc<dyn Fn(&[String], u32) -> Result<Option<u32>, String> + Send + Sync>;

/// A lock paying the wallet whose preimage it is about to reveal, as a
/// [`RevealGuard`] judges it.
#[derive(Clone, Copy, Debug)]
pub struct Revealing<'a> {
    /// Its hub's URLs.
    pub urls: &'a [String],
    pub keyset: [u8; 32],
    /// The checkpoint its terms name, matching their commitment.
    pub anchor: &'a licash::chain::Checkpoint,
    pub expiry: u32,
    pub depth: u32,
    /// The chain's height, the highest the wallet knows.
    pub tip: u32,
    /// Of a lock of a transaction's terms ([`Wallet::accept_tx_lock`]),
    /// what it pays the wallet: only a contract of a graph that reads such
    /// locks (20 or later), able to claim that much, protects it. `expiry`
    /// and `depth` are its terms'.
    pub tx: Option<Msat>,
}

/// Whether a contract of the wallet's claims a lock paying it on Bitcoin,
/// once activated, should its hub keep its notes ([`RevealGuard`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Protection {
    /// One does, if the lock's checkpoint is of the chain.
    Claimable,
    /// No contract protects notes at its hub: its notes are trusted to
    /// it as any there.
    NoContract,
    /// Contracts protect notes at its hub, and none claims this lock: why.
    Unclaimable(String),
}

/// Judges a lock paying the wallet before its preimage of a deposit is
/// revealed ([`Wallet::guard_reveals`]). An error
/// reveals nothing.
pub type RevealGuard =
    std::sync::Arc<dyn Fn(&Revealing<'_>) -> Result<Protection, String> + Send + Sync>;

/// The checkpoint at a height of the chain as the wallet's application
/// sees it, by a source of its own ([`Wallet::see_checkpoints`]).
pub type ChainCheckpoints = std::sync::Arc<
    dyn Fn(
            u32,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<licash::chain::Checkpoint, String>> + Send>,
        > + Send
        + Sync,
>;

/// A payout's coin as its provider told of it: its transaction, and its
/// block once confirmed.
type Told = (bitcoin::Txid, Option<u32>);

/// A note the wallet holds, with where it was made: the scan key derives
/// it again from there.
struct Held {
    note: Note,
    ephemeral: Point,
    branch: Branch,
    position: u32,
    /// The one-time owner it is held under, if not the main owner
    /// ([`Wallet::owner_keys`]).
    owner: Option<u32>,
}

impl<T: Transport> Wallet<T> {
    /// A new wallet file at `path`, holding its owner's words and the seed
    /// they give, for hubs on `network`.
    pub fn create_of(
        path: &Path,
        words: &Phrase,
        network: ChainProfile,
        transport: T,
    ) -> Result<Self, Error> {
        Self::created(
            path,
            &words.seed(),
            Some(&words.clone().into()),
            network,
            transport,
        )
    }

    /// A new wallet file at `path`, holding `seed` and no recovery words: a
    /// service's.
    pub fn create(
        path: &Path,
        seed: &[u8; 32],
        network: ChainProfile,
        transport: T,
    ) -> Result<Self, Error> {
        Self::created(path, seed, Some(&Secret::of_seed(seed)), network, transport)
    }

    /// A new wallet file at `path` for the owner of `seed`, which the
    /// application keeps, as in a phone's keystore: it opens the wallet
    /// with [`Wallet::open_with_seed`]. Its hub backups use the seed it is
    /// opened with, but are off until its owner turns them on
    /// ([`Wallet::set_hub_backups`]), the file holding no word that they
    /// agreed to pay.
    pub fn create_without_seed(
        path: &Path,
        seed: &[u8; 32],
        network: ChainProfile,
        transport: T,
    ) -> Result<Self, Error> {
        Self::created(path, seed, None, network, transport)
    }

    fn created(
        path: &Path,
        seed: &[u8; 32],
        keep: Option<&Secret>,
        network: ChainProfile,
        transport: T,
    ) -> Result<Self, Error> {
        let owner = OwnerKeys::from_seed(seed)?;
        let address = owner.address().to_bytes();
        let keys = code::CodeKeys::from_seed(seed, network)?;
        let store = Store::create(path, keep, &address, network.name())?;
        Ok(Self {
            store,
            owner,
            keys,
            backup_keys: checkpoint::Keys::new(seed, network.name()),
            unpublished: AtomicBool::new(false),
            network,
            transport,
            asked_secure: Mutex::default(),
            told_coins: Mutex::default(),
            ceilings: Mutex::default(),
            horizon: Mutex::default(),
            reveals: Mutex::default(),
            point_guard: Mutex::default(),
            signature_guard: Mutex::default(),
            checkpoints: Mutex::default(),
            told_tip: AtomicU32::new(0),
            waiting: Mutex::default(),
            collecting_codes: Default::default(),
            code_wallets: Default::default(),
            bearing: Mutex::default(),
            advancing: Mutex::default(),
            terms: Mutex::default(),
            terms_for: std::sync::atomic::AtomicU64::new(0),
            unkept: std::sync::atomic::AtomicBool::new(false),
            collect_least: std::sync::atomic::AtomicU64::new(0),
            chosen: Mutex::default(),
            looked: Mutex::default(),
            one_time: Mutex::default(),
            one_time_receives: true,
        })
    }

    /// The wallet file at `path`, which holds its seed.
    pub fn open(path: &Path, transport: T) -> Result<Self, Error> {
        let (store, owner) = Store::open(path)?;
        let seed = owner.seed.ok_or_else(|| {
            Error::Setup("the wallet's seed is kept elsewhere: open it with its seed".into())
        })?;
        Self::opened(store, &seed, &owner, transport)
    }

    /// The wallet file at `path`, of the owner of `seed`.
    pub fn open_with_seed(path: &Path, seed: &[u8; 32], transport: T) -> Result<Self, Error> {
        let (store, owner) = Store::open(path)?;
        Self::opened(store, seed, &owner, transport)
    }

    fn opened(store: Store, seed: &[u8; 32], kept: &Owner, transport: T) -> Result<Self, Error> {
        let owner = OwnerKeys::from_seed(seed)?;
        if owner.address().to_bytes()[..] != *kept.address {
            return Err(Error::Setup("not this wallet's seed".into()));
        }
        let network = kept
            .network
            .parse()
            .map_err(|_| Error::Setup(format!("the wallet's network {}", kept.network)))?;
        Ok(Self {
            unpublished: AtomicBool::new(false),
            store,
            keys: code::CodeKeys::from_seed(seed, network)?,
            backup_keys: checkpoint::Keys::new(seed, network.name()),
            owner,
            network,
            transport,
            asked_secure: Mutex::default(),
            told_coins: Mutex::default(),
            ceilings: Mutex::default(),
            horizon: Mutex::default(),
            reveals: Mutex::default(),
            point_guard: Mutex::default(),
            signature_guard: Mutex::default(),
            checkpoints: Mutex::default(),
            told_tip: AtomicU32::new(0),
            waiting: Mutex::default(),
            collecting_codes: Default::default(),
            code_wallets: Default::default(),
            bearing: Mutex::default(),
            advancing: Mutex::default(),
            terms: Mutex::default(),
            terms_for: std::sync::atomic::AtomicU64::new(0),
            unkept: std::sync::atomic::AtomicBool::new(false),
            collect_least: std::sync::atomic::AtomicU64::new(0),
            chosen: Mutex::default(),
            looked: Mutex::default(),
            one_time: Mutex::default(),
            one_time_receives: true,
        })
    }

    /// Tell the wallet the height of Bitcoin's chain as its application
    /// sees it, by a source of its own: kept while the wallet is open, the
    /// highest told. What a hub says of the chain is checked against it
    /// ([`Wallet::tip`]).
    pub fn saw_tip(&self, height: u32) {
        self.told_tip.fetch_max(height, Ordering::Relaxed);
    }

    /// The height of Bitcoin's chain as the wallet knows it of itself, not
    /// from a hub: the highest its application told it since it was opened
    /// ([`Wallet::saw_tip`]), or the last block it looked in
    /// ([`Wallet::scan_silent`]) if that is higher. None if neither is
    /// known. Never ahead of the chain, and behind it by as much as the
    /// wallet was last told or looked.
    pub fn tip(&self) -> Result<Option<u32>, Error> {
        let looked = self.silent_next()?.map(|next| next.saturating_sub(1));
        let told = Some(self.told_tip.load(Ordering::Relaxed)).filter(|told| *told > 0);
        Ok(told.max(looked))
    }

    /// Why the deposit of `hash` last waited when followed since the
    /// wallet was opened (its provider or hub not answering, or refusing
    /// to claim its coin), if it still does.
    pub fn deposit_waiting(&self, hash: &str) -> Option<String> {
        let hash: [u8; 32] = hex::decode(hash).ok()?.try_into().ok()?;
        let kept = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        kept.get(&hash).cloned()
    }

    /// The network of the hubs the wallet trusts: a hub following another
    /// chain is refused.
    pub fn network(&self) -> ChainProfile {
        self.network
    }

    /// Collect no payment paying less than `least` from hubs' inboxes or
    /// the mailbox ([`Wallet::collect`]): neither kept nor acknowledged,
    /// as a flood of tiny ones would have the wallet keep and spend notes
    /// worth less than their fees. Its payer, told nothing, mails it after
    /// the hour; handed over (`Wallet::receive`), it is taken whatever it
    /// pays. Nothing until set.
    pub fn set_collect_minimum(&self, least: Msat) {
        self.collect_least.store(least.msat(), Ordering::Relaxed);
    }

    /// The least a payment collected pays ([`Wallet::set_collect_minimum`]).
    pub fn collect_minimum(&self) -> Msat {
        Msat::from_msat(self.collect_least.load(Ordering::Relaxed))
    }

    /// Pay the hub at `url`, a hub the wallet knows, no fee above its
    /// like in `ceilings`, as its owner agreed to there (the fees a
    /// recovery contract opened under, say): while it charges more,
    /// payments and locks there are refused as [`Error::FeesRaised`], until
    /// the ceilings are raised. None lifts them. Kept while the wallet is
    /// open only: whoever opens it sets them.
    pub fn set_fee_ceilings(
        &self,
        url: &str,
        ceilings: Option<licash_api::Fees>,
    ) -> Result<(), Error> {
        let (hub, _) = self.hub(&hub_url(url)?)?;
        let mut kept = self.ceilings.lock().unwrap_or_else(|e| e.into_inner());
        match ceilings {
            Some(ceilings) => kept.insert(hub, ceilings),
            None => kept.remove(&hub),
        };
        Ok(())
    }

    /// Keep each lock the wallet makes claimable on Bitcoin by the
    /// contracts protecting it, as `horizon` says: one of no expiry asked
    /// expires early enough, one asked to expire later is refused. Kept
    /// while the wallet is open only: whoever opens it sets it.
    pub fn guard_locks(&self, horizon: LockHorizon) {
        *self.horizon.lock().unwrap_or_else(|e| e.into_inner()) = Some(horizon);
    }

    /// [`Wallet::guard_locks`]' horizon of the hub at `url` at `tip`.
    pub(crate) fn lock_horizon(&self, url: &str, tip: u32) -> Result<Option<u32>, Error> {
        let horizon = self
            .horizon
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(horizon) = horizon else {
            return Ok(None);
        };
        let urls = self.hub_urls(url)?;
        horizon(&urls, tip).map_err(|why| {
            Error::Invalid(format!(
                "no lock at {url}: its protection is unknown, {why}"
            ))
        })
    }

    /// Reveal the preimage of a lock paying the wallet for a deposit, the
    /// wallet knowing the chain's height of itself,
    /// only as `guard` judges it: where it says a contract claims the lock
    /// should the hub keep its notes, once its checkpoint is found of the
    /// chain ([`Wallet::see_checkpoints`]) and with [`PROTECTED_MARGIN`]
    /// blocks left; where no contract protects notes at its hub, trusting
    /// it as with any notes there; else not, as long as it says so. None
    /// set, as where the application keeps no contracts, the hub is
    /// trusted. Kept while the wallet is open only: whoever opens it sets
    /// it.
    pub fn guard_reveals(&self, guard: RevealGuard) {
        *self.reveals.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard);
    }

    /// Rely on a point lock paying the wallet only as `guard` judges it,
    /// asked as [`Wallet::guard_reveals`]' guard is, but of contracts of
    /// graph [`licash::recovery::POINT_LOCKS_FROM`] or later alone, the
    /// only ones that claim such a lock on Bitcoin: where it says
    /// [`Protection::Claimable`], the wallet reveals the scalar of a point
    /// lock once the lock's checkpoint is found of the chain
    /// ([`Wallet::see_checkpoints`]) and with [`PROTECTED_MARGIN`] blocks
    /// left; where it says [`Protection::Unclaimable`], not. Where it says
    /// [`Protection::NoContract`], or none is set, the scalar is revealed
    /// on trust of the hub, as a hash lock's preimage is. Kept while the
    /// wallet is open only: whoever opens it sets it.
    pub fn guard_point_locks(&self, guard: RevealGuard) {
        *self.point_guard.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard);
    }

    /// Check graph and recovery eligibility before revealing a signature.
    pub fn guard_signature_locks(&self, guard: RevealGuard) {
        *self
            .signature_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(guard);
    }

    /// Check the checkpoints of locks against `checkpoints`, the chain as
    /// the application sees it, by a source of its own
    /// ([`Wallet::guard_reveals`]). Kept while the wallet is open only.
    pub fn see_checkpoints(&self, checkpoints: ChainCheckpoints) {
        *self.checkpoints.lock().unwrap_or_else(|e| e.into_inner()) = Some(checkpoints);
    }

    /// Refuse, as [`Error::Unprotected`], a lock at the hub at `url` that
    /// could be owed its claim only after block `owed`, should
    /// [`Wallet::guard_locks`]' horizon there say her contracts are closed
    /// by then: none set, or none protecting there, it is allowed.
    pub(crate) fn protected_to(&self, url: &str, owed: u32) -> Result<(), Error> {
        let (_, info) = self.hub(url)?;
        let hub = info.locks.as_ref().map_or(0, |l| l.height);
        let tip = self.tip()?.unwrap_or(0).max(hub);
        match self.lock_horizon(url, tip)? {
            Some(horizon) if owed > horizon => Err(Error::Unprotected {
                hub: url.to_owned(),
                horizon,
            }),
            _ => Ok(()),
        }
    }

    /// [`Wallet::guard_reveals`]' guard, if set.
    pub(crate) fn reveal_guard(&self) -> Option<RevealGuard> {
        (self.reveals.lock().unwrap_or_else(|e| e.into_inner())).clone()
    }

    /// [`Wallet::guard_point_locks`]' guard, if set.
    pub(crate) fn point_lock_guard(&self) -> Option<RevealGuard> {
        (self.point_guard.lock().unwrap_or_else(|e| e.into_inner())).clone()
    }

    /// [`Wallet::see_checkpoints`]' source, if set.
    pub(crate) fn chain_checkpoints(&self) -> Option<ChainCheckpoints> {
        (self.checkpoints.lock().unwrap_or_else(|e| e.into_inner())).clone()
    }

    /// The most the hub at `url` may charge, if set
    /// ([`Wallet::set_fee_ceilings`]).
    pub fn fee_ceilings(&self, url: &str) -> Result<Option<licash_api::Fees>, Error> {
        let (hub, _) = self.hub(&hub_url(url)?)?;
        Ok(self.ceilings_of(hub))
    }

    fn ceilings_of(&self, hub: i64) -> Option<licash_api::Fees> {
        let kept = self.ceilings.lock().unwrap_or_else(|e| e.into_inner());
        kept.get(&hub).copied()
    }

    /// What the hub `hub`, at `url`, charges, as `info` says: refused if
    /// more than its ceilings.
    fn agreed_fees(&self, hub: i64, url: &str, info: &Info) -> Result<licash_api::Fees, Error> {
        match self.ceilings_of(hub) {
            Some(ceilings) if info.fees.above(&ceilings) => Err(Error::FeesRaised {
                hub: url.to_owned(),
            }),
            _ => Ok(info.fees),
        }
    }

    /// How the wallet reaches its hubs, for what it does not ask itself.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The file the wallet is kept in, which the modules of the same actor
    /// (a swap provider's, a holder's contracts) keep their tables in too.
    pub fn path(&self) -> &Path {
        self.store.path()
    }

    /// When the wallet file was made, in seconds since the Unix epoch: of
    /// a new seed, no payment to it is older.
    pub fn created_at(&self) -> Result<i64, Error> {
        self.store
            .read(|c| Ok(c.query_row("SELECT created_at FROM meta", [], |r| r.get(0))?))
    }

    /// Where others pay this wallet.
    pub fn address(&self) -> Address {
        self.finish_setup();
        self.owner.address()
    }

    /// Only for a newly generated, unpublished seed. The first hub added
    /// during setup can start at its inbox head. Never use on import.
    #[must_use]
    pub fn with_new_seed(mut self) -> Self {
        *self.unpublished.get_mut() = true;
        self
    }

    /// End the opportunity to skip old deliveries before showing keys
    /// kept by the application. Reading the wallet's address also ends it.
    pub fn finish_setup(&self) {
        self.unpublished.store(false, Ordering::SeqCst);
    }

    /// Trust the hub at `url`, and learn its keysets and fees. Again, to
    /// learn what changed. Refused if it follows another network than the
    /// wallet's. A hub reached over plain HTTP is asked over HTTPS too,
    /// once a wallet is opened, even if unavailable over plain HTTP: the
    /// same hub there is reached there from then on, and still known at
    /// the other URL.
    pub async fn add_hub(&self, url: &str) -> Result<Info, Error> {
        let url = self.new_hub_url(url)?;
        let info = self.add_hub_at(url.clone(), Keep::Add).await?;
        if self.unpublished.load(Ordering::SeqCst) {
            self.start_new_inbox(&url, &info).await?;
        }
        Ok(info)
    }

    /// Learn again what the hub at `url` says of itself, as
    /// [`Wallet::add_hub`] does, but only of a hub trusted already: refused
    /// for one visited, removed or unknown, which it never trusts, over
    /// HTTPS as well.
    pub async fn relearn_hub(&self, url: &str) -> Result<Info, Error> {
        let url = self.plain_hub_url(url)?;
        if !self.trusts(&url)? {
            return Err(Error::Invalid(format!("hub {url} is not one added")));
        }
        self.add_hub_at(url, Keep::Trusted).await
    }

    /// [`Wallet::add_hub`], `url` a hub's that the wallet of the extra
    /// code this wallet is of trusts already: reached at once over plain
    /// HTTP if that wallet reaches it so.
    pub(crate) async fn add_trusted_hub(&self, url: &str) -> Result<Info, Error> {
        self.add_hub_at(self.plain_hub_url(url)?, Keep::Add).await
    }

    async fn add_hub_at(&self, url: String, keep: Keep) -> Result<Info, Error> {
        let refreshed = self.learn(&url, keep).await;
        let hub = match &refreshed {
            Ok((hub, _)) => Some(*hub),
            Err(Error::Unavailable { .. }) => self.hub(&url).ok().map(|(hub, _)| hub),
            Err(_) => None,
        };
        if let Some(info) = match hub {
            Some(hub) => self.secure(hub, keep).await,
            None => None,
        } {
            return Ok(info);
        }
        refreshed.map(|(_, info)| info)
    }

    /// The hubs added, by URL, and what each last said of itself.
    pub fn hubs(&self) -> Result<Vec<(String, Info)>, Error> {
        self.hubs_trusted(true)
    }

    /// Every URL the wallet knows the hub at `url` by, such as over plain
    /// HTTP and over HTTPS, the one it reaches it at first: none if it
    /// knows no hub at `url`.
    pub fn hub_urls(&self, url: &str) -> Result<Vec<String>, Error> {
        let url = hub_url(url)?;
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT u.url FROM hub_urls k JOIN hub_urls u ON u.hub = k.hub
                 WHERE k.url = ?1 ORDER BY u.rowid",
            )?;
            let rows = stmt.query_map([url], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The hubs visited to pay a payee there ([`Wallet::visit`]), not
    /// added: by URL, and what each last said of itself.
    pub fn visited(&self) -> Result<Vec<(String, Info)>, Error> {
        self.hubs_trusted(false)
    }

    fn hubs_trusted(&self, trusted: bool) -> Result<Vec<(String, Info)>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT r.url, h.info FROM hubs h JOIN reach r ON r.hub = h.id
                 WHERE h.trusted = ?1 ORDER BY r.url",
            )?;
            let rows = stmt.query_map([trusted], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
            rows.map(|row| {
                let (url, info) = row?;
                Ok((url, serde_json::from_str(&info).map_err(invalid)?))
            })
            .collect()
        })
    }

    /// What the wallet holds at each hub it added, by URL.
    pub fn balance(&self) -> Result<Vec<Balance>, Error> {
        self.balance_trusted(true)
    }

    /// What the wallet holds at each hub it visited ([`Wallet::visit`]),
    /// by URL: what a swap there brought past a payment, say, for the
    /// owner to add the hub to count, or to pay out.
    pub fn visited_balance(&self) -> Result<Vec<Balance>, Error> {
        self.balance_trusted(false)
    }

    fn balance_trusted(&self, trusted: bool) -> Result<Vec<Balance>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT r.url,
                    COALESCE(SUM(CASE WHEN n.spent_by IS NULL AND n.gone_at IS NULL
                        THEN n.amount END), 0),
                    COALESCE(SUM(CASE WHEN (s.id IS NOT NULL AND s.done_at IS NULL)
                        OR (l.id IS NOT NULL AND ls.id IS NULL) THEN n.amount END), 0)
                 FROM hubs h
                 JOIN reach r ON r.hub = h.id
                 LEFT JOIN keysets k ON k.hub = h.id
                 LEFT JOIN notes n ON n.keyset = k.id
                 LEFT JOIN sends s ON s.id = n.spent_by AND n.spent_kind = 'send'
                 LEFT JOIN locks l ON l.id = n.spent_by AND n.spent_kind = 'lock'
                 LEFT JOIN lock_settlements ls ON ls.id = l.id
                 WHERE h.trusted = ?1
                 GROUP BY h.id ORDER BY r.url",
            )?;
            let rows = stmt.query_map([trusted], |r| {
                Ok(Balance {
                    hub: r.get(0)?,
                    available: msat(r.get::<_, i64>(1)?),
                    pending: msat(r.get::<_, i64>(2)?),
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The notes the wallet can spend now at each hub it added: by URL,
    /// then largest first.
    pub fn notes(&self) -> Result<Vec<Notes>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT r.url, n.amount, n.known_to_hub
                 FROM hubs h
                 JOIN reach r ON r.hub = h.id
                 JOIN keysets k ON k.hub = h.id
                 JOIN notes n ON n.keyset = k.id
                 WHERE n.spent_by IS NULL AND n.gone_at IS NULL AND h.trusted = 1
                 ORDER BY r.url, n.amount DESC, n.id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(Notes {
                    hub: r.get(0)?,
                    amount: msat(r.get::<_, i64>(1)?),
                    known_to_hub: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The fee of the hub at `url`, added, on the notes a payment of
    /// `amount` to a payment code there spends now, as it charges on all
    /// they hold, and at least what it asks to keep the payment
    /// ([`Wallet::code_spending`]): refused as [`Error::Insufficient`] if
    /// it holds not that much in notes it can spend together.
    pub fn send_fee(&self, url: &str, amount: Msat) -> Result<Msat, Error> {
        let (hub, info) = self.hub(&hub_url(url)?)?;
        let spending = self.code_spending(&info);
        Ok(self.select(hub, amount, 1, &spending)?.1.fee)
    }

    /// What a spend paying a payment code at the hub of `info` owes: its
    /// fees on spending ([`licash_api::Fees::spending`]), and at least
    /// what it asks to keep the payment for its payee
    /// ([`Wallet::keeping_fee`]).
    pub fn code_spending(&self, info: &Info) -> licash_api::NoteFee {
        info.fees.spending().at_least(self.keeping_fee(info))
    }

    /// What the hub of `info` asks a payment to a code to pay it in all to
    /// keep the payment for its payee ([`Info::keeping`]): none from a
    /// hub asking nothing, nor once told to skip keeping
    /// ([`Wallet::skip_keeping`]).
    pub fn keeping_fee(&self, info: &Info) -> Msat {
        keeping_of(info, self.unkept.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Whether payments to codes leave out what hubs ask to keep them
    /// ([`Info::keeping`]), as micropayments may: those paying less are
    /// not kept, but mailed at once to a code's mailbox, or handed over.
    /// Not by default.
    pub fn skip_keeping(&self, skip: bool) {
        self.unkept
            .store(skip, std::sync::atomic::Ordering::Relaxed);
    }

    /// [`Wallet::send_fee`] of a payment to an address, as
    /// [`Wallet::send`] makes, which asks no hub to keep it.
    pub fn plain_send_fee(&self, url: &str, amount: Msat) -> Result<Msat, Error> {
        let (hub, info) = self.hub(&hub_url(url)?)?;
        let spending = info.fees.spending();
        Ok(self.select(hub, amount, 1, &spending)?.1.fee)
    }

    /// [`Wallet::send_fee`] of a lock of `amount` to another than the hub.
    pub fn lock_fee(&self, url: &str, amount: Msat) -> Result<Msat, Error> {
        let (hub, info) = self.hub(&hub_url(url)?)?;
        let (lock, split) = self.lock_cost(hub, &info.fees, amount)?;
        Ok(lock.saturating_add(split))
    }

    /// What more the wallet needs at the hub at `url`, added, to pay
    /// `amount` to a payment code there, the hub's fee on what it spends on
    /// top ([`Wallet::send_fee`]): none if it holds that much in notes it
    /// can spend together.
    pub fn lacks(&self, url: &str, amount: Msat) -> Result<Msat, Error> {
        let (hub, info) = self.hub(&hub_url(url)?)?;
        let fee = self.code_spending(&info);
        match self.select(hub, amount, 1, &fee) {
            Ok(_) => Ok(Msat::ZERO),
            Err(Error::Insufficient { needed, available }) => Ok(needed.saturating_sub(available)),
            Err(e) => Err(e),
        }
    }

    /// Learn the hub at `url` to pay a payee there, without trusting it:
    /// what it says of itself, kept as a hub visited with its keysets and
    /// fees. Refused unless it proves it is the hub of `id`, the one the
    /// payee's code names, and takes locks, for a swap to bring notes
    /// there. Its notes count apart ([`Wallet::visited_balance`]) and no
    /// payment is taken there until the owner adds it; a hub added stays
    /// so.
    pub async fn visit(&self, url: &str, id: HubId) -> Result<Info, Error> {
        let url = self.new_hub_url(url)?;
        Ok(self.learn(&url, Keep::Visit(id)).await?.1)
    }

    /// What the hub at `url` says of itself, nothing kept: to show before
    /// adding it. Refused as [`Wallet::add_hub`] refuses it, if it follows
    /// another network or proves another identity.
    pub async fn hub_info(&self, url: &str) -> Result<Info, Error> {
        self.info(&self.new_hub_url(url)?).await
    }

    /// The hub URL `url` to reach a hub at, maybe for the first time:
    /// refused of plain HTTP across a network ([`bridges::plain_http`]: not
    /// of an onion service, which Tor authenticates, nor of this machine)
    /// but on regtest, or at a URL the wallet knows a hub at already.
    /// Anyone on the way would answer for the hub in clear, and what it
    /// answers first is the hub the wallet trusts.
    fn new_hub_url(&self, url: &str) -> Result<String, Error> {
        let url = self.plain_hub_url(url)?;
        if !bridges::plain_http(&url) || self.network == ChainProfile::Core30DefaultRegtest {
            return Ok(url);
        }
        if self.hub_urls(&url)?.is_empty() {
            return Err(Error::Invalid(format!(
                "{url}: a hub is reached over https://, or http:// of an onion \
                 service or this machine: in clear, anyone on the way could answer for it"
            )));
        }
        Ok(url)
    }

    /// The hub URL `url` to ask, maybe for the first time: refused if it
    /// holds a query, fragment, user or control character, which would
    /// turn the requests made there (`{url}/v1/info`) into others, such
    /// as a GET of another path on the host. A URL known already is let
    /// through, as stored by a wallet that took it then.
    fn plain_hub_url(&self, url: &str) -> Result<String, Error> {
        let url = hub_url(url)?;
        let unsafe_char = |c: char| c.is_control() || matches!(c, '?' | '#' | '@' | '\\');
        if url.contains(unsafe_char) && self.hub_urls(&url)?.is_empty() {
            return Err(Error::Invalid(format!(
                "not a hub URL: {url}: it names no query, fragment or user"
            )));
        }
        Ok(url)
    }

    /// What the hub at `url` says of itself, kept: its id and info.
    async fn refresh_info(&self, url: &str) -> Result<(i64, Info), Error> {
        self.learn(url, Keep::Refresh).await
    }

    /// What the hub at `url` says of itself, kept as `keep` says: its id
    /// and info. A hub known at `url` is asked where the wallet reaches it.
    async fn learn(&self, url: &str, keep: Keep) -> Result<(i64, Info), Error> {
        let reached: Option<String> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT r.url FROM hub_urls u JOIN reach r ON r.hub = u.hub WHERE u.url = ?1",
                [url],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let url = reached.as_deref().unwrap_or(url);
        let info = self.info(url).await?;
        if let Keep::Visit(id) = keep {
            self.visitable(url, &info, id)?;
        }
        let hub = self.keep_info(url, &info, keep)?;
        // As kept: what it said, unless it showed other keysets than it
        // first proved, which are not taken ([`Wallet::disputes`]).
        let kept: String = self.store.read(|c| {
            Ok(c.query_row("SELECT info FROM hubs WHERE id = ?1", [hub], |r| r.get(0))?)
        })?;
        Ok((hub, serde_json::from_str(&kept).map_err(invalid)?))
    }

    /// Refused unless the hub at `url`, saying `info` of itself, proves it
    /// is the hub of `id` and takes locks.
    fn visitable(&self, url: &str, info: &Info, id: HubId) -> Result<(), Error> {
        let proved = info.proved(self.network);
        if !proved.map_err(|p| Error::Invalid(format!("hub {url}: {}", p.message)))? {
            return Err(Error::Invalid(format!(
                "hub {url} proves no identity: only a hub added is paid at without"
            )));
        }
        if HubId::of(&info.address) != id {
            return Err(Error::Invalid(format!(
                "hub {url} is not the hub the code names"
            )));
        }
        if info.locks.is_none() {
            return Err(Error::Invalid(format!(
                "hub {url} follows no chain: no swap brings notes there"
            )));
        }
        Ok(())
    }

    /// The hub `hub` asked over HTTPS, at most once since the wallet was
    /// opened, if reached over plain HTTP: what it says there, if it is
    /// the same hub, reached there from now on. Kept as `keep` says, which
    /// is [`Keep::Trusted`] for a hub only asked again: it trusts none.
    async fn secure(&self, hub: i64, keep: Keep) -> Option<Info> {
        let reached = self.reached(hub).ok()?;
        let url = secure_url(&reached)?;
        if !self.asked_secure.lock().ok()?.insert(hub) {
            return None;
        }
        let info = match self.info(&url).await {
            Ok(info) => info,
            Err(e) => {
                tracing::debug!(%url, "hub not reached over HTTPS: {e}");
                return None;
            }
        };
        // Not keysets all new to the wallet: another hub, or one it would
        // take as a hub of its own.
        let known = self.keysets(hub).ok()?;
        let theirs = info.keysets().ok()?;
        if !theirs
            .iter()
            .any(|k| known.iter().any(|o| o.id() == k.id()))
        {
            tracing::warn!(%url, http = %reached, "another hub over HTTPS than over HTTP");
            return None;
        }
        match self.keep_info(&url, &info, keep) {
            Ok(kept) if kept == hub => Some(info),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(%url, "hub not reached over HTTPS: {e}");
                None
            }
        }
    }

    /// The URL the wallet reaches the hub `hub` at.
    fn reached(&self, hub: i64) -> Result<String, Error> {
        self.store
            .read(|c| Ok(c.query_row("SELECT url FROM reach WHERE hub = ?1", [hub], |r| r.get(0))?))
    }

    /// What the hub at `url` says of itself, if it follows the wallet's
    /// network.
    async fn info(&self, url: &str) -> Result<Info, Error> {
        let info: Info = self.get(url, licash_api::INFO).await?;
        if let Some(locks) = &info.locks {
            let profile = locks
                .checkpoint()
                .map_err(|p| unavailable(url, p))?
                .profile();
            if profile != self.network {
                return Err(Error::Invalid(format!(
                    "hub {url} follows {profile}, not this wallet's network, {}",
                    self.network
                )));
            }
        }
        // A proof of another identity: not the hub's info, whoever made it.
        info.proved(self.network)
            .map_err(|p| Error::Invalid(format!("hub {url}: {}", p.message)))?;
        Ok(info)
    }

    /// Keep `info`, what the hub at `url` says of itself: its id. A keyset
    /// belongs to the hub that first advertised it: another URL advertising
    /// it is not that hub, unless it is the URL the hub is reached at, over
    /// HTTPS rather than plain HTTP. The hub is reached there from then on,
    /// and still known at the other URL. A hub known, added or visited,
    /// stays the one it proved it is: what it says is kept only with the
    /// proof of that identity, and a hub new to the wallet only with one.
    fn keep_info(&self, url: &str, info: &Info, keep: Keep) -> Result<i64, Error> {
        let keysets = info.keysets().map_err(|p| unavailable(url, p))?;
        let text = serde_json::to_string(info).map_err(invalid)?;
        let proved = info.proved(self.network).unwrap_or(false);
        let kept = self.store.write(|tx| {
            let mut known: Option<i64> = tx
                .query_row("SELECT hub FROM hub_urls WHERE url = ?1", [url], |r| {
                    r.get(0)
                })
                .optional()?;
            let mut others: Vec<(i64, String)> = Vec::new();
            for keyset in &keysets {
                let other = tx
                    .query_row(
                        "SELECT r.hub, r.url FROM keysets k JOIN reach r ON r.hub = k.hub
                         WHERE k.id = ?1 AND k.hub IS NOT ?2",
                        params![keyset.id(), known],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some(other) = other.filter(|o| !others.contains(o)) {
                    others.push(other);
                }
            }
            // Decided where it is kept, in this transaction: a hub removed
            // or visited meanwhile is not trusted by what asks again.
            if keep == Keep::Trusted {
                let candidate = match (known, others.as_slice()) {
                    (Some(hub), _) => Some(hub),
                    (None, [(hub, _)]) => Some(*hub),
                    _ => None,
                };
                let trusted = match candidate {
                    Some(hub) => kept_hub(tx, hub)?.0,
                    None => false,
                };
                if !trusted {
                    return Err(Error::Invalid(format!("hub {url} is not one added")));
                }
            }
            // A hub visited, the same, at a URL the owner adds or another
            // code names: reached there from now on, its identity proven.
            let adopted = match (known, others.as_slice()) {
                (None, [(hub, _)]) if matches!(keep, Keep::Add | Keep::Visit(_)) => {
                    let (trusted, kept) = kept_hub(tx, *hub)?;
                    !trusted && HubId::of(&kept.address) == HubId::of(&info.address)
                }
                _ => false,
            };
            match (known, others.as_slice()) {
                (_, []) => {}
                (None, [(hub, other)])
                    if adopted || secure_url(other).as_deref() == Some(url) =>
                {
                    // The row's id keeps the URL first, the one reached.
                    tx.execute(
                        "UPDATE hub_urls SET url = ?1 WHERE url = ?2",
                        params![url, other],
                    )?;
                    tx.execute(
                        "INSERT INTO hub_urls (url, hub) VALUES (?1, ?2)",
                        params![other, hub],
                    )?;
                    match adopted {
                        true => tracing::info!(%url, %other, "hub visited reached here from now on"),
                        false => tracing::info!(%url, http = %other, "hub reached over HTTPS from now on"),
                    }
                    known = Some(*hub);
                }
                (_, [(_, other), ..]) => {
                    return Err(Error::Invalid(format!(
                        "hub {url} advertises a keyset of hub {other}"
                    )));
                }
            }
            // A hub disputed is added no more, nor trusted anew; visited,
            // to pay a payee there, it may still be.
            let trusting = !matches!(keep, Keep::Visit(_));
            if keep == Keep::Add && disputes::disputed_in(tx, &info.address)? {
                return Err(disputes::refused(url));
            }
            let hub = match known {
                Some(hub) => {
                    let (trusted, kept) = kept_hub(tx, hub)?;
                    // Unavailable, not invalid: what is under way there
                    // waits for it to prove it again.
                    if !proved || HubId::of(&kept.address) != HubId::of(&info.address) {
                        return Err(unavailable(url, "no longer proves it is the hub known there"));
                    }
                    // Its keysets are those it first proved, for good: a
                    // hub showing this wallet others than it showed before
                    // is kept as a dispute, its two lists its own proof.
                    // Its notes stay spendable under those: only adding it
                    // is refused. Visited or refreshed, what it says now
                    // is kept but for what it signed (its keysets, its
                    // Nostr key and the proof of both), kept as first
                    // proved: its fees and locks stay current.
                    if let Some((before, shown)) = changed_keysets(&kept, info)? {
                        disputes::keep(tx, &info.address, &before, &shown, "hub")?;
                        if keep == Keep::Add {
                            return Ok(Err(disputes::refused(url)));
                        }
                        let mut taken = info.clone();
                        taken.keysets = kept.keysets;
                        taken.nostr = kept.nostr;
                        taken.proof = kept.proof;
                        tx.execute(
                            "UPDATE hubs SET info = ?2, updated_at = ?3 WHERE id = ?1",
                            params![hub, serde_json::to_string(&taken).map_err(invalid)?, now()],
                        )?;
                        return Ok(Ok(hub));
                    }
                    tx.execute(
                        "UPDATE hubs SET info = ?2, updated_at = ?3, trusted = ?4 WHERE id = ?1",
                        params![hub, text, now(), trusted || keep == Keep::Add],
                    )?;
                    hub
                }
                None => {
                    // Its keysets are its own by its proof alone: without
                    // one, nothing tells them from another server's later.
                    if !proved {
                        return Err(Error::Invalid(format!("hub {url} proves no identity")));
                    }
                    // One keyset, which every user of the hub shares: a
                    // list of several could be a keyset for each.
                    if keysets.len() != 1 {
                        return Err(Error::Invalid(format!(
                            "hub {url} advertises {} keysets: a wallet takes a hub of one, \
                             which all its users share",
                            keysets.len()
                        )));
                    }
                    let trusted = trusting;
                    tx.execute(
                        "INSERT INTO hubs (info, updated_at, trusted) VALUES (?1, ?2, ?3)",
                        params![text, now(), trusted],
                    )?;
                    let hub = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO hub_urls (url, hub) VALUES (?1, ?2)",
                        params![url, hub],
                    )?;
                    hub
                }
            };
            for keyset in &keysets {
                tx.execute(
                    "INSERT INTO keysets (id, hub, bytes) VALUES (?1, ?2, ?3)
                     ON CONFLICT DO NOTHING",
                    params![keyset.id(), hub, keyset.to_bytes()],
                )?;
            }
            Ok(Ok(hub))
        })?;
        let hub = kept?;
        tracing::info!(%url, keysets = keysets.len(), "hub info");
        Ok(hub)
    }

    /// Refused if the hub at `url` is one only visited: what only the
    /// owner's hubs are asked for, whose terms its proof does not cover.
    fn not_visited(&self, url: &str) -> Result<(), Error> {
        let trusted: Option<bool> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT h.trusted FROM hub_urls u JOIN hubs h ON h.id = u.hub WHERE u.url = ?1",
                [url],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        match trusted {
            Some(false) => Err(Error::Invalid(format!(
                "hub {url} is only visited, to pay at: add it first"
            ))),
            _ => Ok(()),
        }
    }

    /// The hub at `url`: its id and what it last said of itself.
    fn hub(&self, url: &str) -> Result<(i64, Info), Error> {
        let row: Option<(i64, String)> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT h.id, h.info FROM hub_urls u JOIN hubs h ON h.id = u.hub
                 WHERE u.url = ?1",
                [url],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let (hub, info) = row.ok_or_else(|| Error::UnknownHub(url.to_owned()))?;
        Ok((hub, serde_json::from_str(&info).map_err(invalid)?))
    }

    fn keysets(&self, hub: i64) -> Result<Vec<Keyset>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare("SELECT bytes FROM keysets WHERE hub = ?1")?;
            let rows = stmt.query_map([hub], |r| r.get::<_, Vec<u8>>(0))?;
            rows.map(|bytes| Ok(Keyset::from_bytes(&bytes?)?)).collect()
        })
    }

    async fn get<A: DeserializeOwned>(&self, hub: &str, path: &str) -> Result<A, Error> {
        self.exchange(hub, path, None).await
    }

    async fn post<A: DeserializeOwned>(
        &self,
        hub: &str,
        path: &str,
        body: &impl Serialize,
    ) -> Result<A, Error> {
        let body = serde_json::to_vec(body).map_err(invalid)?;
        self.exchange(hub, path, Some(body)).await
    }

    /// [`Wallet::post`], asked again after a pause of 1, then 2 seconds
    /// while the server is unavailable: busy with the same swap in its own
    /// round, say, which it answers to ask again. Only for asks that do the
    /// same however often made.
    async fn post_again<A: DeserializeOwned>(
        &self,
        hub: &str,
        path: &str,
        body: &impl Serialize,
    ) -> Result<A, Error> {
        let body = serde_json::to_vec(body).map_err(invalid)?;
        for pause in [1, 2] {
            match self.exchange(hub, path, Some(body.clone())).await {
                Err(Error::Unavailable { reason, .. }) => {
                    tracing::debug!(%hub, path, "asking again: {reason}");
                    timer::sleep(std::time::Duration::from_secs(pause)).await;
                }
                answered => return answered,
            }
        }
        self.exchange(hub, path, Some(body)).await
    }

    async fn exchange<A: DeserializeOwned>(
        &self,
        hub: &str,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<A, Error> {
        Ok(self.exchange_within(hub, path, body, usize::MAX).await?.0)
    }

    /// [`Wallet::exchange`], with the bytes of the answer: unavailable, and
    /// not read, if it is of more than `most`.
    async fn exchange_within<A: DeserializeOwned>(
        &self,
        hub: &str,
        path: &str,
        body: Option<Vec<u8>>,
        most: usize,
    ) -> Result<(A, usize), Error> {
        let response = self
            .transport
            .request(&format!("{hub}{path}"), body)
            .await
            .map_err(|reason| unavailable(hub, reason))?;
        let size = response.body.len();
        if size > most {
            return Err(unavailable(
                hub,
                format!("{path}: an answer of {size} bytes, more than the {most} read"),
            ));
        }
        match answer(hub, path, &response) {
            Err(Error::Refused {
                hub: at,
                mut problem,
            }) => {
                problem.message.push_str(&self.unlike(hub));
                Err(Error::Refused { hub: at, problem })
            }
            answered => answered.map(|answered| (answered, size)),
        }
    }

    /// What a refusal by the hub at `url` adds when the hub last said it
    /// speaks another [`licash_api::PROTOCOL`] than the wallet: both, as
    /// the likely cause. Nothing if it speaks the wallet's, or said none.
    fn unlike(&self, url: &str) -> String {
        match self.hub(url).ok().and_then(|(_, info)| info.protocol) {
            Some(theirs) if theirs != licash_api::PROTOCOL => format!(
                " (the hub last said it speaks Licash protocol {theirs}, this wallet {})",
                licash_api::PROTOCOL
            ),
            _ => String::new(),
        }
    }
}

/// What the hub at `hub` answered at `path`: its body, or its problem.
fn answer<A: DeserializeOwned>(hub: &str, path: &str, response: &Response) -> Result<A, Error> {
    if (200..300).contains(&response.status) {
        return serde_json::from_slice(&response.body)
            .map_err(|e| unavailable(hub, format!("{path}: {e}")));
    }
    match serde_json::from_slice::<Problem>(&response.body) {
        Ok(problem) if problem.code != Code::Unavailable => Err(Error::Refused {
            hub: hub.to_owned(),
            problem,
        }),
        Ok(problem) => Err(unavailable(hub, problem.message)),
        Err(_) => Err(unavailable(
            hub,
            format!("{path}: status {}", response.status),
        )),
    }
}

/// Payments made.
impl<T: Transport> Wallet<T> {
    /// Pay `amount` to `payee` through the hub at `url`, the hub's fee on
    /// top. A hub that refuses the fee it advertised is asked again for its
    /// fees, and paid them, once.
    pub async fn send(&self, url: &str, payee: &Address, amount: Msat) -> Result<Paid, Error> {
        self.send_with(url, payee, amount, None, None, None).await
    }

    /// [`Wallet::send`], refused as [`Error::FeeRose`], nothing paid, if
    /// its fee would pass `max_fee`, the new fees of a hub refusing the
    /// first included: so that a hub raising its fee after it was quoted
    /// is not paid more than agreed.
    pub async fn send_within(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        max_fee: Msat,
    ) -> Result<Paid, Error> {
        (self.send_with(url, payee, amount, None, None, Some(max_fee))).await
    }

    /// [`Wallet::send`], its hub asked to keep the payment for its payee if
    /// `delivered`, then mailed to the payee's mailbox it holds, if any,
    /// unless the payee collects it ([`delivery`]), with `note` if any.
    /// Refused as [`Error::FeeRose`], nothing paid, if its fee would pass
    /// `max_fee`, the new fees of a hub refusing the first included.
    pub(crate) async fn send_with(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        delivered: Option<Option<[u8; 32]>>,
        note: Option<&PaymentNote>,
        max_fee: Option<Msat>,
    ) -> Result<Paid, Error> {
        let url = hub_url(url)?;
        if amount.is_zero() {
            return Err(Error::Invalid("nothing to pay".into()));
        }
        let once = || self.send_once(&url, payee, amount, delivered, None, note, max_fee);
        match once().await {
            Err(Error::Refused { problem, .. }) if problem.code == Code::Fee => {
                tracing::info!(%url, %problem, "fees changed, paying the new ones");
                progress::stage("Checking updated fees");
                self.refresh_info(&url).await?;
                once().await
            }
            sent => sent,
        }
    }

    /// One payment, under `key` if given, recorded with it, refused if its
    /// fee passes `max_fee`. One to a code
    /// (`delivered`) goes with a note, sealed to the size of any other and
    /// saying `note` if any, unless the wallet's file keeps another
    /// version of notes: kept by its hub with it too if the hub says it
    /// does. One not to a code goes with a note only if `note` is given,
    /// which the payee needs to take it: refused if the wallet's file
    /// keeps another version of notes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_once(
        &self,
        url: &str,
        payee: &Address,
        amount: Msat,
        delivered: Option<Option<[u8; 32]>>,
        key: Option<[u8; 32]>,
        note: Option<&PaymentNote>,
        max_fee: Option<Msat>,
    ) -> Result<Paid, Error> {
        let (hub, info) = self.hub(url)?;
        let fees = self.agreed_fees(hub, url, &info)?;
        // Asking its hub to keep it, at least what the hub asks for that.
        let spending = match delivered {
            Some(_) => fees.spending().at_least(self.keeping_fee(&info)),
            None => fees.spending(),
        };
        progress::stage("Preparing payment");
        let (keyset, selection) = (self.select_unspent(url, hub, amount, 1, &spending)).await?;
        if let Some(agreed) = max_fee.filter(|most| selection.fee > *most) {
            let asked = selection.fee;
            return Err(Error::FeeRose {
                who: url.to_owned(),
                agreed,
                asked,
                reason: format!("hub {url} asks {asked} to pay {amount}, more than {agreed}"),
            });
        }
        let mut parts = vec![(*payee, amount)];
        if !selection.change().is_zero() {
            parts.push((self.address(), selection.change()));
        }
        let sending = Sending {
            payee: *payee,
            amount,
            delivered,
            key,
            note,
            maintenance: false,
        };
        self.start(url, hub, &info, keyset, selection, parts, sending)
            .await
    }

    /// Record the spend of `selection`, paying each of `parts` its amount,
    /// and carry it out: its inputs taken, its proposal built and proven,
    /// its offer kept before its hub hears of it.
    #[allow(clippy::too_many_arguments)]
    async fn start(
        &self,
        url: &str,
        hub: i64,
        info: &Info,
        keyset: Keyset,
        selection: selection::Selection<[u8; 64]>,
        parts: Vec<(Address, Msat)>,
        sending: Sending<'_>,
    ) -> Result<Paid, Error> {
        let inputs = self.notes_of(&keyset, &selection.inputs)?;
        let ephemeral = Ephemeral::random();
        let made = outputs(&keyset, &ephemeral, Branch::Pay, &parts)?;
        let proposal = Proposal::new(
            &keyset,
            inputs.iter().map(|n| n.message().clone()).collect(),
            ephemeral.public(),
            made.outputs,
            selection.fee,
            None,
        )?;
        let id = proposal.id();
        let witness = prove(&keyset, &proposal, &inputs, &made.openings)?;
        let offer = self.offer_of(&keyset, &proposal, &witness, &inputs)?;
        let offer = serde_json::to_string(&offer).map_err(invalid)?;
        let Sending {
            payee,
            amount,
            delivered,
            key,
            note,
            maintenance,
        } = sending;
        let required = delivered.is_none() && note.is_some();
        if required && !self.notes_on()? {
            return Err(Error::Invalid(
                "a note, the wallet's file keeping notes as a later version does".into(),
            ));
        }
        let noted = required || (delivered.is_some() && self.notes_on()?);
        let shared = match delivered.is_some() || required {
            true => Some(ephemeral.shared(&payee)?),
            false => None,
        };
        let note = note.cloned().unwrap_or_default();
        let sealed = match shared {
            Some(shared) if noted => Some(self.seal_note(&shared, &id, &payee, &note)?),
            _ => None,
        };
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO sends (id, hub, payee, amount, fee, offer, created_at, key, maintenance)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    id.as_bytes(),
                    hub,
                    payee.to_bytes(),
                    sql(amount)?,
                    sql(selection.fee)?,
                    offer,
                    now(),
                    key,
                    maintenance
                ],
            )?;
            if let (Some(mailbox), Some(shared)) = (delivered, shared) {
                delivery::record(tx, &id, mailbox, &shared)?;
            }
            if let Some(sealed) = &sealed {
                let keep = delivered.is_some() && payment_note::kept_by(info);
                payment_note::record_sent(tx, &id, sealed, keep, &note)?;
            }
            take(tx, &id, Spender::Send, &selection.inputs)
        })?;
        let key = hex::encode(id.as_bytes());
        tracing::info!(id = %key, %url, %amount, fee = %selection.fee, "sending");
        self.advance(&id).await
    }

    /// The wallet's notes `ids` of `keyset`.
    fn notes_of(&self, keyset: &Keyset, ids: &[[u8; 64]]) -> Result<Vec<Note>, Error> {
        self.store
            .read(|c| ids.iter().map(|id| Ok(held(c, keyset, id)?.note)).collect())
    }

    /// The notes of one keyset of `hub` that pay `amount`, in `made` notes,
    /// and the fee on them: the keyset holding most first, refused as
    /// [`Error::Insufficient`] if none holds enough.
    fn select(
        &self,
        hub: i64,
        amount: Msat,
        made: usize,
        fee: &licash_api::NoteFee,
    ) -> Result<(Keyset, selection::Selection<[u8; 64]>), Error> {
        let mut short = Error::Insufficient {
            needed: amount.saturating_add(fee.due(made)),
            available: Msat::ZERO,
        };
        let mut held: Vec<_> = self
            .keysets(hub)?
            .into_iter()
            .map(|keyset| Ok((self.spendable(&keyset)?, keyset)))
            .collect::<Result<_, Error>>()?;
        held.sort_by_cached_key(|(notes, _)| {
            std::cmp::Reverse(notes.iter().map(|n| n.0).sum::<Msat>())
        });
        for (notes, keyset) in held {
            match selection::select(&notes, amount, made, fee) {
                Ok(selection) => return Ok((keyset, selection)),
                Err(needed) => {
                    if matches!(short, Error::Insufficient { available, .. } if available.is_zero())
                    {
                        let available = notes.iter().take(MAX_INPUTS).map(|n| n.0).sum();
                        short = Error::Insufficient { needed, available };
                    }
                }
            }
        }
        Err(short)
    }

    /// [`Wallet::select`], several notes asked about at their hub before
    /// they are signed into one payment ([`Wallet::unspent_selection`]).
    pub(crate) async fn select_unspent(
        &self,
        url: &str,
        hub: i64,
        amount: Msat,
        made: usize,
        fee: &licash_api::NoteFee,
    ) -> Result<locks::LockInputs, Error> {
        self.unspent_selection(url, || self.select(hub, amount, made, fee).map(Some))
            .await?
            .ok_or_else(|| Error::Invalid("no notes to pay with".into()))
    }

    /// The notes of `keyset` the wallet can spend now, `(amount, id)`.
    fn spendable(&self, keyset: &Keyset) -> Result<Vec<(Msat, [u8; 64])>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT amount, id FROM notes
                 WHERE keyset = ?1 AND spent_by IS NULL AND gone_at IS NULL
                 ORDER BY amount, id",
            )?;
            let rows = stmt.query_map([keyset.id()], |r| {
                Ok((msat(r.get::<_, i64>(0)?), r.get(1)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Take send `id` on from where it stands: ask for its offer, sign it,
    /// ask for its release, then keep its change. Refused only if given up
    /// here; any other failure leaves it pending.
    async fn advance(&self, id: &ProposalId) -> Result<Paid, Error> {
        let pending = |e: Error| match e {
            Error::Refused { .. } | Error::Pending { .. } | Error::Abandoned { .. } => e,
            e => Error::Pending {
                id: hex::encode(id.as_bytes()),
                reason: e.to_string(),
            },
        };
        self.advance_from(id).await.map_err(pending)
    }

    async fn advance_from(&self, id: &ProposalId) -> Result<Paid, Error> {
        type Row = (
            i64,
            String,
            String,
            Option<String>,
            Option<[u8; 32]>,
            Option<String>,
        );
        let row: Row = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT s.hub, r.url, s.offer, s.release, s.unlock, s.abandoned
                 FROM sends s JOIN reach r ON r.hub = s.hub WHERE s.id = ?1",
                [id.as_bytes()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?)
        })?;
        let (hub, url, offer, release, mut unlock, abandoned) = row;
        let keep = self.store.read(|c| delivery::keep(c, id))?;
        let sealed_note = self.store.read(|c| payment_note::sealed(c, id))?;
        let sealed_note = sealed_note.map(|(sealed, _)| sealed);
        if let Some(reason) = abandoned {
            return Err(Error::Abandoned {
                id: hex::encode(id.as_bytes()),
                reason,
            });
        }
        let keysets = self.keysets(hub)?;
        let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
        let offer: Offer = serde_json::from_str(&offer).map_err(invalid)?;
        let mut release: Release = match release {
            Some(release) => serde_json::from_str(&release).map_err(invalid)?,
            None => self.sign(&url, id, &offer, lookup).await?,
        };
        let mut offered_again = false;
        let (signed, keyset, unlock, kept) = loop {
            let (signed, _) = release.decode(lookup).map_err(invalid)?;
            let keyset = lookup(signed.proposal().keyset_id()).ok_or_else(|| {
                Error::Invalid("a send under a keyset its hub no longer has".into())
            })?;
            let Authorization::Granted(grant) = signed.authorization() else {
                return Err(Error::Invalid("a send without a grant".into()));
            };
            // Whether its hub keeps it for its payee, if asked here.
            let (unlock, kept) = match unlock {
                Some(unlock) => (unlock, None),
                None => match self
                    .release(&url, id, &release, keep.clone(), keyset, grant)
                    .await
                {
                    Ok((unlock, kept)) => (unlock, Some(kept)),
                    // Its hub forgot the offer, left unreleased long: offered
                    // and signed again, once.
                    Err(Error::Refused { problem, .. })
                        if problem.code == Code::UnknownOffer && !offered_again =>
                    {
                        offered_again = true;
                        release = self.offer_again(&url, id, &offer, &release, lookup).await?;
                        continue;
                    }
                    Err(Error::Refused { problem, .. }) if problem.code == Code::UnknownOffer => {
                        return Err(Error::Pending {
                            id: hex::encode(id.as_bytes()),
                            reason: format!("hub {url} refused its release: {problem}"),
                        });
                    }
                    // Released already, as its hub proves: finished with
                    // the release and the unlock it shows.
                    Err(Error::Refused { problem, .. }) if problem.code == Code::Spent => {
                        let shown = self.spent_release(&url, id, &release, problem).await?;
                        (release, unlock) = (shown.0, Some(shown.1));
                        continue;
                    }
                    Err(e) => return Err(e),
                },
            };
            break (signed, keyset, unlock, kept);
        };
        let started = web_time::Instant::now();
        let change = self.opened_outputs(keyset, &signed, &unlock)?;
        let ephemeral = signed.proposal().ephemeral();
        let inputs: Vec<[u8; 64]> = (signed.proposal().inputs().iter())
            .map(Message::to_bytes)
            .collect();
        let opened = started.elapsed();
        let kept = self.store.write(|tx| {
            tx.execute(
                "UPDATE sends SET unlock = ?2, done_at = COALESCE(done_at, ?3) WHERE id = ?1",
                params![id.as_bytes(), unlock, now()],
            )?;
            for (r, note) in &change {
                match insert_note(
                    tx, keyset, note, id, &ephemeral, r.branch, r.position, false,
                ) {
                    // Its own change cannot be of an identity held before.
                    Err(Error::Reused) => tracing::warn!("a change note of a held identity"),
                    kept => {
                        kept?;
                    }
                }
            }
            claims::finished_while_claimed(tx, id, &inputs)?;
            delivery::released(tx, id, kept)
        })?;
        // Counts and times alone: the change opened and kept, the wait for
        // the wallet file included in the write's.
        tracing::debug!(
            inputs = inputs.len(),
            outputs = signed.proposal().outputs().len(),
            change = change.len(),
            opened_ms = opened.as_millis() as u64,
            written_ms = (started.elapsed() - opened).as_millis() as u64,
            "released change kept"
        );
        Ok(Paid {
            id: hex::encode(id.as_bytes()),
            payment: Payment::new(&url, &signed, &unlock).with_note(sealed_note),
            kept,
        })
    }

    /// Send `id` offered and signed again, its hub having forgotten the
    /// offer `release` was signed under: a hub deletes those left
    /// unreleased long. An honest hub can never release that signature
    /// now, its offer's salt gone, but one that kept it could: it is kept
    /// until the new one replaces it, and with the send if the new offer
    /// is refused, which leaves the send pending, and offered again as it
    /// was, unless its hub proves an input spent by another proposal.
    async fn offer_again<'k>(
        &self,
        url: &str,
        id: &ProposalId,
        offer: &Offer,
        release: &Release,
        keysets: impl Fn(&[u8; 32]) -> Option<&'k Keyset>,
    ) -> Result<Release, Error> {
        let signed = serde_json::to_string(release).map_err(invalid)?;
        self.sign_over(url, id, offer, keysets, Some(&signed)).await
    }

    /// The hub's offer for `offer`, signed and recorded: from then on the
    /// send is given up only once its hub proves an input spent otherwise
    /// ([`Self::spent_release`]). Refused, the send is given up: it holds
    /// no signature yet.
    async fn sign<'k>(
        &self,
        url: &str,
        id: &ProposalId,
        offer: &Offer,
        keysets: impl Fn(&[u8; 32]) -> Option<&'k Keyset>,
    ) -> Result<Release, Error> {
        self.sign_over(url, id, offer, keysets, None).await
    }

    /// [`Self::sign`], in place of the release `over` if given, signed
    /// under an offer its hub forgot.
    async fn sign_over<'k>(
        &self,
        url: &str,
        id: &ProposalId,
        offer: &Offer,
        keysets: impl Fn(&[u8; 32]) -> Option<&'k Keyset>,
        over: Option<&str>,
    ) -> Result<Release, Error> {
        let (proposal, witness) = offer.decode(&keysets).map_err(invalid)?;
        let keyset = keysets(proposal.keyset_id())
            .ok_or_else(|| Error::Invalid("a send under a keyset its hub no longer has".into()))?;
        progress::stage(if over.is_some() {
            "Renewing hub approval"
        } else {
            "Contacting the hub"
        });
        let grant = match self.post::<Offered>(url, licash_api::OFFER, offer).await {
            Ok(offered) => offered.decode().map_err(|p| unavailable(url, p))?,
            Err(Error::Refused { problem, .. }) => {
                let step = match over {
                    Some(_) => Step::Release,
                    None => Step::Offer,
                };
                return Err(self.refused(url, id, problem, step).await?);
            }
            Err(e) => return Err(e),
        };
        grant
            .verify(keyset, &proposal)
            .map_err(|e| unavailable(url, format!("its offer: {e}")))?;
        progress::stage("Signing payment");
        let signed =
            self.sign_as_owner(keyset, proposal, Authorization::Granted(Box::new(grant)))?;
        let release = serde_json::to_string(&Release::new(&signed, &witness)).map_err(invalid)?;
        // Another process may have signed it first: its signature stands.
        let (release, abandoned): (String, Option<String>) = self.store.write(|tx| {
            tx.execute(
                "UPDATE sends SET release = ?2
                 WHERE id = ?1 AND (release IS NULL OR release = ?3)
                    AND unlock IS NULL AND abandoned IS NULL",
                params![id.as_bytes(), release, over],
            )?;
            Ok(tx.query_row(
                "SELECT COALESCE(release, ''), abandoned FROM sends WHERE id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        if let Some(reason) = abandoned {
            return Err(Error::Abandoned {
                id: hex::encode(id.as_bytes()),
                reason,
            });
        }
        serde_json::from_str(&release).map_err(invalid)
    }

    /// The hub's unlock for the signed `release`, checked to open its
    /// grant, and whether it keeps the payment for its payee, asked to if
    /// `keep`. A hub that says an input is spent, or that it forgot its
    /// offer, is refused as such, for the caller to ask what it proves
    /// ([`Self::spent_release`]) or to offer it again. Any other refusal
    /// leaves it pending.
    async fn release(
        &self,
        url: &str,
        id: &ProposalId,
        release: &Release,
        keep: Option<licash_api::inbox::Keep>,
        keyset: &Keyset,
        grant: &Grant,
    ) -> Result<(Unlock, bool), Error> {
        let asked = keep.is_some();
        let release = licash_api::inbox::Release {
            release: release.clone(),
            keep,
        };
        progress::stage("Waiting for hub confirmation");
        let released = match self
            .post::<licash_api::inbox::Released>(url, licash_api::RELEASE, &release)
            .await
        {
            Ok(released) => released,
            // An input said spent, or its offer forgotten: the caller's.
            Err(Error::Refused { hub, problem })
                if matches!(problem.code, Code::Spent | Code::UnknownOffer) =>
            {
                return Err(Error::Refused { hub, problem });
            }
            Err(Error::Refused { problem, .. }) => {
                return Err(Error::Pending {
                    id: hex::encode(id.as_bytes()),
                    reason: format!("hub {url} refused its release: {problem}"),
                });
            }
            Err(e) => return Err(e),
        };
        let unlock = released
            .released
            .decode()
            .map_err(|p| unavailable(url, p))?;
        grant
            .verify_unlock(keyset, &unlock)
            .map_err(|e| unavailable(url, format!("its unlock: {e}")))?;
        if asked && !released.kept {
            self.learn_keeping(url).await;
        }
        Ok((unlock, asked && released.kept))
    }

    /// Learn what the hub at `url` asks to keep a payment, once it kept
    /// none asked though the wallet paid what its info, as kept, asks: kept
    /// of an earlier version, before the hub asked for anything, or before
    /// it asked more. Not when told to skip keeping, as then it keeps none
    /// by design. The payments after pay what it asks; this one is mailed
    /// or handed over as any not kept.
    async fn learn_keeping(&self, url: &str) {
        let skipped = self.unkept.load(std::sync::atomic::Ordering::Relaxed);
        let stale = match self.hub(url) {
            Ok((_, info)) => !skipped && payment_note::kept_by(&info),
            Err(_) => false,
        };
        if stale {
            if let Err(e) = self.refresh_info(url).await {
                tracing::info!(%url, "what the hub asks to keep a payment, not learned: {e}");
            }
        }
    }

    /// What the hub at `url` proves of the signed send `id` it refuses to
    /// release as spent, with `problem`. It holds her signature, so its
    /// word frees none of her notes:
    /// - the send released already, shown with its unlock: the release and
    ///   the unlock to finish it with, recorded (those of an offer it said
    ///   it forgot, [`Self::offer_again`], may be the ones it released);
    /// - an input spent otherwise, or claimed on Bitcoin: the send is
    ///   given up, as [`Self::refused`] gives one up, for its hub can
    ///   release it no more;
    /// - nothing: the send stays pending, its notes with it, as its hub
    ///   may release it yet.
    async fn spent_release(
        &self,
        url: &str,
        id: &ProposalId,
        sent: &Release,
        problem: Problem,
    ) -> Result<(Release, Unlock), Error> {
        let shown = self.spent_inputs(url, id).await;
        let released = shown.payments.iter().find(|(spend, _)| spend == id);
        if let Some((_, payment)) = released {
            let unlock: Unlock = (payment.unlock.0.as_slice().try_into())
                .map_err(|_| unavailable(url, "an unlock of another width"))?;
            // Its hub shows what it released; the witness is the one sent.
            let shown = Release {
                keyset: payment.keyset.clone(),
                signed: payment.signed.clone(),
                witness: sent.witness.clone(),
            };
            let release = serde_json::to_string(&shown).map_err(invalid)?;
            self.store.write(|tx| {
                tx.execute(
                    "UPDATE sends SET release = ?2
                     WHERE id = ?1 AND unlock IS NULL AND abandoned IS NULL",
                    params![id.as_bytes(), release],
                )?;
                Ok(())
            })?;
            return Ok((shown, unlock));
        }
        let gone = shown.elsewhere(id);
        if gone.is_empty() {
            return Err(Error::Pending {
                id: hex::encode(id.as_bytes()),
                reason: format!(
                    "hub {url} refused its release, proving no input spent by another: {problem}"
                ),
            });
        }
        Err(self.given_up(url, id, problem, Step::Release, &gone, &shown.locks)?)
    }

    /// Give payment `id` up on its hub's refusal `problem` of `step`, unless
    /// it went past it: its notes freed, but those the hub shows spent by
    /// another proposal dropped. The error to answer with.
    ///
    /// Of a signed send, only one whose hub forgot its offer and refuses
    /// it again ([`Self::offer_again`]), and proves an input spent by
    /// another proposal: its signature is kept, as its hub may have kept it
    /// too, and with no such proof the send stays pending. Of a lock, see
    /// [`Wallet::lock_refused`].
    pub(crate) async fn refused(
        &self,
        url: &str,
        id: &ProposalId,
        problem: Problem,
        step: Step,
    ) -> Result<Error, Error> {
        let shown = match problem.code == Code::Spent {
            true => self.spent_inputs(url, id).await,
            false => inquiry::Shown::default(),
        };
        let gone = shown.elsewhere(id);
        if step == Step::Release && gone.is_empty() {
            return Ok(Error::Pending {
                id: hex::encode(id.as_bytes()),
                reason: format!("hub {url} refused it again, which frees nothing: {problem}"),
            });
        }
        self.given_up(url, id, problem, step, &gone, &shown.locks)
    }

    /// [`Self::refused`], the notes `gone` shown spent by another proposal
    /// dropped, and the notes of `locks` the wallet's own, reserved to them.
    pub(crate) fn given_up(
        &self,
        url: &str,
        id: &ProposalId,
        problem: Problem,
        step: Step,
        gone: &[[u8; 64]],
        locks: &[(ProposalId, Vec<[u8; 64]>)],
    ) -> Result<Error, Error> {
        let reason = problem.to_string();
        if self.give_up(step, id, &reason, gone, locks)? {
            return Ok(Error::Refused {
                hub: url.to_owned(),
                problem,
            });
        }
        // Another process took it on, or gave it up, meanwhile.
        let abandoned: Option<String> = self
            .store
            .read(|c| Ok(c.query_row(step.abandoned(), [id.as_bytes()], |r| r.get(0))?))?;
        let id = hex::encode(id.as_bytes());
        Ok(match abandoned {
            Some(reason) => Error::Abandoned { id, reason },
            None => Error::Pending { id, reason },
        })
    }

    /// What its hub proves of the inputs of payment `id`: nothing if it
    /// cannot tell.
    async fn spent_inputs(&self, url: &str, id: &ProposalId) -> inquiry::Shown {
        let inputs = self.inputs_of(id);
        match inputs {
            Ok(inputs) => self.shown(url, &inputs).await,
            Err(e) => Err(e),
        }
        .unwrap_or_else(|e| {
            tracing::warn!(%url, error = %e, "cannot tell which notes are spent");
            inquiry::Shown::default()
        })
    }

    /// Give payment `id` up at `step`, unless it went past it, and free its
    /// notes but drop those `gone`, save those spent by one of the wallet's
    /// own `locks` under way, which are that lock's.
    fn give_up(
        &self,
        step: Step,
        id: &ProposalId,
        reason: &str,
        gone: &[[u8; 64]],
        locks: &[(ProposalId, Vec<[u8; 64]>)],
    ) -> Result<bool, Error> {
        let given_up = self.store.write(|tx| {
            let given_up = tx.execute(step.give_up(), params![id.as_bytes(), reason])? == 1;
            if given_up {
                let locked = |y: &[u8; 64]| locks.iter().any(|(_, ys)| ys.contains(y));
                for y in gone.iter().filter(|y| !locked(y)) {
                    // Or a recovery's that took it from the payment: what
                    // it claims of it is the hub's to answer.
                    tx.execute(
                        "UPDATE notes SET gone_at = ?3
                         WHERE id = ?1 AND (spent_by = ?2 OR spent_kind = ?4) AND gone_at IS NULL",
                        params![y, id.as_bytes(), now(), Spender::Recovery.name()],
                    )?;
                }
                tx.execute(
                    "UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_by = ?1",
                    [id.as_bytes()],
                )?;
                for (lock, ys) in locks.iter().filter(|(lock, _)| lock != id) {
                    inquiry::reserve_for_lock(tx, lock, ys)?;
                }
            }
            Ok(given_up)
        })?;
        if given_up {
            let id = hex::encode(id.as_bytes());
            tracing::warn!(%id, reason, gone = gone.len(), "payment given up");
        }
        Ok(given_up)
    }

    /// Finish every payment under way, or give up those their hubs refuse,
    /// and take every lock, invoice and swap under way on. A payment of the
    /// wallet's notes to itself ([`Wallet::refresh`], [`Wallet::reshape`])
    /// is finished too, and is no payment made.
    pub async fn resume(&self) -> Result<Resumed, Error> {
        let ids: Vec<([u8; 32], bool)> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, maintenance FROM sends
                 WHERE done_at IS NULL AND abandoned IS NULL
                 ORDER BY created_at",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut resumed = Resumed::default();
        for (id, maintenance) in ids {
            let key = hex::encode(id);
            match self.advance(&ProposalId::from_bytes(id)).await {
                Ok(paid) if !maintenance => resumed.paid.push(paid),
                Ok(_) => {}
                Err(Error::Refused { problem, .. }) => {
                    resumed.abandoned.push((key, problem.to_string()));
                }
                Err(Error::Abandoned { reason, .. }) => resumed.abandoned.push((key, reason)),
                Err(Error::Pending { reason, .. }) => resumed.pending.push((key, reason)),
                Err(e) => resumed.pending.push((key, e.to_string())),
            }
        }
        self.take_up_given_up_locks().await?;
        let ids: Vec<[u8; 32]> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM locks
                 WHERE abandoned IS NULL AND id NOT IN (SELECT id FROM lock_settlements)
                 ORDER BY created_at",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        for id in ids {
            let key = hex::encode(id);
            match self.advance_lock(&ProposalId::from_bytes(id), None).await {
                Ok(lock) => resumed.locks.push(lock),
                Err(Error::Refused { problem, .. }) => {
                    resumed.abandoned.push((key, problem.to_string()));
                }
                Err(Error::Abandoned { reason, .. }) => resumed.abandoned.push((key, reason)),
                Err(Error::Pending { reason, .. }) => resumed.pending.push((key, reason)),
                Err(e) => resumed.pending.push((key, e.to_string())),
            }
        }
        let owed: Vec<[u8; 32]> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM owed_tx_locks WHERE settled IS NULL ORDER BY created_at",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        for id in owed {
            let key = hex::encode(id);
            if let Err(e) = self.follow_owed_tx_lock(&key).await {
                resumed.pending.push((key, e.to_string()));
            }
        }
        for hash in self.open_invoices()? {
            match self.advance_invoice(&hash).await {
                Ok(invoice) => resumed.invoices.push(invoice),
                Err(Error::Pending { reason, .. }) => {
                    resumed.pending.push((hex::encode(hash), reason));
                }
                Err(e) => resumed.pending.push((hex::encode(hash), e.to_string())),
            }
        }
        for hash in self.open_deposits()? {
            match self.advance_deposit(&hash).await {
                Ok(deposit) => resumed.deposits.push(deposit),
                Err(Error::Pending { reason, .. }) => {
                    resumed.pending.push((hex::encode(hash), reason));
                }
                Err(e) => resumed.pending.push((hex::encode(hash), e.to_string())),
            }
        }
        for hash in self.open_swaps()? {
            match self.advance_swap(&hash).await {
                Ok(swap) => resumed.swaps.push(swap),
                Err(Error::Pending { reason, .. }) => {
                    resumed.pending.push((hex::encode(hash), reason));
                }
                Err(e) => resumed.pending.push((hex::encode(hash), e.to_string())),
            }
        }
        Ok(resumed)
    }

    /// Finish the payment `id` under way, as [`Wallet::resume`] does each:
    /// given up if its hub refuses it.
    pub async fn finish_send(&self, id: &str) -> Result<Paid, Error> {
        self.advance(&payment_id(id)?).await
    }

    /// Give up the payment `id`, not signed yet, and free its notes: for a
    /// hub gone for good. A signed payment its hub may have released.
    pub fn abandon(&self, id: &str) -> Result<(), Error> {
        let id = payment_id(id)?;
        if self.give_up(Step::Offer, &id, "abandoned by its owner", &[], &[])? {
            return Ok(());
        }
        Err(Error::Invalid(
            "not a payment under way and unsigned: its hub may have released it".into(),
        ))
    }

    /// The payment `id`, once done, to hand its payee again.
    pub fn payment(&self, id: &str) -> Result<Payment, Error> {
        let key = id;
        let id = payment_id(id)?;
        type Row = (
            i64,
            String,
            Option<String>,
            Option<[u8; 32]>,
            Option<String>,
        );
        let row: Option<Row> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT s.hub, r.url, s.release, s.unlock, s.abandoned
                 FROM sends s JOIN reach r ON r.hub = s.hub WHERE s.id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?)
        })?;
        let (hub, url, release, unlock, abandoned) =
            row.ok_or_else(|| Error::UnknownPayment(key.to_owned()))?;
        let note = self.store.read(|c| payment_note::sealed(c, &id))?;
        let id = hex::encode(id.as_bytes());
        let (release, unlock) = match (release, unlock, abandoned) {
            (_, _, Some(reason)) => return Err(Error::Abandoned { id, reason }),
            (Some(release), Some(unlock), None) => (release, unlock),
            _ => {
                let reason = "under way".into();
                return Err(Error::Pending { id, reason });
            }
        };
        let release: Release = serde_json::from_str(&release).map_err(invalid)?;
        let keysets = self.keysets(hub)?;
        let (signed, _) = release
            .decode(|id| keysets.iter().find(|k| k.id() == id))
            .map_err(invalid)?;
        let payment = Payment::new(&url, &signed, &unlock);
        Ok(payment.with_note(note.map(|(sealed, _)| sealed)))
    }

    /// The signed spend of the payment `id` with its witness, as its hub
    /// is asked to release it: for a hub that takes a payment to itself
    /// as the price of a service (a setup's check) and releases it then.
    /// The witness is the payer's alone: never hand it to a payee, who
    /// has [`Wallet::payment`].
    pub fn payment_release(&self, id: &str) -> Result<Release, Error> {
        let key = id;
        let id = payment_id(id)?;
        let row: Option<(Option<String>, Option<String>)> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT release, abandoned FROM sends WHERE id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let (release, abandoned) = row.ok_or_else(|| Error::UnknownPayment(key.to_owned()))?;
        let id = hex::encode(id.as_bytes());
        match (release, abandoned) {
            (_, Some(reason)) => Err(Error::Abandoned { id, reason }),
            (Some(release), None) => serde_json::from_str(&release).map_err(invalid),
            (None, None) => Err(Error::Pending {
                id,
                reason: "under way".into(),
            }),
        }
    }

    /// The payments made, newest first.
    pub fn sends(&self) -> Result<Vec<Sent>, Error> {
        self.sends_under(None)
    }

    /// The payment made under `key` ([`Wallet::pay_code_keyed`]), if one
    /// was: where it stands decides what its payer does, whatever the call
    /// that made it returned.
    pub fn sent_by_key(&self, key: &[u8; 32]) -> Result<Option<Sent>, Error> {
        Ok(self.sends_under(Some(key))?.pop())
    }

    /// The payments made, latest first: those under `key` only if given.
    fn sends_under(&self, key: Option<&[u8; 32]>) -> Result<Vec<Sent>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT s.id, r.url, s.payee, s.amount, s.fee, s.release IS NOT NULL,
                    s.done_at IS NOT NULL, s.abandoned, s.created_at, s.maintenance,
                    h.info, s.key IS NOT NULL
                 FROM sends s JOIN reach r ON r.hub = s.hub JOIN hubs h ON h.id = s.hub
                 WHERE ?1 IS NULL OR s.key = ?1
                 ORDER BY s.created_at DESC, s.rowid DESC",
            )?;
            let rows = stmt.query_map([key], |r| {
                let state = match (r.get::<_, Option<String>>(7)?, r.get(6)?, r.get(5)?) {
                    (Some(reason), _, _) => State::Abandoned(reason),
                    (None, true, _) => State::Done,
                    (None, false, true) => State::Signed,
                    (None, false, false) => State::Offered,
                };
                Ok((
                    r.get::<_, [u8; 32]>(0)?,
                    r.get(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    state,
                    r.get(8)?,
                    r.get::<_, bool>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, bool>(11)?,
                ))
            })?;
            rows.map(|row| {
                let (id, hub, payee, amount, fee, state, created_at, maintenance, info, keyed) =
                    row?;
                let payee = Address::from_bytes(&payee)?;
                let dust_donation = amount == 0
                    && serde_json::from_str::<Info>(&info).is_ok_and(|info| info.address == payee);
                Ok(Sent {
                    id: hex::encode(id),
                    hub,
                    payee,
                    amount: msat(amount),
                    fee: msat(fee),
                    state,
                    created_at,
                    maintenance,
                    paid_hub: maintenance && keyed,
                    dust_donation,
                })
            })
            .collect()
        })
    }
}

/// Payments taken and checking.
impl<T: Transport> Wallet<T> {
    /// Take `payment`: keep the notes it pays this wallet, its unlock
    /// checked to open them. It must be under a keyset of a hub added
    /// here, not only visited, as the wallet takes no hub's notes unasked.
    pub fn receive(&self, payment: &Payment) -> Result<Received, Error> {
        progress::stage("Verifying payment");
        let opened = self.open_payment(payment)?;
        self.keep(
            &opened.keyset,
            opened.url,
            opened.signed.proposal(),
            &opened.ours,
            payment.note.as_ref(),
            None,
            false,
        )
    }

    /// [`Wallet::receive`] of a payment collected, from a mailbox say:
    /// none if it pays less than [`Wallet::collect_minimum`], untaken.
    pub fn collect(&self, payment: &Payment) -> Result<Option<Received>, Error> {
        let opened = self.open_payment(payment)?;
        if !opened.ours.is_empty() && opened.amount()? < self.collect_minimum() {
            return Ok(None);
        }
        let proposal = opened.signed.proposal();
        let note = payment.note.as_ref();
        let ours = &opened.ours;
        Some(self.keep(
            &opened.keyset,
            opened.url.clone(),
            proposal,
            ours,
            note,
            None,
            false,
        ))
        .transpose()
    }

    /// What taking `payment` would pay this wallet, and its id, as
    /// [`Wallet::receive`] would take it, taking nothing: so that a payee
    /// may refuse it untaken, its payer free to hand it over again.
    pub fn preview_payment(&self, payment: &Payment) -> Result<(String, Msat), Error> {
        let opened = self.open_payment(payment)?;
        if opened.ours.is_empty() {
            return Err(Error::PaysNothing);
        }
        let amount = opened.amount()?;
        let id = hex::encode(opened.signed.proposal().id().as_bytes());
        Ok((id, amount))
    }

    /// [`Wallet::receive`], or what it took of `payment` if it did already:
    /// the same receipt however often it is given, its note kept if it
    /// came with one now.
    pub fn receive_once(&self, payment: &Payment) -> Result<Received, Error> {
        match self.receive(payment) {
            Err(Error::AlreadyReceived) => {}
            received => return received,
        }
        let opened = self.open_payment(payment)?;
        let pid = opened.signed.proposal().id();
        let kept: Option<(i64, i64)> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT amount, received_at FROM receipts WHERE id = ?1",
                [pid.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let (amount, received_at) = kept.ok_or(Error::AlreadyReceived)?;
        Ok(Received {
            id: hex::encode(pid.as_bytes()),
            hub: opened.url,
            amount: msat(amount),
            received_at,
        })
    }

    /// The notes `payment` pays this wallet, opened, under a keyset of a
    /// hub added here.
    fn open_payment(&self, payment: &Payment) -> Result<Opened, Error> {
        let id: [u8; 32] = payment.keyset.0.as_slice().try_into().map_err(invalid)?;
        let known: Option<(Vec<u8>, String)> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT k.bytes, r.url FROM keysets k
                 JOIN hubs h ON h.id = k.hub AND h.trusted = 1
                 JOIN reach r ON r.hub = k.hub
                 WHERE k.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let Some((keyset, url)) = known else {
            return Err(match self.trusts(&payment.hub)? {
                true => Error::ForeignKeyset(payment.hub.clone()),
                false => Error::UnknownHub(payment.hub.clone()),
            });
        };
        let keyset = Keyset::from_bytes(&keyset)?;
        let (signed, unlock) = payment
            .decode(|id| (id == keyset.id()).then_some(&keyset))
            .map_err(invalid)?;
        let ours = self.opened_outputs(&keyset, &signed, &unlock)?;
        Ok(Opened {
            keyset,
            url,
            signed,
            ours,
        })
    }

    /// Whether `url` is one of a hub added: false for a hub only visited,
    /// or for what is no hub URL.
    fn trusts(&self, url: &str) -> Result<bool, Error> {
        let Ok(url) = hub_url(url) else {
            return Ok(false);
        };
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM hub_urls u JOIN hubs h ON h.id = u.hub
                 WHERE u.url = ?1 AND h.trusted = 1)",
                [url],
                |r| r.get(0),
            )?)
        })
    }

    /// Keep the notes `ours` of `proposal` paid this wallet, with a
    /// receipt: unless they are kept already, under the one-time `owner`
    /// they were paid to, if one. What its payer's sealed `note` says is
    /// kept either way, if anything. `known_to_hub` if their hub knows
    /// their amounts ([`Wallet::refresh`]).
    #[allow(clippy::too_many_arguments)]
    fn keep(
        &self,
        keyset: &Keyset,
        url: String,
        proposal: &Proposal,
        ours: &[(licash::address::Received, Note)],
        note: Option<&licash_api::Hex>,
        owner: Option<u32>,
        known_to_hub: bool,
    ) -> Result<Received, Error> {
        if ours.is_empty() {
            return Err(Error::PaysNothing);
        }
        let (pid, ephemeral) = (proposal.id(), proposal.ephemeral());
        let received_at = now();
        let amount = self.store.write(|tx| {
            let (mut amount, mut reused) = (Msat::ZERO, false);
            for (r, note) in ours {
                let kept = insert_note(
                    tx,
                    keyset,
                    note,
                    &pid,
                    &ephemeral,
                    r.branch,
                    r.position,
                    known_to_hub,
                );
                match kept {
                    // A hub's notes are of any amount: their sum past what
                    // a u64 holds is no payment's.
                    Ok(true) => {
                        receive_owners::record_note(tx, &note.message().to_bytes(), owner)?;
                        amount = amount
                            .checked_add(note.amount())
                            .ok_or_else(|| Error::Invalid("a payment's amount overflows".into()))?;
                    }
                    Ok(false) => {}
                    // Not taken: the rest of the payment is.
                    Err(Error::Reused) => reused = true,
                    Err(e) => return Err(e),
                }
            }
            if amount.is_zero() {
                return Err(if reused {
                    Error::Reused
                } else {
                    Error::AlreadyReceived
                });
            }
            tx.execute(
                "INSERT INTO receipts (id, keyset, amount, received_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT DO NOTHING",
                params![pid.as_bytes(), keyset.id(), sql(amount)?, received_at],
            )?;
            Ok(amount)
        });
        if matches!(amount, Ok(_) | Err(Error::AlreadyReceived)) {
            self.keep_note(proposal, note);
        }
        let amount = amount?;
        let id = hex::encode(pid.as_bytes());
        tracing::info!(%id, %amount, "received");
        Ok(Received {
            id,
            hub: url,
            amount,
            received_at,
        })
    }

    /// The notes the payment, lock or receipt `id` (in hex) spent, and
    /// those it made the wallet's, the largest first: none of either if it
    /// is none of the wallet's.
    pub fn operation_notes(&self, id: &str) -> Result<OperationNotes, Error> {
        let id = payment_id(id)?;
        self.store.read(|c| {
            let of = |column: &str| -> Result<Vec<NoteRecord>, Error> {
                let mut stmt = c.prepare(&format!(
                    "SELECT n.id, r.url, n.amount, n.proposal, n.spent_by, n.known_to_hub,
                        n.gone_at IS NOT NULL, n.added_at
                     FROM notes n JOIN keysets k ON k.id = n.keyset JOIN reach r ON r.hub = k.hub
                     WHERE n.{column} = ?1 ORDER BY n.amount DESC, n.added_at, n.id"
                ))?;
                let rows = stmt.query_map([id.as_bytes()], |r| {
                    Ok(NoteRecord {
                        id: hex::encode(r.get::<_, Vec<u8>>(0)?),
                        hub: r.get(1)?,
                        amount: msat(r.get::<_, i64>(2)?),
                        made_by: hex::encode(r.get::<_, Vec<u8>>(3)?),
                        spent_by: r.get::<_, Option<Vec<u8>>>(4)?.map(hex::encode),
                        known_to_hub: r.get(5)?,
                        gone: r.get(6)?,
                        added_at: r.get(7)?,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            };
            Ok(OperationNotes {
                spent: of("spent_by")?,
                made: of("proposal")?,
            })
        })
    }

    /// What the notes the payment or lock `id` (in hex) spent pay: its
    /// payee, its hub's fee and what the wallet keeps. A lock refunded pays
    /// its hub's refund fee and the rest back; one not settled yet, what it
    /// pays if paid. None for a receipt, for anything spending none of the
    /// wallet's notes, or once given up.
    pub fn operation_parts(&self, id: &str) -> Result<Vec<Part>, Error> {
        let id = payment_id(id)?;
        self.store.read(|c| {
            let id = id.as_bytes();
            let sum = |column: &str| -> rusqlite::Result<Msat> {
                let sql = format!("SELECT COALESCE(SUM(amount), 0) FROM notes WHERE {column} = ?1");
                Ok(msat(c.query_row(&sql, [id], |r| r.get::<_, i64>(0))?))
            };
            let spent = sum("spent_by")?;
            if spent.is_zero() {
                return Ok(Vec::new());
            }
            let row = |r: &rusqlite::Row| -> rusqlite::Result<_> {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    msat(r.get::<_, i64>(1)?),
                    msat(r.get::<_, i64>(2)?),
                    r.get::<_, Option<String>>(3)?,
                ))
            };
            let of = |table: &str| {
                let sql = match table {
                    "locks" => {
                        "SELECT l.payee, l.amount, l.fee, s.branch FROM locks l
                         LEFT JOIN lock_settlements s ON s.id = l.id
                         WHERE l.id = ?1 AND l.abandoned IS NULL"
                    }
                    _ => {
                        "SELECT payee, amount, fee, NULL FROM sends
                         WHERE id = ?1 AND abandoned IS NULL"
                    }
                };
                c.query_row(sql, [id], row).optional()
            };
            let operation = match of("sends")? {
                Some(send) => Some(send),
                None => of("locks")?,
            };
            let Some((payee, amount, fee, settled)) = operation else {
                return Ok(Vec::new());
            };
            let shares = match settled.as_deref() {
                // The refund branch: what came back is known, the rest the fee.
                Some("refund") => {
                    let kept = sum("proposal")?;
                    vec![
                        (PartTo::Hub, spent.saturating_sub(kept)),
                        (PartTo::Kept, kept),
                    ]
                }
                _ => vec![
                    (PartTo::Payee(Address::from_bytes(&payee)?), amount),
                    (PartTo::Hub, fee),
                    (PartTo::Kept, spent.saturating_sub(amount + fee)),
                ],
            };
            Ok(shares
                .into_iter()
                .filter(|(_, amount)| !amount.is_zero())
                .map(|(to, amount)| Part { to, amount })
                .collect())
        })
    }

    /// The payments taken, newest first.
    pub fn receipts(&self) -> Result<Vec<Received>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT p.id, r.url, p.amount, p.received_at
                 FROM receipts p JOIN keysets k ON k.id = p.keyset JOIN reach r ON r.hub = k.hub
                 ORDER BY p.received_at DESC, p.rowid DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(Received {
                    id: hex::encode(r.get::<_, [u8; 32]>(0)?),
                    hub: r.get(1)?,
                    amount: msat(r.get::<_, i64>(2)?),
                    received_at: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The offer of `proposal`, spending the wallet's `notes`, with its
    /// `witness`, signed by each note's hold key: its owner's, which no one
    /// else knowing the notes, their payer say, can have its hub refuse
    /// ([`licash::offer`]).
    fn offer_of(
        &self,
        keyset: &Keyset,
        proposal: &Proposal,
        witness: &SpendWitness,
        notes: &[Note],
    ) -> Result<Offer, Error> {
        let id = proposal.id();
        let holds = self.store.read(|c| {
            notes
                .iter()
                .map(|note| {
                    let held = held(c, keyset, &note.message().to_bytes())?;
                    let key = self.hold_key_of(&held)?;
                    Ok(licash::offer::sign(&id, note.message(), &key)?)
                })
                .collect::<Result<Vec<_>, Error>>()
        })?;
        Ok(Offer::held(proposal, witness, &holds))
    }

    /// `proposal`, spending the wallet's notes, signed by their owner.
    fn sign_as_owner(
        &self,
        keyset: &Keyset,
        proposal: Proposal,
        authorization: Authorization,
    ) -> Result<SignedProposal, Error> {
        let owners = self.store.read(|c| {
            (proposal.inputs().iter())
                .map(|message| {
                    let held = held(c, keyset, &message.to_bytes())?;
                    Ok(self
                        .derivation(&held)?
                        .ownership()
                        .owner_secret(self.owner_keys(held.owner)?.spend_secret())?)
                })
                .collect::<Result<Vec<_>, Error>>()
        })?;
        Ok(SignedProposal::sign(
            keyset,
            proposal,
            authorization,
            &owners,
        )?)
    }

    /// The derivation of a held note, under the owner it is held under.
    fn derivation(&self, held: &Held) -> Result<Derivation, Error> {
        Ok(self.owner_keys(held.owner)?.scan_key().derive(
            &held.ephemeral,
            held.note.amount(),
            held.branch,
            held.position as usize,
        )?)
    }

    /// The hold key of a held note, under the owner it is held under.
    fn hold_key_of(&self, held: &Held) -> Result<licash::crypto::ScalarBytes, Error> {
        Ok(self
            .derivation(held)?
            .hold_key(self.owner_keys(held.owner)?.hold_root())?)
    }

    /// The outputs of `proposal`, in both branches, that pay this wallet
    /// an amount, as its scan key recognizes them
    /// ([`licash::address::ScanKey::receive`]).
    fn received(
        &self,
        keyset: &Keyset,
        proposal: &Proposal,
        owner: Option<u32>,
    ) -> Result<Vec<licash::address::Received>, Error> {
        let keys = self.owner_keys(owner)?;
        let mut received = keys.scan_key().receive(keyset, proposal)?;
        received.retain(|r| !r.derivation.amount().is_zero());
        Ok(received)
    }

    /// The notes the payment `id` takes: those it holds, and, of a send,
    /// those its offer spends that a recovery took from it.
    pub(crate) fn inputs_of(&self, id: &ProposalId) -> Result<Vec<[u8; 64]>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare("SELECT id FROM notes WHERE spent_by = ?1 ORDER BY id")?;
            let rows = stmt.query_map([id.as_bytes()], |r| r.get(0))?;
            let mut ids: Vec<[u8; 64]> = rows.collect::<Result<_, _>>()?;
            let offer: Option<String> = c
                .query_row(
                    "SELECT offer FROM sends WHERE id = ?1",
                    [id.as_bytes()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(offer) = offer {
                ids.extend(claims::send_inputs(&offer)?);
                ids.sort_unstable();
                ids.dedup();
            }
            Ok(ids)
        })
    }

    /// The outputs of the granted `signed` that pay this wallet, opened
    /// with its `unlock` into notes: those of an amount, and no other.
    fn opened_outputs(
        &self,
        keyset: &Keyset,
        signed: &SignedProposal,
        unlock: &Unlock,
    ) -> Result<Vec<(licash::address::Received, Note)>, Error> {
        self.received(keyset, signed.proposal(), None)?
            .into_iter()
            .map(|r| {
                let note = signed.open_granted_output(
                    keyset,
                    r.position as usize,
                    &r.derivation,
                    unlock,
                )?;
                Ok((r, note))
            })
            .collect()
    }
}

/// What a payment is, as the wallet records it with its proposal.
struct Sending<'a> {
    payee: Address,
    amount: Msat,
    /// Asked to be kept by its hub, then mailed ([`delivery`]).
    delivered: Option<Option<[u8; 32]>>,
    key: Option<[u8; 32]>,
    note: Option<&'a PaymentNote>,
    /// A payment of the wallet's notes to itself ([`Wallet::refresh`],
    /// [`Wallet::reshape`]): none made.
    maintenance: bool,
}

/// What spends a note: the kind of the id its `spent_by` holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spender {
    Send,
    Lock,
    /// The recovery of a contract, which claims it.
    Recovery,
}

impl Spender {
    fn name(self) -> &'static str {
        match self {
            Spender::Send => "send",
            Spender::Lock => "lock",
            Spender::Recovery => "recovery",
        }
    }
}

/// Take the notes `ids` for payment `id`, which `by` says what is: none
/// taken if another payment took one meanwhile.
fn take(tx: &Transaction<'_>, id: &ProposalId, by: Spender, ids: &[[u8; 64]]) -> Result<(), Error> {
    for note in ids {
        exports::frozen(tx, note)?;
        let taken = tx.execute(
            "UPDATE notes SET spent_by = ?1, spent_kind = ?3
             WHERE id = ?2 AND spent_by IS NULL AND gone_at IS NULL",
            params![id.as_bytes(), note, by.name()],
        )?;
        if taken != 1 {
            return Err(Error::NoteTaken);
        }
    }
    Ok(())
}

/// [`Wallet::keeping_fee`] of the wallet that `skipped` keeping or not.
fn keeping_of(info: &Info, skipped: bool) -> Msat {
    match info.keeping {
        Some(keeping) if !skipped => keeping.min_fee,
        _ => Msat::ZERO,
    }
}

/// The outputs of one branch of a spend, and their openings, in the order
/// of the outputs.
struct Made {
    outputs: Vec<Output>,
    openings: Vec<Opening>,
    /// The index among `parts` of the one each output pays.
    order: Vec<usize>,
}

/// The outputs of `branch` paying each of `parts` its amount, under
/// `keyset`, derived from `ephemeral`: in random order, so that their
/// order tells no one whose they are.
fn outputs(
    keyset: &Keyset,
    ephemeral: &Ephemeral,
    branch: Branch,
    parts: &[(Address, Msat)],
) -> Result<Made, Error> {
    let mut order: Vec<usize> = (0..parts.len()).collect();
    for last in (1..order.len()).rev() {
        order.swap(last, (OsRng.next_u64() % (last as u64 + 1)) as usize);
    }
    let (mut outputs, mut openings) = (Vec::new(), Vec::new());
    for (position, &part) in order.iter().enumerate() {
        let (to, amount) = &parts[part];
        let derivation = ephemeral.derive(to, *amount, branch, position)?;
        outputs.push(Output::from_derivation(keyset, &derivation)?);
        openings.push(derivation.opening().clone());
    }
    Ok(Made {
        outputs,
        openings,
        order,
    })
}

/// The witness of `proposal`, which spends `inputs`, paying the outputs
/// opened by `openings`: the payment's branch's, then the refund's.
fn prove(
    keyset: &Keyset,
    proposal: &Proposal,
    inputs: &[Note],
    openings: &[Opening],
) -> Result<SpendWitness, Error> {
    let shown = inputs
        .iter()
        .map(Note::to_value)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SpendWitness::prove(keyset, proposal, &shown, openings)?)
}

/// A note the wallet holds, as [`Held`], of `keyset`.
fn held(c: &Connection, keyset: &Keyset, id: &[u8]) -> Result<Held, Error> {
    let (amount, blinding, issuance, ephemeral, branch, position): (
        i64,
        [u8; 32],
        Vec<u8>,
        [u8; 33],
        i64,
        u32,
    ) = c.query_row(
        "SELECT amount, blinding, issuance, ephemeral, branch, position
         FROM notes WHERE id = ?1 AND keyset = ?2",
        params![id, keyset.id()],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )?;
    Ok(Held {
        note: Note::from_compact_bytes(
            keyset,
            &Message::from_bytes(id)?,
            msat(amount),
            &ScalarBytes(blinding),
            &issuance,
        )?,
        ephemeral: Point(ephemeral),
        branch: match branch {
            0 => Branch::Pay,
            _ => Branch::Refund,
        },
        position,
        owner: receive_owners::note_owner(c, id)?,
    })
}

/// Keep `note`, made at `position` of `branch` of proposal `proposal`
/// with ephemeral key `ephemeral`, as one `known_to_hub` if its hub knows
/// its amount. False if it is kept already by that proposal;
/// [`Error::Reused`], and nothing kept, if the wallet held its identity
/// before, spent or not, from another.
#[allow(clippy::too_many_arguments)]
fn insert_note(
    tx: &Transaction<'_>,
    keyset: &Keyset,
    note: &Note,
    proposal: &ProposalId,
    ephemeral: &Point,
    branch: Branch,
    position: u32,
    known_to_hub: bool,
) -> Result<bool, Error> {
    let branch = match branch {
        Branch::Pay => 0,
        Branch::Refund => 1,
    };
    let id = note.message().to_bytes();
    let inserted = tx.execute(
        "INSERT INTO notes (id, keyset, amount, blinding, issuance, proposal, ephemeral, branch,
            position, known_to_hub, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT DO NOTHING",
        params![
            id,
            keyset.id(),
            sql(note.amount())?,
            note.blinding().0,
            note.to_compact_bytes(),
            proposal.as_bytes(),
            ephemeral.0,
            branch,
            position,
            known_to_hub,
            now()
        ],
    )?;
    if inserted == 1 {
        return Ok(true);
    }
    let by: Vec<u8> = tx.query_row("SELECT proposal FROM notes WHERE id = ?1", [id], |r| {
        r.get(0)
    })?;
    match by == proposal.as_bytes() {
        true => Ok(false),
        false => Err(Error::Reused),
    }
}

fn payment_id(id: &str) -> Result<ProposalId, Error> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(id, &mut bytes)
        .map_err(|_| Error::Invalid(format!("not a payment id: {id}")))?;
    Ok(ProposalId::from_bytes(bytes))
}

fn unavailable(hub: &str, reason: impl std::fmt::Display) -> Error {
    Error::Unavailable {
        hub: hub.to_owned(),
        reason: reason.to_string(),
    }
}

/// A hub's URL as the wallet keys it: http or https, no trailing slash.
fn hub_url(url: &str) -> Result<String, Error> {
    let url = url.trim().trim_end_matches('/');
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url.contains(char::is_whitespace)
    {
        return Err(Error::Invalid(format!("not a hub URL: {url}")));
    }
    Ok(url.to_owned())
}

/// The hub URL `url`, of plain HTTP, over HTTPS instead: not of an onion
/// service, which Tor authenticates already.
fn secure_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let host = rest.split(['/', ':']).next().unwrap_or(rest);
    (!host.ends_with(".onion")).then(|| format!("https://{rest}"))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// A task that yields a few times, counting those under way at once.
    async fn counted(under_way: &AtomicUsize, most: &AtomicUsize, fails: bool) -> Result<u8, u8> {
        let now = under_way.fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(now, Ordering::SeqCst);
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        under_way.fetch_sub(1, Ordering::SeqCst);
        if fails {
            Err(1)
        } else {
            Ok(1)
        }
    }

    #[tokio::test]
    async fn each_runs_with_at_most_so_many_under_way() {
        let (under_way, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let ran = each_at_most(4, 0..11, |_| counted(&under_way, &most, false));
        assert_eq!(ran.await, Ok(vec![1; 11]));
        assert_eq!(most.load(Ordering::SeqCst), 4);
        let none = each_at_most(4, 0..0, |_| counted(&under_way, &most, false));
        assert_eq!(none.await, Ok(vec![]));
    }

    #[tokio::test]
    async fn none_starts_once_one_failed_those_under_way_finishing() {
        let (under_way, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let started = AtomicUsize::new(0);
        let ran = each_at_most(2, 0..10, |i| {
            started.fetch_add(1, Ordering::SeqCst);
            counted(&under_way, &most, i == 2)
        });
        assert_eq!(ran.await, Err(1));
        // 0 and 1 done, then 2 failed with 3 under way, which finished.
        assert_eq!(started.load(Ordering::SeqCst), 4);
        assert_eq!(under_way.load(Ordering::SeqCst), 0);
    }
}
