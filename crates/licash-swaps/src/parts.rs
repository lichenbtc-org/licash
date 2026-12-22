//! Swaps paid by several locks ([`licash_api::swaps::Request::parts`], and
//! the same of [`licash_api::swaps::LightningRequest::parts`] and
//! [`licash_api::swaps::ChainRequest::parts`]).
//!
//! The first lock of a swap is its row's in `provider_swaps`, as for any
//! swap: its id is the swap's. The locks beside it, each at a hub of its
//! own, are rows of `provider_parts`, recorded in the transaction that
//! records the swap, and every take of the swap holds the [`Hold`] of each
//! lock's id. The provider makes one lock at `to` and, once the client has
//! claimed it, claims every part with the secret that claim shows: the
//! first's, and the others' shifted by their tweaks if the locks are
//! points. Each part's outcome is recorded as it ends, so a provider
//! stopped between two claims makes the other; the swap is done once every
//! part is claimed, and lost if any is refused for good.
//!
//! A swap that failed before it made its lock leaves every part for its
//! client to have released ([`Provider::release`]).
//!
//! An invoice or a payout paid by several locks is the same, but for what
//! its first lock's row says: the provider pays the invoice or funds the
//! coin once, and once that shows the preimage claims every part with it.
//! All the parts are hash locks under the invoice's or the coin's hash,
//! and a part with a tweak is declined. A swap of either that failed before
//! its payment started or its coin was funded leaves every part to be
//! released, as one lock.

use licash::{address::Address, amount::Msat, crypto::ScalarBytes};
use licash_api::{swaps::Part, Problem};
use licash_wallet::{Incoming, Transport};
use rusqlite::{params, Connection, Transaction};

use crate::{declined, refused, store, unavailable, Error, Hold, Provider, Row, Tweaked};

/// A lock beside the first of a swap, as the provider checked it.
pub(crate) struct Beside {
    /// The URL of its hub.
    pub(crate) hub: String,
    pub(crate) key: [u8; 32],
    pub(crate) paid: Msat,
    pub(crate) expiry: u32,
    /// The height its hub scanned to.
    pub(crate) height: u32,
    pub(crate) tweak: Option<ScalarBytes>,
}

/// Where the provider's claim of a part stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    Open,
    Claimed,
    Lost,
}

impl Claim {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Claimed => "claimed",
            Self::Lost => "lost",
        }
    }

    fn parse(name: &str) -> rusqlite::Result<Self> {
        Ok(match name {
            "open" => Self::Open,
            "claimed" => Self::Claimed,
            "lost" => Self::Lost,
            _ => return Err(rusqlite::Error::InvalidQuery),
        })
    }
}

/// A lock beside the first of a swap, as recorded.
pub(crate) struct Stored {
    pub(crate) idx: u32,
    pub(crate) hub: String,
    pub(crate) lock: [u8; 32],
    pub(crate) expiry: u32,
    pub(crate) tweak: Option<ScalarBytes>,
    pub(crate) state: Claim,
}

impl Stored {
    /// The scalar paying this part, from `first`, the one paying the
    /// swap's first lock: the same for hash locks, `e` more for points.
    pub(crate) fn secret(&self, first: &[u8; 32]) -> Result<[u8; 32], Error> {
        let Some(tweak) = &self.tweak else {
            return Ok(*first);
        };
        let invalid =
            |what: &str| licash_wallet::Error::Invalid(format!("the {what} is no scalar"));
        let s = ScalarBytes(*first)
            .to_scalar()
            .map_err(|_| invalid("scalar revealed"))?;
        let e = tweak.to_scalar().map_err(|_| invalid("tweak recorded"))?;
        Ok(ScalarBytes::from_scalar(&(s + e)).0)
    }
}

/// The ids of the locks of `all`, a request's first and its parts:
/// declined if one pays it twice.
pub(crate) fn keys(all: &[Part]) -> Result<Vec<[u8; 32]>, Problem> {
    let mut keys = Vec::new();
    for part in all {
        let key = *part.lock()?.as_bytes();
        if keys.contains(&key) {
            return Err(declined("a lock pays a swap once"));
        }
        keys.push(key);
    }
    Ok(keys)
}

