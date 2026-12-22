//! A split's empty legacy address prevents older code from locking to any
//! single payee. Its immutable request and offsets precede all wallet writes.
use super::*;
use crate::{ptlc, Tweaked};
use licash::crypto::{random_scalar, Point, ScalarBytes};
use licash_api::swaps::{PtlcReply, PtlcSign, SplitDeposit, Ticket, Tickets};

fn bad() -> Error {
    Error::Setup("inconsistent PTLC deposit".into())
}

pub(super) fn record(c: &Connection, id: &[u8; 32], plan: &SplitDeposit) -> Result<(), Error> {
    ptlc::record(c, id, &plan.point().map_err(|_| bad())?, true)?;
    c.execute(
        "UPDATE provider_ptlcs SET request=?2 WHERE id=?1",
        params![id, serde_json::to_vec(plan).map_err(|_| bad())?],
    )?;
    for idx in 0..plan.payments.len() {
        c.execute(
            "INSERT INTO provider_ptlc_legs (id,idx,offset) VALUES (?1,?2,?3)",
            params![id, idx as u32, ScalarBytes::from_scalar(&random_scalar()).0],
        )?;
    }
    Ok(())
}

/// The component of the rates splits were quoted at, and its version.
const RATES: &str = "provider_split_rates";
const RATES_VERSION: i64 = 1;

const RATES_SCHEMA: &str = "
-- The fee rate a split's sweep would have paid when its deposit `id` was
-- quoted, in satoshis per 1,000 weight units.
CREATE TABLE provider_split_rates (
    id BLOB PRIMARY KEY REFERENCES provider_ptlcs(id) ON DELETE CASCADE,
    sat_per_kwu INTEGER NOT NULL CHECK (sat_per_kwu >= 0)
) STRICT;
";

/// Record that the split `id`, recorded before, was quoted at `rate`.
pub(super) fn record_rate(c: &Connection, id: &[u8; 32], rate: FeeRate) -> Result<(), Error> {
    licash_store::component_in(c, RATES, RATES_VERSION, RATES_SCHEMA).map_err(store::setup)?;
    c.execute(
        "INSERT INTO provider_split_rates (id, sat_per_kwu) VALUES (?1, ?2)",
        params![id, store::sat(rate.to_sat_per_kwu())?],
    )?;
    Ok(())
}

