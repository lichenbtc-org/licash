//! Licash bridges ([`licash_api::bridge`]): Nostr Wallet Connect services
//! keeping an account for this wallet, which it tops up in notes at the
//! bridge's hub, by hand or by rules, and connects apps to.
//!
//! The wallet's key at a bridge derives from its seed and the bridge's
//! Nostr key, so the same seed finds the same account again: added anew
//! after a restore, a bridge answers the account it kept. A bridge holds
//! its accounts' sats itself: custodial, as little as the rules keep there.

use licash::{amount::Msat, crypto::tagged_hash};
use licash_api::bridge::{
    self, Account, Connect, Connected, Connection, Deposit, Deposited, Empty, Exported, Info,
    PaidOut, Payout, Register, Revoke, Signed, State, Username, ZapKey,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{de::DeserializeOwned, Serialize};

use crate::{
    Code, Error, LicashCode, LockState, PaymentNote, Problem, Response, Transport, Wallet,
};

/// The bridges' tables, and their version: 2 in millisatoshis, in a
/// wallet of schema 7 only; 1 in satoshis, in one of before, which this
/// version never opens.
const COMPONENT: &str = "bridges";
const VERSION: i64 = 2;

/// No foreign keys, indexes or triggers, as the codes' tables.
const SCHEMA: &str = "
-- The bridges added, by URL: the Nostr key each answers as, which the
-- wallet's key there derives from, what it last said of itself as JSON,
-- and its top-up rules in millisatoshis, if any.
CREATE TABLE bridges (
    url TEXT PRIMARY KEY,
    nostr BLOB NOT NULL,
    info TEXT NOT NULL,
    below INTEGER,
    up_to INTEGER,
    daily INTEGER,
    max_fee INTEGER,
    created_at INTEGER NOT NULL
) STRICT;
-- The top-ups paid, recorded before paying: what the daily limit counts,
-- their amounts in millisatoshis.
-- Each is the payment of notes under the key `hash`, `lock` naming it once
-- the bridge credited it; or, of an earlier release, the lock `lock`
-- paying the bridge's invoice of payment hash `hash`.
CREATE TABLE bridge_top_ups (
    hash BLOB PRIMARY KEY,
    url TEXT NOT NULL,
    amount INTEGER NOT NULL,
    lock TEXT,
    created_at INTEGER NOT NULL
) STRICT;
";

/// A day, in seconds: what [`BridgeRules::daily`] is a limit of.
const DAY: i64 = 86_400;

/// When to top up a bridge account, by [`Wallet::top_up_bridges`]: once it
/// holds less than `below`, up to `up_to`, at most `daily` in any day, each
/// payment's fee at most `max_fee` if given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BridgeRules {
    pub below: Msat,
    pub up_to: Msat,
    pub daily: Msat,
    pub max_fee: Option<Msat>,
}

impl BridgeRules {
    fn check(&self) -> Result<(), Error> {
        if self.up_to.is_zero() || self.below > self.up_to {
            return Err(Error::Invalid(
                "top-up rules topping up to more than 0 sat, from below that".into(),
            ));
        }
        if self.daily.is_zero() {
            return Err(Error::Invalid(
                "top-up rules of a daily limit above 0 sat".into(),
            ));
        }
        Ok(())
    }
}

/// A bridge the wallet added ([`Wallet::add_bridge`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddedBridge {
    pub url: String,
    /// What it said of itself, last asked.
    pub info: Info,
    pub rules: Option<BridgeRules>,
    pub created_at: i64,
}

/// A top-up paid ([`Wallet::top_up_bridge`]): the payment of its notes,
/// by its id in hex, and what the bridge credited once it said:
/// told again before the next top-up of it if not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeTopUp {
    pub url: String,
    pub id: String,
    pub amount: Msat,
    /// The hub's fee on the payment, on top.
    pub fee: Msat,
    pub credited: Option<Msat>,
}

/// A bridge found announced, a choice of [`Wallet::adopt_bridge`]: where
/// it answers, and whether it is at a hub the wallet trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeCandidate {
    pub url: String,
    pub at_trusted_hub: bool,
}

/// The most candidates [`Wallet::adopt_bridge`] asks about: those first
/// given, which discovery sorts best first.
pub const MOST_CANDIDATES: usize = 8;

/// The amount received whose fee [`rank`] compares bridges by.
const REFERENCE: Msat = Msat::sats(10_000);

/// A candidate that answered as an open bridge of the wallet's network.
struct Eligible {
    url: String,
    info: Info,
    at_trusted_hub: bool,
}

