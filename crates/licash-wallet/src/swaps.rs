//! Swaps of notes at one hub for notes at another, through a swap provider
//! ([`licash_api::swaps`]).
//!
//! A swap of notes is of point locks only: the provider and both hubs name
//! `point-locks`, or the swap is refused before anything is locked. The
//! wallet draws a scalar `t` and a tweak `d`, records both with the swap
//! before it locks the amount and the provider's fee to the provider at hub
//! `from` under the point of `t`, and asks the provider with `d` to lock the
//! amount at hub `to` under the point of `t + d`. Once the provider did, the
//! wallet checks that lock and claims it with `t + d`, which shows the
//! provider `t` to claim its own lock in turn: the two hubs see unrelated
//! points, and the swap's id here is the x coordinate of the first. If the
//! provider never locks, the wallet's lock is refunded once expired, as
//! [`Wallet::resume`] follows it.
//!
//! The provider is asked to lock to a one-time address of the wallet's, one
//! for each swap, never the address it reuses: it sees the point, the
//! amount and the timing of its lock, and nothing that links two swaps to
//! one wallet. The address is derived from the seed and a number stored
//! with the swap (`receive_owners`), so a retry asks the same one and a
//! restored wallet derives it again.
//!
//! The wallet claims the provider's lock as a point lock is claimed
//! ([`Wallet::claim_seen`]): where a contract of its is at the hub, as that
//! contract protects it ([`Wallet::guard_point_locks`]); where none is, on
//! trust in the hub, as a hash lock is.

use licash::{
    amount::Msat,
    crypto::{generator_mul, random_scalar, Point, ScalarBytes},
    spend::ProposalId,
};
use licash_api::{
    swaps::{self, State as Theirs},
    Code, Info, FEATURE_POINT_LOCKS,
};
use rusqlite::{params, OptionalExtension, Row};
use std::{sync::PoisonError, time::Duration};

use crate::{
    both, hub_url,
    locks::{Condition, Pays},
    market::{self, Outcome},
    now, sql, unavailable, Error, LockState, Transport, Wallet, PROTECTED_MARGIN,
};

/// Blocks the provider's lock leaves the wallet to claim it, beyond the
/// provider's margin: the wallet's lock expires no later, so that its notes
/// return soon if the provider never locks.
pub const SWAP_WINDOW: u32 = 24;

/// How long an app keeping providers warm keeps their terms for quotes
/// ([`Wallet::keep_terms`]): longer than it waits between asking them
/// (every few minutes), shorter than a provider's terms are worth trusting.
pub const TERMS_FRESH: Duration = Duration::from_secs(10 * 60);

/// The most bytes a provider's terms are read from: an answer of more is
/// unavailable, whatever it holds, and nothing of it is kept.
pub const TERMS_MAX_BYTES: usize = 128 * 1024;

/// The most providers whose terms are kept at once: the oldest asked go.
const TERMS_KEPT: usize = 64;

/// The most bytes of terms kept at once, a provider's URL and its answer
/// counted: the oldest asked go.
const TERMS_KEPT_BYTES: usize = 4 * 1024 * 1024;

/// The terms swap providers answered, by URL: at most [`TERMS_KEPT`] of
/// them, and [`TERMS_KEPT_BYTES`] between them, whoever asks.
#[derive(Default)]
pub(crate) struct KeptTerms {
    by_url: std::collections::HashMap<String, Kept>,
    bytes: usize,
}

struct Kept {
    info: swaps::Info,
    at: web_time::Instant,
    cost: usize,
}

impl KeptTerms {
    /// The terms of `url` answered within `fresh`.
    fn fresh(&self, url: &str, fresh: Duration) -> Option<swaps::Info> {
        let kept = self.by_url.get(url).filter(|k| k.at.elapsed() < fresh)?;
        Some(kept.info.clone())
    }

    /// Every terms answered within `fresh`.
    fn all_fresh(&self, fresh: Duration) -> Vec<swaps::Info> {
        (self.by_url.values())
            .filter(|k| k.at.elapsed() < fresh)
            .map(|k| k.info.clone())
            .collect()
    }

    fn remove(&mut self, url: &str) {
        if let Some(gone) = self.by_url.remove(url) {
            self.bytes -= gone.cost;
        }
    }

    /// Keep `info`, answered by `url` in `size` bytes, after those older
    /// than `horizon` and, while the bounds are over, the oldest asked.
    fn insert(&mut self, url: &str, info: swaps::Info, size: usize, horizon: Duration) {
        self.remove(url);
        let expired: Vec<String> = (self.by_url.iter())
            .filter(|(_, k)| k.at.elapsed() >= horizon)
            .map(|(url, _)| url.clone())
            .collect();
        for url in expired {
            self.remove(&url);
        }
        let cost = url.len() + size;
        if cost > TERMS_KEPT_BYTES {
            return;
        }
        while self.by_url.len() >= TERMS_KEPT || self.bytes + cost > TERMS_KEPT_BYTES {
            let Some(oldest) = (self.by_url.iter())
                .min_by_key(|(_, k)| k.at)
                .map(|(url, _)| url.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
        self.bytes += cost;
        let at = web_time::Instant::now();
        self.by_url.insert(url.to_owned(), Kept { info, at, cost });
    }
}

/// Blocks a provider's lock leaves at least before it expires, for the
/// wallet to claim it and the provider to follow it: a swap that leaves
/// fewer is refused before the wallet locks anything.
pub const SWAP_ROOM: u32 = 6;

/// Blocks of its margin a usual wallet lets a swap provider keep beyond
/// what the hub swapped to forces on it ([`licash_api::Locks::forced`]):
/// the provider's own, to get a refund request confirmed, read the
/// preimage and claim with it. A provider needs 47 by default (53 under
/// contracts, whose span adds the publication window), so this leaves
/// some 3 hours more.
pub const SWAP_SPARE: u32 = 72;

/// The most blocks a usual wallet lets a swap provider's lock expire
/// before its own, whatever the hub swapped to announces: a week.
pub const SWAP_CEILING: u32 = 1008;

/// The most a swap may cost: refused before the wallet locks anything if
/// its provider asks more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwapLimits {
    /// The provider's fee at most.
    pub fee: Msat,
    /// The provider's margin at most at the hub swapped to, in blocks,
    /// whatever that hub announces: how much longer than [`SWAP_WINDOW`]
    /// the wallet's notes stay locked if it never locks.
    pub margin: u32,
    /// Blocks of that margin the provider may keep beyond what the hub
    /// swapped to forces on it ([`licash_api::Locks::forced`]), if so
    /// limited: the margin allowed there is then the less of the two
    /// ([`SwapLimits::margin_at`]). None holds to `margin` alone, as for a
    /// margin quoted or agreed to.
    pub spare: Option<u32>,
}

impl SwapLimits {
    /// For a swap of `amount`: a fee of 1% and 100 sat, and a margin of
    /// what the hub swapped to forces on a provider and [`SWAP_SPARE`]
    /// more, [`SWAP_CEILING`] at most. So a provider asking what its
    /// defaults need is never refused for the hub's terms, whatever they
    /// are, up to a week.
    pub fn usual(amount: Msat) -> Self {
        let fee = licash_api::Fee {
            base: Msat::sats(100),
            ppm: 10_000,
        };
        Self {
            fee: fee.due(amount),
            margin: SWAP_CEILING,
            spare: Some(SWAP_SPARE),
        }
    }

