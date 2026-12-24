//! Her garbling as a job apart from her machine: what one instance of her
//! opening is built from, for another worker (a browser's, where there are
//! no threads) to build it. A [`GarbleSpec`] carries her garbler's seed, the
//! opening's recipe and its statement; whoever has it [`prepare`s](GarbleSpec::prepare)
//! her garbler and builds the commitments or the bytes of the instances
//! asked of it, the same as her machine's own would be.
//!
//! The seed gives her instances and dealing, so a spec goes to her own code
//! alone, never to a hub or a page.

use std::{
    ops::Range,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, PoisonError,
    },
};

use anyhow::{bail, ensure, Result};
use lichen_babe::{opening::Garbler, setup::Hash, statement::Kind, Suite};
use lichen_btc::keys::Seed;
use rand_core::{OsRng, RngCore};

use crate::MAX_INSTANCES;

/// A pool's commitments that are not what her own garbler builds, found by
/// building one of them here: the pool is wrong, not the hub's terms.
#[derive(Debug)]
pub struct Mismatch {
    /// The instance checked (from 1).
    pub instance: u32,
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the commitment given for instance {} is not the one her garbler builds",
            self.instance
        )
    }
}

impl std::error::Error for Mismatch {}

/// The statement the instances are garbled for, of those a worker takes: a
/// key of her own, which only her machine has, is not one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Statement {
    Mock(Suite),
    Sp1([u8; 32]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GarbleSpec {
    seed: [u8; 32],
    instances: u32,
    kept: u32,
    statement: Statement,
    journal: Vec<u8>,
}

impl GarbleSpec {
    pub(crate) fn new(
        seed: [u8; 32],
        instances: u32,
        kept: u32,
        kind: &Kind,
        journal: &[u8],
    ) -> Result<Self> {
        let statement = match kind {
            Kind::Mock(suite) => Statement::Mock(*suite),
            Kind::Sp1(program) => Statement::Sp1(*program),
            _ => bail!("only a statement under SP1's public setup is garbled apart"),
        };
        let spec = Self {
            seed,
            instances,
            kept,
            statement,
            journal: journal.to_vec(),
        };
        spec.check()?;
        Ok(spec)
    }

    /// What her garbler asserts of its numbers, for it not to panic.
    fn check(&self) -> Result<()> {
        ensure!(
            0 < self.kept && self.kept < self.instances && self.instances <= MAX_INSTANCES.into(),
            "keeping {} of {} instances",
            self.kept,
            self.instances
        );
        Ok(())
    }

    /// How many instances the opening garbles.
    pub fn instances(&self) -> u32 {
        self.instances
    }

    /// An instance's number (from 1) chosen at random: where a pool's
    /// commitments are checked ([`crate::opening::Holder::step_with_spot`]).
    pub fn spot(&self) -> u32 {
        OsRng.next_u32() % self.instances + 1
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(80 + self.journal.len());
        out.extend_from_slice(&self.seed);
        out.extend_from_slice(&self.instances.to_le_bytes());
        out.extend_from_slice(&self.kept.to_le_bytes());
        match self.statement {
            Statement::Mock(Suite::Bn254) => out.push(0),
            Statement::Mock(Suite::Bls12_381) => out.push(2),
            Statement::Sp1(program) => {
                out.push(1);
                out.extend_from_slice(&program);
            }
        }
        out.extend_from_slice(&(self.journal.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.journal);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut at = 0;
        let mut take = |n: usize| -> Result<&[u8]> {
            let end = at + n;
            ensure!(end <= bytes.len(), "a garbling job cut short");
            let part = &bytes[at..end];
            at = end;
            Ok(part)
        };
        let seed: [u8; 32] = take(32)?.try_into()?;
        let instances = u32::from_le_bytes(take(4)?.try_into()?);
        let kept = u32::from_le_bytes(take(4)?.try_into()?);
        let statement = match take(1)?[0] {
            0 => Statement::Mock(Suite::Bn254),
            1 => Statement::Sp1(take(32)?.try_into()?),
            2 => Statement::Mock(Suite::Bls12_381),
            other => bail!("a statement of kind {other}"),
        };
        let length = u32::from_le_bytes(take(4)?.try_into()?) as usize;
        let journal = take(length)?.to_vec();
        ensure!(at == bytes.len(), "a garbling job with more after it");
        let spec = Self {
            seed,
            instances,
            kept,
            statement,
            journal,
        };
        spec.check()?;
        Ok(spec)
    }

    /// Her garbler: her dealing is made here, which takes seconds, once for
    /// as long as the last garblers asked for are kept ([`keep_garblers`]).
    pub fn garbler(&self) -> Arc<Garbler> {
        let most = KEPT_GARBLERS.load(Ordering::Relaxed);
        if most == 0 {
            return Arc::new(self.made());
        }
        // Kept by a hash of what makes it, not by the seed itself.
        let key = licash::crypto::tagged_hash("licash/contract/garbler", &[&self.encode()]);
        let mut kept = GARBLERS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = kept.iter().position(|(known, _)| *known == key) {
            let hit = kept.remove(at);
            let garbler = Arc::clone(&hit.1);
            kept.insert(0, hit);
            return garbler;
        }
        // Not made holding the lock: another garbler may be asked for.
        drop(kept);
        let garbler = Arc::new(self.made());
        let mut kept = GARBLERS.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|(known, _)| *known != key);
        kept.insert(0, (key, Arc::clone(&garbler)));
        kept.truncate(most);
        garbler
    }

    fn made(&self) -> Garbler {
        let kind = match self.statement {
            Statement::Mock(suite) => Kind::Mock(suite),
            Statement::Sp1(program) => Kind::Sp1(program),
        };
        Garbler::new(
            &Seed::new(self.seed),
            self.instances,
            self.kept,
            &kind,
            &self.journal,
        )
    }

    /// Her garbler, for whoever builds instances from the spec.
    pub fn prepare(&self) -> Garbling {
        Garbling {
            garbler: self.garbler(),
            instances: self.instances,
        }
    }
}

/// How many garblers are kept, none unless [`keep_garblers`] says: those of
/// the openings being carried on, whose dealing (seconds of work, in a
/// browser) is not made again by each call that loads one.
static KEPT_GARBLERS: AtomicUsize = AtomicUsize::new(0);

/// Keep the last `most` garblers asked for, for the process's life: a
/// browser's wallet, whose calls would otherwise each make the dealing
/// again, at the memory of each kept.
pub fn keep_garblers(most: usize) {
    KEPT_GARBLERS.store(most, Ordering::Relaxed);
    let mut kept = GARBLERS.lock().unwrap_or_else(PoisonError::into_inner);
    kept.truncate(most);
}

static GARBLERS: Mutex<Vec<([u8; 32], Arc<Garbler>)>> = Mutex::new(Vec::new());

/// Her garbler, made once for the instances asked of it.
pub struct Garbling {
    garbler: Arc<Garbler>,
    instances: u32,
}

impl Garbling {
    /// The commitment and hashlock of each instance of `numbers` (from 1),
    /// one after another: the pairs her machine keeps of all of them.
    pub fn commitments(&self, numbers: Range<u32>) -> Result<Vec<(Hash, Hash)>> {
        ensure!(
            numbers.start >= 1 && numbers.end <= self.instances + 1,
            "instances {numbers:?} of {}",
            self.instances
        );
        Ok(numbers
            .map(|i| {
                let instance = self.garbler.instance(i);
                (instance.commitment(), instance.hmsg())
            })
            .collect())
    }

    /// Instance `i` (from 1) as the hub keeps it.
    pub fn instance(&self, i: u32) -> Result<Vec<u8>> {
        // Instance 0 would be dealt the secrets themselves.
        ensure!(
            (1..=self.instances).contains(&i),
            "instance {i} of {}",
            self.instances
        );
        Ok(self.garbler.instance(i).to_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> GarbleSpec {
        GarbleSpec::new([7; 32], 4, 2, &Kind::Mock(Suite::Bn254), b"journal").unwrap()
    }

    #[test]
    fn a_spec_is_read_as_written_and_nothing_else_is() {
        let spec = spec();
        let bytes = spec.encode();
        assert_eq!(GarbleSpec::decode(&bytes).unwrap(), spec);
        let sp1 = GarbleSpec::new([7; 32], 78, 10, &Kind::Sp1([3; 32]), b"j").unwrap();
        assert_eq!(GarbleSpec::decode(&sp1.encode()).unwrap(), sp1);
        assert!(GarbleSpec::decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(GarbleSpec::decode(&[bytes.clone(), vec![0]].concat()).is_err());
        let mut bad = bytes;
        bad[36..40].copy_from_slice(&4u32.to_le_bytes());
        assert!(GarbleSpec::decode(&bad).is_err(), "keeping all of them");
        assert!(GarbleSpec::new([7; 32], 4, 2, &Kind::Risc0([1; 32]), b"").is_err());
    }

    /// Whatever worker garbles builds what her machine's garbler builds,
    /// in whatever pieces, and none of the instances numbered out of range
    /// (0 is dealt the secrets themselves).
    #[test]
    fn a_worker_builds_her_garblers_instances() {
        let spec = spec();
        let garbler = Garbler::new(
            &Seed::new([7; 32]),
            4,
            2,
            &Kind::Mock(Suite::Bn254),
            b"journal",
        );
        let worker = GarbleSpec::decode(&spec.encode()).unwrap().prepare();
        let whole = worker.commitments(1..5).unwrap();
        for (i, (commitment, hmsg)) in whole.iter().enumerate() {
            let own = garbler.instance(i as u32 + 1);
            assert_eq!((*commitment, *hmsg), (own.commitment(), own.hmsg()));
        }
        let pieces = [worker.commitments(1..3), worker.commitments(3..5)];
        assert_eq!(pieces.map(Result::unwrap).concat(), whole);
        assert_eq!(worker.instance(2).unwrap(), garbler.instance(2).to_bytes());
        assert!(worker.instance(0).is_err());
        assert!(worker.instance(5).is_err());
        assert!(worker.commitments(0..2).is_err());
        assert!(worker.commitments(1..6).is_err());
    }
}
