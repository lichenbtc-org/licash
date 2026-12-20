//! The observatory's own balance, moved between the hubs it watches at
//! random times, as often as the budget allows (see [`crate::budget`]),
//! each move timed, its cost measured and its outcome kept.
//!
//! Moves are made one at a time, so that what the wallet holds less after
//! one is what that one cost, its losses included. Only services that
//! answered a probe lately are used, as the page counts them up: a service
//! down is told by the probes, without spending on it.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use bitcoin::{BlockHash, FeeRate};
use licash_chain_client::Source;
use licash_wallet::{
    DepositState, InvoiceState, LockState, Msat, Payable, PayoutState, SwapLimits, SwapState,
    Transport, Wallet,
};
use rand_core::{OsRng, RngCore};
use serde::Serialize;
use serde_json::Value;

use crate::{
    budget::{self, Budget, Kind},
    observer::millis,
    store::{self, Action, Outcome, Role, Store},
    terms::{self, HubTerms, ProviderTerms},
};

/// How often the mover looks whether a move is due.
const TICK: Duration = Duration::from_secs(20);

/// The blocks a wallet's lock paying an invoice in notes outlives the tip
/// by beyond the provider's own ([`licash_api::swaps::Notes::blocks`]), as
/// the wallet locks.
const IN_NOTES_MARGIN: u32 = 3;

/// How often moves left under way are taken on again.
const RESUME_EVERY: Duration = Duration::from_secs(10 * 60);

/// How long a move of each kind may take before it is counted failed.
fn patience(kind: Kind) -> Duration {
    match kind {
        Kind::Hub => Duration::from_secs(120),
        Kind::Swap => Duration::from_secs(15 * 60),
        Kind::Lightning => Duration::from_secs(5 * 60),
        Kind::Chain => Duration::from_secs(6 * 3600),
    }
}

/// How far a move has come, as `carry` tells `make`.
#[derive(Default)]
struct Progress {
    /// A payout was made: its value may be on its way out of the wallet.
    paid: AtomicBool,
    /// How long the swap took, in ms plus one, once it was done: 0 until.
    swapped: AtomicU64,
    /// The provider's coin was seen, timed or not.
    coin_seen: AtomicBool,
}

impl Progress {
    fn paid(&self) -> bool {
        self.paid.load(Ordering::Relaxed)
    }

    fn set_paid(&self) {
        self.paid.store(true, Ordering::Relaxed);
    }

    fn swapped(&self) -> Option<u64> {
        self.swapped.load(Ordering::Relaxed).checked_sub(1)
    }

    fn coin_seen(&self) -> bool {
        self.coin_seen.load(Ordering::Relaxed)
    }

    /// The provider's coin was seen: its swap took `took` if the coin was
    /// still unconfirmed. One first seen in a block (the polls failed until
    /// then) says nothing of the swap, only of the wait for the block, so
    /// it is not timed.
    fn see_coin(&self, took: Duration, confirmed: bool) {
        if self.coin_seen.swap(true, Ordering::Relaxed) {
            return;
        }
        if !confirmed {
            self.swap_done(took);
        }
    }

    fn swap_done(&self, took: Duration) {
        let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX - 1);
        self.swapped.store(ms + 1, Ordering::Relaxed);
    }
}

/// A payout's claim, in virtual bytes, at most: one input of a lock's
/// claim path, one output.
const CLAIM_VBYTES: u64 = 160;

/// What a coin paying a taproot output must hold, at least, in sat.
const DUST: u64 = 330;

/// What a wallet budgets a payout's claim at `rate` (sat per 1,000 virtual
/// bytes): three times its fee, as the wallet asks it.
fn claim_budget(rate: u64) -> u64 {
    CLAIM_VBYTES
        .saturating_mul(rate)
        .saturating_mul(3)
        .div_ceil(1000)
}

/// The amount a chain move pays out, and its claim's budget, for a payout
/// of at least `amount`: at the higher of the provider's rate and the
/// chain's own estimate (`own`, as the wallet asks the payout at it), and no
/// less than the least a claim leaves, which a provider refuses to pay out.
fn chain_claim(amount: u64, provider_rate: u64, own: u64) -> (u64, u64) {
    let claim = claim_budget(provider_rate.max(1_000).max(own));
    (amount.max(claim.saturating_add(DUST)), claim)
}

/// How long a move's locks may take to be known paid, once it is made,
/// for its cost to be measured.
const SETTLE: Duration = Duration::from_secs(3 * 60);

/// When a move would overspend the budget, look again this much later: its
/// kind's next move is paced by its share, and a month's costs only age out
/// slowly.
const RETRY: Duration = Duration::from_secs(30 * 60);

/// When no route was found, look again this much later: nothing was spent,
/// and a probe, a balance or a swap may change that within minutes.
const RETRY_ROUTE: Duration = Duration::from_secs(5 * 60);

/// How the mover moves.
pub struct Moving {
    pub store: Arc<Store>,
    /// What it spends a month.
    pub monthly: Msat,
    /// What a move moves, at least.
    pub amount: Msat,
    /// A service is used only if it answered a probe this recently, in ms.
    pub fresh: i64,
    /// Where the budget is shown.
    pub shown: Arc<Mutex<Option<Budget>>>,
    /// The chain to follow payouts on and broadcast their claims to: moves
    /// on Bitcoin are made only with one.
    pub chain: Option<Source>,
    /// Seconds between two blocks of the network: what a number of blocks
    /// is worth in time, for the limits on how long notes may be locked.
    pub block_secs: u64,
}

/// The most routes quoted before a swap gives up: each asks a provider, over
/// Tor.
const QUOTES: usize = 4;

/// How long the notes of a move may stay locked should a provider never
/// pay, at most, whatever a block takes: a move moves a few thousand sat.
const LOCKED: Duration = Duration::from_secs(12 * 3600);

/// Blocks a lock paying an invoice may keep its notes should the payment
/// fail, at most, or as many as [`LOCKED`] is in blocks if more: about a
/// day and a half on Bitcoin's network.
const LOCKED_BLOCKS: u32 = 210;

/// A chain source as the wallet reads Bitcoin through it.
struct Blocks<'a>(&'a Source);

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

impl licash_wallet::Blocks for Blocks<'_> {
    async fn height(&self) -> Result<u32, String> {
        Ok(self.0.tip().await.map_err(text)?.height)
    }

    async fn hash(&self, height: u32) -> Result<BlockHash, String> {
        self.0.hash(height).await.map_err(text)
    }

    async fn filter(&self, hash: &BlockHash) -> Result<Option<Vec<u8>>, String> {
        self.0.filter(hash).await.map_err(text)
    }

    async fn block(&self, hash: &BlockHash) -> Result<bitcoin::Block, String> {
        self.0.block(hash).await.map_err(text)
    }
}

/// A hub or provider that answered lately, with its terms.
#[derive(Clone, Debug)]
struct Live<T> {
    id: String,
    /// The URL that answered.
    url: String,
    terms: T,
}

/// The services that answered lately.
#[derive(Default)]
struct Network {
    hubs: Vec<Live<HubTerms>>,
    providers: Vec<Live<ProviderTerms>>,
}

fn network(store: &Store, fresh: i64) -> anyhow::Result<Network> {
    let since = store::now() - fresh;
    let services = store.services()?;
    let probes = store.probes_since(since)?;
    let terms: HashMap<String, String> = store
        .latest_terms()?
        .into_iter()
        .map(|(id, _, info)| (id, info))
        .collect();
    let mut by_service: HashMap<&str, Vec<&store::Probe>> = HashMap::new();
    for p in &probes {
        by_service.entry(&p.service).or_default().push(p);
    }
    let mut network = Network::default();
    for service in &services {
        let probes = by_service.get(service.id.as_str()).into_iter().flatten();
        let Some(url) = crate::view::answering_url(service, probes.copied(), since) else {
            continue;
        };
        let Some(info) = terms.get(&service.id) else {
            continue;
        };
        let (id, url) = (service.id.clone(), url.to_owned());
        match service.role {
            Role::Hub => {
                if let Some(terms) = terms::hub(info) {
                    network.hubs.push(Live { id, url, terms });
                }
            }
            Role::Provider => {
                if let Some(terms) = terms::provider(info) {
                    network.providers.push(Live { id, url, terms });
                }
            }
        }
    }
    Ok(network)
}