    /// The provider's margin at most at a hub swapped to of `locks`.
    pub fn margin_at(&self, locks: &licash_api::Locks) -> u32 {
        match self.spare {
            Some(spare) => locks.forced().saturating_add(spare).min(self.margin),
            None => self.margin,
        }
    }
}

/// What a provider asks for a swap ([`Wallet::swap_quote`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwapQuote {
    /// What it said of itself.
    pub info: swaps::Info,
    /// What it swaps: at least what was asked.
    pub amount: Msat,
    /// Its fee on the amount, which the wallet's lock pays on top.
    pub fee: Msat,
    /// Blocks its lock at the hub swapped to expires before the wallet's,
    /// at least.
    pub margin: u32,
}

/// A swap of notes at hub `from` for notes at hub `to`, and where it
/// stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swap {
    /// The hash of the wallet's preimage, in hex: the swap's id here.
    pub hash: String,
    pub provider: String,
    pub from: String,
    pub to: String,
    /// What the wallet gets at `to`.
    pub amount: Msat,
    /// The provider's fee, which the wallet's lock pays on top.
    pub fee: Msat,
    /// The wallet's lock to the provider at `from`, once made.
    pub lock: Option<String>,
    /// The provider's lock to the wallet at `to`, once made.
    pub theirs: Option<String>,
    pub state: SwapState,
    pub created_at: i64,
}

/// Where a swap the wallet asked for stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SwapState {
    /// Under way.
    Open,
    /// The provider's lock claimed: the wallet holds its notes.
    Done,
    /// Given up, and why: nothing was claimed, and the wallet's lock, if
    /// made, is refunded once expired.
    Failed(String),
}

/// A swap as recorded, to take it on.
struct Record {
    provider: String,
    /// The preimage of the hash the wallet locked under, or of a swap of
    /// point locks, the scalar of the point it locked under.
    preimage: [u8; 32],
    /// Of a swap of point locks, its tweak.
    tweak: Option<[u8; 32]>,
    from: (i64, String),
    to: String,
    amount: Msat,
    theirs: Option<[u8; 32]>,
    open: bool,
}

/// What a wallet draws to swap, before it locks anything: what pays its
/// lock to the provider, and what it claims the provider's lock with.
struct Secret {
    /// The swap's id: the lock's hash, or its point's x coordinate.
    id: [u8; 32],
    /// The preimage, or the scalar of the point locked to the provider.
    preimage: [u8; 32],
    tweak: Option<[u8; 32]>,
    condition: Condition,
}

impl Secret {
    fn point() -> Self {
        let (t, d) = (random_scalar(), random_scalar());
        let point = Point::from_projective(&generator_mul(&t));
        Self {
            id: point.x_only(),
            preimage: ScalarBytes::from_scalar(&t).0,
            tweak: Some(ScalarBytes::from_scalar(&d).0),
            condition: Condition::Point(point),
        }
    }
}

/// The point `t + e` of a lock beside the first of a swap of point locks,
/// `t` the scalar of the first's point, and the scalar `e` drawn for it.
fn beside_point(t: &[u8; 32]) -> Result<(Point, [u8; 32]), Error> {
    let e = random_scalar();
    let t = ScalarBytes(*t)
        .to_scalar()
        .map_err(|_| Error::Invalid("a swap's recorded scalar is not a scalar".into()))?;
    Ok((point_of(&(t + e))?, ScalarBytes::from_scalar(&e).0))
}

/// The point of a sum of a swap's scalars, refused if the sum is zero, as
/// only a damaged record gives: the identity is no point to lock under.
fn point_of(sum: &k256::Scalar) -> Result<Point, Error> {
    if bool::from(sum.is_zero()) {
        return Err(Error::Invalid(
            "a swap's recorded scalars sum to zero".into(),
        ));
    }
    Ok(Point::from_projective(&generator_mul(sum)))
}

/// What claims the provider's lock of a swap recorded so: the preimage, or
/// `t + d` of a swap of point locks, and the point that lock is under.
fn claimed_with(record: &Record) -> Result<([u8; 32], Option<Point>), Error> {
    let Some(tweak) = record.tweak else {
        return Ok((record.preimage, None));
    };
    let scalar = |bytes: &[u8; 32]| {
        ScalarBytes(*bytes)
            .to_scalar()
            .map_err(|_| Error::Invalid("a swap's recorded scalar is not a scalar".into()))
    };
    let sum = scalar(&record.preimage)? + scalar(&tweak)?;
    Ok((ScalarBytes::from_scalar(&sum).0, Some(point_of(&sum)?)))
}

