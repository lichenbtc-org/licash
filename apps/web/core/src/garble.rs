//! The holder's garbling in sub-workers: the wallet's worker has one core,
//! and a vault's opening builds 78 instances of seconds each, and uploads
//! ten more. A [`pool`] of dedicated workers, each running this same wasm
//! module (nothing more to download, no shared memory), builds them from
//! jobs the wallet's worker sends ([`licash_contracts::holder::pool`]).
//!
//! A job is a [`Request`]: the opening's [`GarbleSpec`] and what of it to
//! build. A worker keeps the garbler of the last spec it was asked about, as
//! making it (her dealing) takes seconds, and more than one request of an
//! opening go to each worker. Nothing here opens, funds or closes a vault:
//! it builds what the wallet's own machine would, from a spec the wallet's own
//! driver made.

use std::ops::Range;

use anyhow::{bail, ensure, Result};
use licash_contracts::holder::pool::{GarbleSpec, Garbling};

pub mod health;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub mod pool;

/// What a worker is asked to build.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// The commitment and hashlock of each instance of the numbers.
    Commitments(GarbleSpec, Range<u32>),
    /// Instance `i`, as the hub keeps it.
    Instance(GarbleSpec, u32),
}

const COMMITMENTS: u8 = 0;
const INSTANCE: u8 = 1;

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let (tag, a, b, spec) = match self {
            Request::Commitments(spec, numbers) => (COMMITMENTS, numbers.start, numbers.end, spec),
            Request::Instance(spec, i) => (INSTANCE, *i, 0, spec),
        };
        let mut out = vec![tag];
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&b.to_le_bytes());
        out.extend_from_slice(&spec.encode());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() > 9, "a request cut short");
        let a = u32::from_le_bytes(bytes[1..5].try_into()?);
        let b = u32::from_le_bytes(bytes[5..9].try_into()?);
        let spec = GarbleSpec::decode(&bytes[9..])?;
        match bytes[0] {
            COMMITMENTS => Ok(Request::Commitments(spec, a..b)),
            INSTANCE => Ok(Request::Instance(spec, a)),
            other => bail!("a request of kind {other}"),
        }
    }
}

/// A worker's garbler, kept for the spec it was made for.
#[derive(Default)]
pub struct Worker {
    last: Option<(GarbleSpec, Garbling)>,
}

impl Worker {
    /// What `request` asks for: a commitment and hashlock of 32 bytes each, one
    /// after another, or an instance's bytes.
    pub fn serve(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        let request = Request::decode(request)?;
        let (Request::Commitments(spec, _) | Request::Instance(spec, _)) = &request;
        if self.last.as_ref().is_none_or(|(last, _)| last != spec) {
            self.last = Some((spec.clone(), spec.prepare()));
        }
        let garbling = &self.last.as_ref().expect("made above").1;
        match request {
            Request::Commitments(_, numbers) => Ok(garbling
                .commitments(numbers)?
                .into_iter()
                .flat_map(|(commitment, hmsg)| [commitment, hmsg].concat())
                .collect()),
            Request::Instance(_, i) => garbling.instance(i),
        }
    }
}

/// The numbers of `count` instances (from 1) dealt to `workers` in runs, as
/// even as they go, none empty.
pub fn runs(count: u32, workers: usize) -> Vec<Range<u32>> {
    let workers = (workers.max(1) as u32).min(count.max(1));
    let (each, more) = (count / workers, count % workers);
    let mut next = 1;
    (0..workers)
        .map(|w| {
            let run = next..next + each + u32::from(w < more);
            next = run.end;
            run
        })
        .filter(|run| !run.is_empty())
        .collect()
}

/// What a worker's commitments reply holds: the pairs it was asked for.
pub fn pairs(reply: &[u8]) -> Result<Vec<([u8; 32], [u8; 32])>> {
    ensure!(
        reply.len().is_multiple_of(64),
        "a reply of {} bytes",
        reply.len()
    );
    Ok(reply
        .as_chunks::<64>()
        .0
        .iter()
        .map(|pair| {
            let (commitment, hmsg) = pair.split_at(32);
            (
                commitment.try_into().expect("32 bytes"),
                hmsg.try_into().expect("32 bytes"),
            )
        })
        .collect())
}

/// The sub-worker's one export: a [`Request`] served, with the garbler of
/// the last spec kept here.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn garble_run(request: Vec<u8>) -> Result<Vec<u8>, wasm_bindgen::JsValue> {
    thread_local! {
        static WORKER: std::cell::RefCell<Worker> = std::cell::RefCell::default();
    }
    console_error_panic_hook::set_once();
    WORKER
        .with_borrow_mut(|worker| worker.serve(&request))
        .map_err(|e| wasm_bindgen::JsValue::from_str(&format!("{e:#}")))
}

#[cfg(test)]
mod tests {
    use licash_contracts::holder::pool::GarbleSpec;

    use super::*;

    /// Four instances, two kept, under the mock statement: 12 bytes of a
    /// journal after the seed's, the counts and the statement's tag.
    fn spec() -> GarbleSpec {
        let mut bytes = vec![7; 32];
        bytes.extend([4, 0, 0, 0, 2, 0, 0, 0, 0, 3, 0, 0, 0, 1, 2, 3]);
        GarbleSpec::decode(&bytes).unwrap()
    }

    #[test]
    fn a_request_is_read_as_written() {
        for request in [
            Request::Commitments(spec(), 2..4),
            Request::Instance(spec(), 3),
        ] {
            assert_eq!(Request::decode(&request.encode()).unwrap(), request);
        }
        assert!(Request::decode(&[]).is_err());
        let mut other = Request::Instance(spec(), 1).encode();
        other[0] = 9;
        assert!(Request::decode(&other).is_err());
    }

    /// What the contracts crate pins of the garbler (the same pairs as her
    /// machine's, in any runs) is not built again here: a worker answers in
    /// the shape a pool reads, and keeps its garbler, unoptimized builds of
    /// instances being slow.
    #[test]
    fn a_worker_answers_in_runs_in_the_shape_a_pool_reads() {
        let mut worker = Worker::default();
        let mut ask = |request: Request| worker.serve(&request.encode());
        let both = pairs(&ask(Request::Commitments(spec(), 1..3)).unwrap()).unwrap();
        assert_eq!(both.len(), 2);
        let first = pairs(&ask(Request::Commitments(spec(), 1..2)).unwrap()).unwrap();
        assert_eq!(first, both[..1]);
        // 0 would be dealt her secrets, and 5 is no instance.
        assert!(ask(Request::Instance(spec(), 0)).is_err());
        assert!(ask(Request::Instance(spec(), 5)).is_err());
        assert!(ask(Request::Commitments(spec(), 1..6)).is_err());
        assert!(pairs(&[0; 63]).is_err());
    }

    #[test]
    fn instances_are_dealt_to_workers_in_even_runs() {
        assert_eq!(runs(78, 4), [1..21, 21..41, 41..60, 60..79]);
        assert_eq!(runs(78, 1), vec![1..79]);
        assert_eq!(runs(3, 8), [1..2, 2..3, 3..4]);
        assert_eq!(runs(78, 0), vec![1..79]);
        assert!(runs(0, 4).is_empty());
    }
}