/// A move planned: what it is, where, and what it was quoted to cost.
struct Plan {
    kind: Kind,
    source: String,
    target: String,
    via: Option<String>,
    /// The provider of the move's way back into Licash: taking the deposit
    /// of a move out on Bitcoin and back, or making the invoice of a move
    /// over Lightning and back.
    into_via: Option<String>,
    amount: Msat,
    quoted: Msat,
}

/// A move over Lightning and back into Licash: an invoice `receiver` makes
/// for the wallet at `to`, paid through `payer` for a lock at `from`, in
/// notes, no Lightning payment made.
struct LightningRoute<'a> {
    receiver: &'a Live<ProviderTerms>,
    payer: &'a Live<ProviderTerms>,
    from: &'a Live<HubTerms>,
    to: &'a Live<HubTerms>,
    /// What the invoice pays the wallet.
    amount: Msat,
    /// What it costs: the receiver's fee, the payer's and the hub's on the
    /// lock.
    quoted: Msat,
}

/// Whether `hubs`, addresses, name the hub whose info writes its address
/// as `address`.
fn names(hubs: &[impl Serialize], address: &Value) -> bool {
    (hubs.iter()).any(|a| serde_json::to_value(a).is_ok_and(|a| &a == address))
}

/// What the provider of `terms` can lock to a client at the hub of
/// `address`, if it swaps there.
fn stock_at(terms: &ProviderTerms, address: &Value) -> Option<Msat> {
    (terms.hubs.iter()).find_map(|(at, max)| (at == address).then_some(*max))
}

/// The routes over Lightning that start and end in Licash, by the terms of
/// `network`: an invoice of a provider's receipts for the wallet at a hub
/// it pays them in notes at ([`licash_api::swaps::Notes::hubs`]), added to
/// the wallet (`added`, by id), paid through a provider paying that node's
/// invoices in notes, itself or its peer, for a lock at a hub where
/// `locking` gives the hub's fee on what it locks, if the wallet holds both
/// there. An invoice that would be paid over Lightning is no route: the
/// observatory has no node to receive or pay with. Within `fee`, what the
/// move costs at most, and `locked`, the blocks the lock outlives the tip
/// by at most.
fn lightning_routes<'a>(
    network: &'a Network,
    amount: Msat,
    (fee, locked): (Msat, u32),
    added: impl Fn(&str) -> bool,
    locking: impl Fn(&str, Msat) -> Option<Msat>,
) -> Vec<LightningRoute<'a>> {
    let mut routes = Vec::new();
    for receiver in &network.providers {
        let (Some(receive), Some(ln)) = (&receiver.terms.receive, &receiver.terms.lightning) else {
            continue;
        };
        let amount = amount.max(receive.min);
        let asks = receive.asks(amount);
        for to in network.hubs.iter().filter(|h| added(&h.id)) {
            let Some(address) = &to.terms.address else {
                continue;
            };
            // Its receipts' node, paid in notes at that hub.
            let Some(own) = ln.notes.iter().find(|n| names(&n.hubs, address)) else {
                continue;
            };
            let stock = stock_at(&receiver.terms, address).unwrap_or_default();
            if amount > receive.max || amount > stock {
                continue;
            }
            for payer in &network.providers {
                let mut paid_in_notes = payer.terms.lightning.iter().flat_map(|l| &l.notes);
                let Some(notes) = paid_in_notes.find(|n| n.node == own.node) else {
                    continue;
                };
                if notes.blocks.saturating_add(IN_NOTES_MARGIN) > locked {
                    continue;
                }
                let locked = notes.pays(asks);
                for from in &network.hubs {
                    let takes = (from.terms.address.as_ref())
                        .is_some_and(|a| stock_at(&payer.terms, a).is_some());
                    let Some(lock_fee) = takes.then(|| locking(&from.id, locked)).flatten() else {
                        continue;
                    };
                    let quoted = locked.saturating_sub(amount).saturating_add(lock_fee);
                    if quoted <= fee {
                        routes.push(LightningRoute {
                            receiver,
                            payer,
                            from,
                            to,
                            amount,
                            quoted,
                        });
                    }
                }
            }
        }
    }
    routes
}

/// Why no move of a kind was made now.
#[derive(Debug, PartialEq, Eq)]
pub enum Skipped {
    /// No route: too few services, or too little held where they are.
    NoRoute(String),
    /// It would spend beyond the budget.
    Unaffordable(Msat),
    /// What was spent could not be read: never taken as nothing spent.
    BudgetUnknown(String),
}

impl Skipped {
    /// Why, in a line.
    pub fn said(&self) -> String {
        match self {
            Self::NoRoute(why) => format!("No route: {why}"),
            Self::Unaffordable(cost) => {
                let cost = crate::format::msat(*cost);
                format!("A move quoted at {cost} would pass its share of the budget")
            }
            Self::BudgetUnknown(why) => format!("What was spent is unknown: {why}"),
        }
    }

    /// How long before a move of the kind is tried again.
    pub fn retry(&self) -> Duration {
        match self {
            Self::NoRoute(_) => RETRY_ROUTE,
            Self::Unaffordable(_) | Self::BudgetUnknown(_) => RETRY,
        }
    }
}

pub struct Mover<T: Transport> {
    wallet: Arc<Wallet<T>>,
    moving: Moving,
    /// The wallet's URL of each hub it added, by service id.
    added: HashMap<String, String>,
    /// Hubs the wallet could not add, by id, and why.
    refused: HashMap<String, String>,
    next: HashMap<Kind, i64>,
    /// Why the last try of each kind made no move, until one is made.
    waiting: HashMap<Kind, String>,
    last_resume: i64,
    /// What the operator should know, said on the page.
    notes: Vec<String>,
}