/// Swaps.
impl<T: Transport> Wallet<T> {
    /// Swap notes at the hub at `from` for `amount` at the hub at `to`,
    /// both added, through the provider at `provider`: lock the amount and
    /// its fee to the provider at `from`, then claim the provider's lock at
    /// `to`, unless the provider asks more than `limits`. Where the swap
    /// stands; [`Wallet::follow_swap`] takes it on.
    pub async fn swap(
        &self,
        provider: &str,
        from: &str,
        to: &str,
        amount: Msat,
        limits: SwapLimits,
    ) -> Result<Swap, Error> {
        self.swap_within(provider, from, to, amount, limits, None)
            .await
    }

    /// [`Wallet::swap`], refused as [`Error::FeeRose`], nothing locked, if
    /// the provider's fee and the hub's at `from` on the lock, as it signs
    /// it, come to more than `costs`: what was quoted in all.
    pub async fn swap_within(
        &self,
        provider: &str,
        from: &str,
        to: &str,
        amount: Msat,
        limits: SwapLimits,
        costs: Option<Msat>,
    ) -> Result<Swap, Error> {
        // Boxed: a swap's future is deep, and nested in its callers'.
        Box::pin(self.swapping(provider, Some(from), to, amount, limits, costs)).await
    }

    /// [`Wallet::swap`] from the hubs the wallet holds notes at, other than
    /// `to`, as many as it takes: from one hub if one covers the amount and
    /// the provider's fee, else, if the provider names
    /// [`swaps::FEATURE_PARTS`], from the fewest that do together, those
    /// holding most first, each within what the provider takes in
    /// ([`licash_api::swaps::Hub::takes`]), one lock at each
    /// (`crate::parts`). The provider claims every lock or none. From a
    /// provider that names no parts, and from hubs that together cannot pay
    /// it, the swap is of the hub holding most, and fails as a swap from it.
    pub async fn swap_from_any(
        &self,
        provider: &str,
        to: &str,
        amount: Msat,
        limits: SwapLimits,
    ) -> Result<Swap, Error> {
        Box::pin(self.swapping(provider, None, to, amount, limits, None)).await
    }