/// `bridges` best first: at a trusted hub, then the lowest fee on
/// receiving [`REFERENCE`], then by `random`, which breaks ties. What a
/// bridge says of its fee is not checked: it ranks, and decides nothing the
/// owner cannot see.
fn rank(bridges: Vec<Eligible>, mut random: impl FnMut() -> u32) -> Vec<Eligible> {
    let mut keyed: Vec<_> = bridges
        .into_iter()
        .map(|b| {
            let key = (
                !b.at_trusted_hub,
                b.info.receive_fee.due(REFERENCE),
                random(),
            );
            (key, b)
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, b)| b).collect()
}

/// A bridge's URL as the wallet keys it, and signs requests for it: as
/// [`bridge::audience`] has it, which a bridge compares to its own.
fn bridge_url(url: &str) -> Result<String, Error> {
    bridge::audience(url).ok_or_else(|| Error::Invalid(format!("not a bridge URL: {}", url.trim())))
}

/// Whether the bridge URL `url` is of plain HTTP across a network: not of
/// an onion service, which Tor authenticates, nor of this machine.
pub fn plain_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    if rest.starts_with("[::1]") {
        return false;
    }
    let host = rest
        .split(['/', ':', '?', '#'])
        .next()
        .unwrap_or(rest)
        .to_ascii_lowercase();
    let loopback = host
        .parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.is_loopback());
    !(host.ends_with(".onion") || host == "localhost" || loopback)
}

fn another_bridge(url: &str) -> Error {
    Error::Invalid(format!(
        "bridge {url} answers as another bridge than the one added: \
         `bridge remove` it first"
    ))
}

fn nostr_key(info: &Info) -> Result<[u8; 32], Error> {
    let mut key = [0; 32];
    hex::decode_to_slice(&info.nostr, &mut key)
        .map_err(|_| Error::Invalid("a bridge naming no Nostr key".into()))?;
    Ok(key)
}

/// What the bridge at `url` answered at `path`: its body, or its problem.
fn answer<A: DeserializeOwned>(url: &str, path: &str, response: &Response) -> Result<A, Error> {
    let unavailable = |reason: String| Error::Unavailable {
        hub: url.to_owned(),
        reason,
    };
    if (200..300).contains(&response.status) {
        return serde_json::from_slice(&response.body)
            .map_err(|e| unavailable(format!("{path}: {e}")));
    }
    match serde_json::from_slice::<Problem>(&response.body) {
        Ok(problem) if problem.code == Code::Unavailable => Err(unavailable(problem.message)),
        Ok(problem) => Err(Error::Invalid(format!(
            "bridge {url} refused: {}",
            problem.message
        ))),
        Err(_) => Err(unavailable(format!("{path}: status {}", response.status))),
    }
}

fn component_version(c: &rusqlite::Connection) -> Result<Option<i64>, Error> {
    licash_store::component_version(c, COMPONENT).map_err(stored)
}

pub(crate) fn stored(e: licash_store::Error) -> Error {
    match e {
        licash_store::Error::Sqlite(e) => Error::Storage(e),
        e => Error::Setup(e.to_string()),
    }
}

/// Make the bridges' tables in `tx`, if none: refused if a later version
/// keeps them.
fn writable(tx: &Transaction) -> Result<(), Error> {
    match component_version(tx)? {
        Some(VERSION) => Ok(()),
        Some(_) => Err(Error::Invalid(
            "bridges, the wallet's file keeping them as a later version does".into(),
        )),
        None => licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored),
    }
}

type Row = (String, Vec<u8>, String, [Option<i64>; 4], i64);

fn added((url, _, info, rules, created_at): Row) -> Result<AddedBridge, Error> {
    let info = serde_json::from_str(&info).map_err(crate::invalid)?;
    let rules = match rules {
        [Some(below), Some(up_to), Some(daily), max_fee] => Some(BridgeRules {
            below: crate::store::msat(below),
            up_to: crate::store::msat(up_to),
            daily: crate::store::msat(daily),
            max_fee: max_fee.map(crate::store::msat),
        }),
        _ => None,
    };
    Ok(AddedBridge {
        url,
        info,
        rules,
        created_at,
    })
}

const BRIDGE: &str =
    "SELECT url, nostr, info, below, up_to, daily, max_fee, created_at FROM bridges";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?],
        r.get(7)?,
    ))
}

fn sql(amount: Msat) -> Result<i64, Error> {
    i64::try_from(amount.msat()).map_err(|_| Error::Invalid("an amount out of range".into()))
}

