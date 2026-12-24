//! What the hub accepts of a spend, offer or lock, from the graphs of its
//! contracts: a contract of a graph before [`licash::recovery::WIDE_FROM`]
//! reads no spend of more than [`LEGACY_MAX_OUTPUTS`] outputs a branch
//! ([`licash::recovery::max_body_bytes`]) and no transaction lock
//! ([`licash::recovery::TX_LOCK_FROM`], the same graph) and no point lock
//! ([`licash::recovery::POINT_LOCKS_FROM`]), so while one is live the hub
//! could not cite such a spend or lock against a claim of its notes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use licash::{
    recovery::{point_locks, signature_locks, wide},
    spend::LEGACY_MAX_OUTPUTS,
};

use super::{store, store::Store, Hub, Openings};

/// What the hub's contracts read, as its ledger takes it
/// (`licash_hub::Reads`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reads {
    pub outputs: usize,
    /// The most bytes of a transaction a transaction lock names, if every
    /// contract reads such a lock.
    pub tx_lock_bytes: Option<usize>,
    /// Whether every contract reads point locks
    /// ([`licash::recovery::point_locks`]).
    pub point_locks: bool,
    /// Whether the quoted graph reads signature locks. Live contracts of
    /// earlier graphs do not close them: their holders can't claim
    /// signature lock funds on Bitcoin.
    pub signature_locks: bool,
}

impl Reads {
    fn outputs(outputs: usize) -> Self {
        Self {
            outputs,
            tx_lock_bytes: None,
            point_locks: false,
            signature_locks: false,
        }
    }

    fn wide(tx_lock_bytes: usize, point_locks: bool) -> Self {
        Self {
            outputs: licash::spend::MAX_OUTPUTS,
            tx_lock_bytes: Some(tx_lock_bytes),
            point_locks,
            signature_locks: false,
        }
    }
}

/// How long a refusal to widen stands before the contracts are read again.
const RECHECK: Duration = Duration::from_secs(30);

/// What the contracts in `data` read, with the hub quoting graph `quoting`
/// from now on: of a wide graph ([`wide`]) and every opening not given up nor
/// ended is of one, [`MAX_OUTPUTS`](licash::spend::MAX_OUTPUTS) and
/// transaction locks, of the fewest bytes of a transaction any of them
/// reads, else [`LEGACY_MAX_OUTPUTS`] and none; and point locks only where
/// the hub quotes a graph that reads them
/// ([`licash::recovery::point_locks`]) and every opening is of one;
/// signature locks where the hub quotes a graph that reads them, whatever
/// graph its openings are of. An opening whose graph is
/// not read (of a format this build does not read, or a state that does not
/// decode) allows no more.
pub(super) fn allowed(data: &std::path::Path, quoting: u32) -> Result<Reads> {
    let legacy = Reads::outputs(LEGACY_MAX_OUTPUTS);
    if !wide(quoting) {
        return Ok(legacy);
    }
    let mut bytes = super::terms::quoted_limits().max_transaction_bytes as usize;
    let mut points = point_locks(quoting);
    let signatures = signature_locks(quoting);
    for (format, state) in Store::live(data)? {
        if !store::READ.contains(&format) || !store::agrees(format, &state) {
            return Ok(legacy);
        }
        match Hub::peek(&state) {
            Ok(peek) if wide(peek.base.parts().graph.id) => {
                bytes = bytes.min(peek.base.parts().limits.max_transaction_bytes as usize);
                points &= point_locks(peek.base.parts().graph.id);
            }
            _ => return Ok(legacy),
        }
    }
    Ok(Reads {
        signature_locks: signatures,
        ..Reads::wide(bytes, points)
    })
}

/// [`allowed`] kept: once wide, and reading point locks where the hub quotes
/// a graph that does, always, as the hub quotes no graph before
/// [`licash::recovery::WIDE_FROM`] again within a run, and a graph read does
/// not change; any other is read again after [`RECHECK`], so that a flood of
/// requests of more outputs reads the contracts no more than that often.
struct Kept {
    data: PathBuf,
    quoting: u32,
    state: Mutex<Option<(Instant, Reads)>>,
}

impl Kept {
    fn reads(&self) -> Reads {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, reads)) = *state {
            if (reads.tx_lock_bytes.is_some()
                && (reads.point_locks || !point_locks(self.quoting))
                && (reads.signature_locks || !signature_locks(self.quoting)))
                || at.elapsed() < RECHECK
            {
                return reads;
            }
        }
        let reads = allowed(&self.data, self.quoting).unwrap_or_else(|e| {
            tracing::error!("reading the graphs of the contracts: {e:#}");
            Reads::outputs(LEGACY_MAX_OUTPUTS)
        });
        *state = Some((Instant::now(), reads));
        reads
    }
}

