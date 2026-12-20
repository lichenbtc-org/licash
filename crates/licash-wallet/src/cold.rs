//! Cold storage: notes withdrawn now and then to an external wallet, by its
//! extended public key, each time to an address of its own, never one used
//! before; and what that wallet holds, looked for in blocks.
//!
//! A `zpub` (`vpub` off mainnet) names native segwit addresses (P2WPKH); an
//! `xpub` (`tpub`) either those or taproot ones (P2TR, BIP86), as chosen.
//! Addresses are the key's `0/i` (its receiving chain), `i` from 0: the
//! first not paid out to nor holding a coin found, its next. Blocks from
//! the wallet's birthday are looked in for the addresses up to [`GAP`]
//! past the last used, so that coins paid there by other means count too.
//!
//! A withdrawal is due when the notes held exceed the rules' threshold: all
//! but what they keep, from the hub holding the most, the swap provider's
//! fees at most the rules' percent of it, and one at a time
//! ([`Wallet::cold_due`]). The apps pay it out ([`Wallet::payout`]).
//!
//! With [`ColdPrivacy`], the withdrawal is planned once the threshold is
//! exceeded: a wait and an amount are drawn at random within its limits,
//! kept for the address that is next ([`ColdPlan`]) until a payout to it
//! is recorded, and a plan drawn again if none is in force. The wait is
//! skipped, and all but what is kept withdrawn, once the notes no
//! recovery covers exceed its ceiling.

use std::{collections::HashMap, str::FromStr};

use bitcoin::hashes::Hash as _;
use bitcoin::{
    bip32::{ChildNumber, Xpub},
    key::{CompressedPublicKey, Secp256k1},
    Address, NetworkKind, OutPoint, ScriptBuf, Txid,
};
use licash::amount::Msat;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension};

use crate::{payouts::checked_block, sql, Blocks, Error, PayoutState, Transport, Wallet};

/// Addresses looked at past the last used.
pub const GAP: u32 = 20;
/// The last blocks looked in again each time, for a reorganization.
const AGAIN: u32 = 6;

const XPUB: [u8; 4] = [0x04, 0x88, 0xb2, 0x1e];
const TPUB: [u8; 4] = [0x04, 0x35, 0x87, 0xcf];
const ZPUB: [u8; 4] = [0x04, 0xb2, 0x47, 0x46];
const VPUB: [u8; 4] = [0x04, 0x5f, 0x1c, 0xf6];

/// The kind of address a cold wallet's key names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColdScript {
    /// Native segwit, P2WPKH.
    Wpkh,
    /// Taproot, P2TR with no script (BIP86).
    Tr,
}

impl ColdScript {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wpkh => "wpkh",
            Self::Tr => "tr",
        }
    }
}

impl FromStr for ColdScript {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Error> {
        match s {
            "wpkh" => Ok(Self::Wpkh),
            "tr" => Ok(Self::Tr),
            other => Err(Error::Invalid(format!(
                "a script of wpkh or tr, not {other}"
            ))),
        }
    }
}

/// The longest wait a [`ColdPrivacy`] may draw, in seconds.
const MAX_DELAY: u32 = 30 * 24 * 3_600;

/// How withdrawals are made less alike the payments that cause them: a
/// wait and an amount each drawn at random, never by the clock or the
/// balance alone. Either may be off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColdPrivacy {
    /// The seconds waited once the notes exceed the threshold, drawn
    /// uniformly between the two; none, no wait.
    pub delay: Option<(u32, u32)>,
    /// The satoshis withdrawn, drawn uniformly between the two, fees not
    /// counted; none, all but what is kept as without privacy. Replaces
    /// the rule of never less than the threshold over what is kept.
    pub amount: Option<(u64, u64)>,
    /// The satoshis held that no recovery covers beyond which the wait is
    /// skipped: too much at stake to hold.
    pub ceiling: u64,
}

impl ColdPrivacy {
    /// A privacy for `threshold`, `keep` and `max_fee_percent`, to start
    /// from: a wait of an hour to a day, and an amount of three quarters
    /// to 39/40 of the threshold over what is kept, less where its fees
    /// would not fit under it; none if that leaves no range, or if what is
    /// kept is more than half the threshold, where amounts that small would
    /// make many withdrawals, each paying fees. The ceiling is twice the
    /// threshold.
    pub fn suggested(threshold: u64, keep: u64, max_fee_percent: f64) -> Self {
        let gap = threshold.saturating_sub(keep);
        let rules = ColdRules {
            threshold,
            keep,
            max_fee_percent,
            privacy: None,
        };
        let low = (gap as u128 * 3 / 4) as u64;
        let high = ((gap as u128 * 39 / 40) as u64).min(rules.largest_within(gap));
        let wide = gap >= threshold / 2;
        Self {
            delay: Some((3_600, 86_400)),
            amount: (wide && low > 0 && low <= high).then_some((low, high)),
            ceiling: threshold.saturating_mul(2),
        }
    }

