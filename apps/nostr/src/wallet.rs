//! A [`Wallet`]'s payments through mailboxes: paying a payment code, and
//! taking what its own mailbox holds; and the swap providers announced
//! that swap between two of its hubs, or pay notes out on Bitcoin.

use std::{
    collections::{hash_map::RandomState, HashMap, HashSet},
    future::Future,
    hash::BuildHasher,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, ensure};
use bitcoin::FeeRate;
use futures_util::{
    future::{join, join_all},
    stream::{self, StreamExt},
};

use licash_api::{Info, Payment};
use licash_wallet::{
    hub_ways, rank_hubs, DepositOffer, DonationAddress, Error, HubId, HubWays, LicashCode, Msat,
    Paid, PaymentCode, PaymentNote, PayoutQuote, ProviderKind, ProviderOffer, ReceiveOffer,
    Received, SwapLimits, SwapQuote, SwapState, Transport, ViaQuote, Wallet, Witnessed,
    REFERENCE_AMOUNT,
};

use crate::{mailbox, watch::Watch, Found, Role, Route, LIFETIME};

/// How long a service announced has to answer, at all its URLs together:
/// one announcing URLs that never answer holds a look no longer.
/// The outputs a payment makes: the payee's note and the change.
const PAYMENT_OUTPUTS: usize = 2;

const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the other swap providers asked for a quote have to answer once
/// one did, at most: those slower are left out rather than hold up the
/// owner, as one gone (say, the onion service of a provider redeployed
/// under a new key, its old announcement still valid) never answers and
/// would hold each quote [`ANSWER_TIMEOUT`]. At least [`QUOTE_GRACE_LEAST`],
/// else as long again as the first took: providers reached the same way
/// answer in comparable times.
const QUOTE_GRACE: Duration = Duration::from_secs(4);

/// How long the other swap providers asked have to answer once one did, at
/// least ([`QUOTE_GRACE`]).
const QUOTE_GRACE_LEAST: Duration = Duration::from_secs(1);

/// The most services announced asked at once: hubs are all asked, and
/// providers the wallet heard from besides [`STRANGERS`].
const ASKED_AT_ONCE: usize = 32;

/// The most hubs announced asked in one look for them, in an order of its
/// own: announcing is free, so a flood of announcements, each naming URLs
/// that never answer, holds a look [`ANSWER_TIMEOUT`] for each
/// [`ASKED_AT_ONCE`] of these at most. The others are told of as not
/// answering.
const HUBS_ASKED: usize = 2 * ASKED_AT_ONCE;

/// How long the swap providers announced, as last found, are used without
/// looking for them again: well within an announcement's [`LIFETIME`].
const KEPT_FOR: Duration = Duration::from_secs(30 * 60);

/// How long what a hub said of itself serves a quote: its height is the
/// one a swap's lock is judged by, and a block comes in 30 s on Mutinynet.
const HUB_FRESH: Duration = Duration::from_secs(60);

/// The most providers asked at once that the wallet neither was served by
/// before nor heard answer within [`KEPT_FOR`]: announcing is free, so a
/// flood of announcements, each naming URLs that never answer, costs each
/// quote this many askings at most, not one for each.
const STRANGERS: usize = 16;

/// The swap providers announced, as last found on some relays for a
/// network: quotes ask them without looking for them first, as the
/// wallet's owner waits, once looked for out of sight
/// ([`Announcements::refresh`]). What they say is only where to ask them:
/// each is still asked, and must answer as the key that announced it.
/// None kept, or none of those answering, a quote looks for them as it
/// did: one never refreshed keeps none, each quote looking. Each provider
/// is asked first at the URL it last answered at, for half an hour after,
/// while it still announces it: one of its URLs down (say, an onion
/// service not opening) is not waited on again for each quote. The relays
/// stay connected between refreshes, pushing each provider announced
/// since as it is ([`Watch`]).
#[derive(Default)]
pub struct Announcements {
    kept: Mutex<Option<Kept>>,
    /// The relays watched for providers, once refreshed.
    watch: Mutex<Option<Arc<Watch>>>,
    /// By the key that announced it, the URL each provider last answered
    /// at as that key, and since when.
    answered: Mutex<HashMap<String, (String, Instant)>>,
    /// By URL, when each hub was last asked what it says of itself before
    /// a quote ([`swap_providers_with`]).
    hubs: Mutex<HashMap<String, Instant>>,
    /// The order the [`STRANGERS`] asked are taken in: this wallet's
    /// own, which no announcer can choose its keys to come first in.
    order: RandomState,
}

/// Announcements found, and where and when.
struct Kept {
    found: Vec<Found>,
    relays: Vec<String>,
    network: String,
    at: Instant,
}

/// `relays` in order, once each: the same set however listed.
fn set_of(relays: &[String]) -> Vec<String> {
    let mut set = relays.to_vec();
    set.sort();
    set.dedup();
    set
}

impl Announcements {
    /// Whether the hub at `url` was not asked what it says of itself within
    /// [`HUB_FRESH`], for a quote.
    fn hub_stale(&self, url: &str) -> bool {
        let hubs = self.hubs.lock().unwrap_or_else(|e| e.into_inner());
        hubs.get(url).is_none_or(|at| at.elapsed() >= HUB_FRESH)
    }

    fn hub_asked(&self, url: &str) {
        let mut hubs = self.hubs.lock().unwrap_or_else(|e| e.into_inner());
        hubs.insert(url.to_owned(), Instant::now());
    }

    /// Look for the swap providers announced on `relays` for `network`,
    /// through `route`, and keep them: how many. Those kept before stay,
    /// should none answer.
    pub async fn refresh(
        &self,
        relays: &[String],
        route: &Route,
        network: &str,
    ) -> anyhow::Result<usize> {
        let relays = set_of(relays);
        let kept = (self.watch.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .filter(|w| w.is(&relays, Role::Swaps, network));
        let watch = match kept {
            Some(watch) => watch,
            None => {
                let watch = Arc::new(Watch::open(&relays, route, Role::Swaps, network).await?);
                *self.watch.lock().unwrap_or_else(|e| e.into_inner()) = Some(watch.clone());
                watch
            }
        };
        let found = crate::reachable(watch.found().await?, route);
        let count = found.len();
        let kept = Kept {
            found,
            relays,
            network: network.to_owned(),
            at: Instant::now(),
        };
        *self.kept.lock().unwrap_or_else(|e| e.into_inner()) = Some(kept);
        Ok(count)
    }

    /// Those kept from `relays` for `network`, found within [`KEPT_FOR`],
    /// those expired since left out: none if none is left.
    fn kept(&self, relays: &[String], network: &str) -> Option<Vec<Found>> {
        let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let kept = kept.as_ref()?;
        if kept.network != network || kept.relays != set_of(relays) || kept.at.elapsed() >= KEPT_FOR
        {
            return None;
        }
        // What the relays watched pushed since, too.
        let watched = (self.watch.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .filter(|w| w.is(&kept.relays, Role::Swaps, network))
            .map(|w| w.kept());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let found: Vec<Found> = (watched.as_ref().unwrap_or(&kept.found).iter())
            .filter(|f| f.at.saturating_add(LIFETIME.as_secs()) > now)
            .cloned()
            .collect();
        (!found.is_empty()).then_some(found)
    }

    /// The swap providers announced on `relays` for `network` that answer
    /// `ask` as the key that announced them, as `nostr` reads it
    /// ([`answering`]): those kept, else those looked for now through
    /// `route`, should none be kept or none of those answer. Only
    /// [`Announcements::refresh`] keeps them: looking for them here keeps
    /// nothing, so that one never refreshing sees each provider announced
    /// since. Each is asked first where it last answered
    /// ([`Announcements::asked`]).
    async fn answering<Q, Fut>(
        &self,
        (relays, route, network): (&[String], &Route, &str),
        used: &HashSet<String>,
        ask: impl Fn(String) -> Fut,
        nostr: fn(&Q) -> Option<&str>,
    ) -> anyhow::Result<Vec<(Found, String, Q)>>
    where
        Fut: Future<Output = Result<Q, Error>>,
    {
        let mut tried = HashSet::new();
        if let Some(found) = self.kept(relays, network) {
            let found = self.chosen(found, used);
            tried.extend(found.iter().flat_map(|f| f.announcement.urls.clone()));
            let answered = self
                .asked(found, &ask, nostr, Some(QUOTE_GRACE_LEAST))
                .await?;
            if !answered.is_empty() {
                return Ok(answered);
            }
            tracing::info!("no swap provider kept answered: looking for them again");
        }
        let found = crate::discover(relays, route, Role::Swaps, network).await?;
        let found = untried(crate::reachable(found, route), &tried);
        let found = self.chosen(found, used);
        Ok(self
            .asked(found, &ask, nostr, Some(QUOTE_GRACE_LEAST))
            .await?)
    }

    /// Ask each swap provider kept from `relays` for `wallet`'s network,
    /// as a quote would choose them, what it says of itself, waiting on
    /// each: out of sight, so that the next quote finds its connections
    /// open (the Tor client keeps them a while), not opening a circuit to
    /// an onion service, and asks each first where it answered. How many
    /// answered; none asked if none is kept.
    pub async fn warm<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        relays: &[String],
    ) -> Result<usize, Error> {
        Ok(self.infos(wallet, relays).await?.len())
    }

    /// What each swap provider kept from `relays` for `wallet`'s network
    /// says of itself, as [`Announcements::warm`] asks them: those that
    /// answered, none if none is kept.
    pub async fn infos<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        relays: &[String],
    ) -> Result<Vec<licash_api::swaps::Info>, Error> {
        let Some(found) = self.kept(relays, wallet.network().name()) else {
            return Ok(Vec::new());
        };
        let found = self.chosen(found, &HashSet::new());
        let ask = |url: String| async move { wallet.provider_info(&url).await };
        let nostr: fn(&licash_api::swaps::Info) -> Option<&str> = |i| i.nostr.as_deref();
        let answered = self.asked(found, ask, nostr, None).await?;
        Ok(answered.into_iter().map(|(_, _, info)| info).collect())
    }

    /// Those of `found` to ask: each the wallet went through before (at a
    /// URL of `used`) or heard answer within [`KEPT_FOR`], and
    /// [`STRANGERS`] of the others at most, in an order of its own, as
    /// found.
    fn chosen(&self, found: Vec<Found>, used: &HashSet<String>) -> Vec<Found> {
        let mut ask: Vec<bool> = {
            let answered = self.answered.lock().unwrap_or_else(|e| e.into_inner());
            let heard =
                |f: &Found| (answered.get(&f.key)).is_some_and(|(_, at)| at.elapsed() < KEPT_FOR);
            found
                .iter()
                .map(|f| {
                    let mut urls = f.announcement.urls.iter();
                    urls.any(|u| used.contains(u.trim().trim_end_matches('/'))) || heard(f)
                })
                .collect()
        };
        let mut strangers: Vec<(u64, usize)> = (found.iter().enumerate())
            .filter(|(i, _)| !ask[*i])
            .map(|(i, f)| (self.order.hash_one(&f.key), i))
            .collect();
        if strangers.len() <= STRANGERS {
            return found;
        }
        strangers.sort_unstable();
        for (_, i) in &strangers[..STRANGERS] {
            ask[*i] = true;
        }
        tracing::debug!(
            found = found.len(),
            "{} providers never heard from not asked",
            strangers.len() - STRANGERS
        );
        (found.into_iter().zip(ask))
            .filter_map(|(f, ask)| ask.then_some(f))
            .collect()
    }

