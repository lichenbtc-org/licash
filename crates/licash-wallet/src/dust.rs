//! Dust donations: a balance too small to pay out, given to the one that
//! holds it, so that a wallet can be emptied.
//!
//! At a hub ([`Wallet::donate_dust`]) it is a spend of the notes left to
//! the hub's own address, nothing paid, the whole of them the fee: which the
//! hub takes below its fee ([`licash_api::FEATURE_DUST_DONATIONS`]), so no
//! fee is paid on top, and which it records as income. At a bridge
//! ([`Wallet::donate_bridge_dust`]) it is a request to give the account's
//! whole balance to the operator, kept in the wallet's file before it is
//! made so that an answer that never came is asked again, as the same
//! donation.

use licash::amount::Msat;
use licash_api::{
    bridge::{self, DustDonated, DustDonation},
    DUST_DONATION_MOST, FEATURE_DUST_DONATIONS,
};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    bridges::{stored, AddedBridge},
    hub_url, in_lane,
    selection::Selection,
    Balance, Error, Lane, Sending, Transport, Wallet, MAX_INPUTS,
};

/// The most spends one donation to a hub makes: of at most [`MAX_INPUTS`]
/// notes each, of one keyset.
const MOST_BATCHES: usize = 8;

/// The dust donations to bridges: its own component, which a wallet that
/// never donated has not made.
const COMPONENT: &str = "bridge-dust";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- The donations asked of a bridge, recorded before asking: by the id the
-- bridge knows each by, the amount in millisatoshis, and when each was made
-- or refused. Neither: not known yet.
CREATE TABLE bridge_dust (
    id BLOB PRIMARY KEY,
    url TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount > 0),
    created_at INTEGER NOT NULL,
    done_at INTEGER,
    failed_at INTEGER
) STRICT;
";

/// A hub's balance the wallet can donate ([`Wallet::donate_dust`]): all it
/// holds there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubDust {
    pub hub: String,
    pub amount: Msat,
}

/// Where a donation to a bridge stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DustState {
    /// Asked, the answer not known: [`Wallet::settle_bridge_dust`] asks again.
    Pending,
    /// Made: debited from the account.
    Done,
    /// Refused, and not made.
    Failed,
}

/// A donation to a bridge's operator ([`Wallet::donate_bridge_dust`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeDust {
    /// The id the bridge knows it by, in hex.
    pub id: String,
    pub url: String,
    pub amount: Msat,
    pub created_at: i64,
    pub state: DustState,
}

fn writable(tx: &Connection) -> Result<(), Error> {
    match licash_store::component_version(tx, COMPONENT).map_err(stored)? {
        Some(VERSION) => Ok(()),
        Some(_) => Err(Error::Invalid(
            "bridge donations, the wallet's file keeping them as a later version does".into(),
        )),
        None => licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored),
    }
}

fn readable(c: &Connection) -> Result<bool, Error> {
    Ok(licash_store::component_version(c, COMPONENT).map_err(stored)? == Some(VERSION))
}

type Row = (Vec<u8>, String, i64, i64, Option<i64>, Option<i64>);

fn donation((id, url, amount, created_at, done, failed): Row) -> BridgeDust {
    BridgeDust {
        id: hex::encode(id),
        url,
        amount: crate::msat(amount),
        created_at,
        state: match (done, failed) {
            (Some(_), _) => DustState::Done,
            (None, Some(_)) => DustState::Failed,
            (None, None) => DustState::Pending,
        },
    }
}

const COLUMNS: &str = "SELECT id, url, amount, created_at, done_at, failed_at FROM bridge_dust";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
    ))
}

/// Dust at a hub.
impl<T: Transport> Wallet<T> {
    /// What the wallet holds at each hub it added and could only donate:
    /// the hub takes donations, and charges (as the wallet agreed) more
    /// than all of it, so that paying all of it to a Licash code would
    /// deliver nothing; it is no more than [`DUST_DONATION_MOST`], and
    /// nothing is under way there. Nothing for a hub whose fees rose past
    /// those agreed.
    pub fn hub_dust(&self) -> Result<Vec<HubDust>, Error> {
        let balances = self.balance()?;
        let mut found = Vec::new();
        for (url, info) in self.hubs()? {
            let Some(held) = balances.iter().find(|b| b.hub == url) else {
                continue;
            };
            if let Some(amount) = self.dust_at(&url, &info, held)? {
                found.push(HubDust { hub: url, amount });
            }
        }
        Ok(found)
    }