/// The rate the split `id` was quoted at: none if it was quoted before
/// rates were recorded.
fn quoted_rate(c: &Connection, id: &[u8; 32]) -> Result<Option<FeeRate>, Error> {
    if licash_store::component_version(c, RATES)
        .map_err(store::setup)?
        .is_none()
    {
        return Ok(None);
    }
    let rate: Option<i64> = c
        .query_row(
            "SELECT sat_per_kwu FROM provider_split_rates WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(rate.map(|rate| FeeRate::from_sat_per_kwu(rate as u64)))
}

struct Leg {
    address: Address,
    amount: Msat,
    point: Tweaked,
    lock: Option<[u8; 32]>,
}

fn request(c: &Connection, id: &[u8; 32]) -> Result<SplitDeposit, Error> {
    let bytes: Vec<u8> = c.query_row(
        "SELECT request FROM provider_ptlcs WHERE id=?1 AND deposit=1",
        [id],
        |r| r.get(0),
    )?;
    serde_json::from_slice(&bytes).map_err(|_| bad())
}

fn legs(c: &Connection, d: &Deposit) -> Result<Vec<Leg>, Error> {
    let plan = request(c, &d.hash)?;
    if plan.id().map_err(|_| bad())? != d.hash
        || plan.payments.is_empty()
        || plan
            .payments
            .iter()
            .try_fold(0u64, |sum, p| sum.checked_add(p.amount))
            != Some(d.amount)
    {
        return Err(bad());
    }
    let base = Point(plan.point().map_err(|_| bad())?);
    let mut q =
        c.prepare("SELECT idx,offset,lock FROM provider_ptlc_legs WHERE id=?1 ORDER BY idx")?;
    let mut rows = q.query([d.hash])?;
    let mut result = Vec::new();
    for (i, p) in plan.payments.into_iter().enumerate() {
        let r = rows.next()?.ok_or_else(bad)?;
        if r.get::<_, u32>(0)? != i as u32 {
            return Err(bad());
        }
        result.push(Leg {
            address: p.address,
            amount: Msat::from_sat(p.amount).ok_or_else(bad)?,
            point: Tweaked::of(&base, &ScalarBytes(r.get(1)?)).map_err(|_| bad())?,
            lock: r.get(2)?,
        });
    }
    if rows.next()?.is_some() {
        return Err(bad());
    }
    Ok(result)
}

impl<T: Transport> Provider<T> {
    /// Quote a single Bitcoin coin for a set of independently payable point locks.
    pub async fn split_deposit(
        &self,
        plan: &SplitDeposit,
        source: Option<&[u8]>,
        chain: &impl Chain,
    ) -> Result<Depositing, Problem> {
        if !(1..=8).contains(&plan.payments.len()) || plan.payments.iter().any(|p| p.amount == 0) {
            return Err(Problem::invalid("expected one to eight nonzero payments"));
        }
        let amount = plan
            .payments
            .iter()
            .try_fold(0u64, |sum, p| sum.checked_add(p.amount))
            .ok_or_else(|| Problem::invalid("deposit amount overflow"))?;
        let req = DepositRequest {
            hub: plan.hub,
            address: plan.payments[0].address,
            amount,
            hash: Hex(plan.id()?.to_vec()),
            refund: plan.refund.clone(),
        };
        self.offer_deposit(&req, Some(Plan::Tickets(plan)), source, chain)
            .await
    }

    pub(super) fn same_split(&self, d: &Deposit, plan: &SplitDeposit) -> Result<bool, Error> {
        self.store.read(|c| Ok(request(c, &d.hash)? == *plan))
    }

    /// Return the complete batch only once every lock has been certified.
    pub fn deposit_tickets(&self, id: &[u8; 32]) -> Result<Tickets, Problem> {
        let d = self
            .deposit_record(id)
            .map_err(unavailable)?
            .ok_or_else(|| declined("unknown deposit"))?;
        if !d.address.is_empty() || d.state != DepositState::Locked {
            return Err(declined("no complete split available"));
        }
        let legs = self.store.read(|c| legs(c, &d)).map_err(unavailable)?;
        let mut tickets = Vec::new();
        for leg in legs {
            tickets.push(Ticket {
                lock: Hex(leg
                    .lock
                    .ok_or_else(|| unavailable("missing lock"))?
                    .to_vec()),
                offset: Hex(leg.point.tweak.0.to_vec()),
            });
        }
        Ok(Tickets {
            expiry: d.expiry.ok_or_else(|| unavailable("missing expiry"))?,
            tickets,
        })
    }

    /// Obtain the client's adaptor partial for a provider-selected sweep.
    /// No lock is issued until the aggregate is durably recorded.
    pub async fn sign_ptlc_deposit(
        &self,
        id: &[u8; 32],
        ask: &PtlcSign,
        chain: &impl Chain,
    ) -> Result<PtlcReply, Problem> {
        let _hold = Hold::take(&self.busy, *id).ok_or_else(|| unavailable("deposit busy"))?;
        let taker = self
            .deposits
            .as_ref()
            .ok_or_else(|| declined("no deposits"))?;
        let d = self
            .deposit_record(id)
            .map_err(unavailable)?
            .ok_or_else(|| declined("unknown deposit"))?;
        if !d.address.is_empty()
            || !matches!(d.state, DepositState::Open | DepositState::Locked)
            || matches!(ask, PtlcSign::Start { tx: Some(_) })
        {
            return Err(declined("expected an open split and a provider sweep"));
        }
        let (funding, value) = d.coin().ok_or_else(|| declined("fund the deposit first"))?;
        let tip = chain.height().await.map_err(unavailable)?;
        let left = d.timeout.saturating_sub(tip);
        if left <= taker.terms.sweep {
            return Err(declined("too late to sign"));
        }
        let rate = self.deadline_rate(chain, left).await;
        let terms = d.htlc().map_err(unavailable)?;
        let key = d.claim_secret().map_err(unavailable)?;
        let quoted = self
            .store
            .read(|c| quoted_rate(c, id))
            .map_err(unavailable)?;
        let reply = self.sign_ptlc(
            ptlc::Signing {
                id,
                terms: &terms,
                funding,
                value,
                key: &key,
                deposit: true,
            },
            ask,
            || {
                let tx = terms
                    .key_claim_capped(
                        funding,
                        value,
                        self.sweep_to(&d).map_err(unavailable)?,
                        rate,
                    )
                    .map_err(unavailable)?;
                // Past the fee the deposit was quoted, the provider pays the
                // rest: at twice the rate of the quote at most, and while the
                // sweep could still pay for a child as heavy as itself.
                let left = tx.output[0].value;
                let child = value.checked_sub(left).unwrap_or(value)
                    + tx.output[0].script_pubkey.minimal_non_dust();
                let risen = quoted.is_none_or(|quoted| {
                    rate.to_sat_per_kwu() > quoted.to_sat_per_kwu().saturating_mul(2)
                });
                if left < Amount::from_sat(d.amount) && (risen || left < child) {
                    return Err(declined("deposit fees do not cover the sweep"));
                }
                Ok(tx)
            },
        )?;
        if matches!(reply, PtlcReply::Signed { .. }) && d.state == DepositState::Open {
            self.follow_split(taker, &d, chain, tip)
                .await
                .map_err(unavailable)?;
        }
        Ok(reply)
    }

    pub(super) async fn follow_split(
        &self,
        taker: &Taker,
        d: &Deposit,
        chain: &impl Chain,
        tip: u32,
    ) -> Result<(), Error> {
        let id = &d.hash;
        let transcript = self
            .store
            .read(|c| ptlc::load(c, id, true))?
            .ok_or_else(bad)?;
        let Some((tx, signature)) = transcript.signed else {
            if d.expiry.is_some() || d.state != DepositState::Open {
                return Err(bad());
            }
            if tip >= d.timeout.saturating_sub(taker.terms.sweep) {
                self.finish_deposit(id, DepositState::Canceled, "no sweep signature")?;
            }
            return Ok(());
        };
        let (funding, value) = d.coin().ok_or_else(bad)?;
        let terms = d.htlc()?;
        let spend = licash_onchain::ptlc::Spend {
            terms: &terms,
            tx: &tx,
            funding,
            value,
            point: transcript.point,
        };
        if matches!(
            d.state,
            DepositState::Paid | DepositState::Swept | DepositState::Lost
        ) {
            if d.state == DepositState::Paid {
                let signed = spend
                    .complete(&signature, &d.preimage.ok_or_else(bad)?)
                    .map_err(|_| bad())?;
                self.sweep_split(taker, d, chain, tip, &signed).await?;
            }
            return self.watch_remaining(taker, d, tip).await;
        }
        if self.store.read(|c| private::request(c, id))?.is_some() {
            return self
                .follow_private(taker, d, chain, tip, &spend, &signature)
                .await;
        }
        let legs = self.store.read(|c| legs(c, d))?;
        let can_issue = if legs.iter().any(|leg| leg.lock.is_none()) {
            let (_, height) = d.funding.ok_or_else(bad)?;
            let confirmed = if tip.saturating_add(1) < height.saturating_add(taker.terms.depth) {
                false
            } else {
                let hash = chain
                    .hash(height)
                    .await
                    .map_err(licash_wallet::Error::Chain)?;
                let block = checked_block(chain, &hash).await?;
                block
                    .txdata
                    .iter()
                    .any(|tx| tx.compute_txid() == funding.txid)
            };
            if !confirmed {
                self.alert_deposit(
                    taker,
                    format!("reorganized {}", hex::encode(id)),
                    "Split deposit funding lost its required depth. New locks are suspended.",
                )?;
            }
            confirmed
        } else {
            false
        };
        let expiry = match d.expiry {
            Some(e) => e,
            None => {
                let Some(expiry) = self.deposit_expiry(d, taker, tip)? else {
                    return self.finish_deposit(id, DepositState::Canceled, "too late for split");
                };
                let _taking = self.taking.lock().await;
                let free = self
                    .stock()?
                    .into_iter()
                    .find(|s| s.url == d.hub)
                    .map_or(Msat::ZERO, |s| s.free);
                if free < Msat::from_sat(d.amount).ok_or_else(bad)? {
                    return self.finish_deposit(id, DepositState::Canceled, "insufficient stock");
                }
                if !can_issue {
                    return Err(Error::Setup("split funding unavailable".into()));
                }
                self.store.write(|c| {
                    if c.execute(
                        "UPDATE provider_deposits SET expiry=?2
                         WHERE hash=?1 AND state='open' AND expiry IS NULL",
                        params![id, expiry],
                    )? != 1
                    {
                        return Err(bad());
                    }
                    Ok(())
                })?;
                expiry
            }
        };
        let mut ready = true;
        let mut finished = true;
        let mut failure = None;
        for (i, leg) in legs.iter().enumerate() {
            let state = self.split_leg(d, i, leg, expiry, tip, can_issue).await;
            if let Some(lock) = leg.lock {
                self.observe_leg(taker, d, &lock, tip, state.as_ref().ok())?;
            }
            match state {
                Ok(LockState::Paid(scalar)) => {
                    let base = leg.point.claimed(&scalar)?;
                    let signed = spend.complete(&signature, &base).map_err(|_| bad())?;
                    return self.pay_split(taker, d, chain, tip, base, &signed).await;
                }
                Ok(LockState::Locked) => {
                    finished = false;
                }
                Ok(LockState::Refused(_)) if !d.past_claiming(tip) => {
                    ready = false;
                    finished = false;
                }
                Ok(
                    LockState::Refunded
                    | LockState::Refused(_)
                    | LockState::Abandoned(_)
                    | LockState::Voided(_),
                ) => {
                    ready = false;
                }
                Ok(_) => {
                    ready = false;
                    finished = false;
                }
                Err(e) => {
                    ready = false;
                    finished = false;
                    failure = Some(e);
                }
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
        if finished {
            return self.finish_deposit(id, DepositState::Canceled, "no split payment claimed");
        }
        if ready && d.state == DepositState::Open {
            self.finish_deposit(id, DepositState::Locked, "split locked")?
        }
        Ok(())
    }

    fn observe_leg(
        &self,
        taker: &Taker,
        d: &Deposit,
        id: &[u8; 32],
        tip: u32,
        state: Option<&LockState>,
    ) -> Result<(), Error> {
        let over = match state {
            Some(LockState::Refused(_)) => d.past_claiming(tip),
            Some(state) => matches!(
                state,
                LockState::Paid(_)
                    | LockState::Refunded
                    | LockState::Abandoned(_)
                    | LockState::Voided(_)
            ),
            None => false,
        };
        if over {
            self.store.write(|c| {
                c.execute(
                    "UPDATE provider_ptlc_legs SET settled=1 WHERE lock=?1 AND settled=0",
                    [id],
                )?;
                Ok(())
            })
        } else {
            self.check_withheld_deposit(taker, d, id, tip)
        }
    }

    async fn watch_remaining(&self, taker: &Taker, d: &Deposit, tip: u32) -> Result<(), Error> {
        let locks:Vec<[u8;32]>=self.store.read(|c|{
            let mut q=c.prepare("SELECT lock FROM provider_ptlc_legs WHERE id=?1 AND lock IS NOT NULL AND settled=0")?;
            let rows=q.query_map([d.hash],|r|r.get(0))?;
            Ok(rows.collect::<Result<_,_>>()?)
        })?;
        let mut failure = None;
        for id in locks {
            let state = self.wallet.follow_lock(&hex::encode(id)).await;
            self.observe_leg(taker, d, &id, tip, state.as_ref().ok().map(|l| &l.state))?;
            if let Err(e) = state {
                failure = Some(e)
            }
        }
        failure.map_or(Ok(()), |e| Err(e.into()))
    }

    async fn split_leg(
        &self,
        d: &Deposit,
        idx: usize,
        leg: &Leg,
        expiry: u32,
        tip: u32,
        can_issue: bool,
    ) -> Result<LockState, Error> {
        if let Some(id) = leg.lock {
            return Ok(self.wallet.follow_lock(&hex::encode(id)).await?.state);
        }
        let found = self
            .wallet
            .locks()?
            .into_iter()
            .find(|l| l.hub == d.hub && l.point == Some(leg.point.to.0));
        let lock = if let Some(lock) = found {
            if lock.payee != leg.address || lock.amount != leg.amount || lock.expiry != expiry {
                return Err(bad());
            }
            lock
        } else {
            if tip.saturating_add(MIN_ROOM) > expiry {
                return Ok(LockState::Refunded);
            }
            if !can_issue || d.state != DepositState::Open {
                return Err(Error::Setup("split issuance suspended".into()));
            }
            let Some(depth) = self.most_depth(&d.hub)? else {
                return Err(Error::Setup("the hub's locks are not known".into()));
            };
            self.locking(|| {
                self.wallet.lock_point_within(
                    &d.hub,
                    &leg.address,
                    leg.amount,
                    &leg.point.to,
                    Some(expiry),
                    depth,
                )
            })
            .await?
        };
        let id = crate::lock_id(&lock.id)?;
        self.store.write(|c| {
            if c.execute(
                "UPDATE provider_ptlc_legs SET lock=?3 WHERE id=?1 AND idx=?2 AND lock IS NULL",
                params![d.hash, idx as u32, id],
            )? != 1
            {
                return Err(bad());
            }
            Ok(())
        })?;
        Ok(lock.state)
    }

    pub(super) async fn pay_split(
        &self,
        taker: &Taker,
        d: &Deposit,
        chain: &impl Chain,
        tip: u32,
        base: [u8; 32],
        signed: &Transaction,
    ) -> Result<(), Error> {
        self.store.write(|c| {
            c.execute(
                "UPDATE provider_deposits SET preimage=?2,sweep_tx=?3,state='paid',updated_at=?4
                 WHERE hash=?1",
                params![d.hash, base, serialize(signed), now()],
            )?;
            Ok(())
        })?;
        self.sweep_split(taker, d, chain, tip, signed).await
    }

    async fn sweep_split(
        &self,
        taker: &Taker,
        d: &Deposit,
        chain: &impl Chain,
        tip: u32,
        tx: &Transaction,
    ) -> Result<(), Error> {
        let (funding, height) = d.funding.ok_or_else(bad)?;
        let script = d.htlc()?.script_pubkey();
        if let Some((at, spend)) = first_spend(chain, funding, &script, height..=tip).await? {
            if spend.compute_txid() != tx.compute_txid() {
                // Until no reorganization undoes it, the coin may be the
                // sweep's yet.
                if confirmations(tip, at) < REORG {
                    tracing::warn!(
                        deposit = %hex::encode(d.hash), txid = %spend.compute_txid(), at,
                        "split deposit refunded after payment, not deep enough to be lost yet"
                    );
                    return Ok(());
                }
                return self.lost_deposit(taker, &d.hash, "split deposit refunded after payment");
            }
            if tip.saturating_add(1) >= at.saturating_add(taker.terms.depth) {
                self.finish_deposit(&d.hash, DepositState::Swept, "PTLC claimed")?;
                taker
                    .children
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&d.hash);
            }
            return Ok(());
        }
        let left = d.timeout.saturating_sub(tip);
        let rate = self.deadline_rate(chain, left).await;
        let sent = match self.sweep_child(taker, d, tx, rate)? {
            Some(child) => chain.broadcast_package(&[tx.clone(), child]).await,
            None => chain.broadcast(tx).await,
        };
        if let Err(e) = sent {
            tracing::warn!(%e, "PTLC sweep broadcast failed");
        }
        if left <= taker.terms.sweep / 2 {
            self.alert_deposit(
                taker,
                format!("unclaimed {}", hex::encode(d.hash)),
                "PTLC sweep approaching refund deadline",
            )?;
        }
        Ok(())
    }

    /// The child to broadcast with the split's sweep `tx`, whose signature
    /// fixes its fee: bringing both to `rate`, or as near as the sweep's
    /// output affords, and the one broadcast before unless this may take
    /// its place.
    fn sweep_child(
        &self,
        taker: &Taker,
        d: &Deposit,
        tx: &Transaction,
        rate: FeeRate,
    ) -> Result<Option<Transaction>, Error> {
        let made = self
            .wallet
            .fallback_child_capped(tx, Amount::from_sat(d.pays), rate)?;
        let mut children = taker
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = made {
            let kept = children.get(&d.hash);
            if kept.is_none_or(|old| deadline::takes_place(old, &child, tx.output[0].value)) {
                children.insert(d.hash, child);
            }
        }
        Ok(children.get(&d.hash).cloned())
    }
}