impl<T: Transport> Wallet<T> {
    /// The bridges added, by URL.
    pub fn bridges(&self) -> Result<Vec<AddedBridge>, Error> {
        let rows: Vec<Row> = self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare(&format!("{BRIDGE} ORDER BY url"))?;
            let rows = stmt.query_map([], row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        rows.into_iter().map(added).collect()
    }

    /// The bridge added at `url`.
    pub fn bridge(&self, url: &str) -> Result<AddedBridge, Error> {
        let url = bridge_url(url)?;
        let found: Option<Row> = self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(None);
            }
            Ok(
                c.query_row(&format!("{BRIDGE} WHERE url = ?1"), [&url], row)
                    .optional()?,
            )
        })?;
        let found = found
            .ok_or_else(|| Error::Invalid(format!("no bridge {url}: `bridge add` adds it")))?;
        added(found)
    }

    /// The wallet's secret key at the bridge answering as `nostr`.
    pub(crate) fn bridge_secret(&self, nostr: &[u8; 32]) -> [u8; 32] {
        tagged_hash("licash/bridge/account", &[&self.keys.bridges, nostr])
    }

    /// The wallet's key at the bridge answering as `nostr`, in hex: what
    /// the bridge knows its account by.
    pub fn bridge_key(&self, info: &Info) -> Result<String, Error> {
        let secret = licash::crypto::ScalarBytes(self.bridge_secret(&nostr_key(info)?))
            .to_scalar()
            .map_err(|_| Error::Setup("no bridge key from this seed".into()))?;
        Ok(hex::encode(licash::crypto::x_only_pub(&secret)))
    }

    /// What the bridge at `url` says of itself, unsigned: nothing of the
    /// wallet's is told it.
    pub async fn bridge_info(&self, url: &str) -> Result<Info, Error> {
        let response = self
            .transport
            .request(&format!("{url}{}", bridge::INFO), None)
            .await
            .map_err(|reason| Error::Unavailable {
                hub: url.to_owned(),
                reason,
            })?;
        answer(url, bridge::INFO, &response)
    }

    /// Ask the bridge added at `url`, or about to be as `info` says, at
    /// `path`, signed by the wallet's key there, for `url` alone: what a
    /// bridge serving `info` while at another URL got signed is of no use
    /// at the bridge it names.
    pub(crate) async fn bridge_call<A: DeserializeOwned>(
        &self,
        url: &str,
        info: &Info,
        path: &str,
        request: &impl Serialize,
    ) -> Result<A, Error> {
        let response = self.bridge_send(url, info, path, request).await?;
        answer(url, path, &response)
    }

    /// As [`Wallet::bridge_call`], the bridge's answer unread.
    async fn bridge_send(
        &self,
        url: &str,
        info: &Info,
        path: &str,
        request: &impl Serialize,
    ) -> Result<Response, Error> {
        let request = serde_json::to_string(request).map_err(crate::invalid)?;
        let secret = self.bridge_secret(&nostr_key(info)?);
        let signed = Signed::sign(
            &secret,
            &bridge_url(url)?,
            path,
            licash_store::now(),
            request,
        )
        .map_err(|p| Error::Invalid(p.message))?;
        let body = serde_json::to_vec(&signed).map_err(crate::invalid)?;
        self.transport
            .request(&format!("{url}{path}"), Some(body))
            .await
            .map_err(|reason| Error::Unavailable {
                hub: url.to_owned(),
                reason,
            })
    }

    /// Whether the wallet has an account at the bridge at `url`, which
    /// said `info`: asked read-only, by [`bridge::ACCOUNT`], which answers
    /// the account of the signing key, or refuses a key of none
    /// ([`Code::Declined`]) without making one. Any other failure leaves
    /// it unknown, and is the error.
    async fn has_bridge_account(&self, url: &str, info: &Info) -> Result<bool, Error> {
        let path = bridge::ACCOUNT;
        let response = self.bridge_send(url, info, path, &bridge::Empty {}).await?;
        if let Ok(problem) = serde_json::from_slice::<Problem>(&response.body) {
            if !(200..300).contains(&response.status) && problem.code == Code::Declined {
                return Ok(false);
            }
        }
        answer::<Account>(url, path, &response).map(|_| true)
    }

    /// Keep one bridge, of `candidates` as found announced, for the owner
    /// to have an account at: the one the wallet keeps already, if any,
    /// else one it already has an account at, else a new one.
    ///
    /// A wallet keeps a bridge once chosen and never moves: it does not
    /// look at `candidates` if it keeps one, and nothing here removes or
    /// replaces one. The account is none then, nothing having been asked;
    /// `bridge_account` asks it.
    ///
    /// Else, of the first [`MOST_CANDIDATES`] of `candidates` that answer
    /// as open bridges of the wallet's network, reached other than over
    /// plain HTTP across a network:
    /// 1. the first the wallet's key already has an account at, found
    ///    again as after a restore, whatever it holds, asked read-only
    ///    ([`bridge::ACCOUNT`], which makes none) and registered, which
    ///    answers the same account again;
    /// 2. else the best by `rank`: at a trusted hub first, then the
    ///    lowest fee on receiving `REFERENCE`, ties at random,
    ///    registered; the next if it refuses.
    ///
    /// A bridge asked while down is not known to hold an account: one
    /// restored from there is added by its URL, `add_bridge`.
    pub async fn adopt_bridge(
        &self,
        candidates: &[BridgeCandidate],
    ) -> Result<(AddedBridge, Option<Account>), Error> {
        let mut kept = self.bridges()?;
        kept.sort_by(|a, b| (a.created_at, &a.url).cmp(&(b.created_at, &b.url)));
        if let Some(kept) = kept.into_iter().next() {
            return Ok((kept, None));
        }
        let network = self.network().to_string();
        let mut eligible = Vec::new();
        let mut seen = Vec::new();
        for candidate in candidates.iter().take(MOST_CANDIDATES) {
            let Ok(url) = bridge_url(&candidate.url) else {
                continue;
            };
            if plain_http(&url) || seen.contains(&url) {
                continue;
            }
            seen.push(url.clone());
            let Ok(info) = self.bridge_info(&url).await else {
                continue;
            };
            if info.network == network && info.open && nostr_key(&info).is_ok() {
                eligible.push(Eligible {
                    url,
                    info,
                    at_trusted_hub: candidate.at_trusted_hub,
                });
            }
        }
        if eligible.is_empty() {
            return Err(Error::NoBridge {
                network,
                found: candidates.len(),
            });
        }
        for bridge in &eligible {
            let found = self.has_bridge_account(&bridge.url, &bridge.info).await;
            if matches!(found, Ok(true)) {
                let (added, account) = self.add_bridge(&bridge.url, None, false).await?;
                return Ok((added, Some(account)));
            }
        }
        let mut failed = None;
        for bridge in rank(eligible, || {
            rand_core::RngCore::next_u32(&mut rand_core::OsRng)
        }) {
            match self.add_bridge(&bridge.url, None, false).await {
                Ok((added, account)) => return Ok((added, Some(account))),
                Err(e) => failed = Some(e),
            }
        }
        Err(failed.expect("an eligible bridge, or none returned above"))
    }

    /// Add the bridge at `url`, or learn again what it says of itself: its
    /// account registered, with the pairing code its operator gave if it
    /// keeps only its owner's. Refused if it is of another network, or
    /// answers as another bridge than the one added at `url`; and, unless
    /// `allow_http` or added already, if reached over plain HTTP across a
    /// network ([`plain_http`]), where whoever is on the way could answer
    /// in its stead, as with the invoices its top-ups pay.
    pub async fn add_bridge(
        &self,
        url: &str,
        pairing: Option<&str>,
        allow_http: bool,
    ) -> Result<(AddedBridge, Account), Error> {
        let url = bridge_url(url)?;
        if plain_http(&url) && !allow_http {
            let added = self.store.read(|c| {
                if component_version(c)? != Some(VERSION) {
                    return Ok(false);
                }
                Ok(c.prepare("SELECT 1 FROM bridges WHERE url = ?1")?
                    .exists([&url])?)
            })?;
            if !added {
                return Err(Error::Invalid(format!(
                    "bridge {url} is reached over plain HTTP, which anyone on the way \
                     can answer in its stead: use its HTTPS or onion address, or \
                     allow plain HTTP"
                )));
            }
        }
        let info = self.bridge_info(&url).await?;
        let network = self.network().to_string();
        if info.network != network {
            return Err(Error::Invalid(format!(
                "bridge {url} is on {}, the wallet on {network}",
                info.network
            )));
        }
        let nostr = nostr_key(&info)?;
        // Before anything is signed: a URL kept under another key is not
        // the bridge added, and gets no request signed for it.
        let kept: Option<Vec<u8>> = self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(None);
            }
            Ok(
                c.query_row("SELECT nostr FROM bridges WHERE url = ?1", [&url], |r| {
                    r.get(0)
                })
                .optional()?,
            )
        })?;
        if kept.is_some_and(|kept| kept != nostr) {
            return Err(another_bridge(&url));
        }
        let register = Register {
            pairing: pairing.map(str::to_owned),
        };
        let account: Account = self
            .bridge_call(&url, &info, bridge::REGISTER, &register)
            .await?;
        let json = serde_json::to_string(&info).map_err(crate::invalid)?;
        self.store.write(|tx| {
            writable(tx)?;
            let known: Option<Vec<u8>> = tx
                .query_row("SELECT nostr FROM bridges WHERE url = ?1", [&url], |r| {
                    r.get(0)
                })
                .optional()?;
            match known {
                Some(known) if known != nostr => Err(another_bridge(&url)),
                Some(_) => {
                    tx.execute(
                        "UPDATE bridges SET info = ?2 WHERE url = ?1",
                        params![url, json],
                    )?;
                    Ok(())
                }
                None => {
                    tx.execute(
                        "INSERT INTO bridges (url, nostr, info, created_at) VALUES (?1, ?2, ?3, ?4)",
                        params![url, nostr.to_vec(), json, licash_store::now()],
                    )?;
                    Ok(())
                }
            }
        })?;
        Ok((self.bridge(&url)?, account))
    }

    /// Forget the bridge at `url`, and its rules: its account stays at the
    /// bridge, found again by adding it anew.
    pub fn remove_bridge(&self, url: &str) -> Result<(), Error> {
        let url = self.bridge(url)?.url;
        self.store.write(|tx| {
            tx.execute("DELETE FROM bridges WHERE url = ?1", [&url])?;
            Ok(())
        })
    }

    /// Top up the bridge at `url` with `rules`, or never again if none.
    pub fn set_bridge_rules(&self, url: &str, rules: Option<BridgeRules>) -> Result<(), Error> {
        let url = self.bridge(url)?.url;
        if let Some(rules) = &rules {
            rules.check()?;
        }
        let values = match rules {
            Some(r) => [
                Some(sql(r.below)?),
                Some(sql(r.up_to)?),
                Some(sql(r.daily)?),
                r.max_fee.map(sql).transpose()?,
            ],
            None => [None; 4],
        };
        self.store.write(|tx| {
            tx.execute(
                "UPDATE bridges SET below = ?2, up_to = ?3, daily = ?4, max_fee = ?5
                 WHERE url = ?1",
                params![url, values[0], values[1], values[2], values[3]],
            )?;
            Ok(())
        })
    }

    /// The wallet's account at the bridge at `url`, as it stands.
    pub async fn bridge_account(&self, url: &str) -> Result<Account, Error> {
        let added = self.bridge(url)?;
        self.bridge_call(&added.url, &added.info, bridge::ACCOUNT, &bridge::Empty {})
            .await
    }

    /// A new NWC connection of the wallet's account at `url`: its URI, for
    /// the app, carries its secret.
    pub async fn bridge_connect(&self, url: &str, connect: &Connect) -> Result<Connected, Error> {
        let added = self.bridge(url)?;
        self.bridge_call(&added.url, &added.info, bridge::CONNECT, connect)
            .await
    }

    /// Name the account's Lightning Address at `url` `name@`, its domain the
    /// bridge's, or none.
    pub async fn bridge_username(&self, url: &str, name: Option<&str>) -> Result<Account, Error> {
        let added = self.bridge(url)?;
        let named = Username {
            username: name.map(str::to_owned),
        };
        self.bridge_call(&added.url, &added.info, bridge::USERNAME, &named)
            .await
    }

    /// Set the Nostr key, `zap_key` an npub or in hex ([`nostr_key_hex`]),
    /// that the account's Lightning Address at `url` takes zaps for, or
    /// none: until set, it takes none. Refused before the bridge is asked
    /// if it is no key.
    pub async fn bridge_zap_key(&self, url: &str, zap_key: Option<&str>) -> Result<Account, Error> {
        let zap_key = zap_key.map(nostr_key_hex).transpose()?;
        let added = self.bridge(url)?;
        let set = ZapKey { zap_key };
        self.bridge_call(&added.url, &added.info, bridge::ZAP_KEY, &set)
            .await
    }

    /// Freeze the bridge at `url` for good and import its notes, sealed to
    /// the wallet's key there, for the wallet's recoveries to claim should
    /// its hub stop cooperating ([`Wallet::import_notes`]): what was
    /// imported, and the export, to keep. Of a bridge for this wallet
    /// alone; it pays nothing out from then on, until unfrozen by its
    /// operator once the import is discarded.
    pub async fn export_bridge(&self, url: &str) -> Result<(crate::Imported, Vec<u8>), Error> {
        let added = self.bridge(url)?;
        let exported: Exported = self
            .bridge_call(&added.url, &added.info, bridge::EXPORT, &Empty {})
            .await?;
        let imported = self.import_notes(&exported.export.0)?;
        if imported.source != added.info.nostr {
            tracing::warn!(url = %added.url, "a bridge's export of another Nostr key");
        }
        Ok((imported, exported.export.0))
    }

    /// Revoke the NWC connection of key `client`, in hex, for good.
    pub async fn bridge_revoke(&self, url: &str, client: &str) -> Result<Connection, Error> {
        let added = self.bridge(url)?;
        let revoke = Revoke {
            key: client.trim().to_owned(),
        };
        self.bridge_call(&added.url, &added.info, bridge::REVOKE, &revoke)
            .await
    }

    /// Pay the bridge at `url` `amount` into the wallet's account there,
    /// in notes at its hub, the hub's fee at most `max_fee` on top if
    /// given. Top-ups paid but not credited yet are told the bridge
    /// first.
    pub async fn top_up_bridge(
        &self,
        url: &str,
        amount: Msat,
        max_fee: Option<Msat>,
    ) -> Result<BridgeTopUp, Error> {
        let added = self.bridge(url)?;
        self.tell_deposits(&added).await?;
        self.top_up(&added, amount, max_fee, None).await
    }

    /// [`Wallet::top_up_bridge`]; if `recent`, the number of top-ups of
    /// the bridge in the last day its rules counted, refused if another was
    /// recorded meanwhile.
    async fn top_up(
        &self,
        added: &AddedBridge,
        amount: Msat,
        max_fee: Option<Msat>,
        recent: Option<usize>,
    ) -> Result<BridgeTopUp, Error> {
        if amount.is_zero() {
            return Err(Error::Invalid("a top-up of more than 0 sat".into()));
        }
        let url = &added.url;
        let ask = Deposit {
            amount,
            payment: None,
        };
        let to: Deposited = (self.bridge_call(url, &added.info, bridge::DEPOSIT, &ask)).await?;
        let code: LicashCode = to.code.parse()?;
        if code.network != self.network() {
            return Err(Error::Invalid(format!(
                "bridge {url} answered a code of another network"
            )));
        }
        // Its hub as the wallet knows it, by the code's: the bridge may
        // reach it at another URL.
        let hub = (self.hub_to_pay(&code, amount)?).ok_or_else(|| {
            Error::Invalid(format!(
                "a top-up of {amount} in notes at the bridge's hub, {}: the wallet uses it \
                 and holds that much there, its fee on top",
                to.hub
            ))
        })?;
        let key = self.bridge_key(&added.info)?;
        let note = PaymentNote {
            text: Some(crate::note_text(&bridge::deposit_note(&key))?),
            from: None,
        };
        if !self.notes_on()? {
            return Err(Error::Invalid(
                "a top-up, the wallet's file keeping notes as a later version does".into(),
            ));
        }
        let mut send = [0; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut send);
        // Recorded first: a top-up the wallet stopped paying still counts.
        self.store.write(|tx| {
            if let Some(recent) = recent {
                let now: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM bridge_top_ups WHERE url = ?1 AND created_at > ?2",
                    params![url, licash_store::now() - DAY],
                    |r| r.get(0),
                )?;
                if now as usize != recent {
                    return Err(Error::Invalid(format!(
                        "another top-up of bridge {url} meanwhile"
                    )));
                }
            }
            tx.execute(
                "INSERT INTO bridge_top_ups (hash, url, amount, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![send.to_vec(), url, sql(amount)?, licash_store::now()],
            )?;
            Ok(())
        })?;
        let mailbox = Some(code.mailbox);
        let paid = self
            .send_once(
                &hub,
                &code.address,
                amount,
                mailbox,
                Some(send),
                Some(&note),
                max_fee,
            )
            .await;
        let paid = match paid {
            Ok(paid) => paid,
            Err(e) => {
                // A send is recorded before its hub hears of it: none, and
                // nothing was sent, so the top-up never counts.
                if self.sent_by_key(&send)?.is_none() {
                    self.store.write(|tx| {
                        tx.execute(
                            "DELETE FROM bridge_top_ups WHERE hash = ?1",
                            [send.to_vec()],
                        )?;
                        Ok(())
                    })?;
                }
                return Err(e);
            }
        };
        let fee = self.sent_by_key(&send)?.map_or(Msat::ZERO, |sent| sent.fee);
        let credited = self.tell_deposit(added, &send, amount).await?;
        Ok(BridgeTopUp {
            url: url.clone(),
            id: paid.id,
            amount,
            fee,
            credited,
        })
    }

    /// Tell the bridge `added` of the top-up paid under `send`, of
    /// `amount`: what it credited, recorded, or none if it did not
    /// answer, to tell again.
    async fn tell_deposit(
        &self,
        added: &AddedBridge,
        send: &[u8; 32],
        amount: Msat,
    ) -> Result<Option<Msat>, Error> {
        let sent = self.sent_by_key(send)?;
        let Some(sent) = sent.filter(|sent| sent.state == crate::State::Done) else {
            return Ok(None);
        };
        let payment = self.payment(&sent.id)?;
        let deposit = Deposit {
            amount,
            payment: Some(payment),
        };
        let told: Result<Deposited, Error> = self
            .bridge_call(&added.url, &added.info, bridge::DEPOSIT, &deposit)
            .await;
        let credited = match told {
            Ok(Deposited {
                credited: Some(credited),
                ..
            }) => credited,
            Ok(_) => return Ok(None),
            Err(e) => {
                tracing::warn!(url = %added.url, id = %sent.id, "a top-up not credited yet: {e}");
                return Ok(None);
            }
        };
        self.store.write(|tx| {
            tx.execute(
                "UPDATE bridge_top_ups SET lock = ?2 WHERE hash = ?1",
                params![send.to_vec(), credited.id],
            )?;
            Ok(())
        })?;
        Ok(Some(credited.amount))
    }

    /// Tell the bridge `added` of the top-ups of it paid in notes, not
    /// credited yet: those of the last day.
    async fn tell_deposits(&self, added: &AddedBridge) -> Result<(), Error> {
        let since = licash_store::now() - DAY;
        let untold: Vec<(Vec<u8>, i64)> = self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare(
                "SELECT hash, amount FROM bridge_top_ups
                 WHERE url = ?1 AND lock IS NULL AND created_at > ?2",
            )?;
            let rows = stmt.query_map(params![added.url, since], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        for (send, amount) in untold {
            let send: [u8; 32] = send.as_slice().try_into().map_err(crate::invalid)?;
            let done = self
                .sent_by_key(&send)?
                .is_some_and(|sent| sent.state == crate::State::Done);
            if done {
                self.tell_deposit(added, &send, crate::store::msat(amount))
                    .await?;
            }
        }
        Ok(())
    }

    /// Have the bridge at `url` pay `amount` out of the wallet's
    /// account there, in notes at its hub, its hub's fee on top out of the
    /// account too: what the wallet took of it, once paid.
    pub async fn withdraw_bridge(&self, url: &str, amount: Msat) -> Result<PaidOut, Error> {
        let added = self.bridge(url)?;
        // At the hubs the wallet uses, the bridge's first should the wallet
        // reach it at the URL the bridge does: the bridge pays at its own.
        let mut hubs: Vec<String> = (self.hubs()?.into_iter()).map(|(url, _)| url).collect();
        let first = self.hub_urls(&added.info.hub)?;
        hubs.sort_by_key(|url| !first.contains(url));
        let code = (self.payment_code(&hubs)?.licash)
            .ok_or_else(|| Error::Invalid("no Licash code: the wallet uses no hub".into()))?;
        let mut id = [0; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut id);
        let payout = Payout {
            id: hex::encode(id),
            amount,
            code: code.to_string(),
        };
        let paid: PaidOut = self
            .bridge_call(&added.url, &added.info, bridge::PAYOUT, &payout)
            .await?;
        // Kept by its hub too, for `collect_inbox`, should this fail.
        if let Some(payment) = &paid.payment {
            match self.receive(payment) {
                Ok(_) | Err(Error::AlreadyReceived) => {}
                Err(e) => tracing::warn!(url = %added.url, "a payout not taken yet: {e}"),
            }
        }
        Ok(paid)
    }

    /// What the rules of the bridge `added` top it up by now, and
    /// how many top-ups of the last day they counted: none if no rules, or
    /// above them, or a top-up of the last day is under way or not
    /// credited yet. Each counts unless it was given up before it was
    /// paid: its send, or the wallet's lock paying it in an earlier
    /// release, followed first if under way.
    async fn bridge_due(&self, added: &AddedBridge) -> Result<Option<(Msat, usize)>, Error> {
        let Some(rules) = added.rules else {
            return Ok(None);
        };
        self.tell_deposits(added).await?;
        let since = licash_store::now() - DAY;
        type Recent = (Vec<u8>, i64, Option<String>);
        let recent: Vec<Recent> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT hash, amount, lock FROM bridge_top_ups WHERE url = ?1 AND created_at > ?2",
            )?;
            let rows = stmt.query_map(params![added.url, since], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let account = self.bridge_account(&added.url).await?;
        let locks = self.locks()?;
        let mut spent = Msat::ZERO;
        for (hash, amount, told) in &recent {
            let hash: [u8; 32] = hash.as_slice().try_into().map_err(crate::invalid)?;
            if let Some(sent) = self.sent_by_key(&hash)? {
                match sent.state {
                    crate::State::Abandoned(_) => continue,
                    // Paid, not credited yet: told again next time.
                    _ if told.is_none() => return Ok(None),
                    _ => {}
                }
                spent = spent.saturating_add(crate::store::msat(*amount));
                continue;
            }
            let lock = locks.iter().find(|l| l.hash == hash).cloned();
            let lock = match lock {
                Some(l) if matches!(l.state, LockState::Requested | LockState::Locked) => {
                    Some(self.follow_lock(&l.id).await.unwrap_or(l))
                }
                lock => lock,
            };
            match lock.map(|l| l.state) {
                Some(
                    LockState::Refunded
                    | LockState::Abandoned(_)
                    | LockState::Refused(_)
                    | LockState::Voided(_),
                ) => continue,
                Some(LockState::Requested | LockState::Locked) => return Ok(None),
                Some(LockState::Paid(_)) => {
                    let hash = hex::encode(hash);
                    let crediting = account
                        .activity
                        .iter()
                        .any(|a| a.hash == hash && a.state == State::Pending);
                    if crediting {
                        return Ok(None);
                    }
                }
                // Being paid by another process, or stopped before it was
                // sent: counted.
                None => {}
            }
            spent = spent.saturating_add(crate::store::msat(*amount));
        }
        // Payments under way are as good as spent.
        let balance = Msat::from_msat(account.balance);
        if balance >= rules.below {
            return Ok(None);
        }
        let mut amount = rules.up_to - balance;
        amount = amount.min(rules.daily.saturating_sub(spent));
        if let Some(max) = added.info.max_balance {
            amount = amount.min(Msat::from_msat(max).saturating_sub(balance));
        }
        Ok((!amount.is_zero()).then_some((amount, recent.len())))
    }

    /// Top up each bridge whose rules say so ([`BridgeRules`]), as
    /// [`Wallet::top_up_bridge`]: what each top-up came to, by bridge.
    pub async fn top_up_bridges(&self) -> Result<Vec<(String, Result<BridgeTopUp, Error>)>, Error> {
        let bridges = self.bridges()?;
        let mut done = Vec::new();
        for added in bridges.iter().filter(|b| b.rules.is_some()) {
            let topped = match self.bridge_due(added).await {
                Ok(Some((amount, recent))) => {
                    let max_fee = added.rules.and_then(|r| r.max_fee);
                    self.top_up(added, amount, max_fee, Some(recent)).await
                }
                Ok(None) => continue,
                Err(e) => Err(e),
            };
            done.push((added.url.clone(), topped));
        }
        Ok(done)
    }
}