/// Whether a swap or a part of one holds the lock `id`, or a part of
/// `beside` is the lock of a swap: why it is declined if so.
pub(crate) fn taken(
    c: &Connection,
    id: &[u8; 32],
    beside: &[[u8; 32]],
) -> Result<Option<&'static str>, Error> {
    let part = |key: &[u8; 32]| -> Result<bool, Error> {
        Ok(c.prepare("SELECT 1 FROM provider_parts WHERE lock = ?1")?
            .exists([key])?)
    };
    if part(id)? {
        return Ok(Some("this lock is a part of another swap"));
    }
    for key in beside {
        let swap = c
            .prepare("SELECT 1 FROM provider_swaps WHERE id = ?1")?
            .exists([key])?
            && !crate::ptlc::hidden(c, key)?;
        if swap || part(key)? {
            return Ok(Some("a lock of this swap is in another swap"));
        }
    }
    Ok(None)
}

/// Record `beside` as the parts of the swap `id`, by their positions.
pub(crate) fn record(tx: &Transaction<'_>, id: &[u8; 32], beside: &[Beside]) -> Result<(), Error> {
    for (idx, part) in (1..).zip(beside) {
        tx.execute(
            "INSERT INTO provider_parts (id, idx, hub, lock, paid, expiry_from_height, tweak)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                idx,
                part.hub,
                part.key,
                store::sql_msat(part.paid)?,
                part.expiry,
                part.tweak.map(|t| t.0),
            ],
        )?;
    }
    Ok(())
}

/// Counted at `urls` among what the provider is owed: what the parts at
/// those hubs of the swaps under way pay.
pub(crate) fn owed(c: &Connection, listed: &str) -> Result<Msat, Error> {
    Ok(c.query_row(
        "SELECT coalesce(sum(p.paid), 0) FROM provider_parts p
         JOIN provider_swaps s ON s.id = p.id
         WHERE s.state IN ('accepted', 'locked', 'paid')
            AND p.hub IN (SELECT value FROM json_each(?1))",
        [listed],
        |r| r.get(0).map(store::msat),
    )?)
}

/// The hubs, by URL, of the `parts` beside the first lock, in order: each
/// one the provider swaps from, other than those of `apart` (the first's
/// and the provider's own) and the others.
pub(crate) fn beside_hubs<'a>(
    parts: &[Part],
    at: impl Fn(&Address) -> Option<&'a str>,
    apart: &[&str],
) -> Result<Vec<&'a str>, Problem> {
    let mut urls: Vec<&str> = Vec::new();
    for part in parts {
        let Some(url) = at(&part.from) else {
            return Err(declined("no swaps from this hub"));
        };
        if apart.contains(&url) || urls.contains(&url) {
            return Err(declined("each lock of a swap is at a hub of its own"));
        }
        urls.push(url);
    }
    Ok(urls)
}

/// What the locks of a swap pay together, as their hubs hold them.
pub(crate) struct Pooled {
    pub(crate) paid: Msat,
    /// The soonest expiry of any.
    pub(crate) expiry: u32,
    /// The highest height any hub scanned to.
    pub(crate) height: u32,
}

impl Pooled {
    /// The first lock `first` with the locks `beside`.
    pub(crate) fn of(first: &Incoming, beside: &[Beside]) -> Self {
        Self {
            paid: (beside.iter()).fold(first.amount, |sum, part| sum.saturating_add(part.paid)),
            expiry: (beside.iter())
                .map(|part| part.expiry)
                .fold(first.expiry, u32::min),
            height: (beside.iter())
                .map(|part| part.height)
                .fold(first.height, u32::max),
        }
    }
}

impl<T: Transport> Provider<T> {
    /// The locks `parts` beside the first, at `urls`, as their hubs hold
    /// them, checked against `first`, the request's own: each unsettled
    /// and paying the provider, of the first's kind, under its hash or a
    /// point it exceeds the first's by its tweak.
    pub(crate) async fn check_beside(
        &self,
        parts: &[Part],
        urls: &[&str],
        first: &Incoming,
    ) -> Result<Vec<Beside>, Problem> {
        let mut seen: Vec<ScalarBytes> = Vec::new();
        let mut checked = Vec::new();
        for (part, url) in parts.iter().zip(urls) {
            let key = *part.lock()?.as_bytes();
            let tweak = part.tweak()?;
            let incoming = self.incoming(url, &key).await?;
            if incoming.settled.is_some() || incoming.preimage.is_some() {
                return Err(declined("a lock is settled"));
            }
            match (first.point, incoming.point, tweak) {
                (None, None, None) if incoming.hash == first.hash => {}
                (None, None, None) => return Err(declined("the locks are not under one hash")),
                (None, _, Some(_)) => return Err(declined("a hash lock has no tweak")),
                (Some(from), Some(point), Some(tweak)) => {
                    let info = self.wallet.add_hub(url).await.map_err(refused)?;
                    if !info
                        .features
                        .iter()
                        .any(|f| f == licash_api::FEATURE_POINT_LOCKS)
                    {
                        return Err(declined(format!("hub {url} names no point locks")));
                    }
                    let shifted = Tweaked::of(&licash::crypto::Point(from), &tweak)?;
                    if shifted.to.0 != point {
                        return Err(declined("a lock's point is not the first's plus its tweak"));
                    }
                    if seen.contains(&tweak) {
                        return Err(declined("two locks are under one point"));
                    }
                    seen.push(tweak);
                }
                (Some(_), _, None) => {
                    return Err(declined("a point lock is swapped with its tweak"))
                }
                _ => return Err(declined("the locks are not of one kind")),
            }
            checked.push(Beside {
                hub: (*url).to_owned(),
                key,
                paid: incoming.amount,
                expiry: incoming.expiry,
                height: incoming.height,
                tweak,
            });
        }
        Ok(checked)
    }

