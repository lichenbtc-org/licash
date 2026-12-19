//! What the wallet did and what it cost, for the Stats screen: one flat
//! record for each thing that happened, with its own fee and time and
//! nothing grouped by period (the app does that, in its own time zone).
//!
//! The history's lines are the one definition of an amount and a fee, so
//! the two never disagree; this adds what it cannot say (the coins
//! paid on Bitcoin that are spent now, when each operation ended, the
//! parts of a fee) and the balance at past times, replayed from the
//! records. Nothing here writes, and nothing is stored: a wallet from an
//! earlier version has all of it at once.

//!
//! The records and the replay over the SDK's wallet are portable, for the
//! browser's wallet to share, with what only an app can tell (the history,
//! the contracts, the times of blocks) in [`StatsParts`]; the wallet's
//! calls are native.

use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(feature = "native")]
use std::sync::{Arc, PoisonError};

use bitcoin::Txid;
use licash_wallet::{Journal, LockState, Msat, Transport};

#[cfg(all(test, feature = "native"))]
use crate::history::issued_receipts;

#[cfg(feature = "native")]
use super::Wallet;
#[cfg(feature = "native")]
use crate::ChainSource;
use crate::{onchain_msat, Activity, Kind, LicashError, State};

/// What [`stats`] cannot read from the wallet.
pub struct StatsParts<'a> {
    /// The history, as [`crate::history::history`] tells it.
    pub history: Vec<Activity>,
    /// What each contract protects (its cap) and costs (its price less her
    /// reserve, which comes back), in sat, by its id.
    pub contracts: HashMap<String, (u64, u64)>,
    /// The transactions funding contracts, those signed.
    pub fundings: Vec<Txid>,
    /// The time of the block at a height, if it can be told.
    pub time_of: &'a dyn Fn(u32) -> Option<i64>,
}

/// How a payment was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// In notes.
    Licash,
    /// Over Lightning, through a swap provider.
    Lightning,
    /// On Bitcoin.
    Bitcoin,
}

/// What a thing was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Flow {
    /// Money that came to the wallet.
    Received,
    /// Money that left it to someone else.
    Sent,
    /// Money the wallet moved between its own places: Bitcoin into notes, or
    /// notes from one hub to another.
    Moved,
    /// Notes paid to the wallet itself, as their hub knew their amounts.
    Refreshed,
    /// A recovery contract bought.
    Protection,
    /// A price paid to a hub to keep an object of the wallet's backup.
    HubBackup,
}

/// One thing that happened.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct StatEvent {
    /// Its id in the history, in hex, or the coin's transaction.
    pub id: String,
    pub flow: Flow,
    pub way: Way,
    pub state: State,
    /// When it began, or came, in seconds since 1970: the history's time.
    /// None for a coin paid on Bitcoin whose block's time is not known.
    pub at: Option<i64>,
    /// Seconds from its beginning to its end, for what the wallet carries
    /// out itself and that was done: none for what waits for another.
    pub took: Option<u64>,
    /// In msat, on Bitcoin too, fees aside: what was paid or received, the
    /// notes reminted, or what a contract protects at most.
    pub amount_msat: u64,
    /// What it cost the wallet, in msat, once settled: none while under
    /// way and for what failed, but a Lightning payment refunded, which
    /// kept the cost of its refund.
    pub fee_msat: u64,
    /// Of `fee_msat`, the hub's, as recorded: none if not told apart.
    pub hub_fee_msat: Option<u64>,
    /// Of `fee_msat`, what a swap provider took, its miners' fee included.
    pub provider_fee_msat: Option<u64>,
    /// Of `fee_msat`, the wallet's share of the claim fee, if confirmed and recorded.
    pub network_fee_msat: Option<u64>,
}

/// All of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct Stats {
    pub events: Vec<StatEvent>,
}

/// What the wallet held at a time, in msat.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BalancePoint {
    pub at: i64,
    /// In notes, at every hub, under way included.
    pub licash_msat: u64,
    /// In coins on Bitcoin.
    pub bitcoin_msat: u64,
    /// Of `licash_msat`, at each hub, by URL.
    pub hubs: Vec<HubAmount>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct HubAmount {
    pub hub: String,
    pub amount_msat: u64,
}