/// The Nostr public key `key`, an npub (NIP-19) or 64 hex digits, in hex.
pub fn nostr_key_hex(key: &str) -> Result<String, Error> {
    let key = key.trim();
    if key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(key.to_ascii_lowercase());
    }
    match bitcoin::bech32::decode(key) {
        Ok((hrp, bytes)) if hrp.as_str() == "npub" && bytes.len() == 32 => Ok(hex::encode(bytes)),
        _ => Err(Error::Invalid(
            "a Nostr public key: an npub, or 64 hex digits".into(),
        )),
    }
}

/// The Nostr public key `hex`, 64 hex digits, as an npub (NIP-19); none if
/// it is not that.
pub fn npub(hex: &str) -> Option<String> {
    let bytes: [u8; 32] = hex::decode(hex).ok()?.try_into().ok()?;
    let hrp = bitcoin::bech32::Hrp::parse("npub").ok()?;
    bitcoin::bech32::encode::<bitcoin::bech32::Bech32>(hrp, &bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::{nostr_key_hex, npub, plain_http};

    #[test]
    fn a_nostr_key_is_an_npub_or_hex_and_shown_as_an_npub() {
        let hex = "3bf0c63fcb93463407af97a5e5ee64fa883d107ef9e558472c4eb9aaaefa459d";
        let npub_of = "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6";
        assert_eq!(npub(hex).as_deref(), Some(npub_of));
        assert_eq!(nostr_key_hex(npub_of).unwrap(), hex);
        assert_eq!(
            nostr_key_hex(&format!(" {} ", hex.to_uppercase())).unwrap(),
            hex
        );
        let nsec = bitcoin::bech32::encode::<bitcoin::bech32::Bech32>(
            bitcoin::bech32::Hrp::parse("nsec").unwrap(),
            &hex::decode(hex).unwrap(),
        )
        .unwrap();
        for not in [
            "",
            "  ",
            "npub1nothing",
            &hex[2..],
            &format!("{hex}00"),
            &nsec,
        ] {
            assert!(nostr_key_hex(not).is_err(), "{not:?}");
        }
        assert_eq!(npub("not hex"), None);
        assert_eq!(npub(&hex[2..]), None);
    }

    #[test]
    fn plain_http_is_that_across_a_network() {
        for plain in [
            "http://bridge.test",
            "http://10.0.2.2:8090",
            "http://127.evil.example/x",
            "http://example.onion.evil.test",
        ] {
            assert!(plain_http(plain), "{plain}");
        }
        for not in [
            "https://bridge.test",
            "http://abc.onion",
            "http://ABC.ONION:80/path",
            "http://127.0.0.1:8090",
            "http://localhost:8090",
            "http://[::1]:8090",
        ] {
            assert!(!plain_http(not), "{not}");
        }
    }
}
