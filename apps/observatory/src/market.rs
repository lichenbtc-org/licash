//! The movements of value a network offers, each way: what each hub and
//! provider offers ([`Offer`]), read from its terms, and what they come to
//! for an amount ([`Market`]): the cheapest fee, the largest move possible
//! now, the liquidity behind each way, and how these went over time.
//!
//! Offers are read the same way from a service's latest terms and from the
//! samples of its history, so the page's numbers and its charts agree.

use std::collections::{BTreeMap, HashMap, HashSet};

use licash_api::Fee;
use licash_wallet::Msat;
use serde::Serialize;
use serde_json::Value;

use crate::{
    format::json_sat,
    store::Role,
    terms::{HubTerms, Protection, ProviderTerms},
};

/// A way value moves, from where to where.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Way {
    Pay,
    Swap,
    OnchainOut,
    OnchainIn,
    LightningOut,
    LightningIn,
    Donation,
    Protect,
}

impl Way {
    pub const ALL: [Way; 8] = [
        Way::Pay,
        Way::Swap,
        Way::OnchainIn,
        Way::OnchainOut,
        Way::LightningIn,
        Way::LightningOut,
        Way::Donation,
        Way::Protect,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Way::Pay => "pay",
            Way::Swap => "swap",
            Way::OnchainOut => "onchain-out",
            Way::OnchainIn => "onchain-in",
            Way::LightningOut => "lightning-out",
            Way::LightningIn => "lightning-in",
            Way::Donation => "donation",
            Way::Protect => "protect",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Way::Pay => "Pay in Licash",
            Way::Swap => "Move to another hub",
            Way::OnchainOut => "Pay onchain",
            Way::OnchainIn => "Receive onchain",
            Way::LightningOut => "Pay over Lightning",
            Way::LightningIn => "Receive over Lightning",
            Way::Donation => "Receive while offline",
            Way::Protect => "Protect your notes",
        }
    }

    /// Where value comes from and goes to.
    pub fn route(self) -> (&'static str, &'static str) {
        match self {
            Way::Pay => ("Licash", "Licash"),
            Way::Swap => ("Hub", "Other hub"),
            Way::OnchainOut => ("Licash", "Onchain"),
            Way::OnchainIn => ("Onchain", "Licash"),
            Way::LightningOut => ("Licash", "Lightning"),
            Way::LightningIn | Way::Donation => ("Lightning", "Licash"),
            Way::Protect => ("Notes", "Contract"),
        }
    }

    /// What it is, in a line.
    pub fn about(self) -> &'static str {
        match self {
            Way::Pay => "Notes to anyone at the same hub, paid to the hub.",
            Way::Swap => "Notes at one hub for notes at another, through a provider.",
            Way::OnchainOut => {
                "An onchain coin for notes, paid out by a provider, miners included."
            }
            Way::OnchainIn => {
                "Notes for an onchain coin, deposited with a provider, miners included."
            }
            Way::LightningOut => "A Lightning invoice paid for notes, routing included.",
            Way::LightningIn => "Notes for a Lightning payment, the invoice asking the fee on top.",
            Way::Donation => {
                "Lightning payments to a Licash code taken while its wallet is offline."
            }
            Way::Protect => {
                "A contract that pays your notes back onchain if the hub stops: \
                             its opening and interest, the reserve aside."
            }
        }
    }

    /// The liquidity it draws on, if any is said.
    pub fn pool(self) -> Option<Pool> {
        match self {
            Way::Pay => None,
            Way::Swap | Way::OnchainIn | Way::LightningIn | Way::Donation => Some(Pool::Notes),
            Way::OnchainOut => Some(Pool::Coins),
            Way::LightningOut => Some(Pool::Channels),
            Way::Protect => Some(Pool::Lending),
        }
    }
}

/// Liquidity of a kind, which several ways may draw on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pool {
    /// The most providers offer to move into hubs: into a hub, from another,
    /// from onchain or from Lightning.
    Notes,
    /// Coins providers can pay out onchain.
    Coins,
    /// What providers and hubs can pay over Lightning.
    Channels,
    /// What hubs lend to a contract's opening.
    Lending,
}

