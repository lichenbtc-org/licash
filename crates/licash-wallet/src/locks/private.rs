//! The ingress lock of a confidential PTLC split: one exact note of the
//! total and its fee, three to eight payment outputs the wallet cannot
//! open, and one refund of everything but the refund fee, derived under the
//! split's ephemeral key by the wallet's own scan key. The wallet signs
//! only once the client's range and balance proofs verify against the
//! proposal it built itself.

use licash::{
    address,
    amount::Msat,
    authorization::Authorization,
    claim::Branch,
    crypto::ScalarBytes,
    note::{Keyset, Note},
    spend::{LockTerms, Output, PointTerms, Proposal, ProposalId, SpendWitness, TimedLock},
    value::{self, Shown},
};
use licash_api::{swaps::private as wire, Fees, Hex, Info, FEATURE_POINT_LOCKS};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use super::{digest, point_of, within_depth, PreparedLock};
use crate::{hub_url, invalid, unavailable, Error, Transport, Wallet};

/// What the wallet keeps between asking its client for proofs and locking:
/// the challenge the client proves against, and the secrets behind it. Keep
/// it with the provider's record of the deposit, never send it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivateDraft {
    pub challenge: wire::Challenge,
    shown: Shown,
    terms: Hex,
}

struct Ground {
    keyset: Keyset,
    fees: Fees,
    payments: Vec<Output>,
    amount: Msat,
    fee: Msat,
}

impl<T: Transport> Wallet<T> {
    /// The challenge for the client of `plan` to prove its outputs against,
    /// locking at the hub at `url` until `expiry`. Nothing is reserved or
    /// sent: an exact note is made by a payment to the wallet itself when
    /// none is held, which is the one spend this makes. Refused unless the
    /// plan is signed by its ephemeral key, names this hub and a keyset it
    /// issues, and the hub takes point locks and the expiry; refused first
    /// of all, as [`Wallet::lock_within`] is, if the hub now asks a depth
    /// above `most_depth`.
    pub async fn private_draft(
        &self,
        url: &str,
        plan: &wire::Deposit,
        expiry: u32,
        most_depth: u32,
    ) -> Result<PrivateDraft, Error> {
        let url = hub_url(url)?;
        let (hub, info) = self.refresh_info(&url).await?;
        within_depth(&url, &info, most_depth)?;
        let ground = self.private_ground(&url, hub, &info, plan)?;
        let locks = info.locks.as_ref().ok_or_else(|| {
            Error::Invalid(format!("hub {url} follows no chain: it takes no locks"))
        })?;
        let checkpoint = locks.checkpoint().map_err(|p| unavailable(&url, p))?;
        let depth = locks.min_depth.max(1);
        let expiry = self.lock_expiry(&url, locks, depth, Some(expiry))?;
        self.private_tip(expiry)?;
        let terms = PointTerms::new(
            checkpoint.profile(),
            checkpoint.commitment(),
            expiry,
            depth,
            plan.point,
        )?;
        let want = ground.amount.saturating_add(ground.fee);
        let held = match self.exact_in(&ground.keyset, want)? {
            Some(id) => id,
            None => {
                Box::pin(self.reshape(&url, &[want])).await?;
                self.exact_in(&ground.keyset, want)?
                    .ok_or(Error::Insufficient {
                        needed: want,
                        available: Msat::ZERO,
                    })?
            }
        };
        let note = self
            .notes_of(&ground.keyset, &[held])?
            .pop()
            .ok_or_else(|| Error::Invalid("the exact note is gone".into()))?;
        let (proposal, _) = self.private_proposal(&ground, plan, &terms, &note)?;
        let (shown, rho) = value::show(
            ground.keyset.value(),
            proposal.id().as_bytes(),
            0,
            &note.to_value()?,
        )?;
        Ok(PrivateDraft {
            challenge: wire::Challenge {
                body: Hex(proposal.commitment_bytes()),
                d: shown.d,
                rho: ScalarBytes::from_scalar(&rho),
            },
            shown,
            terms: Hex(terms.to_bytes().to_vec()),
        })
    }

