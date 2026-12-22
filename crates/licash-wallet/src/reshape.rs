//! The wallet's notes paid to itself: [`Wallet::refresh`] for the notes
//! whose amount their hub knows, and [`Wallet::reshape`] for notes of the
//! amounts asked.
//!
//! Both are an ordinary spend whose payee is the wallet, recorded as a
//! payment of the wallet's notes to itself (`sends.maintenance`): finished
//! by [`Wallet::resume`] as any, and no payment made. So is
//! [`Wallet::pay_hub`], whose public fee is a price paid to the hub.

use licash::amount::Msat;
use licash_api::{Code, NoteFee};

use crate::{
    exports, hub_url, in_lane, selection::Selection, Error, Lane, Paid, Sending, Transport, Wallet,
    MAX_INPUTS,
};

impl<T: Transport> Wallet<T> {
    /// Pay every note whose amount its hub knows to the wallet itself, in
    /// one spend a hub (more, past [`MAX_INPUTS`] notes), so that the notes
    /// made are not: a note issued in public (a deposit, a receipt over
    /// Lightning) or named in a close that did not complete is spent with
    /// its hub knowing what it was worth. Notes worth no more than the
    /// hub's fee stay as they are.
    ///
    /// A spend is paid for only if its fee is no more than 2 sat and no
    /// more than a tenth of the notes it spends (rounded down to the msat):
    /// the notes of a hub that asks more stay as they are, known, and the
    /// notes of the other hubs and keysets are refreshed all the same. See
    /// [`Wallet::refresh_within`] to pay more.
    ///
    /// The number of notes refreshed. On an error at a hub, the other hubs'
    /// notes are refreshed all the same: the first error then.
    pub async fn refresh(&self) -> Result<usize, Error> {
        self.refresh_capped(None).await
    }

    /// [`Wallet::refresh`], paying a fee of at most `max_fee` for each spend
    /// instead of the default: a spend whose fee is more is not made, and
    /// its notes stay as they are.
    pub async fn refresh_within(&self, max_fee: Msat) -> Result<usize, Error> {
        self.refresh_capped(Some(max_fee)).await
    }

