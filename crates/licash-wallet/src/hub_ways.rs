//! The ways in and out of a hub, as the swap providers advertise them, and
//! the order hubs found are shown in.
//!
//! A provider listing a hub at [`swaps::Info::hubs`] moves value into it
//! (from another of its hubs, from Bitcoin or from Lightning) up to what it
//! locks there now, and out of it (to another hub, to Bitcoin or to
//! Lightning) up to what it takes of the hub's notes now. [`hub_ways`]
//! counts those providers for one amount and finds the cheapest fee among
//! them, which is the providers' and the miners', not the hub's. What the
//! providers say is a hint, a minute old or more: the offer a swap binds is
//! the provider's at the time.
//!
//! [`rank_hubs`] orders hubs found by more than what each says of itself:
//! room for a contract, a way in and a way out, the cost of a round trip
//! and the providers that would move value out.

use std::cmp::Reverse;

use licash::{address::Address, amount::Msat};
use licash_api::{swaps, Info};
use serde::Serialize;

/// The amount ways are counted for when the caller names none: 100 000 sat.
pub const REFERENCE_AMOUNT: Msat = Msat::sats(100_000);

/// One way of moving value into or out of a hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Way {
    /// The providers offering it that take the amount asked: their least
    /// at most the amount, their limit at least it.
    pub providers: u32,
    /// The most any provider listing the hub moves this way now, whether it
    /// takes the amount or not: none if no provider offers it.
    #[serde(rename = "most_msat", skip_serializing_if = "Option::is_none")]
    pub most: Option<Msat>,
    /// The least a provider taking the amount charges for it, its own fee
    /// and the miners' where Bitcoin is involved: none if none takes it.
    #[serde(rename = "fee_msat", skip_serializing_if = "Option::is_none")]
    pub fee: Option<Msat>,
}

/// The ways of one direction, by the rail the value moves on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Rails {
    /// Between the hub and another hub, as a swap.
    pub licash: Way,
    /// Between the hub and Bitcoin: deposits in, payouts out.
    pub onchain: Way,
    /// Between the hub and Lightning: receipts in, invoices paid out.
    pub lightning: Way,
}

/// The ways in and out of one hub, for one amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HubWays {
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    /// All the ways in: the providers of any rail, the most of the rails,
    /// the cheapest of them.
    pub into: Way,
    /// All the ways out, likewise.
    pub out: Way,
    pub into_by: Rails,
    pub out_by: Rails,
}

/// What a provider offers on one rail: from `min` to `limit`, for `fee`.
#[derive(Clone, Copy)]
struct Offer {
    min: Msat,
    limit: Msat,
    fee: Msat,
}

impl Way {
    /// Counts `offer`, if it is one at all, and tells whether it takes
    /// `amount`.
    fn add(&mut self, offer: Offer, amount: Msat) -> bool {
        if offer.limit.is_zero() {
            return false;
        }
        self.most = Some(self.most.map_or(offer.limit, |m| m.max(offer.limit)));
        let takes = offer.min <= amount && amount <= offer.limit;
        if takes {
            self.providers += 1;
            self.fee = Some(self.fee.map_or(offer.fee, |f| f.min(offer.fee)));
        }
        takes
    }
}

/// One direction's ways, and the providers counted in its aggregate.
#[derive(Default)]
struct Direction {
    rails: Rails,
    all: Way,
}

impl Direction {
    /// Adds what one provider offers on each rail.
    fn provider(&mut self, amount: Msat, offers: [Option<Offer>; 3]) {
        let ways = [
            &mut self.rails.licash,
            &mut self.rails.onchain,
            &mut self.rails.lightning,
        ];
        let counted = self.all.providers;
        let mut takes = false;
        for (way, offer) in ways.into_iter().zip(offers) {
            let Some(offer) = offer else { continue };
            takes |= way.add(offer, amount);
            self.all.add(offer, amount);
        }
        self.all.providers = counted + u32::from(takes);
    }
}

