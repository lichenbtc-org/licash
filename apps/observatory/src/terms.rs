//! A service's terms as its info says them, read part by part: the
//! services watched run versions older and newer than this one, and a part
//! this version cannot read is shown as unknown rather than failing the
//! rest, or the service's health.

use licash_api::{swaps, Deposits, Fee, Fees, Lightning};
use licash_wallet::Msat;

use crate::format::{json_sat, json_sat_pairs};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

/// What a hub's info says, as far as it is read.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HubTerms {
    /// Its address, as its info writes it: how providers name it.
    pub address: Option<Value>,
    pub fees: Option<Fees>,
    pub lightning: Option<Lightning>,
    pub deposits: Option<Deposits>,
    pub protection: Option<Protection>,
    /// The height its chain is scanned to.
    pub height: Option<u32>,
}

/// The recovery contracts a hub opens, read from its info of any version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Protection {
    /// Under the mock authority: protects nothing.
    pub mock: bool,
    /// Its usual contract: what it protects, and what opening it costs.
    pub cap: Option<u64>,
    pub price: Option<u64>,
    /// If the holder may choose: the hub's fixed fee for an opening,
    /// interest by the year on the part the hub funds and on hers, in
    /// millionths, the holder's reserve, and the sizes offered.
    pub opening: Option<u64>,
    pub ppm_year: Option<u64>,
    pub ppm_year_funded: Option<u64>,
    pub reserve: Option<u64>,
    pub min_cap: Option<u64>,
    pub max_cap: Option<u64>,
    /// The blocks a contract may last, at least and at most, and those of
    /// its interest's year (Bitcoin's, if not said).
    pub min_blocks: Option<u64>,
    pub max_blocks: Option<u64>,
    pub year_blocks: Option<u64>,
    /// The most of one contract the hub lends now, in sat: the liquidity
    /// for openings. None from hubs before it said so.
    pub funds: Option<u64>,
    /// Whether it refuses new openings now.
    pub full: bool,
}

/// What a provider's info says, as far as it is read.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProviderTerms {
    pub fee: Option<Fee>,
    #[serde(serialize_with = "json_sat")]
    pub min: Option<Msat>,
    #[serde(serialize_with = "json_sat")]
    pub max: Option<Msat>,
    /// Each hub it swaps at, by its address, and what it can lock to a
    /// client there now.
    #[serde(serialize_with = "json_sat_pairs")]
    pub hubs: Vec<(Value, Msat)>,
    pub chain: Option<swaps::Chain>,
    pub lightning: Option<swaps::Lightning>,
    /// Its deposits on Bitcoin for notes at its hubs, if it takes them.
    pub deposits: Option<swaps::Deposits>,
    /// What it takes over Lightning for notes at its hubs, if it does.
    pub receive: Option<swaps::Receives>,
    /// The donations it takes over Lightning for wallets offline.
    pub donations: Option<swaps::Donations>,
}

/// The most bytes of a sample ([`sample`]): a provider listing ever more
/// hubs gives none past it.
pub const MAX_SAMPLE: usize = 8 * 1024;

/// The chars of an address kept in a sample, which tell one hub from
/// another as well as all of it.
const ADDRESS_KEPT: usize = 32;

