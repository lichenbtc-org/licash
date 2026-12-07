//! Holder-owned planning, not a promise that a hub's answer expires. The
//! timeout must win promptly on chain for the planned exit time to hold.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex, PoisonError,
};

use anyhow::{Context as _, Result};
use licash::base::GraphTerms;
use licash::spend::ChainProfile;
use licash_contract::opening::{Context, Holder};
use licash_wallet::{Transport, Wallet};

use super::Store;

/// The holder's exit margin (blocks kept for a forced close to play out
/// before her last request height) and timeout-confirmation allowance,
/// with the signed challenge window: the most blocks she may stay offline
/// once the hub asserts. No policy is persisted here and calculating it
/// never starts a recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Safety {
    pub assert_height: u32,
    pub response_window: u32,
    pub exit_margin: u32,
    pub timeout_slack: u32,
    pub challenge_window: u32,
    /// Latest planned R confirmation, not the time to start broadcasting.
    /// None if the margin does not fit before the assertion deadline.
    pub request_by: Option<u32>,
    /// Blocks from her request in a block until the hub's disclosure of a
    /// preimage no longer counts ([`licash::route::forced_span`]): how
    /// long a lock she paid at the hub may take to be settled or owed her
    /// on Bitcoin. None if it overflows.
    pub forced: Option<u32>,
}

impl Safety {
    pub fn new(
        assert_height: u32,
        response_window: u32,
        exit_margin: u32,
        timeout_slack: u32,
        challenge_window: u32,
        forced: Option<u32>,
    ) -> Self {
        let request_by = response_window
            .checked_add(exit_margin)
            .and_then(|n| n.checked_add(timeout_slack))
            .and_then(|n| assert_height.checked_sub(n));
        Self {
            assert_height,
            response_window,
            exit_margin,
            timeout_slack,
            challenge_window,
            request_by,
            forced,
        }
    }

    /// Planning is feasible at the boundary, overdue one block later.
    pub fn overdue(self, tip: u32) -> bool {
        self.request_by.is_none_or(|by| tip > by)
    }

    /// Where a forced close made at `tip` stands: against the request
    /// deadline, which alone gates it, and the planned margin before it.
    pub fn request_margin(self, tip: u32) -> RequestMargin {
        RequestMargin {
            deadline: self.assert_height,
            left: self.assert_height.saturating_sub(tip),
            safe_by: self.request_by,
            past: self.overdue(tip),
        }
    }
}

/// How much time a forced close made at a tip has: a warning of it, never
/// a refusal (the protocol's deadline is the gate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestMargin {
    /// The last block her request may confirm in.
    pub deadline: u32,
    /// Blocks from the tip to it.
    pub left: u32,
    /// The last block her request is planned to confirm by, with the
    /// hub's window to answer, a timeout's slack and her exit margin left
    /// ([`Safety::request_by`]): none if they do not fit before the
    /// deadline.
    pub safe_by: Option<u32>,
    /// Whether the tip is past `safe_by`: the request may not confirm in
    /// time for all of them to play out, a higher fee its best chance.
    pub past: bool,
}

/// Read the holder's own signed terms, never the hub's current policy.
/// Existing state is unchanged, including a recovery already under way.
pub fn of<T: Transport>(
    wallet: &Wallet<T>,
    wallet_file: &std::path::Path,
    id: &[u8; 32],
    tip: u32,
    exit_margin: u32,
    timeout_slack: u32,
) -> Result<Safety> {
    let seed = wallet.contract_secrets().seed;
    let terms = (exit_margin, timeout_slack);
    of_seed(&seed, wallet.network(), wallet_file, id, tip, terms)
}

/// As [`of`], by the wallet's contract seed and network: its exit margin
/// and timeout slack in `planned`.
pub(super) fn of_seed(
    seed: &[u8; 32],
    network: ChainProfile,
    wallet_file: &std::path::Path,
    id: &[u8; 32],
    tip: u32,
    (exit_margin, timeout_slack): (u32, u32),
) -> Result<Safety> {
    let graph = &signed_graph(seed, network, wallet_file, id, tip)?;
    Ok(Safety::new(
        graph.request_height,
        u32::from(graph.response_window),
        exit_margin,
        timeout_slack,
        u32::from(graph.challenge_window),
        licash::route::forced_span(graph),
    ))
}