    fn check(&self, rules: &ColdRules) -> Result<(), Error> {
        let invalid = |why: &str| Err(Error::Invalid(why.into()));
        if self.delay.is_none() && self.amount.is_none() {
            return invalid("privacy needs a wait or an amount");
        }
        if let Some((min, max)) = self.delay {
            if min > max {
                return invalid("the shortest wait must not exceed the longest");
            }
            if max > MAX_DELAY {
                return invalid("a wait of 30 days at most");
            }
        }
        if let Some((low, high)) = self.amount {
            if low == 0 || low > high {
                return invalid("an amount range above 0, its low end at most its high");
            }
            let gap = rules.threshold.saturating_sub(rules.keep);
            if high.saturating_add(rules.fee_of(high)) > gap {
                return invalid("the highest amount and its fees must fit under the threshold over what is kept");
            }
        }
        if self.ceiling < rules.threshold {
            return invalid("a ceiling of at least the threshold");
        }
        Ok(())
    }
}

/// The plan stored in `c`: for which address, and the plan itself.
fn plan_stored(c: &rusqlite::Connection) -> Result<Option<(String, ColdPlan)>, Error> {
    Ok(
        c.query_row("SELECT address, due_at, amount FROM cold_plan", [], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ColdPlan {
                    due_at: r.get(1)?,
                    amount: r.get::<_, Option<i64>>(2)?.map(|a| a as u64),
                },
            ))
        })
        .optional()?,
    )
}

/// Whether `plan`, drawn for `address`, is in force at `now` under
/// `privacy`, `next` being the address the next withdrawal pays: drawn for
/// it, and for no longer a wait than `privacy` allows from now, as a clock
/// set back since would make it.
fn in_force(privacy: &ColdPrivacy, address: &str, plan: &ColdPlan, next: &str, now: i64) -> bool {
    let longest = privacy.delay.map_or(0, |(_, max)| max);
    address == next && plan.due_at <= now.saturating_add(longest.into())
}

/// A uniform integer between `low` and `high`, both included.
fn draw(low: u64, high: u64, rng: &mut impl RngCore) -> u64 {
    match high.checked_sub(low).and_then(|span| span.checked_add(1)) {
        Some(count) => low + rng.next_u64() % count,
        None => rng.next_u64(),
    }
}

/// When to withdraw: once the notes held exceed `threshold`, all but
/// `keep`, the provider's fees at most `max_fee_percent` of the amount. In
/// whole satoshis, as Bitcoin pays them: notes are counted in them rounded
/// down. With `privacy`, when and how much are drawn instead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColdRules {
    pub threshold: u64,
    pub keep: u64,
    pub max_fee_percent: f64,
    pub privacy: Option<ColdPrivacy>,
}

impl ColdRules {
    fn check(&self) -> Result<(), Error> {
        if self.keep > self.threshold {
            return Err(Error::Invalid(
                "the amount kept must not exceed the threshold".into(),
            ));
        }
        let percent = self.max_fee_percent;
        if !(percent.is_finite() && percent > 0.0 && percent <= 100.0) {
            return Err(Error::Invalid(
                "a fee limit above 0% and at most 100%".into(),
            ));
        }
        if let Some(privacy) = &self.privacy {
            privacy.check(self)?;
        }
        Ok(())
    }

    fn fee_of(&self, amount: u64) -> u64 {
        (amount as f64 * self.max_fee_percent / 100.0) as u64
    }

    /// The most that one hub holding `most` can withdraw, fees included.
    fn fits(&self, most: u64) -> u64 {
        (most as f64 / (1.0 + self.max_fee_percent / 100.0)) as u64
    }