    /// Take the [`Hold`] of each lock `keys`, the swap's own first, in
    /// order of id, or none: a swap of one of them is under way. Declined
    /// if one is in another swap already, as its first lock or a part.
    pub(crate) fn hold_all(&self, keys: &[[u8; 32]]) -> Result<Vec<Hold<'_>>, Problem> {
        let mut sorted = keys.to_vec();
        sorted.sort_unstable();
        let holds = sorted
            .into_iter()
            .map(|key| Hold::take(&self.busy, key))
            .collect::<Option<_>>()
            .ok_or_else(|| unavailable("the swap is under way"))?;
        let found = self.store.read(|c| taken(c, &keys[0], &keys[1..]));
        match found.map_err(unavailable)? {
            Some(why) => Err(declined(why)),
            None => Ok(holds),
        }
    }

    /// The locks beside the first of the swap `id`, in order.
    pub(crate) fn stored_parts(&self, id: &[u8; 32]) -> Result<Vec<Stored>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT idx, hub, lock, expiry_from_height, tweak, state FROM provider_parts
                 WHERE id = ?1 ORDER BY idx",
            )?;
            let rows = stmt.query_map([id], |r| {
                Ok(Stored {
                    idx: r.get(0)?,
                    hub: r.get(1)?,
                    lock: r.get(2)?,
                    expiry: r.get(3)?,
                    tweak: r.get::<_, Option<[u8; 32]>>(4)?.map(ScalarBytes),
                    state: Claim::parse(&r.get::<_, String>(5)?)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Record how the claim of the part `idx` of the swap `id` ended.
    pub(crate) fn end_part(&self, id: &[u8; 32], idx: u32, to: Claim) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.execute(
                "UPDATE provider_parts SET state = ?3 WHERE id = ?1 AND idx = ?2 AND state = 'open'",
                params![id, idx, to.name()],
            )?;
            Ok(())
        })
    }

    /// Whether the swap `id` is paid beside its first lock by the locks
    /// `parts` names, no more and no other.
    pub(crate) fn same_parts(
        &self,
        id: &[u8; 32],
        parts: &[Part],
        address: impl Fn(&str) -> Option<Address>,
    ) -> Result<bool, Problem> {
        let stored = self.stored_parts(id).map_err(unavailable)?;
        if stored.len() != parts.len() {
            return Ok(false);
        }
        for (stored, part) in stored.iter().zip(parts) {
            let same = address(&stored.hub) == Some(part.from)
                && part.lock()?.as_bytes() == &stored.lock
                && part.tweak()? == stored.tweak;
            if !same {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The hub and the expiry of the lock of the swap `row` that expires
    /// soonest, the first or a part, the first of those expiring together:
    /// the one its outgoing leg is timed before.
    pub(crate) fn soonest_lock(&self, row: &Row) -> Result<(String, u32), Error> {
        let mut soonest = (row.from.clone(), row.expiry_from);
        for part in self.stored_parts(&row.id)? {
            if part.expiry < soonest.1 {
                soonest = (part.hub, part.expiry);
            }
        }
        Ok(soonest)
    }

    /// The swap of the lock `key`, whether as the first lock or a part.
    pub(crate) fn swap_of_lock(&self, key: &[u8; 32]) -> Result<Option<Row>, Error> {
        if let Some(row) = self.row(key)? {
            return Ok(Some(row));
        }
        let owner: Option<[u8; 32]> = self.store.read(|c| {
            use rusqlite::OptionalExtension;
            Ok(c.query_row(
                "SELECT id FROM provider_parts WHERE lock = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        match owner {
            Some(id) => self.row(&id),
            None => Ok(None),
        }
    }
}