    /// Those of `found` answering `ask` ([`answering`], waiting on the
    /// others no longer than `least` says), each asked first at the URL it
    /// last answered at, within [`KEPT_FOR`] and while it still announces
    /// it, then at the others in the order announced: where each answers
    /// kept for the next, forgotten for one that does not.
    async fn asked<Q, Fut>(
        &self,
        mut found: Vec<Found>,
        ask: impl Fn(String) -> Fut,
        nostr: fn(&Q) -> Option<&str>,
        least: Option<Duration>,
    ) -> Result<Vec<(Found, String, Q)>, Error>
    where
        Fut: Future<Output = Result<Q, Error>>,
    {
        let lock = || self.answered.lock().unwrap_or_else(|e| e.into_inner());
        {
            let answered = lock();
            for service in &mut found {
                let Some((url, at)) = answered.get(&service.key) else {
                    continue;
                };
                let urls = &mut service.announcement.urls;
                match urls.iter().position(|u| u == url) {
                    Some(i) if at.elapsed() < KEPT_FOR => urls[..=i].rotate_right(1),
                    _ => {}
                }
            }
        }
        let keys: Vec<String> = found.iter().map(|f| f.key.clone()).collect();
        let answering = answering(found, ask, nostr, least).await?;
        let mut answered = lock();
        // Those heard from too long ago count for nothing: forgotten, so
        // that keys announcing once each are kept no longer.
        answered.retain(|_, (_, at)| at.elapsed() < KEPT_FOR);
        for key in keys {
            let at = answering.iter().find(|(f, ..)| f.key == key);
            let Some((_, url, _)) = at else {
                answered.remove(&key);
                continue;
            };
            let same = |(kept, at): &(String, Instant)| kept == url && at.elapsed() < KEPT_FOR;
            if !answered.get(&key).is_some_and(same) {
                answered.insert(key, (url.clone(), Instant::now()));
            }
        }
        Ok(answering)
    }
}

/// A payment made to a payment code, its hub keeping it for the payee if
/// [`Paid::kept`]: [`deliver`] mails it to the payee's mailbox once due.
#[derive(Debug)]
pub struct CodePaid {
    pub paid: Paid,
    pub hub: String,
    pub amount: Msat,
}

/// Pay `amount`, or the amount the code asks, to the wallet of `code` in
/// notes, at a hub it names that `wallet` trusts and holds enough at, its
/// hub asked to keep the payment for the payee, with `note`
/// ([`Wallet::pay_code_saying`]).
/// Returned once its hub released it: nothing is mailed here, but by
/// [`deliver`]. Refused, saying where to pay on Bitcoin if the code says,
/// when no such hub is named.
pub async fn pay<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    amount: Option<Msat>,
    note: &PaymentNote,
) -> anyhow::Result<CodePaid> {
    let amount = asked(wallet, code, amount)?;
    let hub = match &code.licash {
        Some(licash) => wallet.hub_to_pay(licash, amount)?,
        None => None,
    };
    let Some(hub) = hub else {
        return Err(unpayable(code, amount));
    };
    send(wallet, code, hub, amount, note, None).await
}

/// How [`pay_planned`] pays a payment code in notes.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The hub to pay at: one the code names.
    pub hub: String,
    pub amount: Msat,
    /// The hub's fee on the notes the payment spends: at most this once a
    /// swap brought more.
    pub fee: Msat,
    /// The swap bringing what the wallet lacks there first, if it does.
    pub swap: Option<PlannedSwap>,
    /// Whether the wallet trusts the hub, else only visited it
    /// ([`Wallet::visit`]): what the swap brings past the payment stays
    /// there, counted apart, until the owner adds it.
    pub trusted: bool,
}

/// A swap to make before paying ([`Plan::swap`]).
#[derive(Clone, Debug)]
pub struct PlannedSwap {
    /// The hub swapped from: the wallet's other one holding the most.
    pub from: String,
    pub provider: SwapProvider,
    /// The fee of the hub swapped from on the swap's lock.
    pub lock_fee: Msat,
}

impl Plan {
    /// Every fee it pays: the hub's on the payment, and on a swap the
    /// provider's and the lock's.
    pub fn fees(&self) -> Msat {
        let swap = self.swap.as_ref().map_or(Msat::ZERO, |s| {
            s.provider.quote.fee.saturating_add(s.lock_fee)
        });
        self.fee.saturating_add(swap)
    }
}

/// How to pay `amount`, or the amount the code asks, to the wallet of
/// `code` in notes: at a hub it names that `wallet` trusts and holds
/// enough at, else at one it names and `wallet` trusts once a swap brings
/// what the wallet lacks there, from its other hubs holding that much,
/// the most first, through a provider announced on the relays its hubs or
/// that hub name, reached through `route` ([`swap_providers`]), within
/// [`SwapLimits::usual`];
/// else so at a hub the code says where to reach, visited
/// ([`Wallet::visit`]) as the hub it names, by a swap bringing at most
/// twice what the wallet lacks there.
/// Refused as [`pay`] refuses when neither is possible, saying so if a
/// swap was looked for and none found, or while a swap to that hub is
/// under way.
pub async fn plan<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    amount: Option<Msat>,
    route: &Route,
) -> anyhow::Result<Plan> {
    let mut plans = plans(wallet, code, amount, route).await?;
    Ok(plans.remove(0))
}

/// The ways [`plan`] finds of paying `code`: the one it picks first, then
/// those through each other swap provider it could pick instead, in the
/// order it prefers them. Never none: refused as [`plan`] is.
pub async fn plans<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    amount: Option<Msat>,
    route: &Route,
) -> anyhow::Result<Vec<Plan>> {
    let announced = Announcements::default();
    plans_with(wallet, code, amount, route, &announced, SwapLimits::usual).await
}

/// [`plans`], the swap providers announced as `announced` keeps them, a
/// swap of what the wallet lacks within `limits` of it: [`plans`] holds
/// to [`SwapLimits::usual`], an owner seeing each fee before paying may
/// agree to more.
pub async fn plans_with<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    amount: Option<Msat>,
    route: &Route,
    announced: &Announcements,
    limits: fn(Msat) -> SwapLimits,
) -> anyhow::Result<Vec<Plan>> {
    let amount = asked(wallet, code, amount)?;
    let Some(licash) = &code.licash else {
        return Err(unpayable(code, amount));
    };
    if let Some(hub) = wallet.hub_to_pay(licash, amount)? {
        let fee = wallet.send_fee(&hub, amount)?;
        return Ok(vec![Plan {
            hub,
            amount,
            fee,
            swap: None,
            trusted: true,
        }]);
    }
    let relays = hub_relays(wallet)?;
    // Swaps lock at both hubs: of those following a chain.
    let hubs: Vec<_> = wallet
        .hubs()?
        .into_iter()
        .filter(|(_, i)| i.locks.is_some())
        .collect();
    let mut held = wallet.balance()?;
    held.extend(wallet.visited_balance()?);
    let available = |hub: &str| {
        let held = held.iter().find(|b| b.hub == hub);
        held.map_or(Msat::ZERO, |b| b.available)
    };
    // A swap tried, none found: said so, the wallet holding enough elsewhere.
    let mut unswapped = None;
    // Pass 1, the hubs it names that the wallet trusts; pass 2, those it
    // says where to reach, visited, proving they are the ones it names.
    let named = licash.hubs.iter().map(|id| (*id, None));
    let located = licash.locations.iter().map(|(id, url)| (*id, Some(url)));
    for (id, at) in named.chain(located) {
        let trusted = hubs.iter().find(|(_, i)| HubId::of(&i.address) == id);
        let (to, to_info, trusted) = match (trusted, at) {
            (Some((to, info)), None) => (to.clone(), info.clone(), true),
            (None, Some(url)) => match visit(wallet, url, id).await {
                Some((to, info)) => (to, info, false),
                None => continue,
            },
            _ => continue,
        };
        let to = &to;
        if swapping_to(wallet, to)? {
            return Err(under_way(to, None));
        }
        let lacks = wallet.lacks(to, amount)?;
        // Held enough at a hub visited, a swap there brought before.
        if lacks.is_zero() {
            return Ok(vec![Plan {
                hub: to.clone(),
                amount,
                fee: wallet.send_fee(to, amount)?,
                swap: None,
                trusted,
            }]);
        }
        // Providers are looked for where the wallet's hubs and the payee's
        // announce them: one serving the payee's hub may be known there only.
        let mut on = relays.clone();
        let theirs = to_info.mailbox_relays(wallet.network());
        on.extend(theirs.into_iter().filter(|r| !relays.contains(r)));
        if on.is_empty() {
            tracing::info!(%to, "no swap: no hub names relays to find a provider on");
            continue;
        }
        // From each other hub holding what it lacks, the most first: a
        // provider may swap from one and not another.
        let mut others: Vec<_> = (hubs.iter().map(|(url, _)| url))
            .filter(|url| *url != to && available(url) >= lacks)
            .collect();
        others.sort_by_key(|url| std::cmp::Reverse(available(url)));
        for from in others {
            let plans = swap_plans(
                wallet,
                announced,
                (&on, route),
                (from, to),
                lacks,
                limits(lacks),
            )
            .await;
            let plans = plans?.into_iter().map(|(swap, _)| Plan {
                hub: to.clone(),
                amount,
                // Flat: a payee note and a change note.
                fee: wallet.code_spending(&to_info).due(PAYMENT_OUTPUTS),
                swap: Some(swap),
                trusted,
            });
            // Left at a hub not trusted: not much more than needed.
            let plans: Vec<_> = plans
                .filter(|p| {
                    let swaps = p
                        .swap
                        .as_ref()
                        .map_or(Msat::ZERO, |s| s.provider.quote.amount);
                    let near = trusted || swaps <= lacks.saturating_mul(2);
                    if !near {
                        tracing::info!(
                            %swaps,
                            %lacks,
                            "skipped: brings too much to a hub not trusted"
                        );
                    }
                    near
                })
                .collect();
            if !plans.is_empty() {
                return Ok(plans);
            }
            tracing::info!(%from, %to, %lacks, "no swap: no provider found that it can pay");
            unswapped = Some((to.clone(), lacks));
        }
    }
    match unswapped {
        Some((to, lacks)) => Err(unswapped_to(code, amount, &to, lacks)),
        None => Err(unpayable(code, amount)),
    }
}

/// The swaps a provider announced on `relays`, reached through `route`,
/// makes of `lacks` from hub `from` to hub `to` within `limits`, each with
/// what it brings, the wallet able to pay for: those it finds, in the
/// order [`swap_providers_with`] prefers them; none if it finds none.
async fn swap_plans<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    (relays, route): (&[String], &Route),
    (from, to): (&String, &String),
    lacks: Msat,
    limits: SwapLimits,
) -> anyhow::Result<Vec<(PlannedSwap, Msat)>> {
    let pair = (from.as_str(), to.as_str());
    let found = swap_providers_with(wallet, announced, relays, route, pair, lacks, limits).await;
    let found = match found {
        Ok(found) => found,
        Err(e) => {
            tracing::info!(%from, %to, "no swap: {e:#}");
            return Ok(Vec::new());
        }
    };
    let mut plans = Vec::new();
    for provider in found {
        let quote = &provider.quote;
        let lock_fee = match wallet.lock_fee(from, quote.amount.saturating_add(quote.fee)) {
            Ok(fee) => fee,
            Err(Error::Insufficient { .. }) => continue,
            // None found yet: refused, as when it was the first.
            Err(e) if plans.is_empty() => return Err(e.into()),
            Err(e) => {
                tracing::info!(url = %provider.url, "skipped: {e}");
                continue;
            }
        };
        let swapped = quote.amount;
        let swap = PlannedSwap {
            from: from.clone(),
            provider,
            lock_fee,
        };
        plans.push((swap, swapped));
    }
    Ok(plans)
}