/// What is known of the operations the history's lines come from.
struct Records {
    journal: Journal,
    locks: HashMap<String, licash_wallet::Lock>,
    payouts: HashMap<String, licash_wallet::Payout>,
    swaps: HashMap<String, licash_wallet::Swap>,
    deposits: HashMap<String, licash_wallet::Deposit>,
    /// Transactions of the wallet's own coins: spending a coin of its own.
    spends: HashSet<Txid>,
    /// Contracts, by id: what each protects and costs, in sat, her reserve
    /// not counted in the cost.
    contracts: HashMap<String, (u64, u64)>,
    /// The ids of the receipts that are no payment to the wallet: the
    /// notes a swap brought it, and the notes a contract's hub issued it
    /// of her own coin. They are the money of another event.
    own: HashSet<String>,
}

/// Everything that happened, newest first as the history is, of the
/// wallet and what `parts` tell of it.
pub fn stats<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    parts: StatsParts<'_>,
) -> Result<Stats, LicashError> {
    let StatsParts {
        history,
        contracts,
        fundings,
        time_of,
    } = parts;
    let records = Records {
        journal: wallet.journal()?,
        locks: wallet
            .locks()?
            .into_iter()
            .map(|l| (l.id.clone(), l))
            .collect(),
        payouts: wallet
            .payouts()?
            .into_iter()
            .map(|p| (p.hash.clone(), p))
            .collect(),
        swaps: wallet
            .swaps()?
            .into_iter()
            .map(|s| (s.hash.clone(), s))
            .collect(),
        deposits: wallet
            .deposits()?
            .into_iter()
            .map(|d| (d.hash.clone(), d))
            .collect(),
        spends: HashSet::new(),
        contracts,
        own: HashSet::new(),
    };
    let spends = records
        .journal
        .coins
        .iter()
        .filter_map(|c| c.spent_by)
        .collect();
    let own: HashSet<String> = records
        .swaps
        .values()
        .filter_map(|s| s.theirs.clone())
        .collect();
    let records = Records {
        spends,
        own,
        ..records
    };
    let mut events = Vec::new();
    for line in history {
        if let Some(event) = line_event(&line, &records) {
            events.push(event);
        }
    }
    events.extend(coin_events(&records, fundings, time_of));
    Ok(Stats { events })
}

/// What a contract holds of the wallet's money that is neither a coin nor
/// a note: her reserve, and her funded part until the hub issues it as
/// notes. Her reserve is counted, and the coin that paid for the contract's
/// funding less its `price`, from the moment the funding is signed, as the
/// balance counts them; her funded part from the end of that coin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// The contract's id: its recovery's claim of her notes ends with it.
    pub id: [u8; 32],
    /// The transaction and the value, in sat, of that coin.
    pub coin: (Txid, u64),
    /// What the contract cost her of that coin, in sat: her reserve and the
    /// hub's fee, gone from the balance once the funding is signed.
    pub price: u64,
    /// When she started the contract, in seconds since 1970, which the
    /// funding's signing follows by minutes: the price is counted gone
    /// from then, or from the coin's block if later.
    pub signed_at: i64,
    /// Her reserve, in sat, held until `reserve_until`: none if not told.
    pub reserve: u64,
    /// When the reserve ends, in seconds since 1970: none while held.
    pub reserve_until: Option<i64>,
    /// Her funded part, in sat, held until `funded_until`.
    pub funded: u64,
    /// When the funded part is notes (or is claimed): none while held.
    pub funded_until: Option<i64>,
}

/// What the wallet held at each of `instants` (seconds since 1970),
/// replayed from when its notes came and were spent and its coins were
/// found and spent. A note counts from its arrival until what spent
/// it ended; a coin from the time of its block until the block that
/// spent it; what `held` contracts keep of hers from the end of the coin
/// that paid for them. A note a contract's recovery claimed, as its fold
/// does, counts until that contract paid her back. A moment between a coin's spend and the notes it
/// made is in neither: about, not exact. `time_of` tells the time of the
/// block at a height, if it can be told.
pub fn balance_over<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    instants: Vec<i64>,
    held: &[Held],
    time_of: &dyn Fn(u32) -> Option<i64>,
) -> Result<Vec<BalancePoint>, LicashError> {
    let journal = wallet.journal()?;
    // A coin spent on a move is no longer a coin once its notes came,
    // whether or not the scan has seen its spend in a block yet.
    let mut moved_at: HashMap<Txid, i64> = HashMap::new();
    for deposit in wallet.deposits()? {
        let paid = deposit.funding.map(|(paid, _)| paid.txid);
        let came = journal.ended.get(&deposit.hash);
        if let Some((txid, at)) = paid.zip(came) {
            moved_at.insert(txid, *at);
        }
    }
    Ok(replay(&journal, &moved_at, held, instants, time_of))
}