/// What an address is known by when compared: its first chars, so that an
/// address in full and one in a sample match.
pub fn address_key(address: &Value) -> String {
    let full = match address {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    full.chars().take(ADDRESS_KEPT).collect()
}

/// The parts of a hub's info never read for its terms, large or changing
/// each block: left out of its samples.
const HUB_UNSAMPLED: [&str; 7] = [
    "keysets", "locks", "proof", "tweaks", "urls", "relays", "nostr",
];

/// An info (normalized JSON, of a hub if `hub`) as kept for its history:
/// whole, in the service's own format, so that a later observatory reads
/// it as it reads infos, part by part ([`hub`], [`provider`]); but for
/// what a hub says that is large, or changes each block, and is never
/// priced, and addresses, shortened to what tells them apart
/// ([`address_key`]). None if not JSON, or past [`MAX_SAMPLE`].
pub fn sample(info: &str, hub: bool) -> Option<String> {
    let mut info: Value = serde_json::from_str(info).ok()?;
    let fields = info.as_object_mut()?;
    let short = |a: &mut Value| *a = Value::String(address_key(a));
    if hub {
        for key in HUB_UNSAMPLED {
            fields.remove(key);
        }
    } else {
        fields.remove("nostr");
        // Those of its Lightning notes stay whole: read as addresses, a
        // part shortened would not be.
        let hubs = fields.get_mut("hubs").and_then(Value::as_array_mut);
        for hub in hubs.into_iter().flatten() {
            hub.get_mut("address").map(short);
        }
    }
    fields.get_mut("address").map(short);
    let json = info.to_string();
    (json.len() <= MAX_SAMPLE).then_some(json)
}

fn part<T: DeserializeOwned>(info: &Value, key: &str) -> Option<T> {
    serde_json::from_value(info.get(key)?.clone()).ok()
}

fn number(value: &Value, key: &str) -> Option<u64> {
    value.get(key)?.as_u64()
}

/// An amount of notes, as `{key}_msat`: a provider counting them in whole
/// sat, before millisatoshis, says none.
fn msat(value: &Value, key: &str) -> Option<Msat> {
    number(value, &format!("{key}_msat")).map(Msat::from_msat)
}

pub fn hub(json: &str) -> Option<HubTerms> {
    let info: Value = serde_json::from_str(json).ok()?;
    Some(HubTerms {
        address: info.get("address").cloned(),
        fees: part(&info, "fees"),
        lightning: part(&info, "lightning"),
        deposits: part(&info, "deposits"),
        protection: info
            .get("contracts")
            .filter(|c| c.is_object())
            .map(protection),
        height: info
            .get("locks")
            .and_then(|l| number(l, "height"))
            .and_then(|h| u32::try_from(h).ok()),
    })
}

fn protection(contracts: &Value) -> Protection {
    let range = contracts.get("range").filter(|r| r.is_object());
    let of_range = |key| range.and_then(|r| number(r, key));
    Protection {
        mock: contracts
            .get("mock")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        cap: number(contracts, "cap"),
        price: number(contracts, "price"),
        // Hubs before the reserve called their fee `base`.
        opening: of_range("fee").or_else(|| of_range("base")),
        ppm_year: of_range("ppm_year"),
        ppm_year_funded: of_range("ppm_year_funded"),
        reserve: of_range("reserve"),
        min_cap: of_range("min_cap"),
        max_cap: of_range("max_cap"),
        min_blocks: of_range("min_blocks"),
        max_blocks: of_range("max_blocks"),
        year_blocks: of_range("year_blocks"),
        funds: number(contracts, "funds"),
        full: contracts
            .get("full")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

pub fn provider(json: &str) -> Option<ProviderTerms> {
    let info: Value = serde_json::from_str(json).ok()?;
    let hubs = info
        .get("hubs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|h| Some((h.get("address")?.clone(), msat(h, "max")?)))
        .collect();
    Some(ProviderTerms {
        fee: part(&info, "fee"),
        min: msat(&info, "min"),
        max: msat(&info, "max"),
        hubs,
        chain: part(&info, "chain"),
        lightning: part(&info, "lightning"),
        deposits: part(&info, "deposits"),
        receive: part(&info, "receive"),
        donations: part(&info, "donations"),
    })
}

/// The Nostr key an info names, if it is an info of a hub (`hub`) or of a
/// provider at all: `Err` if it is not.
pub fn nostr(json: &Value, hub: bool) -> Result<Option<String>, String> {
    let shaped = if hub {
        json.get("keysets").is_some_and(Value::is_array) && json.get("fees").is_some()
    } else {
        json.get("hubs").is_some_and(Value::is_array) && json.get("fee").is_some()
    };
    if !shaped {
        let what = if hub { "a hub's" } else { "a swap provider's" };
        return Err(format!("not {what} info"));
    }
    Ok(json.get("nostr").and_then(Value::as_str).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_hubs_protection_is_read() {
        // As the signet hub said it on 2026-11-21, before the reserve.
        let json = r#"{"keysets":[],"fees":{"spend":{"base":0,"ppm":10}},
            "contracts":{"cap":4096,"price":23000,"blocks":1000,"mock":false,
            "range":{"min_cap":4096,"max_cap":4096,"min_blocks":432,"max_blocks":52560,
            "per_coin":2,"base":23000,"ppm_year":10000}},
            "locks":{"height":331826},"lightning":{"bad":true}}"#;
        let terms = hub(json).unwrap();
        let protection = terms.protection.unwrap();
        assert_eq!(protection.opening, Some(23_000));
        assert_eq!(protection.ppm_year, Some(10_000));
        assert_eq!(protection.reserve, None);
        // Its fees in whole sat, before millisatoshis: not read.
        assert!(terms.fees.is_none());
        assert_eq!(terms.height, Some(331_826));
        assert!(terms.lightning.is_none(), "a part not read is unknown");
    }

    #[test]
    fn a_providers_deposits_are_read_if_it_takes_them() {
        let deposits = r#""deposits":{"fee":{"base_msat":0,"ppm":5000},"miner":500,
            "min":10000,"max":1000000,"depth":3,"window":12,"timeout":1008}"#;
        let json = format!(r#"{{"hubs":[{{"address":"ab","max_msat":5000000}}],{deposits}}}"#);
        let terms = provider(&json).unwrap();
        let taken = terms.deposits.unwrap();
        assert_eq!((taken.min, taken.miner, taken.depth), (10_000, 500, 3));
        assert_eq!(taken.pays(10_000), 10_550);
        assert_eq!(terms.hubs, [(Value::from("ab"), Msat::sats(5_000))]);
        assert!(provider(r#"{"hubs":[]}"#).unwrap().deposits.is_none());
    }

    /// Infos as Mutinynet's hub and provider said them on 2026-12-03.
    const HUB: &str = include_str!("../tests/fixtures/hub.json");
    const PROVIDER: &str = include_str!("../tests/fixtures/provider.json");

    #[test]
    fn a_sample_is_read_as_its_info_but_for_its_height_and_address() {
        let info = hub(HUB).unwrap();
        let sampled = sample(HUB, true).unwrap();
        assert!(sampled.len() < HUB.len() / 2, "{} bytes", sampled.len());
        let again = hub(&sampled).unwrap();
        assert_eq!(again.height, None, "it changes each block");
        assert_eq!(
            again.address.as_ref().map(address_key),
            info.address.as_ref().map(address_key)
        );
        assert_eq!(
            HubTerms {
                address: None,
                height: None,
                ..again
            },
            HubTerms {
                address: None,
                height: None,
                ..info.clone()
            }
        );
        assert!(info.protection.unwrap().funds.is_some());

        let info = provider(PROVIDER).unwrap();
        let sampled = sample(PROVIDER, false).unwrap();
        let again = provider(&sampled).unwrap();
        let keyed = |t: &ProviderTerms| {
            let hubs = t.hubs.iter().map(|(a, m)| (address_key(a), *m));
            hubs.collect::<Vec<_>>()
        };
        assert_eq!(keyed(&again), keyed(&info));
        assert_eq!(keyed(&info).len(), 2);
        assert!(info.receive.is_some() && info.donations.is_some());
        let unaddressed = |t: ProviderTerms| ProviderTerms {
            hubs: Vec::new(),
            ..t
        };
        assert_eq!(unaddressed(again), unaddressed(info));
        // Past its most, none.
        let large = format!(r#"{{"fee":{{}},"pad":"{}"}}"#, "x".repeat(MAX_SAMPLE));
        assert_eq!(sample(&large, false), None);
    }

    #[test]
    fn an_info_of_the_wrong_role_is_refused() {
        let hub: Value = serde_json::from_str(r#"{"keysets":[],"fees":{},"nostr":"ab"}"#).unwrap();
        assert_eq!(nostr(&hub, true), Ok(Some("ab".into())));
        assert!(nostr(&hub, false).is_err());
    }
}
