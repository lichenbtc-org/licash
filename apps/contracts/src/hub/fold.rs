//! What the hub checks of a claim a contract is folded on, before it signs
//! the fold that pays it ([`crate::FOLD_CLAIM`]).
//!
//! A fold has no dispute: nothing is proven after it and no spend is cited,
//! so the hub pays out of the contract's collateral only for notes it
//! retires first and that nothing spent. Of the claim it takes settled
//! notes alone, worth the amount it pays or more (the cap leaves a note
//! beyond it paid for what it has room for, as in a forced close), and
//! owed all of it by the statement the dispute would decide on, with no
//! evidence: what the ledger holds against the notes is its own to say
//! ([`FoldLedger`]). Locks and fallbacks it leaves to a forced close.

use std::collections::BTreeSet;

use anyhow::{ensure, Context as _, Result};
use licash::amount::Msat;
use licash::claim::Item;
use licash::note::Message;
use licash::recovery::{self, Filing, Format, Publication};
use licash::request::Request;
use licash_contract::opening::HubOpening;

/// The hub's ledger, as a fold reads and retires the notes of a claim
/// ([`super::Openings::folds_with`]).
pub struct FoldLedger {
    /// Whether the notes may be claimed by the fold of a contract: none
    /// spent, none claimed in another claim. Nothing is retired.
    pub claimable: Box<Claimable>,
    /// Retire the notes of a claim for a contract's fold, if none was
    /// spent or claimed in another claim, all or none, and record that the
    /// fold pays the amount it is told (the ledger cannot read amounts
    /// itself). Again is nothing new.
    pub retire: Box<Retire>,
}

/// Retire the notes of a claim for a contract's fold ([`FoldLedger::retire`]).
pub type Retire = dyn Fn(&[u8; 32], &Publication, Msat) -> Result<()> + Send + Sync;

/// Whether notes are open to a contract's fold ([`FoldLedger::claimable`]).
pub type Claimable = dyn Fn(&[u8; 32], &[Message]) -> Result<()> + Send + Sync;

/// What a holder asked of a fold, to be filed as she asked: the amount and
/// the notes it is made of, each by its identity `P ‖ Q`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Claim {
    pub amount: u32,
    pub notes: Vec<Message>,
}

impl Claim {
    /// What the ask names, within what `o`'s contract can pay.
    pub(super) fn asked(o: &HubOpening, amount: u32, notes: &[[u8; 64]]) -> Result<Self> {
        let parts = o.base.parts();
        ensure!(amount > 0, "a claim of nothing");
        ensure!(
            amount <= parts.cap,
            "a claim of {amount} sat, above its cap {}",
            parts.cap
        );
        let distinct: BTreeSet<_> = notes.iter().collect();
        ensure!(distinct.len() == notes.len(), "a note named twice");
        let notes = (notes.iter())
            .map(|y| Message::from_bytes(y))
            .collect::<Result<_, _>>()
            .context("a note named is no note's identity")?;
        Ok(Self { amount, notes })
    }

    /// What it pays her, in msat.
    pub(super) fn msat(&self, o: &HubOpening) -> Msat {
        Msat::sats(u64::from(self.amount) * o.base.parts().graph.unit_sats)
    }

    /// What it pays her, in sat.
    pub(super) fn sats(&self, o: &HubOpening) -> bitcoin::Amount {
        bitcoin::Amount::from_sat(u64::from(self.amount) * o.base.parts().graph.unit_sats)
    }

