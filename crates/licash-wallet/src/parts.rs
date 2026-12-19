//! Payments to a swap provider paid from several hubs at once: a swap of
//! notes, an invoice paid through it, or a payout on Bitcoin, when no hub
//! the wallet holds notes at covers it alone.
//!
//! The wallet locks to the provider at each hub chosen ([`plan`]), all
//! under the one hash of the payment (an invoice's or a payout's), or, of a
//! swap of notes, each under a point of its own: the first lock's point `T`
//! and `T + e·G` for each lock beside it, `e` its recorded tweak. It asks the provider once, naming
//! every lock ([`licash_api::swaps::Request::parts`]), and the provider
//! claims all of them or none. The first lock is the payment's own: its id
//! names the payment to the provider, and the wallet records the locks beside
//! it in `lock_parts` in the transaction that records the payment and every
//! lock, before any is sent. Splitting is of a provider naming
//! [`FEATURE_PARTS`] only, and only when no single hub covers.
//!
//! A payment that fails before the provider made its outgoing leg (a lock
//! refused or given up, the provider declining it) has every lock still
//! waiting released at once ([`Wallet::release_parts`]), each refunded at its
//! expiry otherwise.

use licash::{amount::Msat, crypto::ScalarBytes, spend::ProposalId};
use licash_api::{
    swaps::{self, FEATURE_PARTS, MAX_PARTS},
    Info,
};
use rusqlite::{params, Transaction};

use crate::{Error, Lock, LockState, Transport, Wallet};

/// A hub the wallet may lock notes to a provider at.
pub(crate) struct Source {
    pub(crate) url: String,
    pub(crate) hub: i64,
    pub(crate) info: Info,
    /// What a lock there may pay the provider: the notes held beyond the
    /// hub's fee for the lock, within what the provider takes there.
    pub(crate) room: Msat,
}

/// The hubs `rooms` (of the sources, in order) and amounts of the locks
/// paying `total`, as the indexes into `rooms`. The one hub of the most room
/// if it covers `total`; else, if `parts`, the fewest hubs that do together,
/// those of the most room first, each locking what it can until the rest
/// fits the last. Else, as when `parts` is false or the hubs together do not
/// cover it, the hub of the most room alone, which then fails as a lock too
/// large for the notes held does: empty only if there is no hub.
pub(crate) fn plan(total: Msat, rooms: &[Msat], parts: bool) -> Vec<(usize, Msat)> {
    let mut order: Vec<usize> = (0..rooms.len()).collect();
    order.sort_by(|a, b| rooms[*b].cmp(&rooms[*a]).then(a.cmp(b)));
    let Some(&largest) = order.first() else {
        return Vec::new();
    };
    let alone = vec![(largest, total)];
    if rooms[largest] >= total || !parts {
        return alone;
    }
    let (mut left, mut split) = (total, Vec::new());
    for i in order {
        let take = rooms[i].min(left);
        if take.is_zero() {
            break;
        }
        split.push((i, take));
        left = left.saturating_sub(take);
        if left.is_zero() {
            break;
        }
    }
    match left.is_zero() && split.len() <= MAX_PARTS {
        true => split,
        false => alone,
    }
}

/// A lock beside the first of a payment, as recorded.
pub(crate) struct Beside {
    pub(crate) id: ProposalId,
    /// The URL of its hub.
    pub(crate) url: String,
    /// Of a swap of point locks, the scalar its point exceeds the first's by.
    pub(crate) tweak: Option<[u8; 32]>,
}

/// Record `parts`, the locks by their ids and tweaks, beside the lock
/// `first`, by their positions.
pub(crate) fn record(
    tx: &Transaction<'_>,
    first: &ProposalId,
    parts: &[(ProposalId, Option<[u8; 32]>)],
) -> Result<(), Error> {
    for (idx, (id, tweak)) in (1..).zip(parts) {
        tx.execute(
            "INSERT INTO lock_parts (first, idx, lock, tweak) VALUES (?1, ?2, ?3, ?4)",
            params![first.as_bytes(), idx, id.as_bytes(), tweak],
        )?;
    }
    Ok(())
}

impl<T: Transport> Wallet<T> {
    /// The hubs the wallet may pay the provider saying `offer` from, other
    /// than hub `except`: those it holds notes at and the provider takes
    /// locks at, as they say of themselves now.
    pub(crate) async fn source_hubs(
        &self,
        offer: &swaps::Info,
        except: i64,
    ) -> Result<Vec<Source>, Error> {
        let held = self.balance()?;
        let funded = self.hubs()?.into_iter().filter_map(|(url, _)| {
            let balance = held
                .iter()
                .find(|b| b.hub == url && !b.available.is_zero())?;
            Some((url, balance.available))
        });
        let mut asked =
            crate::each_at_most(4, funded.enumerate(), |(i, (url, available))| async move {
                let answer = self.refresh_info(&url).await;
                Ok::<_, Error>((i, url, available, answer))
            })
            .await?;
        asked.sort_unstable_by_key(|(i, ..)| *i);
        let mut sources = Vec::new();
        for (_, url, available, answer) in asked {
            let Ok((hub, info)) = answer else {
                continue;
            };
            let at = offer.hub(&info.address);
            if hub == except || info.locks.is_none() || offer.address == info.address {
                continue;
            }
            let (Some(at), Ok(fees)) = (at, self.agreed_fees(hub, &url, &info)) else {
                continue;
            };
            let room = available.saturating_sub(fees.locking().due(2));
            let room = at.takes.map_or(room, |takes| room.min(takes));
            sources.push(Source {
                url,
                hub,
                info,
                room,
            });
        }
        Ok(sources)
    }