    async fn refresh_capped(&self, max_fee: Option<Msat>) -> Result<usize, Error> {
        let hubs: Vec<(i64, String)> = self.store.read(|c| {
            let thawed = exports::thawed_sql(c, "k.hub")?;
            let mut stmt = c.prepare(&format!(
                "SELECT DISTINCT k.hub, r.url FROM notes n
                 JOIN keysets k ON k.id = n.keyset JOIN reach r ON r.hub = k.hub
                 JOIN hubs h ON h.id = k.hub
                 WHERE n.known_to_hub = 1 AND n.spent_by IS NULL AND n.gone_at IS NULL
                    AND h.trusted = 1 AND {thawed}
                 ORDER BY r.url"
            ))?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut refreshed = 0;
        let mut failed = None;
        for (hub, url) in hubs {
            // Apart from what else the wallet asks of the hub.
            match in_lane(Lane::Fresh, self.refresh_at(hub, &url, max_fee)).await {
                Ok(n) => refreshed += n,
                Err(e) => {
                    tracing::info!(%url, %e, "known notes stay as they are for now");
                    failed.get_or_insert(e);
                }
            }
        }
        failed.map_or(Ok(refreshed), Err)
    }

    /// [`Wallet::refresh`] at the hub `hub`, reached at `url`, keyset by
    /// keyset: a keyset whose next spend costs more than `max_fee` (the
    /// default if none) is left as it is, and the others go on.
    async fn refresh_at(&self, hub: i64, url: &str, max_fee: Option<Msat>) -> Result<usize, Error> {
        let mut refreshed = 0;
        for keyset in self.keysets(hub)? {
            loop {
                let (_, info) = self.hub(url)?;
                let spending = self.agreed_fees(hub, url, &info)?.spending();
                let known = self.known(&keyset)?;
                if known.is_empty() {
                    break;
                }
                let total = known.iter().map(|n| n.0).sum::<Msat>();
                let fee = spending.due(1);
                let Some(amount) = total.checked_sub(fee).filter(|amount| !amount.is_zero()) else {
                    break;
                };
                let most = max_fee.unwrap_or_else(|| default_fee_cap(total));
                if fee > most {
                    tracing::info!(%url, %fee, %most, "known notes stay as they are: the fee is more");
                    break;
                }
                let me = self.address();
                let selection = Selection {
                    inputs: known.iter().map(|n| n.1).collect(),
                    total,
                    amount,
                    fee,
                };
                let sending = Sending {
                    payee: me,
                    amount,
                    delivered: None,
                    key: None,
                    note: None,
                    maintenance: true,
                };
                let parts = vec![(me, amount)];
                self.start(url, hub, &info, keyset.clone(), selection, parts, sending)
                    .await?;
                refreshed += known.len();
            }
        }
        Ok(refreshed)
    }

    /// The notes of `keyset` that their hub knows the amount of and the
    /// wallet can spend, the largest first, at most [`MAX_INPUTS`]: none if
    /// there are none.
    fn known(&self, keyset: &licash::note::Keyset) -> Result<Vec<(Msat, [u8; 64])>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT amount, id FROM notes
                 WHERE keyset = ?1 AND known_to_hub = 1
                    AND spent_by IS NULL AND gone_at IS NULL
                 ORDER BY amount DESC, id LIMIT ?2",
            )?;
            let rows = stmt.query_map(rusqlite::params![keyset.id(), MAX_INPUTS as i64], |r| {
                Ok((crate::msat(r.get::<_, i64>(0)?), r.get(1)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Turn the wallet's notes at the hub at `url` into notes of `amounts`
    /// (each of them nothing less than a msat) paid to the wallet itself,
    /// and one note of what is left of the notes spent, if any is, after
    /// the hub's flat fee on all of them: to fit notes to a contract's caps,
    /// or to consolidate them before a close. The notes of the payment are
    /// the wallet's once it is released: [`Paid`] says so.
    ///
    /// Refused as [`Error::Insufficient`] if the notes it can spend
    /// together do not cover `amounts` and the fee, and as
    /// [`Error::Invalid`] if the notes made (`amounts` and the change) are
    /// more than the hub accepts ([`licash_api::Info::outputs_allowed`]). A hub that refuses the fee it advertised
    /// is asked again for its fees, and paid them, once.
    pub async fn reshape(&self, url: &str, amounts: &[Msat]) -> Result<Paid, Error> {
        let url = hub_url(url)?;
        if amounts.is_empty() || amounts.iter().any(|a| a.is_zero()) {
            return Err(Error::Invalid("notes of no amount to make".into()));
        }
        let once = || self.reshape_once(&url, amounts, None);
        let (paid, _) = match once().await {
            Err(Error::Refused { problem, .. }) if problem.code == Code::Fee => {
                tracing::info!(%url, %problem, "fees changed, paying the new ones");
                self.refresh_info(&url).await?;
                once().await
            }
            reshaped => reshaped,
        }?;
        Ok(paid)
    }

    pub(crate) async fn reshape_once(
        &self,
        url: &str,
        amounts: &[Msat],
        max_fee: Option<Msat>,
    ) -> Result<(Paid, Msat), Error> {
        let total = Msat::checked_sum(amounts.iter().copied())
            .ok_or_else(|| Error::Invalid("notes of more than any amount".into()))?;
        let (hub, info) = self.hub(url)?;
        let fees = self.agreed_fees(hub, url, &info)?;
        let (keyset, selection) = self
            .select_unspent(url, hub, total, amounts.len(), &fees.spending())
            .await?;
        if max_fee.is_some_and(|max| selection.fee > max) {
            return Err(crate::locks::review_again());
        }
        let me = self.address();
        let mut parts: Vec<_> = amounts.iter().map(|amount| (me, *amount)).collect();
        if !selection.change().is_zero() {
            parts.push((me, selection.change()));
        }
        let most = info.outputs_allowed();
        if parts.len() > most {
            return Err(Error::Invalid(format!(
                "{} notes to make, of at most {most} in one payment",
                parts.len()
            )));
        }
        let sending = Sending {
            payee: me,
            amount: total,
            delivered: None,
            key: None,
            note: None,
            maintenance: true,
        };
        let fee = selection.fee;
        let paid = self
            .start(url, hub, &info, keyset, selection, parts, sending)
            .await?;
        Ok((paid, fee))
    }

    /// Pay `price` to the hub at `url` for a service it sells, as the
    /// public fee of a spend: the wallet's notes there paid to itself, one
    /// note of change, the hub's due on it and `price` the fee, so that the
    /// hub counts `price` paid beyond what the spend owes. The payment is
    /// recorded under `key` before its hub hears of it, and is no payment
    /// made ([`crate::Sent::maintenance`]): [`crate::Sent::fee`] is what
    /// the hub got. Its
    /// release, for the hub to take as the price, is
    /// [`Wallet::payment_release`] of [`Paid::id`].
    ///
    /// Refused as [`Error::Invalid`] if `price` is nothing or a payment was
    /// made under `key` before, and as [`Error::Insufficient`] if the notes
    /// it can spend together do not cover `price`, the hub's due and a note
    /// of change. A hub that refuses the fee it advertised gives the payment
    /// up, nothing paid, and its fees are asked again for the next, under
    /// another key.
    pub async fn pay_hub(&self, url: &str, price: Msat, key: [u8; 32]) -> Result<Paid, Error> {
        let url = hub_url(url)?;
        if price.is_zero() {
            return Err(Error::Invalid("nothing to pay".into()));
        }
        if let Some(sent) = self.sent_by_key(&key)? {
            return Err(Error::Invalid(format!(
                "payment {} was made under this key",
                sent.id
            )));
        }
        match self.pay_hub_once(&url, price, key).await {
            Err(e) if matches!(&e, Error::Refused { problem, .. } if problem.code == Code::Fee) => {
                tracing::info!(%url, %e, "fees changed, asking them again");
                let _ = self.refresh_info(&url).await;
                Err(e)
            }
            paid => paid,
        }
    }

    async fn pay_hub_once(&self, url: &str, price: Msat, key: [u8; 32]) -> Result<Paid, Error> {
        let (hub, info) = self.hub(url)?;
        let fees = self.agreed_fees(hub, url, &info)?;
        let owed = price.saturating_add(fees.spending().due(1));
        // A msat more than the fee, to be the change.
        let wanted = owed.saturating_add(Msat::from_msat(1));
        let (keyset, found) = self
            .select_unspent(url, hub, wanted, 0, &NoteFee::default())
            .await?;
        let selection = Selection {
            inputs: found.inputs,
            total: found.total,
            amount: Msat::ZERO,
            fee: owed,
        };
        let me = self.address();
        let parts = vec![(me, selection.change())];
        let sending = Sending {
            payee: me,
            amount: Msat::ZERO,
            delivered: None,
            key: Some(key),
            note: None,
            maintenance: true,
        };
        self.start(url, hub, &info, keyset, selection, parts, sending)
            .await
    }
}

/// The most a refresh pays for a spend of notes worth `total`: 2 sat, and no
/// more than a tenth of `total`, rounded down to the msat.
fn default_fee_cap(total: Msat) -> Msat {
    Msat::from_msat((total.msat() / 10).min(Msat::sats(2).msat()))
}