impl Pool {
    pub const ALL: [Pool; 4] = [Pool::Notes, Pool::Coins, Pool::Channels, Pool::Lending];

    pub fn label(self) -> &'static str {
        match self {
            Pool::Notes => "Into hubs",
            Pool::Coins => "Out onchain",
            Pool::Channels => "Out to Lightning",
            Pool::Lending => "Contract lending",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Pool::Notes => {
                "The most providers offer to move into hubs, for swaps and receipts into them"
            }
            Pool::Coins => "Coins providers can pay out onchain now",
            Pool::Channels => "What providers and hubs can pay over Lightning now",
            Pool::Lending => "What hubs lend to one contract's opening now",
        }
    }
}

/// What a movement costs, for an amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Price {
    /// `fee` on the amount, rounded up to the sat if `whole_sat`, and
    /// `extra` besides (miners, notes made).
    Fee {
        fee: Fee,
        #[serde(serialize_with = "json_sat")]
        extra: Msat,
        whole_sat: bool,
    },
    /// A contract protecting the amount: its cap the smallest offered of
    /// at least it, for `blocks`; its opening and interest.
    Contract {
        opening: u64,
        ppm_year: u32,
        blocks: u32,
        year_blocks: u32,
        min_cap: u32,
        max_cap: u32,
    },
    /// A hub of an older version: one contract, of `cap`, at `price`.
    Fixed { price: u64, cap: u64 },
}

impl Price {
    pub fn cost(&self, amount: Msat) -> Option<Msat> {
        match *self {
            Price::Fee {
                fee,
                extra,
                whole_sat,
            } => {
                let due = fee.due(amount);
                let due = match whole_sat {
                    true => Msat::from_sat(due.sat_ceil())?,
                    false => due,
                };
                Some(due.saturating_add(extra))
            }
            Price::Contract {
                opening,
                ppm_year,
                blocks,
                year_blocks,
                min_cap,
                max_cap,
            } => {
                let cap = contract_cap(amount, min_cap, max_cap)?;
                let interest = licash_api::rate(ppm_year, cap, blocks, year_blocks);
                Msat::from_sat(opening.saturating_add(interest))
            }
            Price::Fixed { price, cap } => match amount.sat_ceil() <= cap {
                true => Msat::from_sat(price),
                false => None,
            },
        }
    }
}

/// The cap of a contract protecting `amount`: the smallest a hub offers of
/// at least it; any between its least and most for a hub of the caps of
/// before ([`licash_api::MIN_CAP`]).
pub fn contract_cap(amount: Msat, min_cap: u32, max_cap: u32) -> Option<u32> {
    let sat = amount.sat_ceil().max(u64::from(min_cap));
    let cap = match max_cap >= licash_api::MIN_CAP {
        true => licash_api::cap_at_least(sat)?,
        false => u32::try_from(sat).ok()?,
    };
    (cap <= max_cap).then_some(cap)
}

/// A movement a service offers, as its terms say.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Offer {
    pub way: Way,
    pub service: String,
    pub role: Role,
    /// The hub whose notes it moves: a hub's own, or the one a provider
    /// pays into. None for a provider taking notes at any of its hubs.
    pub hub: Option<String>,
    pub price: Price,
    #[serde(serialize_with = "json_sat")]
    pub min: Msat,
    /// The most one move may be now; none if not said.
    #[serde(serialize_with = "json_sat")]
    pub max: Option<Msat>,
    /// The liquidity behind it now ([`Way::pool`]), if said.
    #[serde(serialize_with = "json_sat")]
    pub depth: Option<Msat>,
}

impl Offer {
    /// Its fee on `amount`, if it takes it now.
    pub fn quote(&self, amount: Msat) -> Option<Msat> {
        if amount < self.min || self.max.is_some_and(|max| amount > max) {
            return None;
        }
        self.price.cost(amount)
    }
}