/// The hub of `id`, one the wallet does not trust, visited where it was
/// before, else at `url`, where the code says to reach it: as the wallet
/// reaches it, and what it said of itself, once it proves it is that hub.
async fn visit<T: Transport>(wallet: &Wallet<T>, url: &str, id: HubId) -> Option<(String, Info)> {
    let found = || {
        let visited = wallet.visited().ok()?;
        visited
            .into_iter()
            .find(|(_, i)| HubId::of(&i.address) == id)
    };
    let kept = found().map(|(url, _)| url);
    let same =
        |a: &str| kept.as_deref().map(|k| k.trim_end_matches('/')) == Some(a.trim_end_matches('/'));
    let code = Some(url).filter(|url| !same(url));
    for at in kept.as_deref().into_iter().chain(code) {
        match wallet.visit(at, id).await {
            Ok(_) => return found(),
            Err(e) => tracing::info!(url = %at, "not visited: {e}"),
        }
    }
    None
}

/// Refused unless the hub of `plan`, if visited, visited again, proves it
/// is the one visited and charges no more than planned.
async fn charges_as_planned<T: Transport>(wallet: &Wallet<T>, plan: &Plan) -> anyhow::Result<()> {
    let visited = wallet.visited()?;
    let Some((_, kept)) = visited.into_iter().find(|(url, _)| *url == plan.hub) else {
        // Added since: trusted.
        return Ok(());
    };
    let info = wallet.visit(&plan.hub, HubId::of(&kept.address)).await?;
    // Reckoned as planned ([`plans_with`]): without a swap, on the notes
    // held there now; after one, the flat fee of a payment.
    let fee = match &plan.swap {
        None => wallet.send_fee(&plan.hub, plan.amount)?,
        Some(_) => wallet.code_spending(&info).due(PAYMENT_OUTPUTS),
    };
    if fee > plan.fee {
        bail!(
            "nothing paid: hub {} charges {fee} now, more than the {} planned",
            plan.hub,
            plan.fee
        );
    }
    Ok(())
}

/// Pay as `plan` says, to the wallet of `code`: swap first if it says, on
/// the provider's terms as quoted, then pay as [`pay`] does at the hub it
/// names. Refused, nothing paid, if the swap fails or is still under way:
/// paying again once it is done pays from what it brought. Refused before
/// any swap if the hub keeps no `note` ([`Wallet::note_for`]).
pub async fn pay_planned<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    plan: &Plan,
    note: &PaymentNote,
) -> anyhow::Result<CodePaid> {
    let amount = asked(wallet, code, Some(plan.amount))?;
    if !plan.trusted {
        charges_as_planned(wallet, plan).await?;
    }
    let note = wallet.note_for(&plan.hub, note).await?;
    if let Some(swap) = &plan.swap {
        let (provider, hub) = (&swap.provider, &plan.hub);
        let quote = &provider.quote;
        if swapping_to(wallet, hub)? {
            return Err(under_way(hub, None));
        }
        let limits = SwapLimits {
            fee: quote.fee,
            margin: quote.margin,
            spare: None,
        };
        // Held to what was quoted in all: the hub's lock fee included.
        let costs = Some(quote.fee.saturating_add(swap.lock_fee));
        let swapped =
            wallet.swap_within(&provider.url, &swap.from, hub, quote.amount, limits, costs);
        let swapped = swapped.await.map_err(|e| match e {
            Error::Pending { reason, .. } => under_way(hub, Some(&reason)),
            e => e.into(),
        })?;
        match swapped.state {
            SwapState::Done => {}
            SwapState::Failed(why) => bail!(
                "nothing paid: the swap to {hub} failed ({why}), its lock returns once expired"
            ),
            _ => return Err(under_way(hub, None)),
        }
    }
    if plan.trusted && plan.swap.is_none() {
        // Held to what was quoted: the notes held or the hub's terms may
        // have changed since.
        let fee = wallet.send_fee(&plan.hub, amount)?;
        ensure!(
            fee <= plan.fee,
            "nothing paid: the fee is {fee} now, not the {} quoted: quote again",
            plan.fee
        );
    }
    // Held to its fee as planned, whatever fees the hub learns of refusing.
    send(
        wallet,
        code,
        plan.hub.clone(),
        amount,
        &note,
        Some(plan.fee),
    )
    .await
}

/// Whether a swap to the hub at `hub` is under way.
fn swapping_to<T: Transport>(wallet: &Wallet<T>, hub: &str) -> Result<bool, Error> {
    let swaps = wallet.swaps()?.into_iter();
    Ok(swaps
        .filter(|s| s.state == SwapState::Open)
        .any(|s| s.to == hub))
}

/// Nothing paid while a swap to `hub` is under way, for `reason` if known.
fn under_way(hub: &str, reason: Option<&str>) -> anyhow::Error {
    let why = reason.map_or(String::new(), |r| format!(" ({r})"));
    anyhow::anyhow!(
        "nothing paid: a swap to {hub} is under way{why}: once `resume` finishes it, pay again"
    )
}

/// What the payer of `code` pays: `amount`, if the code asks no other.
fn asked<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    amount: Option<Msat>,
) -> anyhow::Result<Msat> {
    code.check(wallet.network())?;
    Ok(match (amount, code.amount) {
        (Some(amount), Some(asked)) if amount != asked => {
            bail!("the code asks for {asked}, not {amount}")
        }
        (Some(amount), _) | (None, Some(amount)) => amount,
        (None, None) => bail!("how much to pay: the code does not say"),
    })
}

/// Why `code` cannot be paid `amount` in notes: where to pay it on
/// Bitcoin, if it says.
fn unpayable(code: &PaymentCode, amount: Msat) -> anyhow::Error {
    let none = format!("no hub it names is one trusted holding {amount} and the fee");
    let onchain = match (&code.silent, &code.address) {
        (Some(silent), _) => Some(silent.to_string()),
        (None, Some(address)) => Some(address.assume_checked_ref().to_string()),
        (None, None) => None,
    };
    match onchain {
        Some(to) => anyhow::anyhow!("{none}: pay {to} on Bitcoin"),
        None => anyhow::anyhow!("{none}"),
    }
}

/// Nothing paid: the wallet holds what `code` asks, `amount`, at another
/// hub, and no swap provider found brings the `lacks` to `to`.
fn unswapped_to(code: &PaymentCode, amount: Msat, to: &str, lacks: Msat) -> anyhow::Error {
    let none = unpayable(code, amount);
    anyhow::anyhow!("{none}, and no swap provider found brings {lacks} to {to} now")
}

/// Pay `amount` to the wallet of `code` at `hub`, kept there for the
/// payee if the hub does, with `note`, its fee at most `max_fee` if given.
async fn send<T: Transport>(
    wallet: &Wallet<T>,
    code: &PaymentCode,
    hub: String,
    amount: Msat,
    note: &PaymentNote,
    max_fee: Option<Msat>,
) -> anyhow::Result<CodePaid> {
    let Some(licash) = &code.licash else {
        return Err(unpayable(code, amount));
    };
    let started = Instant::now();
    let paid = wallet
        .pay_code_within(&hub, licash, amount, note, max_fee)
        .await?;
    tracing::info!(
        hub = %hub,
        took = ?started.elapsed(),
        kept = paid.kept,
        "paid a payment code"
    );
    Ok(CodePaid { paid, hub, amount })
}

/// Payments mailed at once, at most.
const MAILING_AT_ONCE: usize = 4;

/// What [`deliver`] mailed.
#[derive(Debug, Default)]
pub struct Delivered {
    /// The payments mailed, by id, with how many relays took each.
    pub mailed: Vec<(String, usize)>,
    /// The payments not mailed, by id, and why: mailed again later.
    pub failed: Vec<(String, String)>,
}

/// Mail the payments due to their payees' mailboxes ([`Wallet::due`]) on
/// the relays their hubs name, reached through `route`, asked only if any
/// is due, and record how it went. A while: call it out of the payer's
/// way, now and then while [`Wallet::delivering`].
pub async fn deliver<T: Transport>(
    wallet: &Wallet<T>,
    route: impl FnOnce() -> anyhow::Result<Route>,
) -> anyhow::Result<Delivered> {
    let due = wallet.due().await?;
    let mut delivered = Delivered::default();
    if due.is_empty() {
        return Ok(delivered);
    }
    let route = match route() {
        Ok(route) => route,
        Err(e) => {
            let why = format!("{e:#}");
            for due in due {
                wallet.mailed(&due.id, Err(why.clone()))?;
                delivered.failed.push((due.id, why.clone()));
            }
            return Ok(delivered);
        }
    };
    let started = Instant::now();
    for due in due.chunks(MAILING_AT_ONCE) {
        let mailing = due.iter().map(|due| async {
            let content = serde_json::to_string(&due.payment)?;
            mailbox::send(&due.mailbox, &content, &due.relays, &route).await
        });
        for (due, mailed) in due.iter().zip(join_all(mailing).await) {
            let mailed = mailed.map_err(|e| format!("{e:#}"));
            wallet.mailed(&due.id, mailed.clone())?;
            match mailed {
                Ok(relays) => delivered.mailed.push((due.id.clone(), relays)),
                Err(why) => delivered.failed.push((due.id.clone(), why)),
            }
        }
    }
    tracing::info!(
        took = ?started.elapsed(),
        mailed = delivered.mailed.len(),
        failed = delivered.failed.len(),
        "mailed payments due"
    );
    Ok(delivered)
}

/// What [`collect`] found at the hubs and in the mailbox.
#[derive(Debug, Default)]
pub struct Collected {
    /// The payments taken: those the hubs kept first ([`Wallet::collect_inbox`]),
    /// then those mailed, oldest first.
    pub received: Vec<Received>,
    /// Mail not taken, by its identifier, and why: given up for good, or
    /// looked at again, but said once while its mailbox is kept
    /// ([`collect_kept`]).
    pub skipped: Vec<(String, String)>,
    /// Where payments were not looked for, a hub's URL or [`MAILBOX`], and
    /// why: looked for again next time.
    pub failed: Vec<(String, String)>,
    /// What the wallet's extra codes were paid, and paid on to it: taken
    /// among [`Collected::received`] ([`licash_wallet::Inboxed::codes`]).
    pub codes: licash_wallet::CodesCollected,
    /// The mailbox relays whose answer was all a look asks for, where
    /// newer mail may hide an older payment ([`mailbox::Mailbox::full`]).
    pub full: Vec<String>,
}

/// Where [`Collected::failed`] names the mailbox.
pub const MAILBOX: &str = "mailbox";

/// Take the payments the hubs `wallet` trusts keep for it, and those in
/// its mailbox, on the relays its hubs name, reached through `route`, at
/// once: each once, whenever asked again. Refused only if the mailbox
/// was not looked through and no hub keeps payments.
pub async fn collect<T: Transport>(wallet: &Wallet<T>, route: &Route) -> anyhow::Result<Collected> {
    let fetch = async {
        let relays = mailbox_relays(wallet)?;
        let mailbox = mailbox::Mailbox::open(&wallet.mailbox_secret(), &relays, route).await?;
        let mail = mailbox.fetch().await.map(|mail| (mail, mailbox.full()));
        mailbox.close().await;
        mail
    };
    let (inboxed, mail) = join(wallet.collect_inbox(), fetch).await;
    collected(wallet, inboxed?, mail, |_| {}, |_| true)
}