fn sat_limit(sat: u64) -> Msat {
    Msat::from_sat(sat).unwrap_or(Msat::MAX)
}

/// The least of `limit` and `takes`, if the hub says what it takes.
fn bounded(limit: Msat, takes: Option<Msat>) -> Msat {
    takes.map_or(limit, |t| limit.min(t))
}

/// The ways in and out of the hub at `hub` for moving `amount`, as
/// `providers` advertise them. A provider not listing the hub counts for
/// nothing.
pub fn hub_ways(hub: &Address, providers: &[swaps::Info], amount: Msat) -> HubWays {
    let mut into = Direction::default();
    let mut out = Direction::default();
    let sat = amount.sat_ceil();
    for info in providers {
        let Some(here) = info.hub(hub) else { continue };
        let others = info.hubs.iter().filter(|h| h.address != *hub);
        let has_other = others.clone().next().is_some();
        let best_other = others.map(|h| h.max).max().unwrap_or(Msat::ZERO);

        let swap_fee = info.fee.due(amount);
        let swap = |limit: Msat| Offer {
            min: info.min,
            limit: limit.min(info.max),
            fee: swap_fee,
        };

        let into_licash = has_other.then(|| swap(here.max));
        let into_onchain = info.deposits.as_ref().map(|d| Offer {
            min: sat_limit(d.min),
            limit: sat_limit(d.max).min(here.max),
            fee: sat_limit(d.pays(sat)).saturating_sub(sat_limit(sat)),
        });
        let into_lightning = info.receive.as_ref().map(|r| Offer {
            min: r.min,
            limit: r.max.min(here.max),
            fee: r.fee.due(amount),
        });
        into.provider(amount, [into_licash, into_onchain, into_lightning]);

        let out_licash = (!best_other.is_zero()).then(|| swap(bounded(best_other, here.takes)));
        let out_onchain = info.chain.as_ref().map(|c| Offer {
            min: sat_limit(c.min),
            limit: bounded(sat_limit(c.max), here.takes),
            fee: c.pays(sat).saturating_sub(sat_limit(sat)),
        });
        let out_lightning = info.lightning.as_ref().map(|l| Offer {
            min: Msat::ZERO,
            limit: bounded(l.max, here.takes),
            fee: l.fee.due(amount),
        });
        out.provider(amount, [out_licash, out_onchain, out_lightning]);
    }
    HubWays {
        amount,
        into: into.all,
        out: out.all,
        into_by: into.rails,
        out_by: out.rails,
    }
}

/// The order to show `hubs` found in, as the indices into the slice, best
/// first, for moving `amount`. Each hub comes with its ways, if the
/// providers could be asked: pass none for all of them when they could not,
/// and the order goes by what each hub says alone. In turn, first come the
/// hubs:
///
/// 1. with room for a contract,
/// 2. with a way in and a way out taking the amount (if the ways are known),
/// 3. of the least cost of a round trip, the hub's opening fee and fee on
///    the amount and the cheapest way in and out, costs within a thousandth
///    of the amount counting alike,
/// 4. with more providers moving value out, then the larger move out, then
///    the more funds for contracts,
///
/// and, all else alike, in the order given.
pub fn rank_hubs(hubs: &[(&Info, Option<&HubWays>)], amount: Msat) -> Vec<usize> {
    let step = (amount.msat() / 1000).max(1);
    let key = |&(info, ways): &(&Info, Option<&HubWays>)| {
        let room = info
            .contracts
            .is_some_and(|c| c.room() == licash_api::Room::Open);
        let both = ways.is_none_or(|w| w.into.providers > 0 && w.out.providers > 0);
        let opening = info
            .contracts
            .map_or(Msat::ZERO, |c| Msat::sats(c.range.fee));
        let cost = opening
            .saturating_add(info.fees.spending().due(amount, 1))
            .saturating_add(ways.and_then(|w| w.into.fee).unwrap_or(Msat::ZERO))
            .saturating_add(ways.and_then(|w| w.out.fee).unwrap_or(Msat::ZERO));
        (
            !room,
            !both,
            cost.msat() / step,
            Reverse(ways.map_or(0, |w| w.out.providers)),
            Reverse(ways.and_then(|w| w.out.most)),
            Reverse(info.contracts.and_then(|c| c.funds)),
        )
    };
    let mut order: Vec<usize> = (0..hubs.len()).collect();
    order.sort_by_cached_key(|&i| key(&hubs[i]));
    order
}