    /// Verify the client's `proof` of the payments of `plan` against
    /// `draft`, then sign and record the lock, taking its exact note in the
    /// same transaction. Nothing is sent: follow the lock by its id. Locked
    /// again for the same draft it is the same lock, kept as it was. Refused
    /// as [`Error::NoteTaken`] if its note was spent meanwhile.
    pub fn record_private_lock(
        &self,
        url: &str,
        plan: &wire::Deposit,
        expiry: u32,
        draft: &PrivateDraft,
        proof: &wire::Proof,
    ) -> Result<ProposalId, Error> {
        let url = hub_url(url)?;
        let (hub, info) = self.hub(&url)?;
        let ground = self.private_ground(&url, hub, &info, plan)?;
        let locks = info.locks.as_ref().ok_or_else(|| {
            Error::Invalid(format!("hub {url} follows no chain: it takes no locks"))
        })?;
        let terms = PointTerms::from_bytes(&draft.terms.0)?;
        if *terms.point() != plan.point || terms.expiry() != expiry {
            return Err(Error::Invalid("the draft locks other terms".into()));
        }
        self.private_tip(expiry)?;
        let proposal = draft.challenge.proposal()?;
        let [input] = proposal.inputs() else {
            return Err(Error::Invalid("a private lock spends one note".into()));
        };
        let note = self.store.read(|c| {
            Ok(crate::held(c, &ground.keyset, &input.to_bytes())
                .map_err(|_| Error::Invalid("the draft's note is not held".into()))?
                .note)
        })?;
        if note.amount() != ground.amount.saturating_add(ground.fee) {
            return Err(Error::Invalid(
                "the note is not the amount and its fee".into(),
            ));
        }
        let (expected, refund) = self.private_proposal(&ground, plan, &terms, &note)?;
        if expected.commitment_bytes() != proposal.commitment_bytes() {
            return Err(Error::Invalid(
                "the draft is not this plan's lock at this hub's fees".into(),
            ));
        }
        let id = proposal.id();
        if proof.lock.0 != id.as_bytes() || draft.shown.d != draft.challenge.d {
            return Err(Error::Invalid("the proof is of another lock".into()));
        }

        let keys = &ground.keyset;
        let ctx = id.as_bytes();
        let ds = [draft.shown.d];
        let commitments: Vec<_> = proposal.outputs().iter().map(Output::commitment).collect();
        if commitments.len() != proof.ranges.len() {
            return Err(Error::Invalid("one range proof per payment".into()));
        }
        for (i, (c, range)) in commitments.iter().zip(&proof.ranges).enumerate() {
            value::range_verify(keys.value(), ctx, address::index(Branch::Pay, i)?, c, range)?;
        }
        value::balance_verify(
            keys.value(),
            ctx,
            0,
            &ds,
            &commitments,
            proposal.fee().msat(),
            &proof.balance,
        )?;

        let timed = proposal
            .lock()
            .ok_or_else(|| Error::Invalid("a lock of no terms".into()))?;
        let mut range = proof.ranges.clone();
        range.push(value::range_prove(
            keys.value(),
            ctx,
            address::index(Branch::Refund, 0)?,
            refund.opening(),
        )?);
        let returned = value::balance_prove(
            keys.value(),
            ctx,
            1,
            &ds,
            &[draft.challenge.rho.to_scalar()?],
            std::slice::from_ref(refund.opening()),
            timed.fee().msat(),
        )?;
        let witness = SpendWitness {
            shown: vec![draft.shown],
            range,
            balance: vec![proof.balance, returned],
        };
        let signed = self.sign_as_owner(keys, proposal.clone(), Authorization::Plain)?;
        let request =
            serde_json::to_string(&licash_api::Lock::new(&signed, &witness)).map_err(invalid)?;
        let lock_terms = LockTerms::from(terms);
        let prepared = PreparedLock {
            id,
            hub,
            payee: self.owner_keys(None)?.address().to_bytes().to_vec(),
            hash: digest(&lock_terms),
            point: point_of(&lock_terms),
            expiry,
            amount: ground.amount,
            fee: ground.fee,
            split: Msat::ZERO,
            request,
            via: None,
            inputs: vec![input.to_bytes()],
            height: locks.height,
        };
        self.store.write(|tx| {
            let kept: Option<i64> = tx
                .query_row("SELECT 1 FROM locks WHERE id = ?1", [id.as_bytes()], |r| {
                    r.get(0)
                })
                .optional()?;
            match kept {
                Some(_) => Ok(()),
                None => prepared.record(tx),
            }
        })?;
        Ok(id)
    }

