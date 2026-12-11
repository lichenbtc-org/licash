//! The wallet's notes paid to itself: [`Wallet::refresh`] for the notes
//! whose amount their hub knows, and [`Wallet::reshape`] for notes of the
//! amounts asked.
//!
//! Both are an ordinary spend whose payee is the wallet, recorded as a
//! payment of the wallet's notes to itself (`sends.maintenance`): finished
//! by [`Wallet::resume`] as any, and no payment made.

use licash::amount::Msat;
use licash_api::Code;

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
    /// The number of notes refreshed. On an error at a hub, the other hubs'
    /// notes are refreshed all the same: the first error then.
    pub async fn refresh(&self) -> Result<usize, Error> {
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
            match in_lane(Lane::Fresh, self.refresh_at(hub, &url)).await {
                Ok(n) => refreshed += n,
                Err(e) => {
                    tracing::info!(%url, %e, "known notes stay as they are for now");
                    failed.get_or_insert(e);
                }
            }
        }
        failed.map_or(Ok(refreshed), Err)
    }

    /// [`Wallet::refresh`] at the hub `hub`, reached at `url`.
    async fn refresh_at(&self, hub: i64, url: &str) -> Result<usize, Error> {
        let mut refreshed = 0;
        loop {
            let (_, info) = self.hub(url)?;
            let spending = self.agreed_fees(hub, url, &info)?.spending();
            let Some((keyset, known)) = self.known(hub)? else {
                return Ok(refreshed);
            };
            let total = known.iter().map(|n| n.0).sum::<Msat>();
            let fee = spending.due(1);
            let Some(amount) = total.checked_sub(fee).filter(|amount| !amount.is_zero()) else {
                return Ok(refreshed);
            };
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
            self.start(url, hub, &info, keyset, selection, parts, sending)
                .await?;
            refreshed += known.len();
        }
    }

    /// The notes of one keyset of `hub` that their hub knows the amount of
    /// and the wallet can spend, the largest first, at most [`MAX_INPUTS`]:
    /// none if there are none.
    #[allow(clippy::type_complexity)]
    fn known(
        &self,
        hub: i64,
    ) -> Result<Option<(licash::note::Keyset, Vec<(Msat, [u8; 64])>)>, Error> {
        for keyset in self.keysets(hub)? {
            let known: Vec<(Msat, [u8; 64])> = self.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT amount, id FROM notes
                     WHERE keyset = ?1 AND known_to_hub = 1
                        AND spent_by IS NULL AND gone_at IS NULL
                     ORDER BY amount DESC, id LIMIT ?2",
                )?;
                let rows = stmt
                    .query_map(rusqlite::params![keyset.id(), MAX_INPUTS as i64], |r| {
                        Ok((crate::msat(r.get::<_, i64>(0)?), r.get(1)?))
                    })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })?;
            if !known.is_empty() {
                return Ok(Some((keyset, known)));
            }
        }
        Ok(None)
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
        let once = || self.reshape_once(&url, amounts);
        match once().await {
            Err(Error::Refused { problem, .. }) if problem.code == Code::Fee => {
                tracing::info!(%url, %problem, "fees changed, paying the new ones");
                self.refresh_info(&url).await?;
                once().await
            }
            reshaped => reshaped,
        }
    }

    async fn reshape_once(&self, url: &str, amounts: &[Msat]) -> Result<Paid, Error> {
        let total = Msat::checked_sum(amounts.iter().copied())
            .ok_or_else(|| Error::Invalid("notes of more than any amount".into()))?;
        let (hub, info) = self.hub(url)?;
        let fees = self.agreed_fees(hub, url, &info)?;
        let (keyset, selection) = self.select(hub, total, amounts.len(), &fees.spending())?;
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
        self.start(url, hub, &info, keyset, selection, parts, sending)
            .await
    }
}