    /// The largest amount whose fees too are at most `gap`.
    fn largest_within(&self, gap: u64) -> u64 {
        let (mut low, mut high) = (0, gap);
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            if mid.saturating_add(self.fee_of(mid)) <= gap {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }

    /// The withdrawal due of `total` held, `most` of it at one hub: its
    /// amount and the fees it may cost, if due. Within what that hub
    /// holds, fees included, and never less than the threshold over what
    /// is kept, so that cold storage gets no coin smaller: with too little
    /// at one hub, none is due until there is enough.
    pub fn due(&self, total: u64, most: u64) -> Option<(u64, u64)> {
        if total <= self.threshold {
            return None;
        }
        let amount = (total - self.keep).min(self.fits(most));
        (amount > 0 && amount >= self.threshold.saturating_sub(self.keep))
            .then(|| (amount, self.fee_of(amount)))
    }
}

/// The withdrawal drawn under privacy for the address that is next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColdPlan {
    /// When it is due, in unix seconds.
    pub due_at: i64,
    /// The satoshis to withdraw, fees not counted; none, all but what is
    /// kept.
    pub amount: Option<u64>,
}

/// The wallet's cold storage, as configured and last looked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Cold {
    /// The extended public key, as given.
    pub key: String,
    pub script: ColdScript,
    pub rules: ColdRules,
    /// The first block looked in.
    pub birthday: u32,
    /// The last block looked in, if any yet.
    pub scanned: Option<u32>,
    /// What its addresses hold in the blocks looked in, unspent there.
    pub balance: u64,
    pub coins: usize,
    /// The address the next withdrawal pays, and its index.
    pub next: String,
    pub next_index: u32,
    /// The withdrawal under way, by its payout's hash.
    pub pending: Option<String>,
    /// The plan in force: only under privacy, for `next`, and not drawn
    /// for a longer wait than the rules allow now.
    pub plan: Option<ColdPlan>,
}

/// A withdrawal due ([`Wallet::cold_due`]): `amount` from notes at `from`
/// to `to`, costing at most `max_fee`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColdWithdrawal {
    pub from: String,
    pub to: String,
    pub amount: u64,
    pub max_fee: u64,
}

/// `text`, an extended public key on `network`, and the script it implies,
/// if any.
fn parse_key(text: &str, network: NetworkKind) -> Result<(Xpub, Option<ColdScript>), Error> {
    let bad = |why: &str| Error::Invalid(format!("not an extended public key: {why}"));
    let mut data = bitcoin::base58::decode_check(text.trim()).map_err(|_| bad("its encoding"))?;
    if data.len() != 78 {
        return Err(bad("its length"));
    }
    let version: [u8; 4] = data[..4].try_into().expect("4 bytes");
    let (version, implied) = match version {
        ZPUB => (XPUB, Some(ColdScript::Wpkh)),
        VPUB => (TPUB, Some(ColdScript::Wpkh)),
        XPUB | TPUB => (version, None),
        _ => return Err(bad("an xpub, zpub, tpub or vpub only")),
    };
    data[..4].copy_from_slice(&version);
    let key = Xpub::decode(&data).map_err(|e| bad(&e.to_string()))?;
    if key.network != network {
        return Err(Error::Invalid(
            "an extended public key of another network".into(),
        ));
    }
    Ok((key, implied))
}

/// The output script of `key`'s address `0/index`, of `script`'s kind.
fn script_at(key: &Xpub, script: ColdScript, index: u32) -> Result<ScriptBuf, Error> {
    let secp = Secp256k1::verification_only();
    let path = [
        ChildNumber::from_normal_idx(0).expect("normal"),
        ChildNumber::from_normal_idx(index).map_err(|e| Error::Invalid(e.to_string()))?,
    ];
    let child = key
        .derive_pub(&secp, &path)
        .map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(match script {
        ColdScript::Wpkh => {
            ScriptBuf::new_p2wpkh(&CompressedPublicKey(child.public_key).wpubkey_hash())
        }
        ColdScript::Tr => ScriptBuf::new_p2tr(&secp, child.public_key.into(), None),
    })
}

/// The configuration as stored.
struct Config {
    key: String,
    xpub: Xpub,
    script: ColdScript,
    rules: ColdRules,
    birthday: u32,
    scanned: Option<u32>,
}