#[cfg(test)]
mod tests {
    use licash::address::OwnerKeys;
    use licash_api::{ContractRange, Contracts, Fee, Fees};

    use super::*;

    fn address(n: u8) -> Address {
        OwnerKeys::from_seed(&[n; 32]).unwrap().address()
    }

    fn sats(n: u64) -> Msat {
        Msat::sats(n)
    }

    fn listed(n: u8, max: u64, takes: Option<u64>) -> swaps::Hub {
        swaps::Hub {
            address: address(n),
            max: sats(max),
            margin: None,
            takes: takes.map(sats),
            pinned: None,
        }
    }

    fn provider(hubs: Vec<swaps::Hub>) -> swaps::Info {
        swaps::Info {
            address: address(200),
            fee: Fee::default(),
            min: sats(1_000),
            max: sats(100_000),
            margin: 12,
            hubs,
            nostr: None,
            chain: None,
            lightning: None,
            donations: None,
            receive: None,
            deposits: None,
            features: Vec::new(),
        }
    }

    fn chain(max: u64) -> swaps::Chain {
        swaps::Chain {
            fee: Fee::default(),
            miner: 0,
            rate: 1000,
            min: 1_000,
            max,
            margin: 6,
        }
    }

    fn lightning(max: u64) -> swaps::Lightning {
        serde_json::from_value(serde_json::json!({
            "node": "02",
            "fee": {"base_msat": 0, "ppm": 0},
            "max_msat": sats(max).msat(),
            "slack": 20,
        }))
        .unwrap()
    }

    fn receives(max: u64) -> swaps::Receives {
        swaps::Receives {
            fee: Fee::default(),
            min: sats(1_000),
            max: sats(max),
        }
    }

    fn deposits(max: u64) -> swaps::Deposits {
        swaps::Deposits {
            fee: Fee::default(),
            miner: 0,
            min: 1_000,
            max,
            depth: 1,
            window: 6,
            timeout: 144,
        }
    }

    fn full_provider(here_max: u64, takes: Option<u64>, other_max: u64) -> swaps::Info {
        let mut info = provider(vec![listed(1, here_max, takes), listed(2, other_max, None)]);
        info.chain = Some(chain(40_000));
        info.lightning = Some(lightning(20_000));
        info.receive = Some(receives(10_000));
        info.deposits = Some(deposits(60_000));
        info
    }

    #[test]
    fn rails_are_bounded_by_what_the_hub_locks_in_and_takes_out() {
        let ways = hub_ways(
            &address(1),
            &[full_provider(50_000, Some(30_000), 80_000)],
            sats(5_000),
        );
        assert_eq!(ways.into_by.licash.most, Some(sats(50_000)));
        assert_eq!(ways.into_by.onchain.most, Some(sats(50_000)));
        assert_eq!(ways.into_by.lightning.most, Some(sats(10_000)));
        assert_eq!(ways.out_by.licash.most, Some(sats(30_000)));
        assert_eq!(ways.out_by.onchain.most, Some(sats(30_000)));
        assert_eq!(ways.out_by.lightning.most, Some(sats(20_000)));
        assert_eq!(
            (ways.into.most, ways.out.most),
            (Some(sats(50_000)), Some(sats(30_000)))
        );
        assert_eq!((ways.into.providers, ways.out.providers), (1, 1));
    }