/// The windows of a recovery without the hub of contract `id`, as she
/// signed them, never the hub's current ones: how long, at most, her
/// notes take to be back on Bitcoin should she force it closed.
pub fn windows<T: Transport>(
    wallet: &Wallet<T>,
    wallet_file: &std::path::Path,
    id: &[u8; 32],
    tip: u32,
) -> Result<licash_api::ContractWindows> {
    let seed = wallet.contract_secrets().seed;
    let g = signed_graph(&seed, wallet.network(), wallet_file, id, tip)?;
    Ok(windows_of(&g))
}

fn windows_of(g: &GraphTerms) -> licash_api::ContractWindows {
    licash_api::ContractWindows {
        response: u32::from(g.response_window),
        contest: u32::from(g.contest_window),
        assert: u32::from(g.assert_window),
        challenge: u32::from(g.challenge_window),
        answer: u32::from(g.answer_window),
    }
}

/// How many of what was signed is kept, none unless [`keep_signed_graphs`]
/// says.
static KEPT_GRAPHS: AtomicUsize = AtomicUsize::new(0);

static GRAPHS: Mutex<Vec<([u8; 32], GraphTerms)>> = Mutex::new(Vec::new());

/// Keep the signed terms, and the inspection, of the last `most` contracts
/// asked for, for the process's life: a browser's wallet, whose reads (each
/// contract's safety and inspection, asked again as the page looks) would
/// otherwise each load the whole opening and check its presignatures again,
/// seconds of its worker's. What was signed never changes, so what is kept
/// is never stale.
pub fn keep_signed_graphs(most: usize) {
    KEPT_GRAPHS.store(most, Ordering::Relaxed);
    GRAPHS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .truncate(most);
    super::INSPECTIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .truncate(most);
}

/// What `read` makes of contract `id` and `seed`, kept in `kept` where
/// [`keep_signed_graphs`] says, under `tag`.
pub(super) fn kept_once<T: Clone>(
    kept: &Mutex<Vec<([u8; 32], T)>>,
    tag: &str,
    (id, seed): (&[u8; 32], &[u8; 32]),
    read: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let most = KEPT_GRAPHS.load(Ordering::Relaxed);
    if most == 0 {
        return read();
    }
    // By a hash of the contract and the seed it is read with, not the seed.
    let key = licash::crypto::tagged_hash(tag, &[&id[..], &seed[..]]);
    let held = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, value)) = held.iter().find(|(known, _)| *known == key) {
        return Ok(value.clone());
    }
    drop(held);
    let value = read()?;
    let mut held = kept.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|(known, _)| *known != key);
    held.insert(0, (key, value.clone()));
    held.truncate(most);
    Ok(value)
}

/// The terms contract `id` was signed on, from the wallet's store: kept
/// once read where [`keep_signed_graphs`] says.
fn signed_graph(
    seed: &[u8; 32],
    network: ChainProfile,
    wallet_file: &std::path::Path,
    id: &[u8; 32],
    tip: u32,
) -> Result<GraphTerms> {
    kept_once(&GRAPHS, "licash/holder/signed-graph", (id, seed), || {
        signed_graph_read(seed, network, wallet_file, id, tip)
    })
}