    /// Swap from the hub at `from`, or, if none, from any ([`Wallet::swap_from_any`]).
    async fn swapping(
        &self,
        provider: &str,
        from: Option<&str>,
        to: &str,
        amount: Msat,
        limits: SwapLimits,
        costs: Option<Msat>,
    ) -> Result<Swap, Error> {
        let provider = hub_url(provider)?;
        let from = from.map(hub_url).transpose()?;
        let to = hub_url(to)?;
        if amount.is_zero() {
            return Err(Error::Invalid("nothing to swap".into()));
        }
        let to_hub = self.hub(&to)?.0;
        if let Some(from) = &from {
            if self.hub(from)?.0 == to_hub {
                return Err(Error::Invalid("a swap is between two hubs".into()));
            }
        }
        // Asked at once, each a round trip over Tor; failed as when asked
        // in turn, the first's failure first.
        crate::progress::stage("Checking both hubs and swap terms");
        let first = async {
            match &from {
                Some(from) => Some(self.refresh_info(from).await),
                None => None,
            }
        };
        let hubs = both(first, self.refresh_info(&to));
        let ((from_said, to_said), offer) = both(hubs, self.fresh_terms(&provider)).await;
        let from_said = from_said.transpose()?;
        let (_, to_info) = to_said?;
        let offer: swaps::Info = offer?;
        // The hubs the locks are made at, with their amounts: the fee on
        // the swap's amount, and the amount, are paid by all together.
        let total = amount.saturating_add(offer.fee.due(amount));
        let sources: Vec<(String, i64, Info, Msat)> = match from.zip(from_said) {
            Some((from, (hub, info))) => vec![(from, hub, info, total)],
            None => (self.plan_sources(&offer, to_hub, total).await?)
                .into_iter()
                .map(|s| (s.url, s.hub, s.info, s.room))
                .collect(),
        };
        let mut expiries = Vec::new();
        let mut fee = Msat::ZERO;
        for (url, _, info, _) in &sources {
            require_points(&provider, &offer, (url, info), (&to, &to_info))?;
            let at = terms(
                &provider,
                &offer,
                (url, info),
                (&to, &to_info),
                amount,
                limits,
            )?;
            fee = at.fee;
            expiries.push(at.expiry);
        }
        let from = sources[0].0.clone();
        let from_hub = sources[0].1;
        // Recorded with the swap, with its locks, before any lock is sent.
        let Secret {
            id: hash,
            preimage,
            tweak,
            condition,
        } = Secret::point();
        let insert = |tx: &rusqlite::Transaction<'_>| -> Result<(), Error> {
            tx.execute(
                "INSERT INTO swaps
                    (hash, provider, preimage, tweak, from_hub, to_hub, amount, fee, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    hash,
                    provider,
                    preimage,
                    tweak,
                    from_hub,
                    to_hub,
                    sql(amount)?,
                    sql(fee)?,
                    now()
                ],
            )?;
            // The one-time owner the provider is asked to pay, kept with
            // the swap: each retry asks for the same address.
            self.address_for_request(tx, &hash)?;
            Ok(())
        };
        // Each lock prepared first, then the swap, its locks and their
        // notes taken at once: no follower ever sees the swap without its
        // locks, nor a lock sent that is not recorded.
        let admitted = async {
            let mut prepared = Vec::new();
            let mut tweaks = Vec::new();
            for (i, (url, hub, info, pay)) in sources.iter().enumerate() {
                let (condition, tweak) = match i {
                    0 => (condition, None),
                    _ => {
                        let (point, e) = beside_point(&preimage)?;
                        (Condition::Point(point), Some(e))
                    }
                };
                let at = (url.as_str(), *hub, info);
                let most = costs.map(|most| most.saturating_sub(fee));
                let lock = self
                    .prepare_lock(
                        at,
                        &offer.address,
                        *pay,
                        condition,
                        Some(expiries[i]),
                        Pays::Nothing,
                        most,
                    )
                    .await?;
                tweaks.push(tweak);
                prepared.push(lock);
            }
            // Their fees as the hubs' locks sign them, not as quoted.
            let signed = prepared.iter().fold(fee, |sum, p| sum.saturating_add(p.fee));
            if let Some(agreed) = costs.filter(|most| signed > *most) {
                return Err(Error::FeeRose {
                    who: provider.clone(),
                    agreed,
                    asked: signed,
                    reason: format!(
                        "provider {provider} and hub {from} ask {signed} sat to swap {amount}, more than {agreed}"
                    ),
                });
            }
            self.store.write(|tx| {
                insert(tx)?;
                for lock in &prepared {
                    lock.record(tx)?;
                }
                let beside: Vec<_> = (prepared.iter().zip(&tweaks).skip(1))
                    .map(|(lock, tweak)| (lock.id, *tweak))
                    .collect();
                crate::parts::record(tx, &prepared[0].id, &beside)
            })?;
            Ok(prepared)
        }
        .await;
        let prepared = match admitted {
            Ok(prepared) => prepared,
            Err(e) => {
                self.store.write(insert)?;
                self.fail_swap(&hash, &format!("its lock was not made: {e}"))?;
                return Err(e);
            }
        };
        tracing::info!(hash = %hex::encode(hash), %provider, %from, %to, %amount, %fee, locks = prepared.len(), "swapping");
        // The locks beside the first first: a refusal of one is found when
        // the swap is followed, which releases the others.
        for (lock, (url, ..)) in prepared.iter().zip(&sources).skip(1) {
            if let Err(e) = self.send_lock(url, lock).await {
                tracing::debug!(hash = %hex::encode(hash), %url, error = %e, "a part's lock waits");
            }
        }
        match self.send_lock(&from, &prepared[0]).await {
            Ok(_) | Err(Error::Pending { .. }) => {}
            Err(e) => {
                self.fail_swap(&hash, &format!("its lock was not made: {e}"))?;
                self.release_declined_swap(&hash).await;
                return Err(e);
            }
        }
        self.advance_swap(&hash).await
    }

    /// Take the swap of `hash` on: have the provider lock to the wallet,
    /// then claim that lock. Where it stands.
    pub async fn follow_swap(&self, hash: &str) -> Result<Swap, Error> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(hash, &mut bytes)
            .map_err(|_| Error::Invalid(format!("not a swap's hash: {hash}")))?;
        self.advance_swap(&bytes).await
    }

    pub(crate) async fn advance_swap(&self, hash: &[u8; 32]) -> Result<Swap, Error> {
        let advanced = self.advance_swap_from(hash).await;
        self.release_declined_swap(hash).await;
        match advanced {
            Ok(()) => self.swap_record(hash),
            Err(e @ (Error::Pending { .. } | Error::UnknownPayment(_))) => Err(e),
            Err(e) => Err(Error::Pending {
                id: hex::encode(hash),
                reason: e.to_string(),
            }),
        }
    }

    /// Once the provider declined the swap of `hash` or gave it up, have its
    /// lock, if still waiting, refunded at once ([`Wallet::release_early`]),
    /// each time the swap is advanced until it is. Of a swap paid by several
    /// locks (`crate::parts`), any failure has every lock released: a
    /// provider that locked its own leg refuses, and each waits for its
    /// expiry.
    async fn release_declined_swap(&self, hash: &[u8; 32]) {
        let asked: Result<Option<(String, [u8; 32])>, Error> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT s.provider, l.id FROM swaps s
                 JOIN locks l ON l.hash = s.hash AND l.hub = s.from_hub
                 WHERE s.hash = ?1 AND s.done_at IS NULL
                   AND (s.failed LIKE 'the provider declined%'
                        OR s.failed LIKE 'the provider gave the swap up%'
                        OR (s.failed IS NOT NULL
                            AND EXISTS (SELECT 1 FROM lock_parts p WHERE p.first = l.id)))
                 ORDER BY l.created_at DESC, l.rowid DESC LIMIT 1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        });
        if let Ok(Some((provider, lock))) = asked {
            self.release_parts(&ProposalId::from_bytes(lock), &provider)
                .await;
        }
    }

    async fn advance_swap_from(&self, hash: &[u8; 32]) -> Result<(), Error> {
        let record = self.swap_row(hash)?;
        if !record.open {
            return Ok(());
        }
        let from_hub = record.from.0;
        let owner = self.owner_of_request(hash)?;
        let lock: Option<[u8; 32]> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT id FROM locks WHERE hash = ?1 AND hub = ?2
                 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                params![hash, from_hub],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        // Recorded before its lock, which was never made.
        let Some(lock) = lock else {
            return self.fail_swap(hash, "its lock was not made");
        };
        let id = ProposalId::from_bytes(lock);
        let ours = match self.advance_lock(&id, None).await {
            Ok(ours) => ours,
            Err(Error::Refused { problem, .. }) => {
                return self.fail_swap(hash, &format!("its hub refused its lock: {problem}"));
            }
            Err(Error::Abandoned { reason, .. }) => {
                return self.fail_swap(hash, &format!("its lock was given up: {reason}"));
            }
            Err(e) => return Err(e),
        };
        if ours.state == LockState::Requested {
            return Err(Error::Pending {
                id: hex::encode(hash),
                reason: "its lock is not certified yet".into(),
            });
        }
        if let LockState::Refused(reason) | LockState::Voided(reason) = &ours.state {
            return self.fail_swap(hash, &format!("its hub refused its lock: {reason}"));
        }
        let theirs = match record.theirs {
            Some(theirs) => theirs,
            None => {
                if ours.state == LockState::Refunded {
                    return self
                        .fail_swap(hash, "the provider never locked: its lock was refunded");
                }
                // The provider is asked only once every lock is certified.
                match self.advance_parts(&id).await {
                    Ok(()) => {}
                    Err(Error::Refused { problem, .. }) => {
                        return self
                            .fail_swap(hash, &format!("a part's hub refused its lock: {problem}"));
                    }
                    Err(Error::Abandoned { reason, .. }) => {
                        return self.fail_swap(hash, &format!("a part's lock failed: {reason}"));
                    }
                    Err(e) => return Err(e),
                }
                match self.ask_swap(hash, &record, &id).await? {
                    Some(theirs) => theirs,
                    None => return Ok(()),
                }
            }
        };
        let theirs = hex::encode(theirs);
        let (secret, _) = claimed_with(&record)?;
        // The chain as the hub of the wallet's lock says it is, too: a
        // provider's hub saying it is behind, to have the preimage of an
        // expired lock revealed, is believed only if both say so. As that
        // hub said it just now, its lock looked at unsettled.
        let info = self.hub(&record.from.1)?.1;
        let seen = info.locks.map_or(0, |l| l.height);
        match (self.claim_seen(&record.to, &theirs, &secret, seen, owner)).await {
            Ok(_) | Err(Error::AlreadyReceived) => {}
            Err(e @ (Error::Invalid(_) | Error::PaysNothing)) => {
                return self.fail_swap(hash, &format!("the provider's lock was not claimed: {e}"));
            }
            Err(e) => return Err(e),
        }
        tracing::info!(hash = %hex::encode(hash), "swapped");
        self.store.write(|tx| {
            let done = tx.execute(
                "UPDATE swaps SET done_at = ?2 WHERE hash = ?1 AND done_at IS NULL",
                params![hash, now()],
            )?;
            if done == 1 {
                market::swap_ended(tx, hash, Outcome::Done)?;
            }
            Ok(())
        })
    }

    /// Ask the provider for the swap of the wallet's lock `id`, and check the
    /// lock it made: its id once it pays the swap, `None` once the swap
    /// failed.
    async fn ask_swap(
        &self,
        hash: &[u8; 32],
        record: &Record,
        id: &ProposalId,
    ) -> Result<Option<[u8; 32]>, Error> {
        let provider = &record.provider;
        // Only who the hubs are: as kept, not asked again, a round trip
        // each over Tor.
        let (_, from_info) = self.hub(&record.from.1)?;
        let (_, to_info) = self.hub(&record.to)?;
        let owner = self.owner_of_request(hash)?;
        let mut request = swaps::Request::new(
            &from_info.address,
            id,
            &to_info.address,
            &self.owner_keys(owner)?.address(),
            record.amount,
        );
        if let Some(tweak) = record.tweak {
            request = request.tweaked(&ScalarBytes(tweak));
        }
        for part in self.part_requests(id)? {
            request = request.with_part(part);
        }
        crate::progress::stage("Exchanging funds between hubs");
        let swap: swaps::Swap = match self.post(provider, swaps::SWAPS, &request).await {
            Ok(swap) => swap,
            // Refused before the provider took it.
            Err(Error::Refused { problem, .. }) => {
                self.fail_swap(hash, &format!("the provider declined: {problem}"))?;
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if swap.id.0 != id.as_bytes() {
            return Err(unavailable(provider, "it answered with another swap"));
        }
        match swap.state {
            Theirs::Accepted => {
                return Err(Error::Pending {
                    id: hex::encode(hash),
                    reason: "the provider is locking".into(),
                });
            }
            // A later protocol's state: nothing final, asked again later.
            Theirs::Unknown => {
                return Err(Error::Pending {
                    id: hex::encode(hash),
                    reason: "the provider reports a state this wallet does not know".into(),
                });
            }
            Theirs::Failed | Theirs::Refunded => {
                let reason = swap.reason.as_deref().unwrap_or("no reason given");
                self.fail_swap(hash, &format!("the provider gave the swap up: {reason}"))?;
                return Ok(None);
            }
            Theirs::Locked | Theirs::Paid | Theirs::Done => {}
        }
        let theirs = swap
            .lock()
            .map_err(|p| unavailable(provider, p))?
            .ok_or_else(|| unavailable(provider, "a swap locked without its lock"))?;
        let key = hex::encode(theirs.as_bytes());
        let incoming = match self.incoming_for(&record.to, &key, owner).await {
            Ok(incoming) => incoming,
            Err(Error::PaysNothing) => {
                self.fail_swap(hash, "the provider's lock pays this wallet nothing")?;
                return Ok(None);
            }
            Err(Error::Refused { problem, .. }) if problem.code == Code::UnknownLock => {
                self.fail_swap(hash, "the provider names a lock its hub does not hold")?;
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        match claimed_with(record)?.1 {
            Some(point) if incoming.point != Some(point.0) => {
                self.fail_swap(hash, "the provider's lock is under another point")?;
                return Ok(None);
            }
            None if incoming.point.is_some() || incoming.hash != *hash => {
                self.fail_swap(hash, "the provider's lock is under another hash")?;
                return Ok(None);
            }
            _ => {}
        }
        if incoming.amount < record.amount {
            let reason = format!(
                "the provider's lock pays {} of {}",
                incoming.amount, record.amount
            );
            self.fail_swap(hash, &reason)?;
            return Ok(None);
        }
        // Its scalar is revealed only with protection's margin left.
        if record.tweak.is_some() {
            let height = incoming.height.max(self.tip()?.unwrap_or(0));
            if incoming.expiry < height.saturating_add(PROTECTED_MARGIN) {
                let reason = format!(
                    "the provider's lock expires at {}, too soon to claim at {height}",
                    incoming.expiry
                );
                self.fail_swap(hash, &reason)?;
                return Ok(None);
            }
        }
        self.store.write(|tx| {
            tx.execute(
                "UPDATE swaps SET theirs = ?2 WHERE hash = ?1 AND theirs IS NULL",
                params![hash, theirs.as_bytes()],
            )?;
            Ok(())
        })?;
        tracing::info!(hash = %hex::encode(hash), lock = %key, "the provider locked");
        Ok(Some(*theirs.as_bytes()))
    }

    fn fail_swap(&self, hash: &[u8; 32], reason: &str) -> Result<(), Error> {
        tracing::warn!(hash = %hex::encode(hash), reason, "swap failed");
        self.store.write(|tx| {
            let failed = tx.execute(
                "UPDATE swaps SET failed = ?2
                 WHERE hash = ?1 AND done_at IS NULL AND failed IS NULL",
                params![hash, reason],
            )?;
            if failed == 1 && market::provider_caused(reason) {
                market::swap_ended(tx, hash, Outcome::Failed)?;
            }
            Ok(())
        })
    }

    fn swap_row(&self, hash: &[u8; 32]) -> Result<Record, Error> {
        let record = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT s.provider, s.preimage, s.from_hub, f.url, t.url, s.amount, s.theirs,
                    s.done_at IS NULL AND s.failed IS NULL, s.tweak
                 FROM swaps s JOIN reach f ON f.hub = s.from_hub JOIN reach t ON t.hub = s.to_hub
                 WHERE s.hash = ?1",
                [hash],
                |r| {
                    Ok(Record {
                        provider: r.get(0)?,
                        preimage: r.get(1)?,
                        from: (r.get(2)?, r.get(3)?),
                        to: r.get(4)?,
                        amount: crate::store::msat(r.get::<_, i64>(5)?),
                        theirs: r.get(6)?,
                        open: r.get(7)?,
                        tweak: r.get(8)?,
                    })
                },
            )
            .optional()?)
        })?;
        record.ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))
    }

    /// What the provider at `provider` asks to swap at least `amount`
    /// from hub `from` to hub `to`, both added, as they last said of
    /// themselves: `amount`, or the least it swaps if more. Refused as
    /// [`Error::Invalid`] if it swaps not between them, or not that much
    /// now, or asks more than `limits`. Nothing is recorded or locked:
    /// [`Wallet::swap`] checks it again with what the hubs say then.
    pub async fn swap_quote(
        &self,
        provider: &str,
        from: &str,
        to: &str,
        amount: Msat,
        limits: SwapLimits,
    ) -> Result<SwapQuote, Error> {
        let provider = hub_url(provider)?;
        let (from, to) = (hub_url(from)?, hub_url(to)?);
        if amount.is_zero() {
            return Err(Error::Invalid("nothing to swap".into()));
        }
        let ((from_hub, from_info), (to_hub, to_info)) = (self.hub(&from)?, self.hub(&to)?);
        if from_hub == to_hub {
            return Err(Error::Invalid("a swap is between two hubs".into()));
        }
        // Notes are brought to a hub disputed no more; taken out of one,
        // they may be.
        self.not_disputed(&to, &to_info)?;
        let from_at = (from.as_str(), &from_info);
        let (info, (amount, fee, margin)) = self
            .quoted_terms(&provider, |info| {
                if self.witness(&from_info, info, &provider)? == crate::Witness::Unproven {
                    return Err(Error::Invalid(format!(
                        "provider {provider} names other keysets of hub {from} than this \
                         wallet keeps, without the hub's proof: not used"
                    )));
                }
                self.witnessed(&to, &to_info, info, &provider)?;
                let amount = amount.max(info.min);
                require_points(&provider, info, from_at, (&to, &to_info))?;
                let Terms { fee, margin, .. } =
                    terms(&provider, info, from_at, (&to, &to_info), amount, limits)?;
                Ok((amount, fee, margin))
            })
            .await?;
        Ok(SwapQuote {
            info,
            amount,
            fee,
            margin,
        })
    }

    /// Quote from each provider's terms as it last answered, asking it
    /// nothing, for `fresh` after: an app asking its providers ahead
    /// ([`Wallet::provider_info`]) quotes at once. What is paid always asks
    /// again, refused if its terms rose. Not kept by default (zero): each
    /// quote asks.
    pub fn keep_terms(&self, fresh: Duration) {
        let secs = fresh.as_secs();
        self.terms_for
            .store(secs, std::sync::atomic::Ordering::Relaxed);
    }

    /// What the swap provider at `provider` says of itself and of the swaps
    /// and payouts it makes, asked now: kept for quotes
    /// ([`Wallet::keep_terms`]).
    pub async fn provider_info(&self, provider: &str) -> Result<swaps::Info, Error> {
        self.fresh_terms(&hub_url(provider)?).await
    }

    /// What each swap provider asked says of itself, as it answered within
    /// the time terms are kept ([`Wallet::keep_terms`]): nothing is asked.
    /// None if terms are not kept, or none was asked lately.
    pub fn kept_providers(&self) -> Vec<swaps::Info> {
        let fresh = self.terms_for.load(std::sync::atomic::Ordering::Relaxed);
        let fresh = Duration::from_secs(fresh);
        let kept = self.terms.lock().unwrap_or_else(PoisonError::into_inner);
        kept.all_fresh(fresh)
    }

    /// Only for an invoice whose live quote confirms the price. It does
    /// not confirm the provider's key or slack, so keep this window short.
    pub(crate) fn recent_terms(&self, provider: &str) -> Option<swaps::Info> {
        self.terms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fresh(provider, Duration::from_secs(60))
    }

    /// What `judge` makes of the terms of the provider at `provider`, a
    /// URL as [`hub_url`] makes it, for a quote, and those terms: as it
    /// answered within the time they are kept ([`Wallet::keep_terms`]),
    /// asking it nothing, else asked now. Terms kept that `judge` refuses
    /// are asked again, and judged as they are now: a provider funded or
    /// restocked since is quoted at once, not refused until they age out.
    /// Payment checks the price again, for a recent Lightning offer by
    /// the provider's live invoice quote.
    pub(crate) async fn quoted_terms<R>(
        &self,
        provider: &str,
        judge: impl Fn(&swaps::Info) -> Result<R, Error>,
    ) -> Result<(swaps::Info, R), Error> {
        let fresh = self.terms_for.load(std::sync::atomic::Ordering::Relaxed);
        let fresh = Duration::from_secs(fresh);
        let kept = {
            let kept = self.terms.lock().unwrap_or_else(PoisonError::into_inner);
            kept.fresh(provider, fresh)
        };
        if let Some(info) = kept {
            if let Ok(judged) = judge(&info) {
                return Ok((info, judged));
            }
        }
        let info = self.fresh_terms(provider).await?;
        let judged = judge(&info)?;
        Ok((info, judged))
    }

    /// The terms of the provider at `provider`, a URL as [`hub_url`] makes
    /// it, asked now: kept for quotes as answered, forgotten if it did not
    /// answer them, so that no quote offers it until it answers again. Kept
    /// even when quotes read none ([`Wallet::keep_terms`] is zero), for an
    /// app that asks ahead and keeps terms after: those older than
    /// [`TERMS_FRESH`] go then, as the oldest do past 64 providers or 4 MiB.
    /// An answer of more than [`TERMS_MAX_BYTES`] is no answer.
    pub(crate) async fn fresh_terms(&self, provider: &str) -> Result<swaps::Info, Error> {
        let asked = self.provider_terms(provider).await;
        let mut kept = self.terms.lock().unwrap_or_else(PoisonError::into_inner);
        match asked {
            Ok((info, size)) => {
                let fresh = self.terms_for.load(std::sync::atomic::Ordering::Relaxed);
                let horizon = match fresh {
                    0 => TERMS_FRESH,
                    secs => Duration::from_secs(secs),
                };
                kept.insert(provider, info.clone(), size, horizon);
                Ok(info)
            }
            Err(e) => {
                kept.remove(provider);
                Err(e)
            }
        }
    }

    /// What the swap provider at `provider` says of itself and of the swaps
    /// and payouts it makes, asked now and not kept: for an app that learns of providers it may never use.
    /// Read only up to [`TERMS_MAX_BYTES`], as kept terms are.
    pub async fn provider_info_unkept(&self, provider: &str) -> Result<swaps::Info, Error> {
        Ok(self.provider_terms(&hub_url(provider)?).await?.0)
    }

    /// The terms of the provider at `provider` and the bytes they were
    /// read from.
    async fn provider_terms(&self, provider: &str) -> Result<(swaps::Info, usize), Error> {
        let path = swaps::SWAPS_INFO;
        self.exchange_within(provider, path, None, TERMS_MAX_BYTES)
            .await
    }

    /// Ask the hub at `url`, added, what it says of itself again, and keep
    /// it. [`Wallet::swap_quote`] judges a lock by the height its hubs last
    /// said they followed, which on quick blocks is soon far behind: a swap
    /// that would go through is refused until they are asked again.
    pub async fn refresh_hub(&self, url: &str) -> Result<(), Error> {
        let url = hub_url(url)?;
        self.hub(&url)?;
        self.refresh_info(&url).await.map(|_| ())
    }

    /// The swaps made, newest first.
    pub fn swaps(&self) -> Result<Vec<Swap>, Error> {
        self.store.read(|c| {
            let mut stmt =
                c.prepare(&format!("{SWAPS} ORDER BY s.created_at DESC, s.rowid DESC"))?;
            let rows = stmt.query_map([], swap_of)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    fn swap_record(&self, hash: &[u8; 32]) -> Result<Swap, Error> {
        self.store.read(|c| {
            c.query_row(&format!("{SWAPS} WHERE s.hash = ?1"), [hash], swap_of)
                .optional()?
                .ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))
        })
    }

    /// The swaps under way, oldest first.
    pub(crate) fn open_swaps(&self) -> Result<Vec<[u8; 32]>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT hash FROM swaps WHERE done_at IS NULL AND failed IS NULL
                 ORDER BY created_at, rowid",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

/// Refused unless the provider saying `offer` and the hubs of `from` and
/// `to` all name `point-locks`: a swap of notes is of point locks only.
fn require_points(
    provider: &str,
    offer: &swaps::Info,
    (from, from_info): (&str, &Info),
    (to, to_info): (&str, &Info),
) -> Result<(), Error> {
    let names = |features: &[String], feature: &str| features.iter().any(|f| f == feature);
    let missing = if !names(&offer.features, swaps::FEATURE_POINT_SWAPS) {
        provider
    } else if !names(&from_info.features, FEATURE_POINT_LOCKS) {
        from
    } else if !names(&to_info.features, FEATURE_POINT_LOCKS) {
        to
    } else {
        return Ok(());
    };
    Err(Error::Invalid(format!(
        "{missing} does not name {FEATURE_POINT_LOCKS}: a swap of notes is of point locks only"
    )))
}

/// What a swap costs on the terms its provider offers.
struct Terms {
    /// The provider's fee.
    fee: Msat,
    /// Blocks its lock at `to` expires before the wallet's, at least.
    margin: u32,
    /// The expiry of the wallet's lock at `from`.
    expiry: u32,
}

/// The terms of a swap of `amount` from hub `from` to hub `to` on what the
/// provider offers, unless it swaps not between them, not that amount now,
/// or more than `limits` allow, or hub `from` admits no lock that expires
/// late enough for the provider to lock its margin earlier, or early enough
/// for the wallet to claim its lock with [`PROTECTED_MARGIN`] blocks left.
fn terms(
    provider: &str,
    offer: &swaps::Info,
    (from, from_info): (&str, &Info),
    (to, to_info): (&str, &Info),
    amount: Msat,
    limits: SwapLimits,
) -> Result<Terms, Error> {
    if amount.is_zero() {
        return Err(Error::Invalid("nothing to swap".into()));
    }
    let (Some(_), Some(at_to)) = (offer.hub(&from_info.address), offer.hub(&to_info.address))
    else {
        return Err(Error::Invalid(format!(
            "provider {provider} swaps not between {from} and {to}"
        )));
    };
    let most = offer.max.min(at_to.max);
    if amount < offer.min || amount > most {
        return Err(Error::Invalid(format!(
            "provider {provider} swaps {} to {most} to {to} now",
            offer.min
        )));
    }
    // A lock to a hub's own address is the hub's to settle.
    if offer.address == from_info.address || offer.address == to_info.address {
        return Err(Error::Invalid(format!(
            "provider {provider} names a hub's address as its own"
        )));
    }
    let fee = offer.fee.due(amount);
    if fee > limits.fee {
        return Err(Error::FeeRose {
            who: provider.into(),
            agreed: limits.fee,
            asked: fee,
            reason: format!(
                "provider {provider} asks {fee} to swap {amount}, more than {}",
                limits.fee
            ),
        });
    }
    let no_chain =
        |hub: &str| Error::Invalid(format!("hub {hub} follows no chain: it takes no locks"));
    let at_from = from_info.locks.as_ref().ok_or_else(|| no_chain(from))?;
    let to_locks = to_info.locks.as_ref().ok_or_else(|| no_chain(to))?;
    let margin = offer.margin_at(at_to);
    let allowed = limits.margin_at(to_locks);
    if margin > allowed {
        return Err(Error::Invalid(format!(
            "provider {provider} keeps a swap's notes locked {margin} blocks longer, more than \
             {allowed} at {to}"
        )));
    }
    let height = to_locks.height;
    let latest = at_from
        .latest_expiry(at_from.min_depth.max(1))
        .map_err(|p| unavailable(from, p))?;
    let expiry = latest.min(
        at_from
            .height
            .saturating_add(margin)
            .saturating_add(SWAP_WINDOW),
    );
    // The provider's lock would expire too soon to claim, or before it is
    // made: it declines once the wallet's lock is made, which then stays
    // locked until it expires.
    let room = (height.max(at_from.height)).saturating_add(SWAP_ROOM.max(PROTECTED_MARGIN));
    if expiry.saturating_sub(margin) < room {
        return Err(Error::Invalid(format!(
            "provider {provider} locks at {to} {margin} blocks before the wallet's lock \
             expires, and {from} admits none expiring after {latest}"
        )));
    }
    Ok(Terms {
        fee,
        margin,
        expiry,
    })
}

const SWAPS: &str = "SELECT s.hash, s.provider, f.url, t.url, s.amount, s.fee,
    (SELECT l.id FROM locks l WHERE l.hash = s.hash AND l.hub = s.from_hub
        ORDER BY l.created_at DESC, l.rowid DESC LIMIT 1),
    s.theirs, s.done_at IS NOT NULL, s.failed, s.created_at
    FROM swaps s JOIN reach f ON f.hub = s.from_hub JOIN reach t ON t.hub = s.to_hub";

fn swap_of(r: &Row<'_>) -> rusqlite::Result<Swap> {
    let state = match (r.get::<_, bool>(8)?, r.get::<_, Option<String>>(9)?) {
        (_, Some(reason)) => SwapState::Failed(reason),
        (true, None) => SwapState::Done,
        (false, None) => SwapState::Open,
    };
    Ok(Swap {
        hash: hex::encode(r.get::<_, [u8; 32]>(0)?),
        provider: r.get(1)?,
        from: r.get(2)?,
        to: r.get(3)?,
        amount: crate::store::msat(r.get::<_, i64>(4)?),
        fee: crate::store::msat(r.get::<_, i64>(5)?),
        lock: r.get::<_, Option<[u8; 32]>>(6)?.map(hex::encode),
        theirs: r.get::<_, Option<[u8; 32]>>(7)?.map(hex::encode),
        state,
        created_at: r.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_scalars_that_sum_to_zero_are_refused_and_not_a_panic() {
        let t = random_scalar();
        let record = |preimage: [u8; 32], tweak: [u8; 32]| Record {
            provider: String::new(),
            preimage,
            tweak: Some(tweak),
            from: (0, String::new()),
            to: String::new(),
            amount: Msat::from_msat(0),
            theirs: None,
            open: true,
        };
        let (t_bytes, minus_t) = (
            ScalarBytes::from_scalar(&t).0,
            ScalarBytes::from_scalar(&-t).0,
        );
        let err = claimed_with(&record(t_bytes, minus_t)).err().unwrap();
        assert!(err.to_string().contains("sum to zero"), "{err}");
        let one = ScalarBytes::from_scalar(&k256::Scalar::ONE).0;
        let (secret, point) = claimed_with(&record(t_bytes, one)).unwrap();
        assert_eq!(secret, ScalarBytes::from_scalar(&(t + k256::Scalar::ONE)).0);
        assert_eq!(
            point,
            Some(Point::from_projective(&generator_mul(
                &(t + k256::Scalar::ONE)
            )))
        );
        assert!(beside_point(&t_bytes).is_ok());
    }

    fn locks(window: u32, min_depth: u32, reaction: u32) -> licash_api::Locks {
        licash_api::Locks {
            checkpoint: licash_api::Hex(Vec::new()),
            height: 1_000,
            window,
            reaction,
            min_depth,
            max_headers: 4_032,
            tx_min_depth: None,
        }
    }

    #[test]
    fn a_usual_margin_follows_the_terms_of_the_hub_swapped_to_up_to_a_week() {
        let usual = SwapLimits::usual(Msat::sats(1_000));
        // A hub of the usual terms: 153 forced, 225 allowed.
        assert_eq!(locks(144, 3, 6).forced(), 153);
        assert_eq!(usual.margin_at(&locks(144, 3, 6)), 153 + SWAP_SPARE);
        // A longer window, a longer margin.
        assert_eq!(usual.margin_at(&locks(432, 3, 6)), 441 + SWAP_SPARE);
        // Depth 0 counts as 1, as a provider counts it.
        assert_eq!(locks(144, 0, 6).forced(), locks(144, 1, 6).forced());
        // Never past the ceiling, whatever the hub announces.
        assert_eq!(usual.margin_at(&locks(2_000, 3, 6)), SWAP_CEILING);
        assert_eq!(usual.margin_at(&locks(u32::MAX, 3, 6)), SWAP_CEILING);
        // A margin quoted or agreed to holds, whatever the hub.
        let quoted = SwapLimits {
            margin: 200,
            spare: None,
            ..usual
        };
        for window in [24, 144, 2_000] {
            assert_eq!(quoted.margin_at(&locks(window, 3, 6)), 200);
        }
        // A ceiling below what the hub forces: the ceiling.
        let short = SwapLimits {
            margin: 100,
            ..usual
        };
        assert_eq!(short.margin_at(&locks(144, 3, 6)), 100);
    }
}
