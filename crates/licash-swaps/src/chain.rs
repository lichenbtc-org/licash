//! Invoices of another provider's node paid in notes through it: a client
//! asks this provider to pay, for its lock at a hub ([`Provider::take_invoice`]),
//! an invoice of a node a peer provider pays in notes
//! ([`swaps::Lightning::notes`]), such as its own receipts' at a hub the
//! client holds nothing at. Instead of paying it over Lightning, the
//! provider pays it as any client of the peer would: it locks the invoice's
//! amount and the peer's fee to the peer, from its notes at a hub both swap
//! at, and once the peer claims that lock, the preimage claims the client's.
//! No Lightning hop and no channel liquidity, at either provider.
//!
//! It does so only through a hub its operator trusts
//! ([`Provider::trust_hub`]), whose lead fits: the client's lock outlives
//! the provider's to the peer by that lead, as in any swap between two
//! hubs, and the peer's lock to its payee is shorter still. With the
//! defaults, a client's lock outlives the tip by 115 blocks, within
//! what a hub of a day's window admits. A peer's entries naming no payees'
//! hubs ([`swaps::Notes::hubs`]), paid through yet another provider, are
//! not chained on: at most two providers pay an invoice.
//!
//! The provider records the payment first, then locks to the peer through
//! its wallet, which records its lock before sending it; the same lock is
//! asked for again after a stop. A payment with no lock to the peer
//! recorded was never paid on, and is given up; the client's lock is then
//! refunded once expired. Its invoice is recorded under the payee's node,
//! never the provider's own: a provider of an older version opening the
//! file alerts its operator of a payment started elsewhere, and pays
//! nothing over Lightning.
//!
//! Peers are named by the operator ([`Provider::chain_via`]) or learned
//! from their announcements ([`Provider::learn_peers`]), unless the operator
//! keeps to those named ([`Provider::chain_named_only`]): either way, a
//! peer is only ever paid by a lock it claims with the preimage.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use licash::Msat;
use licash_api::{
    swaps::{self, LightningSwap},
    Fee, Problem,
};
use licash_wallet::{Lock, LockState, Transport};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    declined, emit, now, own::Own, own::TIP_SLACK, refused, store, unavailable, Error, Hold,
    Notice, Provider, Row, Stage, LOCK_OUTPUTS,
};

/// The blocks a wallet's lock paying in notes outlives the provider's
/// blocks by ([`swaps::Notes::blocks`]), as a wallet locks.
const WALLET_MARGIN: u32 = 3;

/// The most quotes asked of peers at once: past it, a quote is made as if no
/// peer paid the invoice, not waiting for a place, so that peers that stall
/// hold a few places of the provider's requests, not all.
pub const CHAIN_QUOTES: usize = 4;

/// The longest a peer is given to answer a quote: past it, the peer declines.
pub const QUOTE_TIMEOUT: Duration = Duration::from_secs(10);

/// The most peers learned from the announcements of one round kept.
const MOST_LEARNED: usize = 64;

/// The most nodes of each peer paid through: a provider's own node, and
/// another while it moves to a new one. A peer naming more has the rest
/// ignored, each a node it would have the provider stop paying over
/// Lightning.
const PEER_NODES: usize = 2;

/// The nodes `info` says its provider pays its own payees' invoices of in
/// notes, as many as [`PEER_NODES`].
fn payees(info: &swaps::Info) -> impl Iterator<Item = &swaps::Notes> {
    (info.lightning.iter().flat_map(|l| &l.notes))
        .filter(|n| !n.hubs.is_empty())
        .take(PEER_NODES)
}

/// The component the chained payments are, and its version.
pub(crate) const COMPONENT: &str = "provider_chained";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- Invoices paid in notes through a peer provider (`crate::chain`): the
-- client's lock `id`, recorded as a Lightning payment in `provider_swaps`,
-- is paid on by a lock of the provider's wallet to the peer at `peer`,
-- from its notes at the hub at `hub`, expiring by `latest` at the latest.
CREATE TABLE provider_chained (
    id BLOB PRIMARY KEY CHECK (length(id) = 32),
    peer TEXT NOT NULL,
    hub TEXT NOT NULL,
    latest INTEGER NOT NULL CHECK (latest >= 0),
    created_at INTEGER NOT NULL
) STRICT;
";