    #[test]
    fn unknown_takes_does_not_bound_out() {
        let ways = hub_ways(
            &address(1),
            &[full_provider(50_000, None, 80_000)],
            sats(5_000),
        );
        assert_eq!(ways.out_by.licash.most, Some(sats(80_000)));
        assert_eq!(ways.out_by.onchain.most, Some(sats(40_000)));
        assert_eq!(ways.out_by.lightning.most, Some(sats(20_000)));
        assert_eq!(ways.out.most, Some(sats(80_000)));
    }

    #[test]
    fn takes_of_zero_offers_no_way_out() {
        let ways = hub_ways(
            &address(1),
            &[full_provider(50_000, Some(0), 80_000)],
            sats(5_000),
        );
        assert_eq!(ways.out, Way::default());
        assert_eq!(ways.out_by, Rails::default());
        assert_eq!(ways.into.providers, 1);
    }

    #[test]
    fn zero_limits_are_not_offered() {
        let ways = hub_ways(&address(1), &[full_provider(0, None, 0)], sats(5_000));
        assert_eq!(ways.into, Way::default());
        assert_eq!(ways.out_by.licash, Way::default());
        assert_eq!(ways.out_by.onchain.most, Some(sats(40_000)));
        assert_eq!(ways.out.providers, 1);
    }

    #[test]
    fn a_provider_without_the_hub_counts_for_nothing() {
        let elsewhere = provider(vec![listed(2, 50_000, None), listed(3, 50_000, None)]);
        let ways = hub_ways(&address(1), &[elsewhere], sats(5_000));
        assert_eq!(ways.into, Way::default());
        assert_eq!(ways.out, Way::default());
    }

    #[test]
    fn a_provider_listing_only_the_hub_swaps_nowhere() {
        let alone = provider(vec![listed(1, 50_000, None)]);
        let ways = hub_ways(&address(1), &[alone], sats(5_000));
        assert_eq!(ways.into_by.licash, Way::default());
        assert_eq!(ways.out_by.licash, Way::default());
    }

    #[test]
    fn the_amount_must_be_within_a_providers_limits() {
        let one = full_provider(50_000, None, 80_000);
        let low = hub_ways(&address(1), std::slice::from_ref(&one), sats(500));
        assert_eq!(low.into_by.licash.providers, 0);
        assert_eq!(low.into_by.licash.most, Some(sats(50_000)));
        let high = hub_ways(&address(1), std::slice::from_ref(&one), sats(30_000));
        assert_eq!(high.into_by.lightning.providers, 0);
        assert_eq!(high.into_by.licash.providers, 1);
        assert_eq!((high.into.providers, high.out.providers), (1, 1));
        let past = hub_ways(&address(1), &[one], sats(60_000));
        assert_eq!((past.into.providers, past.out.providers), (0, 1));
        assert_eq!(past.into.fee, None);
    }

    #[test]
    fn aggregate_counts_each_provider_once_and_takes_the_cheapest() {
        let mut dear = full_provider(50_000, None, 80_000);
        dear.fee = Fee {
            base: sats(1),
            ppm: 1_000,
        };
        dear.deposits = None;
        dear.receive = None;
        let mut cheap = provider(vec![listed(1, 50_000, None), listed(2, 50_000, None)]);
        cheap.fee = Fee {
            base: Msat::ZERO,
            ppm: 500,
        };
        let ways = hub_ways(&address(1), &[dear, cheap], sats(10_000));
        assert_eq!(ways.into_by.licash.providers, 2);
        assert_eq!(ways.out_by.licash.providers, 2);
        assert_eq!(ways.into.providers, 2);
        assert_eq!(ways.out.providers, 2);
        assert_eq!(ways.into_by.licash.fee, Some(sats(5)));
        assert_eq!(ways.into.fee, Some(sats(5)));
        assert_eq!(ways.out_by.onchain.providers, 1);
        assert_eq!(ways.out.fee, Some(Msat::ZERO));
    }