fn sats(sat: u64) -> Msat {
    Msat::from_sat(sat).unwrap_or(Msat::MAX)
}

/// What hub `id` offers by its terms.
pub fn of_hub(id: &str, terms: &HubTerms) -> Vec<Offer> {
    let offer = |way, price, min, max, depth| Offer {
        way,
        service: id.to_owned(),
        role: Role::Hub,
        hub: Some(id.to_owned()),
        price,
        min,
        max,
        depth,
    };
    let fee = |fee, extra| Price::Fee {
        fee,
        extra,
        whole_sat: false,
    };
    let mut out = Vec::new();
    if let Some(fees) = terms.fees {
        // Two notes made for others: the payee's and the change.
        let made = fees.output_msat.saturating_mul(2);
        out.push(offer(
            Way::Pay,
            // Flat: the same whatever the amount, as the hub cannot read it.
            fee(
                Fee {
                    base: fees.spend.base,
                    ppm: 0,
                },
                made,
            ),
            Msat::ZERO,
            None,
            None,
        ));
    }
    if let Some(l) = &terms.lightning {
        let max = Some(l.max_pay);
        out.push(offer(
            Way::LightningOut,
            fee(l.pay, Msat::ZERO),
            Msat::ZERO,
            max,
            max,
        ));
        out.push(offer(
            Way::LightningIn,
            fee(l.receive, Msat::ZERO),
            l.min_receive,
            Some(l.max_receive),
            None,
        ));
    }
    if let Some(p) = terms.protection.as_ref().filter(|p| !p.mock) {
        if let Some(price) = contract_price(p) {
            let most = p.max_cap.or(p.cap).map(sats);
            let max = if p.full { Some(Msat::ZERO) } else { most };
            let lends = if p.full { Some(0) } else { p.funds };
            out.push(offer(Way::Protect, price, Msat::ZERO, max, lends.map(sats)));
        }
    }
    out
}

/// A hub's contracts as a price: a year of its network's blocks, within
/// what it lets a contract last.
fn contract_price(p: &Protection) -> Option<Price> {
    match (p.opening, p.ppm_year) {
        (Some(opening), Some(ppm)) => {
            let year = p.year_blocks.unwrap_or(u64::from(licash_api::YEAR_BLOCKS));
            let least = p.min_blocks.unwrap_or(0);
            let blocks = year.min(p.max_blocks.unwrap_or(u64::MAX)).max(least);
            Some(Price::Contract {
                opening,
                ppm_year: u32::try_from(ppm).ok()?,
                blocks: u32::try_from(blocks).ok()?,
                year_blocks: u32::try_from(year).ok()?,
                min_cap: u32::try_from(p.min_cap.unwrap_or(0)).ok()?,
                max_cap: u32::try_from(p.max_cap.or(p.cap)?).ok()?,
            })
        }
        _ => Some(Price::Fixed {
            price: p.price?,
            cap: p.cap?,
        }),
    }
}

/// The blocks [`Price::Contract`] prices a contract for, if it does.
pub fn contract_blocks(price: &Price) -> Option<u32> {
    match price {
        Price::Contract { blocks, .. } => Some(*blocks),
        _ => None,
    }
}