/// A payment through a peer: the client's lock `id`, paid on by a lock to
/// the peer at `peer`, from the hub at `hub`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chained {
    pub id: [u8; 32],
    pub peer: String,
    pub hub: String,
}

fn kept(c: &Connection) -> Result<bool, Error> {
    Ok(licash_store::component_version(c, COMPONENT)
        .map_err(store::setup)?
        .is_some())
}

/// The payment through a peer of the client's lock `id`, in the file of
/// `c`, if it is one.
pub(crate) fn by_id(c: &Connection, id: &[u8; 32]) -> Result<Option<Chained>, Error> {
    if !kept(c)? {
        return Ok(None);
    }
    Ok(c.query_row(
        "SELECT id, peer, hub FROM provider_chained WHERE id = ?1",
        [id],
        |r| {
            Ok(Chained {
                id: r.get(0)?,
                peer: r.get(1)?,
                hub: r.get(2)?,
            })
        },
    )
    .optional()?)
}

/// The peers a provider pays invoices through, and what each said of
/// itself last.
#[derive(Default)]
pub(crate) struct Peers {
    named: Vec<String>,
    only_named: bool,
    /// Learned from announcements: by URL, the key that announced it.
    learned: Mutex<BTreeMap<String, String>>,
    /// What each answered last, by URL.
    known: Mutex<BTreeMap<String, swaps::Info>>,
}

/// A way to pay an invoice of a peer's node in notes: through the peer at
/// `peer`, from the hub the provider's wallet names `hub`.
#[derive(Clone, Debug)]
pub(crate) struct Route {
    peer: String,
    hub: String,
    /// The peer's terms for the node.
    notes: swaps::Notes,
    /// The provider's lead at `hub`.
    lead: u32,
    /// The provider's terms for the node, as it names them.
    terms: swaps::Notes,
}

/// What a lock pays the provider to have an invoice paid through a peer,
/// on the peer's fee `peer`, the provider's own `own` and the fee of the
/// hub it locks at, `hub`: each, and a little more (a sat) for rounding.
/// The hub's fee on a lock is flat, and [`LOCK_OUTPUTS`] outputs at most
/// are charged on. The payment checks what the hub and the peer ask in
/// fact.
fn chained_fee(peer: Fee, own: Fee, hub: &licash_api::Fees) -> Fee {
    Fee {
        base: (peer.base.saturating_add(own.base))
            .saturating_add(hub.locking().due(LOCK_OUTPUTS))
            .saturating_add(Msat::sats(1)),
        ppm: (peer.ppm.saturating_add(own.ppm)).saturating_add(1),
    }
}

/// Setup.
impl<T: Transport> Provider<T> {
    /// Pay the invoices the provider at `url` pays in notes through it
    /// ([`swaps::Lightning::notes`]), from the provider's notes at a hub
    /// both swap at that its operator trusts. Repeat it for more.
    pub fn chain_via(mut self, url: impl Into<String>) -> Self {
        let url: String = url.into();
        self.peers.named.push(url.trim_end_matches('/').to_owned());
        self
    }

    /// Pay invoices through the peers named only
    /// ([`Provider::chain_via`]), none learned from their announcements.
    pub fn chain_named_only(mut self) -> Self {
        self.peers.only_named = true;
        self
    }

