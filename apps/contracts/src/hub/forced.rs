//! Disputes on request, for tests of a holder's contest on a test network:
//! a hub built with the `forced-disputes` feature, and told so at startup
//! ([`Openings::dispute_on_request`]), disputes the claim of a contract
//! whose holder asked it to ([`crate::DISPUTE`]), though the claim is owed
//! whole. It responds that the claim is owed nothing, which it cannot
//! prove: her wallet contests, the hub asserts nothing, and her contest's
//! timeout pays her claim and the hub's reserve.
//!
//! Each contract asked is kept in `hub.sqlite`, its own component, which
//! a hub built without the feature never opens: there, every claim is
//! answered on its evidence alone. Absent, a contract is answered so here
//! too: only a row of it disputes a claim owed whole.

use std::path::Path;
use std::sync::atomic::Ordering;

use anyhow::{ensure, Result};
use licash::spend::ChainProfile;
use licash_store::Kind;
use rusqlite::{params, Connection, OptionalExtension};

use super::{Openings, Refused};

const COMPONENT: &str = "forced_disputes";
const VERSION: i64 = 1;

/// Each contract whose holder asked its claim disputed, and once its claim,
/// owed whole, was answered as owed nothing, when: recorded before the
/// response is signed, so that the hub, whatever restarts, never tries to
/// prove it.
const SCHEMA: &str = "
CREATE TABLE forced_disputes (
    contract BLOB PRIMARY KEY,
    asked_at INTEGER NOT NULL,
    responded_at INTEGER
) STRICT;
";

struct Forced(Connection);

impl Forced {
    fn open(data: &Path) -> Result<Self> {
        let mut c = licash_store::open(&crate::hub_db(data), Kind::Hub)?;
        licash_store::component(&mut c, COMPONENT, VERSION, SCHEMA)?;
        Ok(Self(c))
    }

    /// Contract `id` asked, unless `budget` contracts were already: whether
    /// it is, asked now or before.
    fn ask(&self, id: &[u8; 32], budget: u32, now: i64) -> Result<bool> {
        // One statement: two asks at once never both take the last place.
        self.0.execute(
            "INSERT INTO forced_disputes (contract, asked_at)
             SELECT ?1, ?2 WHERE (SELECT COUNT(*) FROM forced_disputes) < ?3
             ON CONFLICT DO NOTHING",
            params![id, now, budget],
        )?;
        self.asked(id)
    }