/// [`collect`], looking through `kept`, the mailbox kept connected between
/// calls ([`mailbox::Mailbox`]): opened the first time, and anew once the
/// relays its hubs name change, or when none of those kept answers (their
/// connections gone with the network, say). Mail taken, or taken before,
/// is not opened again while it is kept.
pub async fn collect_kept<T: Transport>(
    wallet: &Wallet<T>,
    route: &Route,
    kept: &mut Option<mailbox::Mailbox>,
) -> anyhow::Result<Collected> {
    let fetch = async {
        let relays = mailbox_relays(wallet)?;
        let secret = wallet.mailbox_secret();
        let fetched = match kept.as_ref().filter(|m| m.is(&secret, &relays)) {
            Some(mailbox) => (mailbox.fetch().await)
                .map(|mail| (mail, mailbox.full()))
                .map_err(|e| tracing::info!("the mailbox kept, opened anew: {e:#}")),
            None => Err(()),
        };
        match fetched {
            Ok(mail) => anyhow::Ok(mail),
            Err(()) => {
                if let Some(old) = kept.take() {
                    old.close().await;
                }
                let mailbox = kept.insert(mailbox::Mailbox::open(&secret, &relays, route).await?);
                let mail = mailbox.fetch().await?;
                Ok((mail, mailbox.full()))
            }
        }
    };
    let (inboxed, mail) = join(wallet.collect_inbox(), fetch).await;
    let mailbox = kept.as_ref();
    collected(
        wallet,
        inboxed?,
        mail,
        |id| {
            if let Some(mailbox) = mailbox {
                mailbox.done(id);
            }
        },
        |id| mailbox.is_none_or(|mailbox| mailbox.first_skip(id)),
    )
}

/// What `inboxed` took, and the payments of `mail` taken as [`take`] does:
/// refused for the mailbox's failure if no hub keeps payments.
fn collected<T: Transport>(
    wallet: &Wallet<T>,
    inboxed: licash_wallet::Inboxed,
    mail: anyhow::Result<(Vec<mailbox::Mail>, Vec<String>)>,
    done: impl FnMut(&str),
    first_skip: impl FnMut(&str) -> bool,
) -> anyhow::Result<Collected> {
    let mut collected = Collected {
        received: inboxed.received,
        skipped: Vec::new(),
        failed: inboxed.failed,
        codes: inboxed.codes,
        full: Vec::new(),
    };
    match mail {
        Ok((mail, full)) => {
            collected.full = full;
            take(wallet, mail, done, first_skip, &mut collected)
        }
        Err(e) if inboxed.served == 0 => return Err(e),
        Err(e) => collected.failed.push((MAILBOX.into(), format!("{e:#}"))),
    }
    Ok(collected)
}

/// The relays `wallet`'s mailbox is on: those its hubs name.
fn mailbox_relays<T: Transport>(wallet: &Wallet<T>) -> anyhow::Result<Vec<String>> {
    let relays = hub_relays(wallet)?;
    if relays.is_empty() {
        bail!("no hub trusted names mailbox relays: adding a hub again learns them");
    }
    Ok(relays)
}

/// The payments of `mail` `wallet` takes, each once, into `collected`,
/// told to `done` by their mail's identifier as are those taken before,
/// those that are no payment and those that can never be taken: none of
/// which to take again. The rest are taken again at the next look, said
/// skipped only where `first_skip` says it is their first.
fn take<T: Transport>(
    wallet: &Wallet<T>,
    mail: Vec<mailbox::Mail>,
    mut done: impl FnMut(&str),
    mut first_skip: impl FnMut(&str) -> bool,
    collected: &mut Collected,
) {
    for mail in mail {
        let Ok(payment) = serde_json::from_str::<Payment>(&mail.content) else {
            done(&mail.id);
            collected.skipped.push((mail.id, "is not a payment".into()));
            continue;
        };
        match wallet.collect(&payment) {
            Ok(Some(received)) => {
                done(&mail.id);
                collected.received.push(received);
            }
            // Passed quietly, as asked: a flood of them warns of nothing.
            Ok(None) => {
                done(&mail.id);
                let least = wallet.collect_minimum();
                tracing::info!(id = %mail.id, %least, "mail paying less than the least collected");
            }
            Err(Error::AlreadyReceived) => done(&mail.id),
            Err(e @ Error::ForeignKeyset(_)) => {
                done(&mail.id);
                collected.skipped.push((mail.id, format!("given up: {e}")));
            }
            // Perhaps once its hub is trusted, say: told the first time.
            Err(e) => {
                if first_skip(&mail.id) {
                    collected.skipped.push((mail.id, format!("not taken: {e}")));
                }
            }
        }
    }
}

/// The relays `wallet`'s hubs name, each once, in the order of its hubs:
/// those it may reach ([`licash_api::Info::mailbox_relays`]).
pub fn hub_relays<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<String>, Error> {
    let mut relays: Vec<String> = Vec::new();
    for (_, info) in wallet.hubs()? {
        for relay in info.mailbox_relays(wallet.network()) {
            if !relays.contains(&relay) {
                relays.push(relay);
            }
        }
    }
    Ok(relays)
}

/// A swap provider announced on Nostr, and what it asks for a swap.
#[derive(Clone, Debug)]
pub struct SwapProvider {
    /// The URL that answered as the provider: the first announced that
    /// does, or where it last answered ([`Announcements`]).
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub quote: SwapQuote,
}

/// The swap providers announced on `relays` for `wallet`'s network, asked
/// through `route`, that swap at least `amount` from hub `from` to hub
/// `to`, both added, within `limits` ([`Wallet::swap_quote`]): `amount`,
/// or the least one swaps if more. Each is at the first URL
/// it was announced at that answers as the key that announced it. Those
/// the wallet swapped through before first, then the cheapest, then the
/// soonest to free its notes should they never lock.
pub async fn swap_providers<T: Transport>(
    wallet: &Wallet<T>,
    relays: &[String],
    route: &Route,
    pair: (&str, &str),
    amount: Msat,
    limits: SwapLimits,
) -> anyhow::Result<Vec<SwapProvider>> {
    let announced = Announcements::default();
    swap_providers_with(wallet, &announced, relays, route, pair, amount, limits).await
}

/// [`swap_providers`], those announced as `announced` keeps them, each
/// asked first where it last answered.
pub async fn swap_providers_with<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    relays: &[String],
    route: &Route,
    (from, to): (&str, &str),
    amount: Msat,
    limits: SwapLimits,
) -> anyhow::Result<Vec<SwapProvider>> {
    let network = wallet.network().name();
    let used = wallet.proven_providers()?;
    let ask = |url: String| async move { wallet.swap_quote(&url, from, to, amount, limits).await };
    // A quote judges a lock by the height its hubs last said they followed,
    // behind by now on quick blocks, and so refuses what would go through:
    // each asked again what it says, unless lately, before the providers
    // are. Refused, every provider kept would fail, and the relays be
    // looked in again for nothing. A hub that does not answer keeps what it
    // said.
    let again = |hub: &str| {
        let hub = hub.to_owned();
        async move {
            if !announced.hub_stale(&hub) {
                return;
            }
            match wallet.refresh_hub(&hub).await {
                Ok(()) => announced.hub_asked(&hub),
                Err(e) => tracing::debug!(%hub, "not asked again before a swap: {e}"),
            }
        }
    };
    join(again(from), again(to)).await;
    let on = (relays, route, network);
    let answering = announced.answering(on, &used, ask, |q: &SwapQuote| q.info.nostr.as_deref());
    let answering = answering.await?;
    let providers: Vec<SwapProvider> = answering
        .into_iter()
        .map(|(service, url, quote)| SwapProvider {
            url,
            key: service.key,
            name: service.announcement.name,
            quote,
        })
        .collect();
    let offer = |p: &SwapProvider| ProviderOffer::swap(&p.url, &p.quote);
    let scope = format!("{}>{}", hub_scope(from), hub_scope(to));
    Ok(wallet.rank_providers(ProviderKind::Swap, &scope, amount, providers, offer)?)
}

/// What the swap providers announced on `relays` for `wallet`'s network,
/// as `announced` keeps them, asked through `route`, say of the keysets of
/// the hub saying `hub` of itself ([`Wallet::witnesses`]): before adding a
/// hub, those it says, else those the wallet keeps. A list the hub proved
/// and that differs is kept as a dispute.
pub async fn witnesses<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    relays: &[String],
    route: &Route,
    hub: &Info,
) -> anyhow::Result<Witnessed> {
    let used = wallet.proven_providers()?;
    let ask = |url: String| async move { wallet.provider_info(&url).await };
    let on = (relays, route, wallet.network().name());
    let answering = announced.answering(on, &used, ask, |i: &licash_api::swaps::Info| {
        i.nostr.as_deref()
    });
    let said = answering
        .await?
        .into_iter()
        .map(|(_, url, info)| (url, info));
    Ok(wallet.witnesses(hub, said)?)
}

/// A hub announced on Nostr, and what it says of itself.
#[derive(Clone, Debug)]
pub struct AnnouncedHub {
    /// The first URL announced that answered as the hub.
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub info: Info,
    /// The ways in and out of it as the swap providers announced advertise
    /// them ([`hub_ways`]): none if they could not be asked.
    pub ways: Option<HubWays>,
}

/// The hubs announced on `relays` for `wallet`'s network, asked through
/// `route`, but those the wallet trusts: each at the first URL it was
/// announced at that answers as the key that announced it, the best first
/// ([`hubs_found`], for [`REFERENCE_AMOUNT`]). What a hub says of itself
/// there is only shown: adding it is the owner's call.
pub async fn hubs_announced<T: Transport>(
    wallet: &Wallet<T>,
    relays: &[String],
    route: &Route,
) -> anyhow::Result<Vec<AnnouncedHub>> {
    Ok(hubs_found(wallet, relays, route, REFERENCE_AMOUNT)
        .await?
        .hubs)
}

/// What looking for hubs found ([`hubs_found`]).
#[derive(Clone, Debug)]
pub struct HubsFound {
    /// Those answering, as [`hubs_announced`] finds them.
    pub hubs: Vec<AnnouncedHub>,
    /// The announcements of the others, but those naming a URL of a hub the
    /// wallet trusts or found: answering as the key that announced them at
    /// none of their URLs, they are only told of, never to be added.
    pub silent: Vec<Found>,
}

/// The most swap providers announced asked in one look for hubs: those
/// asked at once, [`ASKED_AT_ONCE`], in an order of their own.
const PROVIDERS_ASKED: usize = ASKED_AT_ONCE;

/// What the swap providers announced on `relays` for `wallet`'s network say
/// of themselves: each asked through `route` at the first URL announced
/// that answers as the key that announced it, a few dozen of them at most,
/// the others no longer waited for than a few seconds once one answered.
/// Those not answering are left out.
pub async fn providers_found<T: Transport>(
    wallet: &Wallet<T>,
    relays: &[String],
    route: &Route,
) -> anyhow::Result<Vec<licash_api::swaps::Info>> {
    let found = crate::discover(relays, route, Role::Swaps, wallet.network().name()).await?;
    let asked = few(crate::reachable(found, route), PROVIDERS_ASKED);
    let ask = |url: String| async move { wallet.provider_info(&url).await };
    let nostr: fn(&licash_api::swaps::Info) -> Option<&str> = |i| i.nostr.as_deref();
    let answering = answering(asked, ask, nostr, Some(QUOTE_GRACE_LEAST)).await?;
    Ok(answering.into_iter().map(|(_, _, info)| info).collect())
}