    /// The providers announced now, each by `(url, key)`, the Nostr key
    /// x-only in hex, newest first: paid through as peers once they answer
    /// as those keys, unless the operator keeps to those named. They
    /// replace those learned before: a peer no longer announced is not paid
    /// through. No more than 64 are kept, those that answered
    /// as their keys first.
    pub fn learn_peers(&self, announced: &[(String, String)]) {
        if self.peers.only_named {
            return;
        }
        let mut known = (self.peers.known.lock()).unwrap_or_else(PoisonError::into_inner);
        let mut learned = (self.peers.learned.lock()).unwrap_or_else(PoisonError::into_inner);
        let mut fresh: Vec<(String, &str)> = Vec::new();
        for (url, key) in announced {
            let url = url.trim_end_matches('/');
            if !self.peers.named.iter().any(|n| n == url) && !fresh.iter().any(|(u, _)| u == url) {
                fresh.push((url.to_owned(), key));
            }
        }
        let (answered, rest): (Vec<_>, Vec<_>) = fresh
            .into_iter()
            .partition(|(url, _)| known.contains_key(url));
        *learned = (answered.into_iter().chain(rest))
            .take(MOST_LEARNED)
            .map(|(url, key)| (url, key.to_owned()))
            .collect();
        known.retain(|url, _| learned.contains_key(url) || self.peers.named.contains(url));
    }