fn signed_graph_read(
    seed: &[u8; 32],
    network: ChainProfile,
    wallet_file: &std::path::Path,
    id: &[u8; 32],
    tip: u32,
) -> Result<GraphTerms> {
    let store = Store::existing(wallet_file)?.context("no contracts")?;
    let (state, _) = store.state(id)?;
    let ctx = Context {
        tip,
        trust: crate::trust(network)?,
    };
    let holder = Holder::load(&state, seed, &ctx)?;
    let opening = holder.signed()?;
    Ok(opening.base.parts().graph.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_holder_chooses_the_margin_and_the_equal_boundary_fits() {
        let s = Safety::new(10_000, 12, 2_016, 6, 144, None);
        assert_eq!(s.request_by, Some(7_966));
        assert!(!s.overdue(7_966));
        assert!(s.overdue(7_967));
        assert_eq!(
            Safety::new(10_000, 12, 1_008, 6, 144, None).request_by,
            Some(8_974)
        );
    }

    /// What was signed is read from the store once where it is kept, and
    /// again each time where it is not (the default): kept, a contract's
    /// terms are found without the store, as for each asked of the page's
    /// reads; and no more than the last few are.
    #[test]
    fn signed_terms_are_kept_only_where_asked() {
        let graph = |id: u32| GraphTerms {
            id,
            unit_sats: 1,
            bits: 16,
            low_bits: 9,
            deposit_units: 0,
            close_height: 0,
            reserve_alice: 0,
            reserve_hub: 0,
            to_self_delay: 0,
            commit_fee: 0,
            presign_fee: 0,
            dust: 0,
            delta: 0,
            delta_prime: 0,
            deadline_margin: 0,
            request_height: 0,
            response_window: 144,
            publication_window: 6,
            contest_window: 12,
            assert_window: 144,
            challenge_window: 0,
            answer_window: 0,
        };
        let nowhere = std::path::Path::new("/nonexistent/wallet.sqlite");
        let (seed, network) = ([9; 32], ChainProfile::Core30DefaultRegtest);
        let key = |id: &[u8; 32]| {
            licash::crypto::tagged_hash("licash/holder/signed-graph", &[&id[..], &seed[..]])
        };
        let read = |id: &[u8; 32]| signed_graph(&seed, network, nowhere, id, 0);
        let (one, two, three) = ([1; 32], [2; 32], [3; 32]);
        // By default nothing is kept: the store is read, and is not there.
        assert!(read(&one).is_err());
        keep_signed_graphs(2);
        assert!(read(&one).is_err(), "nothing signed read yet");
        {
            let mut kept = GRAPHS.lock().unwrap();
            kept.insert(0, (key(&one), graph(1)));
            kept.insert(0, (key(&two), graph(2)));
        }
        assert_eq!(read(&one).unwrap().id, 1);
        assert_eq!(read(&two).unwrap().id, 2);
        // Another contract, or another seed, is not the one kept.
        assert!(read(&three).is_err());
        assert!(signed_graph(&[8; 32], network, nowhere, &one, 0).is_err());
        // Anything else read for a contract is made once, as long as it is kept.
        let other: Mutex<Vec<([u8; 32], u32)>> = Mutex::new(Vec::new());
        let mut reads = 0;
        for _ in 0..3 {
            let made = kept_once(&other, "licash/test", (&three, &seed), || {
                reads += 1;
                Ok(7)
            });
            assert_eq!(made.unwrap(), 7);
        }
        assert_eq!(reads, 1);
        // Asked to keep fewer, the oldest of them go.
        keep_signed_graphs(1);
        assert!(read(&two).is_ok() && read(&one).is_err());
        assert_eq!(GRAPHS.lock().unwrap().len(), 1);
        keep_signed_graphs(0);
        assert!(GRAPHS.lock().unwrap().is_empty());
        assert!(read(&two).is_err() && read(&one).is_err());
    }

    #[test]
    fn a_forced_close_is_told_its_blocks_left_and_whether_it_is_past_the_margin() {
        let s = Safety::new(10_000, 12, 2_016, 6, 144, None);
        let at = |tip| s.request_margin(tip);
        // Before the margin ends, at its last block: not past it.
        let before = at(7_000);
        assert_eq!((before.deadline, before.left), (10_000, 3_000));
        assert_eq!((before.safe_by, before.past), (Some(7_966), false));
        assert!(!at(7_966).past);
        // After it, the deadline still ahead: past the margin, time left.
        let after = at(7_967);
        assert_eq!((after.left, after.past), (2_033, true));
        // At and after the deadline: none left.
        assert_eq!(at(10_000).left, 0);
        assert_eq!(at(10_500).left, 0);
        // A margin that never fits is past from the start.
        let short = Safety::new(100, 12, 2_016, 6, 144, None).request_margin(0);
        assert_eq!((short.safe_by, short.past, short.left), (None, true, 100));
    }

    #[test]
    fn short_and_overflowing_terms_are_not_feasible() {
        assert_eq!(Safety::new(100, 12, 2_016, 6, 144, None).request_by, None);
        assert!(Safety::new(100, 12, 2_016, 6, 144, None).overdue(0));
        assert_eq!(
            Safety::new(u32::MAX, 12, u32::MAX, 6, 144, None).request_by,
            None
        );
    }
}