impl<T: Transport + 'static> Mover<T> {
    pub fn new(wallet: Wallet<T>, moving: Moving) -> anyhow::Result<Self> {
        let now = store::now();
        let month = moving.store.actions_since(now - millis(budget::MONTH))?;
        let mut next = HashMap::new();
        for kind in Kind::ALL {
            let last = month.iter().rfind(|a| a.kind == kind.key());
            // A first move soon, so that an operator sees one; after a
            // restart, as if it had not stopped.
            let at = match last {
                None => now + (OsRng.next_u64() % 300_000) as i64,
                Some(last) => last.started + millis(kind.floor()) / 2,
            };
            next.insert(kind, at);
        }
        Ok(Self {
            wallet: Arc::new(wallet),
            moving,
            added: HashMap::new(),
            refused: HashMap::new(),
            next,
            waiting: HashMap::new(),
            last_resume: 0,
            notes: Vec::new(),
        })
    }

    /// Move, until dropped.
    pub async fn run(mut self) {
        let interrupted = self.moving.store.interrupted(store::now());
        if let Ok(n @ 1..) = interrupted {
            tracing::info!(n, "moves interrupted by the last stop, counted failed");
        }
        loop {
            if let Err(e) = self.tick().await {
                tracing::warn!("moving: {e:#}");
            }
            tokio::time::sleep(TICK).await;
        }
    }

    /// One look: take on what was left under way, add the hubs found, then
    /// make the move most overdue, if one is.
    pub async fn tick(&mut self) -> anyhow::Result<()> {
        let now = store::now();
        if now - self.last_resume >= millis(RESUME_EVERY) {
            self.last_resume = now;
            if let Err(e) = self.wallet.resume().await {
                tracing::debug!("taking moves under way on: {e}");
            }
            if let Some(chain) = &self.moving.chain {
                if let Err(e) = self.wallet.follow_payouts(&Blocks(chain)).await {
                    tracing::debug!("taking payouts under way on: {e}");
                }
                broadcast_claims(&self.wallet, chain).await;
            }
        }
        let network = network(&self.moving.store, self.moving.fresh)?;
        self.add_hubs(&network).await;
        let due = Kind::ALL
            .into_iter()
            .filter(|&k| self.enabled(k))
            .filter(|k| self.next.get(k).is_some_and(|&at| at <= now))
            .min_by_key(|k| self.next[k]);
        if let Some(kind) = due {
            let wait = match self.attempt(kind, &network).await {
                Ok(cost) => {
                    self.waiting.remove(&kind);
                    self.mean(kind, cost)?
                }
                Err(skipped) => {
                    tracing::info!(kind = kind.key(), "no move: {skipped:?}");
                    self.waiting.insert(kind, skipped.said());
                    skipped.retry()
                }
            };
            let wait = budget::jitter(wait, OsRng.next_u64());
            self.next.insert(kind, store::now() + millis(wait));
        }
        self.show(&network)
    }

    /// Whether moves of `kind` are made: on Bitcoin only with a chain.
    fn enabled(&self, kind: Kind) -> bool {
        match kind {
            Kind::Chain => self.moving.chain.is_some(),
            Kind::Hub | Kind::Swap | Kind::Lightning => true,
        }
    }

    /// What a swap of `amount` may cost and lock: the wallet's usual
    /// limits, and as long a margin as [`LOCKED`] is in blocks if more, so
    /// that on a network of quick blocks a provider asking for many of them
    /// is not refused for what is a few hours.
    fn limits(&self, amount: Msat) -> SwapLimits {
        limits_for(amount, self.moving.block_secs)
    }

    /// Blocks a lock paying an invoice may keep its notes should the
    /// payment fail ([`LOCKED_BLOCKS`]).
    fn locked(&self) -> u32 {
        locked_for(self.moving.block_secs)
    }

    /// Make a move of `kind` now, as the budget allows: what it was
    /// quoted, once made, its outcome recorded.
    pub async fn move_now(&mut self, kind: Kind) -> Result<Msat, Skipped> {
        let network = network(&self.moving.store, self.moving.fresh)
            .map_err(|e| Skipped::NoRoute(format!("{e:#}")))?;
        self.add_hubs(&network).await;
        let made = self.attempt(kind, &network).await;
        match &made {
            Ok(_) => self.waiting.remove(&kind),
            Err(skipped) => self.waiting.insert(kind, skipped.said()),
        };
        let _ = self.show(&network);
        made
    }

    /// The mean wait before the next move of `kind`, after one quoted at
    /// `cost`: by the median of what its last ones cost, if known.
    fn mean(&self, kind: Kind, cost: Msat) -> anyhow::Result<Duration> {
        let since = store::now() - millis(budget::MONTH);
        let mut costs: Vec<Msat> = self
            .moving
            .store
            .actions_since(since)?
            .iter()
            .rev()
            .filter(|a| a.kind == kind.key() && a.outcome == Outcome::Done)
            .filter_map(|a| a.cost)
            .take(5)
            .collect();
        let cost = crate::view::median(&mut costs).unwrap_or(cost);
        Ok(budget::interval(kind, cost, self.moving.monthly).unwrap_or(RETRY))
    }

    async fn add_hubs(&mut self, network: &Network) {
        let known: HashSet<String> = match self.wallet.hubs() {
            Ok(hubs) => hubs.into_iter().map(|(url, _)| url).collect(),
            Err(e) => return tracing::warn!("reading the wallet's hubs: {e}"),
        };
        for hub in &network.hubs {
            if self.added.contains_key(&hub.id) || self.refused.contains_key(&hub.id) {
                continue;
            }
            if let Some(url) = known.iter().find(|u| same_url(u, &hub.url)) {
                self.added.insert(hub.id.clone(), url.clone());
                continue;
            }
            match self.wallet.add_hub(&hub.url).await {
                Ok(_) => {
                    tracing::info!(url = %hub.url, "hub added to the wallet");
                    let url = hub.url.trim_end_matches('/').to_owned();
                    self.added.insert(hub.id.clone(), url);
                }
                Err(e) => {
                    tracing::warn!(url = %hub.url, "the wallet can't use this hub: {e}");
                    self.refused.insert(hub.id.clone(), e.to_string());
                }
            }
        }
    }

    /// What the wallet holds at each hub it added, available, by id.
    fn available(&self) -> HashMap<String, Msat> {
        let balance = self.wallet.balance().unwrap_or_default();
        self.added
            .iter()
            .filter_map(|(id, url)| {
                let b = balance.iter().find(|b| same_url(&b.hub, url))?;
                Some((id.clone(), b.available))
            })
            .collect()
    }

    fn total(&self) -> Option<Msat> {
        self.held().map(|(available, pending)| available + pending)
    }

    /// What the wallet holds, available and pending, at all its hubs.
    fn held(&self) -> Option<(Msat, Msat)> {
        let balance = self.wallet.balance().ok()?;
        let available = balance.iter().map(|b| b.available).sum();
        let pending = balance.iter().map(|b| b.pending).sum();
        Some((available, pending))
    }

    /// Wait, up to [`SETTLE`], until no more is pending than `before`: a
    /// lock the wallet made stays pending until it learns that its payee
    /// claimed it, though its value is gone. Whether it settled.
    async fn settle(&self, before: Msat) -> bool {
        let until = tokio::time::Instant::now() + SETTLE;
        loop {
            if self.held().is_some_and(|(_, pending)| pending <= before) {
                return true;
            }
            if tokio::time::Instant::now() >= until {
                return false;
            }
            if let Err(e) = self.wallet.resume().await {
                tracing::debug!("following locks: {e}");
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    fn url(&self, id: &str) -> &str {
        self.added.get(id).map_or("", String::as_str)
    }

    /// Plan a move of `kind` and make it: what it was quoted, once made.
    async fn attempt(&mut self, kind: Kind, network: &Network) -> Result<Msat, Skipped> {
        let plan = match kind {
            Kind::Hub => self.plan_hub(network),
            Kind::Swap => self.plan_swap(network).await,
            Kind::Lightning => self.plan_lightning(network),
            Kind::Chain => {
                let own = self.chain_rate().await;
                self.plan_chain(network, own)
            }
        }?;
        let month = self
            .moving
            .store
            .actions_since(store::now() - millis(budget::MONTH))
            .map_err(|e| Skipped::BudgetUnknown(format!("{e:#}")))?;
        if !budget::affordable(kind, plan.quoted, self.moving.monthly, &month) {
            return Err(Skipped::Unaffordable(plan.quoted));
        }
        let quoted = plan.quoted;
        self.make(plan).await;
        Ok(quoted)
    }

    fn plan_hub(&self, network: &Network) -> Result<Plan, Skipped> {
        let available = self.available();
        let amount = self.moving.amount;
        let hubs: Vec<(&Live<HubTerms>, Msat)> = network
            .hubs
            .iter()
            .filter(|h| self.added.contains_key(&h.id))
            .filter_map(|h| {
                // To its own address: no hub asked to keep it.
                let fee = self.wallet.plain_send_fee(self.url(&h.id), amount).ok()?;
                let held = available.get(&h.id).copied().unwrap_or_default();
                (held >= amount.saturating_add(fee)).then_some((h, fee))
            })
            .collect();
        let (hub, fee) = pick(&hubs)
            .ok_or_else(|| Skipped::NoRoute(format!("no hub holds {amount} and its fee")))?;
        Ok(Plan {
            kind: Kind::Hub,
            source: hub.id.clone(),
            target: hub.id.clone(),
            via: None,
            into_via: None,
            amount,
            quoted: *fee,
        })
    }

    async fn plan_swap(&self, network: &Network) -> Result<Plan, Skipped> {
        let available = self.available();
        let amount = self.moving.amount;
        let mut routes = Vec::new();
        for provider in &network.providers {
            let at = |hub: &Live<HubTerms>| {
                let address = hub.terms.address.as_ref()?;
                provider
                    .terms
                    .hubs
                    .iter()
                    .find(|(a, _)| a == address)
                    .map(|(_, max)| *max)
            };
            for from in network
                .hubs
                .iter()
                .filter(|h| self.added.contains_key(&h.id))
            {
                let held = available.get(&from.id).copied().unwrap_or_default();
                if at(from).is_none() || held < amount {
                    continue;
                }
                for to in network
                    .hubs
                    .iter()
                    .filter(|h| self.added.contains_key(&h.id))
                {
                    if to.id != from.id && at(to).is_some_and(|max| max >= amount) {
                        routes.push((provider, from, to));
                    }
                }
            }
        }
        if routes.is_empty() {
            return Err(Skipped::NoRoute(format!(
                "no provider moves {amount} between two hubs, from one holding it"
            )));
        }
        // At random, until a provider quotes: one asking more than the
        // limits is not the end of the others.
        shuffle(&mut routes);
        let limits = self.limits(amount);
        let mut refused = String::new();
        let mut quoted = None;
        for (provider, from, to) in routes.into_iter().take(QUOTES) {
            let quote = self
                .wallet
                .swap_quote(
                    &provider.url,
                    self.url(&from.id),
                    self.url(&to.id),
                    amount,
                    limits,
                )
                .await;
            match quote {
                Ok(quote) => {
                    quoted = Some((provider, from, to, quote));
                    break;
                }
                Err(e) => refused = format!("no quote: {e}"),
            }
        }
        let (provider, from, to, quote) = quoted.ok_or(Skipped::NoRoute(refused))?;
        let locked = quote.amount.saturating_add(quote.fee);
        let lock_fee = self
            .wallet
            .lock_fee(self.url(&from.id), locked)
            .map_err(|e| Skipped::NoRoute(e.to_string()))?;
        if available.get(&from.id).copied().unwrap_or_default() < locked.saturating_add(lock_fee) {
            return Err(Skipped::NoRoute("too little held to swap".into()));
        }
        Ok(Plan {
            kind: Kind::Swap,
            source: from.id.clone(),
            target: to.id.clone(),
            via: Some(provider.id.clone()),
            into_via: None,
            amount: quote.amount,
            quoted: quote.fee.saturating_add(lock_fee),
        })
    }

    /// Out of a hub over Lightning and back into one, through providers
    /// paying a provider's receipts in notes: estimated from their terms,
    /// as the invoice is asked for only once the move is made.
    fn plan_lightning(&self, network: &Network) -> Result<Plan, Skipped> {
        let available = self.available();
        let amount = self.moving.amount;
        let added = |id: &str| self.added.contains_key(id);
        let locking = |id: &str, locked: Msat| {
            let fee = self.wallet.lock_fee(self.url(id), locked).ok()?;
            let held = available.get(id).copied().unwrap_or_default();
            (held >= locked.saturating_add(fee)).then_some(fee)
        };
        let within = (self.limits(amount).fee, self.locked());
        let routes = lightning_routes(network, amount, within, added, locking);
        let route = pick(&routes).ok_or_else(|| {
            Skipped::NoRoute(format!(
                "no provider pays a provider's invoice of {amount} in notes, from a hub holding it"
            ))
        })?;
        Ok(Plan {
            kind: Kind::Lightning,
            source: route.from.id.clone(),
            target: route.to.id.clone(),
            via: Some(route.payer.id.clone()),
            into_via: Some(route.receiver.id.clone()),
            amount: route.amount,
            quoted: route.quoted,
        })
    }

    /// Make `plan`, timed, and record how it went.
    async fn make(&self, plan: Plan) {
        let before = self.held();
        let started = store::now();
        let action = Action {
            id: 0,
            kind: plan.kind.key().into(),
            started,
            ended: None,
            source: Some(plan.source.clone()),
            target: Some(plan.target.clone()),
            via: plan.via.clone(),
            amount: plan.amount,
            quoted: Some(plan.quoted),
            cost: None,
            outcome: Outcome::Running,
            detail: None,
            swapped: None,
        };
        let id = match self.moving.store.action_started(&action) {
            Ok(id) => id,
            Err(e) => return tracing::warn!("recording a move: {e:#}"),
        };
        let progress = Progress::default();
        let made = within(patience(plan.kind), self.carry(&plan, &progress)).await;
        let ended = store::now();
        // The notes its hubs know the amounts of (a deposit or receipt
        // paid in public) paid to itself, hiding them: part of what it
        // costs.
        if let Err(e) = self.wallet.refresh().await {
            tracing::debug!("refreshing after a move: {e}");
        }
        // What it cost: what the wallet holds less, once what it locked is
        // known paid or refunded. If that takes too long, the quote, at
        // least, so that the budget is not overspent.
        let settled = match before {
            Some((_, pending)) => self.settle(pending).await,
            None => false,
        };
        let measured = before
            .zip(self.total())
            .map(|((available, pending), after)| (available + pending).saturating_sub(after));
        let cost = recorded_cost(
            settled,
            made.is_ok(),
            progress.paid(),
            measured,
            plan.quoted,
        );
        let (outcome, detail) = match &made {
            Ok(()) => (Outcome::Done, None),
            Err(why) => (Outcome::Failed, Some(why.as_str())),
        };
        tracing::info!(
            kind = plan.kind.key(),
            ms = ended - started,
            cost = cost.map(Msat::msat),
            quoted = plan.quoted.msat(),
            "moved (in msat): {}",
            detail.unwrap_or("done")
        );
        if let Err(e) =
            self.moving
                .store
                .action_ended(id, ended, outcome, cost, detail, progress.swapped())
        {
            tracing::warn!("recording a move: {e:#}");
        }
    }

    async fn carry(&self, plan: &Plan, progress: &Progress) -> Result<(), String> {
        let wallet = &self.wallet;
        let (from, to) = (self.url(&plan.source), self.url(&plan.target));
        match plan.kind {
            Kind::Hub => {
                // Within the fee the budget took it for: a hub asking more
                // since is refused, nothing paid.
                let paid = wallet
                    .send_within(from, &wallet.address(), plan.amount, plan.quoted)
                    .await
                    .map_err(said)?;
                // Kept as it is made, paying the wallet itself: received
                // here only if it was not.
                match wallet.receive(&paid.payment) {
                    Ok(_) | Err(licash_wallet::Error::AlreadyReceived) => Ok(()),
                    Err(e) => Err(said(e)),
                }
            }
            Kind::Swap => {
                let provider = self.provider_url(plan)?;
                let limits = self.limits(plan.amount);
                // Within what the budget took it for: a provider asking
                // more since is refused, nothing locked.
                let mut swap = wallet
                    .swap_within(&provider, from, to, plan.amount, limits, Some(plan.quoted))
                    .await
                    .map_err(said)?;
                loop {
                    match &swap.state {
                        SwapState::Done => return Ok(()),
                        SwapState::Failed(why) => return Err(why.clone()),
                        _ => {}
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    match wallet.follow_swap(&swap.hash).await {
                        Ok(followed) => swap = followed,
                        Err(licash_wallet::Error::Pending { .. }) => {}
                        Err(e) => return Err(said(e)),
                    }
                }
            }
            Kind::Lightning => self.carry_lightning(plan, (from, to)).await,
            Kind::Chain => self.carry_chain(plan, (from, to), progress).await,
        }
    }

    /// An invoice of the receiving provider's paying the wallet at `to`,
    /// then paid through the paying provider for a lock at `from`: within
    /// what was planned, refused, nothing locked, if the invoice and its
    /// payment now cost more, or would keep the lock's notes from the
    /// wallet longer than a swap's, should the payment fail. Done once the
    /// invoice's notes are received.
    async fn carry_lightning(&self, plan: &Plan, (from, to): (&str, &str)) -> Result<(), String> {
        let wallet = &self.wallet;
        let payer = self.provider_url(plan)?;
        let receiver = self.url_of(plan.into_via.as_deref())?;
        let mut invoice = (wallet.invoice_through(&receiver, to, plan.amount, None))
            .await
            .map_err(said)?;
        while invoice.request.is_none() {
            if let InvoiceState::Canceled(why) = &invoice.state {
                return Err(format!("no invoice: {why}"));
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(followed) = wallet.follow_invoice(&invoice.hash).await {
                invoice = followed;
            }
        }
        let request = invoice.request.clone().unwrap_or_default();
        let asks = Payable::read(&request).map_err(said)?.amount;
        let costs = invoice_allowance(plan.quoted, plan.amount, asks).ok_or_else(|| {
            format!(
                "the invoice's fee, {}, passes what the move was quoted, {}",
                crate::format::msat(asks.saturating_sub(plan.amount)),
                crate::format::msat(plan.quoted)
            )
        })?;
        let quote = (wallet.invoice_quote_via(&payer, from, &request, costs))
            .await
            .map_err(said)?;
        let margin = self.locked();
        if quote.refund_blocks > margin {
            return Err(format!(
                "the payment's lock would return its notes {} blocks on should it fail, more \
                 than {margin}",
                quote.refund_blocks
            ));
        }
        // As late as the margin allows, from the quote's tip: a block found
        // since moves the lock's expiry as much.
        let latest = quote.expiry.saturating_add(margin - quote.refund_blocks);
        let paid = wallet
            .pay_invoice_via_by(&payer, from, &request, costs, latest)
            .await;
        let lock = match paid {
            Ok(lock) => lock.id,
            Err(licash_wallet::Error::Pending { id, .. }) => id,
            Err(e) => return Err(said(e)),
        };
        loop {
            match &invoice.state {
                InvoiceState::Received => return Ok(()),
                InvoiceState::Canceled(why) => {
                    return Err(format!("the invoice was not paid: {why}"))
                }
                _ => {}
            }
            match wallet.follow_lock(&lock).await {
                Ok(followed) => match (&followed.state, followed.failure) {
                    (
                        LockState::Refunded
                        | LockState::Abandoned(_)
                        | LockState::Refused(_)
                        | LockState::Voided(_),
                        failure,
                    ) => {
                        let why = failure.unwrap_or_else(|| "its lock was refunded".into());
                        return Err(format!("the invoice was not paid: {why}"));
                    }
                    (_, Some(failure)) => {
                        return Err(format!("the provider did not pay: {failure}"))
                    }
                    _ => {}
                },
                Err(licash_wallet::Error::Pending { .. }) => {}
                Err(e) => return Err(said(e)),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(followed) = wallet.follow_invoice(&invoice.hash).await {
                invoice = followed;
            }
        }
    }

    /// The chain's estimate of a rate confirming within 6 blocks, in sat per
    /// 1,000 virtual bytes: none if it gives none.
    async fn chain_rate(&self) -> u64 {
        let Some(chain) = &self.moving.chain else {
            return 0;
        };
        match chain.fee_rate(6).await {
            Ok(Some(rate)) => rate.to_sat_per_kwu().saturating_mul(4),
            _ => 0,
        }
    }

    /// Out of a hub through a provider, onto Bitcoin, into a hub again
    /// through a provider taking deposits there: a payout to a deposit's
    /// address, estimated from their terms, as the deposit is asked for
    /// only once the move is made.
    fn plan_chain(&self, network: &Network, own: u64) -> Result<Plan, Skipped> {
        let available = self.available();
        let mut routes = Vec::new();
        let added = |h: &&Live<HubTerms>| self.added.contains_key(&h.id);
        // Each hub a provider takes deposits at, and the most it locks there.
        let mut intakes = Vec::new();
        for taker in &network.providers {
            let Some(deposits) = &taker.terms.deposits else {
                continue;
            };
            for to in network.hubs.iter().filter(added) {
                let at = taker.terms.hubs.iter().find_map(|(address, max)| {
                    (Some(address) == to.terms.address.as_ref()).then_some(max.sat_floor())
                });
                if let Some(max) = at {
                    intakes.push((taker, deposits, to, max.min(deposits.max)));
                }
            }
        }
        for provider in &network.providers {
            let Some(chain) = &provider.terms.chain else {
                continue;
            };
            for (taker, deposits, to, max) in &intakes {
                // On Bitcoin, in whole sat.
                // The wallet's claim, budgeted as the wallet does, at the
                // provider's rate or the chain's, the higher.
                let (amount, claim) = chain_claim(
                    self.moving.amount.sat_ceil().max(deposits.min),
                    chain.rate,
                    own,
                );
                let pays = deposits.pays(amount);
                let value = pays.saturating_add(claim);
                if amount > *max || value < chain.min || value > chain.max {
                    continue;
                }
                for from in network.hubs.iter().filter(added) {
                    let swaps_at = from
                        .terms
                        .address
                        .as_ref()
                        .is_some_and(|a| provider.terms.hubs.iter().any(|(at, _)| at == a));
                    let held = available.get(&from.id).copied().unwrap_or_default();
                    let locked = chain.pays(value);
                    let lock = self
                        .wallet
                        .lock_fee(self.url(&from.id), locked)
                        .unwrap_or_default();
                    // The provider's fee and its miners', the claim's and
                    // the lock's; then the deposit's.
                    let pays_msat = Msat::from_sat(pays).unwrap_or(Msat::MAX);
                    let costs = locked.saturating_sub(pays_msat).saturating_add(lock);
                    if swaps_at && held >= Msat::sats(pays).saturating_add(costs) {
                        let quoted = costs.saturating_add(Msat::sats(pays.saturating_sub(amount)));
                        routes.push((provider, taker, from, to, Msat::sats(amount), quoted));
                    }
                }
            }
        }
        let (via, taker, from, to, amount, quoted) = pick(&routes).ok_or_else(|| {
            Skipped::NoRoute(
                "no provider pays out of a hub holding enough to a provider taking deposits".into(),
            )
        })?;
        Ok(Plan {
            kind: Kind::Chain,
            source: from.id.clone(),
            target: to.id.clone(),
            via: Some(via.id.clone()),
            into_via: Some(taker.id.clone()),
            amount: *amount,
            quoted: *quoted,
        })
    }

    /// The payout, then the deposit it pays: `progress` told once the payout
    /// is made, its value then on its way out of the wallet's sight, and how
    /// long the swap took, from asking the provider to its coin being on
    /// the network: what follows, blocks and the hub's claim, is waiting for
    /// the chain.
    async fn carry_chain(
        &self,
        plan: &Plan,
        (from, to): (&str, &str),
        progress: &Progress,
    ) -> Result<(), String> {
        let wallet = &self.wallet;
        let chain = self.moving.chain.as_ref().ok_or("no chain")?;
        let provider = self.provider_url(plan)?;
        let taker = self.url_of(plan.into_via.as_deref())?;
        // A whole number of sat, as planned.
        let amount = plan.amount.sat_floor();
        let mut deposit = (wallet.deposit_through(&taker, to, amount))
            .await
            .map_err(said)?;
        let terms = match (&deposit.terms, &deposit.state) {
            (_, DepositState::Canceled(why)) => return Err(format!("no deposit: {why}")),
            (Some(terms), _) => terms.clone(),
            _ => return Err("the deposit has no terms".into()),
        };
        let rate = match chain.fee_rate(6).await {
            Ok(Some(rate)) => rate.max(FeeRate::BROADCAST_MIN),
            _ => FeeRate::BROADCAST_MIN,
        };
        // Within what was planned, but for the deposit's fee, as it asks it
        // now: refused, nothing paid, if that alone is more.
        let max_fee = payout_allowance(plan.quoted, amount, terms.pays)
            .map(with_headroom)
            .ok_or_else(|| {
                format!(
                    "the deposit's fee, {} sat, passes what the move was quoted, {}",
                    terms.pays.saturating_sub(amount),
                    crate::format::msat(plan.quoted)
                )
            })?;
        let swap_began = tokio::time::Instant::now();
        let quote = wallet
            .payout_quote(&provider, from, &terms.address, terms.pays, max_fee, rate)
            .await
            .map_err(said)?;
        progress.set_paid();
        let mut payout = wallet.payout(&quote).await.map_err(said)?;
        loop {
            if let PayoutState::Failed(why) = &payout.state {
                return Err(format!("the payout failed: {why}"));
            }
            match &deposit.state {
                DepositState::Received => return Ok(()),
                DepositState::Canceled(why) => return Err(format!("the deposit failed: {why}")),
                DepositState::Refunded(_) => return Err("the deposit was refunded".into()),
                _ => {}
            }
            // Closely until the provider's coin is out, so that the swap is
            // timed to the second; then as the chain moves.
            let wait = match progress.coin_seen() {
                false => Duration::from_secs(2),
                true => Duration::from_secs(10),
            };
            tokio::time::sleep(wait).await;
            if !matches!(payout.state, PayoutState::Done) {
                match wallet.follow_payout(&payout.hash, &Blocks(chain)).await {
                    Ok(followed) => payout = followed,
                    Err(licash_wallet::Error::Pending { .. }) => {}
                    Err(e) => tracing::debug!("following a payout: {e}"),
                }
                broadcast_claims(wallet, chain).await;
                if let Ok(seen) = wallet.payout_progress(&payout.hash) {
                    if seen.coin.is_some() {
                        let confirmed = seen.coin_height.is_some();
                        progress.see_coin(swap_began.elapsed(), confirmed);
                    }
                }
            }
            // Its payment found once deep enough, told to the provider.
            if let Err(e) = wallet.find_deposit_payments(&Blocks(chain)).await {
                tracing::debug!("looking for a deposit's payment: {e}");
            }
            if let Ok(followed) = wallet.follow_deposit(&deposit.hash).await {
                deposit = followed;
            }
        }
    }

    fn provider_url(&self, plan: &Plan) -> Result<String, String> {
        self.url_of(plan.via.as_deref())
    }

    /// The URL of the provider of `id`, as it answered last.
    fn url_of(&self, id: Option<&str>) -> Result<String, String> {
        let id = id.ok_or("no provider")?;
        let services = self.moving.store.services().map_err(|e| e.to_string())?;
        let service = services.into_iter().find(|s| s.id == id);
        // The URL it answered at last: the one it was planned with.
        let network = network(&self.moving.store, self.moving.fresh).map_err(|e| e.to_string())?;
        network
            .providers
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.url)
            .or_else(|| service.and_then(|s| s.urls.into_iter().next()))
            .ok_or_else(|| "the provider is gone".into())
    }

    /// Tell the page where the budget stands.
    fn show(&mut self, network: &Network) -> anyhow::Result<()> {
        let now = store::now();
        let month = self
            .moving
            .store
            .actions_since(now - millis(budget::MONTH))?;
        let plans: Vec<(Kind, bool, Option<i64>)> = Kind::ALL
            .into_iter()
            .map(|k| (k, self.enabled(k), self.next.get(&k).copied()))
            .collect();
        let balance = self.total();
        let mut budget = Budget::new(self.moving.monthly, &month, balance, &plans);
        for kind in &mut budget.kinds {
            kind.waiting = self.waiting.get(&kind.kind).cloned();
        }
        self.notes.clear();
        if balance.unwrap_or_default() < self.moving.amount {
            self.notes.push(format!(
                "The wallet holds less than a move, {}: fund it at a hub.",
                crate::format::msat(self.moving.amount)
            ));
        }
        if network.hubs.is_empty() {
            self.notes.push("No hub answers now.".into());
        }
        for (id, why) in &self.refused {
            let host = network
                .hubs
                .iter()
                .find(|h| &h.id == id)
                .map_or_else(|| crate::format::short(id), |h| crate::view::host(&h.url));
            self.notes
                .push(format!("The wallet can't use {host}: {why}"));
        }
        budget.notes = self.notes.clone();
        *self.moving.shown.lock().unwrap_or_else(|e| e.into_inner()) = Some(budget);
        Ok(())
    }
}

/// The claims of payouts not done broadcast: one the chain refuses is
/// broadcast again next time, as its coin may not be in its view yet.
async fn broadcast_claims<T: Transport>(wallet: &Wallet<T>, chain: &Source) {
    for claim in wallet.payout_claims().unwrap_or_default() {
        if let Err(e) = chain.broadcast(&claim).await {
            tracing::debug!(txid = %claim.compute_txid(), "claim not broadcast: {e:#}");
        }
    }
}

/// `run` within `patience`, or why not.
async fn within(
    patience: Duration,
    run: impl Future<Output = Result<(), String>>,
) -> Result<(), String> {
    tokio::time::timeout(patience, run)
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "not done in {}",
                crate::format::millis(patience.as_millis() as u64)
            ))
        })
}