    fn private_ground(
        &self,
        url: &str,
        hub: i64,
        info: &Info,
        plan: &wire::Deposit,
    ) -> Result<Ground, Error> {
        plan.validate().map_err(|p| Error::Invalid(p.message))?;
        let payments = plan.payments().map_err(|p| Error::Invalid(p.message))?;
        if plan.hub != info.address {
            return Err(Error::Invalid(format!("the split is not for hub {url}")));
        }
        if !info.features.iter().any(|f| f == FEATURE_POINT_LOCKS) {
            return Err(Error::Invalid(format!(
                "hub {url} takes no point locks ({FEATURE_POINT_LOCKS})"
            )));
        }
        let fees = self.agreed_fees(hub, url, info)?;
        let keyset = self
            .keysets(hub)?
            .into_iter()
            .find(|k| plan.keyset.0 == k.id())
            .ok_or_else(|| Error::Invalid(format!("hub {url} issues no keyset the split names")))?;
        let amount = Msat::from_sat(plan.amount)
            .filter(|amount| !amount.is_zero())
            .ok_or_else(|| Error::Invalid("nothing to lock".into()))?;
        let fee = fees.locking().due(payments.len());
        Ok(Ground {
            keyset,
            fees,
            payments,
            amount,
            fee,
        })
    }

    fn private_proposal(
        &self,
        ground: &Ground,
        plan: &wire::Deposit,
        terms: &PointTerms,
        note: &Note,
    ) -> Result<(Proposal, licash::note::Derivation), Error> {
        let refund_fee = ground.fees.refunding().due(1);
        let returned = note
            .amount()
            .checked_sub(refund_fee)
            .filter(|returned| !returned.is_zero())
            .ok_or(Error::Insufficient {
                needed: refund_fee.saturating_add(Msat::from_msat(1)),
                available: note.amount(),
            })?;
        let refund = self.owner_keys(None)?.scan_key().derive(
            &plan.ephemeral,
            returned,
            Branch::Refund,
            0,
        )?;
        let timed = TimedLock::new(
            terms.clone(),
            vec![Output::from_derivation(&ground.keyset, &refund)?],
            refund_fee,
        )?;
        let proposal = Proposal::new(
            &ground.keyset,
            vec![note.message().clone()],
            plan.ephemeral,
            ground.payments.clone(),
            ground.fee,
            Some(timed),
        )?;
        let mine = self.received(&ground.keyset, &proposal, None)?;
        if mine.iter().any(|r| r.branch != Branch::Refund) {
            return Err(Error::Invalid("the split pays this wallet".into()));
        }
        Ok((proposal, refund))
    }

    fn exact_in(&self, keyset: &Keyset, amount: Msat) -> Result<Option<[u8; 64]>, Error> {
        Ok(self
            .spendable(keyset)?
            .into_iter()
            .find_map(|(held, id)| (held == amount).then_some(id)))
    }

    fn private_tip(&self, expiry: u32) -> Result<(), Error> {
        match self.tip()? {
            Some(tip) if expiry <= tip => Err(Error::Invalid(format!(
                "expiry {expiry} is not past the chain's height {tip}"
            ))),
            _ => Ok(()),
        }
    }
}