/// What provider `id` offers by its terms, its hubs named by `hub_of` from
/// their addresses: those of hubs not watched are left out.
pub fn of_provider(
    id: &str,
    terms: &ProviderTerms,
    hub_of: impl Fn(&Value) -> Option<String>,
) -> Vec<Offer> {
    let hubs: Vec<(String, Msat)> = (terms.hubs.iter())
        .filter_map(|(address, stock)| Some((hub_of(address)?, *stock)))
        .collect();
    let mut out = Vec::new();
    let mut offer = |way, hub: Option<&String>, price, min, max, depth| {
        out.push(Offer {
            way,
            service: id.to_owned(),
            role: Role::Provider,
            hub: hub.cloned(),
            price,
            min,
            max,
            depth,
        })
    };
    let fee = |fee, extra, whole_sat| Price::Fee {
        fee,
        extra,
        whole_sat,
    };
    // Each into a hub, from any other of its own.
    if let Some(f) = terms.fee.filter(|_| terms.hubs.len() >= 2) {
        for (hub, stock) in &hubs {
            let max = terms.max.map_or(*stock, |max| max.min(*stock));
            let min = terms.min.unwrap_or(Msat::ZERO);
            offer(
                Way::Swap,
                Some(hub),
                fee(f, Msat::ZERO, false),
                min,
                Some(max),
                Some(*stock),
            );
        }
    }
    if let Some(c) = &terms.chain {
        let price = fee(c.fee, sats(c.miner), false);
        let max = Some(sats(c.max));
        offer(Way::OnchainOut, None, price, sats(c.min), max, max);
    }
    if let Some(l) = &terms.lightning {
        let max = Some(l.max);
        offer(
            Way::LightningOut,
            None,
            fee(l.fee, Msat::ZERO, false),
            Msat::ZERO,
            max,
            max,
        );
    }
    for (hub, stock) in &hubs {
        let stock = *stock;
        if let Some(d) = &terms.deposits {
            let price = fee(d.fee, sats(d.miner), true);
            let max = sats(d.max).min(stock);
            offer(
                Way::OnchainIn,
                Some(hub),
                price,
                sats(d.min),
                Some(max),
                Some(stock),
            );
        }
        if let Some(r) = &terms.receive {
            let price = fee(r.fee, Msat::ZERO, false);
            offer(
                Way::LightningIn,
                Some(hub),
                price,
                r.min,
                Some(r.max.min(stock)),
                Some(stock),
            );
        }
        if let Some(d) = &terms.donations {
            let price = fee(d.fee, Msat::ZERO, false);
            offer(
                Way::Donation,
                Some(hub),
                price,
                d.min,
                Some(d.max.min(stock)),
                Some(stock),
            );
        }
    }
    out
}

/// The offers of one moment of the history.
#[derive(Clone, Debug, Default)]
pub struct Slice {
    pub at: i64,
    pub offers: Vec<Offer>,
}

/// One service's terms for a way, for an amount.
#[derive(Clone, Debug, Serialize)]
pub struct Quote {
    pub service: String,
    pub role: Role,
    /// Its fee on the amount: none if it takes no such amount now.
    #[serde(serialize_with = "json_sat")]
    pub fee: Option<Msat>,
    #[serde(serialize_with = "json_sat")]
    pub min: Msat,
    /// The most one move may be now, at any of its hubs; none if not said.
    #[serde(serialize_with = "json_sat")]
    pub max: Option<Msat>,
}

/// A way at one moment of the history.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Point {
    pub at: i64,
    /// The cheapest fee on the amount, if any took it.
    #[serde(serialize_with = "json_sat")]
    pub fee: Option<Msat>,
    /// The largest move then, if any was said.
    #[serde(serialize_with = "json_sat")]
    pub most: Option<Msat>,
    /// Services offering it.
    pub offered: u32,
}

/// A way, for an amount: each service's quote, the cheapest first, and its
/// history.
#[derive(Clone, Debug, Serialize)]
pub struct WayMarket {
    pub way: Way,
    pub quotes: Vec<Quote>,
    pub series: Vec<Point>,
}

impl WayMarket {
    /// The cheapest quote that takes the amount.
    pub fn best(&self) -> Option<&Quote> {
        self.quotes.first().filter(|q| q.fee.is_some())
    }

    /// Services taking the amount now.
    pub fn taking(&self) -> usize {
        self.quotes.iter().filter(|q| q.fee.is_some()).count()
    }

    /// The largest move possible now: none if none is offered, or if a
    /// service says no limit (then [`WayMarket::unlimited`]).
    pub fn most(&self) -> Option<Msat> {
        self.quotes.iter().map(|q| q.max).max().flatten()
    }

    pub fn unlimited(&self) -> bool {
        !self.quotes.is_empty() && self.quotes.iter().any(|q| q.max.is_none())
    }

