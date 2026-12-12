//! Dust donations: the whole balance of an account no more than the least
//! fee a payout costs, so that none can pay any of it, given to the bridge's operator by its owner, once, under an id they
//! pick. The value stays in the bridge's wallet, which is the operator's
//! but for what its accounts are owed: debiting the account settles it,
//! and no payment is made, so none costs a fee.

use licash_api::bridge::{Activity, Direction, DustDonated, DustDonation, State};
use licash_wallet::{Msat, Transport};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{key_hex, now, store, Bridge, Error};

const COMPONENT: &str = "bridge-dust";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- Balances given to the operator: once, by the id the account's owner picked.
CREATE TABLE bridge_dust (
    account INTEGER NOT NULL REFERENCES bridge_accounts (id),
    id BLOB NOT NULL CHECK (length(id) = 32),
    amount INTEGER NOT NULL CHECK (amount > 0),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (account, id)
);
";

/// Make the table in `tx`, if none: those of a bridge of an earlier
/// release start empty. Refused if a later version keeps it.
pub(crate) fn tables(tx: &Transaction<'_>) -> Result<(), Error> {
    let setup = |e: licash_store::Error| Error::Unavailable(format!("the bridge's records: {e}"));
    match licash_store::component_version(tx, COMPONENT).map_err(setup)? {
        Some(VERSION) => Ok(()),
        Some(v) => Err(Error::Unavailable(format!(
            "bridge dust records of version {v}, not {VERSION}: use the release that wrote them"
        ))),
        None => licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(setup),
    }
}

/// The balance `balance` msat, if it is offered to donate: some, no more
/// than `least`, the least a payout at the bridge's hub costs in fee
/// (None if not known), so that no payout can pay any of it, and no more
/// than [`licash_api::DUST_DONATION_MOST`]; none under way (`reserved`).
/// The bridge not being frozen is for the caller to check.
pub(crate) fn offered(balance: u64, reserved: u64, least: Option<u64>) -> Option<u64> {
    let most = least?.min(licash_api::DUST_DONATION_MOST.msat());
    (balance > 0 && balance <= most && reserved == 0).then_some(balance)
}

/// The donations of account `id`, at most `limit`, as activity lines.
pub(crate) fn activity(c: &Connection, id: i64, limit: u32) -> Result<Vec<Activity>, Error> {
    let mut stmt = c.prepare(
        "SELECT id, amount, created_at FROM bridge_dust
         WHERE account = ?1 ORDER BY created_at DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![id, limit], |r| {
        Ok((r.get::<_, [u8; 32]>(0)?, r.get::<_, i64>(1)?, r.get(2)?))
    })?;
    let mut activity = Vec::new();
    for row in rows {
        let (id, amount, created_at) = row?;
        activity.push(Activity {
            direction: Direction::Outgoing,
            state: State::Settled,
            hash: hex::encode(id),
            invoice: String::new(),
            amount: amount as u64,
            fee: 0,
            connection: None,
            description: Some("Dust donation".into()),
            preimage: None,
            failure: None,
            created_at,
            settled_at: Some(created_at),
            dust_donation: true,
        });
    }
    Ok(activity)
}

/// The donation of account `account` under `id`, as made.
fn donated(c: &Connection, account: i64, id: &[u8; 32]) -> Result<Option<(u64, i64)>, Error> {
    Ok(c.query_row(
        "SELECT amount, created_at FROM bridge_dust WHERE account = ?1 AND id = ?2",
        params![account, id],
        |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
    )
    .optional()?)
}

/// What account `id` holds and has under way, in msat.
fn held(c: &Connection, id: i64) -> Result<(u64, u64), Error> {
    Ok((store::account(c, id)?.balance, store::reserved(c, id)?))
}

impl<T: Transport> Bridge<T> {
    /// The least a payout at the bridge's hub costs in fee, in msat: what
    /// its wallet's spending of one output owes there. None if the hub's
    /// info is not at hand.
    fn least_fee(&self) -> Option<u64> {
        let reached = self.wallet.hub_urls(&self.config.hub).ok()?;
        let (_, info) =
            (self.wallet.hubs().ok()?.into_iter()).find(|(url, _)| reached.contains(url))?;
        Some(self.wallet.code_spending(&info).due(1).msat())
    }

    /// [`offered`] of `balance` and `reserved`, as the bridge's hub charges.
    pub(crate) fn dust(&self, balance: u64, reserved: u64) -> Option<u64> {
        offered(balance, reserved, self.least_fee())
    }

    /// Give all of `key`'s account to the operator ([`DustDonation`]):
    /// debited at once, no fee. The same id again answers the same
    /// donation; another amount under it is refused.
    pub fn donate_dust(
        &self,
        key: &[u8; 32],
        donation: &DustDonation,
    ) -> Result<DustDonated, Error> {
        let owned = self.owned(key)?;
        let account = owned.id;
        let id = key_hex(&donation.id)?;
        let amount = donation.amount.msat();
        let answer = |(made, created_at): (u64, i64)| {
            if made != amount {
                return Err(Error::Invalid(
                    "a donation under this id, of another amount".into(),
                ));
            }
            Ok(DustDonated {
                id: donation.id.clone(),
                amount: Msat::from_msat(made),
                created_at,
            })
        };
        if let Some(made) = self.store.read(|c| donated(c, account, &id))? {
            return answer(made);
        }
        self.not_frozen()?;
        let (balance, reserved) = self.store.read(|c| held(c, account))?;
        if self.dust(balance, reserved) != Some(amount) {
            return Err(Error::Invalid(format!(
                "{amount} msat is not what this account may donate now"
            )));
        }
        let at = now();
        self.store.write(|tx| {
            owned.still(tx)?;
            if store::meta(tx)?.frozen_at.is_some() {
                return Err(Error::Frozen);
            }
            if let Some(made) = donated(tx, account, &id)? {
                return answer(made);
            }
            if held(tx, account)? != (balance, reserved) {
                return Err(Error::Invalid("the balance changed meanwhile".into()));
            }
            store::credit(tx, account, -store::sql(amount)?)?;
            tx.execute(
                "INSERT INTO bridge_dust (account, id, amount, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![account, id, store::sql(amount)?, at],
            )?;
            tracing::info!(id = %donation.id, amount, "dust donated");
            answer((amount, at))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::offered;

    const SAT: u64 = 1_000;

    #[test]
    fn a_balance_is_offered_up_to_the_least_fee_and_the_cap() {
        assert_eq!(offered(500, 0, Some(SAT)), Some(500));
        assert_eq!(offered(SAT, 0, Some(SAT)), Some(SAT));
        assert_eq!(offered(SAT + 1, 0, Some(SAT)), None);
        assert_eq!(offered(10 * SAT, 0, Some(50 * SAT)), Some(10 * SAT));
        assert_eq!(offered(10 * SAT + 1, 0, Some(50 * SAT)), None);
    }

    #[test]
    fn nothing_is_offered_of_no_balance_a_hold_or_a_fee_unknown() {
        assert_eq!(offered(0, 0, Some(SAT)), None);
        assert_eq!(offered(500, 1, Some(SAT)), None);
        assert_eq!(offered(500, 0, None), None);
        assert_eq!(offered(500, 0, Some(0)), None);
    }
}