fn said(e: licash_wallet::Error) -> String {
    e.to_string()
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The limits of a swap of `amount` on a network whose blocks take
/// `block_secs`: the usual, its margin's ceiling and spare at least as
/// many blocks as [`LOCKED`] is.
fn limits_for(amount: Msat, block_secs: u64) -> SwapLimits {
    let usual = SwapLimits::usual(amount);
    let blocks = locked_blocks(block_secs);
    SwapLimits {
        margin: usual.margin.max(blocks),
        spare: usual.spare.map(|spare| spare.max(blocks)),
        ..usual
    }
}

/// Blocks a lock paying an invoice may keep its notes on a network whose
/// blocks take `block_secs` ([`LOCKED_BLOCKS`]).
fn locked_for(block_secs: u64) -> u32 {
    LOCKED_BLOCKS.max(locked_blocks(block_secs))
}

/// [`LOCKED`] in blocks of `block_secs`.
fn locked_blocks(block_secs: u64) -> u32 {
    u32::try_from(LOCKED.as_secs() / block_secs.max(1)).unwrap_or(u32::MAX)
}

/// `items` in a random order.
fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let j = (OsRng.next_u64() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// What a payout may cost on top of what it pays, `pays`, for a deposit of
/// `amount` sat whose move was quoted `quoted` in all: none if the
/// deposit's own fee, which its provider names when asked, leaves nothing.
fn payout_allowance(quoted: Msat, amount: u64, pays: u64) -> Option<Msat> {
    quoted.checked_sub(Msat::from_sat(pays.checked_sub(amount)?)?)
}

/// What a move is recorded as having cost, `measured` being what the wallet
/// holds less after it (none if it could not be seen), trusted once the
/// move is `settled`. One not settled is recorded at the quote at least, so
/// that the budget is not overspent. A move made never costs nothing: a
/// measure of nothing, which a payment arriving meanwhile may have hidden
/// the cost in, is the quote. A failed one that `paid` is the quote too: its
/// value may be on its way on Bitcoin still, out of the wallet's sight.
fn recorded_cost(
    settled: bool,
    made: bool,
    paid: bool,
    measured: Option<Msat>,
    quoted: Msat,
) -> Option<Msat> {
    match (settled, made) {
        (_, false) if paid => Some(quoted),
        (true, true) => measured.map(|m| if m == Msat::ZERO { quoted } else { m }),
        (true, false) => measured,
        (false, _) => Some(measured.unwrap_or_default().max(quoted)),
    }
}

/// What a payout may cost beyond what it was planned at: a tenth and 100 sat.
/// A move is planned from a provider's terms as last probed, minutes old, and
/// paid at what it asks now: its miners' share follows the chain's fee
/// estimate, which on 30 second blocks moved a quote of 1,037.9 sat to 1,112
/// between the two, and the move was refused. What the move cost is recorded
/// whatever it is.
fn with_headroom(allowance: Msat) -> Msat {
    let tenth = Msat::from_msat(allowance.msat() / 10);
    allowance.saturating_add(tenth.max(Msat::sats(100)))
}

/// What paying an invoice asking `asks` may cost, the payer's fee and the
/// hub's on its lock, for a receipt of `amount` whose move was quoted
/// `quoted` in all: none if the receipt's fee, as its invoice asks it,
/// leaves nothing.
fn invoice_allowance(quoted: Msat, amount: Msat, asks: Msat) -> Option<Msat> {
    quoted.checked_sub(asks.checked_sub(amount)?)
}

/// One of `items`, at random.
fn pick<T>(items: &[T]) -> Option<&T> {
    if items.is_empty() {
        return None;
    }
    items.get((OsRng.next_u64() % items.len() as u64) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A payout may cost what the move was quoted less the deposit's fee
    /// as its provider asks it: nothing, refused, if that fee is more,
    /// however much more, rather than a ceiling wrapping around.
    #[test]
    fn a_payout_may_cost_what_the_deposit_leaves_of_the_quote() {
        // 300 sat quoted, a deposit of 2,000 asking 2,100: 200 left.
        let quoted = Msat::sats(300);
        assert_eq!(
            payout_allowance(quoted, 2_000, 2_100),
            Some(Msat::sats(200))
        );
        assert_eq!(payout_allowance(quoted, 2_000, 2_300), Some(Msat::ZERO));
        assert_eq!(payout_allowance(quoted, 2_000, 2_301), None);
        assert_eq!(payout_allowance(quoted, 2_000, u64::MAX), None);
        // Asking less than it locks is no deposit's.
        assert_eq!(payout_allowance(quoted, 2_000, 1_999), None);
        // What is quoted to the msat counts to the msat.
        let quoted = Msat::from_msat(300_500);
        assert_eq!(
            payout_allowance(quoted, 2_000, 2_100),
            Some(Msat::from_msat(200_500))
        );
    }

    #[test]
    fn a_chain_move_budgets_its_claim_at_the_higher_rate_and_pays_out_enough_for_it() {
        // Calm: the provider's rate, 3 sat/vB, and the amount stands.
        assert_eq!(chain_claim(4_000, 3_000, 2_000), (4_000, 1_440));
        // A spike to 6.5 sat/vB over the provider's 3: the claim follows it,
        // and a payout smaller than claim and dust rises to them.
        assert_eq!(chain_claim(3_032, 3_000, 6_469), (3_436, 3_106));
        assert_eq!(chain_claim(9_000, 3_000, 6_469), (9_000, 3_106));
        // No rate known, the least relayed: 1 sat/vB.
        assert_eq!(chain_claim(1_000, 0, 0), (1_000, 480));
    }

    #[test]
    fn a_move_made_is_never_recorded_as_costing_nothing() {
        let quoted = Msat::from_msat(5_000);
        let some = |n| Some(Msat::from_msat(n));
        assert_eq!(
            recorded_cost(true, true, true, some(0), quoted),
            some(5_000)
        );
        assert_eq!(
            recorded_cost(true, true, false, some(0), quoted),
            some(5_000)
        );
        assert_eq!(
            recorded_cost(true, true, true, some(3_000), quoted),
            some(3_000)
        );
        assert_eq!(recorded_cost(true, true, true, None, quoted), None);
        assert_eq!(recorded_cost(true, false, false, some(0), quoted), some(0));
        assert_eq!(
            recorded_cost(true, false, true, some(0), quoted),
            some(5_000)
        );
        assert_eq!(
            recorded_cost(false, true, true, some(3_000), quoted),
            some(5_000)
        );
        assert_eq!(
            recorded_cost(false, true, true, some(9_000), quoted),
            some(9_000)
        );
        assert_eq!(
            recorded_cost(false, false, false, None, quoted),
            some(5_000)
        );
    }

    #[test]
    fn a_payout_may_cost_a_tenth_or_100_sat_more_than_it_was_planned_at() {
        // The move that failed: planned at 1,037.9 sat, asked 1,112.
        let planned = Msat::from_msat(1_037_900);
        assert!(with_headroom(planned) >= Msat::from_msat(1_112_000));
        // Little planned, 100 sat; much, a tenth.
        assert_eq!(with_headroom(Msat::ZERO), Msat::sats(100));
        assert_eq!(with_headroom(Msat::sats(500)), Msat::sats(600));
        assert_eq!(with_headroom(Msat::sats(5_000)), Msat::sats(5_500));
        assert_eq!(with_headroom(Msat::MAX), Msat::MAX);
    }

    /// A probe lost over Tor takes no service out of the moves: it is used
    /// while a probe of it answered lately, at the URL that answered last.
    #[test]
    fn a_service_answering_lately_is_used_at_the_url_that_answered_last() {
        use crate::store::{Probe, Role, Service, Store};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
        let now = store::now();
        let (a, b) = ("https://a.example", "https://b.example");
        store
            .seen(&Service {
                id: "hub".into(),
                role: Role::Hub,
                key: None,
                name: None,
                urls: vec![a.into(), b.into()],
                first_seen: now,
                last_seen: now,
            })
            .unwrap();
        let info = include_str!("../tests/fixtures/hub.json");
        store.terms_seen("hub", now - 50_000, info).unwrap();
        for (ago, url, ok) in [(50_000, a, true), (40_000, b, true), (20_000, a, false)] {
            store
                .probed(&Probe {
                    at: now - ago,
                    service: "hub".into(),
                    url: url.into(),
                    ok,
                    open_ms: None,
                    rtt_ms: None,
                    info_ms: None,
                    error: None,
                })
                .unwrap();
        }
        let hubs = network(&store, 60_000).unwrap().hubs;
        assert_eq!(hubs.len(), 1, "its last probe failed, an earlier answered");
        assert_eq!(hubs[0].url, b);
        let hubs = network(&store, 30_000).unwrap().hubs;
        assert!(hubs.is_empty(), "none answered this recently");
    }

    #[test]
    fn no_route_is_tried_again_sooner_than_no_budget() {
        let route = Skipped::NoRoute("none".into()).retry();
        let budget = Skipped::Unaffordable(Msat::sats(100)).retry();
        assert!(route < budget);
        assert!(route >= Duration::from_secs(60), "not a busy loop");
    }
}

#[cfg(test)]
mod lightning_tests {
    use serde_json::json;

    use super::*;

    /// Mutinynet's provider as it said itself on 2026-12-03: it makes
    /// receipts' invoices, and pays them in notes at both its hubs.
    const PROVIDER: &str = include_str!("../tests/fixtures/provider.json");

    const AMOUNT: Msat = Msat::sats(2_000);

    /// The hub's fee on a lock, as these tests have it.
    const LOCK_FEE: Msat = Msat::sats(2);

    /// The provider's fee on a receipt of 2,000 sat (1 sat and 1,000 ppm),
    /// its fee on the 2,003 sat its invoice asks (the same), and the hub's.
    const QUOTED: Msat = Msat::from_msat(3_000 + 3_003 + 2_000);

    /// The addresses of the two hubs the provider swaps at.
    fn addresses() -> [Value; 2] {
        let info: Value = serde_json::from_str(PROVIDER).unwrap();
        [0, 1].map(|i| info["hubs"][i]["address"].clone())
    }

    /// The network of those hubs, `hub0` and `hub1`, and of `providers`.
    fn network(providers: Vec<Live<ProviderTerms>>) -> Network {
        let hubs = (addresses().into_iter().enumerate())
            .map(|(i, address)| Live {
                id: format!("hub{i}"),
                url: format!("https://hub{i}.example"),
                terms: HubTerms {
                    address: Some(address),
                    ..HubTerms::default()
                },
            })
            .collect();
        Network { hubs, providers }
    }

    /// A provider `id` saying the provider's info as `edit` changes it.
    fn provider(id: &str, edit: impl FnOnce(&mut Value)) -> Live<ProviderTerms> {
        let mut info: Value = serde_json::from_str(PROVIDER).unwrap();
        edit(&mut info);
        Live {
            id: id.into(),
            url: format!("https://{id}.example"),
            terms: terms::provider(&info.to_string()).unwrap(),
        }
    }

    /// A provider making no invoices and paying none, as Mutinynet's other
    /// provider, of no Lightning node.
    fn swapping_only(id: &str) -> Live<ProviderTerms> {
        provider(id, |info| {
            let info = info.as_object_mut().unwrap();
            info.remove("lightning");
            info.remove("receive");
        })
    }

    /// A provider making no invoices and paying those of `node` in notes
    /// through its peer, at any hub, for a lock of `blocks`, at a fee of 2
    /// sat and 2,000 ppm.
    fn peer(id: &str, node: &str, blocks: u32) -> Live<ProviderTerms> {
        provider(id, |info| {
            info.as_object_mut().unwrap().remove("receive");
            let notes = json!({"node": node, "fee": {"base_msat": 2_000, "ppm": 2_000},
                "blocks": blocks});
            info["lightning"]["node"] = json!("02".to_owned() + &"ee".repeat(32));
            info["lightning"]["notes"] = json!([notes]);
        })
    }

    /// The receipts' node of the fixture's provider.
    fn node() -> String {
        let info: Value = serde_json::from_str(PROVIDER).unwrap();
        info["lightning"]["notes"][0]["node"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    type Route = (String, String, String, String, Msat, Msat);

    /// The routes of `network`, sorted, from the wallet holding enough at
    /// the hubs of `held` alone, within a margin of `margin` blocks and a
    /// fee of `fee`: receiver, payer, from, to, amount and quote.
    fn routes(network: &Network, held: &[&str], margin: u32, fee: Msat) -> Vec<Route> {
        let locking = |id: &str, _| held.contains(&id).then_some(LOCK_FEE);
        let found = lightning_routes(network, AMOUNT, (fee, margin), |_| true, locking);
        let mut routes: Vec<Route> = (found.iter())
            .map(|r| {
                let ids = [r.receiver, r.payer].map(|p| p.id.clone());
                let [receiver, payer] = ids;
                (
                    receiver,
                    payer,
                    r.from.id.clone(),
                    r.to.id.clone(),
                    r.amount,
                    r.quoted,
                )
            })
            .collect();
        routes.sort();
        routes
    }

    fn route(payer: &str, from: &str, to: &str, quoted: Msat) -> Route {
        (
            "a".into(),
            payer.into(),
            from.into(),
            to.into(),
            AMOUNT,
            quoted,
        )
    }

    #[test]
    fn a_provider_paying_its_own_receipts_in_notes_moves_both_ways_between_its_hubs() {
        let network = network(vec![provider("a", |_| {})]);
        let fee = SwapLimits::usual(AMOUNT).fee;
        assert_eq!(
            routes(&network, &["hub0", "hub1"], 200, fee),
            [
                route("a", "hub0", "hub0", QUOTED),
                route("a", "hub0", "hub1", QUOTED),
                route("a", "hub1", "hub0", QUOTED),
                route("a", "hub1", "hub1", QUOTED),
            ]
        );
        // Only from where the wallet holds enough.
        assert_eq!(
            routes(&network, &["hub1"], 200, fee),
            [
                route("a", "hub1", "hub0", QUOTED),
                route("a", "hub1", "hub1", QUOTED),
            ]
        );
        // Only to the hubs it pays its receipts in notes at, those it trusts.
        let one = provider("a", |info| {
            info["lightning"]["notes"][0]["hubs"] = json!([addresses()[1]]);
        });
        assert_eq!(
            routes(&self::network(vec![one]), &["hub0"], 200, fee),
            [route("a", "hub0", "hub1", QUOTED)]
        );
    }

    #[test]
    fn no_route_is_made_without_a_provider_paying_a_receipt_in_notes() {
        let fee = SwapLimits::usual(AMOUNT).fee;
        let held = ["hub0", "hub1"];
        // Making no invoices and paying none.
        let network = network(vec![swapping_only("b")]);
        assert_eq!(routes(&network, &held, 200, fee), []);
        // Its receipts paid over Lightning only: the observatory has no node.
        let network = self::network(vec![provider("a", |info| {
            info["lightning"].as_object_mut().unwrap().remove("notes");
        })]);
        assert_eq!(routes(&network, &held, 200, fee), []);
        // Paying in notes but making no invoices.
        let network = self::network(vec![provider("a", |info| {
            info.as_object_mut().unwrap().remove("receive");
        })]);
        assert_eq!(routes(&network, &held, 200, fee), []);
        // Above the provider's stock at the receipt's hub.
        let network = self::network(vec![provider("a", |info| {
            info["hubs"][0]["max_msat"] = json!(1_999_999);
            info["hubs"][1]["max_msat"] = json!(1_999_999);
        })]);
        assert_eq!(routes(&network, &held, 200, fee), []);
        // A hub not added to the wallet is paid into by none.
        let network = self::network(vec![provider("a", |_| {})]);
        let found = lightning_routes(
            &network,
            AMOUNT,
            (SwapLimits::usual(AMOUNT).fee, LOCKED_BLOCKS),
            |id| id != "hub1",
            |id, _| (id == "hub0").then_some(LOCK_FEE),
        );
        assert!(found.iter().all(|r| r.to.id == "hub0"));
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn a_peer_pays_a_receipt_in_notes_from_a_hub_its_receiver_takes_no_lock_at() {
        // The receiver at hub1 alone; its peer at both.
        let receiver = provider("a", |info| {
            info["hubs"] = json!([info["hubs"][1].clone()]);
            info["lightning"]["notes"][0]["hubs"] = json!([addresses()[1]]);
        });
        let network = network(vec![receiver, peer("p", &node(), 121), swapping_only("b")]);
        let fee = SwapLimits::usual(AMOUNT).fee;
        // Its fee on the 2,003 sat asked: 2 sat and 4.006.
        let quoted = Msat::from_msat(3_000 + 6_006 + 2_000);
        assert_eq!(
            routes(&network, &["hub0"], 200, fee),
            [route("p", "hub0", "hub1", quoted)]
        );
        // A lock of its 121 blocks and the wallet's 3, within the margin.
        assert_eq!(routes(&network, &["hub0"], 124, fee).len(), 1);
        assert_eq!(routes(&network, &["hub0"], 123, fee), []);
        // A peer paying another node's invoices pays none of these.
        let other = "03".to_owned() + &"dd".repeat(32);
        let receiver = provider("a", |info| {
            info["hubs"] = json!([info["hubs"][1].clone()]);
        });
        let network = self::network(vec![receiver, peer("p", &other, 121)]);
        assert_eq!(routes(&network, &["hub0"], 200, fee), []);
    }

    #[test]
    fn a_route_costing_more_than_a_swap_may_is_not_taken() {
        let network = network(vec![provider("a", |_| {})]);
        assert_eq!(routes(&network, &["hub0"], 200, QUOTED).len(), 2);
        let less = QUOTED.checked_sub(Msat::from_msat(1)).unwrap();
        assert_eq!(routes(&network, &["hub0"], 200, less), []);
    }

    /// An invoice's payment may cost what the move was quoted less the
    /// receipt's fee, as its invoice asks it: nothing, refused, if that fee
    /// is more, however much more.
    #[test]
    fn a_payment_may_cost_what_the_receipts_fee_leaves_of_the_quote() {
        let (quoted, amount) = (Msat::sats(8), Msat::sats(2_000));
        let asks = |sat: u64| Msat::sats(2_000 + sat);
        assert_eq!(
            invoice_allowance(quoted, amount, asks(3)),
            Some(Msat::sats(5))
        );
        assert_eq!(invoice_allowance(quoted, amount, asks(8)), Some(Msat::ZERO));
        assert_eq!(invoice_allowance(quoted, amount, asks(9)), None);
        assert_eq!(invoice_allowance(quoted, amount, Msat::MAX), None);
        // Asking less than it pays is no receipt's.
        assert_eq!(invoice_allowance(quoted, amount, Msat::sats(1_999)), None);
        // To the msat.
        let asks = Msat::from_msat(2_003_001);
        assert_eq!(
            invoice_allowance(quoted, amount, asks),
            Some(Msat::from_msat(4_999))
        );
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn a_margin_is_as_many_blocks_as_twelve_hours_where_blocks_are_quick() {
        // Bitcoin's 10 minutes: 72 blocks, no more than the wallet's usual
        // spare nor its ceiling; a payment's lock as many as 210.
        let amount = Msat::sats(2_000);
        assert_eq!(limits_for(amount, 600), SwapLimits::usual(amount));
        assert_eq!(locked_for(600), LOCKED_BLOCKS);
        // Mutinynet's 30 seconds: 1,440 at any hub, so a provider asking
        // for more than the usual spare is not refused for what is a few
        // hours.
        let quick = limits_for(amount, 30);
        assert_eq!((quick.margin, quick.spare), (1_440, Some(1_440)));
        assert_eq!(locked_for(30), 1_440);
        assert_eq!(limits_for(amount, 0).margin, 43_200, "no division by zero");
        assert_eq!(locked_for(0), 43_200);
    }

    #[test]
    fn a_shuffle_keeps_every_route() {
        let mut routes: Vec<u32> = (0..20).collect();
        shuffle(&mut routes);
        routes.sort_unstable();
        assert_eq!(routes, (0..20).collect::<Vec<_>>());
        let mut none: Vec<u32> = Vec::new();
        shuffle(&mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn a_swap_is_timed_by_its_coin_seen_unconfirmed_and_only_once() {
        let progress = Progress::default();
        assert_eq!(progress.swapped(), None);
        progress.see_coin(Duration::from_millis(38_000), false);
        progress.see_coin(Duration::from_millis(90_000), false);
        assert_eq!(progress.swapped(), Some(38_000), "the first sight");
        assert!(progress.coin_seen());
    }

    #[test]
    fn a_coin_first_seen_in_a_block_leaves_the_swap_untimed() {
        let progress = Progress::default();
        progress.see_coin(Duration::from_millis(95_000), true);
        assert!(progress.coin_seen(), "the polls relax");
        assert_eq!(progress.swapped(), None, "a block wait is not the swap");
        progress.see_coin(Duration::from_millis(100_000), false);
        assert_eq!(progress.swapped(), None, "nor is a later sight");
    }
}