    #[test]
    fn bitcoin_ways_charge_the_miners_too() {
        let mut info = provider(vec![listed(1, 50_000, None)]);
        info.chain = Some(swaps::Chain {
            fee: Fee {
                base: Msat::ZERO,
                ppm: 10_000,
            },
            miner: 300,
            ..chain(40_000)
        });
        info.deposits = Some(swaps::Deposits {
            fee: Fee {
                base: Msat::ZERO,
                ppm: 10_000,
            },
            miner: 200,
            ..deposits(40_000)
        });
        let ways = hub_ways(&address(1), &[info], sats(10_000));
        assert_eq!(ways.out_by.onchain.fee, Some(sats(400)));
        assert_eq!(ways.into_by.onchain.fee, Some(sats(300)));
    }

    #[test]
    fn ways_serialize_amounts_as_millisatoshis() {
        let ways = hub_ways(&address(1), &[], sats(5));
        let value = serde_json::to_value(ways).unwrap();
        assert_eq!(value["amount_msat"], 5_000);
        assert_eq!(value["into"]["providers"], 0);
        assert!(value["into"].get("most_msat").is_none());
    }

    fn contracts(fee: u64, funds: Option<u32>, full: bool) -> Contracts {
        Contracts {
            mock: false,
            range: ContractRange {
                min_cap: 1,
                max_cap: 1,
                min_blocks: 1,
                max_blocks: 1,
                per_coin: u32::MAX,
                reserve: 0,
                fee,
                ppm_year: 0,
                ppm_year_funded: 0,
                year_blocks: 52_560,
                own_setup_fee: None,
            },
            funds,
            full,
            windows: None,
        }
    }

    fn hub(n: u8, ppm: u64, contracts: Option<Contracts>) -> Info {
        let fees = Fees {
            spend: Fee {
                base: Msat::ZERO,
                ppm,
            },
            ..Fees::default()
        };
        let mut info = Info::new(&[], address(n), fees, None);
        info.contracts = contracts;
        info
    }

    fn way(providers: u32, most: u64, fee: u64) -> Way {
        Way {
            providers,
            most: Some(sats(most)),
            fee: Some(sats(fee)),
        }
    }

    fn ways(into: Way, out: Way) -> HubWays {
        HubWays {
            amount: REFERENCE_AMOUNT,
            into,
            out,
            into_by: Rails::default(),
            out_by: Rails::default(),
        }
    }

    fn rank(hubs: &[(&Info, Option<&HubWays>)]) -> Vec<usize> {
        rank_hubs(hubs, REFERENCE_AMOUNT)
    }

    #[test]
    fn room_for_a_contract_comes_first() {
        let open = hub(1, 0, Some(contracts(0, Some(5_000), false)));
        let none = hub(2, 0, None);
        let full = hub(3, 0, Some(contracts(0, Some(5_000), true)));
        let unfunded = hub(4, 0, Some(contracts(0, Some(100), false)));
        let unknown = hub(5, 0, Some(contracts(0, None, false)));
        let good = ways(way(3, 1, 0), way(3, 1, 0));
        let hubs = [
            (&none, Some(&good)),
            (&full, Some(&good)),
            (&unfunded, Some(&good)),
            (&open, None),
            (&unknown, None),
        ];
        assert_eq!(rank(&hubs), vec![3, 4, 1, 2, 0]);
    }

    #[test]
    fn a_way_in_and_out_comes_before_cost() {
        let cheap = hub(1, 0, None);
        let dear = hub(2, 5_000, None);
        let one_way = ways(way(1, 1, 0), Way::default());
        let both = ways(way(1, 1, 0), way(1, 1, 0));
        let hubs = [(&cheap, Some(&one_way)), (&dear, Some(&both))];
        assert_eq!(rank(&hubs), vec![1, 0]);
    }