impl<T: Transport> Wallet<T> {
    /// Withdraw to cold storage, the wallet of `key` (an xpub, zpub, tpub
    /// or vpub of the wallet's network), as `rules` say, its addresses of
    /// `script`'s kind (implied by a zpub or vpub; an xpub's or tpub's to
    /// choose), looked for from block `birthday`. A key or kind other than
    /// before forgets the coins found, looked for anew.
    pub fn set_cold(
        &self,
        key: &str,
        script: Option<ColdScript>,
        rules: ColdRules,
        birthday: u32,
    ) -> Result<Cold, Error> {
        let network = licash_onchain::network(self.network()).into();
        let (_, implied) = parse_key(key, network)?;
        let script = match (implied, script) {
            (Some(implied), Some(chosen)) if implied != chosen => {
                return Err(Error::Invalid(format!(
                    "a zpub or vpub names {} addresses only",
                    implied.as_str()
                )))
            }
            (Some(implied), _) => implied,
            (None, Some(chosen)) => chosen,
            (None, None) => {
                return Err(Error::Invalid(
                    "an xpub or tpub needs its addresses' kind chosen: wpkh or tr".into(),
                ))
            }
        };
        rules.check()?;
        let key = key.trim();
        self.store.write(|tx| {
            let before: Option<(String, String, u32)> = tx
                .query_row("SELECT key, script, birthday_height FROM cold", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?;
            let same = before
                .as_ref()
                .is_some_and(|(k, s, b)| k == key && s == script.as_str() && *b <= birthday);
            if !same {
                tx.execute("DELETE FROM cold_coins", [])?;
            }
            tx.execute(
                "INSERT INTO cold (id, key, script, threshold, keep, max_fee_percent, birthday_height)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET key = ?1, script = ?2, threshold = ?3,
                    keep = ?4, max_fee_percent = ?5, birthday_height = ?6,
                    scanned_height = CASE WHEN ?7 THEN scanned_height ELSE NULL END",
                params![
                    key,
                    script.as_str(),
                    sql(rules.threshold)?,
                    sql(rules.keep)?,
                    rules.max_fee_percent,
                    birthday,
                    same
                ],
            )?;
            tx.execute("DELETE FROM cold_privacy", [])?;
            tx.execute("DELETE FROM cold_plan", [])?;
            if let Some(privacy) = &rules.privacy {
                let (min_delay, max_delay) = privacy.delay.unzip();
                let (min_amount, max_amount) = match privacy.amount {
                    Some((low, high)) => (Some(sql(low)?), Some(sql(high)?)),
                    None => (None, None),
                };
                tx.execute(
                    "INSERT INTO cold_privacy
                        (id, min_delay, max_delay, min_amount, max_amount, ceiling)
                     VALUES (1, ?1, ?2, ?3, ?4, ?5)",
                    params![
                        min_delay,
                        max_delay,
                        min_amount,
                        max_amount,
                        sql(privacy.ceiling)?
                    ],
                )?;
            }
            Ok(())
        })?;
        Ok(self.cold()?.expect("just set"))
    }

    /// Stop withdrawing to cold storage, forgetting its coins found.
    pub fn clear_cold(&self) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM cold_coins", [])?;
            tx.execute("DELETE FROM cold_privacy", [])?;
            tx.execute("DELETE FROM cold_plan", [])?;
            tx.execute("DELETE FROM cold", [])?;
            Ok(())
        })
    }

    /// The privacy configured, if any.
    fn cold_privacy(&self) -> Result<Option<ColdPrivacy>, Error> {
        let row = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT min_delay, max_delay, min_amount, max_amount, ceiling FROM cold_privacy",
                [],
                |r| {
                    Ok((
                        r.get::<_, Option<u32>>(0)?,
                        r.get::<_, Option<u32>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?)
        })?;
        Ok(row.map(
            |(min_delay, max_delay, min_amount, max_amount, ceiling)| ColdPrivacy {
                delay: min_delay.zip(max_delay),
                amount: min_amount
                    .zip(max_amount)
                    .map(|(l, h)| (l as u64, h as u64)),
                ceiling: ceiling as u64,
            },
        ))
    }

    /// The plan stored: for which address, and the plan itself.
    fn cold_plan(&self) -> Result<Option<(String, ColdPlan)>, Error> {
        self.store.read(plan_stored)
    }

    fn cold_config(&self) -> Result<Option<Config>, Error> {
        let row = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT key, script, threshold, keep, max_fee_percent, birthday_height, scanned_height FROM cold",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, f64>(4)?,
                        r.get::<_, u32>(5)?,
                        r.get::<_, Option<u32>>(6)?,
                    ))
                },
            )
            .optional()?)
        })?;
        let Some((key, script, threshold, keep, max_fee_percent, birthday, scanned)) = row else {
            return Ok(None);
        };
        let network = licash_onchain::network(self.network()).into();
        let (xpub, _) = parse_key(&key, network)?;
        Ok(Some(Config {
            key,
            xpub,
            script: script.parse()?,
            rules: ColdRules {
                threshold: threshold as u64,
                keep: keep as u64,
                max_fee_percent,
                privacy: self.cold_privacy()?,
            },
            birthday,
            scanned,
        }))
    }

    /// The indexes of `config`'s addresses used: paid out to, or holding a
    /// coin found; and the scripts of those up to [`GAP`] past the last.
    fn cold_used(&self, config: &Config) -> Result<(Option<u32>, HashMap<ScriptBuf, u32>), Error> {
        let found: Option<u32> = self
            .store
            .read(|c| Ok(c.query_row("SELECT max(idx) FROM cold_coins", [], |r| r.get(0))?))?;
        let paid: Vec<String> = self.payouts()?.into_iter().map(|p| p.address).collect();
        let network = licash_onchain::network(self.network());
        let mut last = found;
        let mut scripts = HashMap::new();
        let mut index = 0;
        while index <= last.map_or(0, |l| l + 1) + GAP {
            let script = script_at(&config.xpub, config.script, index)?;
            let address = Address::from_script(&script, network)
                .map_err(|e| Error::Invalid(e.to_string()))?
                .to_string();
            if paid.contains(&address) {
                last = last.max(Some(index));
            }
            scripts.insert(script, index);
            index += 1;
        }
        Ok((last, scripts))
    }

    /// The cold storage configured, as last looked for, if any.
    pub fn cold(&self) -> Result<Option<Cold>, Error> {
        self.cold_at(crate::store::now())
    }

    fn cold_at(&self, now: i64) -> Result<Option<Cold>, Error> {
        let Some(config) = self.cold_config()? else {
            return Ok(None);
        };
        let (last, scripts) = self.cold_used(&config)?;
        let next_index = last.map_or(0, |l| l + 1);
        let network = licash_onchain::network(self.network());
        let next = script_at(&config.xpub, config.script, next_index)?;
        let next = Address::from_script(&next, network)
            .map_err(|e| Error::Invalid(e.to_string()))?
            .to_string();
        let (balance, coins): (i64, i64) = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT coalesce(sum(value), 0), count(*) FROM cold_coins WHERE spent_height IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        let ours: Vec<String> = (scripts.keys())
            .filter_map(|s| Address::from_script(s, network).ok())
            .map(|a| a.to_string())
            .collect();
        let pending = self.payouts()?.into_iter().find(|p| {
            matches!(p.state, PayoutState::Open | PayoutState::Claimed) && ours.contains(&p.address)
        });
        let plan = match (config.rules.privacy, self.cold_plan()?) {
            (Some(privacy), Some((address, plan)))
                if in_force(&privacy, &address, &plan, &next, now) =>
            {
                Some(plan)
            }
            _ => None,
        };
        Ok(Some(Cold {
            key: config.key,
            script: config.script,
            rules: config.rules,
            birthday: config.birthday,
            scanned: config.scanned,
            balance: balance as u64,
            coins: coins as usize,
            next,
            next_index,
            pending: pending.map(|p| p.hash),
            plan,
        }))
    }

    /// The withdrawal due to cold storage now, if any: none while one is
    /// under way, nor with notes held up to the threshold. The notes at a
    /// hub frozen ([`Wallet::export_hub`]) are another wallet's to claim:
    /// neither counted nor withdrawn.
    ///
    /// Under privacy, the first call past the threshold draws the plan and
    /// none is due before its time, nor, with an amount drawn, before one
    /// hub holds it and its fees. `covered` is the satoshis of the notes
    /// not frozen that live contracts can recover, 0 if not known: what
    /// is held past it, unprotected, beyond the ceiling makes all but
    /// what is kept due at once, or, while no hub holds that, the plan
    /// without its wait. Privacy off, `covered` counts for nothing, and
    /// nothing is written.
    pub fn cold_due(&self, covered: u64) -> Result<Option<ColdWithdrawal>, Error> {
        self.cold_due_at(covered, crate::store::now())
    }

    /// [`Wallet::cold_due`] at the unix time `now`.
    #[doc(hidden)]
    pub fn cold_due_at(&self, covered: u64, now: i64) -> Result<Option<ColdWithdrawal>, Error> {
        let Some(cold) = self.cold_at(now)? else {
            return Ok(None);
        };
        if cold.pending.is_some() {
            return Ok(None);
        }
        let frozen: Vec<String> = (self.exported_hubs()?.into_iter()).map(|h| h.hub).collect();
        let balance: Vec<_> = (self.balance()?.into_iter())
            .filter(|b| !frozen.contains(&b.hub))
            .collect();
        let total: Msat = balance.iter().map(|b| b.available).sum();
        let total = total.sat_floor();
        let richest = balance.iter().max_by_key(|b| b.available);
        let rules = cold.rules;
        let withdrawal = |hub: &str, (amount, max_fee): (u64, u64)| ColdWithdrawal {
            from: hub.to_string(),
            to: cold.next.clone(),
            amount,
            max_fee,
        };
        let Some(privacy) = rules.privacy else {
            let Some(richest) = richest else {
                return Ok(None);
            };
            return Ok(rules
                .due(total, richest.available.sat_floor())
                .map(|due| withdrawal(&richest.hub, due)));
        };
        if total <= rules.threshold {
            if self.cold_plan()?.is_some() {
                self.store.write(|tx| {
                    tx.execute("DELETE FROM cold_plan", [])?;
                    Ok(())
                })?;
            }
            return Ok(None);
        }
        let Some(richest) = richest else {
            return Ok(None);
        };
        let most = richest.available.sat_floor();
        let plan = self.store.write(|tx| {
            if let Some((address, plan)) = plan_stored(tx)? {
                if in_force(&privacy, &address, &plan, &cold.next, now) {
                    return Ok(plan);
                }
            }
            let delay = privacy
                .delay
                .map_or(0, |(min, max)| draw(min.into(), max.into(), &mut OsRng));
            let plan = ColdPlan {
                due_at: now.saturating_add(delay as i64),
                amount: privacy
                    .amount
                    .map(|(low, high)| draw(low, high, &mut OsRng)),
            };
            tx.execute(
                "INSERT OR REPLACE INTO cold_plan (id, address, due_at, amount)
                 VALUES (1, ?1, ?2, ?3)",
                params![cold.next, plan.due_at, plan.amount.map(sql).transpose()?],
            )?;
            Ok(plan)
        })?;
        let urgent = total.saturating_sub(covered) > privacy.ceiling;
        if urgent {
            if let Some(due) = rules.due(total, most) {
                return Ok(Some(withdrawal(&richest.hub, due)));
            }
        } else if now < plan.due_at {
            return Ok(None);
        }
        let Some(amount) = plan.amount else {
            return Ok(rules
                .due(total, most)
                .map(|due| withdrawal(&richest.hub, due)));
        };
        let amount = amount.min(rules.fits(most));
        let low = privacy.amount.map_or(0, |(low, _)| low);
        Ok((amount > 0 && amount >= low)
            .then(|| withdrawal(&richest.hub, (amount, rules.fee_of(amount)))))
    }

    /// Look in the blocks of `chain` for what cold storage's addresses hold,
    /// from the block after the last looked in, at most `max` blocks, and
    /// the last `AGAIN` looked in again, as a reorganization may have
    /// changed them, if the chain has new ones: where it stands then. None
    /// if not configured.
    pub async fn scan_cold(&self, chain: &impl Blocks, max: u32) -> Result<Option<Cold>, Error> {
        let Some(config) = self.cold_config()? else {
            return Ok(None);
        };
        let tip = chain.height().await.map_err(Error::Chain)?;
        // Looked in up to the tip already: no block new to look in.
        if config.scanned.is_some_and(|s| s >= tip) {
            return self.cold();
        }
        let next = config.scanned.map_or(config.birthday, |s| s + 1);
        let from = next.saturating_sub(AGAIN).max(config.birthday);
        if next > tip {
            return self.cold();
        }
        let end = tip.min(next.saturating_add(max.max(1) - 1));
        // Looked in again: as if never seen.
        self.store.write(|tx| {
            tx.execute("DELETE FROM cold_coins WHERE height >= ?1", [from])?;
            tx.execute(
                "UPDATE cold_coins SET spent_height = NULL WHERE spent_height >= ?1",
                [from],
            )?;
            Ok(())
        })?;
        let (_, mut scripts) = self.cold_used(&config)?;
        for height in from..=end {
            let hash = chain.hash(height).await.map_err(Error::Chain)?;
            let matched = match chain.filter(&hash).await.map_err(Error::Chain)? {
                None => true,
                Some(filter) => licash_blockdn::matches_any(
                    &filter,
                    &hash,
                    scripts.keys().map(|s| s.as_bytes()),
                )
                .map_err(|e| Error::Chain(format!("the filter of block {hash}: {e}")))?,
            };
            if !matched {
                continue;
            }
            let block = checked_block(chain, &hash).await?;
            let mut found = false;
            self.store.write(|tx| {
                for t in &block.txdata {
                    let txid: Txid = t.compute_txid();
                    for input in &t.input {
                        let OutPoint { txid: prev, vout } = input.previous_output;
                        tx.execute(
                            "UPDATE cold_coins SET spent_height = ?3
                             WHERE txid = ?1 AND vout = ?2 AND spent_height IS NULL",
                            params![prev.to_byte_array(), vout, height],
                        )?;
                    }
                    for (vout, out) in t.output.iter().enumerate() {
                        if let Some(index) = scripts.get(&out.script_pubkey) {
                            found = true;
                            tx.execute(
                                "INSERT OR IGNORE INTO cold_coins (txid, vout, idx, value, height)
                                 VALUES (?1, ?2, ?3, ?4, ?5)",
                                params![
                                    txid.to_byte_array(),
                                    vout as u32,
                                    index,
                                    sql(out.value.to_sat())?,
                                    height
                                ],
                            )?;
                        }
                    }
                }
                Ok(())
            })?;
            // The addresses looked for reach further past the last used.
            if found {
                scripts = self.cold_used(&config)?.1;
            }
        }
        self.store.write(|tx| {
            tx.execute("UPDATE cold SET scanned_height = ?1", [end])?;
            Ok(())
        })?;
        self.cold()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_withdrawal_is_due_past_the_threshold_of_all_but_what_is_kept() {
        let rules = ColdRules {
            threshold: 100_000,
            keep: 20_000,
            max_fee_percent: 1.0,
            privacy: None,
        };
        assert_eq!(rules.due(100_000, 100_000), None);
        assert_eq!(rules.due(150_000, 150_000), Some((130_000, 1_300)));
        // Within what the richest hub holds, its fees too.
        let (amount, fee) = rules.due(150_000, 90_000).unwrap();
        assert!(amount + fee <= 90_000, "{amount} {fee}");
        assert_eq!(amount, 89_108);
        // Never less than the threshold over what is kept: waited for.
        assert_eq!(rules.due(150_000, 60_000), None);
        let all_kept = ColdRules {
            keep: 100_000,
            ..rules
        };
        assert_eq!(all_kept.due(100_001, 100_001), Some((1, 0)));
        assert!(rules.check().is_ok());
        let kept_more = ColdRules {
            keep: 200_000,
            ..rules
        };
        assert!(kept_more.check().is_err());
        let free = ColdRules {
            max_fee_percent: 0.0,
            ..rules
        };
        assert!(free.check().is_err());
    }

    fn private(threshold: u64, keep: u64) -> ColdRules {
        ColdRules {
            threshold,
            keep,
            max_fee_percent: 1.0,
            privacy: Some(ColdPrivacy::suggested(threshold, keep, 1.0)),
        }
    }

    #[test]
    fn suggested_privacy_draws_a_range_under_the_threshold_over_what_is_kept() {
        let rules = private(1_000_000, 200_000);
        assert_eq!(
            rules.privacy,
            Some(ColdPrivacy {
                delay: Some((3_600, 86_400)),
                amount: Some((600_000, 780_000)),
                ceiling: 2_000_000,
            })
        );
        assert!(rules.check().is_ok());
        // Fees that cost more leave less of the room: 727,273 and its
        // fees are the most that fit under 800,000.
        let dear = ColdPrivacy::suggested(1_000_000, 200_000, 10.0);
        assert_eq!(dear.amount, Some((600_000, 727_273)));
        let rules = ColdRules {
            max_fee_percent: 10.0,
            privacy: Some(dear),
            ..rules
        };
        assert!(rules.check().is_ok());
        assert_eq!(rules.largest_within(800_000), 727_273);
        // Nothing over what is kept, nothing to draw: the wait only.
        let all_kept = ColdPrivacy::suggested(100_000, 100_000, 1.0);
        assert_eq!(all_kept.amount, None);
        assert_eq!(all_kept.delay, Some((3_600, 86_400)));
        assert!(private(100_000, 100_000).check().is_ok());
        // Most of the threshold kept: amounts that small would make many
        // withdrawals, each paying fees; the wait only.
        let most_kept = ColdPrivacy::suggested(1_000_000, 900_000, 1.0);
        assert_eq!(most_kept.amount, None);
        assert!(private(1_000_000, 900_000).check().is_ok());
        assert!(ColdPrivacy::suggested(1_000_000, 500_000, 1.0)
            .amount
            .is_some());
        assert_eq!(ColdPrivacy::suggested(0, 0, 1.0).ceiling, 0);
    }

    #[test]
    fn privacy_is_checked_with_the_rules() {
        let base = private(1_000_000, 200_000);
        let privacy = base.privacy.unwrap();
        let refused = |privacy: ColdPrivacy| {
            ColdRules {
                privacy: Some(privacy),
                ..base
            }
            .check()
            .is_err()
        };
        assert!(!refused(privacy));
        assert!(refused(ColdPrivacy {
            delay: None,
            amount: None,
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            delay: Some((90, 60)),
            ..privacy
        }));
        assert!(!refused(ColdPrivacy {
            delay: Some((0, 2_592_000)),
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            delay: Some((60, 2_592_001)),
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            amount: Some((0, 700_000)),
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            amount: Some((700_000, 600_000)),
            ..privacy
        }));
        // 792,080 and its fees fit under 800,000; 792,081 and its do not.
        assert!(!refused(ColdPrivacy {
            amount: Some((600_000, 792_080)),
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            amount: Some((600_000, 792_081)),
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            amount: Some((600_000, 800_000)),
            ..privacy
        }));
        assert!(refused(ColdPrivacy {
            ceiling: 999_999,
            ..privacy
        }));
        assert!(!refused(ColdPrivacy {
            ceiling: 1_000_000,
            ..privacy
        }));
    }

    #[test]
    fn a_draw_stays_within_its_bounds_and_covers_them() {
        let mut seen = [false; 4];
        for _ in 0..1_000 {
            let n = draw(7, 10, &mut OsRng);
            assert!((7..=10).contains(&n));
            seen[(n - 7) as usize] = true;
        }
        assert_eq!(seen, [true; 4]);
        assert_eq!(draw(5, 5, &mut OsRng), 5);
        let _ = draw(0, u64::MAX, &mut OsRng);
        assert!(draw(u64::MAX - 1, u64::MAX, &mut OsRng) >= u64::MAX - 1);
    }

    #[test]
    fn zpubs_name_segwit_and_xpubs_either_address_of_their_receiving_chain() {
        // BIP84's first account, and BIP86's.
        let zpub = "zpub6rFR7y4Q2AijBEqTUquhVz398htDFrtymD9xYYfG1m4wAcvPhXNfE3EfH1r1ADqtfSdVCToUG868RvUUkgDKf31mGDtKsAYz2oz2AGutZYs";
        let (key, implied) = parse_key(zpub, NetworkKind::Main).unwrap();
        assert_eq!(implied, Some(ColdScript::Wpkh));
        let first = script_at(&key, ColdScript::Wpkh, 0).unwrap();
        let address = Address::from_script(&first, bitcoin::Network::Bitcoin).unwrap();
        assert_eq!(
            address.to_string(),
            "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu"
        );
        let xpub = "xpub6BgBgsespWvERF3LHQu6CnqdvfEvtMcQjYrcRzx53QJjSxarj2afYWcLteoGVky7D3UKDP9QyrLprQ3VCECoY49yfdDEHGCtMMj92pReUsQ";
        let (key, implied) = parse_key(xpub, NetworkKind::Main).unwrap();
        assert_eq!(implied, None);
        let first = script_at(&key, ColdScript::Tr, 0).unwrap();
        let address = Address::from_script(&first, bitcoin::Network::Bitcoin).unwrap();
        assert_eq!(
            address.to_string(),
            "bc1p5cyxnuxmeuwuvkwfem96lqzszd02n6xdcjrs20cac6yqjjwudpxqkedrcr"
        );
        assert!(parse_key(zpub, NetworkKind::Test).is_err());
        assert!(parse_key("zpub-not", NetworkKind::Main).is_err());
    }

    #[test]
    fn vpubs_name_segwit_addresses_off_mainnet() {
        // BIP84's first account on testnet.
        let vpub = "vpub5Y6cjg78GGuNLsaPhmYsiw4gYX3HoQiRBiSwDaBXKUafCt9bNwWQiitDk5VZ5BVxYnQdwoTyXSs2JHRPAgjAvtbBrf8ZhDYe2jWAqvZVnsc";
        let (key, implied) = parse_key(vpub, NetworkKind::Test).unwrap();
        assert_eq!(implied, Some(ColdScript::Wpkh));
        let first = script_at(&key, ColdScript::Wpkh, 0).unwrap();
        let address = Address::from_script(&first, bitcoin::Network::Testnet).unwrap();
        assert_eq!(
            address.to_string(),
            "tb1q6rz28mcfaxtmd6v789l9rrlrusdprr9pqcpvkl"
        );
        assert!(parse_key(vpub, NetworkKind::Main).is_err());
    }
}