    fn dust_at(
        &self,
        url: &str,
        info: &licash_api::Info,
        held: &Balance,
    ) -> Result<Option<Msat>, Error> {
        let takes = info.features.iter().any(|f| f == FEATURE_DUST_DONATIONS);
        if !takes || !held.pending.is_zero() || held.available.is_zero() {
            return Ok(None);
        }
        let (hub, _) = self.hub(url)?;
        let fees = match self.agreed_fees(hub, url, info) {
            Ok(fees) => fees,
            Err(Error::FeesRaised { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let least = fees
            .spending()
            .at_least(self.keeping_fee(info))
            .due(1)
            .min(DUST_DONATION_MOST);
        Ok((held.available <= least).then_some(held.available))
    }

    /// Give the hub at `url` all the wallet holds there, `amount`: as many
    /// spends of its notes to the hub's own address, none paid, their value
    /// the fee, as that takes (at most [`MAX_INPUTS`] notes each). The ids
    /// of the payments, in hex, each [`crate::Sent::dust_donation`].
    ///
    /// Refused as [`Error::Invalid`], nothing spent, unless `amount` is
    /// what [`Wallet::hub_dust`] says of the hub now. On an error, the
    /// first, the spends before it stand, and one that did not finish is
    /// finished by [`Wallet::resume`].
    pub async fn donate_dust(&self, url: &str, amount: Msat) -> Result<Vec<String>, Error> {
        let url = hub_url(url)?;
        // Apart from what else the wallet asks of the hub.
        in_lane(Lane::Fresh, self.donate_dust_at(&url, amount)).await
    }

    async fn donate_dust_at(&self, url: &str, amount: Msat) -> Result<Vec<String>, Error> {
        let urls = self.hub_urls(url)?;
        let offered = self.hub_dust()?.into_iter().find(|d| urls.contains(&d.hub));
        if offered.is_none_or(|d| d.amount != amount) {
            return Err(Error::Invalid(format!(
                "{amount} is not the dust the wallet holds at {url} to donate"
            )));
        }
        let (hub, info) = self.hub(url)?;
        let mut ids = Vec::new();
        for _ in 0..MOST_BATCHES {
            let Some((keyset, notes)) = self.most_valuable(hub)? else {
                break;
            };
            let total = notes.iter().map(|n| n.0).sum::<Msat>();
            let selection = Selection {
                inputs: notes.iter().map(|n| n.1).collect(),
                total,
                amount: Msat::ZERO,
                fee: total,
            };
            let sending = Sending {
                payee: info.address,
                amount: Msat::ZERO,
                delivered: None,
                key: None,
                note: None,
                maintenance: false,
            };
            let parts = vec![(info.address, Msat::ZERO)];
            let paid = self
                .start(url, hub, &info, keyset, selection, parts, sending)
                .await?;
            ids.push(paid.id);
        }
        Ok(ids)
    }

    /// The notes of one keyset of `hub` the wallet can spend, the largest
    /// first, at most [`MAX_INPUTS`]: none if it has none.
    #[allow(clippy::type_complexity)]
    fn most_valuable(
        &self,
        hub: i64,
    ) -> Result<Option<(licash::note::Keyset, Vec<(Msat, [u8; 64])>)>, Error> {
        for keyset in self.keysets(hub)? {
            let mut notes = self.spendable(&keyset)?;
            if !notes.is_empty() {
                notes.sort_by_key(|&(amount, id)| (std::cmp::Reverse(amount), id));
                notes.truncate(MAX_INPUTS);
                return Ok(Some((keyset, notes)));
            }
        }
        Ok(None)
    }
}

/// Dust at bridges.
impl<T: Transport> Wallet<T> {
    /// The donations to bridges, newest first: none asked of the network.
    pub fn bridge_dust(&self) -> Result<Vec<BridgeDust>, Error> {
        let rows: Vec<Row> = self.store.read(|c| {
            if !readable(c)? {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare(&format!("{COLUMNS} ORDER BY created_at DESC, rowid DESC"))?;
            let rows = stmt.query_map([], row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        Ok(rows.into_iter().map(donation).collect())
    }

    /// Give the operator of the bridge at `url` the whole of the wallet's
    /// account there, `amount`, no fee: made once, however often asked
    /// after an answer that did not come.
    ///
    /// Refused as [`Error::Invalid`], nothing asked, unless the account
    /// offers exactly `amount` as dust now ([`bridge::Account::dust`]):
    /// a bridge that says nothing of it is never asked. The donation is
    /// kept before it is asked; if the bridge cannot be reached the error
    /// is that, and it stays [`DustState::Pending`] for
    /// [`Wallet::settle_bridge_dust`]. One the bridge refuses is
    /// [`DustState::Failed`], and its refusal the error.
    pub async fn donate_bridge_dust(&self, url: &str, amount: Msat) -> Result<BridgeDust, Error> {
        let added = self.bridge(url)?;
        self.settle_bridge_dust(Some(&added.url)).await?;
        let account = self.bridge_account(&added.url).await?;
        if amount.is_zero() || account.dust != Some(amount.msat()) {
            return Err(Error::Invalid(format!(
                "{amount} is not the dust the account at {} offers to donate",
                added.url
            )));
        }
        let mut id = [0; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut id);
        self.store.write(|tx| {
            writable(tx)?;
            tx.execute(
                "INSERT INTO bridge_dust (id, url, amount, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, added.url, crate::sql(amount)?, crate::now()],
            )?;
            Ok(())
        })?;
        self.ask_dust(&added, &id, amount).await?;
        self.bridge_dust_by(&id)
    }

    /// Ask again each donation to a bridge, of the one at `url` or each
    /// added, whose answer is not known: with the same id and amount, so
    /// that one the bridge made is not made twice, and one it did not make
    /// is made only if the account is still exactly that. A bridge that
    /// does not answer is left for the next time; it is no error.
    pub async fn settle_bridge_dust(&self, url: Option<&str>) -> Result<(), Error> {
        let only = url.map(|url| self.bridge(url)).transpose()?.map(|b| b.url);
        let pending: Vec<BridgeDust> = self
            .bridge_dust()?
            .into_iter()
            .filter(|d| d.state == DustState::Pending)
            .filter(|d| only.as_ref().is_none_or(|url| *url == d.url))
            .collect();
        for dust in pending {
            let Ok(added) = self.bridge(&dust.url) else {
                continue;
            };
            let mut id = [0; 32];
            hex::decode_to_slice(&dust.id, &mut id).map_err(crate::invalid)?;
            if let Err(e) = self.ask_dust(&added, &id, dust.amount).await {
                tracing::info!(url = %dust.url, %e, "a donation stays as it is for now");
            }
        }
        Ok(())
    }

    fn bridge_dust_by(&self, id: &[u8; 32]) -> Result<BridgeDust, Error> {
        let found: Option<Row> = self.store.read(|c| {
            Ok(c.query_row(&format!("{COLUMNS} WHERE id = ?1"), [id], row)
                .optional()?)
        })?;
        found
            .map(donation)
            .ok_or_else(|| Error::Setup("a donation kept, not found".into()))
    }

    /// Ask the bridge for the donation `id` of `amount`, and keep what it
    /// answers: made, or refused and not in the account's activity;
    /// unanswered, it stays as it is and the error is returned.
    async fn ask_dust(
        &self,
        added: &AddedBridge,
        id: &[u8; 32],
        amount: Msat,
    ) -> Result<(), Error> {
        let ask = DustDonation {
            id: hex::encode(id),
            amount,
        };
        let asked: Result<DustDonated, Error> = self
            .bridge_call(&added.url, &added.info, bridge::DUST_DONATION, &ask)
            .await;
        let refused = match asked {
            Ok(_) => return self.keep_dust(id, true),
            Err(e @ Error::Unavailable { .. }) => return Err(e),
            Err(e) => e,
        };
        let account = self.bridge_account(&added.url).await?;
        let made = account
            .activity
            .iter()
            .any(|a| a.dust_donation && a.hash == ask.id);
        self.keep_dust(id, made)?;
        match made {
            true => Ok(()),
            false => Err(refused),
        }
    }

    fn keep_dust(&self, id: &[u8; 32], made: bool) -> Result<(), Error> {
        let column = if made { "done_at" } else { "failed_at" };
        self.store.write(|tx| {
            tx.execute(
                &format!(
                    "UPDATE bridge_dust SET {column} = ?2
                     WHERE id = ?1 AND done_at IS NULL AND failed_at IS NULL"
                ),
                params![id, crate::now()],
            )?;
            Ok(())
        })
    }
}