    /// The least any service takes, to say from what amount it is offered.
    pub fn least(&self) -> Option<Msat> {
        self.quotes.iter().map(|q| q.min).min()
    }
}

/// Moving from one hub into another: the best of the providers at both.
#[derive(Clone, Debug, Serialize)]
pub struct Pair {
    pub from: String,
    pub to: String,
    #[serde(serialize_with = "json_sat")]
    pub fee: Option<Msat>,
    /// The largest move into `to` now, from `from`.
    #[serde(serialize_with = "json_sat")]
    pub most: Option<Msat>,
    pub providers: usize,
}

/// A pool's depth now and over time, in all and at each hub.
#[derive(Clone, Debug, Serialize)]
pub struct PoolMarket {
    pub pool: Pool,
    #[serde(serialize_with = "json_sat")]
    pub now: Msat,
    pub series: Vec<Depth>,
    /// At each hub, for pools of hubs ([`Pool::Notes`], [`Pool::Lending`]).
    pub hubs: Vec<HubDepth>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Depth {
    pub at: i64,
    /// None where nothing was sampled.
    #[serde(serialize_with = "json_sat")]
    pub depth: Option<Msat>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HubDepth {
    pub hub: String,
    #[serde(serialize_with = "json_sat")]
    pub now: Msat,
    pub series: Vec<Depth>,
}

/// The network's movements for an amount.
#[derive(Clone, Debug, Serialize)]
pub struct Market {
    #[serde(serialize_with = "json_sat")]
    pub amount: Msat,
    pub ways: Vec<WayMarket>,
    pub pairs: Vec<Pair>,
    pub pools: Vec<PoolMarket>,
}

impl Market {
    /// The market for `amount`: `now` the offers of the services answering,
    /// `history` those of the range, `hubs` the hubs watched, in order.
    pub fn price(now: &[Offer], history: &[Slice], hubs: &[String], amount: Msat) -> Self {
        let ways = Way::ALL
            .into_iter()
            .map(|way| WayMarket {
                way,
                quotes: quotes(now, way, amount),
                series: history
                    .iter()
                    .map(|slice| point(slice, way, amount))
                    .collect(),
            })
            .collect();
        let pools = Pool::ALL
            .into_iter()
            .map(|pool| {
                let series = |hub: Option<&str>| {
                    let series = history.iter().map(|slice| Depth {
                        at: slice.at,
                        depth: (!slice.offers.is_empty()).then(|| depth(&slice.offers, pool, hub)),
                    });
                    series.collect()
                };
                let by_hub = matches!(pool, Pool::Notes | Pool::Lending);
                PoolMarket {
                    pool,
                    now: depth(now, pool, None),
                    series: series(None),
                    hubs: (hubs.iter().filter(|_| by_hub))
                        .map(|hub| HubDepth {
                            hub: hub.clone(),
                            now: depth(now, pool, Some(hub)),
                            series: series(Some(hub)),
                        })
                        .collect(),
                }
            })
            .collect();
        Market {
            amount,
            ways,
            pairs: pairs(now, hubs, amount),
            pools,
        }
    }

    pub fn way(&self, way: Way) -> Option<&WayMarket> {
        self.ways.iter().find(|w| w.way == way)
    }

    pub fn pool(&self, pool: Pool) -> Option<&PoolMarket> {
        self.pools.iter().find(|p| p.pool == pool)
    }
}

/// Each service's quote for `way`: the best of its offers (of its hubs),
/// those taking the amount first, the cheapest first.
fn quotes(offers: &[Offer], way: Way, amount: Msat) -> Vec<Quote> {
    let mut by: BTreeMap<&str, Quote> = BTreeMap::new();
    for offer in offers.iter().filter(|o| o.way == way) {
        let fee = offer.quote(amount);
        let quote = by.entry(&offer.service).or_insert(Quote {
            service: offer.service.clone(),
            role: offer.role,
            fee,
            min: offer.min,
            max: offer.max,
        });
        quote.fee = match (quote.fee, fee) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        quote.min = quote.min.min(offer.min);
        quote.max = match (quote.max, offer.max) {
            (Some(a), Some(b)) => Some(a.max(b)),
            _ => None,
        };
    }
    let mut quotes: Vec<Quote> = by.into_values().collect();
    quotes.sort_by_key(|q| (q.fee.is_none(), q.fee, q.min));
    quotes
}

fn point(slice: &Slice, way: Way, amount: Msat) -> Point {
    let quotes = quotes(&slice.offers, way, amount);
    Point {
        at: slice.at,
        fee: quotes.iter().filter_map(|q| q.fee).min(),
        most: quotes.iter().filter_map(|q| q.max).max(),
        offered: u32::try_from(quotes.len()).unwrap_or(u32::MAX),
    }
}

/// What `offers` hold of `pool`, at `hub` or in all: each service's at each
/// hub counted once, however many ways draw on it.
pub fn depth(offers: &[Offer], pool: Pool, hub: Option<&str>) -> Msat {
    let mut each: HashMap<(&str, Option<&str>), Msat> = HashMap::new();
    let drawn = offers.iter().filter(|o| {
        o.way.pool() == Some(pool) && hub.is_none_or(|hub| o.hub.as_deref() == Some(hub))
    });
    for offer in drawn {
        let Some(depth) = offer.depth else { continue };
        let at = each
            .entry((&offer.service, offer.hub.as_deref()))
            .or_default();
        *at = (*at).max(depth);
    }
    each.into_values()
        .fold(Msat::ZERO, |all, d| all.saturating_add(d))
}

/// Each hub into each other that some provider at both moves between, in
/// the order of `hubs`: as many as the providers' swap offers' pairs of
/// hubs, not every pair of the hubs announced.
fn pairs(offers: &[Offer], hubs: &[String], amount: Msat) -> Vec<Pair> {
    let order: HashMap<&str, usize> = (hubs.iter().enumerate())
        .map(|(i, hub)| (hub.as_str(), i))
        .collect();
    // Each provider's swaps, by the hub they move into.
    let mut at: HashMap<&str, Vec<(usize, &Offer)>> = HashMap::new();
    for swap in offers.iter().filter(|o| o.way == Way::Swap) {
        if let Some(&to) = swap.hub.as_deref().and_then(|hub| order.get(hub)) {
            at.entry(&swap.service).or_default().push((to, swap));
        }
    }
    let mut into: BTreeMap<(usize, usize), Vec<&Offer>> = BTreeMap::new();
    for swaps in at.values() {
        let froms: HashSet<usize> = swaps.iter().map(|(hub, _)| *hub).collect();
        for from in froms {
            for &(to, swap) in swaps.iter().filter(|(to, _)| *to != from) {
                into.entry((from, to)).or_default().push(swap);
            }
        }
    }
    (into.into_iter())
        .map(|((from, to), into)| Pair {
            from: hubs[from].clone(),
            to: hubs[to].clone(),
            fee: into.iter().filter_map(|s| s.quote(amount)).min(),
            most: into.iter().filter_map(|s| s.max).max(),
            providers: into.len(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fee(base: u64, ppm: u64) -> Fee {
        Fee {
            base: Msat::from_msat(base),
            ppm,
        }
    }

    fn offer(way: Way, service: &str, hub: &str, ppm: u64, max: u64, depth: u64) -> Offer {
        Offer {
            way,
            service: service.into(),
            role: Role::Provider,
            hub: Some(hub.into()),
            price: Price::Fee {
                fee: fee(0, ppm),
                extra: Msat::ZERO,
                whole_sat: false,
            },
            min: Msat::sats(10),
            max: Some(Msat::sats(max)),
            depth: Some(Msat::sats(depth)),
        }
    }

    #[test]
    fn a_fee_on_chain_is_rounded_up_to_the_sat_and_its_miners_added() {
        let price = Price::Fee {
            fee: fee(100_000, 500),
            extra: Msat::sats(500),
            whole_sat: true,
        };
        // 100 sat, and 0.05% of 1,001 sat: 0.5005 sat, rounded up.
        assert_eq!(price.cost(Msat::sats(1_001)), Some(Msat::sats(601)));
    }

    #[test]
    fn a_contract_is_priced_for_its_cap_and_a_year_within_its_terms() {
        let p = Protection {
            opening: Some(10_000),
            ppm_year: Some(3_000),
            min_cap: Some(131_071),
            max_cap: Some(33_554_431),
            min_blocks: Some(4_032),
            max_blocks: Some(100_000),
            year_blocks: Some(1_051_200),
            funds: Some(1_000_000),
            ..Protection::default()
        };
        let price = contract_price(&p).unwrap();
        assert_eq!(
            contract_blocks(&price),
            Some(100_000),
            "the longest it lets"
        );
        // 10,000 sat protects the least cap, 131,071 sat.
        let interest = licash_api::rate(3_000, 131_071, 100_000, 1_051_200);
        assert_eq!(
            price.cost(Msat::sats(10_000)),
            Msat::from_sat(10_000 + interest)
        );
        assert_eq!(price.cost(Msat::sats(40_000_000)), None, "past its most");
        // An older hub's caps, below today's least: any between.
        let old = Protection {
            opening: Some(23_000),
            ppm_year: Some(10_000),
            min_cap: Some(4_096),
            max_cap: Some(4_096),
            ..Protection::default()
        };
        let price = contract_price(&old).unwrap();
        assert!(price.cost(Msat::sats(4_000)).is_some());
        assert_eq!(price.cost(Msat::sats(5_000)), None);
        let fixed = Protection {
            cap: Some(4_096),
            price: Some(23_000),
            ..Protection::default()
        };
        let price = contract_price(&fixed).unwrap();
        assert_eq!(price.cost(Msat::sats(4_096)), Some(Msat::sats(23_000)));
    }

    #[test]
    fn a_full_hub_offers_no_opening_and_lends_nothing() {
        let terms = HubTerms {
            protection: Some(Protection {
                opening: Some(1),
                ppm_year: Some(1),
                max_cap: Some(1 << 20),
                funds: Some(500_000),
                full: true,
                ..Protection::default()
            }),
            ..HubTerms::default()
        };
        let offers = of_hub("h", &terms);
        let protect = offers.iter().find(|o| o.way == Way::Protect).unwrap();
        assert_eq!(protect.quote(Msat::sats(1_000)), None);
        assert_eq!(depth(&offers, Pool::Lending, None), Msat::ZERO);
    }

    #[test]
    fn a_provider_offers_each_way_into_each_hub_watched_within_its_stock() {
        let addr = |a: &str| Value::String(a.into());
        let terms = ProviderTerms {
            fee: Some(fee(0, 500)),
            min: Some(Msat::sats(10)),
            max: Some(Msat::sats(1_000_000)),
            hubs: vec![
                (addr("a"), Msat::sats(300)),
                (addr("b"), Msat::sats(5_000_000)),
                (addr("unwatched"), Msat::sats(9)),
            ],
            receive: Some(licash_api::swaps::Receives {
                fee: fee(1_000, 1_000),
                min: Msat::sats(100),
                max: Msat::sats(1_000_000),
            }),
            ..ProviderTerms::default()
        };
        let hub_of = |a: &Value| a.as_str().filter(|a| *a != "unwatched").map(str::to_owned);
        let offers = of_provider("p", &terms, hub_of);
        let swaps: Vec<&Offer> = offers.iter().filter(|o| o.way == Way::Swap).collect();
        assert_eq!(swaps.len(), 2, "into each hub watched");
        let into_a = swaps
            .iter()
            .find(|o| o.hub.as_deref() == Some("a"))
            .unwrap();
        assert_eq!(
            into_a.max,
            Some(Msat::sats(300)),
            "the most it offers there"
        );
        assert_eq!(into_a.quote(Msat::sats(1_000)), None);
        let into_b = swaps
            .iter()
            .find(|o| o.hub.as_deref() == Some("b"))
            .unwrap();
        assert_eq!(into_b.max, Some(Msat::sats(1_000_000)), "its most");
        // What it offers into each hub counted once, for swaps and receipts alike.
        assert_eq!(depth(&offers, Pool::Notes, None), Msat::sats(5_000_300));
        assert_eq!(depth(&offers, Pool::Notes, Some("a")), Msat::sats(300));
        // A provider at one hub moves nothing between hubs.
        let one = ProviderTerms {
            hubs: vec![(addr("a"), Msat::sats(300))],
            ..terms
        };
        let offers = of_provider("p", &one, hub_of);
        assert!(offers.iter().all(|o| o.way != Way::Swap));
        assert!(offers.iter().any(|o| o.way == Way::LightningIn));
    }

    /// However many hubs are announced, only the pairs a provider moves
    /// between are priced: not each hub to each other.
    #[test]
    fn hubs_no_provider_moves_between_make_no_pairs() {
        let hubs: Vec<String> = (0..2_000).map(|i| format!("h{i}")).collect();
        let now = vec![
            offer(Way::Swap, "p", "h7", 100, 500, 500),
            offer(Way::Swap, "p", "h3", 100, 500, 500),
            offer(Way::Swap, "p", "h3", 200, 900, 900),
            offer(Way::Swap, "q", "h1999", 100, 500, 500),
        ];
        let market = Market::price(&now, &[], &hubs, Msat::sats(100));
        let ends: Vec<_> = (market.pairs.iter())
            .map(|p| (p.from.as_str(), p.to.as_str(), p.providers))
            .collect();
        assert_eq!(
            ends,
            [("h3", "h7", 1), ("h7", "h3", 2)],
            "in the hubs' order"
        );
    }

    #[test]
    fn the_market_says_the_cheapest_that_takes_the_amount_and_each_direction() {
        let now = vec![
            offer(Way::Swap, "cheap", "a", 100, 500, 500),
            offer(Way::Swap, "cheap", "b", 100, 500, 500),
            offer(Way::Swap, "dear", "a", 1_000, 50_000, 50_000),
            offer(Way::Swap, "dear", "b", 1_000, 50_000, 50_000),
            offer(Way::Swap, "lone", "c", 2_000, 50_000, 50_000),
        ];
        let hubs = ["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let history = [
            Slice::default(),
            Slice {
                at: 1,
                offers: now.clone(),
            },
        ];
        let market = Market::price(&now, &history, &hubs, Msat::sats(10_000));
        let swap = market.way(Way::Swap).unwrap();
        let best = swap.best().unwrap();
        assert_eq!(best.service, "dear", "the cheapest takes no such amount");
        assert_eq!(best.fee, Some(Msat::sats(10)));
        assert_eq!(swap.taking(), 2, "lone takes it, though into c only");
        assert_eq!(swap.most(), Some(Msat::sats(50_000)));
        assert_eq!(swap.series[0].offered, 0, "nothing sampled is nothing");
        assert_eq!(swap.series[1].fee, Some(Msat::sats(10)));
        let pair = |from: &str, to: &str| {
            let p = market.pairs.iter().find(|p| p.from == from && p.to == to);
            p.unwrap().clone()
        };
        assert_eq!(pair("a", "b").providers, 2);
        assert_eq!(pair("a", "b").fee, Some(Msat::sats(10)));
        assert_eq!(pair("b", "a").providers, 2);
        let none = market.pairs.iter().filter(|p| p.from == "c" || p.to == "c");
        assert_eq!(none.count(), 0, "no provider is at both: no pair");
        assert_eq!(market.pairs.len(), 2);
        let notes = market.pool(Pool::Notes).unwrap();
        assert_eq!(notes.now, Msat::sats(151_000), "each at each hub, once");
        assert_eq!(notes.series[0].depth, None, "a gap, not none");
        assert_eq!(notes.hubs.len(), 3);
    }
}
