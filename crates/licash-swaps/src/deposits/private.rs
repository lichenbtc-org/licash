//! A single point lock signed only after the client proves its payment branch.
use super::*;
use licash::spend::ProposalId;
use licash_api::swaps::private::{Challenge, Deposit as Private, Proof};
use licash_wallet::PrivateDraft;

fn bad() -> Error {
    Error::Setup("inconsistent private deposit".into())
}

pub(super) fn record(c: &Connection, id: &[u8; 32], plan: &Private) -> Result<(), Error> {
    crate::ptlc::record(c, id, &plan.point.0, true)?;
    c.execute(
        "UPDATE provider_ptlcs SET request=?2,ephemeral=?3 WHERE id=?1",
        params![
            id,
            serde_json::to_vec(plan).map_err(|_| bad())?,
            plan.ephemeral.x_only()
        ],
    )?;
    Ok(())
}

pub(super) fn request(c: &Connection, id: &[u8; 32]) -> Result<Option<Private>, Error> {
    let row = c
        .query_row(
            "SELECT request,ephemeral,point FROM provider_ptlcs
        WHERE id=?1 AND deposit=1 AND ephemeral IS NOT NULL",
            [id],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, [u8; 32]>(1)?,
                    r.get::<_, [u8; 33]>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((bytes, ephemeral, point)) = row else {
        return Ok(None);
    };
    let p: Private = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if p.id().map_err(|_| bad())? != *id || p.ephemeral.x_only() != ephemeral || p.point.0 != point
    {
        return Err(bad());
    }
    Ok(Some(p))
}

fn draft(c: &Connection, id: &[u8; 32]) -> Result<Option<PrivateDraft>, Error> {
    let bytes: Option<Vec<u8>> = c.query_row(
        "SELECT draft FROM provider_ptlcs WHERE id=?1 AND deposit=1 AND ephemeral IS NOT NULL",
        [id],
        |r| r.get(0),
    )?;
    bytes
        .map(|b| serde_json::from_slice(&b).map_err(|_| bad()))
        .transpose()
}

impl<T: Transport> Provider<T> {
    pub async fn private_deposit(
        &self,
        plan: &Private,
        source: Option<&[u8]>,
        chain: &impl Chain,
    ) -> Result<Depositing, Problem> {
        plan.validate()?;
        let hubs = self.wallet.hubs().map_err(unavailable)?;
        let info = hubs
            .iter()
            .find(|(_, i)| i.address == plan.hub)
            .map(|(_, i)| i)
            .ok_or_else(|| declined("unknown hub"))?;
        if plan.outputs.len() > info.outputs_allowed()
            || !info
                .keysets()?
                .iter()
                .any(|k| k.id().as_slice() == plan.keyset.0)
        {
            return Err(declined("unsupported keyset or output count"));
        }
        let req = DepositRequest {
            hub: plan.hub,
            address: plan.hub,
            amount: plan.amount,
            hash: Hex(plan.id()?.to_vec()),
            refund: plan.refund.clone(),
        };
        self.offer_deposit(&req, Some(Plan::Private(plan)), source, chain)
            .await
    }

    fn private_state(&self, id: &[u8; 32]) -> Result<(&Taker, Deposit, Private), Problem> {
        let taker = self
            .deposits
            .as_ref()
            .ok_or_else(|| declined("no deposits"))?;
        let d = self
            .deposit_record(id)
            .map_err(unavailable)?
            .filter(|d| {
                d.address.is_empty() && d.funding.is_some() && d.state != DepositState::Canceled
            })
            .ok_or_else(|| declined("no funded private deposit"))?;
        let plan = self
            .store
            .read(|c| {
                let Some(t) = crate::ptlc::load(c, id, true)? else {
                    return Err(bad());
                };
                if t.signed.is_none() {
                    return Ok(None);
                }
                request(c, id)
            })
            .map_err(unavailable)?
            .filter(|p| p.amount == d.amount && p.refund.0 == d.refund)
            .ok_or_else(|| declined("no signed private deposit"))?;
        Ok((taker, d, plan))
    }

    async fn private_room(
        &self,
        taker: &Taker,
        d: &Deposit,
        chain: &impl Chain,
    ) -> Result<u32, Problem> {
        let tip = chain.height().await.map_err(unavailable)?;
        let (funding, height) = d.funding.ok_or_else(|| declined("no funding"))?;
        let latest = self
            .deposit_expiry(d, taker, tip)
            .map_err(unavailable)?
            .ok_or_else(|| declined("too late for a split"))?;
        let expiry = d.expiry.unwrap_or(latest);
        if expiry > latest
            || tip.saturating_add(MIN_ROOM) > expiry
            || tip.saturating_add(1) < height.saturating_add(taker.terms.depth)
        {
            return Err(declined("insufficient depth or time for the lock"));
        }
        let hash = chain.hash(height).await.map_err(unavailable)?;
        let block = checked_block(chain, &hash).await.map_err(unavailable)?;
        if !block
            .txdata
            .iter()
            .any(|tx| tx.compute_txid() == funding.txid)
        {
            return Err(declined("deposit funding reorganized"));
        }
        Ok(expiry)
    }

    /// Return the same unsigned proposal after a restart. No lock is
    /// authorized until the client proves this exact proposal.
    pub async fn private_challenge(
        &self,
        id: &[u8; 32],
        chain: &impl Chain,
    ) -> Result<Challenge, Problem> {
        let _hold = Hold::take(&self.busy, *id).ok_or_else(|| unavailable("deposit busy"))?;
        let (taker, d, plan) = self.private_state(id)?;
        if let Some(saved) = self.store.read(|c| draft(c, id)).map_err(unavailable)? {
            return Ok(saved.challenge);
        }
        if d.lock.is_some() || d.state != DepositState::Open {
            return Err(declined("deposit closed"));
        }
        let expiry = self.private_room(taker, &d, chain).await?;
        let depth = (self.most_depth(&d.hub))
            .map_err(unavailable)?
            .ok_or_else(|| unavailable(format!("the locks of {} are not known", d.hub)))?;
        let _taking = self.taking.lock().await;
        if d.expiry.is_none() {
            let free = self
                .stock()
                .map_err(unavailable)?
                .into_iter()
                .find(|s| s.url == d.hub)
                .map_or(Msat::ZERO, |s| s.free);
            if free < Msat::from_sat(d.amount).unwrap_or(Msat::MAX) {
                return Err(declined("insufficient stock"));
            }
        }
        let prepared = self
            .wallet
            .private_draft(&d.hub, &plan, expiry, depth)
            .await
            .map_err(crate::refused)?;
        self.store.write(|tx| {
            if tx.execute("UPDATE provider_deposits SET expiry=?2 WHERE hash=?1 AND state='open' AND lock IS NULL",params![id,expiry])? != 1
                || tx.execute("UPDATE provider_ptlcs SET draft=?2 WHERE id=?1 AND draft IS NULL",
                    params![id,serde_json::to_vec(&prepared).map_err(|_|bad())?])? != 1 {
                return Err(bad());
            }
            Ok(())
        }).map_err(unavailable)?;
        Ok(prepared.challenge)
    }

    pub async fn prove_private_deposit(
        &self,
        id: &[u8; 32],
        proof: &Proof,
        chain: &impl Chain,
    ) -> Result<ReceiveStatus, Problem> {
        let _hold = Hold::take(&self.busy, *id).ok_or_else(|| unavailable("deposit busy"))?;
        let (taker, d, plan) = self.private_state(id)?;
        let saved = self
            .store
            .read(|c| draft(c, id))
            .map_err(unavailable)?
            .ok_or_else(|| declined("no challenge"))?;
        let lock = saved.challenge.proposal().map_err(unavailable)?.id();
        if proof.lock.0 != lock.as_bytes() {
            return Err(declined("wrong lock"));
        }
        if d.state != DepositState::Open {
            return Ok(d.status());
        }
        match self.wallet.lock_record(&lock) {
            Ok(_) => (),
            Err(licash_wallet::Error::UnknownPayment(_)) if d.lock.is_none() => {
                let expiry = self.private_room(taker, &d, chain).await?;
                let recorded = self
                    .wallet
                    .record_private_lock(&d.hub, &plan, expiry, &saved, proof);
                if matches!(recorded, Err(licash_wallet::Error::NoteTaken)) {
                    self.store
                        .write(|tx| {
                            tx.execute("UPDATE provider_ptlcs SET draft=NULL WHERE id=?1", [id])?;
                            Ok(())
                        })
                        .map_err(unavailable)?;
                    return Err(unavailable("input spent, request a new challenge"));
                }
                if recorded.map_err(crate::refused)? != lock {
                    return Err(unavailable(bad()));
                }
            }
            Err(e) => return Err(unavailable(e)),
        }
        let tip = chain.height().await.map_err(unavailable)?;
        self.follow_split(taker, &d, chain, tip)
            .await
            .map_err(unavailable)?;
        Ok(self
            .deposit_record(id)
            .map_err(unavailable)?
            .ok_or_else(|| unavailable(bad()))?
            .status())
    }

    pub(super) async fn follow_private(
        &self,
        taker: &Taker,
        d: &Deposit,
        chain: &impl Chain,
        tip: u32,
        spend: &licash_onchain::ptlc::Spend<'_>,
        signature: &[u8; 65],
    ) -> Result<(), Error> {
        let lock = if let Some(lock) = d.lock {
            ProposalId::from_bytes(lock)
        } else {
            let saved = self.store.read(|c| draft(c, &d.hash))?;
            let proposed = saved
                .map(|s| s.challenge.proposal().map(|p| p.id()).map_err(|_| bad()))
                .transpose()?;
            let recorded = match proposed {
                Some(id) => match self.wallet.lock_record(&id) {
                    Ok(_) => Some(id),
                    Err(licash_wallet::Error::UnknownPayment(_)) => None,
                    Err(e) => return Err(e.into()),
                },
                None => None,
            };
            let Some(id) = recorded else {
                if tip.saturating_add(MIN_ROOM)
                    > d.expiry
                        .unwrap_or(d.timeout.saturating_sub(taker.terms.sweep))
                {
                    self.finish_deposit(
                        &d.hash,
                        DepositState::Canceled,
                        "no private payment proof",
                    )?;
                }
                return Ok(());
            };
            self.set_deposit_lock(&d.hash, id.as_bytes())?;
            id
        };
        let state = self.wallet.follow_lock(&hex::encode(lock.as_bytes())).await;
        let state = match state {
            Ok(l) => l.state,
            Err(licash_wallet::Error::Refused { .. } | licash_wallet::Error::Abandoned { .. }) => {
                self.wallet.lock_record(&lock)?.state
            }
            Err(e) => {
                self.check_withheld_deposit(taker, d, lock.as_bytes(), tip)?;
                return Err(e.into());
            }
        };
        match state {
            LockState::Paid(base) => {
                let signed = spend.complete(signature, &base).map_err(|_| bad())?;
                self.pay_split(taker, d, chain, tip, base, &signed).await
            }
            LockState::Refused(_) if !d.past_claiming(tip) => {
                self.check_withheld_deposit(taker, d, lock.as_bytes(), tip)
            }
            LockState::Refunded
            | LockState::Refused(_)
            | LockState::Abandoned(_)
            | LockState::Voided(_) => {
                self.finish_deposit(&d.hash, DepositState::Canceled, "private lock unpaid")
            }
            _ => {
                if state == LockState::Locked && d.state == DepositState::Open {
                    self.finish_deposit(&d.hash, DepositState::Locked, "private lock certified")?;
                }
                self.check_withheld_deposit(taker, d, lock.as_bytes(), tip)
            }
        }
    }
}