    #[test]
    fn the_cheaper_round_trip_comes_first() {
        let free = hub(1, 0, None);
        let paying = hub(2, 2_000, None);
        let opening = hub(3, 0, Some(contracts(100, Some(5_000), false)));
        let same = ways(way(1, 1, 0), way(1, 1, 0));
        let hubs = [(&paying, Some(&same)), (&free, Some(&same))];
        assert_eq!(rank(&hubs), vec![1, 0]);
        let dear_in = ways(way(1, 1, 100), way(1, 1, 0));
        let hubs = [(&free, Some(&dear_in)), (&paying, Some(&same))];
        assert_eq!(rank(&hubs), vec![0, 1]);
        let hubs = [(&opening, Some(&same)), (&paying, Some(&same))];
        assert_eq!(rank(&hubs), vec![0, 1]);
    }

    #[test]
    fn costs_within_a_thousandth_of_the_amount_tie() {
        let a = hub(1, 0, None);
        let b = hub(2, 0, None);
        let near = ways(way(1, 1, 0), way(1, 1, 99));
        let level = ways(way(1, 1, 0), way(5, 9, 0));
        let hubs = [(&a, Some(&near)), (&b, Some(&level))];
        assert_eq!(rank(&hubs), vec![1, 0]);
        let past = ways(way(1, 1, 0), way(5, 9, 100));
        let hubs = [(&a, Some(&level)), (&b, Some(&past))];
        assert_eq!(rank(&hubs), vec![0, 1]);
        let hubs = [(&a, Some(&past)), (&b, Some(&level))];
        assert_eq!(rank(&hubs), vec![1, 0]);
    }

    #[test]
    fn tied_costs_go_by_providers_out_then_most_then_funds() {
        let a = hub(1, 0, Some(contracts(0, Some(1_000), false)));
        let b = hub(2, 0, Some(contracts(0, Some(2_000), false)));
        let c = hub(3, 0, Some(contracts(0, Some(3_000), false)));
        let few = ways(way(1, 1, 0), way(1, 99, 0));
        let many = ways(way(1, 1, 0), way(2, 1, 0));
        let hubs = [(&a, Some(&few)), (&b, Some(&many))];
        assert_eq!(rank(&hubs), vec![1, 0]);
        let more = ways(way(1, 1, 0), way(1, 100, 0));
        let hubs = [(&a, Some(&few)), (&b, Some(&more))];
        assert_eq!(rank(&hubs), vec![1, 0]);
        let hubs = [(&a, Some(&few)), (&b, Some(&few)), (&c, Some(&few))];
        assert_eq!(rank(&hubs), vec![2, 1, 0]);
    }

    #[test]
    fn unknown_ways_keep_the_order_of_room_and_cost() {
        let paying = hub(1, 3_000, Some(contracts(0, None, false)));
        let free = hub(2, 0, Some(contracts(0, None, false)));
        let none = hub(3, 0, None);
        let full = hub(4, 0, Some(contracts(0, None, true)));
        let hubs = [(&none, None), (&paying, None), (&full, None), (&free, None)];
        assert_eq!(rank(&hubs), vec![3, 1, 0, 2]);
    }

    #[test]
    fn equal_hubs_keep_their_order() {
        let hubs: Vec<Info> = (1..=5).map(|n| hub(n, 0, None)).collect();
        let same = ways(way(1, 1, 0), way(1, 1, 0));
        let given: Vec<_> = hubs.iter().map(|h| (h, Some(&same))).collect();
        assert_eq!(rank(&given), vec![0, 1, 2, 3, 4]);
        let unknown: Vec<_> = hubs.iter().map(|h| (h, None)).collect();
        assert_eq!(rank(&unknown), vec![0, 1, 2, 3, 4]);
        assert!(rank(&[]).is_empty());
    }
}
