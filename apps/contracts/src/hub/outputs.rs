//! How many outputs of a branch the hub accepts of a spend, offer or lock,
//! from the graphs of its contracts: a contract of a graph before
//! [`licash::recovery::WIDE_FROM`] reads no spend of more than [`LEGACY_MAX_OUTPUTS`] outputs
//! a branch ([`licash::recovery::max_body_bytes`]), so while one is live
//! the hub could not cite such a spend against a claim of its notes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use licash::{
    recovery::wide,
    spend::{LEGACY_MAX_OUTPUTS, MAX_OUTPUTS},
};

use super::{store, store::Store, Hub, Openings};

/// How long a refusal to widen stands before the contracts are read again.
const RECHECK: Duration = Duration::from_secs(30);

/// The most outputs of a branch the contracts in `data` allow, with the
/// hub quoting graph `quoting` from now on: [`MAX_OUTPUTS`] if it quotes a
/// wide graph ([`wide`]) and every opening not given up nor ended is of
/// one, else [`LEGACY_MAX_OUTPUTS`]. An opening whose graph is not read (of
/// a format this build does not read, or a state that does not decode)
/// allows no more.
pub(super) fn allowed(data: &std::path::Path, quoting: u32) -> Result<usize> {
    if !wide(quoting) {
        return Ok(LEGACY_MAX_OUTPUTS);
    }
    let all_wide = Store::live(data)?.into_iter().all(|(format, state)| {
        [store::FORMAT, store::OWN_KEY].contains(&format)
            && Hub::peek(&state).is_ok_and(|peek| wide(peek.base.parts().graph.id))
    });
    Ok(if all_wide {
        MAX_OUTPUTS
    } else {
        LEGACY_MAX_OUTPUTS
    })
}

/// [`allowed`] kept: once wide, always, as the hub quotes no graph before
/// [`licash::recovery::WIDE_FROM`] again within a run, and a graph read does not change; a
/// refusal is read again after [`RECHECK`], so that a flood of requests of
/// more outputs reads the contracts no more than that often.
struct Kept {
    data: PathBuf,
    quoting: u32,
    state: Mutex<Option<(Instant, usize)>>,
}

impl Kept {
    fn max_outputs(&self) -> usize {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, most)) = *state {
            if most == MAX_OUTPUTS || at.elapsed() < RECHECK {
                return most;
            }
        }
        let most = allowed(&self.data, self.quoting).unwrap_or_else(|e| {
            tracing::error!("reading the graphs of the contracts: {e:#}");
            LEGACY_MAX_OUTPUTS
        });
        *state = Some((Instant::now(), most));
        most
    }
}

impl Openings {
    /// The most outputs of a branch the hub accepts now, as its ledger
    /// asks for it (`licash_hub::Hub::limit_outputs_with`): from the
    /// graph it quotes and those of its contracts not ended. Where the hub
    /// quotes a graph before [`licash::recovery::WIDE_FROM`], none beyond
    /// [`LEGACY_MAX_OUTPUTS`].
    pub fn output_limit(&self) -> Arc<dyn Fn() -> usize + Send + Sync> {
        let kept = Kept {
            data: self.data.clone(),
            quoting: self.timing().graph_id(),
            state: Mutex::new(None),
        };
        Arc::new(move || kept.max_outputs())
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
        assert_eq!(allowed(&dir, wide).unwrap(), MAX_OUTPUTS);
        assert_eq!(allowed(&dir, wide - 1).unwrap(), LEGACY_MAX_OUTPUTS);

        insert(&store, 1, &crate::testing::opened_wide().hub);
        assert_eq!(allowed(&dir, wide).unwrap(), MAX_OUTPUTS);
        assert_eq!(allowed(&dir, wide - 1).unwrap(), LEGACY_MAX_OUTPUTS);

        insert(&store, 2, &crate::testing::opened_slim().hub);
        assert_eq!(allowed(&dir, wide).unwrap(), LEGACY_MAX_OUTPUTS);
        store.end(&[2; 32], 9).unwrap();
        assert_eq!(allowed(&dir, wide).unwrap(), MAX_OUTPUTS);

        insert(&store, 3, b"not a state");
        assert_eq!(allowed(&dir, wide).unwrap(), LEGACY_MAX_OUTPUTS);
        store.end(&[3; 32], 9).unwrap();
        assert_eq!(allowed(&dir, wide).unwrap(), MAX_OUTPUTS);
    }
}