impl Openings {
    /// What the hub's contracts read now, as its ledger asks for it
    /// (`licash_hub::Hub::read_with`, which takes it as `licash_hub::Reads`): from the graph it quotes and those of
    /// its contracts not ended. Where the hub quotes a graph before
    /// [`licash::recovery::WIDE_FROM`], no more than [`LEGACY_MAX_OUTPUTS`]
    /// outputs and no transaction lock.
    pub fn read_limit(&self) -> Arc<dyn Fn() -> Reads + Send + Sync> {
        let kept = Kept {
            data: self.data.clone(),
            quoting: self.timing().graph_id(),
            state: Mutex::new(None),
        };
        Arc::new(move || kept.reads())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::{hashes::Hash as _, OutPoint, Txid};

    fn insert(store: &Store, n: u8, state: &[u8]) {
        let deposit = OutPoint {
            txid: Txid::from_byte_array([n; 32]),
            vout: 0,
        };
        assert!(store
            .insert(&[n; 32], 0, true, false, &deposit, &[0; 32], state)
            .unwrap());
        store.save(&[n; 32], 0, true, &[0; 32], state).unwrap();
    }

    /// Wide only where the hub quotes a wide graph and every contract not
    /// ended is of one: one of a graph before, or one whose graph is not
    /// read, keeps it at 16, and ending it opens it.
    #[test]
    fn a_contract_of_a_graph_before_wide_or_unread_keeps_the_limit_at_16_until_it_ends() {
        let data = tempfile::tempdir().unwrap();
        let dir = crate::testing::hub_data(data.path());
        let store = Store::open(&dir).unwrap();
        let wide = licash::recovery::WIDE_FROM;
        let open = Reads::wide(100_000, false);
        let closed = Reads::outputs(LEGACY_MAX_OUTPUTS);
        assert_eq!(allowed(&dir, wide).unwrap(), open);
        assert_eq!(allowed(&dir, wide - 1).unwrap(), closed);

        insert(&store, 1, &crate::testing::opened_wide().hub);
        assert_eq!(allowed(&dir, wide).unwrap(), open);
        assert_eq!(allowed(&dir, wide - 1).unwrap(), closed);

        insert(&store, 2, &crate::testing::opened_slim().hub);
        assert_eq!(allowed(&dir, wide).unwrap(), closed);
        store.end(&[2; 32], 9).unwrap();
        assert_eq!(allowed(&dir, wide).unwrap(), open);

        insert(&store, 3, b"not a state");
        assert_eq!(allowed(&dir, wide).unwrap(), closed);
        store.end(&[3; 32], 9).unwrap();
        assert_eq!(allowed(&dir, wide).unwrap(), open);
    }

    #[test]
    fn signature_locks_follow_the_quoted_graph_even_beside_older_contracts() {
        let data = tempfile::tempdir().unwrap();
        let dir = crate::testing::hub_data(data.path());
        let store = Store::open(&dir).unwrap();
        let graph = licash::recovery::SIGNATURE_LOCKS_FROM;
        assert!(allowed(&dir, graph).unwrap().signature_locks);
        assert!(!allowed(&dir, graph - 1).unwrap().signature_locks);
        insert(&store, 1, &crate::testing::opened_points().hub);
        assert!(allowed(&dir, graph).unwrap().signature_locks);
        assert!(allowed(&dir, graph).unwrap().point_locks);
        assert!(!allowed(&dir, graph - 1).unwrap().signature_locks);
    }

    /// Point locks only where the hub quotes graph 21 or later and every
    /// contract not ended is of one: a contract of graph 20 keeps them off
    /// while wide, and ending it opens them.
    #[test]
    fn point_locks_are_read_only_while_every_contract_is_of_a_graph_that_reads_them() {
        let data = tempfile::tempdir().unwrap();
        let dir = crate::testing::hub_data(data.path());
        let store = Store::open(&dir).unwrap();
        let points = licash::recovery::POINT_LOCKS_FROM;
        let (wide, open) = (Reads::wide(100_000, false), Reads::wide(100_000, true));
        assert_eq!(allowed(&dir, points).unwrap(), open);
        assert_eq!(allowed(&dir, points - 1).unwrap(), wide);

        insert(&store, 1, &crate::testing::opened_points().hub);
        assert_eq!(allowed(&dir, points).unwrap(), open);
        assert_eq!(allowed(&dir, points - 1).unwrap(), wide);

        insert(&store, 2, &crate::testing::opened_wide().hub);
        assert_eq!(allowed(&dir, points).unwrap(), wide);
        store.end(&[2; 32], 9).unwrap();
        assert_eq!(allowed(&dir, points).unwrap(), open);

        insert(&store, 3, &crate::testing::opened_slim().hub);
        assert_eq!(
            allowed(&dir, points).unwrap(),
            Reads::outputs(LEGACY_MAX_OUTPUTS)
        );
    }

    /// A kept reading of wide contracts, point locks off, is read again
    /// once the contract that held them off ends, after [`RECHECK`].
    #[test]
    fn a_kept_reading_without_point_locks_is_read_again_where_the_hub_quotes_them() {
        let data = tempfile::tempdir().unwrap();
        let dir = crate::testing::hub_data(data.path());
        let store = Store::open(&dir).unwrap();
        insert(&store, 1, &crate::testing::opened_wide().hub);
        let kept = Kept {
            data: dir.clone(),
            quoting: licash::recovery::POINT_LOCKS_FROM,
            state: Mutex::new(None),
        };
        assert!(!kept.reads().point_locks);
        store.end(&[1; 32], 9).unwrap();
        assert!(!kept.reads().point_locks);
        let (at, reads) = kept.state.lock().unwrap().unwrap();
        *kept.state.lock().unwrap() = Some((at - RECHECK, reads));
        assert!(kept.reads().point_locks);
    }
}