/// `hubs` with the ways in and out of each for `amount`, as `providers`
/// advertise them (none for all if they are not known), the best first
/// ([`rank_hubs`]).
fn ranked(
    mut hubs: Vec<AnnouncedHub>,
    providers: Option<&[licash_api::swaps::Info]>,
    amount: Msat,
) -> Vec<AnnouncedHub> {
    for hub in &mut hubs {
        hub.ways = providers.map(|p| hub_ways(&hub.info.address, p, amount));
    }
    let pairs: Vec<_> = hubs.iter().map(|h| (&h.info, h.ways.as_ref())).collect();
    let order = rank_hubs(&pairs, amount);
    let mut hubs: Vec<Option<AnnouncedHub>> = hubs.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| hubs[i].take()).collect()
}

/// [`hubs_announced`], and the announcements of hubs that did not answer:
/// down, refusing the route, or reached only through Tor. The hubs come
/// with the ways in and out of each for `amount`, as the swap providers
/// announced advertise them, and in the order [`rank_hubs`] gives: the
/// providers failing to answer leaves the ways unknown, never fails the
/// look for hubs.
pub async fn hubs_found<T: Transport>(
    wallet: &Wallet<T>,
    relays: &[String],
    route: &Route,
    amount: Msat,
) -> anyhow::Result<HubsFound> {
    let network = wallet.network().name();
    let found = crate::discover(relays, route, Role::Hub, network).await?;
    let hubs_used = wallet.hubs()?;
    let trusted: HashSet<_> = hubs_used.iter().map(|(_, info)| info.address).collect();
    let ask = |url: String| async move { wallet.hub_info(&url).await };
    // Those reached only through Tor, with Tor off: not asked, told of.
    let asked = few(crate::reachable(found.clone(), route), HUBS_ASKED);
    // Each hub waited for: all those answering are shown.
    let hubs_asked = answering(asked, ask, |i: &Info| i.nostr.as_deref(), None);
    let (answering, providers) = join(hubs_asked, providers_found(wallet, relays, route)).await;
    let answering = answering?;
    let providers = providers
        .inspect_err(|e| tracing::debug!("swap providers not found: {e}"))
        .ok();
    let mut hubs: Vec<AnnouncedHub> = answering
        .into_iter()
        .filter(|(_, _, info)| !trusted.contains(&info.address))
        .map(|(service, url, info)| AnnouncedHub {
            url,
            key: service.key,
            name: service.announcement.name,
            info,
            ways: None,
        })
        .collect();
    // One hub announced by two keys: once.
    let mut seen = HashSet::new();
    hubs.retain(|h| seen.insert(h.info.address));
    let answered: HashSet<String> = (hubs.iter().map(|h| h.url.clone()))
        .chain(hubs_used.into_iter().map(|(url, _)| url))
        .map(|url| url.trim().trim_end_matches('/').to_owned())
        .collect();
    let silent = found
        .into_iter()
        .filter(|service| {
            let mut urls = service.announcement.urls.iter();
            !hubs.iter().any(|h| h.key == service.key)
                && !urls.any(|u| answered.contains(u.trim().trim_end_matches('/')))
        })
        .collect();
    let hubs = ranked(hubs, providers.as_deref(), amount);
    Ok(HubsFound { hubs, silent })
}

/// An NWC bridge announced on Nostr, open to anyone, and what it says of
/// itself.
#[derive(Clone, Debug)]
pub struct AnnouncedBridge {
    /// The first URL announced that answered as the bridge, without a
    /// trailing slash.
    pub url: String,
    /// The key that announced it, x-only in hex: the one its info names.
    pub key: String,
    pub name: Option<String>,
    pub info: licash_api::bridge::Info,
    /// Whether its hub is one the wallet trusts.
    pub at_trusted_hub: bool,
}

/// The NWC bridges announced on `relays` for `wallet`'s network, asked
/// through `route`, that keep an account for anyone, but those the wallet
/// added: each at the first URL it was announced at that answers as the key
/// that announced it, those at hubs the wallet trusts first, else newest
/// first. URLs of plain HTTP across a network ([`licash_wallet::plain_http`])
/// are not asked: anyone on the way could answer in the bridge's stead, and
/// a wallet adds such a one only when told to. Adding one is the owner's
/// call.
pub async fn bridges_found<T: Transport>(
    wallet: &Wallet<T>,
    relays: &[String],
    route: &Route,
) -> anyhow::Result<Vec<AnnouncedBridge>> {
    let network = wallet.network().name();
    let mut found = crate::discover(relays, route, Role::Bridge, network).await?;
    for service in &mut found {
        let urls = &mut service.announcement.urls;
        urls.retain(|url| !licash_wallet::plain_http(url));
        for url in urls.iter_mut() {
            *url = url.trim_end_matches('/').to_owned();
        }
    }
    found.retain(|service| !service.announcement.urls.is_empty());
    let added: HashSet<String> = (wallet.bridges()?.into_iter())
        .map(|bridge| bridge.info.nostr.to_ascii_lowercase())
        .collect();
    found.retain(|service| !added.contains(&service.key.to_ascii_lowercase()));
    let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    let trusted: Vec<String> = wallet.hubs()?.into_iter().map(|(url, _)| url).collect();
    let ask = |url: String| async move { wallet.bridge_info(&url).await };
    let asked = few(crate::reachable(found, route), BRIDGES_ASKED);
    fn nostr(info: &licash_api::bridge::Info) -> Option<&str> {
        Some(&info.nostr)
    }
    let answering = answering(asked, ask, nostr, None).await?;
    let mut bridges: Vec<AnnouncedBridge> = answering
        .into_iter()
        .filter(|(_, _, info)| info.open && info.network == network)
        .map(|(service, url, info)| AnnouncedBridge {
            at_trusted_hub: trusted.iter().any(|hub| same(hub, &info.hub)),
            url,
            key: service.key,
            name: service.announcement.name,
            info,
        })
        .collect();
    // Stable: newest announced first among equals.
    bridges.sort_by_key(|bridge| !bridge.at_trusted_hub);
    Ok(bridges)
}

/// The most bridges announced asked in one look for them, as
/// [`HUBS_ASKED`] for hubs.
const BRIDGES_ASKED: usize = HUBS_ASKED;

/// `most` of `found` at most, in an order of their own, as found.
fn few(found: Vec<Found>, most: usize) -> Vec<Found> {
    if found.len() <= most {
        return found;
    }
    let order = RandomState::new();
    let mut by: Vec<(u64, usize)> = (found.iter().enumerate())
        .map(|(i, f)| (order.hash_one(&f.key), i))
        .collect();
    by.sort_unstable();
    let ask: HashSet<usize> = by[..most].iter().map(|(_, i)| *i).collect();
    tracing::debug!(
        found = found.len(),
        "{} services announced not asked",
        found.len() - most
    );
    (found.into_iter().enumerate())
        .filter_map(|(i, f)| ask.contains(&i).then_some(f))
        .collect()
}

/// A swap provider announced on Nostr that pays notes out on Bitcoin, and
/// what it asks for a payout.
#[derive(Clone, Debug)]
pub struct PayoutProvider {
    /// The URL that answered as the provider: the first announced that
    /// does, or where it last answered ([`Announcements`]).
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub quote: PayoutQuote,
}

/// The swap providers announced on `relays` for `wallet`'s network, asked
/// through `route`, that pay `amount` out to `to`, an address on Bitcoin,
/// from notes at hub `from`, added, within `max_fee`, a claim confirming
/// soon at `rate` ([`Wallet::payout_quote`]). Each is at the first URL it
/// was announced at that answers as the key that announced it. Those the
/// wallet paid out through before first, then the cheapest.
pub async fn payout_providers<T: Transport>(
    wallet: &Wallet<T>,
    relays: &[String],
    route: &Route,
    pair: (&str, &str),
    amount: u64,
    limits: (Msat, FeeRate),
) -> anyhow::Result<Vec<PayoutProvider>> {
    let announced = Announcements::default();
    payout_providers_with(wallet, &announced, relays, route, pair, amount, limits).await
}

/// [`payout_providers`], those announced as `announced` keeps them, each
/// asked first where it last answered.
pub async fn payout_providers_with<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    relays: &[String],
    route: &Route,
    pair: (&str, &str),
    amount: u64,
    limits: (Msat, FeeRate),
) -> anyhow::Result<Vec<PayoutProvider>> {
    let found = payout_providers_refused(wallet, announced, relays, route, pair, amount, limits);
    Ok(found.await?.0)
}

/// [`payout_providers_with`], and with them why providers asked paid
/// nothing out, as far as it is said of the payout asked for: each
/// [`Error::OutsideRange`] and [`Error::ContractEndsSoon`] that
/// refused it, to tell the amount outside what is paid out, or the
/// contract that ends too soon, where none is found.
pub async fn payout_providers_refused<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    relays: &[String],
    route: &Route,
    (from, to): (&str, &str),
    amount: u64,
    (max_fee, rate): (Msat, FeeRate),
) -> anyhow::Result<(Vec<PayoutProvider>, Vec<Error>)> {
    let network = wallet.network().name();
    let used = wallet.proven_providers()?;
    let refused = std::sync::Mutex::new(Vec::new());
    let ask = |url: String| {
        let refused = &refused;
        async move {
            let quote = wallet.payout_quote(&url, from, to, amount, max_fee, rate);
            let quote = quote.await;
            let said = match &quote {
                Err(Error::OutsideRange {
                    provider,
                    least,
                    most,
                    asked,
                }) => Some(Error::OutsideRange {
                    provider: provider.clone(),
                    least: *least,
                    most: *most,
                    asked: *asked,
                }),
                Err(Error::ContractEndsSoon { hub }) => {
                    Some(Error::ContractEndsSoon { hub: hub.clone() })
                }
                _ => None,
            };
            if let Some(said) = said {
                refused.lock().unwrap_or_else(|e| e.into_inner()).push(said);
            }
            quote
        }
    };
    let on = (relays, route, network);
    let answering = announced.answering(on, &used, ask, |q: &PayoutQuote| q.info.nostr.as_deref());
    let answering = answering.await?;
    let providers: Vec<PayoutProvider> = answering
        .into_iter()
        .map(|(service, url, quote)| PayoutProvider {
            url,
            key: service.key,
            name: service.announcement.name,
            quote,
        })
        .collect();
    let offer = |p: &PayoutProvider| ProviderOffer::payout(&p.url, &p.quote);
    let amount = Msat::from_sat(amount).unwrap_or(Msat::MAX);
    let ranked = wallet.rank_providers(
        ProviderKind::Payout,
        hub_scope(from),
        amount,
        providers,
        offer,
    )?;
    let refused = refused.into_inner().unwrap_or_else(|e| e.into_inner());
    Ok((ranked, refused))
}

/// A swap provider announced on Nostr that pays Lightning invoices from
/// its own node, and what it asks to pay one.
#[derive(Clone, Debug)]
pub struct InvoiceProvider {
    /// The URL that answered as the provider: the first announced that
    /// does, or where it last answered ([`Announcements`]).
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub quote: ViaQuote,
}