    /// Her claim as filed in `bytes` ([`Filing::to_bytes`]), if it is the
    /// one asked and owed all of it: of settled notes of the hub's
    /// keyset, nothing else, naming the notes asked and worth the amount
    /// or more, eligible under her opening. The statement's own decision
    /// ([`recovery::owed`]), with no evidence: whether the ledger holds
    /// any is the ledger's to say ([`FoldLedger`]).
    pub(super) fn filed(&self, o: &HubOpening, bytes: &[u8]) -> Result<Publication> {
        let parts = o.base.parts();
        let limit = parts.limits.max_authorizations as usize;
        let filing = Filing::from_bytes(Format::of(&o.base), &parts.keyset, limit, bytes)
            .context("her filing")?;
        let publication = filing.publication();
        let claim = publication.claim();
        ensure!(
            claim.amount() == self.amount,
            "her claim is of {} sat, not the {} asked",
            claim.amount(),
            self.amount
        );
        let items = &claim.parts().items;
        ensure!(
            claim.parts().sources.is_empty()
                && claim.parts().activations.is_empty()
                && items.iter().all(|i| matches!(i, Item::Settled { .. })),
            "a fold takes settled notes alone: locks go to a forced close"
        );
        let mut named = BTreeSet::new();
        let mut worth = Msat::ZERO;
        for item in items {
            named.insert(item.message().to_bytes());
            worth = worth.saturating_add(item.amount());
        }
        // Its whole satoshis, as a claim of them is owed.
        let worth = worth.sat_floor();
        let asked: BTreeSet<_> = self.notes.iter().map(Message::to_bytes).collect();
        ensure!(named == asked, "her claim names other notes than asked");
        // As a forced close claims: a note beyond what is left of the cap is
        // retired whole and paid for what the cap has room for.
        ensure!(
            worth >= u64::from(self.amount),
            "her notes are worth {worth} sat, less than the {} claimed",
            self.amount
        );
        let request = Request {
            amount: self.amount,
            claim_digest: *claim.digest(),
        };
        let chain = licash_hp::chain(&o.base, &[]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let owed = recovery::owed(&o.base, &request, bytes, &[], &chain)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(
            owed.ineligible.is_none() && owed.owed == self.amount,
            "her claim is owed {} of {} sat{}",
            owed.owed,
            self.amount,
            owed.ineligible
                .map(|why| format!(": {why}"))
                .unwrap_or_default()
        );
        Ok(publication.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash_contract::opening::{Context, Hub, Trust};

    fn contract() -> HubOpening {
        let ctx = Context {
            tip: 0,
            trust: Trust::mock(),
        };
        Hub::load(&crate::testing::opened().hub, &ctx)
            .unwrap()
            .signed()
            .unwrap()
    }

    fn identity(n: u8) -> [u8; 64] {
        let point = |k: u8| {
            licash::crypto::Point::from_projective(&licash::crypto::generator_mul(
                &u64::from(k).into(),
            ))
            .x_only()
        };
        let mut y = [0; 64];
        y[..32].copy_from_slice(&point(n));
        y[32..].copy_from_slice(&point(n + 100));
        y
    }

    /// The ask names notes by identity `P ‖ Q` and no more: each read as a
    /// note's, none twice, and its amount is what the fold pays, in msat.
    #[test]
    fn an_ask_names_distinct_identities_and_its_amount_is_what_the_fold_pays() {
        let o = contract();
        let unit = o.base.parts().graph.unit_sats;
        let ask = Claim::asked(&o, 3, &[identity(1), identity(2)]).unwrap();
        assert_eq!(ask.notes.len(), 2);
        assert_eq!(ask.msat(&o), Msat::sats(3 * unit));
        assert_eq!(ask.sats(&o), bitcoin::Amount::from_sat(3 * unit));
        assert!(Claim::asked(&o, 3, &[identity(1), identity(1)]).is_err());
        assert!(Claim::asked(&o, 3, &[[0; 64]]).is_err());
        assert!(Claim::asked(&o, 0, &[identity(1)]).is_err());
        assert!(Claim::asked(&o, o.base.parts().cap + 1, &[identity(1)]).is_err());
    }

    /// A note named twice, next to each other or not, is refused as that,
    /// not as a note that is none, before any note is read: the hub asks
    /// its ledger and signs only what this accepts.
    #[test]
    fn an_ask_that_names_a_note_twice_is_refused_as_that() {
        let o = contract();
        for notes in [
            vec![identity(1), identity(1)],
            vec![identity(1), identity(2), identity(1)],
            vec![[0; 64], [0; 64]],
        ] {
            let err = Claim::asked(&o, 3, &notes).unwrap_err();
            assert_eq!(err.to_string(), "a note named twice");
        }
        let once = Claim::asked(&o, 3, &[identity(1), identity(2)]).unwrap();
        assert_eq!(once.notes.len(), 2);
    }
}
