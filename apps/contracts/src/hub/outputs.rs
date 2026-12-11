//! What the hub accepts of a spend, offer or lock, from the graphs of its
//! contracts: a contract of a graph before [`licash::recovery::WIDE_FROM`]
//! reads no spend of more than [`LEGACY_MAX_OUTPUTS`] outputs a branch
//! ([`licash::recovery::max_body_bytes`]) and no transaction lock
//! ([`licash::recovery::TX_LOCK_FROM`], the same graph), so while one is live
//! the hub could not cite such a spend or lock against a claim of its notes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use licash::{recovery::wide, spend::LEGACY_MAX_OUTPUTS};

use super::{store, store::Store, Hub, Openings};

/// What the hub's contracts read, as its ledger takes it
/// (`licash_hub::Reads`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reads {
    pub outputs: usize,
    /// The most bytes of a transaction a transaction lock names, if every
    /// contract reads such a lock.
    pub tx_lock_bytes: Option<usize>,
}

impl Reads {
    fn outputs(outputs: usize) -> Self {
        Self {
            outputs,
            tx_lock_bytes: None,
        }
    }

    fn wide(tx_lock_bytes: usize) -> Self {
        Self {
            outputs: licash::spend::MAX_OUTPUTS,
            tx_lock_bytes: Some(tx_lock_bytes),
        }
    }
}

/// How long a refusal to widen stands before the contracts are read again.
const RECHECK: Duration = Duration::from_secs(30);

/// What the contracts in `data` read, with the hub quoting graph `quoting`
/// from now on: of a wide graph ([`wide`]) and every opening not given up nor
/// ended is of one, [`MAX_OUTPUTS`](licash::spend::MAX_OUTPUTS) and
/// transaction locks, of the fewest bytes of a transaction any of them
/// reads, else [`LEGACY_MAX_OUTPUTS`] and none. An opening whose graph is
/// not read (of a format this build does not read, or a state that does not
/// decode) allows no more.
pub(super) fn allowed(data: &std::path::Path, quoting: u32) -> Result<Reads> {
    let legacy = Reads::outputs(LEGACY_MAX_OUTPUTS);
    if !wide(quoting) {
        return Ok(legacy);
    }
    let mut bytes = super::terms::quoted_limits().max_transaction_bytes as usize;
    for (format, state) in Store::live(data)? {
        if ![store::FORMAT, store::OWN_KEY].contains(&format) {
            return Ok(legacy);
        }
        match Hub::peek(&state) {
            Ok(peek) if wide(peek.base.parts().graph.id) => {
                bytes = bytes.min(peek.base.parts().limits.max_transaction_bytes as usize);
            }
            _ => return Ok(legacy),
        }
    }
    Ok(Reads::wide(bytes))
}

/// [`allowed`] kept: once wide, always, as the hub quotes no graph before
/// [`licash::recovery::WIDE_FROM`] again within a run, and a graph read does
/// not change; a refusal is read again after [`RECHECK`], so that a flood of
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
            if reads.tx_lock_bytes.is_some() || at.elapsed() < RECHECK {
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
        let open = Reads::wide(100_000);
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
}