/// The swap providers announced on `relays` for `wallet`'s network, as
/// `announced` keeps them, asked through `route`, that pay `request`, a
/// BOLT11 invoice, for a lock of notes at hub `from`, added, for at most
/// `max_fee` ([`Wallet::invoice_quote_via`]). Each is at the first URL it
/// was announced at that answers as the key that announced it, or where it
/// last answered, the newest announced first. Which to take is for the
/// market ([`Wallet::rank_providers`], [`licash_wallet::ProviderOffer::invoice`]),
/// over the providers of all the hubs together.
pub async fn invoice_providers_with<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    (relays, route): (&[String], &Route),
    from: &str,
    request: &str,
    max_fee: Msat,
) -> anyhow::Result<Vec<InvoiceProvider>> {
    let network = wallet.network().name();
    // One of several ways to pay, beside the hubs' gateways: a provider
    // not answering lately is passed over, not waited on again.
    let ask = |url: String| async move {
        let quote = wallet.invoice_quote_via(&url, from, request, max_fee);
        licash_wallet::in_background(quote).await
    };
    let on = (relays, route, network);
    let none = HashSet::new();
    let answering = announced.answering(on, &none, ask, |q: &ViaQuote| q.info.nostr.as_deref());
    let providers = (answering.await?.into_iter())
        .map(|(service, url, quote)| InvoiceProvider {
            url,
            key: service.key,
            name: service.announcement.name,
            quote,
        })
        .collect();
    Ok(providers)
}

/// A swap provider announced on Nostr that has the wallet paid over
/// Lightning at a hub of its ([`Wallet::invoice_through`]).
#[derive(Clone, Debug)]
pub struct ReceiveProvider {
    /// The URL that answered as the provider: the first announced that
    /// does, or where it last answered ([`Announcements`]).
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub offer: ReceiveOffer,
}

/// The swap providers announced on `relays` for `wallet`'s network, as
/// `announced` keeps them, asked through `route`, that have the wallet paid
/// over Lightning at hub `at` now ([`Wallet::receive_offer`]), the newest
/// announced first. What to ask for `amount` of them is for
/// [`rank_receive`].
pub async fn receive_providers_with<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    (relays, route): (&[String], &Route),
    at: &str,
) -> anyhow::Result<Vec<ReceiveProvider>> {
    let network = wallet.network().name();
    // Asked while the wallet waits for an invoice: a provider not
    // answering lately is passed over.
    let ask = |url: String| async move {
        licash_wallet::in_background(wallet.receive_offer(&url, at)).await
    };
    let on = (relays, route, network);
    let none = HashSet::new();
    let answering = announced.answering(on, &none, ask, |o: &ReceiveOffer| o.info.nostr.as_deref());
    let providers = (answering.await?.into_iter())
        .map(|(service, url, offer)| ReceiveProvider {
            url,
            key: service.key,
            name: service.announcement.name,
            offer,
        })
        .collect();
    Ok(providers)
}

/// A swap provider announced on Nostr taking deposits on Bitcoin for notes
/// at a hub of the wallet's ([`Wallet::deposit_through`]).
#[derive(Clone, Debug)]
pub struct DepositProvider {
    /// The URL that answered as the provider: the first announced that
    /// does, or where it last answered ([`Announcements`]).
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub offer: DepositOffer,
}

/// The swap providers announced on `relays` for `wallet`'s network, as
/// `announced` keeps them, asked through `route`, that take deposits on
/// Bitcoin for notes at hub `at` now ([`Wallet::deposit_offer`]), the
/// newest announced first. Which to take for a coin is for
/// [`rank_deposit`].
pub async fn deposit_providers_with<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    (relays, route): (&[String], &Route),
    at: &str,
) -> anyhow::Result<Vec<DepositProvider>> {
    let network = wallet.network().name();
    // Asked while the wallet's owner waits: a provider not answering
    // lately is passed over.
    let ask = |url: String| async move {
        licash_wallet::in_background(wallet.deposit_offer(&url, at)).await
    };
    let on = (relays, route, network);
    let none = HashSet::new();
    let answering = announced.answering(on, &none, ask, |o: &DepositOffer| o.info.nostr.as_deref());
    let providers = (answering.await?.into_iter())
        .map(|(service, url, offer)| DepositProvider {
            url,
            key: service.key,
            name: service.announcement.name,
            offer,
        })
        .collect();
    Ok(providers)
}

/// A swap provider announced on Nostr taking donations to the wallet's
/// code, and the wallet's static address of donations through it.
#[derive(Clone, Debug)]
pub struct DonationProvider {
    /// The URL that answered as the provider: the first announced that
    /// does, or where it last answered ([`Announcements`]).
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub address: DonationAddress,
}