    /// Ask each peer what it says of itself now, and keep it: a peer not
    /// answering, or not as the key that announced it, is not paid
    /// through until it does. Those that did not, by URL and why.
    pub async fn refresh_peers(&self) -> Vec<(String, String)> {
        let learned = (self.peers.learned.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let named = self.peers.named.iter().map(|url| (url.clone(), None));
        let learned = (learned.into_iter())
            .filter(|_| !self.peers.only_named)
            .map(|(url, key)| (url, Some(key)));
        let mut failed = Vec::new();
        for (url, key) in named.chain(learned) {
            let answered = match self.wallet.provider_info_unkept(&url).await {
                Ok(info) if info.address == self.wallet.address() => {
                    Err("it is this provider".to_owned())
                }
                Ok(info)
                    if key.as_deref().is_some_and(|key| {
                        !(info.nostr.as_deref()).is_some_and(|n| n.eq_ignore_ascii_case(key))
                    }) =>
                {
                    Err("it does not answer as the key that announced it".to_owned())
                }
                Ok(info) => Ok(info),
                Err(e) => Err(e.to_string()),
            };
            let mut known = (self.peers.known.lock()).unwrap_or_else(PoisonError::into_inner);
            match answered {
                Ok(info) => {
                    known.insert(url, info);
                }
                Err(why) => {
                    known.remove(&url);
                    failed.push((url, why));
                }
            }
        }
        failed
    }
}

/// Invoices paid through peers.
impl<T: Transport> Provider<T> {
    /// The way to pay an invoice of the node `node`, in hex, through a
    /// peer, on the provider's Lightning terms `terms`: through the first
    /// peer by URL that pays that node's invoices to its own payees in
    /// notes, from the trusted hub both swap at where the provider holds
    /// most. None if there is none, or the node is the provider's own.
    pub(crate) fn chain_route(
        &self,
        node: &str,
        terms: &swaps::Lightning,
    ) -> Result<Option<Route>, Error> {
        if node == terms.node {
            return Ok(None);
        }
        let known = (self.peers.known.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if known.is_empty() {
            return Ok(None);
        }
        let hubs = self.wallet.hubs()?;
        let stock = self.stock()?;
        for (peer, info) in &known {
            // Its own payees' only: no chain of more than two.
            let Some(notes) = payees(info).find(|n| n.node == node) else {
                continue;
            };
            let mut best: Option<(Msat, Route)> = None;
            for (url, at) in &hubs {
                let Some(locks) = &at.locks else {
                    continue;
                };
                if info.hub(&at.address).is_none() || info.address == at.address {
                    continue;
                }
                if self.trust(url)?.is_none() {
                    continue;
                }
                let Some(lead) = self.lead(url, locks)? else {
                    continue;
                };
                let free = (stock.iter().find(|s| s.url == *url)).map_or(Msat::ZERO, |s| s.free);
                if best.as_ref().is_some_and(|(most, _)| *most >= free) {
                    continue;
                }
                let blocks = (notes.blocks.saturating_add(WALLET_MARGIN))
                    .saturating_add(lead)
                    .saturating_add(TIP_SLACK);
                let route = Route {
                    peer: peer.clone(),
                    hub: url.clone(),
                    notes: notes.clone(),
                    lead,
                    terms: swaps::Notes {
                        node: node.to_owned(),
                        fee: chained_fee(notes.fee, terms.fee, &at.fees),
                        blocks,
                        hubs: Vec::new(),
                    },
                };
                best = Some((free, route));
            }
            if let Some((_, route)) = best {
                return Ok(Some(route));
            }
        }
        Ok(None)
    }

    /// The nodes whose invoices it pays in notes through peers, on its
    /// Lightning terms `terms`, as [`Provider::chain_route`] would.
    pub(crate) fn chain_notes(&self, terms: &swaps::Lightning) -> Vec<swaps::Notes> {
        let known = (self.peers.known.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut notes: Vec<swaps::Notes> = Vec::new();
        for info in known.values() {
            for entry in payees(info) {
                if notes.iter().any(|n| n.node == entry.node) {
                    continue;
                }
                if let Ok(Some(route)) = self.chain_route(&entry.node, terms) {
                    notes.push(route.terms);
                }
            }
        }
        notes
    }

    /// The latest the provider's lock to the peer may expire, paid by a
    /// client's lock expiring at `expiry`, on `route`: its lead and the
    /// heights' slack before.
    fn chain_latest(route: &Route, expiry: u32) -> u32 {
        expiry.saturating_sub(route.lead.saturating_add(TIP_SLACK))
    }

    /// Whether the provider would take a lock at hub `from` paying the
    /// invoice of `own` through a peer: none if no peer pays it in notes, or
    /// [`CHAIN_QUOTES`] peers are asked already, to be quoted as any other.
    /// The peer is asked, for [`QUOTE_TIMEOUT`] at most, nothing is recorded
    /// or locked.
    pub(crate) async fn quote_chain(
        &self,
        own: &Own<'_>,
    ) -> Option<Result<swaps::LightningQuoted, Problem>> {
        let payee = hex::encode(own.invoice.get_payee_pub_key().serialize());
        let route = match self.chain_route(&payee, own.terms) {
            Ok(route) => route?,
            Err(e) => return Some(Err(unavailable(e))),
        };
        let Ok(_place) = self.chain_quotes.try_acquire() else {
            tracing::info!(peer = %route.peer, "too many quotes asked of peers: not asking");
            return None;
        };
        Some(self.quote_through(own, &route).await)
    }

    async fn quote_through(
        &self,
        own: &Own<'_>,
        route: &Route,
    ) -> Result<swaps::LightningQuoted, Problem> {
        let amount = own.msat;
        let due = route.terms.pays(amount);
        self.admit(own.from, due)?;
        let tip = self.hub_height(&route.hub).map_err(unavailable)?;
        // As a client's lock expiring the provider's blocks and the
        // wallet's margin above the tip would allow.
        let expiry = (tip.saturating_add(route.terms.blocks)).saturating_add(WALLET_MARGIN);
        let latest = Self::chain_latest(route, expiry);
        let costs = (due - amount).saturating_sub(own.terms.fee.due(amount));
        let asked =
            (self.wallet).invoice_quote_via_by(&route.peer, &route.hub, own.text, costs, latest);
        match tokio::time::timeout(QUOTE_TIMEOUT, asked).await {
            Ok(answer) => {
                answer.map_err(|e| {
                    declined(format!("its peer {} would not pay it: {e}", route.peer))
                })?;
            }
            Err(_) => {
                tracing::info!(peer = %route.peer, "a peer's quote timed out");
                return Err(declined(format!(
                    "its peer {} did not answer in {} seconds",
                    route.peer,
                    QUOTE_TIMEOUT.as_secs()
                )));
            }
        }
        Ok(swaps::LightningQuoted {
            amount: due,
            fee: due - amount,
            notes: true,
        })
    }

    /// Pay the invoice of `own` through a peer that pays its node's
    /// invoices in notes, for the client's lock: none if no peer does, to
    /// be paid as any other. Declined unless the lock pays the invoice and
    /// the provider's fee, through the peer, unsettled, and outlives the
    /// provider's lock to the peer by its lead.
    pub(crate) async fn take_chain(&self, own: &Own<'_>) -> Option<Result<LightningSwap, Problem>> {
        let payee = hex::encode(own.invoice.get_payee_pub_key().serialize());
        let route = match self.chain_route(&payee, own.terms) {
            Ok(route) => route?,
            Err(e) => return Some(Err(unavailable(e))),
        };
        Some(self.take_through(own, &route).await)
    }

    async fn take_through(&self, own: &Own<'_>, route: &Route) -> Result<LightningSwap, Problem> {
        if own.parts {
            return Err(declined("no invoices paid in notes from several hubs"));
        }
        let Some(_hold) = Hold::take(&self.busy, own.key) else {
            return Err(unavailable("the payment is under way"));
        };
        let incoming = self.incoming_hashed(own.from, &own.key).await?;
        let hash = *own.invoice.payment_hash().as_ref();
        if incoming.hash != hash {
            return Err(declined("the lock is not under the invoice's hash"));
        }
        let amount = own.msat;
        let due = route.terms.pays(amount);
        if incoming.amount < due {
            return Err(declined(format!(
                "the lock pays {}, the invoice and the fee through peer {} {due}",
                incoming.amount, route.peer
            )));
        }
        if incoming.settled.is_some() || incoming.preimage.is_some() {
            return Err(declined("the lock is settled"));
        }
        if incoming.height == 0 {
            return Err(declined(format!("hub {} follows no chain", own.from)));
        }
        // The hub's height now, as the wallet locks by it.
        (self.wallet.refresh_hub(&route.hub).await).map_err(refused)?;
        let tip = self.hub_height(&route.hub).map_err(unavailable)?;
        let latest = Self::chain_latest(route, incoming.expiry);
        let soonest = (tip.saturating_add(route.notes.blocks)).saturating_add(WALLET_MARGIN);
        if latest < soonest {
            return Err(declined(format!(
                "the lock expires at {}: too soon to pay the invoice through peer {}, whose lock \
                 the provider's outlives by {} blocks",
                incoming.expiry, route.peer, route.lead
            )));
        }
        self.record_chain(
            own,
            route,
            (hash, amount, due - amount),
            (&incoming, latest),
        )
        .await?;
        // What the provider keeps: its own fee, whatever the peer and the
        // hub ask within the rest.
        let costs = (due - amount).saturating_sub(own.terms.fee.due(amount));
        let id = hex::encode(own.key);
        let paid = (self.wallet)
            .pay_invoice_via_by(&route.peer, &route.hub, own.text, costs, latest)
            .await;
        match paid {
            Ok(lock) => {
                tracing::info!(%id, peer = %route.peer, hub = %route.hub, lock = %lock.id, "invoice paid through a peer");
            }
            Err(e) => {
                tracing::warn!(%id, peer = %route.peer, "paying through a peer: {e}");
                // Nothing locked to the peer: given up now.
                if let Ok(None) = self.chain_lock(&hash) {
                    if let Ok(Some(row)) = self.row(&own.key) {
                        let reason = format!("not paid through peer {}: {e}", route.peer);
                        self.fail(&own.key, &row, &reason).map_err(unavailable)?;
                    }
                }
            }
        }
        let id = licash::spend::ProposalId::from_bytes(own.key);
        self.invoice(&id)
            .map_err(unavailable)?
            .ok_or_else(|| unavailable("the payment is not recorded"))
    }

    /// The height the hub the wallet names `url` last said it followed.
    fn hub_height(&self, url: &str) -> Result<u32, Error> {
        let hubs = self.wallet.hubs()?;
        let height = (hubs.iter().find(|(u, _)| u == url))
            .and_then(|(_, info)| info.locks.as_ref())
            .map(|locks| locks.height);
        height.ok_or_else(|| Error::Setup(format!("hub {url} follows no chain")))
    }

    /// Record the payment of the client's lock of `own` through the peer of
    /// `route`, as a Lightning payment of `amount` and `fee`, the provider's
    /// lock to the peer expiring by `latest`: if the provider may yet take
    /// as many of the lock's hub's notes, and holds no swap under its hash.
    async fn record_chain(
        &self,
        own: &Own<'_>,
        route: &Route,
        (hash, amount, fee): ([u8; 32], Msat, Msat),
        (incoming, latest): (&licash_wallet::Incoming, u32),
    ) -> Result<(), Problem> {
        let _taking = self.taking.lock().await;
        self.admit(own.from, incoming.amount)?;
        // What it locks to the peer: no more than the invoice and the fees.
        let free = (self.stock().map_err(unavailable)?.into_iter())
            .find(|s| s.url == route.hub)
            .map_or(Msat::ZERO, |s| s.free);
        if free < amount.saturating_add(fee) {
            return Err(declined(format!(
                "the provider holds too little at hub {} now",
                route.hub
            )));
        }
        let to = format!(
            "lightning:{}",
            licash_onchain::network(self.wallet.network())
        );
        let notice = Notice::Accepted {
            id: hex::encode(own.key),
            amount,
            fee,
            from: own.from.to_owned(),
            to: to.clone(),
        };
        // The payee's node, never the provider's: no node of its pays it.
        let payee = own.invoice.get_payee_pub_key().serialize();
        let recorded = self.store.write(|tx| {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(store::setup)?;
            let swapped = tx
                .prepare("SELECT 1 FROM provider_swaps WHERE hash = ?1 OR id = ?2")?
                .exists(params![hash, own.key])?;
            if swapped || crate::held_beyond_swaps(tx, &hash)? {
                return Ok(false);
            }
            let at = now();
            tx.execute(
                "INSERT INTO provider_swaps (id, hash, from_url, to_url, address, amount, fee, paid,
                    expiry_from_height, expiry_height, state, kind, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'accepted', 'lightning', ?11, ?11)",
                params![
                    own.key,
                    hash,
                    own.from,
                    to,
                    payee.as_slice(),
                    store::sql_msat(amount)?,
                    store::sql_msat(fee)?,
                    store::sql_msat(incoming.amount)?,
                    incoming.expiry,
                    latest,
                    at
                ],
            )?;
            tx.execute(
                "INSERT INTO provider_invoices (id, request, node) VALUES (?1, ?2, ?3)",
                params![own.key, own.text, payee.as_slice()],
            )?;
            tx.execute(
                "INSERT INTO provider_chained (id, peer, hub, latest, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![own.key, route.peer, route.hub, latest, at],
            )?;
            emit(tx, &notice)?;
            Ok(true)
        });
        match recorded {
            Ok(true) => Ok(()),
            Ok(false) => Err(declined("a swap under this hash was taken before")),
            Err(e) => Err(unavailable(e)),
        }
    }

    /// The wallet's lock paying an invoice under `hash` through a
    /// provider: none if it never recorded one, which it does before
    /// sending any. Found by its hash alone, which no other swap of the
    /// provider's shares, never by URLs, which the wallet keeps as it
    /// reaches them: a lock paid first, then one under way, then the
    /// latest given up.
    fn chain_lock(&self, hash: &[u8; 32]) -> Result<Option<Lock>, Error> {
        let rank = |l: &Lock| match l.state {
            LockState::Paid(_) => 2,
            LockState::Refunded
            | LockState::Abandoned(_)
            | LockState::Refused(_)
            | LockState::Voided(_) => 0,
            _ => 1,
        };
        let locks = self.wallet.locks()?;
        Ok((locks.into_iter())
            .filter(|l| l.hash == *hash && l.via.is_some())
            .max_by_key(|l| (rank(l), l.created_at)))
    }

    /// Take the payment `chained` on, as its lock to the peer stands: paid
    /// once the peer claimed it, which claims the client's lock with the
    /// preimage; given up once it was refunded or never locked.
    async fn follow_chain(&self, chained: &Chained, row: &Row) -> Result<(), Error> {
        let Some(lock) = self.chain_lock(&row.hash)? else {
            return self.fail(&chained.id, row, "not paid: nothing was locked to the peer");
        };
        let lock = match lock.state {
            LockState::Paid(_)
            | LockState::Refunded
            | LockState::Abandoned(_)
            | LockState::Refused(_)
            | LockState::Voided(_) => lock,
            _ => self.wallet.follow_lock(&lock.id).await?,
        };
        match lock.state {
            LockState::Paid(preimage) => {
                if licash::spend::lock_hash(&preimage) != row.hash {
                    return Err(Error::Setup("a preimage not of the payment's hash".into()));
                }
                self.advance(
                    &chained.id,
                    Stage::Accepted,
                    Stage::Paid,
                    Some(&preimage),
                    None,
                )?;
                tracing::info!(id = %hex::encode(chained.id), peer = %chained.peer, "invoice paid through a peer");
                let row = self.row(&chained.id)?.expect("recorded");
                self.claim(&chained.id, &row).await
            }
            LockState::Refunded
            | LockState::Abandoned(_)
            | LockState::Refused(_)
            | LockState::Voided(_) => {
                let why = lock.failure.as_deref().unwrap_or("its lock was refunded");
                let reason = format!("not paid by peer {}: {why}", chained.peer);
                self.fail(&chained.id, row, &reason)
            }
            _ => Ok(()),
        }
    }

    /// Payments through peers under way: recorded and not yet settled or
    /// failed. An older provider would not follow them: its operator
    /// waits for none before running one.
    pub fn open_chained(&self) -> Result<u64, Error> {
        self.store.read(|c| {
            if !kept(c)? {
                return Ok(0);
            }
            Ok(c.query_row(
                "SELECT count(*) FROM provider_chained c JOIN provider_swaps s ON s.id = c.id
                 WHERE s.state IN ('accepted', 'paid')",
                [],
                |r| r.get::<_, i64>(0),
            )? as u64)
        })
    }

    /// Follow every payment through a peer under way. Those that could not
    /// move now, by id and why.
    pub(crate) async fn follow_chained(&self) -> Result<Vec<(String, String)>, Error> {
        let open: Vec<Chained> = self.store.read(|c| {
            if !kept(c)? {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare(
                "SELECT c.id, c.peer, c.hub FROM provider_chained c
                    JOIN provider_swaps s ON s.id = c.id
                 WHERE s.state IN ('accepted', 'paid') ORDER BY c.created_at, c.rowid",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(Chained {
                    id: r.get(0)?,
                    peer: r.get(1)?,
                    hub: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut pending = Vec::new();
        for chained in open {
            let Some(_hold) = Hold::take(&self.busy, chained.id) else {
                continue;
            };
            let followed = match self.row(&chained.id) {
                Ok(Some(row)) if row.stage == Stage::Paid => self.claim(&chained.id, &row).await,
                Ok(Some(row)) if row.stage == Stage::Accepted => {
                    self.follow_chain(&chained, &row).await
                }
                Ok(_) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = followed {
                tracing::warn!(id = %hex::encode(chained.id), "payment through a peer pending: {e}");
                pending.push((hex::encode(chained.id), e.to_string()));
            }
        }
        Ok(pending)
    }
}

#[cfg(test)]
mod tests {
    use licash_api::{Fees, SpendFee};

    use super::*;

    #[test]
    fn a_chained_fee_counts_the_hubs_flat_fee_on_the_outputs_of_a_lock() {
        let hub = Fees {
            lock: SpendFee {
                base: Msat::sats(2),
            },
            output_msat: Msat::from_msat(500),
            ..Fees::default()
        };
        let peer = Fee {
            base: Msat::sats(1),
            ppm: 100,
        };
        let own = Fee {
            base: Msat::sats(3),
            ppm: 50,
        };
        let fee = chained_fee(peer, own, &hub);
        // Both fees, the hub's 2 sat and 0.5 sat on each of two outputs, and
        // a sat besides, whatever the amount.
        assert_eq!(fee.base, Msat::sats(1 + 3 + 2 + 1) + Msat::from_msat(1_000));
        assert_eq!(fee.ppm, 151);
    }
}