    fn asked(&self, id: &[u8; 32]) -> Result<bool> {
        Ok(self
            .0
            .query_row(
                "SELECT 1 FROM forced_disputes WHERE contract = ?1",
                [id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn respond(&self, id: &[u8; 32], now: i64) -> Result<()> {
        self.0.execute(
            "UPDATE forced_disputes SET responded_at = ?2
             WHERE contract = ?1 AND responded_at IS NULL",
            params![id, now],
        )?;
        Ok(())
    }

    fn responded(&self, id: &[u8; 32]) -> Result<bool> {
        Ok(self
            .0
            .query_row(
                "SELECT responded_at IS NOT NULL FROM forced_disputes WHERE contract = ?1",
                [id],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false))
    }
}

impl Openings {
    /// Dispute the claims of up to `budget` contracts, in all, whose
    /// holders ask it to ([`crate::DISPUTE`]), each such dispute lost: its
    /// claim and the hub's reserve paid. Refused on Bitcoin's network.
    pub async fn dispute_on_request(&self, budget: u32) -> Result<()> {
        let profile: ChainProfile = self.source.profile().await?;
        ensure!(
            profile != ChainProfile::Core30Mainnet,
            "disputes on request lose the hub's reserve on purpose: test networks only"
        );
        Forced::open(&self.data)?;
        self.watch.forced_budget.store(budget, Ordering::Relaxed);
        Ok(())
    }

    pub(super) fn forced_budget(&self) -> u32 {
        self.watch.forced_budget.load(Ordering::Relaxed)
    }

    /// Her request, signed as the contract's claim key over
    /// [`crate::dispute_digest`], that the hub dispute her claim in
    /// contract `id`. Asked again, it stands as it is.
    pub(super) async fn ask_dispute(&self, id: &[u8; 32], body: &[u8]) -> Result<(), Refused> {
        let budget = self.forced_budget();
        if budget == 0 {
            return Err(Refused::bad("this hub disputes no claim on request"));
        }
        let terms = self.signed_terms(id)?;
        let signature = licash::crypto::Signature(
            body.try_into()
                .map_err(|_| Refused::bad("a signature is 64 bytes"))?,
        );
        licash::crypto::schnorr_verify(
            &terms.parts().claim_key,
            &crate::dispute_digest(id),
            &signature,
        )
        .map_err(|_| Refused::bad("not signed with the contract's claim key"))?;
        let forced = Forced::open(&self.data).map_err(Refused::unavailable)?;
        if !forced
            .ask(id, budget, crate::now())
            .map_err(Refused::unavailable)?
        {
            return Err(Refused::stale(format!(
                "this hub disputed the claims of {budget} contracts on request, its most"
            )));
        }
        tracing::warn!(id = %crate::hex_id(id), "its holder asks her claim disputed (a test)");
        Ok(())
    }

    /// Whether the hub disputes contract `id`'s claim though it is owed
    /// whole: its holder asked, on a hub that disputes on request.
    pub(super) fn forced(&self, id: &[u8; 32]) -> Result<bool> {
        if self.forced_budget() == 0 {
            return Ok(false);
        }
        Forced::open(&self.data)?.asked(id)
    }

    /// Contract `id`'s claim, owed whole, answered as owed nothing: kept
    /// before its response is signed.
    pub(super) fn force_response(&self, id: &[u8; 32]) -> Result<()> {
        Forced::open(&self.data)?.respond(id, crate::now())
    }

    /// Whether contract `id`'s response was one the hub cannot prove
    /// ([`Self::force_response`]): whatever the hub is told now, as that
    /// response is signed for good. Read without making the component,
    /// which a hub never told to dispute on request holds none of.
    pub(super) fn forced_response(&self, id: &[u8; 32]) -> Result<bool> {
        let c = licash_store::open(&crate::hub_db(&self.data), Kind::Hub)?;
        if licash_store::component_version(&c, COMPONENT)?.is_none() {
            return Ok(false);
        }
        Forced(c).responded(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_stop_at_the_budget_and_stand_once_made() {
        let dir = tempfile::tempdir().unwrap();
        let data = crate::testing::hub_data(dir.path());
        let forced = Forced::open(&data).unwrap();
        assert!(forced.ask(&[1; 32], 2, 10).unwrap());
        // Asked again: the same place, none more.
        assert!(forced.ask(&[1; 32], 2, 11).unwrap());
        assert!(forced.ask(&[2; 32], 2, 12).unwrap());
        assert!(!forced.ask(&[3; 32], 2, 13).unwrap());
        assert!(!forced.asked(&[3; 32]).unwrap());
        // A higher budget makes room again.
        assert!(forced.ask(&[3; 32], 3, 14).unwrap());
    }

    #[test]
    fn a_response_is_kept_forced_of_a_contract_asked_alone() {
        let dir = tempfile::tempdir().unwrap();
        let data = crate::testing::hub_data(dir.path());
        let forced = Forced::open(&data).unwrap();
        assert!(!forced.responded(&[1; 32]).unwrap());
        forced.respond(&[1; 32], 10).unwrap();
        assert!(!forced.responded(&[1; 32]).unwrap(), "never asked");
        forced.ask(&[1; 32], 1, 10).unwrap();
        forced.respond(&[1; 32], 11).unwrap();
        assert!(forced.responded(&[1; 32]).unwrap());
        // Reopened, as after a restart.
        drop(forced);
        let forced = Forced::open(&data).unwrap();
        assert!(forced.asked(&[1; 32]).unwrap());
        assert!(forced.responded(&[1; 32]).unwrap());
    }

    /// A hub not told to dispute on request refuses every request, and
    /// disputes no claim, whatever `hub.sqlite` holds.
    #[tokio::test]
    async fn a_hub_not_told_disputes_no_claim_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let openings = crate::hub::tests::test_openings(dir.path());
        assert!(!openings.disputes_on_request());
        let refused = openings.ask_dispute(&[7; 32], &[1; 64]).await.unwrap_err();
        assert_eq!(refused.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(refused.reason.contains("no claim"), "{}", refused.reason);
        // Never told: the component is not even made.
        assert!(!openings.forced_response(&[7; 32]).unwrap());
        let c = licash_store::open(&crate::hub_db(&openings.data), Kind::Hub).unwrap();
        assert_eq!(
            licash_store::component_version(&c, COMPONENT).unwrap(),
            None
        );
        // Asked under a budget before, and its hub restarted without one:
        // disputed no more, but a response signed unprovable stays so.
        let forced = Forced::open(&openings.data).unwrap();
        forced.ask(&[7; 32], 1, 1).unwrap();
        forced.ask(&[8; 32], 2, 1).unwrap();
        forced.respond(&[8; 32], 2).unwrap();
        assert!(!openings.forced(&[7; 32]).unwrap());
        assert!(!openings.forced(&[8; 32]).unwrap());
        assert!(!openings.forced_response(&[7; 32]).unwrap());
        assert!(openings.forced_response(&[8; 32]).unwrap());
    }

    /// A request not signed with its contract's claim key, or of a contract
    /// the hub holds none of, is refused, and nothing kept of it.
    #[tokio::test]
    async fn a_request_not_signed_for_her_contract_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let openings = crate::hub::tests::test_openings(dir.path());
        openings.watch.forced_budget.store(2, Ordering::Relaxed);
        assert!(openings.disputes_on_request());
        let id = [7; 32];
        assert!(
            openings.ask_dispute(&id, &[1; 64]).await.is_err(),
            "unknown"
        );
        openings
            .store()
            .insert(
                &id,
                0,
                true,
                false,
                &crate::hub::tests::deposit(0),
                &[0; 32],
                crate::hub::tests::funded(),
            )
            .unwrap();
        for body in [&[1; 63][..], &[1; 64], &[1; 65]] {
            let refused = openings.ask_dispute(&id, body).await.unwrap_err();
            assert_eq!(refused.status, axum::http::StatusCode::BAD_REQUEST);
        }
        assert!(!openings.forced(&id).unwrap());
    }
}