/// The swap providers announced on `relays` for `wallet`'s network, as
/// `announced` keeps them, asked through `route`, that take donations to
/// `code`, `wallet`'s ([`Wallet::donation_code`]), at a hub of it
/// ([`Wallet::donation_address`]). Those
/// holding enough there to take one first, then the cheapest on a
/// donation of 10,000 sat, then by public URL: the same one while nothing
/// changes, as an address handed out stays.
pub async fn donation_providers_with<T: Transport>(
    wallet: &Wallet<T>,
    announced: &Announcements,
    (relays, route): (&[String], &Route),
    code: &LicashCode,
) -> anyhow::Result<Vec<DonationProvider>> {
    let network = wallet.network().name();
    // Looked for out of sight: a provider not answering lately is passed over.
    let ask = |url: String| async move {
        licash_wallet::in_background(wallet.donation_address(&url, code)).await
    };
    let on = (relays, route, network);
    let none = HashSet::new();
    let answering = announced.answering(on, &none, ask, |a: &DonationAddress| {
        a.info.nostr.as_deref()
    });
    let mut providers: Vec<DonationProvider> = (answering.await?.into_iter())
        .map(|(service, url, address)| DonationProvider {
            url,
            key: service.key,
            name: service.announcement.name,
            address,
        })
        .collect();
    providers.sort_by(|a, b| {
        let key = |p: &DonationProvider| {
            let (stocked, donations) = (p.address.stocked, &p.address.donations);
            (
                !stocked,
                donations.fee.due(Msat::sats(10_000)),
                donations.url.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(providers)
}

/// `providers`, those of `ReceiveProvider` that have the wallet paid
/// `amount` over Lightning at hub `at`, in the order to try them: the
/// market's ([`Wallet::rank_offers`]), their cost the fee on `amount`.
pub fn rank_receive<T: Transport>(
    wallet: &Wallet<T>,
    at: &str,
    amount: Msat,
    providers: Vec<ReceiveProvider>,
) -> anyhow::Result<Vec<ReceiveProvider>> {
    let offer = |p: &ReceiveProvider| ProviderOffer::receive(&p.url, &p.offer, amount);
    Ok(wallet.rank_providers(
        ProviderKind::Receive,
        hub_scope(at),
        amount,
        providers,
        offer,
    )?)
}

/// `providers` taking a deposit on Bitcoin of a coin worth `value` sat for
/// notes at hub `at`, in the order to try them: the market's, their cost
/// what the coin pays on top of its value.
pub fn rank_deposit<T: Transport>(
    wallet: &Wallet<T>,
    at: &str,
    value: u64,
    providers: Vec<DepositProvider>,
) -> anyhow::Result<Vec<DepositProvider>> {
    let offer = |p: &DepositProvider| ProviderOffer::deposit(&p.url, &p.offer, value);
    let amount = Msat::from_sat(value).unwrap_or(Msat::MAX);
    Ok(wallet.rank_providers(
        ProviderKind::Deposit,
        hub_scope(at),
        amount,
        providers,
        offer,
    )?)
}

/// A hub's URL as the market keeps scopes: without a trailing slash.
fn hub_scope(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// The services of `found` that announce a URL not in `tried`: one that
/// did not answer in time is not waited on again within the same look.
fn untried(found: Vec<Found>, tried: &HashSet<String>) -> Vec<Found> {
    (found.into_iter())
        .filter(|f| f.announcement.urls.iter().any(|u| !tried.contains(u)))
        .collect()
}

/// Each service of `found` at the first URL it announced whose answer to
/// `ask` names the key that announced it (as `nostr` reads it), with that
/// answer: only then may its URL be used. The others are skipped, as are
/// those not answering in time, [`ANSWER_TIMEOUT`] at all its URLs
/// together, but [`Error::UnknownHub`] fails them all: no service is one
/// to ask. [`ASKED_AT_ONCE`] are asked at once. Given `least`, those not
/// answered once one did are waited for no longer than as long again as
/// the first took, `least` to [`QUOTE_GRACE`]; else each is waited for.
/// In the order found.
async fn answering<Q, Fut>(
    found: Vec<Found>,
    ask: impl Fn(String) -> Fut,
    nostr: fn(&Q) -> Option<&str>,
    least: Option<Duration>,
) -> Result<Vec<(Found, String, Q)>, Error>
where
    Fut: Future<Output = Result<Q, Error>>,
{
    let ask = &ask;
    let started = tokio::time::Instant::now();
    let count = found.len();
    let asked = found.into_iter().enumerate().map(|(i, service)| async move {
        let mut answered = None;
        let by = tokio::time::Instant::now() + ANSWER_TIMEOUT;
        for url in &service.announcement.urls {
            let asking = Instant::now();
            match tokio::time::timeout_at(by, ask(url.clone())).await {
                Ok(Ok(answer)) if service.named_by(nostr(&answer)) => {
                    tracing::debug!(%url, took = ?asking.elapsed(), "answered");
                    answered = Some((url.clone(), answer));
                    break;
                }
                Ok(Ok(_)) => tracing::warn!(%url, "skipped: not the provider that announced it"),
                Ok(Err(e @ Error::UnknownHub(_))) => return Err(e),
                Ok(Err(e)) => tracing::debug!(%url, took = ?asking.elapsed(), "skipped: {e}"),
                Err(_) => {
                    tracing::debug!(%url, took = ?asking.elapsed(), "skipped: no answer in time")
                }
            }
        }
        Ok((i, answered.map(|(url, answer)| (service, url, answer))))
    });
    let mut asked = stream::iter(asked).buffer_unordered(ASKED_AT_ONCE);
    let mut answering = Vec::new();
    let mut until = None;
    loop {
        let next = match until {
            None => asked.next().await,
            Some(until) => match tokio::time::timeout_at(until, asked.next()).await {
                Ok(next) => next,
                Err(_) => break,
            },
        };
        let Some(next) = next else { break };
        let (i, Some(answer)) = next? else { continue };
        if let (None, Some(least)) = (until, least) {
            let now = tokio::time::Instant::now();
            until = Some(now + (now - started).clamp(least, QUOTE_GRACE));
        }
        answering.push((i, answer));
    }
    answering.sort_unstable_by_key(|(i, _)| *i);
    tracing::info!(
        asked = count,
        answered = answering.len(),
        took = ?started.elapsed(),
        "services announced asked"
    );
    Ok(answering.into_iter().map(|(_, answer)| answer).collect())
}

/// Which of the offers to have `amount` paid, each its fee and whether its
/// provider pays its own invoices there in notes, to take: the cheapest
/// paid in notes costing at most 1% of the amount and 100 sat more than
/// the cheapest, a payer through any provider then paying it in notes or
/// over Lightning alike, else the cheapest. The first among equals.
pub fn receiving_through(offers: &[(Msat, bool)], amount: Msat) -> Option<usize> {
    let cheapest = (0..offers.len()).min_by_key(|&i| offers[i].0)?;
    let within = offers[cheapest]
        .0
        .saturating_add(Msat::from_msat(amount.msat() / 100))
        .saturating_add(Msat::sats(100));
    let in_notes = (0..offers.len())
        .filter(|&i| offers[i].1 && offers[i].0 <= within)
        .min_by_key(|&i| offers[i].0);
    Some(in_notes.unwrap_or(cheapest))
}

#[cfg(test)]
mod tests {
    use nostr_sdk::prelude::MockRelay;

    use super::*;
    use crate::{Announcement, Announcer};

    fn provider(at: u64) -> Found {
        Found {
            key: "a".repeat(64),
            announcement: Announcement {
                urls: vec!["https://swaps.example".into()],
                network: "regtest".into(),
                name: None,
            },
            at,
        }
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// A provider's answer: the key it names.
    struct Answer(String);

    fn named(answer: &Answer) -> Option<&str> {
        Some(&answer.0)
    }

    /// A provider announced under `key` at `url`.
    fn at(key: usize, url: &str) -> Found {
        let mut found = provider(0);
        found.key = format!("{key:064}");
        found.announcement.urls = vec![url.into()];
        found
    }

    fn address(n: u8) -> licash::address::Address {
        licash::address::OwnerKeys::from_seed(&[n; 32])
            .unwrap()
            .address()
    }

    fn announced_hub(n: u8, spend_sat: u64) -> AnnouncedHub {
        let fees = licash_api::Fees {
            spend: licash_api::SpendFee {
                base: Msat::sats(spend_sat),
            },
            ..licash_api::Fees::default()
        };
        AnnouncedHub {
            url: format!("https://hub{n}.example"),
            key: format!("{n:064}"),
            name: None,
            info: Info::new(&[], address(n), fees, None),
            ways: None,
        }
    }

    fn swapping_between(a: u8, b: u8) -> licash_api::swaps::Info {
        let listed = |n| licash_api::swaps::Hub {
            address: address(n),
            max: Msat::sats(500_000),
            margin: None,
            takes: None,
            pinned: None,
        };
        licash_api::swaps::Info {
            address: address(200),
            fee: licash_api::Fee::default(),
            min: Msat::sats(1_000),
            max: Msat::sats(500_000),
            margin: 12,
            hubs: vec![listed(a), listed(b)],
            nostr: None,
            chain: None,
            lightning: None,
            donations: None,
            receive: None,
            deposits: None,
            features: Vec::new(),
        }
    }

    fn urls(hubs: &[AnnouncedHub]) -> Vec<&str> {
        hubs.iter().map(|h| h.url.as_str()).collect()
    }

    #[test]
    fn hubs_found_are_ranked_by_the_ways_the_providers_advertise() {
        let hubs = vec![
            announced_hub(1, 1_000),
            announced_hub(2, 100),
            announced_hub(3, 0),
        ];
        let providers = [swapping_between(1, 2)];
        let ranked = ranked(hubs, Some(&providers), REFERENCE_AMOUNT);
        assert_eq!(
            urls(&ranked),
            [
                "https://hub2.example",
                "https://hub1.example",
                "https://hub3.example"
            ]
        );
        let ways = |i: usize| ranked[i].ways.expect("ways known");
        assert_eq!((ways(0).into.providers, ways(0).out.providers), (1, 1));
        assert_eq!((ways(2).into.providers, ways(2).out.providers), (0, 0));
        assert_eq!(ways(0).amount, REFERENCE_AMOUNT);
    }

    #[test]
    fn hubs_found_without_providers_are_ranked_by_themselves_with_no_ways() {
        let hubs = vec![
            announced_hub(1, 1_000),
            announced_hub(2, 100),
            announced_hub(3, 0),
        ];
        let ranked = ranked(hubs, None, REFERENCE_AMOUNT);
        assert_eq!(
            urls(&ranked),
            [
                "https://hub3.example",
                "https://hub2.example",
                "https://hub1.example"
            ]
        );
        assert!(ranked.iter().all(|h| h.ways.is_none()));
    }

    #[test]
    fn a_flood_of_providers_never_heard_from_is_asked_a_few_at_a_time() {
        let announced = Announcements::default();
        let mut found: Vec<Found> = (0..100)
            .map(|i| at(i, &format!("https://{i}.test")))
            .collect();
        // One gone through before, one heard answer lately: both asked.
        found[70].announcement.urls = vec!["https://used.test/".into()];
        (announced.answered.lock().unwrap()).insert(
            found[90].key.clone(),
            ("https://90.test".into(), Instant::now()),
        );
        let used = HashSet::from(["https://used.test".to_owned()]);
        let keys = |found: &[Found]| found.iter().map(|f| f.key.clone()).collect::<Vec<_>>();
        let chosen = announced.chosen(found.clone(), &used);
        assert_eq!(chosen.len(), STRANGERS + 2);
        assert!(keys(&chosen).contains(&found[70].key));
        assert!(keys(&chosen).contains(&found[90].key));
        // In the order found, the same ones each time for this wallet.
        let order: Vec<usize> = (chosen.iter())
            .map(|c| found.iter().position(|f| f.key == c.key).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        assert_eq!(keys(&announced.chosen(found.clone(), &used)), keys(&chosen));
        // A few: all asked.
        let few = found[..STRANGERS].to_vec();
        assert_eq!(
            keys(&announced.chosen(few.clone(), &HashSet::new())),
            keys(&few)
        );
    }

    #[test]
    fn a_flood_of_hubs_announced_is_asked_a_few_of_at_most() {
        let found: Vec<Found> = (0..3 * HUBS_ASKED)
            .map(|i| at(i, &format!("https://{i}.test")))
            .collect();
        let asked = few(found.clone(), HUBS_ASKED);
        assert_eq!(asked.len(), HUBS_ASKED);
        // As found, each once.
        let at_index = |f: &Found| found.iter().position(|g| g.key == f.key).unwrap();
        let indices: Vec<usize> = asked.iter().map(at_index).collect();
        assert!(indices.windows(2).all(|w| w[0] < w[1]), "{indices:?}");
        // A few: all asked.
        let some = found[..HUBS_ASKED].to_vec();
        assert_eq!(few(some.clone(), HUBS_ASKED).len(), some.len());
    }

    #[tokio::test(start_paused = true)]
    async fn a_service_announcing_urls_that_never_answer_holds_a_look_no_longer_than_one() {
        // One announcing URLs that never answer, the others answering.
        let mut found: Vec<Found> = (0..3)
            .map(|i| at(i, &format!("https://{i}.test")))
            .collect();
        found[0].announcement.urls = (0..4).map(|i| format!("https://slow{i}.test")).collect();
        let keys: HashMap<String, String> = (found.iter())
            .flat_map(|f| {
                f.announcement
                    .urls
                    .iter()
                    .map(|u| (u.clone(), f.key.clone()))
            })
            .collect();
        let ask = |url: String| {
            let key = keys[&url].clone();
            async move {
                if url.contains("slow") {
                    std::future::pending::<()>().await;
                }
                Ok(Answer(key))
            }
        };
        let started = tokio::time::Instant::now();
        let answered = answering(found, ask, named, None).await.unwrap();
        assert_eq!(answered.len(), 2);
        assert_eq!(started.elapsed(), ANSWER_TIMEOUT);
    }

    /// Providers each answering after `ms` (never, if none) under its key,
    /// at its URL: those that answered a quote, and how long it took.
    async fn quoted(ms: &[Option<u64>]) -> (Vec<usize>, Duration) {
        let found: Vec<Found> = (0..ms.len())
            .map(|i| at(i, &format!("https://{i}.test")))
            .collect();
        let ask = |url: String| {
            let i: usize = url["https://".len()..url.len() - ".test".len()]
                .parse()
                .unwrap();
            let (key, after) = (found[i].key.clone(), ms[i]);
            async move {
                match after {
                    Some(after) => tokio::time::sleep(Duration::from_millis(after)).await,
                    None => std::future::pending::<()>().await,
                }
                Ok(Answer(key))
            }
        };
        let started = tokio::time::Instant::now();
        let answered = answering(found.clone(), ask, named, Some(QUOTE_GRACE_LEAST))
            .await
            .unwrap();
        let order = (answered.iter())
            .map(|(f, ..)| found.iter().position(|g| g.key == f.key).unwrap())
            .collect();
        (order, started.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn a_quote_goes_on_without_a_provider_never_answering_once_others_did() {
        // A provider gone, its announcement still valid, first and last.
        let (order, took) = quoted(&[None, Some(2000), Some(3500), None]).await;
        assert_eq!(order, [1, 2]);
        // As long again as the first took.
        assert_eq!(took, Duration::from_secs(4));
        // The first quick: those answering within a second still heard.
        let (order, took) = quoted(&[Some(900), None, Some(100)]).await;
        assert_eq!(order, [0, 2]);
        assert_eq!(took, Duration::from_millis(100) + QUOTE_GRACE_LEAST);
        // The first slow: the others wait no longer than the grace.
        let (order, took) = quoted(&[Some(20_000), Some(10_000), Some(13_000)]).await;
        assert_eq!(order, [1, 2]);
        assert_eq!(took, Duration::from_secs(10) + QUOTE_GRACE);
        let (order, _) = quoted(&[Some(20_000), Some(10_000), Some(15_000)]).await;
        assert_eq!(order, [1]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_quote_none_answered_is_given_up_on_no_sooner_than_before() {
        let (order, took) = quoted(&[None, None]).await;
        assert!(order.is_empty());
        assert_eq!(took, ANSWER_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn services_announced_are_asked_a_few_dozen_at_a_time() {
        let found: Vec<Found> = (0..3 * ASKED_AT_ONCE)
            .map(|i| at(i, &format!("https://{i}.test")))
            .collect();
        let (now, most) = (Arc::new(Mutex::new(0)), Arc::new(Mutex::new(0)));
        let ask = |url: String| {
            let (now, most) = (now.clone(), most.clone());
            let key = found.iter().find(|f| f.announcement.urls[0] == url);
            let key = key.unwrap().key.clone();
            async move {
                let at_once = {
                    let mut now = now.lock().unwrap();
                    *now += 1;
                    *now
                };
                {
                    let mut most = most.lock().unwrap();
                    *most = (*most).max(at_once);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                *now.lock().unwrap() -= 1;
                Ok(Answer(key))
            }
        };
        let answered = answering(found.clone(), ask, named, None).await.unwrap();
        assert_eq!(answered.len(), found.len());
        assert_eq!(*most.lock().unwrap(), ASKED_AT_ONCE);
        // In the order found.
        assert!(answered.iter().zip(&found).all(|(a, f)| a.0.key == f.key));
    }

    #[tokio::test]
    async fn providers_heard_from_long_ago_are_forgotten() {
        let announced = Announcements::default();
        let Some(long_ago) = Instant::now().checked_sub(KEPT_FOR) else {
            return;
        };
        for i in 0..100 {
            (announced.answered.lock().unwrap())
                .insert(format!("{i:064}"), (format!("https://{i}.test"), long_ago));
        }
        let found = vec![at(200, "https://200.test")];
        let key = found[0].key.clone();
        let ask = |_: String| {
            let key = key.clone();
            async move { Ok(Answer(key)) }
        };
        announced.asked(found, ask, named, None).await.unwrap();
        let answered = announced.answered.lock().unwrap();
        assert_eq!(answered.keys().collect::<Vec<_>>(), [&key]);
    }

    /// A wallet on a file of its own, reaching no hub.
    fn wallet_in(dir: &tempfile::TempDir) -> Wallet<Offline> {
        let path = dir.path().join("wallet.sqlite");
        let profile = licash::spend::ChainProfile::Core30DefaultRegtest;
        Wallet::create(&path, &[7; 32], profile, Offline).unwrap()
    }

    struct Offline;

    impl Transport for Offline {
        async fn request(
            &self,
            _: &str,
            _: Option<Vec<u8>>,
        ) -> Result<licash_wallet::Response, String> {
            Err("offline".into())
        }
    }

    fn priced(url: &str, cost: u64) -> (String, u64) {
        (url.to_owned(), cost)
    }

    fn order(
        wallet: &Wallet<Offline>,
        kind: ProviderKind,
        providers: Vec<(String, u64)>,
    ) -> Vec<String> {
        let offer = |p: &(String, u64)| ProviderOffer {
            provider: p.0.clone(),
            cost: Msat::from_msat(p.1),
            terms: vec![p.1],
        };
        let ranked = wallet.rank_providers(kind, "hub", Msat::sats(1_000), providers, offer);
        ranked.unwrap().into_iter().map(|p| p.0).collect()
    }

    #[test]
    fn providers_are_returned_in_the_markets_order_and_one_declining_is_last_next() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet_in(&dir);
        let providers = || vec![priced("https://a.test", 0), priced("https://b.test", 5_000)];
        let first = order(&wallet, ProviderKind::Payout, providers());
        assert_eq!(first.len(), 2);
        // What it chose stays first while it holds, whoever else is offered.
        for _ in 0..10 {
            assert_eq!(order(&wallet, ProviderKind::Payout, providers()), first);
        }
        // Once it declines, it is last, however cheap it is.
        wallet
            .provider_declined(ProviderKind::Payout, &first[0])
            .unwrap();
        let next = order(&wallet, ProviderKind::Payout, providers());
        assert_eq!(next.last(), Some(&first[0]));
        // A kind of its own: the other kinds are not told.
        assert_eq!(order(&wallet, ProviderKind::Swap, providers()).len(), 2);
        // Nobody offered, nobody ranked.
        assert!(order(&wallet, ProviderKind::Swap, Vec::new()).is_empty());
        // None has served the wallet yet: none is proven, or listed as such.
        assert!(wallet.proven_providers().unwrap().is_empty());
    }

    #[test]
    fn the_scope_of_a_swap_or_a_receipt_ignores_a_trailing_slash() {
        assert_eq!(hub_scope(" https://hub.test/ "), "https://hub.test");
    }

    #[tokio::test]
    async fn providers_found_are_kept_for_quotes_without_the_relays() {
        let relay = MockRelay::run().await.unwrap();
        let relays = [relay.url().await.to_string()];
        let announcer = Announcer::new(&[9; 32], Role::Swaps, &relays, &Route::Direct);
        let announcement = provider(0).announcement;
        announcer
            .await
            .unwrap()
            .announce(&announcement)
            .await
            .unwrap();
        let key = crate::public_key(&[9; 32]).unwrap();
        let answers = |_: String| {
            let key = key.clone();
            async move { Ok(Answer(key)) }
        };
        let down = |_: String| async { Err::<Answer, _>(Error::Invalid("down".into())) };
        let route = Route::Direct;
        let announced = Announcements::default();
        let none = HashSet::new();

        // Looked for as asked, but not kept: a provider announced since
        // would be found the next time.
        let found = announced
            .answering((&relays[..], &route, "regtest"), &none, answers, named)
            .await;
        assert_eq!(found.unwrap()[0].1, "https://swaps.example");
        assert!(announced.kept(&relays, "regtest").is_none());
        let found = announced.refresh(&relays, &Route::Direct, "regtest");
        assert_eq!(found.await.unwrap(), 1);

        // The relay gone, those kept answer, however its URL is listed.
        relay.shutdown();
        let twice = [relays[0].clone(), relays[0].clone()];
        let found = announced
            .answering((&twice[..], &route, "regtest"), &none, answers, named)
            .await;
        assert_eq!(found.unwrap().len(), 1);
        // None of those kept answering, they are looked for again.
        assert!(announced
            .answering((&relays[..], &route, "regtest"), &none, down, named)
            .await
            .is_err());
        // Not for another network, nor other relays: those are asked.
        assert!(announced.kept(&relays, "signet").is_none());
        let others = ["ws://127.0.0.1:1".to_owned()];
        assert!(announced.kept(&others, "regtest").is_none());
        assert!(announced
            .answering((&others[..], &route, "regtest"), &none, answers, named)
            .await
            .is_err());
        // Failing to find them again, those kept stay: the watch answers
        // with them.
        let found = announced.refresh(&relays, &Route::Direct, "regtest");
        assert_eq!(found.await.unwrap(), 1);
        assert_eq!(announced.kept(&relays, "regtest").unwrap().len(), 1);
    }

    #[test]
    fn providers_kept_too_long_or_expired_since_are_not_used() {
        let relays = ["ws://relay.example".to_owned()];
        let keep = |found: Vec<Found>, at: Instant| {
            let announced = Announcements::default();
            let relays = set_of(&relays);
            let network = "regtest".to_owned();
            *announced.kept.lock().unwrap() = Some(Kept {
                found,
                relays,
                network,
                at,
            });
            announced
        };
        let fresh = keep(vec![provider(now())], Instant::now());
        assert_eq!(fresh.kept(&relays, "regtest").unwrap().len(), 1);
        // Found a while ago: looked for again.
        if let Some(then) = Instant::now().checked_sub(KEPT_FOR) {
            assert!(keep(vec![provider(now())], then)
                .kept(&relays, "regtest")
                .is_none());
        }
        // Announced so long ago that it expired since: left out.
        let old = now() - LIFETIME.as_secs();
        let kept = keep(vec![provider(old), provider(now())], Instant::now());
        assert_eq!(kept.kept(&relays, "regtest").unwrap().len(), 1);
        assert!(keep(vec![provider(old)], Instant::now())
            .kept(&relays, "regtest")
            .is_none());
        // None found: looked for again, a provider may have announced since.
        assert!(keep(Vec::new(), Instant::now())
            .kept(&relays, "regtest")
            .is_none());
    }

    #[test]
    fn a_provider_that_did_not_answer_is_not_asked_again_in_the_same_look() {
        let mut silent = provider(now());
        silent.announcement.urls = vec!["http://silent.onion".into()];
        let mut moved = provider(now());
        moved.announcement.urls = vec!["http://silent.onion".into(), "https://new.example".into()];
        let mut fresh = provider(now());
        fresh.announcement.urls = vec!["https://other.example".into()];
        let tried: HashSet<String> = ["http://silent.onion".to_owned()].into();
        let found = untried(vec![silent, moved, fresh], &tried);
        let urls: Vec<_> = found.iter().map(|f| f.announcement.urls.len()).collect();
        assert_eq!(urls, vec![2, 1]);
        assert!(untried(Vec::new(), &tried).is_empty());
    }

    #[tokio::test]
    async fn providers_are_asked_first_where_they_last_answered_as_themselves() {
        const ONION: &str = "http://swaps.onion";
        const CLEAR: &str = "https://swaps.example";
        let announced = Announcements::default();
        let mut two = provider(now());
        two.announcement.urls = vec![ONION.into(), CLEAR.into()];
        let key = two.key.clone();
        // Those down, those answering as another key, and each URL asked.
        let down: Mutex<HashSet<&str>> = Mutex::new(HashSet::new());
        let other: Mutex<HashSet<&str>> = Mutex::new(HashSet::new());
        let asked: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let ask = |url: String| {
            asked.lock().unwrap().push(url.clone());
            let up = !down.lock().unwrap().contains(url.as_str());
            let named = match other.lock().unwrap().contains(url.as_str()) {
                true => "b".repeat(64),
                false => key.clone(),
            };
            async move {
                match up {
                    true => Ok(Answer(named)),
                    false => Err(Error::Invalid("down".into())),
                }
            }
        };
        let quote = async |set: (&[&'static str], &[&'static str])| {
            *down.lock().unwrap() = set.0.iter().copied().collect();
            *other.lock().unwrap() = set.1.iter().copied().collect();
            let found = vec![two.clone()];
            let answered = announced
                .asked(found, &ask, named, Some(QUOTE_GRACE_LEAST))
                .await;
            let at = answered.unwrap().first().map(|(_, url, _)| url.clone());
            (at, std::mem::take(&mut *asked.lock().unwrap()))
        };
        let both = || vec![ONION.to_owned(), CLEAR.to_owned()];

        // Its onion service down: asked there, then at its other URL, where
        // it is asked first from then on.
        assert_eq!(quote((&[ONION], &[])).await, (Some(CLEAR.into()), both()));
        assert_eq!(
            quote((&[], &[])).await,
            (Some(CLEAR.into()), vec![CLEAR.into()])
        );
        // Answering there as another key: not where it answered, forgotten.
        let back = || vec![CLEAR.to_owned(), ONION.to_owned()];
        assert_eq!(quote((&[ONION], &[CLEAR])).await, (None, back()));
        assert_eq!(
            quote((&[], &[])).await,
            (Some(ONION.into()), vec![ONION.into()])
        );
        // Down where it last answered: the others, in the order announced.
        assert_eq!(quote((&[ONION], &[])).await, (Some(CLEAR.into()), both()));
        assert_eq!(quote((&[CLEAR], &[])).await, (Some(ONION.into()), back()));
        assert_eq!(
            quote((&[], &[])).await,
            (Some(ONION.into()), vec![ONION.into()])
        );

        // Kept for so long: asked in the order announced again.
        let since = |url: &str, at| {
            let kept = (url.to_owned(), at);
            announced.answered.lock().unwrap().insert(key.clone(), kept);
        };
        if let Some(then) = Instant::now().checked_sub(KEPT_FOR) {
            since(CLEAR, then);
            assert_eq!(
                quote((&[], &[])).await,
                (Some(ONION.into()), vec![ONION.into()])
            );
        }
        // No longer announced there: neither.
        since("https://moved.example", Instant::now());
        assert_eq!(
            quote((&[], &[])).await,
            (Some(ONION.into()), vec![ONION.into()])
        );
    }

    mod receiving {
        use super::super::receiving_through;
        use licash_wallet::Msat;

        /// Offers of fees in sat.
        fn sats(offers: &[(u64, bool)]) -> Vec<(Msat, bool)> {
            offers.iter().map(|&(f, n)| (Msat::sats(f), n)).collect()
        }

        #[test]
        fn a_wallet_is_paid_through_a_provider_paying_in_notes_costing_little_more() {
            assert_eq!(receiving_through(&[], Msat::sats(10_000)), None);
            // The cheapest, paid in notes or not, if none is.
            assert_eq!(
                receiving_through(&sats(&[(30, false), (20, false)]), Msat::sats(10_000)),
                Some(1)
            );
            // Paid in notes within 1% and 100 sat: 10,000 sat allow 200 more.
            assert_eq!(
                receiving_through(&sats(&[(20, false), (220, true)]), Msat::sats(10_000)),
                Some(1)
            );
            assert_eq!(
                receiving_through(&sats(&[(20, false), (221, true)]), Msat::sats(10_000)),
                Some(0)
            );
            // The cheapest of those paid in notes, and the first among equals.
            let offers = [(20, false), (90, true), (50, true), (50, true)];
            assert_eq!(
                receiving_through(&sats(&offers), Msat::sats(10_000)),
                Some(2)
            );
            // Fees of under a sat count to the msat.
            let m = Msat::from_msat;
            let within = [(m(20), false), (m(100_025), true)];
            assert_eq!(receiving_through(&within, m(500)), Some(1));
            let beyond = [(m(20), false), (m(100_026), true)];
            assert_eq!(receiving_through(&beyond, m(500)), Some(0));
            assert_eq!(
                receiving_through(&sats(&[(5, true), (5, true)]), Msat::sats(1)),
                Some(0)
            );
        }
    }
}