    /// The hubs and amounts of the locks paying `total` to the provider
    /// saying `offer`, from hubs other than `except` ([`plan`]), each
    /// source's `room` the amount of its lock.
    pub(crate) async fn plan_sources(
        &self,
        offer: &swaps::Info,
        except: i64,
        total: Msat,
    ) -> Result<Vec<Source>, Error> {
        let mut sources = self.source_hubs(offer, except).await?;
        let rooms: Vec<Msat> = sources.iter().map(|s| s.room).collect();
        let parts = offer.features.iter().any(|f| f == FEATURE_PARTS);
        let chosen = plan(total, &rooms, parts);
        if chosen.is_empty() {
            return Err(Error::Insufficient {
                needed: total,
                available: Msat::ZERO,
            });
        }
        let mut taken: Vec<Option<Source>> = sources.drain(..).map(Some).collect();
        Ok(chosen
            .into_iter()
            .filter_map(|(i, amount)| {
                taken[i].take().map(|mut source| {
                    source.room = amount;
                    source
                })
            })
            .collect())
    }

    /// The locks beside the first lock `first`, in order.
    pub(crate) fn lock_parts(&self, first: &ProposalId) -> Result<Vec<Beside>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT p.lock, r.url, p.tweak FROM lock_parts p
                 JOIN locks l ON l.id = p.lock JOIN reach r ON r.hub = l.hub
                 WHERE p.first = ?1 ORDER BY p.idx",
            )?;
            let rows = stmt.query_map([first.as_bytes()], |r| {
                Ok(Beside {
                    id: ProposalId::from_bytes(r.get(0)?),
                    url: r.get(1)?,
                    tweak: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The locks beside the first lock `first`, as a provider's request
    /// names them.
    pub(crate) fn part_requests(&self, first: &ProposalId) -> Result<Vec<swaps::Part>, Error> {
        let mut parts = Vec::new();
        for beside in self.lock_parts(first)? {
            let (_, info) = self.hub(&beside.url)?;
            let part = swaps::Part::new(&info.address, &beside.id);
            parts.push(match beside.tweak {
                Some(tweak) => part.tweaked(&ScalarBytes(tweak)),
                None => part,
            });
        }
        Ok(parts)
    }

    /// Take each lock beside `first` on, until certified: [`Error::Pending`]
    /// while one waits, [`Error::Refused`] or [`Error::Abandoned`] if a
    /// hub refused one or it was given up, and [`Error::Abandoned`] if one
    /// was refunded: the provider is to be asked only once every lock is
    /// certified.
    pub(crate) async fn advance_parts(&self, first: &ProposalId) -> Result<(), Error> {
        let mut waiting = None;
        for beside in self.lock_parts(first)? {
            // Boxed: a lock's step asks the provider, which follows these.
            match Box::pin(self.advance_lock(&beside.id, None)).await {
                Ok(lock) if lock.state == LockState::Requested => {
                    waiting = Some(Error::Pending {
                        id: hex::encode(first.as_bytes()),
                        reason: "a part's lock is not certified yet".into(),
                    });
                }
                Ok(lock) if lock.state == LockState::Refunded => {
                    return Err(Error::Abandoned {
                        id: lock.id,
                        reason: "a part's lock was refunded".into(),
                    });
                }
                Ok(lock) if matches!(lock.state, LockState::Refused(_) | LockState::Voided(_)) => {
                    return Err(Error::Abandoned {
                        id: lock.id,
                        reason: "a part's lock was refused by its hub".into(),
                    });
                }
                Ok(_) => {}
                Err(e @ (Error::Refused { .. } | Error::Abandoned { .. })) => return Err(e),
                Err(e) => waiting = Some(e),
            }
        }
        waiting.map_or(Ok(()), Err)
    }

    /// [`Wallet::release_early`] for the lock `first` and each beside it,
    /// the first's refunded lock if it was.
    pub(crate) async fn release_parts(&self, first: &ProposalId, provider: &str) -> Option<Lock> {
        let released = self.release_early(first, provider).await;
        if let Ok(parts) = self.lock_parts(first) {
            for beside in parts {
                self.release_early(&beside.id, provider).await;
            }
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rooms(sats: &[u64]) -> Vec<Msat> {
        sats.iter().map(|s| Msat::sats(*s)).collect()
    }

    #[test]
    fn one_hub_that_covers_pays_alone_the_largest() {
        let plan = plan(Msat::sats(50), &rooms(&[60, 100, 80]), true);
        assert_eq!(plan, vec![(1, Msat::sats(50))]);
    }

    #[test]
    fn hubs_split_the_payment_fewest_and_largest_first() {
        let plan = plan(Msat::sats(130), &rooms(&[30, 100, 80, 10]), true);
        assert_eq!(plan, vec![(1, Msat::sats(100)), (2, Msat::sats(30))]);
    }

    #[test]
    fn without_the_feature_or_the_means_the_largest_hub_pays_alone() {
        let held = rooms(&[30, 100, 80]);
        assert_eq!(
            plan(Msat::sats(130), &held, false),
            vec![(1, Msat::sats(130))]
        );
        assert_eq!(
            plan(Msat::sats(500), &held, true),
            vec![(1, Msat::sats(500))]
        );
        assert!(plan(Msat::sats(1), &[], true).is_empty());
    }

    #[test]
    fn a_split_over_more_hubs_than_a_payment_takes_is_not_made() {
        let held = rooms(&[10; 9]);
        assert_eq!(plan(Msat::sats(90), &held, true).len(), 1);
        assert_eq!(plan(Msat::sats(80), &held, true).len(), MAX_PARTS);
    }
}