/// [`balance_over`] of what the wallet's records say: `moved_at` the time
/// each coin's spend, a move to notes, was done.
fn replay(
    journal: &Journal,
    moved_at: &HashMap<Txid, i64>,
    held: &[Held],
    instants: Vec<i64>,
    time_of: &dyn Fn(u32) -> Option<i64>,
) -> Vec<BalancePoint> {
    // A claimed note is spent when its contract paid her back; if that is
    // not known yet, it counts still.
    let paid_back: HashMap<[u8; 32], i64> = held
        .iter()
        .filter_map(|h| Some((h.id, h.reserve_until?)))
        .collect();
    // Each coin from its block's time until the first of its spend's
    // block and its move's notes; one whose block's time is not known
    // is not placed.
    let mut coins = Vec::new();
    for coin in &journal.coins {
        let Some(from) = time_of(coin.height) else {
            continue;
        };
        let spent = coin.spent_height.and_then(time_of);
        let moved = coin.spent_by.and_then(|by| moved_at.get(&by).copied());
        if coin.spent_height.is_some() && spent.is_none() && moved.is_none() {
            continue;
        }
        let until = spent.into_iter().chain(moved).min();
        let of = |h: &&Held| h.coin == (coin.txid, coin.value);
        let Some(h) = held.iter().find(of) else {
            coins.push((coin.value, from, until));
            continue;
        };
        // Whole until the funding is signed, then less its price, which
        // the reserve she holds in it makes up in part: as the balance
        // counts them. Her part is its own from the end of the coin.
        let signed = until
            .map_or(h.signed_at, |end| h.signed_at.min(end))
            .max(from);
        coins.push((coin.value, from, Some(signed)));
        coins.push((coin.value.saturating_sub(h.price), signed, until));
        coins.push((h.reserve, signed, h.reserve_until));
        if let Some(end) = until {
            coins.push((h.funded, end, h.funded_until));
        }
    }
    instants
        .into_iter()
        .map(|at| {
            let mut hubs: BTreeMap<&str, Msat> = BTreeMap::new();
            for n in &journal.notes {
                let held = n.added_at <= at
                    && n.spent_at.is_none_or(|s| s > at)
                    && n.gone_at.is_none_or(|g| g > at)
                    && (n.claimed_by.and_then(|id| paid_back.get(&id))).is_none_or(|p| *p > at);
                if held {
                    *hubs.entry(&n.hub).or_default() += n.amount;
                }
            }
            let bitcoin: u64 = coins
                .iter()
                .filter(|(_, from, until)| *from <= at && until.is_none_or(|u| u > at))
                .map(|(value, ..)| value)
                .sum();
            BalancePoint {
                at,
                licash_msat: hubs.values().copied().sum::<Msat>().msat(),
                bitcoin_msat: onchain_msat(bitcoin),
                hubs: hubs
                    .into_iter()
                    .map(|(hub, amount)| HubAmount {
                        hub: hub.to_owned(),
                        amount_msat: amount.msat(),
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The coins paid to the wallet on Bitcoin, spent or not, but its own
/// change and what its payouts and contracts paid back to it.
fn coin_events(
    records: &Records,
    fundings: Vec<Txid>,
    time_of: &dyn Fn(u32) -> Option<i64>,
) -> Vec<StatEvent> {
    let mut own: HashSet<Txid> = records.payouts.values().filter_map(|p| p.claim).collect();
    own.extend(fundings);
    let mut events = Vec::new();
    for coin in &records.journal.coins {
        if coin.change || own.contains(&coin.txid) {
            continue;
        }
        events.push(StatEvent {
            id: coin.txid.to_string(),
            flow: Flow::Received,
            way: Way::Bitcoin,
            state: State::Done,
            at: time_of(coin.height),
            took: None,
            amount_msat: onchain_msat(coin.value),
            fee_msat: 0,
            hub_fee_msat: None,
            provider_fee_msat: None,
            network_fee_msat: None,
        });
    }
    events
}

/// Statistics.
#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// Everything that happened, newest first as the history is.
    /// Blocks' times are asked of `chain` where not known yet.
    pub fn stats(&self, chain: Arc<dyn ChainSource>) -> Result<Stats, LicashError> {
        let _timed = crate::log::timed("stats");
        let (contracts, fundings) = super::contracts::stats_of_contracts(&self.wallet, self.tip())?;
        let history = self.history()?;
        let time_of = |height| self.block_time(chain.as_ref(), height);
        let parts = StatsParts {
            history,
            contracts,
            fundings,
            time_of: &time_of,
        };
        stats(&self.wallet, parts)
    }

    /// What the wallet held at each of `instants` (seconds since 1970),
    /// replayed from when its notes came and were spent and its coins were
    /// found and spent. A note counts from its arrival until what spent
    /// it ended; a coin from the time of its block until the block that
    /// spent it. A moment between a coin's spend and the notes it made is
    /// in neither: about, not exact.
    pub fn balance_over(
        &self,
        instants: Vec<i64>,
        chain: Arc<dyn ChainSource>,
    ) -> Result<Vec<BalancePoint>, LicashError> {
        let time_of = |height| self.block_time(chain.as_ref(), height);
        let held = self.held_in_contracts(&time_of)?;
        balance_over(&self.wallet, instants, &held, &time_of)
    }
}

#[cfg(feature = "native")]
impl Wallet {
    /// The time of the block at `height`, as known or as `chain` tells.
    fn block_time(&self, chain: &dyn ChainSource, height: u32) -> Option<i64> {
        let mut times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(time) = times.get(&height) {
            return Some(*time);
        }
        let time = chain.time(height).ok()?;
        times.insert(height, time);
        Some(time)
    }
}

/// Seconds from `began` to `ended`, of what is `state`: only if done.
fn took(state: State, began: i64, ended: Option<&i64>) -> Option<u64> {
    match (state, ended) {
        (State::Done, Some(end)) => Some(end.saturating_sub(began).max(0) as u64),
        _ => None,
    }
}

/// The event a history line is, if it is one: a coin on Bitcoin is not
/// (the journal has them all).
fn line_event(line: &Activity, records: &Records) -> Option<StatEvent> {
    let ended = records.journal.ended.get(&line.id);
    let settled = match (line.state, line.kind) {
        (State::Done, _) | (State::Failed, Kind::Lightning) => line.fee_msat,
        _ => 0,
    };
    let mut event = StatEvent {
        id: line.id.clone(),
        flow: Flow::Sent,
        way: Way::Licash,
        state: line.state,
        at: line.at,
        took: None,
        amount_msat: line.amount_msat,
        fee_msat: settled,
        hub_fee_msat: None,
        provider_fee_msat: None,
        network_fee_msat: None,
    };
    let driven = |event: &mut StatEvent| {
        if let Some(at) = line.at {
            event.took = took(line.state, at, ended);
        }
    };
    match line.kind {
        Kind::Onchain | Kind::Closed | Kind::SentOnchain => return None,
        // A bearer note made leaves the wallet as a payment does: what
        // comes back is a receipt. A dust donation leaves it whole, no fee.
        Kind::Sent | Kind::Bearer | Kind::DustDonation => {
            event.hub_fee_msat = Some(settled);
            driven(&mut event);
        }
        // An amount paid to itself costs only its fee, as a refresh does.
        Kind::Refreshed | Kind::SentToSelf => {
            event.flow = Flow::Refreshed;
            event.hub_fee_msat = Some(settled);
            driven(&mut event);
        }
        Kind::HubBackup => {
            event.flow = Flow::HubBackup;
            event.hub_fee_msat = Some(settled);
            driven(&mut event);
        }
        // Her own coin's, back as notes: no payment.
        Kind::Funded => return None,
        Kind::Received if records.own.contains(&line.id) => return None,
        // What reached the balance, as every receipt's amount: a bearer
        // note's line says its amount, and its fee what taking it cost.
        Kind::Received => {
            event.flow = Flow::Received;
            event.amount_msat = line.amount_msat.saturating_sub(settled);
        }
        Kind::Invoice => {
            event.flow = Flow::Received;
            event.way = Way::Lightning;
        }
        Kind::Lightning => {
            event.way = Way::Lightning;
            driven(&mut event);
            let lock = records.locks.get(&line.id);
            match lock.and_then(|l| l.via.as_ref().map(|_| l.fee.msat())) {
                // Through a provider: the hub's fee on the lock, and the
                // provider's the rest.
                Some(hub) => {
                    let hub = hub.min(settled);
                    event.hub_fee_msat = Some(hub);
                    event.provider_fee_msat = Some(settled - hub);
                }
                // Its provider unknown: all of it is counted as the hub's.
                None => event.hub_fee_msat = Some(settled),
            }
            if matches!(lock.map(|l| &l.state), Some(LockState::Refunded)) {
                event.took = None;
            }
        }
        Kind::Payout => {
            event.way = Way::Bitcoin;
            driven(&mut event);
            if let Some(p) = records.payouts.get(&line.id) {
                if line.state == State::Done {
                    let hub = lock_fee(records, p.lock.as_ref());
                    event.hub_fee_msat = Some(hub);
                    event.provider_fee_msat = Some(p.fee.msat());
                    event.network_fee_msat = p.settlement.map(|s| onchain_msat(s.fee));
                }
            }
        }
        Kind::Swap => {
            event.flow = Flow::Moved;
            driven(&mut event);
            if let Some(s) = records.swaps.get(&line.id) {
                if line.state == State::Done {
                    event.hub_fee_msat = Some(lock_fee(records, s.lock.as_ref()));
                    event.provider_fee_msat = Some(s.fee.msat());
                }
            }
        }
        Kind::Moved => {
            // Paid from a coin of the wallet's own, it is the coin turned
            // into notes (the coin is what came); otherwise, what came.
            let own = records
                .deposits
                .get(&line.id)
                .and_then(|d| d.funding)
                .is_some_and(|(paid, _)| records.spends.contains(&paid.txid));
            event.flow = if own { Flow::Moved } else { Flow::Received };
            event.way = Way::Bitcoin;
            event.hub_fee_msat = Some(settled);
        }
        Kind::Contract => {
            event.flow = Flow::Protection;
            event.way = Way::Bitcoin;
            // What it cost is its price less her reserve, which comes back
            // (all of the price where the reserve is not known).
            let (cap, cost) = records.contracts.get(&line.id).copied()?;
            event.amount_msat = onchain_msat(cap);
            event.fee_msat = match line.state {
                State::Done => onchain_msat(cost),
                _ => 0,
            };
        }
    }
    Some(event)
}

/// What the hub's lock fee of the operation with lock `id` was, in msat,
/// if known.
fn lock_fee(records: &Records, id: Option<&String>) -> u64 {
    id.and_then(|id| records.locks.get(id))
        .map_or(0, |l| l.fee.msat())
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;
    use crate::{Contract, ContractState};

    fn line(
        id: &str,
        kind: Kind,
        state: State,
        amount_msat: u64,
        fee_msat: u64,
        at: i64,
    ) -> Activity {
        Activity {
            id: id.into(),
            kind,
            state,
            amount_msat,
            fee_msat,
            detail: "http://hub".into(),
            at: Some(at),
            memo: None,
            from: None,
            code: None,
            to: None,
        }
    }

    fn contract(id: &str, funded: u64, created_at: i64) -> Contract {
        Contract {
            id: id.into(),
            hub: "http://hub/".into(),
            state: ContractState::Protecting,
            mock: false,
            cap: 1_000,
            covers_msat: 0,
            price: 50,
            reserve: None,
            funded,
            funded_received: true,
            paid_from: 0,
            protects_until: 0,
            renew_by: 0,
            closes_at: 0,
            funding: None,
            created_at,
            step: None,
            transfer: None,
            seconds_left: 0,
            overdue: false,
            progress: 0,
        }
    }

    fn records() -> Records {
        Records {
            journal: Journal::default(),
            locks: HashMap::new(),
            payouts: HashMap::new(),
            swaps: HashMap::new(),
            deposits: HashMap::new(),
            spends: HashSet::new(),
            contracts: HashMap::new(),
            own: HashSet::new(),
        }
    }

    #[test]
    fn a_contracts_funded_notes_are_the_earliest_receipt_of_their_amount_after_it_began() {
        let history = vec![
            // In msat, of contracts funding whole sat.
            line("late", Kind::Received, State::Done, 700_000, 0, 300),
            line("early", Kind::Received, State::Done, 700_000, 0, 200),
            line("before", Kind::Received, State::Done, 700_000, 0, 50),
            line("other", Kind::Received, State::Done, 701_000, 0, 150),
            line("a_msat_off", Kind::Received, State::Done, 700_001, 0, 140),
            line("sent", Kind::Sent, State::Done, 700_000, 1, 160),
        ];
        let funded = |c: &[Contract]| {
            let received: Vec<_> = c.iter().filter(|c| c.funded_received).cloned().collect();
            received
                .into_iter()
                .map(|c| (c.hub, c.funded, c.created_at))
                .collect::<Vec<_>>()
        };
        let of = |c: &[Contract]| {
            let funded = funded(c);
            issued_receipts(
                &history,
                funded.iter().map(|(h, f, at)| (h.as_str(), *f, *at)),
            )
        };
        let one = [contract("a", 700, 100)];
        let taken = of(&one);
        assert_eq!(taken, HashSet::from(["early".to_owned()]));
        // Two contracts of one amount take two, none twice; one with none
        // funded, or not yet received, takes none.
        let mut unreceived = contract("c", 700, 100);
        unreceived.funded_received = false;
        let many = [contract("a", 700, 100), contract("b", 700, 100)];
        let taken = of(&many);
        assert_eq!(
            taken,
            HashSet::from(["early".to_owned(), "late".to_owned()])
        );
        let none = [unreceived, contract("d", 0, 100)];
        assert!(of(&none).is_empty());
    }

    #[test]
    fn only_a_settled_fee_is_a_cost() {
        let records = records();
        let at =
            |kind, state, fee| line_event(&line("x", kind, state, 100, fee, 10), &records).unwrap();
        assert_eq!(at(Kind::Sent, State::Done, 3).fee_msat, 3);
        assert_eq!(at(Kind::Sent, State::Done, 3).hub_fee_msat, Some(3));
        // Never paid, or not yet.
        assert_eq!(at(Kind::Sent, State::Failed, 3).fee_msat, 0);
        assert_eq!(at(Kind::Sent, State::Pending, 3).fee_msat, 0);
        assert_eq!(at(Kind::Moved, State::Failed, 100).fee_msat, 0);
        // A refunded Lightning payment kept the cost of its refund.
        assert_eq!(at(Kind::Lightning, State::Failed, 1).fee_msat, 1);
        assert_eq!(at(Kind::Lightning, State::Pending, 2).fee_msat, 0);
        // What is paid to the wallet costs it nothing here.
        assert_eq!(at(Kind::Received, State::Done, 0).fee_msat, 0);
        // A coin is the journal's, not the history's.
        assert!(line_event(&line("c", Kind::Onchain, State::Done, 5, 0, 1), &records).is_none());
    }

    #[test]
    fn a_dust_donation_is_money_sent_whole_with_no_fee() {
        let records = records();
        let event = line_event(
            &line("d", Kind::DustDonation, State::Done, 800, 0, 10),
            &records,
        )
        .unwrap();
        assert_eq!(event.flow, Flow::Sent);
        assert_eq!(event.amount_msat, 800);
        assert_eq!((event.fee_msat, event.hub_fee_msat), (0, Some(0)));
    }

    #[test]
    fn a_hub_backup_is_a_cost_of_its_own_that_the_hub_took() {
        let records = records();
        let at =
            |state| line_event(&line("b", Kind::HubBackup, state, 0, 3_100, 10), &records).unwrap();
        let done = at(State::Done);
        assert_eq!(done.flow, Flow::HubBackup);
        assert_eq!((done.fee_msat, done.hub_fee_msat), (3_100, Some(3_100)));
        assert_eq!(at(State::Pending).fee_msat, 0);
        assert_eq!(at(State::Failed).fee_msat, 0);
    }

    #[test]
    fn an_operation_took_from_its_start_to_its_end_once_done_and_only_then() {
        let mut records = records();
        records.journal.ended.insert("x".into(), 25);
        let of = |state| {
            line_event(&line("x", Kind::Sent, state, 100, 1, 10), &records)
                .unwrap()
                .took
        };
        assert_eq!(of(State::Done), Some(15));
        assert_eq!(of(State::Failed), None);
        assert_eq!(of(State::Pending), None);
        // What waits for another is not timed.
        records.journal.ended.insert("r".into(), 99);
        let got = line_event(&line("r", Kind::Invoice, State::Done, 1, 0, 10), &records);
        assert_eq!(got.unwrap().took, None);
    }

    #[test]
    fn a_swaps_notes_and_a_contracts_funded_notes_are_not_payments_received() {
        let mut records = records();
        records.own.insert("theirs".into());
        let got = line_event(
            &line("theirs", Kind::Received, State::Done, 300, 0, 1),
            &records,
        );
        assert!(got.is_none());
        let got = line_event(
            &line("real", Kind::Received, State::Done, 300, 0, 1),
            &records,
        );
        assert_eq!(got.unwrap().flow, Flow::Received);
    }

    #[test]
    fn a_contracts_fee_is_what_it_cost_not_its_price() {
        let mut records = records();
        // Her coin of 100,000 sat paid a price of 35,489, 25,000 of it her
        // reserve: the caller says the cost, 10,489.
        records.contracts.insert("c".into(), (1_000, 10_489));
        let at = |state| {
            let line = line("c", Kind::Contract, state, 10_489_000, 0, 1);
            line_event(&line, &records).unwrap()
        };
        assert_eq!(at(State::Done).fee_msat, 10_489_000);
        assert_eq!(at(State::Done).flow, Flow::Protection);
        assert_eq!(at(State::Pending).fee_msat, 0);
    }

    /// The deposit of 100,000 sat, a contract of price 35,489 and reserve
    /// 25,000 paid from it, her part (64,511) issued as notes later: the
    /// balance falls by the cost once, never dips while it opens, and ends
    /// where Home's total does.
    #[test]
    fn the_balance_replayed_keeps_a_contracts_reserve_and_funded_part_counted() {
        use bitcoin::hashes::Hash as _;
        use licash_wallet::{CoinSpan, NoteSpan};
        let (deposit, funding) = (
            Txid::from_byte_array([1; 32]),
            Txid::from_byte_array([2; 32]),
        );
        let journal = Journal {
            coins: vec![CoinSpan {
                txid: deposit,
                value: 100_000,
                height: 10,
                change: false,
                spent_by: Some(funding),
                spent_height: Some(11),
            }],
            notes: vec![NoteSpan {
                hub: "http://hub".into(),
                amount: Msat::from_msat(64_511_000),
                added_at: 500,
                spent_at: None,
                claimed_by: None,
                gone_at: None,
                known_to_hub: false,
            }],
            ..Journal::default()
        };
        let held = [Held {
            id: [7; 32],
            coin: (deposit, 100_000),
            price: 35_489,
            signed_at: 110,
            reserve: 25_000,
            reserve_until: None,
            funded: 64_511,
            funded_until: Some(500),
        }];
        let times = |height: u32| Some(i64::from(height) * 10);
        let at = |held: &[Held]| {
            let instants = vec![50, 105, 110, 300, 499, 500, 900];
            let points = replay(&journal, &HashMap::new(), held, instants, &times);
            points
                .iter()
                .map(|p| (p.licash_msat + p.bitcoin_msat) / 1_000)
                .collect::<Vec<_>>()
        };
        // In sat: nothing, the deposit; then the cost is gone, and the rest
        // stays.
        let total = 89_511;
        assert_eq!(at(&held), [0, 100_000, total, total, total, total, total]);
        // As it was: the reserve and her part missing until the notes.
        assert_eq!(at(&[])[2..5], [0, 0, 0]);
        assert_eq!(at(&[])[6], 64_511);
    }

    /// A contract's price leaves the replayed balance when its funding is
    /// signed, as Home's total drops it, and not when the funding is in a
    /// block: a coin of 100,000 sat, a price of 35,489 (reserve 25,000, fee
    /// 10,489), signed at 105 while the funding is mined at 110, her part
    /// 54,511 issued as notes at 500, her change of 10,000 found at 110. Her
    /// balance is 100,000 until 105, then 89,511 throughout.
    #[test]
    fn the_balance_replayed_drops_a_contracts_price_from_its_signing_not_its_block() {
        use bitcoin::hashes::Hash as _;
        use licash_wallet::{CoinSpan, NoteSpan};
        let (deposit, funding, change) = (
            Txid::from_byte_array([1; 32]),
            Txid::from_byte_array([2; 32]),
            Txid::from_byte_array([3; 32]),
        );
        let coin = |txid, value, height, spent_by, spent_height| CoinSpan {
            txid,
            value,
            height,
            change: false,
            spent_by,
            spent_height,
        };
        let journal = Journal {
            coins: vec![
                coin(deposit, 100_000, 10, Some(funding), Some(11)),
                coin(change, 10_000, 11, None, None),
            ],
            notes: vec![NoteSpan {
                hub: "http://hub".into(),
                amount: Msat::from_msat(54_511_000),
                added_at: 500,
                spent_at: None,
                claimed_by: None,
                gone_at: None,
                known_to_hub: false,
            }],
            ..Journal::default()
        };
        let held = |signed_at| {
            [Held {
                id: [7; 32],
                coin: (deposit, 100_000),
                price: 35_489,
                signed_at,
                reserve: 25_000,
                reserve_until: None,
                funded: 54_511,
                funded_until: Some(500),
            }]
        };
        let times = |height: u32| Some(i64::from(height) * 10);
        let instants = vec![50, 104, 105, 109, 110, 300, 499, 500, 900];
        let totals = |held: &[Held]| -> Vec<u64> {
            let points = replay(&journal, &HashMap::new(), held, instants.clone(), &times);
            let sat = |p: &BalancePoint| (p.licash_msat + p.bitcoin_msat) / 1_000;
            points.iter().map(sat).collect()
        };
        let total = 89_511;
        let signed = [0, 100_000, total, total, total, total, total, total, total];
        assert_eq!(totals(&held(105)), signed);
        // Signed with its block, or after it: the price is gone with the block.
        let late = [
            0, 100_000, 100_000, 100_000, total, total, total, total, total,
        ];
        assert_eq!(totals(&held(110)), late);
        assert_eq!(totals(&held(500)), late);
        // Before the coin was even in a block: not before the coin.
        assert_eq!(totals(&held(0))[..3], [0, total, total]);
    }

    /// A coin of 200,000 sat funds a contract that lends nothing (reserve
    /// 25,000, her part 165,000 issued as notes, a price of 10,000), then a
    /// fold closes it: the hub retires her notes through the contract's
    /// recovery, which records no time for them, and a coin of 190,000
    /// comes back. The balance is 190,000 from the funding to the end and
    /// never more: the claimed notes are not held again after the fold.
    #[test]
    fn a_folded_contracts_claimed_notes_are_not_counted_after_it_paid_her_back() {
        use bitcoin::hashes::Hash as _;
        use licash_wallet::{CoinSpan, NoteSpan};
        let (deposit, funding, back) = (
            Txid::from_byte_array([1; 32]),
            Txid::from_byte_array([2; 32]),
            Txid::from_byte_array([3; 32]),
        );
        let id = [7; 32];
        let coin = |txid, value, height, spent_by, spent_height| CoinSpan {
            txid,
            value,
            height,
            change: false,
            spent_by,
            spent_height,
        };
        let journal = Journal {
            coins: vec![
                coin(deposit, 200_000, 10, Some(funding), Some(11)),
                coin(back, 190_000, 90, None, None),
            ],
            notes: vec![NoteSpan {
                hub: "http://hub".into(),
                amount: Msat::from_msat(165_000_000),
                added_at: 500,
                spent_at: None,
                claimed_by: Some(id),
                gone_at: None,
                known_to_hub: false,
            }],
            ..Journal::default()
        };
        let held = [Held {
            id,
            coin: (deposit, 200_000),
            price: 35_000,
            signed_at: 110,
            reserve: 25_000,
            reserve_until: Some(900),
            funded: 165_000,
            funded_until: Some(500),
        }];
        let times = |height: u32| Some(i64::from(height) * 10);
        let instants = vec![50, 105, 110, 499, 500, 899, 900, 5_000];
        let points = replay(&journal, &HashMap::new(), &held, instants, &times);
        let totals: Vec<u64> = (points.iter())
            .map(|p| (p.licash_msat + p.bitcoin_msat) / 1_000)
            .collect();
        let total = 190_000;
        assert_eq!(
            totals,
            [0, 200_000, total, total, total, total, total, total]
        );
        // Not paid back yet: her notes are still the contract's claim.
        let open = [Held {
            reserve_until: None,
            ..held[0].clone()
        }];
        let points = replay(&journal, &HashMap::new(), &open, vec![5_000], &times);
        assert_eq!(points[0].licash_msat / 1_000, 165_000);
    }
}
