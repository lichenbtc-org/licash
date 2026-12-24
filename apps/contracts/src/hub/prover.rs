//! The hub's prover of its statement: `licash-sp1` (`LICASH_HP_PROVER`
//! names another), one proof at a time, on the GPU if the container has
//! one, else on the CPU (sp1/host).
//!
//! The hub commits to a proof when it responds to a claim: its assertion
//! must confirm before her `respond_timeout`, `w_a` blocks after the
//! response. So it responds only to what its prover can still prove in
//! time ([`Prover::admit`]): a claim it withholds a response from is paid
//! what she asks by her timeout, as a response it can't assert in time
//! would be, less the fees, and without delaying the proofs it did commit
//! to. Contested at once by many holders, it spends its prover on the
//! largest stakes.
//!
//! Its speed is measured, not assumed: at startup the prover is probed
//! (its device, its Groth16 setup, its memory) and, once per device,
//! benchmarked (`licash-sp1 bench`, kept in `sp1-proofs/bench.json`). Until
//! then, or if anything is missing, the hub is not ready to prove, and
//! responds to no claim: its operator is alerted.
//!
//! Each proof's work is in `sp1-proofs/<id>/`: its input, frozen once it
//! first holds (the journal depends on Base alone, so a proof of it holds
//! for the contract whatever blocks followed), its log, and `proof.json`.
//! A proof stopped is made again whole. (RISC Zero's prover kept its work
//! in `hp-proofs/`, which this one neither reads nor clears.)
//!
//! A contract's curve is its graph's ([`licash_contract::suite`]): its
//! proof is made on BLS12-381 by a second command alone
//! (`LICASH_HP_PROVER_BLS12_381`, none by default), on this machine, one
//! proof at a time with the others, never on a rented one. It is probed
//! and benchmarked apart, its report kept in
//! `sp1-proofs/bench-bls12-381.json`, both yielding to any other work. Not
//! configured or not ready, the claims of BLS12-381 contracts get no
//! response and BN254 proving is as without it. Not the other way round:
//! the hub's own prover plans and proves only while the first command is
//! ready, so it proves on BLS12-381 only while its BN254 prover is ready
//! too.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context as _, Result};
use licash::recovery::{Evidence, COMPACT_FROM};
use licash::spend::ChainProfile;
use lichen_babe::Suite;

/// Cycles the statement takes for each header of an input, and for each
/// other byte (its filing, evidence and transactions). "Cycles" are SP1's
/// gas, its model of what proving a run costs, as `licash-sp1 hp-exec`
/// says them and its benchmark measures them ([`Speed`]). Of the programs
/// before the compact filing's, which hash each header in software and
/// more than once (measured under RISC Zero, 28 k a header).
pub(super) const HEADER_CYCLES: u64 = 28_000;
/// Of the program that decides the compact filing, which hashes each
/// header once, on the zkVM's accelerator: 3,000 headers more took 28.2 M
/// cycles on 73.0 M under RISC Zero (9.4 k each), 10 k with a margin of
/// its own.
pub(super) const COMPACT_HEADER_CYCLES: u64 = 10_000;
/// Of SP1's program: the benchmark's answered input (`sp1/host/bench.bin`),
/// 15 headers and 26.1 kB more of which 2.0 kB of a spend's body cited by
/// its signatures, took 65.4 M; the statement's input of funded notes,
/// 21.0 kB, 76.9 M (40.6 M under RISC Zero); and of 32 notes each cited
/// from a spend of one output, 34.5 kB of which 7.8 kB of bodies, 70.6 M.
/// What a byte costs is mostly the notes it names, each hashed to the
/// curve, whose field arithmetic SP1 does not accelerate (RISC Zero did):
/// the funded notes name the most a byte. Set by them: read 3% under, the
/// others 55% and 52% over.
pub(super) const BYTE_CYCLES: u64 = 4_200;

/// Cycles each byte of a spend's body costs where the spend is cited by
/// its owners' signatures ([`Evidence::Signed`]): hashed to its id and read
/// at the inputs relied on alone. 32 spends of the largest bodies took
/// 13.5 M more than as many of the least, for 470 kB more of bodies (29 a
/// byte): 40 with a margin.
pub(super) const BODY_BYTE_CYCLES: u64 = 40;

/// The bytes of `evidence`'s spends cited by their signatures that are
/// their bodies, which cost [`BODY_BYTE_CYCLES`] a byte, not
/// [`BYTE_CYCLES`].
pub(super) fn body_bytes(evidence: &[Evidence]) -> u64 {
    (evidence.iter())
        .map(|e| match e {
            Evidence::Signed { body, .. } => body.len() as u64,
            _ => 0,
        })
        .sum()
}

/// Cycles a chained statement takes beyond its filing, signatures and the
/// headers it reads itself: the openings of the blocks the exit and the
/// claim's judgment read (32 levels of hashes each, 70 at most; 0.3 M
/// measured with a handful), the receipt's journal, and its resolution.
pub(super) const OPENING_CYCLES: u64 = 1_000_000;

/// What verifying the chain's proof a statement or a batch verifies costs:
/// a recursion proof more, which a unit's seconds count ([`Speed`]). A
/// batch verifying the one before took 1.7 s more on an RTX 3090 than one
/// verifying none, 1.3 units' time (5.4 M): 6 M.
pub(super) const RESOLVE_CYCLES: u64 = 6_000_000;

/// The headers after the chain's receipt that a chained statement reads
/// itself, at most: the blocks that carry the work asked on the last one,
/// whose depth is the network's floor and a day's more at the most
/// (`terms::MAX_EXTRA_WORK`), and a few.
pub(super) const TAIL_HEADERS: u64 = 160;

/// Cycles each header costs the chain program, measured with `chain-exec`
/// under RISC Zero: 12.5 k on 1,504 headers, 14 k with a margin. (SP1's
/// took 0.3 M for a batch of 4.)
pub(super) const CHAIN_HEADER_CYCLES: u64 = 14_000;

/// The cycles of a batch of `blocks` headers of the chain: its headers, and
/// the segments that make a batch's fixed cost (measured 0.2 M) and its
/// resolution.
pub(super) fn chain_batch_cycles(blocks: u32) -> u64 {
    CHAIN_HEADER_CYCLES * u64::from(blocks) + 500_000 + RESOLVE_CYCLES
}

/// The cycles of each header of a contract of graph `graph`, by the program
/// it was opened under: that of the compact filing's id on
/// ([`COMPACT_FROM`]), the one before's below.
pub(super) fn header_cycles(graph: u32) -> u64 {
    match graph >= COMPACT_FROM {
        true => COMPACT_HEADER_CYCLES,
        false => HEADER_CYCLES,
    }
}

/// Cycles the check of her request's signatures takes under a v4 Base,
/// beyond its keys' bytes: the answered input under a v4 Base took 5.8 M
/// cycles more for 1,570 bytes more (73.4 M). Counted for every contract.
pub(super) const SIGNATURE_CYCLES: u64 = 3_000_000;

/// What the benchmark may be off by on a real proof.
pub(super) const MARGIN: f64 = 1.3;

/// Not seen in this many polls, a contract's proof is no longer needed:
/// its assertion confirmed, or her timeout paid her. A poll that failed
/// for a contract is no reason to drop its proof.
pub(super) const FORGET_POLLS: u64 = 10;

/// After a prover failure, or a failed probe, how long until it is tried
/// again.
const RETRY: Duration = Duration::from_secs(60);
const REPROBE: Duration = Duration::from_secs(15 * 60);

/// BLS12-381 as the prover's commands and reports name it.
const BLS12_381: &str = "bls12-381";
/// Its benchmark's report, in `sp1-proofs/`.
const BLS_BENCH: &str = "bench-bls12-381.json";
/// How long the second command's probe is waited for: it holds the one
/// worker.
const PROBE_WITHIN: Duration = Duration::from_secs(5 * 60);
/// How long its benchmark, two proofs, may take: a rented machine's is given
/// 45 minutes on its GPU, and on a CPU one proof alone has taken an hour.
const BENCH_WITHIN: Duration = Duration::from_secs(6 * 3600);

use super::chain::HubChain;
use super::remote::{self, Remote};
use super::setups::{self, Setups};
use super::Alert;

/// The prover's speed, as benchmarked: the cycles a segment holds, the
/// seconds a segment takes (proved, lifted and joined), and those of the
/// wrap every proof ends with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Speed {
    pub device: String,
    pub segment_cycles: u64,
    pub segment: f64,
    pub tail: f64,
}

impl Speed {
    pub(super) fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(Self {
            device: v["device"].as_str()?.to_owned(),
            segment_cycles: v["segment_cycles"].as_u64().filter(|c| *c > 0)?,
            segment: v["segment"].as_f64()?,
            tail: v["tail"].as_f64()?,
        })
    }

    /// This speed with each proof taking `by` times as long: what the
    /// operator says of its prover ([`Prover::scale`]).
    fn scaled(&self, by: f64) -> Self {
        Self {
            segment: self.segment * by,
            tail: self.tail * by,
            ..self.clone()
        }
    }

    /// The seconds a proof of `cycles` takes, with the margin.
    pub fn seconds(&self, cycles: u64) -> f64 {
        let segments = cycles.div_ceil(self.segment_cycles) as f64;
        MARGIN * (segments * self.segment + self.tail)
    }
}

/// Whether the hub may respond to a claim ([`Prover::admit`]).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Admission {
    Admit,
    /// Not yet: the prover is being probed, or the claim was first seen on
    /// this poll.
    Wait,
    /// Not: why.
    Withhold(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Readiness {
    Ready(Speed),
    NotReady(String),
}

/// The second command, of BLS12-381, as the hub found it.
#[derive(Default)]
struct Second {
    status: Status,
    /// The programs its probe found installed.
    programs: Vec<[u8; 32]>,
    /// While not ready: when to probe it again.
    retry: Option<Instant>,
    /// What the operator was last told of its not being ready.
    told: Option<String>,
    /// The contracts whose proof the operator was told cannot be made.
    unproven: HashSet<[u8; 32]>,
    /// Whether its last probe answered for BLS12-381 with the program
    /// installed, whatever its problems: it then tests holders' setups.
    tests: bool,
    /// What the operator was last told of the setups it is yet to test.
    waiting: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Status {
    Unprobed,
    NotReady(String),
    /// Probed, on this device, and not benchmarked on it.
    Unmeasured(String),
    Ready(Speed),
}

impl Default for Status {
    fn default() -> Self {
        Self::NotReady("no prover of it is configured (LICASH_HP_PROVER_BLS12_381)".into())
    }
}

impl Second {
    /// Whether it is to be probed or benchmarked.
    fn due(&self) -> bool {
        match self.status {
            Status::Unprobed | Status::Unmeasured(_) => true,
            Status::NotReady(_) => self.retry.is_some_and(|r| r <= Instant::now()),
            Status::Ready(_) => false,
        }
    }
}

fn no_bls(why: &str) -> String {
    format!("its proof is on BLS12-381, which the hub cannot prove now: {why}")
}

fn not_ready(why: &str) -> String {
    format!(
        "the hub's prover is not ready, so it responds to no contested claim (her timeout \
         pays her what she claims): {why}"
    )
}

/// The cycles of a statement's input of `headers` headers of `per_header`
/// cycles each ([`header_cycles`]) and `other` bytes besides.
pub(super) fn cycles(per_header: u64, headers: u64, other: u64) -> u64 {
    per_header * headers + BYTE_CYCLES * other
}

/// [`cycles`] of an input of which `bodies` of the `other` bytes are spends'
/// bodies ([`body_bytes`]).
pub(super) fn cycles_with_bodies(per_header: u64, headers: u64, other: u64, bodies: u64) -> u64 {
    let bodies = bodies.min(other);
    cycles(per_header, headers, other - bodies) + BODY_BYTE_CYCLES * bodies
}

/// The cycles of the largest proof of an exit a contract commits the hub
/// to: of each of its `headers`, from its checkpoint to its close, and of
/// its Base (`base` bytes), its publication (`publication` bytes at most),
/// as much evidence again and its exit's transactions (8 kB), and of her
/// request's signatures.
///
/// Of a chained contract ([`licash::recovery::chained`]) not of its age: the
/// headers it reads itself, the work it asks on the last block of its exit,
/// and what its openings and their receipt's resolution take.
pub(super) fn worst_cycles(headers: u32, publication: u32, base: usize, graph: u32) -> u64 {
    let other = base as u64 + 2 * u64::from(publication) + 8_192;
    if licash::recovery::chained(graph) {
        let tail = cycles(header_cycles(graph), TAIL_HEADERS, other);
        return tail + SIGNATURE_CYCLES + OPENING_CYCLES + RESOLVE_CYCLES;
    }
    cycles(header_cycles(graph), u64::from(headers), other) + SIGNATURE_CYCLES
}

/// The cycles of the statement's input `bytes` (`HubInput::to_bytes`):
/// Base, then the exit's headers; of a contract of graph `graph`. The
/// bodies of the spends it cites by their signatures count as such, if it
/// reads as an input; all its bytes as others' if not.
pub(super) fn input_cycles(bytes: &[u8], graph: u32) -> u64 {
    let bodies = licash_hp::HubInput::from_bytes(bytes).map_or(0, |i| body_bytes(&i.evidence));
    let word = |at: usize| {
        bytes.get(at..at + 4).map_or(0, |w| {
            u32::from_be_bytes(w.try_into().unwrap_or_default()) as usize
        })
    };
    let headers = word(4 + word(0)) as u64;
    let other = (bytes.len() as u64).saturating_sub(80 * headers);
    let chained = match licash::recovery::chained(graph) && !bytes.is_empty() {
        true => OPENING_CYCLES + RESOLVE_CYCLES,
        false => 0,
    };
    cycles_with_bodies(header_cycles(graph), headers, other, bodies) + chained
}

/// The target time between blocks of `profile`, in seconds.
pub(super) fn spacing(profile: ChainProfile) -> f64 {
    f64::from(profile.block_seconds())
}

/// A proof to plan: the last tip at which it must exist (its assertion
/// broadcast then confirms in time), the height from which it can be made
/// (its response and disclosure buried), its cycles and the seconds it
/// was proven for already, and whether only the hub's own prover makes it
/// (under its holder's own setup, which no rented machine holds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Work {
    pub deadline: u32,
    pub release: u32,
    pub cycles: u64,
    pub elapsed: f64,
    pub local: bool,
    pub suite: Suite,
}

/// Who proves, as planned: a prover free from `at` seconds from now, of
/// `speed`; the hub's own (`local`) or a machine it rents.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lane {
    pub at: f64,
    /// On BN254.
    pub speed: Speed,
    /// On BLS12-381: of the hub's own prover alone, once its second
    /// command is ready.
    pub bls12_381: Option<Speed>,
    pub local: bool,
    /// The slot it is ([`LOCAL`], or a machine's): none for one not
    /// rented yet.
    pub slot: Option<u64>,
    /// Planned as failing once ([`Lane::takes`]): the seconds from a proof
    /// failing on it to its being made again in full elsewhere. Some for a
    /// machine rented, as the hub commits to proofs: its host may withhold
    /// or delay a proof, so one is committed to only with time for another.
    pub retry: Option<f64>,
}

impl Work {
    fn seconds(&self, speed: &Speed) -> f64 {
        (speed.seconds(self.cycles) - self.elapsed).max(0.0)
    }
}

impl Lane {
    fn speed_on(&self, suite: Suite) -> Option<&Speed> {
        match suite {
            Suite::Bn254 => Some(&self.speed),
            Suite::Bls12_381 => self.bls12_381.as_ref(),
        }
    }

    /// The seconds `work` takes on it as planned, if it makes it: once, or,
    /// of a lane planned as failing, its time to fail late ([`OVERRUN`]
    /// past it, and [`failing_noticed`]), and then a full proof again after
    /// [`Lane::retry`].
    fn takes(&self, work: &Work) -> Option<f64> {
        if work.local && !self.local {
            return None;
        }
        Some(self.takes_cycles(work.seconds(self.speed_on(work.suite)?)))
    }

    fn takes_cycles(&self, seconds: f64) -> f64 {
        match self.retry {
            Some(pause) => 2.0 * seconds + OVERRUN + failing_noticed() + pause,
            None => seconds,
        }
    }
}

/// The lane each of `jobs` is made on in time, if any: made earliest
/// deadline first (then by id) from `tip`, a block every `spacing` seconds,
/// each on the lane that finishes it first. A job that would finish late
/// on every lane is left out, and takes no time from those after. With one
/// lane, the one prover proving one proof after another.
pub(super) fn schedule(
    jobs: &[([u8; 32], Work)],
    lanes: &[Lane],
    tip: u32,
    spacing: f64,
) -> HashMap<[u8; 32], Option<usize>> {
    let mut order: Vec<_> = jobs.iter().collect();
    order.sort_by_key(|(id, w)| (w.deadline, *id));
    let mut free: Vec<f64> = lanes.iter().map(|l| l.at).collect();
    let mut placed = HashMap::new();
    for (id, w) in order {
        let release = f64::from(w.release.saturating_sub(tip)) * spacing;
        let by = f64::from((w.deadline + 1).saturating_sub(tip)) * spacing;
        let best = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, lane)| Some((i, f64::max(free[i], release) + lane.takes(w)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let lane = best.filter(|(_, end)| w.deadline >= tip && *end <= by);
        if let Some((i, end)) = lane {
            free[i] = end;
        }
        placed.insert(*id, lane.map(|(i, _)| i));
    }
    placed
}

/// Which of `jobs` are made in time on `lanes` ([`schedule`]).
pub(super) fn plan(
    jobs: &[([u8; 32], Work)],
    lanes: &[Lane],
    tip: u32,
    spacing: f64,
) -> HashMap<[u8; 32], bool> {
    schedule(jobs, lanes, tip, spacing)
        .into_iter()
        .map(|(id, lane)| (id, lane.is_some()))
        .collect()
}

/// The seconds `lanes` take to make one proof of each of `proofs` (its
/// curve and cycles), all free now, each on the lane that finishes it
/// first. One no lane makes takes none.
fn makespan(proofs: &[(Suite, u64)], lanes: &[Lane]) -> f64 {
    let mut free: Vec<f64> = lanes.iter().map(|l| l.at).collect();
    let mut sorted = proofs.to_vec();
    // The largest first: the closest to the best of list scheduling.
    sorted.sort_unstable_by_key(|(_, cycles)| std::cmp::Reverse(*cycles));
    for (suite, c) in sorted {
        let best = (0..lanes.len())
            .filter_map(|i| {
                let seconds = lanes[i].speed_on(suite)?.seconds(c);
                Some((i, free[i] + lanes[i].takes_cycles(seconds)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, end)) = best {
            free[i] = end;
        }
    }
    free.into_iter().fold(0.0, f64::max)
}

/// A proof the hub committed to: its response is on chain.
#[derive(Clone, Debug)]
struct Job {
    program: [u8; 32],
    suite: Suite,
    deadline: u32,
    release: u32,
    cycles: u64,
    /// Its input, once frozen: until then it can't be made.
    frozen: bool,
    proven: bool,
    seen: u64,
    /// While failing: when to try again.
    retry: Option<Instant>,
    /// How many times its proof failed in a row.
    failures: u32,
}

/// A claim the hub would respond to, if its prover has room: what
/// responding saves it, and its proof's cycles.
#[derive(Clone, Debug)]
struct Candidate {
    suite: Suite,
    stake: u64,
    cycles: u64,
    first: u64,
    seen: u64,
    deadline: u32,
    release: u32,
}

/// The slot of the hub's own prover; a machine rented is another.
pub(super) const LOCAL: u64 = 0;

/// What a rented machine's proof is planned to take over what its
/// reference's benchmark says ([`Pool::speed`]): machines differ, and one
/// slower than that is let go of.
pub(super) const RENTED_MARGIN: f64 = 1.5;

/// The seconds past its planned time a machine rented is given to send a
/// proof before it is taken to fail.
const OVERRUN: f64 = 180.0;

/// The seconds a machine rented failing a proof (sending none, never
/// stopping) costs past [`OVERRUN`] before it is made again elsewhere: the
/// wait before it is taken as lost ([`remote::LOST_AFTER`]), a look of the
/// renting to see it, and another to hand it to the next machine
/// ([`super::renting::TICK`]).
fn failing_noticed() -> f64 {
    remote::LOST_AFTER.as_secs_f64() + 2.0 * super::renting::TICK.as_secs_f64()
}

/// The machines the hub may rent to prove, as its operator configured
/// them: planned for from the moment it may rent them, as being up only
/// after `lead`, whether rented or not.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pool {
    /// The most rented at once.
    pub machines: usize,
    /// Seconds from a rent to a machine proving, at worst.
    pub lead: f64,
    /// The benchmark rented machines are planned by ([`RENTED_MARGIN`]
    /// slower), once measured: the hub's own GPU's, or a rented one's.
    pub speed: Option<Speed>,
    /// Why there is none yet.
    pub why: String,
}

/// A machine rented, as the prover sees it.
#[derive(Debug)]
struct Machine {
    /// When it is to prove at the latest, while it boots; none once it
    /// proves.
    booting: Option<Instant>,
    /// Let go of: its slot stops.
    stop: bool,
    /// Since when it has had nothing to run.
    idle: Instant,
    /// Whether it made a proof that was kept: a failure on it since is
    /// more likely the proof's than its own.
    did: bool,
}

/// What renting asks of the hub now ([`Prover::wanted`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Want {
    /// Machines to rent now.
    pub rent: usize,
    /// A machine to let go of, idle and not needed.
    pub release: Option<u64>,
}

/// A machine idle this long, and not needed, is let go of.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// A machine rented later rather than now is planned as up this much
/// after one rented now: renting for work that can't start yet waits for
/// need, and a machine idle is let go of only if one rented later would
/// do as well.
const DEFER: f64 = 10.0 * 60.0;

/// What a slot reports of a machine to the renting ([`Prover::serve`]).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Report {
    /// It made a proof or a batch: it does its work.
    Did(u64),
    /// It failed (unreachable, too slow, its proof false): it is let go
    /// of, its work made elsewhere.
    Lost(u64, String),
    /// It stopped, let go of.
    Stopped(u64),
}

#[derive(Default)]
struct State {
    readiness: Option<Readiness>,
    second: Second,
    jobs: HashMap<[u8; 32], Job>,
    candidates: HashMap<[u8; 32], Candidate>,
    /// The jobs being proved: since when, on which slot.
    running: HashMap<[u8; 32], (Instant, u64)>,
    /// Polls of every contract completed.
    polls: u64,
    tip: u32,
    /// The programs contracts opened under before that the probe found
    /// not installed: their contracts' claims are withheld.
    uninstalled: Vec<[u8; 32]>,
    /// The programs the probe found installed, once probed: the claims of
    /// a contract under any other are withheld, whatever program this
    /// build knows it by.
    installed: Option<Vec<[u8; 32]>>,
    /// After a failed batch of the header chain: when to try again.
    chain_retry: Option<Instant>,
    /// What the operator scales each proof's estimate by
    /// ([`Prover::scale`]): 1 unless told.
    scale: Option<f64>,
    /// Whether the operator was told that proofs committed to are made in
    /// time only by the machines it counts on beside the hub's own, or,
    /// renting, not even with all it may rent.
    renting: bool,
    /// The contracts under their holder's own setup, its digest
    /// ([`Prover::under_setup`]): proven under it.
    own: HashMap<[u8; 32], [u8; 32]>,
    /// After a failed test of a holder's setup: when to test again.
    setup_retry: Option<Instant>,
    /// The machines it may rent, if its operator configured any.
    pool: Option<Pool>,
    /// The machines rented, by slot.
    machines: std::collections::BTreeMap<u64, Machine>,
    /// The slot the next machine rented is.
    next_slot: u64,
    /// The slot proving a batch of the header chain or testing a setup:
    /// one at a time.
    background: Option<u64>,
    /// Which machine made each proof made by one: let go of if it does not
    /// verify.
    made_by: HashMap<[u8; 32], u64>,
}

struct Inner {
    dir: PathBuf,
    command: String,
    /// The second command, of BLS12-381.
    bls_command: Option<String>,
    /// The program contracts open under: benchmarked.
    program: [u8; 32],
    /// Those contracts opened under before, proven with still.
    before: Vec<[u8; 32]>,
    spacing: f64,
    /// The hub's header chain, whose batches it proves when no dispute's
    /// proof can run: none for a program that reads every header.
    chain: Option<Arc<HubChain>>,
    /// The chain program its batches are proven with.
    chain_program: Option<[u8; 32]>,
    state: Mutex<State>,
    wake: Condvar,
    alert: OnceLock<Arc<Alert>>,
    /// The holders' own setups the hub keeps, if it opens contracts under
    /// them: tested here, when no dispute's proof is to be made.
    setups: OnceLock<Arc<Setups>>,
    /// Where the slots of rented machines report to ([`Prover::serve`]).
    reports: OnceLock<Arc<dyn Fn(Report) + Send + Sync>>,
    /// [`PROBE_WITHIN`], unless a test sets another.
    probe_within: OnceLock<Duration>,
    /// [`BENCH_WITHIN`], likewise.
    bench_within: OnceLock<Duration>,
}

/// Where a slot proves: here, or on a machine rented.
enum Exec {
    Local,
    Remote(Remote),
}

/// How a job on a slot ended.
#[derive(Debug)]
enum Ran {
    Done,
    /// Stopped: no longer needed, or its slot let go of.
    Stopped,
    /// The prover failed on it.
    Failed(anyhow::Error),
    /// The machine failed: the job is to be made elsewhere.
    Lost(String),
}

/// Whether a machine rented, by its probe's report, proves `programs`: on
/// a GPU, with no problem, they installed. Not: why, and whether its image
/// is at fault (a program missing) rather than the machine.
pub(super) fn machine_fits(
    probe: &serde_json::Value,
    programs: &[[u8; 32]],
) -> Result<(), (String, bool)> {
    let missing = uninstalled(probe, programs);
    if !missing.is_empty() {
        let ids: Vec<_> = missing.iter().map(hex::encode).collect();
        return Err((
            format!("its image lacks the programs {}", ids.join(", ")),
            true,
        ));
    }
    let problems: Vec<&str> = probe["problems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .collect();
    if !problems.is_empty() {
        return Err((problems.join("; "), false));
    }
    match probe["device"].as_str() {
        Some("cpu") | None => Err(("it has no GPU it can prove on".into(), false)),
        Some(_) => Ok(()),
    }
}

/// Those of `programs` that `probe` doesn't install.
fn uninstalled(probe: &serde_json::Value, programs: &[[u8; 32]]) -> Vec<[u8; 32]> {
    let installed = |id: &[u8; 32]| {
        let id = hex::encode(id);
        probe["programs"]
            .as_array()
            .is_some_and(|p| p.iter().any(|p| p.as_str() == Some(&id)))
    };
    programs
        .iter()
        .filter(|id| !installed(id))
        .copied()
        .collect()
}

/// The programs `probe` installs.
fn installed(probe: &serde_json::Value) -> Vec<[u8; 32]> {
    let ids = probe["programs"].as_array().into_iter().flatten();
    let id = |p: &serde_json::Value| <[u8; 32]>::try_from(hex::decode(p.as_str()?).ok()?).ok();
    ids.filter_map(id).collect()
}

/// The hub's one prover: see the module.
#[derive(Clone)]
pub(super) struct Prover(Arc<Inner>);

impl Prover {
    /// The prover of `data`'s contracts, which open under `program`, and
    /// opened under `before` before, on a chain of a block every
    /// `spacing` seconds: probed and benchmarked, then proving, on a
    /// thread of its own.
    ///
    /// With `chain`, the hub's header chain and the chain program its
    /// batches are proven with, whose receipts the statement verifies.
    pub fn start(
        data: &Path,
        program: [u8; 32],
        before: &[[u8; 32]],
        spacing: f64,
        chain: Option<(Arc<HubChain>, [u8; 32])>,
    ) -> Self {
        let command = std::env::var("LICASH_HP_PROVER").unwrap_or_else(|_| "licash-sp1".into());
        let bls_command = std::env::var("LICASH_HP_PROVER_BLS12_381").ok();
        Self::start_with(data, command, bls_command, program, before, spacing, chain)
    }

    fn start_with(
        data: &Path,
        command: String,
        bls_command: Option<String>,
        program: [u8; 32],
        before: &[[u8; 32]],
        spacing: f64,
        chain: Option<(Arc<HubChain>, [u8; 32])>,
    ) -> Self {
        let (chain, chain_program) = match chain {
            Some((chain, program)) => (Some(chain), Some(program)),
            None => (None, None),
        };
        let mut state = State::default();
        if bls_command.is_some() {
            state.second.status = Status::Unprobed;
        }
        let inner = Arc::new(Inner {
            dir: data.join("sp1-proofs"),
            command,
            bls_command,
            program,
            before: before.to_vec(),
            spacing,
            chain,
            chain_program,
            state: Mutex::new(state),
            wake: Condvar::new(),
            alert: OnceLock::new(),
            setups: OnceLock::new(),
            reports: OnceLock::new(),
            probe_within: OnceLock::new(),
            bench_within: OnceLock::new(),
        });
        let worker = inner.clone();
        std::thread::Builder::new()
            .name("hub prover".into())
            .spawn(move || worker.run())
            .expect("a thread for the prover");
        Self(inner)
    }

    /// Tell the operator through `f` from now on: the prover's not ready,
    /// fails, or has no room.
    pub fn alert_with(&self, f: Arc<Alert>) {
        let _ = self.0.alert.set(f);
        // Found not ready before: told now.
        let (readiness, renting, second) = {
            let s = self.0.state();
            (s.readiness.clone(), s.pool.is_some(), s.second.told.clone())
        };
        if let (Some(Readiness::NotReady(why)), false) = (readiness, renting) {
            self.0.alert(&not_ready(&why));
        }
        if let Some(message) = second {
            self.0.alert(&message);
        }
    }

    pub fn alert(&self, message: &str) {
        self.0.alert(message);
    }

    /// Test the holders' `setups` once each is installed, when no
    /// dispute's proof is to be made, and prove the contracts under them
    /// with them. Set once.
    pub fn test_setups(&self, setups: Arc<Setups>) {
        let _ = self.0.setups.set(setups);
        self.0.wake.notify_all();
    }

    /// Contract `id` is under its holder's own setup `digest`: told before
    /// its claim is admitted or committed to, on each poll.
    pub fn under_setup(&self, id: &[u8; 32], digest: [u8; 32]) {
        self.0.state().own.insert(*id, digest);
    }

    /// That the program `base` names reads a statement's input of it:
    /// executed on one before the hub signs anything of its contract. A
    /// program that can't read its own Base proves nothing of its contract,
    /// and each claim of it would be paid all it asks.
    pub async fn reads(&self, base: &licash::base::Base) -> Result<()> {
        let inner = self.0.clone();
        let bytes = base.to_bytes();
        let program = base.parts().recipe.program;
        tokio::task::spawn_blocking(move || inner.reads(&bytes, &program)).await?
    }

    /// How many proofs of the smallest contract's statement (the
    /// benchmark's input, 15 headers) the prover makes in `blocks`: what
    /// bounds the exits it can contest at once. None until it is ready.
    pub fn defendable(&self, blocks: u32) -> Option<u64> {
        let lanes = self.0.state().lanes();
        if lanes.is_empty() {
            return None;
        }
        let window = f64::from(blocks) * self.0.spacing;
        let each = cycles(HEADER_CYCLES, 15, 33_600);
        let made = lanes
            .iter()
            .map(|l| ((window - l.at).max(0.0) / l.takes_cycles(l.speed.seconds(each))) as u64)
            .sum();
        Some(made)
    }

    /// The seconds the proof `opening` asks room for and those of `beside`
    /// take (each its curve and cycles), made by the hub's own prover one
    /// after another and by each machine it may rent once up, and the
    /// seconds the prover has in `blocks`; why not if it isn't ready, or
    /// not on `opening`'s curve. Those of `beside` it can't make now count
    /// for nothing.
    pub fn room(
        &self,
        opening: (Suite, u64),
        beside: &[(Suite, u64)],
        blocks: u32,
    ) -> Result<(f64, f64), String> {
        let s = self.0.state();
        if let Some(why) = s.unready() {
            return Err(why);
        }
        let lanes = s.lanes();
        if lanes.iter().all(|l| l.speed_on(opening.0).is_none()) {
            let why = s.second_lacks();
            return Err(no_bls(why.as_deref().unwrap_or("it is not ready yet")));
        }
        drop(s);
        let mut proofs = vec![opening];
        proofs.extend(beside);
        Ok((
            makespan(&proofs, &lanes),
            f64::from(blocks) * self.0.spacing,
        ))
    }

    /// Plan with each proof taking `by` times what the prover's benchmark
    /// says, from now on: as the hub admits openings ([`Prover::room`]),
    /// responds to claims ([`Prover::admit`]) and orders its proofs. Above
    /// 1 for a prover slower than its benchmark; below 1 for one that
    /// proves with machines beside its own, rented when it needs them
    /// (docs/hub.md), which no benchmark measures: its operator answers for
    /// them, and is told when they are needed ([`Prover::polled`]). Set
    /// once.
    pub fn scale(&self, by: f64) {
        self.0.state().scale.get_or_insert(by);
    }

    /// Prove also on machines rented from `pool`, its slots telling
    /// `reports` of each. Set once, before any claim is admitted, and not
    /// with proofs scaled below their benchmark ([`Prover::scale`]): the
    /// machines rented are what that stood for.
    pub fn rent_with(&self, pool: Pool, reports: Arc<dyn Fn(Report) + Send + Sync>) -> Result<()> {
        self.check_renting()?;
        let _ = self.0.reports.set(reports);
        self.0.state().pool.get_or_insert(pool);
        self.0.wake.notify_all();
        Ok(())
    }

    /// Whether the hub may rent machines to prove, as its proofs are
    /// scaled.
    pub fn check_renting(&self) -> Result<()> {
        let scale = self.0.state().scale.unwrap_or(1.0);
        ensure!(
            scale >= 1.0,
            "proofs scaled by {scale} (--contracts-proof-scale) count on machines its \
             operator rents; renting, the hub plans with those it may rent instead: a \
             scale of 1 or more"
        );
        Ok(())
    }

    /// The program the hub's proofs are of.
    pub fn program(&self) -> [u8; 32] {
        self.0.program
    }

    /// Whether a machine rented proves as the hub's own would, by its
    /// probe's report (`probe`): on a GPU, with no problem, its programs
    /// installed. Not: why, and whether the image is at fault (a program
    /// missing on every machine of it) rather than the machine.
    pub fn fits_machine(&self, probe: &serde_json::Value) -> Result<(), (String, bool)> {
        let mut programs = vec![self.0.program];
        programs.extend(&self.0.before);
        programs.extend(self.0.chain_program);
        machine_fits(probe, &programs)
    }

    /// The benchmark machines rented are planned by, once measured
    /// ([`RENTED_MARGIN`] slower), or why there is none yet.
    pub fn reference(&self, speed: Result<Speed, String>) {
        if let Some(pool) = self.0.state().pool.as_mut() {
            match speed {
                Ok(speed) => {
                    pool.speed = Some(speed);
                    pool.why.clear();
                }
                Err(why) => pool.why = why,
            }
        }
        self.0.wake.notify_all();
    }

    /// The hub's own prover's benchmark, if it proves on a GPU: what
    /// machines rented, of GPUs too, are planned by.
    pub fn own_gpu(&self) -> Option<Speed> {
        match &self.0.state().readiness {
            Some(Readiness::Ready(speed)) if speed.device != "cpu" => Some(speed.clone()),
            _ => None,
        }
    }

    /// Whether the hub's own prover was probed (ready or not).
    pub fn probed(&self) -> bool {
        self.0.state().readiness.is_some()
    }

    /// What renting is to do now ([`Want`]).
    pub fn wanted(&self) -> Want {
        let s = self.0.state();
        let now = Instant::now();
        let runnable = s.jobs.iter().any(|(id, j)| {
            j.frozen
                && !j.proven
                && j.deadline >= s.tip
                && j.retry.is_none_or(|r| r <= now)
                && !s.running.contains_key(id)
                && !s.own.contains_key(id)
                && j.suite == Suite::Bn254
        });
        let due = runnable || (s.speed().is_none() && s.background.is_none() && self.0.batch_due());
        s.wanted(self.0.spacing, due)
    }

    /// A machine being rented, to prove from `up_by` at the latest: its
    /// slot, planned as proving then.
    pub fn renting(&self, up_by: Instant) -> u64 {
        let mut s = self.0.state();
        s.next_slot += 1;
        let slot = s.next_slot;
        let machine = Machine {
            booting: Some(up_by),
            stop: false,
            idle: Instant::now(),
            did: false,
        };
        s.machines.insert(slot, machine);
        slot
    }

    /// The machine of `slot` is up, reached by `remote`: it proves, on a
    /// thread of its own, until let go of or lost. Once its slot stops it
    /// tells [`Report::Stopped`]. False if the slot was let go of before.
    pub fn up(&self, slot: u64, remote: Remote) -> bool {
        match self.0.state().machines.get_mut(&slot) {
            Some(m) if !m.stop => {
                m.booting = None;
                m.idle = Instant::now();
            }
            _ => return false,
        }
        let inner = self.0.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("prover-{slot}"))
            .spawn(move || {
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    inner.prove_all(slot, &Exec::Remote(remote))
                }));
                let mut s = inner.state();
                if ran.is_err() {
                    // A bug: its job made elsewhere, the machine let go of
                    // rather than kept billed and busy.
                    s.running.retain(|_, (_, on)| *on != slot);
                    if s.background == Some(slot) {
                        s.background = None;
                    }
                }
                s.machines.remove(&slot);
                drop(s);
                if ran.is_err() {
                    inner.report(Report::Lost(slot, "its prover's thread panicked".into()));
                }
                inner.report(Report::Stopped(slot));
                inner.wake.notify_all();
            });
        let up = spawned.is_ok();
        if let Err(e) = spawned {
            self.0.state().machines.remove(&slot);
            tracing::error!(slot, "no thread for a machine rented: {e}");
        }
        self.0.wake.notify_all();
        up
    }

    /// Let go of the machine of `slot`: its job, if any, stopped, to be
    /// made elsewhere. One still booting is forgotten at once.
    pub fn release(&self, slot: u64) {
        let mut s = self.0.state();
        match s.machines.get_mut(&slot) {
            Some(m) if m.booting.is_some() => {
                s.machines.remove(&slot);
            }
            Some(m) => m.stop = true,
            None => {}
        }
        drop(s);
        self.0.wake.notify_all();
    }

    /// A prover of `speed`, ready, proving nothing, on a chain of a
    /// block every 600 s.
    #[cfg(test)]
    pub(super) fn ready_at(dir: &Path, speed: Speed) -> Self {
        let inner = Arc::new(Inner {
            dir: dir.to_owned(),
            command: "false".into(),
            bls_command: None,
            program: [0; 32],
            before: Vec::new(),
            spacing: 600.0,
            chain: None,
            chain_program: None,
            state: Mutex::default(),
            wake: Condvar::new(),
            alert: OnceLock::new(),
            setups: OnceLock::new(),
            reports: OnceLock::new(),
            probe_within: OnceLock::new(),
            bench_within: OnceLock::new(),
        });
        inner.state().readiness = Some(Readiness::Ready(speed));
        Self(inner)
    }

    #[cfg(test)]
    pub(super) fn not_ready(&self, why: &str) {
        self.0.state().readiness = Some(Readiness::NotReady(why.into()));
    }

    /// The work directory of `id`'s proof.
    pub fn dir(&self, id: &[u8; 32]) -> PathBuf {
        self.0.dir.join(crate::hex_id(id))
    }

    /// The input of `id`'s proof, frozen as `input` unless it was before:
    /// its bytes. A statement that verifies a receipt of the chain program
    /// freezes it with `input`, before it: the proof is made of that receipt
    /// alone, whatever the chain proves later. One frozen and unreadable is
    /// an error: nothing is written over it.
    pub fn freeze(&self, id: &[u8; 32], input: &[u8], receipt: Option<&Path>) -> Result<Vec<u8>> {
        if let Some(frozen) = self.frozen(id)? {
            return Ok(frozen);
        }
        let dir = self.dir(id);
        let path = dir.join("input.bin");
        std::fs::create_dir_all(&dir)?;
        if let Some(receipt) = receipt {
            let part = dir.join("chain.part");
            std::fs::copy(receipt, &part)?;
            std::fs::File::open(&part)?.sync_all()?;
            std::fs::rename(&part, dir.join("chain.receipt"))?;
        }
        let part = dir.join("input.part");
        std::fs::write(&part, input)?;
        std::fs::File::open(&part)?.sync_all()?;
        std::fs::rename(&part, &path)?;
        Ok(input.to_vec())
    }

    /// The frozen input of `id`'s proof, if it is.
    pub fn frozen(&self, id: &[u8; 32]) -> Result<Option<Vec<u8>>> {
        let path = self.dir(id).join("input.bin");
        match std::fs::read(&path) {
            Ok(frozen) => Ok(Some(frozen)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
        }
    }

    /// Whether its prover of BLS12-381 answered ready, benchmarked or yet
    /// to be.
    pub fn proves_bls12_381(&self) -> bool {
        let status = &self.0.state().second.status;
        matches!(status, Status::Ready(_) | Status::Unmeasured(_))
    }

    /// The cycles `id`'s proof was last committed to with, if it is.
    pub fn cycles_of(&self, id: &[u8; 32]) -> Option<u64> {
        self.0.state().jobs.get(id).map(|job| job.cycles)
    }

    /// The seal of `id`'s proof, once made: its `proof.json`, set aside
    /// (and made again) if it isn't of `program`.
    pub fn proof(&self, id: &[u8; 32], program: &[u8; 32]) -> Result<Option<Vec<u8>>> {
        let out = self.dir(id).join("proof.json");
        let bytes = match std::fs::read(&out) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let read = || -> Result<Vec<u8>> {
            let json: serde_json::Value = serde_json::from_slice(&bytes)?;
            let image = json["image_id"].as_str().context("no image id")?;
            anyhow::ensure!(image == hex::encode(program), "a proof of program {image}");
            Ok(hex::decode(json["seal"].as_str().context("no seal")?)?)
        };
        match read() {
            Ok(seal) => Ok(Some(seal)),
            Err(e) => {
                self.reject(id, &format!("{e:#}"))?;
                Ok(None)
            }
        }
    }

    /// Set aside `id`'s `proof.json`, which does not verify, to make it
    /// again.
    pub fn reject(&self, id: &[u8; 32], why: &str) -> Result<()> {
        let dir = self.dir(id);
        std::fs::rename(dir.join("proof.json"), dir.join("proof.rejected"))?;
        self.alert(&format!(
            "contract {}: the prover's proof was rejected ({why}): proving again",
            crate::hex_id(id)
        ));
        let mut s = self.0.state();
        if let Some(job) = s.jobs.get_mut(id) {
            job.proven = false;
        }
        // Made by a machine: it is let go of, as one that lies.
        let maker = s.made_by.remove(id);
        drop(s);
        if let Some(slot) = maker {
            self.0.lose(slot, &format!("its proof was rejected: {why}"));
        }
        self.0.wake.notify_all();
        Ok(())
    }

    /// The hub responded to `id`'s claim: its proof is to be made before
    /// `deadline`, from `release`, of `cycles` (its frozen input's, once it
    /// is). Called on each poll while it is needed: whether the plan makes
    /// it in time (always, once made or while the prover is not ready, or
    /// not on its curve `suite`, which, probed, the operator is told once),
    /// a proof running by what it has left, and the others after it
    /// (`State::held`).
    #[allow(clippy::too_many_arguments)]
    pub fn commit(
        &self,
        id: &[u8; 32],
        program: [u8; 32],
        suite: Suite,
        deadline: u32,
        release: u32,
        cycles: u64,
        frozen: bool,
        proven: bool,
        tip: u32,
    ) -> bool {
        let mut s = self.0.state();
        s.tip = s.tip.max(tip);
        let seen = s.polls;
        s.candidates.remove(id);
        let job = s.jobs.entry(*id).or_insert(Job {
            program,
            suite,
            deadline,
            release,
            cycles,
            frozen,
            proven,
            seen,
            retry: None,
            failures: 0,
        });
        job.deadline = deadline;
        job.release = release;
        job.cycles = cycles;
        job.frozen = frozen;
        job.proven = proven;
        job.seen = seen;
        let second =
            !proven && suite == Suite::Bls12_381 && !matches!(s.second.status, Status::Ready(_));
        let unmeasured = || {
            let waits = matches!(s.second.status, Status::Unmeasured(_));
            waits.then(|| "it is yet to be benchmarked".to_owned())
        };
        let lacks = second
            .then(|| s.second_lacks().or_else(unmeasured))
            .flatten();
        let cannot = lacks.filter(|_| s.second.unproven.insert(*id));
        let fits = match proven || second {
            true => true,
            false => match s.fits_now(self.0.spacing) {
                // Renting: by who proves now and the machines yet to rent.
                Some(fits) => fits[id],
                None => {
                    let lanes = s.lanes();
                    lanes.is_empty() || s.held(&s.committed(), &lanes, self.0.spacing)[id]
                }
            },
        };
        drop(s);
        if let Some(why) = cannot {
            self.alert(&format!(
                "contract {}: {}. Unless it can before block {deadline} (now {tip}), her \
                 timeout pays her what she claims",
                crate::hex_id(id),
                no_bls(&why)
            ));
        }
        self.0.wake.notify_all();
        fits
    }

    /// Whether the hub may respond to `id`'s claim, opened under
    /// `program`, on the curve `suite`, which saves it `stake` sat if proved, and whose proof of
    /// `cycles` it would make before `deadline`, from `release`: its
    /// prover of that curve is ready and installs `program`, the claim was seen
    /// on a poll before this one (all the proofs committed to are known
    /// then, and its stake against the others'), and its proof fits with
    /// those committed to and those of larger stakes, none of which it
    /// would make late. By two plans, both: with each proof running made
    /// first where it runs (`State::held`), as the prover never sets one
    /// aside for another; and with every proof in the order of its
    /// deadline ([`plan`]), where one that the first leaves out as late,
    /// which the prover tries still, takes its time. Why not, if not.
    #[allow(clippy::too_many_arguments)]
    pub fn admit(
        &self,
        id: &[u8; 32],
        program: &[u8; 32],
        suite: Suite,
        stake: u64,
        cycles: u64,
        deadline: u32,
        release: u32,
        tip: u32,
    ) -> Admission {
        let mut s = self.0.state();
        s.tip = s.tip.max(tip);
        let polls = s.polls;
        let first = s.candidates.get(id).map_or(polls, |c| c.first);
        s.candidates.insert(
            *id,
            Candidate {
                suite,
                stake,
                cycles,
                first,
                seen: polls,
                deadline,
                release,
            },
        );
        if s.probing() {
            return Admission::Wait;
        }
        if suite == Suite::Bls12_381 {
            if let Some(why) = s.second_lacks() {
                return Admission::Withhold(no_bls(&why));
            }
            match s.second.status {
                Status::Unprobed => return Admission::Wait,
                Status::Unmeasured(_) => {
                    return Admission::Withhold(no_bls("it is yet to be benchmarked"))
                }
                Status::NotReady(_) | Status::Ready(_) => {}
            }
        }
        if let Some(why) = s.unready() {
            return Admission::Withhold(format!("the prover is not ready: {why}"));
        }
        let lanes = s.lanes();
        let lacking = match suite {
            Suite::Bn254 => {
                s.installed.as_ref().is_some_and(|i| !i.contains(program))
                    || s.uninstalled.contains(program)
            }
            Suite::Bls12_381 => !s.second.programs.contains(program),
        };
        if lacking {
            let program = hex::encode(program);
            let of = match suite {
                Suite::Bn254 => "",
                Suite::Bls12_381 => " in its prover of BLS12-381",
            };
            return Admission::Withhold(format!("its program, {program}, is not installed{of}"));
        }
        let own = s.own.contains_key(id);
        if own && s.speed().is_none() {
            return Admission::Withhold(
                "it is under its holder's own setup, which only the hub's own prover proves \
                 with, and it is not ready"
                    .into(),
            );
        }
        if let Some(digest) = s.own.get(id) {
            let ready = (self.0.setups.get()).and_then(|setups| setups.ready(suite, digest));
            if ready.is_none() {
                let digest = hex::encode(digest);
                let kept = setups::dir_name(suite);
                return Admission::Withhold(format!(
                    "its holder's own setup, {digest}, is not ready here ({kept}/{digest})"
                ));
            }
        }
        if first == polls {
            return Admission::Wait;
        }
        let mut before = s.committed();
        let larger = s.candidates.iter().filter(|(other, o)| {
            *other != id && o.seen + 1 >= polls && (o.stake, *id) > (stake, **other)
        });
        let larger: Vec<_> = larger
            .map(|(other, o)| {
                let work = Work {
                    deadline: o.deadline,
                    release: o.release,
                    cycles: o.cycles,
                    elapsed: 0.0,
                    local: s.own.contains_key(other),
                    suite: o.suite,
                };
                (*other, work)
            })
            .collect();
        before.extend(larger);
        let mut with = before.clone();
        let work = Work {
            deadline,
            release,
            cycles,
            elapsed: 0.0,
            local: own,
            suite,
        };
        with.push((*id, work));
        let spacing = self.0.spacing;
        let plans = [
            (
                s.held(&before, &lanes, spacing),
                s.held(&with, &lanes, spacing),
            ),
            (
                plan(&before, &lanes, s.tip, spacing),
                plan(&with, &lanes, s.tip, spacing),
            ),
        ];
        if plans.iter().any(|(_, fits)| !fits[id]) {
            let fastest = lanes
                .iter()
                .filter_map(|l| l.takes(&work))
                .fold(f64::INFINITY, f64::min);
            return Admission::Withhold(format!(
                "its proof (about {:.0} min) would not be made in time",
                fastest / 60.0
            ));
        }
        let delays = plans
            .iter()
            .any(|(fitted, fits)| fitted.iter().any(|(other, fit)| *fit && !fits[other]));
        if delays {
            return Admission::Withhold(
                "its proof would delay one committed to, or of a larger stake".into(),
            );
        }
        Admission::Admit
    }

    /// A poll of every contract is over: forget the proofs and claims no
    /// longer seen, and stop proving one of them. The operator is told,
    /// once, when the proofs committed to are made in time only at the
    /// speed it scaled the prover to ([`Prover::scale`]): by the machines
    /// it is to rent now.
    pub fn polled(&self) {
        let mut s = self.0.state();
        s.polls += 1;
        let polls = s.polls;
        let live = |seen: u64| seen + FORGET_POLLS >= polls;
        s.jobs.retain(|_, j| live(j.seen));
        s.candidates.retain(|_, c| live(c.seen));
        let State {
            own,
            jobs,
            candidates,
            second,
            ..
        } = &mut *s;
        let seen = |id: &[u8; 32]| jobs.contains_key(id) || candidates.contains_key(id);
        own.retain(|id, _| seen(id));
        second.unproven.retain(seen);
        // A running job forgotten is stopped by its slot ([`Inner::stops`]).
        let rent = s.to_rent(self.0.spacing);
        let told = std::mem::replace(&mut s.renting, rent.is_some());
        drop(s);
        if let (Some(message), false) = (rent, told) {
            self.0.alert(&message);
        }
    }
}

impl State {
    /// The hub's own prover's speed as planned with, once ready: the one
    /// measured, as its operator scales it ([`Prover::scale`]).
    fn speed(&self) -> Option<Speed> {
        match &self.readiness {
            Some(Readiness::Ready(speed)) => Some(speed.scaled(self.scale.unwrap_or(1.0))),
            _ => None,
        }
    }

    /// Its speed on BLS12-381 as planned with, once its second command is
    /// ready.
    fn second_speed(&self) -> Option<Speed> {
        match &self.second.status {
            Status::Ready(speed) => Some(speed.scaled(self.scale.unwrap_or(1.0))),
            _ => None,
        }
    }

    /// Why nothing is proven on BLS12-381, as far as is known: the second
    /// command's not being ready, else the first's, without which the hub's
    /// own prover proves nothing.
    fn second_lacks(&self) -> Option<String> {
        match (&self.second.status, &self.readiness) {
            (Status::NotReady(why), _) => Some(why.clone()),
            (_, Some(Readiness::NotReady(why))) => Some(format!(
                "the hub proves on it only while its BN254 prover is ready too: {why}"
            )),
            _ => None,
        }
    }

    /// A rented machine's speed as planned with, once its reference is
    /// measured.
    fn rented_speed(&self) -> Option<Speed> {
        let reference = self.pool.as_ref()?.speed.as_ref()?;
        Some(reference.scaled(RENTED_MARGIN * self.scale.unwrap_or(1.0)))
    }

    /// Who the hub plans its admissions with: its own prover, if ready,
    /// and each machine it may rent as up only after the pool's lead,
    /// rented or not, and as failing each proof once, made again on another
    /// rented then ([`Lane::retry`]). None: not ready.
    fn lanes(&self) -> Vec<Lane> {
        let mut lanes: Vec<Lane> = self
            .speed()
            .map(|speed| Lane {
                at: 0.0,
                speed,
                bls12_381: self.second_speed(),
                local: true,
                slot: Some(LOCAL),
                retry: None,
            })
            .into_iter()
            .collect();
        if let (Some(pool), Some(speed)) = (&self.pool, self.rented_speed()) {
            lanes.extend((0..pool.machines).map(|_| Lane {
                at: pool.lead,
                speed: speed.clone(),
                bls12_381: None,
                local: false,
                slot: None,
                retry: Some(pool.lead),
            }));
        }
        lanes
    }

    /// Why the hub is not ready to prove, if it is not: no lane.
    fn unready(&self) -> Option<String> {
        if !self.lanes().is_empty() {
            return None;
        }
        let own = match &self.readiness {
            Some(Readiness::NotReady(why)) => Some(why.clone()),
            Some(Readiness::Ready(_)) => None,
            None => Some("it is being probed".into()),
        };
        let rented = self.pool.as_ref().map(|pool| pool.why.clone());
        Some(match (own, rented) {
            (Some(own), Some(rented)) => format!("{own}; no machine to rent yet: {rented}"),
            (Some(why), None) | (None, Some(why)) => why,
            (None, None) => "no prover".into(),
        })
    }

    /// Whether the hub's own prover is still being probed, with nothing
    /// else to prove with.
    fn probing(&self) -> bool {
        self.readiness.is_none() && self.lanes().is_empty()
    }

    /// Who proves now: the hub's own prover, if ready, and the machines
    /// rented, each free once its job is done or it is up.
    fn present(&self) -> Vec<Lane> {
        let now = Instant::now();
        let left = |slot: u64, lane: &Lane| {
            self.running
                .iter()
                .filter(|(_, (_, on))| *on == slot)
                .filter_map(|(id, (since, _))| {
                    let job = self.jobs.get(id)?;
                    let seconds = lane.speed_on(job.suite)?.seconds(job.cycles);
                    Some((seconds - since.elapsed().as_secs_f64()).max(0.0))
                })
                .fold(0.0, f64::max)
        };
        let mut lanes = Vec::new();
        if let Some(speed) = self.speed() {
            let mut own = Lane {
                at: 0.0,
                speed,
                bls12_381: self.second_speed(),
                local: true,
                slot: Some(LOCAL),
                retry: None,
            };
            own.at = left(LOCAL, &own);
            lanes.push(own);
        }
        if let Some(speed) = self.rented_speed() {
            for (slot, m) in self.machines.iter().filter(|(_, m)| !m.stop) {
                let mut lane = Lane {
                    at: 0.0,
                    speed: speed.clone(),
                    bls12_381: None,
                    local: false,
                    slot: Some(*slot),
                    retry: None,
                };
                lane.at = match m.booting {
                    Some(up) => up.saturating_duration_since(now).as_secs_f64(),
                    None => left(*slot, &lane),
                };
                lanes.push(lane);
            }
        }
        lanes
    }

    /// `n` machines not rented yet, up `at` seconds from now.
    fn unrented(&self, n: usize, at: f64) -> Vec<Lane> {
        let Some(speed) = self.rented_speed() else {
            return Vec::new();
        };
        (0..n)
            .map(|_| Lane {
                at,
                speed: speed.clone(),
                bls12_381: None,
                local: false,
                slot: None,
                retry: None,
            })
            .collect()
    }

    /// What to tell the operator of the proofs committed to, if any are
    /// late. Renting: those not made in time even with every machine it
    /// may rent, rented now. Else, scaled below its benchmark: those the
    /// plan makes in time that the hub's own prover alone would make late,
    /// as they count on the machines its operator scaled it for; by either
    /// after the proof running ([`State::held`]).
    fn to_rent(&self, spacing: f64) -> Option<String> {
        if let Some(pool) = &self.pool {
            let fits = self.fits_now(spacing)?;
            let jobs = self.committed();
            // No machine makes a BLS12-381 proof: none to tell of.
            let late = jobs
                .iter()
                .filter(|(id, work)| work.suite == Suite::Bn254 && !fits[id]);
            let (count, first) = late.fold((0, u32::MAX), |(count, first), (_, work)| {
                (count + 1, first.min(work.deadline))
            });
            return (count > 0).then(|| {
                format!(
                    "{count} of the {} proofs the hub committed to are not made in time even \
                     with all {} machines it may rent (--rent-machines), up within {:.0} min: \
                     the first is due by block {first}",
                    jobs.len(),
                    pool.machines,
                    pool.lead / 60.0
                )
            });
        }
        let Some(Readiness::Ready(own)) = &self.readiness else {
            return None;
        };
        let lanes = self.lanes();
        if lanes.is_empty() || self.scale.unwrap_or(1.0) >= 1.0 {
            return None;
        }
        let alone = [Lane {
            at: 0.0,
            speed: own.clone(),
            bls12_381: match &self.second.status {
                Status::Ready(speed) => Some(speed.clone()),
                _ => None,
            },
            local: true,
            slot: Some(LOCAL),
            retry: None,
        }];
        let jobs = self.committed();
        let planned = self.held(&jobs, &lanes, spacing);
        let fits = self.held(&jobs, &alone, spacing);
        let late = jobs.iter().filter(|(id, _)| planned[id] && !fits[id]);
        let (count, first) = late.fold((0, u32::MAX), |(count, first), (_, work)| {
            (count + 1, first.min(work.deadline))
        });
        (count > 0).then(|| {
            format!(
                "{count} of the {} proofs the hub committed to are made in time only by the \
                 prover's being faster than its benchmark (--contracts-proof-scale {}): make it \
                 so now (docs/hub.md); the first is due by block {first}",
                jobs.len(),
                self.scale.unwrap_or(1.0)
            )
        })
    }

    /// Renting, which of the proofs committed to are made in time by who
    /// proves now and every machine it may yet rent, rented now: a running
    /// one by its own prover, the others planned. None: not renting, or
    /// with no benchmark to plan machines by yet.
    fn fits_now(&self, spacing: f64) -> Option<HashMap<[u8; 32], bool>> {
        let pool = self.pool.as_ref()?;
        let rented = self.rented_speed()?;
        let (running, waiting): (Vec<_>, Vec<_>) = self
            .committed()
            .into_iter()
            .partition(|(id, _)| self.running.contains_key(id));
        let mut lanes = self.present();
        let free = pool.machines.saturating_sub(self.live_machines());
        lanes.extend(self.unrented(free, pool.lead));
        let mut fits = plan(&waiting, &lanes, self.tip, spacing);
        for (id, work) in running {
            let speed = match (self.running[&id].1, work.suite) {
                (LOCAL, Suite::Bn254) => self.speed(),
                (LOCAL, Suite::Bls12_381) => self.second_speed(),
                _ => Some(rented.clone()),
            };
            let by = f64::from((work.deadline + 1).saturating_sub(self.tip)) * spacing;
            let left = speed.map_or(0.0, |speed| work.seconds(&speed));
            fits.insert(id, work.deadline >= self.tip && left <= by);
        }
        Some(fits)
    }

    /// Which of `jobs` are made in time on `lanes`, given as free of the
    /// proofs running: each of those is made where it runs, in what it has
    /// left there (on a lane planned as failing, that and a full proof
    /// again), and holds that prover until then, as none is set aside for
    /// another ([`Inner::stops`]); the others are planned after
    /// ([`plan`]). One running on a prover that no lane is (let go of, or
    /// not planned with), or on a lane with no speed of its curve, is
    /// planned as the others, in full.
    fn held(
        &self,
        jobs: &[([u8; 32], Work)],
        lanes: &[Lane],
        spacing: f64,
    ) -> HashMap<[u8; 32], bool> {
        let mut lanes = lanes.to_vec();
        let mut taken = vec![false; lanes.len()];
        let mut waiting = Vec::new();
        let mut fits = HashMap::new();
        for (id, work) in jobs {
            let on = self.running.get(id).map(|(_, slot)| *slot);
            let on = on
                .filter(|slot| *slot == LOCAL || self.machines.get(slot).is_some_and(|m| !m.stop));
            let lane = on.and_then(|slot| {
                (0..lanes.len()).find(|i| lanes[*i].local == (slot == LOCAL) && !taken[*i])
            });
            let held = lane.and_then(|i| {
                let speed = lanes[i].speed_on(work.suite)?;
                Some((i, speed.seconds(work.cycles), work.seconds(speed)))
            });
            let Some((i, full, left)) = held else {
                let work = Work {
                    elapsed: 0.0,
                    ..*work
                };
                waiting.push((*id, work));
                continue;
            };
            taken[i] = true;
            let proven = full - left;
            lanes[i].at = lanes[i].takes_cycles(full) - proven;
            let by = f64::from((work.deadline + 1).saturating_sub(self.tip)) * spacing;
            fits.insert(*id, work.deadline >= self.tip && lanes[i].at <= by);
        }
        fits.extend(plan(&waiting, &lanes, self.tip, spacing));
        fits
    }

    /// The machines rented and not let go of.
    fn live_machines(&self) -> usize {
        self.machines.values().filter(|m| !m.stop).count()
    }

    /// The proofs committed to and not made, with the seconds each was
    /// proven for already.
    fn committed(&self) -> Vec<([u8; 32], Work)> {
        self.jobs
            .iter()
            .filter(|(_, j)| !j.proven)
            .map(|(id, j)| {
                let elapsed = self
                    .running
                    .get(id)
                    .map_or(0.0, |(since, _)| since.elapsed().as_secs_f64());
                let work = Work {
                    deadline: j.deadline,
                    release: j.release,
                    cycles: j.cycles,
                    elapsed,
                    local: self.own.contains_key(id),
                    suite: j.suite,
                };
                (*id, work)
            })
            .collect()
    }

    /// The machines to rent now, and one to let go of: the fewest rented
    /// now that leave late only what renting all now would, the others
    /// planned as rented later (so renting waits for need); and at least
    /// one when `due` is work that nothing else can start. A machine idle
    /// for a while is let go of when one rented anew would do as well.
    fn wanted(&self, spacing: f64, due: bool) -> Want {
        let (Some(pool), Some(_)) = (&self.pool, self.rented_speed()) else {
            return Want::default();
        };
        let jobs: Vec<_> = self
            .committed()
            .into_iter()
            .filter(|(id, w)| w.deadline >= self.tip && !self.running.contains_key(id))
            .collect();
        let base = self.present();
        // A BLS12-381 proof takes the hub's own prover's time, and is no
        // reason to rent: machines make none.
        let rentable = |id: &[u8; 32]| self.jobs[id].suite == Suite::Bn254;
        let late = |lanes: &[Lane]| -> Vec<[u8; 32]> {
            let mut late: Vec<_> = plan(&jobs, lanes, self.tip, spacing)
                .into_iter()
                .filter(|(id, fits)| !fits && rentable(id))
                .map(|(id, _)| id)
                .collect();
            late.sort();
            late
        };
        let with = |now: usize, later: usize| {
            let mut lanes = base.clone();
            lanes.extend(self.unrented(now, pool.lead));
            lanes.extend(self.unrented(later, pool.lead + DEFER));
            late(&lanes)
        };
        // Work released now: renting later saves nothing of it, the
        // machine needed anyway; only what can't start yet waits.
        let released: Vec<_> = jobs
            .iter()
            .filter(|(id, w)| w.release <= self.tip && self.jobs[id].frozen)
            .cloned()
            .collect();
        let late_released = |now: usize| {
            let mut lanes = base.clone();
            lanes.extend(self.unrented(now, pool.lead));
            let mut late: Vec<_> = plan(&released, &lanes, self.tip, spacing)
                .into_iter()
                .filter(|(id, fits)| !fits && rentable(id))
                .map(|(id, _)| id)
                .collect();
            late.sort();
            late
        };
        let free = pool.machines.saturating_sub(self.live_machines());
        let all = with(free, 0);
        let all_released = late_released(free);
        let mut rent = (0..=free)
            .find(|a| with(*a, free - a) == all && late_released(*a) == all_released)
            .unwrap_or(free);
        if rent == 0 && free > 0 && due && base.is_empty() {
            rent = 1;
        }
        let now = Instant::now();
        let busy: Vec<u64> = self.running.values().map(|(_, slot)| *slot).collect();
        let current = late(&base);
        let release = self
            .machines
            .iter()
            .filter(|(slot, m)| {
                !m.stop
                    && m.booting.is_none()
                    && now.duration_since(m.idle) >= IDLE
                    && !busy.contains(slot)
                    && self.background != Some(**slot)
            })
            .map(|(slot, _)| *slot)
            .find(|slot| {
                let mut lanes: Vec<Lane> = base
                    .iter()
                    .filter(|l| l.slot != Some(*slot))
                    .cloned()
                    .collect();
                // As one rented later would, the model renting waits by:
                // else let go of and rented again at once.
                lanes.extend(self.unrented(1, pool.lead + DEFER));
                late(&lanes) == current
            });
        Want { rent, release }
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn alert(&self, message: &str) {
        match self.alert.get() {
            Some(alert) => alert(message),
            None => tracing::error!("alert: {message}"),
        }
    }

    fn set_readiness(&self, readiness: Readiness) {
        let before = self.state().readiness.replace(readiness.clone());
        match &readiness {
            Readiness::Ready(speed) => tracing::info!(
                device = %speed.device,
                segment_cycles = speed.segment_cycles,
                segment_s = speed.segment,
                tail_s = speed.tail,
                "the hub's prover is ready"
            ),
            Readiness::NotReady(why) if before != Some(readiness.clone()) => {
                let was_ready = matches!(before, Some(Readiness::Ready(_)));
                match self.state().pool.is_some() && !was_ready {
                    // Machines rented prove: the renting tells what blocks
                    // it. One the hub proved on, lost, is told: what only
                    // it makes (under a holder's own setup) waits for it.
                    true => tracing::warn!("the hub's own prover is not ready: {why}"),
                    false => self.alert(&not_ready(why)),
                }
            }
            _ => {}
        }
        self.wake.notify_all();
    }

    /// That `program` reads a statement's input of the Base of `bytes`
    /// (`hp-reads`).
    fn reads(&self, bytes: &[u8], program: &[u8; 32]) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let digest = licash::crypto::tagged_hash("licash/hub/reads", &[bytes]);
        let path = self
            .dir
            .join(format!("reads-{}.base", hex::encode(&digest[..8])));
        std::fs::write(&path, bytes)?;
        let out = self
            .command()
            .arg("hp-reads")
            .arg(&path)
            .arg(hex::encode(program))
            .output();
        let _ = std::fs::remove_file(&path);
        let out = out.with_context(|| format!("{} doesn't run", self.command))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            // Its error, not the guest's panic before it.
            let why = stderr.find("Error:").map_or(&*stderr, |at| &stderr[at..]);
            bail!("{}", why.trim().replace('\n', " "));
        }
        Ok(())
    }

    fn command(&self) -> Command {
        command_of(&self.command)
    }

    /// What the probe's report `probe` says keeps its prover from being
    /// ready: its problems, and the programs it lacks of those the hub
    /// proves with.
    fn problems(&self, probe: &serde_json::Value) -> Vec<String> {
        let mut problems: Vec<String> = probe["problems"]
            .as_array()
            .map(|p| {
                p.iter()
                    .filter_map(|p| p.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if !uninstalled(probe, &[self.program]).is_empty() {
            problems.push(format!(
                "the program contracts open under, {}, is not installed",
                hex::encode(self.program)
            ));
        }
        if let Some(chain) = self.chain_program {
            if !uninstalled(probe, &[chain]).is_empty() {
                problems.push(format!(
                    "the chain program its statement verifies, {}, is not installed",
                    hex::encode(chain)
                ));
            }
        }
        problems
    }

    /// Probe, then benchmark unless measured on this device before. The
    /// probe executes the program contracts open under on the benchmark's
    /// input, which the prover's own library made: one built before a change
    /// of format leaves the prover not ready, and no contract opened.
    fn ready(&self) -> Result<Speed> {
        let program = hex::encode(self.program);
        let out = self
            .command()
            .arg("probe")
            .arg(&program)
            .output()
            .with_context(|| format!("no prover: {} doesn't run", self.command))?;
        if !out.status.success() {
            bail!(
                "{} probe: {}",
                self.command,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let probe: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let problems = self.problems(&probe);
        if !problems.is_empty() {
            bail!("{}", problems.join("; "));
        }
        // Those before missing: their contracts' claims alone withheld.
        let missing = uninstalled(&probe, &self.before);
        if !missing.is_empty() && self.state().uninstalled != missing {
            let ids: Vec<_> = missing.iter().map(hex::encode).collect();
            self.alert(&format!(
                "the hub's prover lacks programs contracts opened under before ({}): \
                 it responds to no contested claim of their contracts",
                ids.join(", ")
            ));
        }
        self.state().uninstalled = missing;
        self.state().installed = Some(installed(&probe));
        let device = probe["device"].as_str().unwrap_or("cpu").to_owned();
        if device == "cpu" {
            tracing::warn!("the hub's prover has no GPU: it proves on the CPU, hours a proof");
        }
        std::fs::create_dir_all(&self.dir)?;
        let kept = self.dir.join("bench.json");
        let measured = std::fs::read(&kept)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .and_then(|v| Speed::from_json(&v));
        if let Some(speed) = measured.filter(|s| s.device == device) {
            return Ok(speed);
        }
        tracing::warn!(%device, "benchmarking the hub's prover: minutes");
        let log = std::fs::File::create(self.dir.join("bench.log"))?;
        let status = self
            .command()
            .arg("bench")
            .arg(&kept)
            .arg(&program)
            .stdout(log.try_clone()?)
            .stderr(log)
            .status()?;
        if !status.success() {
            bail!("its benchmark failed ({status}): see sp1-proofs/bench.log");
        }
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&kept)?)?;
        Speed::from_json(&v).context("its benchmark's report")
    }

    /// Whether other work waits for the hub's one worker, which the second
    /// command's probe and benchmark yield to: a dispute's proof that can
    /// run, a batch of the header chain a dispute waits for, a holder's
    /// setup to test.
    fn others_wait(&self) -> bool {
        let now = Instant::now();
        let due = |retry: Option<Instant>| retry.is_none_or(|r| r <= now);
        let setup_due = {
            let s = self.state();
            if self.next(&s).is_some()
                || (s.background.is_none() && due(s.chain_retry) && self.batch_due())
            {
                return true;
            }
            due(s.setup_retry)
        };
        setup_due && self.next_test().is_some()
    }

    /// The second command's next step to being ready, if one is due and
    /// nothing else waits: probed, then, with `bench`, benchmarked. Whether
    /// there is more to do at once.
    fn second_step(&self, bench: bool) -> bool {
        let Some(command) = &self.bls_command else {
            return false;
        };
        let status = {
            let s = self.state();
            if !s.second.due() {
                return false;
            }
            s.second.status.clone()
        };
        if self.others_wait() {
            return false;
        }
        let step = match status {
            Status::Unmeasured(device) if bench => self.measure_second(command, &device),
            Status::Unmeasured(_) => return false,
            _ => self.probe_second(command),
        };
        match step {
            Ok(Some(status)) => {
                let more = matches!(status, Status::Unmeasured(_));
                self.set_second(status);
                more
            }
            // Stopped for other work.
            Ok(None) => true,
            Err(e) => {
                self.set_second(Status::NotReady(format!("{e:#}")));
                false
            }
        }
    }

    /// The second command's probe: none if stopped for other work.
    fn probe_second(&self, command: &str) -> Result<Option<Status>> {
        let program = hex::encode(self.program);
        let mut probe = command_of(command);
        probe.args(["probe", &program, "--suite", BLS12_381]);
        let started = Instant::now();
        let within = || *self.probe_within.get().unwrap_or(&PROBE_WITHIN);
        let stop = || started.elapsed() >= within() || self.others_wait();
        let out = output_unless(probe, &stop);
        let late = started.elapsed() >= within();
        // What it answers now replaces what it did, unless stopped.
        if !matches!(out, Ok(None)) || late {
            self.state().second.tests = false;
        }
        let out = out.with_context(|| format!("no prover: {command} doesn't run"))?;
        let Some(out) = out else {
            ensure!(
                !late,
                "{command} probe did not answer in {} s",
                within().as_secs()
            );
            return Ok(None);
        };
        ensure!(
            out.status.success(),
            "{command} probe --suite {BLS12_381}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let probe: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        ensure!(
            probe["suite"] == BLS12_381,
            "{command} probe: its report does not say it answers for {BLS12_381}, as a \
             prover of a previous release's does not"
        );
        self.state().second.tests = uninstalled(&probe, &[self.program]).is_empty();
        let problems = self.problems(&probe);
        ensure!(problems.is_empty(), "{}", problems.join("; "));
        self.state().second.programs = installed(&probe);
        let device = probe["device"].as_str().unwrap_or("cpu");
        Ok(Some(match self.kept_second(device)? {
            Some(speed) => Status::Ready(speed),
            None => Status::Unmeasured(device.to_owned()),
        }))
    }

    /// The second command benchmarked: none if stopped for other work, to
    /// be run again whole.
    fn measure_second(&self, command: &str, device: &str) -> Result<Option<Status>> {
        // Read again: stopped before, it is run again with no probe.
        if let Some(speed) = self.kept_second(device)? {
            return Ok(Some(Status::Ready(speed)));
        }
        std::fs::create_dir_all(&self.dir)?;
        let log = self.dir.join("bench-bls12-381.log");
        let _ = std::fs::remove_file(&log);
        let mut bench = command_of(command);
        bench
            .arg("bench")
            .arg(self.dir.join(BLS_BENCH))
            .arg(hex::encode(self.program))
            .args(["--suite", BLS12_381]);
        tracing::warn!(%device, "benchmarking the hub's prover of BLS12-381: minutes");
        let started = Instant::now();
        let within = || *self.bench_within.get().unwrap_or(&BENCH_WITHIN);
        let stop = || started.elapsed() >= within() || self.others_wait();
        let done = self.run_here(bench, &log, &stop).map_err(|e| {
            anyhow::anyhow!("its benchmark failed ({e:#}): see sp1-proofs/bench-bls12-381.log")
        })?;
        if !done {
            ensure!(
                started.elapsed() < within(),
                "its benchmark was not done in {} s: see sp1-proofs/bench-bls12-381.log",
                within().as_secs()
            );
            return Ok(None);
        }
        let speed = self.kept_second(device)?;
        let speed = speed.context("its benchmark's report is not of BLS12-381 on this device")?;
        Ok(Some(Status::Ready(speed)))
    }

    /// The second command's kept benchmark, if it is of BLS12-381 on
    /// `device`. One that cannot be read is an error, not one to measure
    /// again and write over.
    fn kept_second(&self, device: &str) -> Result<Option<Speed>> {
        let path = self.dir.join(BLS_BENCH);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("its benchmark kept, {}, is unread", path.display()))
            }
        };
        let report: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
        Ok(report.and_then(|report| {
            Speed::from_json(&report).filter(|s| report["suite"] == BLS12_381 && s.device == device)
        }))
    }

    fn set_second(&self, status: Status) {
        let message = match &status {
            Status::NotReady(why) => Some(format!(
                "the hub's prover of BLS12-381 is not ready: BN254 proving continues, and \
                 claims on BLS12-381 contracts get no response: {why}"
            )),
            _ => None,
        };
        let mut s = self.state();
        if let Status::Ready(speed) = &status {
            tracing::info!(
                device = %speed.device,
                segment_cycles = speed.segment_cycles,
                segment_s = speed.segment,
                tail_s = speed.tail,
                "the hub's prover of BLS12-381 is ready"
            );
            s.second.told = None;
        }
        s.second.retry = message.is_some().then(|| Instant::now() + REPROBE);
        s.second.status = status;
        let tell = message.filter(|m| s.second.told.as_ref() != Some(m));
        if tell.is_some() {
            s.second.told.clone_from(&tell);
        }
        drop(s);
        if let Some(message) = tell {
            self.alert(&message);
        }
        self.wake.notify_all();
    }

    fn run(self: Arc<Self>) {
        loop {
            match self.ready() {
                Ok(speed) => {
                    self.set_readiness(Readiness::Ready(speed));
                    self.second_step(false);
                    self.prove_all(LOCAL, &Exec::Local);
                }
                Err(e) => {
                    self.set_readiness(Readiness::NotReady(format!("{e:#}")));
                    std::thread::sleep(REPROBE);
                }
            }
        }
    }

    fn report(&self, report: Report) {
        if let Some(f) = self.reports.get() {
            f(report);
        }
    }

    /// The machine of `slot` failed: let go of, and the renting told.
    fn lose(&self, slot: u64, why: &str) {
        if slot == LOCAL {
            return;
        }
        if let Some(m) = self.state().machines.get_mut(&slot) {
            m.stop = true;
        }
        tracing::warn!(slot, "a machine rented failed: {why}");
        self.report(Report::Lost(slot, why.to_owned()));
        self.wake.notify_all();
    }

    /// Whether `slot` is to stop: a machine let go of, or gone.
    fn stopping(&self, s: &State, slot: u64) -> bool {
        slot != LOCAL && s.machines.get(&slot).is_none_or(|m| m.stop)
    }

    /// Whether `id`'s proof running is to stop: no longer needed (its
    /// contract forgotten, or proven meanwhile).
    fn stops(&self, id: &[u8; 32], slot: u64) -> bool {
        let s = self.state();
        !s.jobs.get(id).is_some_and(|j| !j.proven) || self.stopping(&s, slot)
    }

    /// The next proof for the hub's own prover ([`Inner::next_for`]).
    fn next(&self, s: &State) -> Option<([u8; 32], [u8; 32])> {
        self.next_for(s, LOCAL)
    }

    /// The next proof for `slot` to make, if any now: the earliest that
    /// the plan makes on it, else the earliest the plan makes late
    /// everywhere (tried still), else the earliest planned on another that
    /// it would make in time itself. None of another's running, nor, on a
    /// machine rented, of a holder's own setup.
    fn next_for(&self, s: &State, slot: u64) -> Option<([u8; 32], [u8; 32])> {
        let lanes = s.present();
        let me = lanes.iter().position(|l| l.slot == Some(slot))?;
        let now = Instant::now();
        let runnable = |id: &[u8; 32], j: &Job| {
            j.frozen
                && !j.proven
                && j.deadline >= s.tip
                && j.retry.is_none_or(|r| r <= now)
                && !s.running.contains_key(id)
        };
        let jobs: Vec<_> = s
            .committed()
            .into_iter()
            .filter(|(id, _)| runnable(id, &s.jobs[id]))
            .collect();
        let placed = schedule(&jobs, &lanes, s.tip, self.spacing);
        let mine = &lanes[me];
        let by = |w: &Work| f64::from((w.deadline + 1).saturating_sub(s.tip)) * self.spacing;
        let mut order: Vec<_> = jobs
            .iter()
            .filter_map(|(id, w)| {
                let takes = mine.takes(w)?;
                let rank = match placed[id] {
                    Some(lane) if lane == me => 0,
                    None => 1,
                    Some(_) if takes <= by(w) => 2,
                    Some(_) => return None,
                };
                Some((rank, w.deadline, *id))
            })
            .collect();
        order.sort();
        let (_, _, id) = order.first()?;
        Some((*id, s.jobs[id].program))
    }

    /// Whether `slot` may prove the header chain's batches, and test
    /// setups, now: one slot at a time; the hub's own prover, or a machine
    /// rented while a dispute waits for a batch (batches alone: one is not
    /// kept rented for the chain's growing).
    fn may_background(&self, s: &State, slot: u64) -> bool {
        let free = s.background.is_none_or(|b| b == slot);
        match slot {
            LOCAL => free && (self.chain.is_some() || self.setups.get().is_some()),
            _ => free && self.batch_due(),
        }
    }

    /// Whether a batch of the header chain a dispute waits for is not made.
    fn batch_due(&self) -> bool {
        self.chain.as_ref().is_some_and(|chain| {
            let asked = chain.demanded();
            asked > 0 && chain.receipt_through(asked).is_none()
        })
    }

    /// Make the proofs committed to on `slot`, one at a time, for as long
    /// as the hub runs, or the machine is let go of.
    fn prove_all(&self, slot: u64, exec: &Exec) {
        loop {
            let ((id, program), suite) = {
                let mut s = self.state();
                let mut chained = false;
                // Whether the second command was looked after since the
                // last wait, and has more to do at once.
                let (mut tended, mut more) = (false, false);
                // What the disputes asked of the header chain, and asked
                // when its batch was last looked for.
                let demanded = || self.chain.as_ref().map(|chain| chain.demanded());
                let mut looked = None;
                // Each pass takes a proof, looks for a batch (the lock let
                // go of), or waits (likewise), but for one right after a
                // look: none loops holding the lock, which every caller of
                // the prover would wait on.
                loop {
                    if self.stopping(&s, slot) {
                        return;
                    }
                    if let Some(next) = self.next_for(&s, slot) {
                        s.running.insert(next.0, (Instant::now(), slot));
                        break (next, s.jobs[&next.0].suite);
                    }
                    // Nothing to contest: the header chain's batches, once.
                    // The lock is not held while one runs, so the next
                    // check is of what was committed meanwhile.
                    if self.may_background(&s, slot) && !chained {
                        chained = true;
                        s.background = Some(slot);
                        drop(s);
                        looked = demanded();
                        let lost = self.background(slot, exec);
                        if slot == LOCAL {
                            self.test_setup();
                        }
                        s = self.state();
                        s.background = None;
                        if let Some(m) = s.machines.get_mut(&slot) {
                            m.idle = Instant::now();
                        }
                        if let Some(why) = lost {
                            drop(s);
                            self.lose(slot, &why);
                            s = self.state();
                        }
                        continue;
                    }
                    if slot == LOCAL && !tended && s.second.due() {
                        tended = true;
                        drop(s);
                        more = self.second_step(true);
                        s = self.state();
                        continue;
                    }
                    // Just looked for, it is looked for again, not waited
                    // for, if a dispute asked for more since: its wake,
                    // before this waits, would be lost. Checked last, as
                    // close to the wait as can be.
                    let again = (chained && demanded() != looked) || more;
                    (chained, tended, more) = (false, false, false);
                    if !again {
                        s = self
                            .wake
                            .wait_timeout(s, RETRY)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0;
                    }
                }
            };
            let ran = self.prove(&id, &program, suite, slot, exec);
            let mut s = self.state();
            s.running.remove(&id);
            if let Some(m) = s.machines.get_mut(&slot) {
                m.idle = Instant::now();
            }
            let renting = s.pool.is_some();
            let did = s.machines.get(&slot).is_some_and(|m| m.did);
            let Some(job) = s.jobs.get_mut(&id) else {
                // Forgotten meanwhile: the machine's failure is still its.
                drop(s);
                if let Ran::Lost(why) = ran {
                    self.lose(slot, &why);
                }
                continue;
            };
            match ran {
                Ran::Done => {
                    job.proven = true;
                    job.retry = None;
                    job.failures = 0;
                    if slot != LOCAL {
                        s.made_by.insert(id, slot);
                        if let Some(m) = s.machines.get_mut(&slot) {
                            m.did = true;
                        }
                        drop(s);
                        self.report(Report::Did(slot));
                    }
                }
                // Stopped: no longer needed, or the machine let go of.
                Ran::Stopped => {}
                Ran::Lost(why) => {
                    drop(s);
                    self.lose(slot, &why);
                }
                Ran::Failed(e) => {
                    job.failures += 1;
                    job.retry = Some(Instant::now() + RETRY);
                    // Renting, a failure is told once the job failed again
                    // (maybe elsewhere): one machine's is no news.
                    let tell = job.failures == if renting { 2 } else { 1 };
                    drop(s);
                    let message = format!(
                        "contract {}: the prover failed, trying again (see sp1-proofs/{}/prover.log): {e:#}",
                        crate::hex_id(&id),
                        crate::hex_id(&id)
                    );
                    match tell {
                        true => self.alert(&message),
                        false => tracing::error!("{message}"),
                    }
                    // A machine's failure may be its own (its memory, its
                    // GPU): let go of, the job tried again on another. One
                    // that made a proof kept, the job's more likely.
                    if !did {
                        self.lose(slot, &format!("its proof failed: {e:#}"));
                    }
                }
            }
            self.wake.notify_all();
        }
    }

    /// Run `command` here, its output appended to `log`, until it ends or
    /// `stop` says so: whether it ended well, or false if stopped.
    fn run_here(&self, mut command: Command, log: &Path, stop: &dyn Fn() -> bool) -> Result<bool> {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)?;
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .with_context(|| format!("run {program}"))?;
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "{status}");
                return Ok(true);
            }
            if stop() {
                stop_child(&mut child);
                return Ok(false);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    /// Seconds a rented machine is given for a proof of `cycles` before it
    /// is taken to fail: what it is planned to take, and some to send it.
    fn within(&self, cycles: u64) -> Duration {
        let planned = self
            .state()
            .rented_speed()
            .map_or(3600.0, |s| s.seconds(cycles));
        Duration::from_secs_f64(planned + OVERRUN)
    }

    /// The next batch of the header chain, if one is due and `slot` is
    /// free of disputes: proven, or stopped (to be proven again whole) the
    /// moment a dispute's proof can run on it. A machine's that failed:
    /// why.
    fn background(&self, slot: u64, exec: &Exec) -> Option<String> {
        let (Some(chain), Some(program)) = (&self.chain, self.chain_program) else {
            return None;
        };
        if self.state().chain_retry.is_some_and(|r| r > Instant::now()) {
            return None;
        }
        let pending = match chain.next_batch() {
            Ok(Some(pending)) => pending,
            Ok(None) => return None,
            Err(e) => {
                tracing::error!("the header chain's next batch: {e:#}");
                self.state().chain_retry = Some(Instant::now() + RETRY);
                return None;
            }
        };
        if slot != LOCAL && !pending.demanded {
            return None;
        }
        // A batch a dispute waits for is not stopped for another's proof:
        // that dispute could not start without it.
        let yields = || {
            let s = self.state();
            self.stopping(&s, slot) || (!pending.demanded && self.next_for(&s, slot).is_some())
        };
        let started = Instant::now();
        tracing::info!(
            through = pending.through,
            slot,
            "proving a batch of the hub's header chain"
        );
        let log = pending.work.join("prover.log");
        let ran = match exec {
            Exec::Local => {
                let mut command = self.command();
                command
                    .arg("chain-prove")
                    .arg(&pending.input)
                    .arg(&pending.work)
                    .arg(hex::encode(program));
                if let Some(receipt) = &pending.assume {
                    command.arg("--assume").arg(receipt);
                }
                match self.run_here(command, &log, &yields) {
                    Ok(true) => Ran::Done,
                    Ok(false) => Ran::Stopped,
                    Err(e) => Ran::Failed(e),
                }
            }
            Exec::Remote(remote) => {
                let mut args = vec!["batch.bin".into(), ".".into(), hex::encode(program)];
                let mut inputs = vec![("batch.bin", pending.input.clone())];
                if let Some(receipt) = &pending.assume {
                    args.extend(["--assume".into(), "assume.receipt".into()]);
                    inputs.push(("assume.receipt", receipt.clone()));
                }
                let job = remote::Job {
                    command: "chain-prove",
                    args,
                    inputs,
                    outputs: &["receipt", "stdout"],
                    out: &pending.work,
                    log: &log,
                    // Its headers at most, 80 bytes each.
                    within: self.within(chain_batch_cycles(headers_in(&pending.input))),
                };
                match remote.run(&job, &yields) {
                    remote::Outcome::Done => {
                        self.verify_receipt(&pending.input, &pending.work, program)
                    }
                    remote::Outcome::Stopped => Ran::Stopped,
                    remote::Outcome::Failed(why) => Ran::Failed(anyhow::anyhow!(why)),
                    remote::Outcome::Lost(why) => Ran::Lost(why),
                }
            }
        };
        let ran = match ran {
            Ran::Done => match chain.done(&pending) {
                Ok(()) => {
                    tracing::info!(
                        through = pending.through,
                        seconds = started.elapsed().as_secs(),
                        "a batch of the hub's header chain proved"
                    );
                    if slot != LOCAL {
                        self.report(Report::Did(slot));
                    }
                    Ran::Done
                }
                Err(e) => Ran::Failed(e),
            },
            other => other,
        };
        match ran {
            Ran::Done => None,
            Ran::Stopped => {
                tracing::info!("a batch of the header chain stopped for a dispute's proof");
                None
            }
            Ran::Failed(e) => {
                self.state().chain_retry = Some(Instant::now() + RETRY);
                tracing::error!(
                    through = pending.through,
                    "a batch of the hub's header chain failed, trying again \
                     (see {}/prover.log): {e:#}",
                    pending.work.display()
                );
                None
            }
            Ran::Lost(why) => Some(why),
        }
    }

    /// The receipt a machine made in `work` of the batch `input`, verified
    /// here (`licash-sp1 chain-verify`, on no device) before it is kept: a
    /// false one would stop every chained dispute's proof. One that does
    /// not verify is the machine's failure.
    fn verify_receipt(&self, input: &Path, work: &Path, program: [u8; 32]) -> Ran {
        let receipt = work.join("receipt");
        if !receipt.exists() {
            return Ran::Lost("it left no receipt".into());
        }
        let out = self
            .command()
            .arg("chain-verify")
            .arg(input)
            .arg(&receipt)
            .arg(hex::encode(program))
            .output();
        match out {
            Err(e) => Ran::Failed(anyhow::anyhow!(
                "{} chain-verify doesn't run: {e}",
                self.command
            )),
            Ok(out) if out.status.success() => Ran::Done,
            Ok(out) => {
                let _ = std::fs::remove_file(&receipt);
                Ran::Lost(format!(
                    "its receipt does not verify: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
            }
        }
    }

    /// The next holder's setup to test: one on BLS12-381 only while the
    /// second command answers for it ([`Second::tests`]).
    fn next_test(&self) -> Option<setups::Id> {
        let tests = self.state().second.tests;
        let mut to_test = self.setups.get()?.to_test().into_iter();
        to_test.find(|(suite, _)| *suite == Suite::Bn254 || tests)
    }

    /// Tell the operator, once per change, why setups on BLS12-381 wait to
    /// be tested: none of their attempts counted meanwhile.
    fn tell_waiting(&self, setups: &Setups) {
        let waiting = (setups.to_test().iter()).any(|(suite, _)| *suite == Suite::Bls12_381);
        let message = {
            let mut s = self.state();
            let why = match &s.second.status {
                Status::Unprobed => return,
                Status::NotReady(why) => why.clone(),
                _ => "its last probe did not answer for it".into(),
            };
            let message = (waiting && !s.second.tests).then(|| {
                format!(
                    "holders' setups on BLS12-381 wait to be tested, until the hub's prover \
                     of BLS12-381 answers for it with the program installed: {why}"
                )
            });
            if message == s.second.waiting {
                return;
            }
            s.second.waiting.clone_from(&message);
            message
        };
        if let Some(message) = message {
            self.alert(&message);
        }
    }

    /// Test the next holder's setup installed and not tested, if the
    /// prover is free of disputes: the benchmark's statement proven under
    /// its keys, by the prover of its curve, stopped (to be tested again
    /// whole) the moment a dispute's proof can run. Its proof decides it
    /// ([`Setups::tested`]).
    fn test_setup(&self) {
        let Some(setups) = self.setups.get() else {
            return;
        };
        self.tell_waiting(setups);
        if self.state().setup_retry.is_some_and(|r| r > Instant::now()) {
            return;
        }
        let Some((suite, digest)) = self.next_test() else {
            return;
        };
        let work = setups.dir_of(suite, &digest).join("test");
        let ran = (|| -> Result<bool> {
            std::fs::create_dir_all(&work)?;
            let _ = std::fs::remove_file(work.join("proof.json"));
            let mut command = self.command_on(suite)?;
            command
                .arg("setup-test")
                .arg(&work)
                .arg(hex::encode(self.program))
                .arg("--setup")
                .arg(setups.installed(suite, &digest));
            if suite == Suite::Bls12_381 {
                command.args(["--suite", BLS12_381]);
            }
            tracing::info!(setup = %hex::encode(digest), "testing a holder's setup");
            let dispute = || self.next(&self.state()).is_some();
            let ran = self.run_here(command, &work.join("prover.log"), &dispute)?;
            if !ran {
                tracing::info!("a test of a holder's setup stopped for a dispute's proof");
            }
            Ok(ran)
        })();
        match ran {
            Ok(true) => setups.tested(suite, &digest, &self.program, &work.join("proof.json")),
            Ok(false) => {}
            Err(e) => {
                self.state().setup_retry = Some(Instant::now() + RETRY);
                tracing::error!(
                    setup = %hex::encode(digest),
                    "a test of a holder's setup failed (see {}/{}/test/prover.log): {e:#}",
                    setups::dir_name(suite),
                    hex::encode(digest)
                );
                setups.test_failed(suite, &digest);
            }
        }
    }

    /// The command which proves on `suite` here.
    fn command_on(&self, suite: Suite) -> Result<Command> {
        Ok(match suite {
            Suite::Bn254 => self.command(),
            Suite::Bls12_381 => {
                command_of((self.bls_command.as_deref()).context("no prover of BLS12-381")?)
            }
        })
    }

    /// Prove `id`'s frozen input with `program` on `slot`, on the curve
    /// `suite`: a BLS12-381 one here alone, by the second command (no
    /// machine rented is planned one).
    fn prove(
        &self,
        id: &[u8; 32],
        program: &[u8; 32],
        suite: Suite,
        slot: u64,
        exec: &Exec,
    ) -> Ran {
        let dir = self.dir.join(crate::hex_id(id));
        let started = Instant::now();
        tracing::warn!(id = %crate::hex_id(id), slot, "proving the hub's statement");
        let stop = || self.stops(id, slot);
        // the receipt of the chain its statement verifies, frozen with it
        let chain = dir.join("chain.receipt");
        let ran = match exec {
            Exec::Local => (|| -> Result<bool> {
                let mut command = self.command_on(suite)?;
                command
                    .arg("hp-prove")
                    .arg(dir.join("input.bin"))
                    .arg(&dir)
                    .arg(hex::encode(program));
                // Under its holder's own setup, if it is: proven with its keys.
                let own = self.state().own.get(id).copied();
                if let Some(digest) = own {
                    let setups = self.setups.get().context("no setups of holders kept")?;
                    ensure!(
                        setups.ready(suite, &digest).is_some(),
                        "its holder's setup, {}, is not ready",
                        hex::encode(digest)
                    );
                    command.arg("--setup").arg(setups.installed(suite, &digest));
                }
                if chain.exists() {
                    command.arg("--assume").arg(&chain);
                }
                if suite == Suite::Bls12_381 {
                    command.args(["--suite", BLS12_381]);
                }
                if !self.run_here(command, &dir.join("prover.log"), &stop)? {
                    return Ok(false);
                }
                ensure!(dir.join("proof.json").exists(), "it left no proof");
                Ok(true)
            })()
            .map_or_else(Ran::Failed, |done| match done {
                true => Ran::Done,
                false => Ran::Stopped,
            }),
            Exec::Remote(remote) => {
                let mut args = vec!["input.bin".into(), ".".into(), hex::encode(program)];
                let mut inputs = vec![("input.bin", dir.join("input.bin"))];
                if chain.exists() {
                    args.extend(["--assume".into(), "chain.receipt".into()]);
                    inputs.push(("chain.receipt", chain.clone()));
                }
                let cycles = self.state().jobs.get(id).map_or(0, |j| j.cycles);
                let log = dir.join("prover.log");
                let job = remote::Job {
                    command: "hp-prove",
                    args,
                    inputs,
                    outputs: &["proof.json", "stdout"],
                    out: &dir,
                    log: &log,
                    within: self.within(cycles),
                };
                match remote.run(&job, &stop) {
                    remote::Outcome::Done if dir.join("proof.json").exists() => Ran::Done,
                    remote::Outcome::Done => Ran::Lost("it left no proof".into()),
                    remote::Outcome::Stopped => Ran::Stopped,
                    remote::Outcome::Failed(why) => Ran::Failed(anyhow::anyhow!(why)),
                    remote::Outcome::Lost(why) => Ran::Lost(why),
                }
            }
        };
        match &ran {
            Ran::Done => tracing::info!(
                id = %crate::hex_id(id),
                slot,
                seconds = started.elapsed().as_secs(),
                "the hub's statement proved"
            ),
            Ran::Stopped => {
                tracing::info!(id = %crate::hex_id(id), "a proof no longer needed: stopped")
            }
            _ => {}
        }
        ran
    }
}

/// A run of the prover `command`.
fn command_of(command: &str) -> Command {
    let mut cmd = Command::new(command);
    cmd.stdin(Stdio::null());
    // Stopped, or the hub gone, the prover leaves nothing proving: it
    // leads a process group of its own, with the GPU server it starts,
    // which is killed whole ([`stop_child`]) and kills itself if the hub
    // ends (sp1/host).
    cmd.env("LICASH_SP1_WITH_PARENT", "1");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd
}

/// What `command` says, unless `stop` says so first: then it is stopped. It
/// has not said it all while a process it leaves behind holds its output
/// open: `stop` is heeded until then, and its process group killed.
fn output_unless(mut command: Command, stop: &dyn Fn() -> bool) -> std::io::Result<Option<Output>> {
    fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut read = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut read);
            }
            read
        })
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (stdout, stderr) = (drain(child.stdout.take()), drain(child.stderr.take()));
    loop {
        let read = || stdout.is_finished() && stderr.is_finished();
        if let Some(status) = child.try_wait()?.filter(|_| read()) {
            return Ok(Some(Output {
                status,
                stdout: stdout.join().unwrap_or_default(),
                stderr: stderr.join().unwrap_or_default(),
            }));
        }
        if stop() {
            stop_child(&mut child);
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The most headers the batch input at `path` holds: 80 bytes each.
fn headers_in(path: &Path) -> u32 {
    let len = std::fs::metadata(path).map_or(0, |m| m.len());
    u32::try_from(len / 80 + 1).unwrap_or(u32::MAX)
}

/// Stop a prover [`Inner::command`] ran: its process group, which holds the
/// GPU server it started (that SP1's client would otherwise leave running,
/// proving, once the prover is killed).
fn stop_child(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        use rustix::process::{kill_process_group, Pid, Signal};
        let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A proof of about `seconds` on [`lane`]'s prover.
    fn work(deadline: u32, release: u32, seconds: f64) -> Work {
        Work {
            deadline,
            release,
            cycles: seconds as u64,
            elapsed: 0.0,
            local: false,
            suite: Suite::Bn254,
        }
    }

    /// A prover free `at` seconds from now, proving a cycle a second.
    fn lane(at: f64, local: bool) -> Lane {
        Lane {
            at,
            speed: Speed {
                device: "cuda".into(),
                segment_cycles: 1,
                segment: 1.0 / MARGIN,
                tail: 0.0,
            },
            bls12_381: None,
            local,
            slot: None,
            retry: None,
        }
    }

    /// The hub's own prover alone.
    fn one() -> Vec<Lane> {
        vec![lane(0.0, true)]
    }

    #[test]
    fn the_plan_makes_proofs_earliest_deadline_first_and_leaves_out_those_late() {
        // A block every 600 s from tip 100.
        let jobs = [
            ([1; 32], work(110, 100, 3_000.0)),
            ([2; 32], work(105, 100, 3_000.0)),
            // Late whatever: left out, taking no time from the next.
            ([3; 32], work(106, 100, 9_000.0)),
            ([4; 32], work(112, 100, 1_200.0)),
        ];
        let fits = plan(&jobs, &one(), 100, 600.0);
        // [2] by 3,000 s of 3,600; [1] by 6,000 of 6,600; [4] by 7,200 of 7,800.
        assert_eq!(
            [
                fits[&[1; 32]],
                fits[&[2; 32]],
                fits[&[3; 32]],
                fits[&[4; 32]]
            ],
            [true, true, false, true]
        );
        // One can't start before its release; one past its deadline is late.
        let fits = plan(
            &[
                ([5; 32], work(110, 106, 3_100.0)),
                ([6; 32], work(99, 90, 1.0)),
            ],
            &one(),
            100,
            600.0,
        );
        assert_eq!((fits[&[5; 32]], fits[&[6; 32]]), (false, false));
        let fits = plan(&[([5; 32], work(110, 105, 3_000.0))], &one(), 100, 600.0);
        assert!(fits[&[5; 32]]);
    }

    /// A machine rented is planned as failing each proof once, late, and
    /// its proof as made again in full after its retry: what fits once on
    /// it is not committed to unless that fits too.
    #[test]
    fn a_proof_on_a_machine_rented_is_planned_with_time_for_another() {
        // From tip 100, a block every 600 s: due by 3,600 s.
        let retrying = |at| Lane {
            retry: Some(600.0),
            ..lane(at, false)
        };
        // 2 x 1,000 + 180 + 150 (lost, noticed, handed on) + 600 = 2,930
        // s: in time.
        let fits = plan(
            &[([1; 32], work(105, 100, 1_000.0))],
            &[retrying(0.0)],
            100,
            600.0,
        );
        assert!(fits[&[1; 32]]);
        // 2 x 1,500 + 180 + 150 + 600 = 3,930 s: late, though made once in
        // time.
        let jobs = [([2; 32], work(105, 100, 1_500.0))];
        assert!(!plan(&jobs, &[retrying(0.0)], 100, 600.0)[&[2; 32]]);
        assert!(plan(&jobs, &[lane(0.0, false)], 100, 600.0)[&[2; 32]]);
        // The hub's own prover is planned as it proves.
        assert!(plan(&jobs, &[retrying(0.0), lane(0.0, true)], 100, 600.0)[&[2; 32]]);
        assert_eq!(
            makespan(&[(Suite::Bn254, 1_000)], &[retrying(0.0)]),
            2_930.0
        );
        // Within 150 s of its deadline, one fitting but for the failure's
        // wait and looks is not committed to: from tip 100, due by 3,600 s.
        let close = [([3; 32], work(105, 100, 1_340.0))];
        assert!(!plan(&close, &[retrying(0.0)], 100, 600.0)[&[3; 32]]);
    }

    #[test]
    fn the_plan_makes_each_proof_on_the_prover_that_finishes_it_first() {
        // Three proofs of 3,000 s due by 6,600 s: one prover makes two.
        let jobs: Vec<_> = (1..=3u8)
            .map(|i| ([i; 32], work(110, 100, 3_000.0)))
            .collect();
        let made = |lanes: &[Lane]| {
            plan(&jobs, lanes, 100, 600.0)
                .values()
                .filter(|f| **f)
                .count()
        };
        assert_eq!(made(&one()), 2);
        // A machine up in 1,800 s makes the third by 4,800.
        assert_eq!(made(&[lane(0.0, true), lane(1_800.0, false)]), 3);
        // Up only in 4,000 s, too late for any.
        assert_eq!(made(&[lane(0.0, true), lane(4_000.0, false)]), 2);
        // Only the hub's own prover makes a proof under its holder's own
        // setup: a machine alone makes none of them.
        let own = [(
            [9; 32],
            Work {
                local: true,
                ..work(110, 100, 10.0)
            },
        )];
        assert!(!plan(&own, &[lane(0.0, false)], 100, 600.0)[&[9; 32]]);
        let at = schedule(&own, &[lane(0.0, false), lane(100.0, true)], 100, 600.0);
        assert_eq!(at[&[9; 32]], Some(1));
        // A proof proven for a while already takes only what is left.
        let half = [(
            [8; 32],
            Work {
                elapsed: 3_000.0,
                ..work(101, 100, 4_000.0)
            },
        )];
        assert!(plan(&half, &one(), 100, 600.0)[&[8; 32]]);
    }

    #[test]
    fn the_makespan_spreads_proofs_over_the_provers() {
        let lanes = [lane(0.0, true), lane(100.0, false)];
        // 1,000 on one, 600 + 400 from 100 on the other.
        let proofs = [1_000, 600, 400].map(|c| (Suite::Bn254, c));
        let span = makespan(&proofs, &lanes);
        assert!((span - 1_100.0).abs() < 1e-6, "{span}");
        let span = makespan(&proofs, &one());
        assert!((span - 2_000.0).abs() < 1e-6, "{span}");
    }

    #[test]
    fn a_proofs_seconds_are_its_segments_and_the_wrap_with_the_margin() {
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 250_000,
            segment: 3.0,
            tail: 100.0,
        };
        assert_eq!(speed.seconds(500_001), MARGIN * (3.0 * 3.0 + 100.0));
        // The benchmark's answered input, 27,337 bytes of which 15 headers
        // and 2,044 of a body, under SP1's program: 65.3 M measured, read
        // 55% over, as every byte is read at the funded notes' cost.
        let read = |bytes: u64| {
            cycles_with_bodies(COMPACT_HEADER_CYCLES, 15, bytes - 15 * 80, 2_044) as f64
        };
        let estimated = read(27_337) / 65_306_416.0;
        assert!((1.0..1.6).contains(&estimated), "{estimated}");
        // The statement's answered input of funded notes, 20,744 bytes, the
        // same body: 76.2 M, read 3% under.
        let estimated = read(20_744) / 76_186_082.0;
        assert!((0.94..1.0).contains(&estimated), "{estimated}");
    }

    /// The bodies of spends cited by their signatures are hashed, not read:
    /// the statement's input of 32 notes each cited from a spend of the
    /// largest body, 504,517 bytes of which 477,824 of bodies, took 84.1 M
    /// under SP1, and of each cited from a spend of the least, 34,469 bytes
    /// of which 7,776, 70.6 M. Read over, never under; as bytes like
    /// others, 22 times over.
    #[test]
    fn a_spends_body_cited_by_signatures_costs_its_hashing() {
        let read = |bytes: u64, bodies: u64| {
            cycles_with_bodies(COMPACT_HEADER_CYCLES, 15, bytes - 15 * 80, bodies) as f64
        };
        for (bytes, bodies, measured) in [
            (504_517, 477_824, 84_063_832.0),
            (34_469, 7_776, 70_578_132.0),
        ] {
            let estimated = read(bytes, bodies);
            assert!((1.0..1.6).contains(&(estimated / measured)), "{estimated}");
        }
        assert!(read(504_517, 0) > 22.0 * 84_063_832.0);
        // Bodies are at most the bytes they are of.
        assert_eq!(read(34_469, 10_000_000), read(34_469, 34_469 - 15 * 80));
        // An input that does not read counts all its bytes as others'.
        let mut bytes = Vec::new();
        bytes.extend(3u32.to_be_bytes());
        bytes.extend([7; 3]);
        bytes.extend(0u32.to_be_bytes());
        bytes.extend([1; 10]);
        assert_eq!(
            input_cycles(&bytes, COMPACT_FROM),
            cycles(COMPACT_HEADER_CYCLES, 0, bytes.len() as u64)
        );
    }

    /// The largest proof a contract of the hub citing spends by their
    /// signatures commits it to ([`licash::recovery::SIGNED_FROM`]) is a
    /// chained one's, and bounds the most evidence a claim may need: 84.1 M
    /// measured with every spend's body the largest.
    #[test]
    fn a_contract_citing_by_signatures_bounds_its_worst_evidence() {
        use licash::recovery::{BOUND_BASE_FROM, SIGNED_FROM};
        let worst = |graph| worst_cycles(105_120, 64_000, 4_000, graph);
        assert_eq!(worst(SIGNED_FROM), worst(BOUND_BASE_FROM));
        assert!(worst(SIGNED_FROM) > 84_063_832);
        assert_eq!(
            worst(SIGNED_FROM),
            worst_cycles(1, 64_000, 4_000, SIGNED_FROM)
        );
    }

    #[test]
    fn a_chained_contracts_worst_proof_is_not_of_its_age() {
        use licash::recovery::{CHAINED_FROM, LEAN_FROM};
        let publication = 64_000;
        let lean = |headers| worst_cycles(headers, publication, 4_000, LEAN_FROM);
        let chained = |headers| worst_cycles(headers, publication, 4_000, CHAINED_FROM);
        // a half year and two years of signet's blocks cost a chained contract
        // the same, which a lean one's cost grows with
        assert_eq!(chained(26_280), chained(105_120));
        assert!(lean(105_120) > 3 * lean(26_280) / 2);
        assert!(lean(26_280) > chained(26_280));
        // and what it costs is the filing's, with the tail and the openings
        let filing = BYTE_CYCLES * (4_000 + 2 * publication as u64 + 8_192);
        assert_eq!(
            chained(1),
            filing
                + COMPACT_HEADER_CYCLES * TAIL_HEADERS
                + SIGNATURE_CYCLES
                + OPENING_CYCLES
                + RESOLVE_CYCLES
        );
        // a statement's input counts its tail's headers and the same extras
        let mut bytes = Vec::new();
        bytes.extend(3u32.to_be_bytes());
        bytes.extend([7; 3]);
        bytes.extend(2u32.to_be_bytes());
        bytes.extend([0; 160]);
        let other = bytes.len() as u64 - 160;
        assert_eq!(
            input_cycles(&bytes, CHAINED_FROM),
            cycles(COMPACT_HEADER_CYCLES, 2, other) + OPENING_CYCLES + RESOLVE_CYCLES
        );
        // a batch of a day's blocks, on a network of 144 a day
        assert_eq!(
            chain_batch_cycles(144),
            14_000 * 144 + 500_000 + RESOLVE_CYCLES
        );
    }

    #[test]
    fn an_inputs_cycles_count_its_headers() {
        let mut bytes = Vec::new();
        bytes.extend(3u32.to_be_bytes());
        bytes.extend([7; 3]);
        bytes.extend(2u32.to_be_bytes());
        bytes.extend([0; 160]);
        bytes.extend([1; 10]);
        let other = bytes.len() as u64 - 160;
        assert_eq!(input_cycles(&bytes, 8), cycles(HEADER_CYCLES, 2, other));
        assert_eq!(
            input_cycles(&bytes, COMPACT_FROM),
            cycles(COMPACT_HEADER_CYCLES, 2, other)
        );
        assert_eq!(input_cycles(&[], 8), 0);
    }

    fn ready(dir: &Path, speed: Speed) -> Prover {
        Prover::ready_at(dir, speed)
    }

    /// A proof of 1 M cycles takes 1,300 s with the margin; one of 2 M,
    /// 2,600. From tip 100, a deadline of 110 leaves 6,600 s.
    #[test]
    fn admission_keeps_the_proofs_committed_to_and_prefers_larger_stakes() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        // Not before a poll saw it.
        assert_eq!(
            p.admit(
                &[1; 32],
                &[0; 32],
                Suite::Bn254,
                10,
                2_000_000,
                110,
                100,
                100
            ),
            Admission::Wait
        );
        p.polled();
        assert_eq!(
            p.admit(
                &[1; 32],
                &[0; 32],
                Suite::Bn254,
                10,
                2_000_000,
                110,
                100,
                100
            ),
            Admission::Admit
        );
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            2_000_000,
            true,
            false,
            100,
        );
        // Two more claims, one of a larger stake: room for one of them.
        let _ = p.admit(
            &[2; 32],
            &[0; 32],
            Suite::Bn254,
            5,
            2_000_000,
            110,
            100,
            100,
        );
        let _ = p.admit(
            &[3; 32],
            &[0; 32],
            Suite::Bn254,
            50,
            2_000_000,
            110,
            100,
            100,
        );
        p.polled();
        let small = p.admit(
            &[2; 32],
            &[0; 32],
            Suite::Bn254,
            5,
            2_000_000,
            110,
            100,
            100,
        );
        assert!(
            matches!(&small, Admission::Withhold(w) if w.contains("larger stake")),
            "{small:?}"
        );
        assert_eq!(
            p.admit(
                &[3; 32],
                &[0; 32],
                Suite::Bn254,
                50,
                2_000_000,
                110,
                100,
                100
            ),
            Admission::Admit
        );
        p.commit(
            &[3; 32],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            2_000_000,
            false,
            false,
            100,
        );
        // Seen later, it would not be in time now.
        let late = p.admit(
            &[2; 32],
            &[0; 32],
            Suite::Bn254,
            5,
            2_000_000,
            111,
            101,
            100,
        );
        assert!(
            matches!(&late, Admission::Withhold(w) if w.contains("in time")),
            "{late:?}"
        );
        // A proof made frees its room.
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            2_000_000,
            true,
            true,
            100,
        );
        assert_eq!(
            p.admit(
                &[2; 32],
                &[0; 32],
                Suite::Bn254,
                5,
                2_000_000,
                111,
                101,
                100
            ),
            Admission::Admit
        );
    }

    /// The prover above, whose operator counts on machines that make each
    /// proof in half the time: it responds to three claims where alone it
    /// would to two, and its operator is told, once, that one of the proofs
    /// it committed to is in time only with them.
    #[test]
    fn a_scaled_prover_responds_for_the_machines_its_operator_counts_on() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        assert_eq!(
            p.room((Suite::Bn254, 2_000_000), &[], 11),
            Ok((2_600.0, 6_600.0))
        );
        p.scale(0.5);
        // Set once.
        p.scale(4.0);
        assert_eq!(
            p.room((Suite::Bn254, 2_000_000), &[], 11),
            Ok((1_300.0, 6_600.0))
        );
        let claims = [[1; 32], [2; 32], [3; 32]];
        for id in &claims {
            let _ = p.admit(id, &[0; 32], Suite::Bn254, 10, 2_000_000, 110, 100, 100);
        }
        p.polled();
        for id in &claims {
            assert_eq!(
                p.admit(id, &[0; 32], Suite::Bn254, 10, 2_000_000, 110, 100, 100),
                Admission::Admit
            );
        }
        // Two of them alone need none of those machines.
        for id in &claims[..2] {
            assert!(p.commit(
                id,
                [0; 32],
                Suite::Bn254,
                110,
                100,
                2_000_000,
                true,
                false,
                100
            ));
        }
        p.polled();
        assert!(told.lock().unwrap().is_empty());
        assert!(p.commit(
            &claims[2],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            2_000_000,
            true,
            false,
            100
        ));
        p.polled();
        p.polled();
        {
            let told = told.lock().unwrap();
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].starts_with("1 of the 3 proofs"), "{}", told[0]);
            assert!(
                told[0].contains("--contracts-proof-scale 0.5"),
                "{}",
                told[0]
            );
            assert!(told[0].contains("due by block 110"), "{}", told[0]);
        }
        // Told again once it needs them anew.
        p.commit(
            &claims[0],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            2_000_000,
            true,
            true,
            100,
        );
        p.polled();
        assert_eq!(told.lock().unwrap().len(), 1);
        p.commit(
            &[4; 32],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            2_000_000,
            true,
            false,
            100,
        );
        p.polled();
        assert_eq!(told.lock().unwrap().len(), 2);
        // More than even those machines make is withheld as ever.
        for id in [[5; 32], [6; 32], [7; 32]] {
            let _ = p.admit(&id, &[0; 32], Suite::Bn254, 10, 2_000_000, 110, 100, 100);
        }
        p.polled();
        let admitted = [[5; 32], [6; 32], [7; 32]]
            .iter()
            .filter(|id| {
                p.admit(id, &[0; 32], Suite::Bn254, 10, 2_000_000, 110, 100, 100)
                    == Admission::Admit
            })
            .count();
        assert_eq!(admitted, 2);
    }

    /// Many holders close at once, all claiming more than they are owed:
    /// the hub responds to the claims of the largest stakes its prover can
    /// prove in time, whatever order it found them in, and proves those
    /// earliest deadline first. (Claims owed in full never get here: the
    /// hub lets them pay without a proof.)
    #[test]
    fn a_mass_exit_proves_the_largest_stakes_in_time_earliest_deadline_first() {
        let dir = tempfile::tempdir().unwrap();
        // 2 M cycles: 2,600 s with the margin.
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        // Claim i saves 10 i sat; its deadlines are spread over 110 to
        // 117, from tip 100: 10,800 s at most, four proofs.
        let deadline = |i: u8| 110 + u32::from(i) * 3 % 8;
        let found = [3u8, 7, 1, 8, 5, 2, 6, 4];
        let admit = |i: u8| {
            let stake = 10 * u64::from(i);
            p.admit(
                &[i; 32],
                &[0; 32],
                Suite::Bn254,
                stake,
                2_000_000,
                deadline(i),
                100,
                100,
            )
        };
        for i in found {
            assert_eq!(admit(i), Admission::Wait);
        }
        p.polled();
        let mut answered = Vec::new();
        for i in found {
            match admit(i) {
                Admission::Admit => {
                    p.commit(
                        &[i; 32],
                        [0; 32],
                        Suite::Bn254,
                        deadline(i),
                        100,
                        2_000_000,
                        true,
                        false,
                        100,
                    );
                    answered.push(i);
                }
                Admission::Withhold(why) => assert!(
                    why.contains("larger stake") || why.contains("in time"),
                    "{i}: {why}"
                ),
                Admission::Wait => panic!("{i} seen a poll before"),
            }
        }
        answered.sort();
        assert_eq!(answered, [5, 6, 7, 8]);
        // Proved earliest deadline first: 110, 112, 115, 117.
        let mut proved = Vec::new();
        loop {
            let next = p.0.next(&p.0.state());
            let Some((id, _)) = next else { break };
            proved.push(id[0]);
            p.commit(
                &id,
                [0; 32],
                Suite::Bn254,
                deadline(id[0]),
                100,
                2_000_000,
                true,
                true,
                100,
            );
        }
        assert_eq!(proved, [8, 6, 7, 5]);
    }

    /// A proof running holds its prover until it is made, as it is never
    /// set aside for another: a claim is responded to only if its proof is
    /// in time made after it. 1 M cycles take 1,300 s; from tip 100, a
    /// block every 600 s.
    #[test]
    fn a_claim_is_admitted_only_if_its_proof_is_in_time_after_the_one_running() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        // 5,200 s, due by 12,600 s: just started.
        assert!(p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            120,
            100,
            4_000_000,
            true,
            false,
            100
        ));
        p.0.state().running.insert([1; 32], (Instant::now(), LOCAL));
        let admit = |id: u8, deadline| {
            p.admit(
                &[id; 32],
                &[0; 32],
                Suite::Bn254,
                10,
                2_000_000,
                deadline,
                100,
                100,
            )
        };
        assert_eq!(admit(2, 107), Admission::Wait);
        p.polled();
        // 2,600 s, due by 4,800 s: in time made first, not from 5,200 s.
        let sooner = admit(2, 107);
        assert!(
            matches!(&sooner, Admission::Withhold(w) if w.contains("in time")),
            "{sooner:?}"
        );
        // Due by 8,400 s: in time after it, at 7,800 s.
        assert_eq!(admit(3, 113), Admission::Wait);
        p.polled();
        assert_eq!(admit(3, 113), Admission::Admit);
    }

    /// Of two proofs committed to, the one running is in time by what it
    /// has left, and the other by what it takes after it, though due
    /// sooner: as a hub finds them that responded to both before it
    /// planned so.
    #[test]
    fn a_proof_due_sooner_than_the_one_running_is_planned_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        // 5,200 s, due by 6,000 s, running; 2,600 s, due by 4,800 s.
        let running = || {
            p.commit(
                &[1; 32],
                [0; 32],
                Suite::Bn254,
                109,
                100,
                4_000_000,
                true,
                false,
                100,
            )
        };
        let sooner = || {
            p.commit(
                &[2; 32],
                [0; 32],
                Suite::Bn254,
                107,
                100,
                2_000_000,
                true,
                false,
                100,
            )
        };
        assert!(running());
        p.0.state().running.insert([1; 32], (Instant::now(), LOCAL));
        // The one running ends by 5,200 s, the other by 7,800 s.
        assert_eq!((sooner(), running()), (false, true));
        // The one running made, the other is in time again.
        p.0.state().running.remove(&[1; 32]);
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            109,
            100,
            4_000_000,
            true,
            true,
            100,
        );
        assert!(sooner());
    }

    /// A proof that the one running makes late is tried still once the
    /// prover is free, and holds it in its turn: a claim whose proof is in
    /// time only if that one takes no time is not responded to.
    #[test]
    fn a_claim_is_not_admitted_on_the_time_of_a_proof_made_late_and_tried_still() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        // 2,600 s, due by 12,600 s: just started.
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            120,
            100,
            2_000_000,
            true,
            false,
            100,
        );
        p.0.state().running.insert([1; 32], (Instant::now(), LOCAL));
        // 5,200 s, due by 5,400 s: late after it, at 7,800 s.
        assert!(!p.commit(
            &[2; 32],
            [0; 32],
            Suite::Bn254,
            108,
            100,
            4_000_000,
            true,
            false,
            100
        ));
        // 2,600 s from block 105 (3,000 s), due by 6,000 s: in time at 5,600
        // s were the late one not made, not after it.
        let admit = || {
            p.admit(
                &[3; 32],
                &[0; 32],
                Suite::Bn254,
                10,
                2_000_000,
                109,
                105,
                100,
            )
        };
        assert_eq!(admit(), Admission::Wait);
        p.polled();
        let after = admit();
        assert!(
            matches!(&after, Admission::Withhold(w) if w.contains("in time")),
            "{after:?}"
        );
        // The first made, four blocks on: the claim's proof can't start
        // yet, and the prover tries the late one.
        p.0.state().running.remove(&[1; 32]);
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            120,
            100,
            2_000_000,
            true,
            true,
            104,
        );
        p.commit(
            &[3; 32],
            [0; 32],
            Suite::Bn254,
            109,
            105,
            2_000_000,
            false,
            false,
            104,
        );
        assert!(!p.commit(
            &[2; 32],
            [0; 32],
            Suite::Bn254,
            108,
            100,
            4_000_000,
            true,
            false,
            104
        ));
        let next = p.0.next(&p.0.state()).map(|(id, _)| id);
        assert_eq!(next, Some([2; 32]));
    }

    /// A prover scaled, proving one proof: its operator is told of the
    /// proof in time after it only at the speed it is scaled to, not of
    /// the one running, in time at either.
    #[test]
    fn a_scaled_prover_is_told_of_the_proof_late_after_the_one_running() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        p.scale(0.5);
        // 2,600 s as scaled, 5,200 s as benchmarked, due by 6,000 s.
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            109,
            100,
            4_000_000,
            true,
            false,
            100,
        );
        p.0.state().running.insert([1; 32], (Instant::now(), LOCAL));
        // 1,300 s or 2,600 s after it, due by 4,800 s.
        assert!(p.commit(
            &[2; 32],
            [0; 32],
            Suite::Bn254,
            107,
            100,
            2_000_000,
            true,
            false,
            100
        ));
        p.polled();
        let told = told.lock().unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].starts_with("1 of the 2 proofs"), "{}", told[0]);
        assert!(told[0].contains("due by block 107"), "{}", told[0]);
    }

    /// A prover scaled as slower than its benchmark counts on no machine
    /// beside its own: its operator is not told of a proof as in time only
    /// by its being faster, when the plan as scaled makes it in time by
    /// leaving out one that the benchmark alone makes first.
    #[test]
    fn a_prover_scaled_as_slower_is_not_told_its_proofs_count_on_a_faster_one() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 1_000.0,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        p.scale(2.0);
        // 2,600 s as scaled, 1,300 s as benchmarked: just started.
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            130,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        p.0.state().running.insert([1; 32], (Instant::now(), LOCAL));
        // 7,800 s or 3,900 s, due by 5,400 s: late after it as scaled, at
        // 10,400 s, in time as benchmarked, at 5,200 s.
        assert!(!p.commit(
            &[2; 32],
            [0; 32],
            Suite::Bn254,
            108,
            100,
            3_000_000,
            true,
            false,
            100
        ));
        // 2,600 s or 1,300 s, due by 6,000 s: in time as scaled, at 5,200 s
        // with the one before left out, late as benchmarked, at 6,500 s
        // after it.
        assert!(p.commit(
            &[3; 32],
            [0; 32],
            Suite::Bn254,
            109,
            100,
            1_000_000,
            true,
            false,
            100
        ));
        p.polled();
        let told = told.lock().unwrap();
        assert!(told.is_empty(), "{told:?}");
    }

    #[test]
    fn the_exits_defendable_are_the_smallest_proofs_a_window_holds() {
        let dir = tempfile::tempdir().unwrap();
        // About 1,000 s with the margin.
        let segment = 1_000.0 / MARGIN / 335.0;
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: cycles(HEADER_CYCLES, 15, 33_600).div_ceil(335),
            segment,
            tail: 0.0,
        };
        let p = ready(dir.path(), speed);
        // Signet's 39 blocks: 23,400 s.
        assert_eq!(p.defendable(39), Some(23));
        p.0.state().readiness = Some(Readiness::NotReady("no GPU".into()));
        assert_eq!(p.defendable(39), None);
    }

    #[test]
    fn a_prover_not_ready_admits_nothing_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(
            dir.path(),
            Speed {
                device: "cpu".into(),
                segment_cycles: 1,
                segment: 1.0,
                tail: 1.0,
            },
        );
        p.0.state().readiness = Some(Readiness::NotReady("no GPU".into()));
        p.polled();
        let e = p.admit(&[1; 32], &[0; 32], Suite::Bn254, 1, 1, 110, 100, 100);
        assert!(
            matches!(&e, Admission::Withhold(w) if w.contains("no GPU")),
            "{e:?}"
        );
    }

    #[test]
    fn contracts_no_longer_seen_are_forgotten_and_their_proof_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 1,
            segment: 1.0,
            tail: 1.0,
        };
        let p = ready(dir.path(), speed);
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            1,
            true,
            false,
            100,
        );
        p.0.state().running.insert([1; 32], (Instant::now(), LOCAL));
        for _ in 0..FORGET_POLLS {
            p.polled();
        }
        assert!(!p.0.stops(&[1; 32], LOCAL));
        p.polled();
        assert!(p.0.state().jobs.is_empty());
        assert!(p.0.stops(&[1; 32], LOCAL));
    }

    #[test]
    fn an_input_is_frozen_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(
            dir.path(),
            Speed {
                device: "cpu".into(),
                segment_cycles: 1,
                segment: 1.0,
                tail: 1.0,
            },
        );
        assert_eq!(p.frozen(&[1; 32]).unwrap(), None);
        assert_eq!(p.freeze(&[1; 32], b"first", None).unwrap(), b"first");
        assert_eq!(p.freeze(&[1; 32], b"later", None).unwrap(), b"first");
        assert_eq!(p.frozen(&[1; 32]).unwrap().as_deref(), Some(&b"first"[..]));
    }

    /// A frozen input that can't be read (here a link to itself) is no
    /// input unfrozen: an error, and left as it is.
    #[cfg(unix)]
    #[test]
    fn an_unreadable_frozen_input_is_an_error_and_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(
            dir.path(),
            Speed {
                device: "cpu".into(),
                segment_cycles: 1,
                segment: 1.0,
                tail: 1.0,
            },
        );
        let work = p.dir(&[1; 32]);
        std::fs::create_dir_all(&work).unwrap();
        let input = work.join("input.bin");
        std::os::unix::fs::symlink(&input, &input).unwrap();
        let receipt = dir.path().join("receipt");
        std::fs::write(&receipt, b"receipt").unwrap();
        let read = p.frozen(&[1; 32]).unwrap_err();
        assert!(format!("{read:#}").contains("input.bin"), "{read:#}");
        assert!(p.freeze(&[1; 32], b"new", Some(&receipt)).is_err());
        assert_eq!(std::fs::read_link(&input).unwrap(), input);
        let left: Vec<_> = std::fs::read_dir(&work).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn a_proof_of_another_program_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(
            dir.path(),
            Speed {
                device: "cpu".into(),
                segment_cycles: 1,
                segment: 1.0,
                tail: 1.0,
            },
        );
        let d = p.dir(&[1; 32]);
        std::fs::create_dir_all(&d).unwrap();
        let json = |image: &str| format!(r#"{{"image_id":"{image}","seal":"0102"}}"#);
        std::fs::write(d.join("proof.json"), json(&hex::encode([0; 32]))).unwrap();
        assert_eq!(p.proof(&[1; 32], &[0; 32]).unwrap(), Some(vec![1, 2]));
        assert_eq!(p.proof(&[1; 32], &[9; 32]).unwrap(), None);
        assert!(d.join("proof.rejected").exists() && !d.join("proof.json").exists());
    }

    /// A prover of `script`'s, in `dir`, for program [7; 32].
    pub(in crate::hub) fn fake(dir: &Path, script: &str) -> Prover {
        fake_with(dir, script, None)
    }

    /// [`fake`], with a header chain it proves the batches of, by the chain
    /// program [9; 32].
    pub(in crate::hub) fn fake_with(
        dir: &Path,
        script: &str,
        chain: Option<Arc<HubChain>>,
    ) -> Prover {
        start_fake(dir, stand_in(dir, "prover.sh", script), None, chain)
    }

    /// A stand-in prover `name` in `dir`, of `script`'s: its path.
    fn stand_in(dir: &Path, name: &str, script: &str) -> String {
        let path = dir.join(name);
        // Written by another process: a fork by another test meanwhile
        // would keep this one's handle open for writing, and the script
        // not run ("Text file busy").
        let mut writer = Command::new("sh")
            .arg("-c")
            .arg(r#"cat > "$0" && chmod 755 "$0""#)
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let body = format!("#!/bin/sh\nset -e\n{script}");
        std::io::Write::write_all(&mut writer.stdin.take().unwrap(), body.as_bytes()).unwrap();
        assert!(writer.wait().unwrap().success());
        path.display().to_string()
    }

    fn start_fake(
        dir: &Path,
        command: String,
        bls_command: Option<String>,
        chain: Option<Arc<HubChain>>,
    ) -> Prover {
        Prover::start_with(
            dir,
            command,
            bls_command,
            [7; 32],
            &[],
            600.0,
            chain.map(|chain| (chain, [9; 32])),
        )
    }

    pub(in crate::hub) fn until(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn readiness(p: &Prover) -> Option<Readiness> {
        p.0.state().readiness.clone()
    }

    /// A contract's Base is read by the program it names, `hp-reads <base>
    /// <program>`, its bytes kept only as long: refused with the prover's
    /// reason if the program doesn't read it.
    #[tokio::test]
    async fn a_base_its_program_does_not_read_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let base = licash_contract::opening::testing::base(&[3; 32]);
        let program = hex::encode(base.parts().recipe.program);
        let script = format!(
            r#"echo "$@" >> "$(dirname "$0")/calls"
case "$1" in
hp-reads) cmp -s "$2" "$(dirname "$0")/expected" && [ "$3" = {program} ] && exit 0
  echo 'thread panicked: the statement'"'"'s input' >&2
  echo 'Error: it does not read the input this build'"'"'s library makes' >&2; exit 1 ;;
esac
"#
        );
        std::fs::write(dir.path().join("expected"), base.to_bytes()).unwrap();
        let p = fake(dir.path(), &script);
        p.reads(&base).await.unwrap();
        // Another Base, or the same of another program: not read.
        let mut parts = base.parts().clone();
        parts.nonce = [9; 32];
        let other = licash::base::Base::new(parts).unwrap();
        let e = p.reads(&other).await.unwrap_err().to_string();
        assert_eq!(
            e,
            "Error: it does not read the input this build's library makes"
        );
        let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
        let reads: Vec<_> = calls
            .lines()
            .filter(|l| l.starts_with("hp-reads"))
            .collect();
        assert_eq!(reads.len(), 2, "{calls}");
        assert!(reads.iter().all(|l| l.ends_with(&program)), "{calls}");
        let kept = std::fs::read_dir(p.0.dir.clone()).unwrap();
        assert!(
            kept.flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with("reads-")),
            "a Base left behind"
        );
    }

    /// Probed, benchmarked once, then each proof committed to made once its
    /// input is frozen, by `hp-prove <input> <dir> <program>`.
    #[test]
    fn a_ready_prover_is_benchmarked_once_and_makes_the_proofs_committed_to() {
        let dir = tempfile::tempdir().unwrap();
        let id = hex::encode([7u8; 32]);
        let script = format!(
            r#"echo "$@" >> "$(dirname "$0")/calls"
case "$1" in
probe) echo '{{"device":"cuda","programs":["{id}"],"problems":[]}}' ;;
bench) echo '{{"device":"cuda","segment_cycles":1000000,"segment":1.0,"tail":60.0}}' > "$2" ;;
hp-prove) echo "{{\"image_id\":\"$4\",\"seal\":\"0a0b\"}}" > "$3/proof.json" ;;
esac
"#
        );
        let p = fake(dir.path(), &script);
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        let Some(Readiness::Ready(speed)) = readiness(&p) else {
            unreachable!()
        };
        assert_eq!(
            (speed.device.as_str(), speed.segment_cycles),
            ("cuda", 1_000_000)
        );
        // Committed to, not frozen: not proved.
        assert!(p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000,
            false,
            false,
            100
        ));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(p.proof(&[1; 32], &[7; 32]).unwrap(), None);
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000,
            true,
            false,
            100,
        );
        until("proved", || p.dir(&[1; 32]).join("proof.json").exists());
        until("its seal", || {
            p.proof(&[1; 32], &[7; 32]).unwrap() == Some(vec![10, 11])
        });
        let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
        let input = p.dir(&[1; 32]).join("input.bin");
        let lines: Vec<_> = calls.lines().collect();
        assert_eq!(lines[0], format!("probe {id}"));
        assert!(
            lines[1].starts_with("bench ") && lines[1].ends_with(&id),
            "{calls}"
        );
        assert_eq!(
            lines[2],
            format!(
                "hp-prove {} {} {id}",
                input.display(),
                p.dir(&[1; 32]).display()
            )
        );
        // Measured on this device before: not benchmarked again.
        drop(p);
        std::fs::remove_file(dir.path().join("calls")).unwrap();
        let p = fake(dir.path(), &script);
        until("ready again", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
        assert_eq!(calls, format!("probe {id}\n"));
    }

    /// A proof running is not set aside for one due sooner, committed to
    /// meanwhile: that one starts once the first is made.
    #[test]
    fn a_proof_running_is_not_set_aside_for_one_due_sooner() {
        let dir = tempfile::tempdir().unwrap();
        let id = hex::encode([7u8; 32]);
        // A proof is made once its directory holds no `hold`.
        let script = format!(
            r#"echo "$1 $3" >> "$(dirname "$0")/calls"
case "$1" in
probe) echo '{{"device":"cuda","programs":["{id}"],"problems":[]}}' ;;
bench) echo '{{"device":"cuda","segment_cycles":1000000,"segment":1000.0,"tail":0.0}}' > "$2" ;;
hp-prove)
    while [ -e "$3/hold" ]; do sleep 0.1; done
    echo "{{\"image_id\":\"$4\",\"seal\":\"0a0b\"}}" > "$3/proof.json" ;;
esac
"#
        );
        let p = fake(dir.path(), &script);
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        let proving = || {
            let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
            let proofs = calls.lines().filter_map(|l| l.strip_prefix("hp-prove "));
            proofs.map(str::to_owned).collect::<Vec<_>>()
        };
        let (first, sooner) = (p.dir(&[1; 32]), p.dir(&[2; 32]));
        // 5,200 s as planned, due by 12,600 s.
        p.freeze(&[1; 32], b"input", None).unwrap();
        std::fs::write(first.join("hold"), b"").unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            120,
            100,
            4_000_000,
            true,
            false,
            100,
        );
        until("the first proving", || {
            proving() == [first.display().to_string()]
        });
        // 2,600 s, due by 4,800 s: in time only if made now.
        p.freeze(&[2; 32], b"input", None).unwrap();
        p.commit(
            &[2; 32],
            [7; 32],
            Suite::Bn254,
            107,
            100,
            2_000_000,
            true,
            false,
            100,
        );
        // Longer than the prover takes to look at what to stop.
        std::thread::sleep(Duration::from_millis(2_500));
        assert_eq!(proving(), [first.display().to_string()]);
        let running: Vec<_> = p.0.state().running.keys().copied().collect();
        assert_eq!(running, [[1; 32]]);
        assert!(!first.join("proof.json").exists());
        std::fs::remove_file(first.join("hold")).unwrap();
        until("the other proved after", || {
            sooner.join("proof.json").exists()
        });
        assert_eq!(
            proving(),
            [first.display().to_string(), sooner.display().to_string()]
        );
    }

    /// A hub's header chain of 20 blocks the node has, a dispute asking
    /// for the first 8 of them proven.
    pub(in crate::hub) async fn chained(dir: &Path, batch: Option<u32>) -> Arc<HubChain> {
        use super::super::chain::fixtures::{genesis, Node};
        let (chain, _) = HubChain::open(
            &crate::testing::hub_data(dir),
            [9; 32],
            licash::spend::ChainProfile::Core30DefaultRegtest,
        )
        .unwrap();
        let chain = match batch {
            Some(blocks) => chain.with_batch(blocks),
            None => chain,
        };
        chain.begin(&genesis()).unwrap();
        chain.follow(&Node::new(20), 20).await.unwrap();
        Arc::new(chain)
    }

    const CHAIN_SCRIPT: &str = r#"echo "$@" >> "$(dirname "$0")/calls"
case "$1" in
probe) echo '{"device":"cuda","programs":["0707070707070707070707070707070707070707070707070707070707070707","0909090909090909090909090909090909090909090909090909090909090909"],"problems":[]}' ;;
bench) echo '{"device":"cuda","segment_cycles":1000000,"segment":1.0,"tail":60.0}' > "$2" ;;
chain-prove)
    [ -e "$(dirname "$0")/slow" ] && sleep 60
    echo receipt > "$3/receipt" ;;
hp-prove) echo "{\"image_id\":\"$4\",\"seal\":\"0a0b\"}" > "$3/proof.json" ;;
esac
"#;

    /// With no dispute to prove, the prover proves the header chain's batches
    /// the hub's chain makes due, each resuming the receipt before it.
    #[tokio::test]
    async fn a_prover_proves_the_header_chains_batches_when_no_dispute_is_to_be_proven() {
        let dir = tempfile::tempdir().unwrap();
        let chain = chained(dir.path(), None).await;
        let p = fake_with(dir.path(), CHAIN_SCRIPT, Some(chain.clone()));
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        // nothing is due until a dispute needs a receipt
        std::thread::sleep(Duration::from_millis(300));
        assert!(chain.receipt_through(1).is_none());
        chain.demand(8);
        p.0.wake.notify_all();
        until("the first batch", || chain.receipt_through(8).is_some());
        chain.demand(15);
        p.0.wake.notify_all();
        until("the second batch", || chain.receipt_through(15).is_some());
        let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
        let program = hex::encode([9u8; 32]);
        let batches: Vec<_> = calls
            .lines()
            .filter(|l| l.starts_with("chain-prove"))
            .collect();
        assert_eq!(batches.len(), 2, "{calls}");
        assert!(batches[0].ends_with(&program), "{calls}");
        assert!(!batches[0].contains("--assume"), "{calls}");
        // the first receipt's file: 9 blocks, of the chain through block 8
        let first = dir
            .path()
            .join("header-chain")
            .join(hex::encode([9u8; 32]))
            .join("receipt-9");
        let kept = chain.receipt_through(15).unwrap();
        assert_eq!(tip_of(&kept), 15);
        assert!(
            batches[1].ends_with(&format!("--assume {}", first.display())),
            "{calls}"
        );
        // the program it needs is among those it requires installed
        assert!(p.0.chain_program == Some([9; 32]));
    }

    fn tip_of(r: &super::super::chain::Receipt) -> u32 {
        r.journal.tip_height()
    }

    /// A dispute's proof can run: a batch nobody waits for (a day of blocks
    /// since the last receipt) is stopped, and proven again after it, from the
    /// segments it kept.
    #[tokio::test]
    async fn a_dispute_stops_a_batch_nobody_waits_for_which_is_proven_after() {
        let dir = tempfile::tempdir().unwrap();
        // a day is 5 blocks here, and 20 are behind
        let chain = chained(dir.path(), Some(5)).await;
        std::fs::write(dir.path().join("slow"), b"").unwrap();
        let p = fake_with(dir.path(), CHAIN_SCRIPT, Some(chain.clone()));
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        let calls = || std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
        until("the batch under way", || calls().contains("chain-prove"));
        assert!(chain.receipt_through(1).is_none());
        // a dispute whose input is frozen: it runs first
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000,
            true,
            false,
            100,
        );
        until("the dispute proved", || {
            p.dir(&[1; 32]).join("proof.json").exists()
        });
        assert!(chain.receipt_through(1).is_none(), "{}", calls());
        // no longer slow: the batch is made again, and done
        std::fs::remove_file(dir.path().join("slow")).unwrap();
        p.0.wake.notify_all();
        until("the batch proven", || chain.receipt_through(1).is_some());
        let proving: Vec<_> = calls()
            .lines()
            .filter(|l| l.starts_with("chain-prove"))
            .map(str::to_owned)
            .collect();
        assert!(proving.len() >= 2, "stopped and made again: {proving:?}");
    }

    /// A batch a dispute waits for is proven before another dispute's proof
    /// runs: that dispute can't start without it, and would wait for the
    /// others' as well.
    #[tokio::test]
    async fn a_batch_a_dispute_waits_for_is_not_stopped_for_another() {
        let dir = tempfile::tempdir().unwrap();
        let chain = chained(dir.path(), None).await;
        std::fs::write(dir.path().join("slow"), b"").unwrap();
        // slow for a moment, not for good
        let script = CHAIN_SCRIPT.replace("sleep 60", "sleep 2");
        let p = fake_with(dir.path(), &script, Some(chain.clone()));
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        chain.demand(8);
        p.0.wake.notify_all();
        let calls = || std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
        until("the batch under way", || calls().contains("chain-prove"));
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000,
            true,
            false,
            100,
        );
        until("the dispute proved", || {
            p.dir(&[1; 32]).join("proof.json").exists()
        });
        assert!(chain.receipt_through(8).is_some(), "the batch came first");
        let proving = calls()
            .lines()
            .filter(|l| l.starts_with("chain-prove"))
            .count();
        assert_eq!(proving, 1, "never stopped: {}", calls());
    }

    /// More of the header chain asked for while a batch is proven: the next
    /// batch is proven once it is done, not after a wait for a wake that
    /// came before.
    #[tokio::test]
    async fn more_of_the_header_chain_asked_for_during_a_batch_is_proven_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let chain = chained(dir.path(), None).await;
        std::fs::write(dir.path().join("slow"), b"").unwrap();
        let script = CHAIN_SCRIPT.replace("sleep 60", "sleep 2");
        let p = fake_with(dir.path(), &script, Some(chain.clone()));
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        chain.demand(8);
        p.0.wake.notify_all();
        let calls = || std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
        until("the batch under way", || calls().contains("chain-prove"));
        chain.demand(15);
        p.0.wake.notify_all();
        // Within `until`'s 20 s, well before a RETRY's wait would end.
        until("the second batch", || chain.receipt_through(15).is_some());
    }

    /// The hub's own prover not ready (no GPU), as on a hub that proves
    /// only on machines it rents; the receipts they make verify.
    const UNREADY_SCRIPT: &str = r#"case "$1" in
probe) echo '{"device":"cpu","programs":[],"problems":["no GPU"]}' ;;
chain-verify) exit 0 ;;
esac
"#;

    /// A machine's prover, making batches and statements at once.
    const MACHINE_SCRIPT: &str = r#"case $1 in
chain-prove) echo receipt > receipt ;;
hp-prove) echo "{\"image_id\":\"$4\",\"seal\":\"0a0b\"}" > proof.json ;;
esac"#;

    /// A prover on `chain` that proves only on machines rented, `machines`
    /// at most, planned by a GPU's benchmark.
    fn renting_only(dir: &Path, chain: Option<Arc<HubChain>>, machines: usize) -> Prover {
        let p = fake_with(dir, UNREADY_SCRIPT, chain);
        let pool = Pool {
            machines,
            lead: 600.0,
            speed: Some(Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 100.0,
                tail: 0.0,
            }),
            why: String::new(),
        };
        p.rent_with(pool, Arc::new(|_| {})).unwrap();
        until("probed", || readiness(&p).is_some());
        p
    }

    /// A machine rented, of `script`'s prover, up: its slot.
    fn machine_up(p: &Prover, dir: &Path, name: &str, script: &str) -> u64 {
        let slot = p.renting(Instant::now());
        let machine = dir.join(name);
        std::fs::create_dir_all(&machine).unwrap();
        assert!(p.up(slot, remote::test_machine(&machine, script)));
        slot
    }

    /// Whether the prover's state is free to lock within `within`: never
    /// while a thread holds it for good, as every caller of the prover
    /// (the hub's responder, its renting, its requests) then waits.
    pub(in crate::hub) fn lockable(p: &Prover, within: Duration) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        let inner = p.0.clone();
        std::thread::spawn(move || {
            drop(inner.state());
            let _ = tx.send(());
        });
        rx.recv_timeout(within).is_ok()
    }

    /// A machine rented proves a dispute's batch of the header chain, then
    /// its statement, and has nothing more to prove: it waits, leaving the
    /// prover to the hub. (It held the prover's state for good, spinning,
    /// and the hub answered nothing until restarted.)
    #[tokio::test]
    async fn a_machine_rented_done_with_a_dispute_leaves_the_prover_free() {
        let dir = tempfile::tempdir().unwrap();
        let chain = chained(dir.path(), None).await;
        let p = renting_only(dir.path(), Some(chain.clone()), 1);
        chain.demand(8);
        let slot = machine_up(&p, dir.path(), "machine", MACHINE_SCRIPT);
        until("the batch proven there", || {
            chain.receipt_through(8).is_some()
        });
        assert!(lockable(&p, Duration::from_secs(3)), "held after the batch");
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        until("the statement proven there", || {
            p.proof(&[1; 32], &[7; 32]).unwrap() == Some(vec![10, 11])
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            lockable(&p, Duration::from_secs(3)),
            "held after the statement"
        );
        assert!(p.defendable(6).is_some());
        p.release(slot);
    }

    /// A machine rented up with nothing to prove, on a hub keeping a header
    /// chain no dispute asked anything of: it waits.
    #[tokio::test]
    async fn a_machine_rented_with_nothing_to_prove_leaves_the_prover_free() {
        let dir = tempfile::tempdir().unwrap();
        let chain = chained(dir.path(), None).await;
        let p = renting_only(dir.path(), Some(chain), 1);
        let slot = machine_up(&p, dir.path(), "machine", MACHINE_SCRIPT);
        std::thread::sleep(Duration::from_millis(300));
        assert!(lockable(&p, Duration::from_secs(3)));
        p.release(slot);
    }

    /// Two machines rented and waiting, a dispute asks for more of the
    /// header chain: one proves the batch, the other waits meanwhile, the
    /// batch not its to prove.
    #[tokio::test]
    async fn a_batch_on_one_machine_rented_leaves_the_prover_free_on_another() {
        let dir = tempfile::tempdir().unwrap();
        let chain = chained(dir.path(), None).await;
        let p = renting_only(dir.path(), Some(chain.clone()), 2);
        chain.demand(8);
        let slow = dir.path().join("slow");
        let script = format!(
            "case $1 in\nchain-prove) [ -e {} ] && sleep 2; echo receipt > receipt ;;\nesac",
            slow.display()
        );
        let slots = [
            machine_up(&p, dir.path(), "one", &script),
            machine_up(&p, dir.path(), "two", &script),
        ];
        until("the first batch", || chain.receipt_through(8).is_some());
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            lockable(&p, Duration::from_secs(3)),
            "held with both waiting"
        );
        std::fs::write(&slow, b"").unwrap();
        chain.demand(15);
        p.0.wake.notify_all();
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            lockable(&p, Duration::from_secs(1)),
            "held during the batch"
        );
        until("the second batch", || chain.receipt_through(15).is_some());
        assert!(lockable(&p, Duration::from_secs(3)), "held after it");
        for slot in slots {
            p.release(slot);
        }
    }

    /// A program contracts opened under before, not installed: the prover
    /// is ready, and withholds only the claims of its contracts.
    #[test]
    fn a_prover_withholds_only_the_claims_of_programs_it_lacks() {
        let probe = |ids: &[[u8; 32]]| serde_json::json!({ "programs": ids.iter().map(hex::encode).collect::<Vec<_>>() });
        let before = [[8; 32], [9; 32]];
        assert!(uninstalled(&probe(&[[7; 32], [8; 32], [9; 32]]), &before).is_empty());
        assert_eq!(uninstalled(&probe(&[[7; 32], [9; 32]]), &before), [[8; 32]]);
        assert_eq!(uninstalled(&serde_json::json!({}), &before), before);
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 250_000,
            segment: 3.0,
            tail: 100.0,
        };
        let p = Prover::ready_at(dir.path(), speed);
        p.0.state().uninstalled = vec![[8; 32]];
        let admit = |id: u8, program: [u8; 32]| {
            p.admit(&[id; 32], &program, Suite::Bn254, 1, 1_000, 900, 10, 0)
        };
        let Admission::Withhold(why) = admit(1, [8; 32]) else {
            panic!("admitted")
        };
        assert!(why.contains(&hex::encode([8; 32])), "{why}");
        assert!(matches!(admit(2, [9; 32]), Admission::Wait));
        assert!(matches!(admit(3, [7; 32]), Admission::Wait));
    }

    /// A contract under a program the probe found missing, though this
    /// build names it nowhere: its claims withheld too, not proved late.
    #[test]
    fn a_prover_withholds_the_claims_of_any_program_not_installed() {
        let probe =
            serde_json::json!({ "programs": [hex::encode([7; 32]), "zz", hex::encode([1; 3])] });
        assert_eq!(installed(&probe), [[7; 32]]);
        let dir = tempfile::tempdir().unwrap();
        let speed = Speed {
            device: "cuda".into(),
            segment_cycles: 250_000,
            segment: 3.0,
            tail: 100.0,
        };
        let p = Prover::ready_at(dir.path(), speed);
        p.0.state().installed = Some(installed(&probe));
        let admit = |id: u8, program: [u8; 32]| {
            p.admit(&[id; 32], &program, Suite::Bn254, 1, 1_000, 900, 10, 0)
        };
        let Admission::Withhold(why) = admit(1, [6; 32]) else {
            panic!("admitted")
        };
        assert!(why.contains(&hex::encode([6; 32])), "{why}");
        assert!(matches!(admit(2, [7; 32]), Admission::Wait));
    }

    /// A probe's problems, or a program not installed, and it is not ready:
    /// told once, and claims withheld.
    #[test]
    fn a_prover_with_problems_is_not_ready_and_alerts() {
        let dir = tempfile::tempdir().unwrap();
        let p = fake(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["memory: 2 GB"]}'"#,
        );
        until("probed", || readiness(&p).is_some());
        let Some(Readiness::NotReady(why)) = readiness(&p) else {
            panic!("ready")
        };
        assert!(
            why.contains("memory: 2 GB") && why.contains("is not installed"),
            "{why}"
        );
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        assert!(told.lock().unwrap()[0].contains("responds to no contested claim"));
        p.polled();
        let e = p.admit(&[1; 32], &[0; 32], Suite::Bn254, 1, 1, 110, 100, 100);
        assert!(
            matches!(&e, Admission::Withhold(w) if w.contains("memory")),
            "{e:?}"
        );
    }

    /// A hub with no GPU, renting: ready once rented machines' reference
    /// is measured, it rents one for a proof due, which the machine makes;
    /// one whose proof is rejected is let go of.
    #[test]
    fn a_machine_rented_proves_what_the_hub_cannot_and_one_that_lies_is_let_go_of() {
        let dir = tempfile::tempdir().unwrap();
        let p = fake(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["no GPU"]}'"#,
        );
        let reports: Arc<Mutex<Vec<Report>>> = Arc::default();
        let kept = reports.clone();
        let pool = Pool {
            machines: 2,
            lead: 600.0,
            speed: None,
            why: "rented machines are being benchmarked".into(),
        };
        p.rent_with(pool, Arc::new(move |r| kept.lock().unwrap().push(r)))
            .unwrap();
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        until("probed", || readiness(&p).is_some());
        p.polled();
        let e = p.admit(
            &[1; 32],
            &[7; 32],
            Suite::Bn254,
            1,
            1_000_000,
            110,
            100,
            100,
        );
        assert!(
            matches!(&e, Admission::Withhold(w) if w.contains("benchmarked")),
            "{e:?}"
        );
        // Renting, the hub's own prover not ready is no alert.
        assert!(told.lock().unwrap().is_empty(), "{told:?}");
        // 1 M cycles: 130 s on the reference, 195 s planned rented, after
        // 600 s of lead: in time for 6,600 s.
        p.reference(Ok(Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment: 100.0,
            tail: 0.0,
        }));
        p.polled();
        assert_eq!(
            p.admit(
                &[1; 32],
                &[7; 32],
                Suite::Bn254,
                1,
                1_000_000,
                110,
                100,
                100
            ),
            Admission::Admit
        );
        assert_eq!(p.wanted(), Want::default());
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        assert_eq!(
            p.wanted(),
            Want {
                rent: 1,
                release: None
            }
        );
        let slot = p.renting(Instant::now() + Duration::from_secs(60));
        assert_eq!(p.wanted(), Want::default());
        let machine = dir.path().join("machine");
        std::fs::create_dir_all(&machine).unwrap();
        let remote = remote::test_machine(
            &machine,
            r#"[[ $1 == hp-prove && $(cat input.bin) == input ]] || exit 3
               echo "{\"image_id\":\"$4\",\"seal\":\"0a0b\"}" > proof.json"#,
        );
        assert!(p.up(slot, remote));
        until("proved there", || {
            p.proof(&[1; 32], &[7; 32]).unwrap() == Some(vec![10, 11])
        });
        until("told", || {
            reports.lock().unwrap().contains(&Report::Did(slot))
        });
        // Its proof does not verify: the machine is let go of.
        p.reject(&[1; 32], "false").unwrap();
        until("let go of", || {
            reports.lock().unwrap().contains(&Report::Stopped(slot))
        });
        assert!(reports
            .lock()
            .unwrap()
            .iter()
            .any(|r| matches!(r, Report::Lost(s, why) if *s == slot && why.contains("rejected"))));
        assert!(p.0.state().machines.is_empty());
        // Its job is due again: another machine is wanted.
        until("wanted again", || p.wanted().rent == 1);
    }

    /// A proof failing on a machine lets the machine go, the job tried
    /// again on another; one failure is no alert while renting.
    #[test]
    fn a_proof_failing_on_a_machine_lets_it_go() {
        let dir = tempfile::tempdir().unwrap();
        let p = fake(
            dir.path(),
            r#"echo '{"device":"cpu","programs":[],"problems":["no GPU"]}'"#,
        );
        let reports: Arc<Mutex<Vec<Report>>> = Arc::default();
        let kept = reports.clone();
        let pool = Pool {
            machines: 1,
            lead: 600.0,
            speed: Some(Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 100.0,
                tail: 0.0,
            }),
            why: String::new(),
        };
        p.rent_with(pool, Arc::new(move |r| kept.lock().unwrap().push(r)))
            .unwrap();
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        until("probed", || readiness(&p).is_some());
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        let slot = p.renting(Instant::now());
        let machine = dir.path().join("machine");
        std::fs::create_dir_all(&machine).unwrap();
        assert!(p.up(slot, remote::test_machine(&machine, "echo oom >&2; exit 1")));
        until("let go of", || {
            reports.lock().unwrap().contains(&Report::Stopped(slot))
        });
        assert!(reports
            .lock()
            .unwrap()
            .iter()
            .any(|r| matches!(r, Report::Lost(s, why) if *s == slot && why.contains("failed"))));
        assert!(told.lock().unwrap().is_empty(), "{told:?}");
        assert_eq!(p.0.state().jobs[&[1; 32]].failures, 1);
        // On one that made a proof kept, the proof's failure: kept.
        p.0.state().jobs.get_mut(&[1; 32]).unwrap().retry = None;
        let slot = p.renting(Instant::now());
        p.0.state().machines.get_mut(&slot).unwrap().did = true;
        let machine = dir.path().join("proven");
        std::fs::create_dir_all(&machine).unwrap();
        assert!(p.up(
            slot,
            remote::test_machine(&machine, "echo bad input >&2; exit 1")
        ));
        until("failed again", || p.0.state().jobs[&[1; 32]].failures == 2);
        assert!(p.0.state().machines.get(&slot).is_some_and(|m| !m.stop));
        assert!(!reports
            .lock()
            .unwrap()
            .iter()
            .any(|r| matches!(r, Report::Lost(s, _) if *s == slot)));
        p.release(slot);
    }

    /// Work that can start now is rented for at once, not when it would
    /// be nearly late; work that can't start yet waits. A proof is in time
    /// by the machine booting for it, not one rented anew.
    #[test]
    fn machines_are_rented_for_work_that_can_start_and_planned_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        // 10 M cycles: 13,000 s here, 1,950 s on a machine rented.
        let p = ready(
            dir.path(),
            Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 1000.0,
                tail: 0.0,
            },
        );
        let pool = |lead: f64| Pool {
            machines: 1,
            lead,
            speed: Some(Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 100.0,
                tail: 0.0,
            }),
            why: String::new(),
        };
        p.rent_with(pool(600.0), Arc::new(|_| {})).unwrap();
        // Due in 6,600 s, from block 105 (3,000 s): a machine rented later
        // still makes it, so none yet.
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            105,
            10_000_000,
            false,
            false,
            100,
        );
        assert_eq!(p.wanted().rent, 0);
        // From now, but its input not frozen (waiting for the header
        // chain, or unprovable): it can't start, so none yet either.
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            10_000_000,
            false,
            false,
            100,
        );
        assert_eq!(p.wanted().rent, 0);
        // It can start: rented now, as waiting saves nothing.
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            10_000_000,
            true,
            false,
            100,
        );
        assert_eq!(p.wanted().rent, 1);
        // Machines up only after 3,000 s: a proof due in 4,200 s is late
        // by one rented anew, in time by one up in a minute.
        p.0.state().pool = Some(pool(3000.0));
        assert!(!p.commit(
            &[2; 32],
            [7; 32],
            Suite::Bn254,
            106,
            100,
            10_000_000,
            false,
            false,
            100
        ));
        p.renting(Instant::now() + Duration::from_secs(60));
        assert!(p.commit(
            &[2; 32],
            [7; 32],
            Suite::Bn254,
            106,
            100,
            10_000_000,
            false,
            false,
            100
        ));
    }

    /// The hub responds to a claim on machines it rents only with time for
    /// one to fail it, late, and for another rented then to prove it again:
    /// a machine's host may withhold or delay a proof, not make the hub
    /// commit to one it then makes late.
    #[test]
    fn a_claim_is_admitted_on_machines_rented_only_with_time_for_a_second_proof() {
        let dir = tempfile::tempdir().unwrap();
        // 10 M cycles: 13,000 s here, 1,950 s on a machine rented, up in
        // 600 s: made once by 2,550 s, again by 2,550 + 180 + 600 + 1,950.
        let p = ready(
            dir.path(),
            Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 1000.0,
                tail: 0.0,
            },
        );
        let pool = Pool {
            machines: 1,
            lead: 600.0,
            speed: Some(Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 100.0,
                tail: 0.0,
            }),
            why: String::new(),
        };
        p.rent_with(pool, Arc::new(|_| {})).unwrap();
        let admit = |id: u8, deadline| {
            p.admit(
                &[id; 32],
                &[7; 32],
                Suite::Bn254,
                10,
                10_000_000,
                deadline,
                100,
                100,
            )
        };
        assert_eq!(admit(1, 104), Admission::Wait);
        assert_eq!(admit(2, 109), Admission::Wait);
        p.polled();
        // Due by 3,000 s: made once in time, not twice.
        let late = admit(1, 104);
        assert!(
            matches!(&late, Admission::Withhold(w) if w.contains("in time")),
            "{late:?}"
        );
        // Due by 6,000 s: twice in time.
        assert_eq!(admit(2, 109), Admission::Admit);
    }

    /// A proof running on a machine rented holds it as it is planned
    /// there, failing once and made again in full: with no other to rent,
    /// a claim is responded to only if its proof is in time after that.
    #[test]
    fn a_claim_is_admitted_on_a_machine_rented_only_after_the_proof_it_makes() {
        let dir = tempfile::tempdir().unwrap();
        // 10 M cycles: 13,000 s here, 1,950 s on a machine rented, 4,830 s
        // as planned there (twice, and 180 + 150 + 600 s between).
        let p = ready(
            dir.path(),
            Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 1000.0,
                tail: 0.0,
            },
        );
        let pool = Pool {
            machines: 1,
            lead: 600.0,
            speed: Some(Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 100.0,
                tail: 0.0,
            }),
            why: String::new(),
        };
        p.rent_with(pool, Arc::new(|_| {})).unwrap();
        // The one machine, proving for 1,000 s a proof due by 18,600 s: 950
        // s left, then as failing, and 1,950 s again, 3,830 s in all.
        let slot = p.renting(Instant::now());
        p.0.state().machines.get_mut(&slot).unwrap().booting = None;
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            130,
            100,
            10_000_000,
            true,
            false,
            100,
        );
        let since = Instant::now() - Duration::from_secs(1_000);
        p.0.state().running.insert([1; 32], (since, slot));
        let admit = |id: u8, stake, deadline| {
            p.admit(
                &[id; 32],
                &[7; 32],
                Suite::Bn254,
                stake,
                10_000_000,
                deadline,
                100,
                100,
            )
        };
        assert_eq!(admit(2, 10, 113), Admission::Wait);
        p.polled();
        // Due by 8,400 s: in time on a machine free from its lead, at 5,430
        // s, not on this one, at 8,660 s.
        let sooner = admit(2, 10, 113);
        assert!(
            matches!(&sooner, Admission::Withhold(w) if w.contains("in time")),
            "{sooner:?}"
        );
        // Due by 9,000 s: in time after it.
        assert_eq!(admit(3, 20, 114), Admission::Wait);
        p.polled();
        assert_eq!(admit(3, 20, 114), Admission::Admit);
    }

    /// Renting, the hub's own GPU lost is told, once: not the hub's having
    /// none.
    #[test]
    fn renting_the_hubs_own_gpu_lost_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(
            dir.path(),
            Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 1.0,
                tail: 1.0,
            },
        );
        p.rent_with(
            Pool {
                machines: 1,
                lead: 600.0,
                speed: None,
                why: String::new(),
            },
            Arc::new(|_| {}),
        )
        .unwrap();
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        p.0.set_readiness(Readiness::NotReady("no GPU".into()));
        p.0.set_readiness(Readiness::NotReady("no GPU, still".into()));
        assert_eq!(told.lock().unwrap().len(), 1, "{told:?}");
    }

    /// A machine idle and not needed is let go of; a booting one released
    /// is forgotten at once.
    #[test]
    fn a_machine_not_needed_is_let_go_of() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(
            dir.path(),
            Speed {
                device: "cuda".into(),
                segment_cycles: 1_000_000,
                segment: 100.0,
                tail: 0.0,
            },
        );
        p.rent_with(
            Pool {
                machines: 1,
                lead: 600.0,
                speed: None,
                why: String::new(),
            },
            Arc::new(|_| {}),
        )
        .unwrap();
        p.reference(Ok(p.own_gpu().unwrap()));
        let slot = p.renting(Instant::now() + Duration::from_secs(60));
        p.release(slot);
        assert!(p.0.state().machines.is_empty());
        // Up, idle for long: let go of, the hub's own prover enough.
        let slot = p.renting(Instant::now());
        {
            let mut s = p.0.state();
            let m = s.machines.get_mut(&slot).unwrap();
            m.booting = None;
            m.idle = Instant::now() - IDLE;
        }
        assert_eq!(p.wanted().release, Some(slot));
        // Not while the plan needs it: two proofs of 1,170 s here (1,755
        // s on a machine) due in 1,800 s, one rented anew up too late.
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            102,
            100,
            9_000_000,
            false,
            false,
            100,
        );
        p.commit(
            &[2; 32],
            [7; 32],
            Suite::Bn254,
            102,
            100,
            9_000_000,
            false,
            false,
            100,
        );
        assert_eq!(p.wanted().release, None);
    }

    /// A failing prover is alerted once, and tried again.
    #[test]
    fn a_prover_that_fails_is_alerted() {
        let dir = tempfile::tempdir().unwrap();
        let id = hex::encode([7u8; 32]);
        let p = fake(
            dir.path(),
            &format!(
                r#"case "$1" in
probe) echo '{{"device":"cuda","programs":["{id}"],"problems":[]}}' ;;
bench) echo '{{"device":"cuda","segment_cycles":1,"segment":1.0,"tail":1.0}}' > "$2" ;;
*) exit 3 ;;
esac
"#
            ),
        );
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        until("ready", || {
            matches!(readiness(&p), Some(Readiness::Ready(_)))
        });
        p.freeze(&[1; 32], b"input", None).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bn254,
            110,
            100,
            1,
            true,
            false,
            100,
        );
        until("alerted", || !told.lock().unwrap().is_empty());
        assert!(told.lock().unwrap()[0].contains("the prover failed"));
        assert_eq!(p.proof(&[1; 32], &[7; 32]).unwrap(), None);
    }

    pub(in crate::hub) const BN254_SCRIPT: &str = r#"echo "$@" >> "$(dirname "$0")/calls"
case "$1" in
probe) echo '{"device":"cuda","programs":["0707070707070707070707070707070707070707070707070707070707070707","0909090909090909090909090909090909090909090909090909090909090909"],"problems":[]}' ;;
bench) echo '{"device":"cuda","segment_cycles":1000000,"segment":1.0,"tail":60.0}' > "$2" ;;
chain-prove) echo receipt > "$3/receipt" ;;
hp-prove) echo "{\"image_id\":\"$4\",\"seal\":\"0a0b\"}" > "$3/proof.json" ;;
esac
"#;

    pub(in crate::hub) const BLS_SCRIPT: &str = r#"echo "$@" >> "$(dirname "$0")/bls-calls"
case "$1" in
probe) echo '{"device":"cuda","suite":"bls12-381","programs":["0707070707070707070707070707070707070707070707070707070707070707","0909090909090909090909090909090909090909090909090909090909090909"],"problems":[]}' ;;
bench) echo '{"device":"cuda","suite":"bls12-381","segment_cycles":1000000,"segment":5.0,"tail":60.0}' > "$2" ;;
hp-prove) echo "{\"image_id\":\"$4\",\"seal\":\"0c0d\"}" > "$3/proof.json" ;;
esac
"#;

    /// A prover of both curves' stand-ins, the second of `bls`'s script.
    pub(in crate::hub) fn both(dir: &Path, bls: &str) -> Prover {
        let first = stand_in(dir, "prover.sh", BN254_SCRIPT);
        let second = stand_in(dir, "bls.sh", bls);
        start_fake(dir, first, Some(second), None)
    }

    /// `id`'s proof as committed to: its cycles, whether its input is
    /// frozen, and whether it is being made.
    pub(in crate::hub) fn job(p: &Prover, id: &[u8; 32]) -> Option<(u64, bool, bool)> {
        let s = p.0.state();
        let job = s.jobs.get(id)?;
        Some((job.cycles, job.frozen, s.running.contains_key(id)))
    }

    fn logged(dir: &Path, name: &str) -> Vec<String> {
        let log = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let here = format!("{}/", dir.display());
        log.lines().map(|l| l.replace(&here, "")).collect()
    }

    /// Every file under `dir`, and its bytes.
    fn files(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut all = std::collections::BTreeMap::new();
        let mut dirs = vec![dir.to_owned()];
        while let Some(next) = dirs.pop() {
            for entry in std::fs::read_dir(next).unwrap() {
                let path = entry.unwrap().path();
                match path.is_dir() {
                    true => dirs.push(path),
                    false => {
                        let name = path.strip_prefix(dir).unwrap().display().to_string();
                        all.insert(name, std::fs::read(&path).unwrap());
                    }
                }
            }
        }
        all
    }

    fn told(p: &Prover) -> Arc<Mutex<Vec<String>>> {
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = told.clone();
        p.alert_with(Arc::new(move |m| kept.lock().unwrap().push(m.to_owned())));
        told
    }

    fn bn254_ready(p: &Prover) -> bool {
        matches!(readiness(p), Some(Readiness::Ready(_)))
    }

    fn second(p: &Prover) -> Status {
        p.0.state().second.status.clone()
    }

    pub(in crate::hub) fn bls_not_ready(p: &Prover) -> bool {
        matches!(second(p), Status::NotReady(_))
    }

    pub(in crate::hub) fn bls_ready(p: &Prover) -> bool {
        matches!(second(p), Status::Ready(_))
    }

    fn start_proof(p: &Prover, id: [u8; 32], suite: Suite) {
        p.freeze(&id, b"input", None).unwrap();
        p.commit(&id, [7; 32], suite, 110, 100, 1_000, true, false, 100);
    }

    fn proved(p: &Prover, id: [u8; 32]) {
        until("proved", || p.dir(&id).join("proof.json").exists());
    }

    fn speed(segment: f64) -> Speed {
        Speed {
            device: "cuda".into(),
            segment_cycles: 1_000_000,
            segment,
            tail: 0.0,
        }
    }

    /// Without a second command, what the hub runs, with which arguments,
    /// and what it writes are as they were before there could be one; with
    /// one, the first command's are still the same.
    #[tokio::test]
    async fn the_first_command_runs_and_writes_as_without_a_second() {
        let base = licash_contract::opening::testing::base(&[3; 32]);
        let reads = hex::encode(base.parts().recipe.program);
        let program = hex::encode([7u8; 32]);
        let (id, work) = (hex::encode([1u8; 32]), hex::encode([9u8; 32]));
        for configured in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let chain = chained(dir.path(), None).await;
            let first = stand_in(dir.path(), "prover.sh", BN254_SCRIPT);
            let second = configured.then(|| stand_in(dir.path(), "bls.sh", BLS_SCRIPT));
            let p = start_fake(dir.path(), first, second, Some(chain.clone()));
            until("ready", || bn254_ready(&p));
            if configured {
                until("both ready", || bls_ready(&p));
            }
            p.reads(&base).await.unwrap();
            chain.demand(8);
            p.0.wake.notify_all();
            until("the batch", || chain.receipt_through(8).is_some());
            start_proof(&p, [1; 32], Suite::Bn254);
            proved(&p, [1; 32]);
            let calls = logged(dir.path(), "calls");
            assert!(calls.iter().all(|l| !l.contains("--suite")), "{calls:?}");
            assert_eq!(calls.len(), 5, "{calls:?}");
            assert_eq!(calls[0], format!("probe {program}"));
            assert_eq!(calls[1], format!("bench sp1-proofs/bench.json {program}"));
            assert!(
                calls[2].starts_with("hp-reads sp1-proofs/reads-")
                    && calls[2].ends_with(&format!(".base {reads}")),
                "{calls:?}"
            );
            assert!(
                calls[3].starts_with("chain-prove header-chain/") && calls[3].ends_with(&work),
                "{calls:?}"
            );
            assert_eq!(
                calls[4],
                format!("hp-prove sp1-proofs/{id}/input.bin sp1-proofs/{id} {program}")
            );
            let written: Vec<_> = files(&dir.path().join("sp1-proofs")).into_keys().collect();
            let mut expected = vec![
                format!("{id}/input.bin"),
                format!("{id}/proof.json"),
                format!("{id}/prover.log"),
                "bench.json".into(),
                "bench.log".into(),
            ];
            if configured {
                expected.extend(["bench-bls12-381.json".into(), "bench-bls12-381.log".into()]);
            }
            expected.sort();
            assert_eq!(written, expected);
            assert_eq!(configured, dir.path().join("bls-calls").exists());
        }
    }

    #[test]
    fn each_curves_proofs_are_made_by_its_own_command() {
        let dir = tempfile::tempdir().unwrap();
        let p = both(dir.path(), BLS_SCRIPT);
        until("both ready", || bls_ready(&p));
        let receipt = dir.path().join("receipt");
        std::fs::write(&receipt, b"receipt").unwrap();
        p.freeze(&[1; 32], b"input", Some(&receipt)).unwrap();
        p.commit(
            &[1; 32],
            [7; 32],
            Suite::Bls12_381,
            110,
            100,
            1_000,
            true,
            false,
            100,
        );
        start_proof(&p, [2; 32], Suite::Bn254);
        proved(&p, [1; 32]);
        proved(&p, [2; 32]);
        until("its seal", || {
            p.proof(&[1; 32], &[7; 32]).unwrap() == Some(vec![12, 13])
        });
        let program = hex::encode([7u8; 32]);
        let (bls, bn) = (hex::encode([1u8; 32]), hex::encode([2u8; 32]));
        let proofs = |name: &str| -> Vec<String> {
            let calls = logged(dir.path(), name);
            calls.into_iter().filter(|l| l.starts_with("hp-")).collect()
        };
        assert_eq!(
            proofs("bls-calls"),
            [format!(
                "hp-prove sp1-proofs/{bls}/input.bin sp1-proofs/{bls} {program} \
                 --assume sp1-proofs/{bls}/chain.receipt --suite bls12-381"
            )]
        );
        assert_eq!(
            proofs("calls"),
            [format!(
                "hp-prove sp1-proofs/{bn}/input.bin sp1-proofs/{bn} {program}"
            )]
        );
        let calls = logged(dir.path(), "bls-calls");
        assert_eq!(calls[0], format!("probe {program} --suite bls12-381"));
        assert_eq!(
            calls[1],
            format!("bench sp1-proofs/bench-bls12-381.json {program} --suite bls12-381")
        );
    }

    /// However the second command fails, BLS12-381 is not ready for its
    /// reason, told once, its claims withheld; BN254 proves.
    #[test]
    fn a_second_command_not_ready_leaves_bn254_as_it_is() {
        let report = |suite: &str, programs: &str, problems: &str| {
            format!(
                r#"echo '{{"device":"cuda",{suite}"programs":[{programs}],"problems":[{problems}]}}'"#
            )
        };
        let suite = r#""suite":"bls12-381","#;
        let id = format!(r#""{}""#, hex::encode([7u8; 32]));
        for (script, reason) in [
            (None, "doesn't run"),
            (Some("echo usage >&2; exit 2".into()), "usage"),
            (Some(report("", &id, "")), "previous release"),
            (
                Some(report(suite, &id, r#""no public Groth16 setup""#)),
                "no public Groth16 setup",
            ),
            (Some(report(suite, "", "")), "is not installed"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let first = stand_in(dir.path(), "prover.sh", BN254_SCRIPT);
            let command = match &script {
                Some(script) => stand_in(dir.path(), "bls.sh", script),
                None => dir.path().join("absent").display().to_string(),
            };
            let p = start_fake(dir.path(), first, Some(command), None);
            let told = told(&p);
            until("not ready", || matches!(second(&p), Status::NotReady(_)));
            start_proof(&p, [2; 32], Suite::Bn254);
            proved(&p, [2; 32]);
            assert!(bn254_ready(&p));
            let claim = |id, suite| p.admit(&[id; 32], &[7; 32], suite, 1, 1_000, 110, 100, 100);
            assert_eq!(claim(3, Suite::Bn254), Admission::Wait);
            p.polled();
            let Admission::Withhold(why) = claim(1, Suite::Bls12_381) else {
                panic!("{reason}: not withheld")
            };
            assert!(why.contains("BLS12-381") && why.contains(reason), "{why}");
            assert_eq!(claim(3, Suite::Bn254), Admission::Admit, "{reason}");
            until("told", || !told.lock().unwrap().is_empty());
            let told = told.lock().unwrap();
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(
                told[0].contains("BN254 proving continues") && told[0].contains(reason),
                "{told:?}"
            );
        }
    }

    #[test]
    fn without_a_second_command_a_bls12_381_claim_is_withheld_and_nothing_else_said() {
        let dir = tempfile::tempdir().unwrap();
        let p = fake(dir.path(), BN254_SCRIPT);
        let told = told(&p);
        until("ready", || bn254_ready(&p));
        let claim = p.admit(
            &[1; 32],
            &[7; 32],
            Suite::Bls12_381,
            1,
            1_000,
            110,
            100,
            100,
        );
        assert!(
            matches!(&claim, Admission::Withhold(w)
                if w.contains("BLS12-381") && w.contains("LICASH_HP_PROVER_BLS12_381")),
            "{claim:?}"
        );
        assert!(told.lock().unwrap().is_empty());
    }

    /// A probe that does not answer holds no proof up: it is stopped for
    /// one, and a claim waits until it is answered.
    #[test]
    fn a_second_probe_that_hangs_delays_no_proof() {
        let dir = tempfile::tempdir().unwrap();
        let p = both(dir.path(), "sleep 60");
        until("ready", || bn254_ready(&p));
        start_proof(&p, [2; 32], Suite::Bn254);
        proved(&p, [2; 32]);
        assert_eq!(second(&p), Status::Unprobed);
        let claim = p.admit(
            &[1; 32],
            &[7; 32],
            Suite::Bls12_381,
            1,
            1_000,
            110,
            100,
            100,
        );
        assert_eq!(claim, Admission::Wait);
    }

    #[test]
    fn a_second_probe_leaving_its_output_held_holds_no_proof_and_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        let p = both(dir.path(), r#"sleep 60 & touch "$(dirname "$0")/probed""#);
        let told = told(&p);
        until("probed", || dir.path().join("probed").exists());
        start_proof(&p, [2; 32], Suite::Bn254);
        proved(&p, [2; 32]);
        assert_eq!(second(&p), Status::Unprobed);
        p.0.probe_within.set(Duration::from_secs(1)).unwrap();
        until("told", || !told.lock().unwrap().is_empty());
        assert!(
            matches!(second(&p), Status::NotReady(why) if why.contains("did not answer")),
            "{:?}",
            second(&p)
        );
    }

    #[test]
    fn each_curves_kept_benchmark_is_used_for_itself_alone() {
        let bn254 = r#"{"device":"cuda","segment_cycles":7,"segment":1.0,"tail":1.0}"#;
        let bls =
            r#"{"device":"cuda","suite":"bls12-381","segment_cycles":9,"segment":1.0,"tail":1.0}"#;
        let elsewhere = bls.replace("cuda", "cpu");
        for (kept, kept_bls, measured, measured_bls) in [
            (Some(bn254), Some(bls), false, false),
            (Some(bn254), None, false, true),
            (None, Some(bls), true, false),
            (Some(bn254), Some(bn254), false, true),
            (Some(bn254), Some(elsewhere.as_str()), false, true),
            (Some(bn254), Some("{"), false, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let proofs = dir.path().join("sp1-proofs");
            std::fs::create_dir_all(&proofs).unwrap();
            for (name, report) in [("bench.json", kept), ("bench-bls12-381.json", kept_bls)] {
                if let Some(report) = report {
                    std::fs::write(proofs.join(name), report).unwrap();
                }
            }
            let p = both(dir.path(), BLS_SCRIPT);
            until("both ready", || bls_ready(&p));
            let benched = |name: &str| {
                let calls = logged(dir.path(), name);
                calls.iter().any(|l| l.starts_with("bench "))
            };
            assert_eq!(benched("calls"), measured, "{kept:?} {kept_bls:?}");
            assert_eq!(benched("bls-calls"), measured_bls, "{kept:?} {kept_bls:?}");
            let cycles = |status| match status {
                Status::Ready(speed) => speed.segment_cycles,
                _ => 0,
            };
            assert_eq!(cycles(second(&p)), if measured_bls { 1_000_000 } else { 9 });
            let Some(Readiness::Ready(own)) = readiness(&p) else {
                panic!("not ready")
            };
            assert_eq!(own.segment_cycles, if measured { 1_000_000 } else { 7 });
        }
    }

    #[test]
    fn a_second_benchmark_kept_but_unread_is_not_ready_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("sp1-proofs").join(BLS_BENCH);
        std::fs::create_dir_all(&kept).unwrap();
        let p = both(dir.path(), BLS_SCRIPT);
        let told = told(&p);
        until("told", || !told.lock().unwrap().is_empty());
        assert!(
            matches!(second(&p), Status::NotReady(why) if why.contains("is unread")),
            "{:?}",
            second(&p)
        );
        assert!(p.0.state().second.retry.is_some());
        let calls = logged(dir.path(), "bls-calls");
        assert!(calls.iter().all(|l| !l.starts_with("bench ")), "{calls:?}");
        assert!(kept.is_dir());
    }

    #[test]
    fn a_second_benchmark_past_its_bound_is_stopped_and_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        let script = BLS_SCRIPT.replace("bench) ", "bench) sleep 60; ");
        let p = both(dir.path(), &script);
        p.0.bench_within.set(Duration::from_secs(1)).unwrap();
        let told = told(&p);
        until("told", || !told.lock().unwrap().is_empty());
        assert!(
            matches!(second(&p), Status::NotReady(why) if why.contains("was not done in 1 s")),
            "{:?}",
            second(&p)
        );
        assert!(p.0.state().second.retry.is_some());
        start_proof(&p, [2; 32], Suite::Bn254);
        proved(&p, [2; 32]);
    }

    /// Told once per contract, and not while the probe is yet to answer.
    #[test]
    fn a_bls12_381_proof_waiting_on_the_benchmark_is_told_once() {
        let unbenched = BLS_SCRIPT.replace("bench) ", "bench) sleep 60; ");
        for (script, waits) in [(unbenched.as_str(), true), ("sleep 60", false)] {
            let dir = tempfile::tempdir().unwrap();
            let p = both(dir.path(), script);
            let told = told(&p);
            until("ready", || bn254_ready(&p));
            if waits {
                until("probed", || matches!(second(&p), Status::Unmeasured(_)));
            }
            for _ in 0..2 {
                assert!(p.commit(
                    &[1; 32],
                    [7; 32],
                    Suite::Bls12_381,
                    105,
                    100,
                    1,
                    false,
                    false,
                    100
                ));
            }
            let told = told.lock().unwrap();
            assert_eq!(told.len(), usize::from(waits), "{told:?}");
            assert!(
                !waits || told[0].contains("yet to be benchmarked"),
                "{told:?}"
            );
        }
    }

    #[test]
    fn the_second_benchmark_is_stopped_for_a_disputes_proof_and_run_again_whole() {
        let dir = tempfile::tempdir().unwrap();
        let script = BLS_SCRIPT.replace(
            "bench) ",
            r#"bench) [ -e "$(dirname "$0")/once" ] || { touch "$(dirname "$0")/once"; sleep 60; }
    "#,
        );
        let p = both(dir.path(), &script);
        until("benchmarking", || dir.path().join("once").exists());
        start_proof(&p, [2; 32], Suite::Bn254);
        proved(&p, [2; 32]);
        until("benchmarked again", || bls_ready(&p));
        let calls = logged(dir.path(), "bls-calls");
        let benches: Vec<_> = calls.iter().filter(|l| l.starts_with("bench ")).collect();
        assert_eq!(benches.len(), 2, "{calls:?}");
        assert_eq!(benches[0], benches[1]);
    }

    /// From tip 100, a block every 600 s.
    #[test]
    fn each_job_is_planned_at_its_curves_speed_on_the_hubs_own_prover() {
        let own = Lane {
            bls12_381: Some(Speed {
                segment: 2.0 / MARGIN,
                ..lane(0.0, true).speed
            }),
            ..lane(0.0, true)
        };
        let bls = |w: Work| Work {
            suite: Suite::Bls12_381,
            ..w
        };
        // 2,000 cycles due by 3,000 s: in time on BN254, not on BLS12-381.
        let bn254 = [([1; 32], work(104, 100, 2_000.0))];
        assert!(plan(&bn254, std::slice::from_ref(&own), 100, 600.0)[&[1; 32]]);
        let late = [([1; 32], bls(work(104, 100, 2_000.0)))];
        assert!(!plan(&late, std::slice::from_ref(&own), 100, 600.0)[&[1; 32]]);
        // 1,000 s of BN254 then 2,000 of BLS12-381, by 3,000 s and 3,600.
        let mixed = [
            ([1; 32], work(104, 100, 1_000.0)),
            ([2; 32], bls(work(105, 100, 1_000.0))),
        ];
        let fits = plan(&mixed, std::slice::from_ref(&own), 100, 600.0);
        assert!(fits[&[1; 32]] && fits[&[2; 32]]);
        let span = makespan(
            &[(Suite::Bn254, 1_000), (Suite::Bls12_381, 1_000)],
            std::slice::from_ref(&own),
        );
        assert!((span - 3_000.0).abs() < 1e-6, "{span}");
        // Never on a machine rented, however free.
        let lanes = [lane(0.0, false), own];
        assert_eq!(schedule(&mixed[1..], &lanes, 100, 600.0)[&[2; 32]], Some(1));
        let span = makespan(&[(Suite::Bls12_381, 1_000)], &lanes);
        assert!((span - 2_000.0).abs() < 1e-6, "{span}");
        assert!(!plan(&mixed[1..], &lanes[..1], 100, 600.0)[&[2; 32]]);
    }

    /// 1 M cycles: 1,300 s on BN254, 3,900 on BLS12-381, with the margin.
    #[test]
    fn room_and_admission_take_each_curves_speed_scaled_alike() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(dir.path(), speed(1_000.0));
        {
            let mut s = p.0.state();
            s.second.status = Status::Ready(speed(3_000.0));
            s.second.programs = vec![[0; 32]];
        }
        let bls = (Suite::Bls12_381, 2_000_000);
        let bn254 = (Suite::Bn254, 2_000_000);
        assert_eq!(p.room(bls, &[bn254], 11), Ok((10_400.0, 6_600.0)));
        let claim =
            |id: u8, suite| p.admit(&[id; 32], &[0; 32], suite, 1, 2_000_000, 110, 100, 100);
        assert_eq!(claim(1, Suite::Bls12_381), Admission::Wait);
        p.polled();
        let late = claim(1, Suite::Bls12_381);
        assert!(
            matches!(&late, Admission::Withhold(w) if w.contains("about 130 min")),
            "{late:?}"
        );
        p.scale(0.5);
        assert_eq!(p.room(bls, &[bn254], 11), Ok((5_200.0, 6_600.0)));
        assert_eq!(claim(1, Suite::Bls12_381), Admission::Admit);
    }

    #[test]
    fn a_bls12_381_proof_is_never_a_machines_nor_a_reason_to_rent() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(dir.path(), speed(1_000.0));
        p.0.state().second.status = Status::Ready(speed(1_000.0));
        let pool = Pool {
            machines: 1,
            lead: 600.0,
            speed: Some(speed(100.0)),
            why: String::new(),
        };
        p.rent_with(pool, Arc::new(|_| {})).unwrap();
        let commit = |id: u8, suite, deadline, cycles| {
            p.commit(
                &[id; 32], [7; 32], suite, deadline, 100, cycles, true, false, 100,
            )
        };
        // Late on the hub's own prover, and due: still no machine.
        assert!(!commit(1, Suite::Bls12_381, 101, 10_000_000));
        assert_eq!(p.wanted(), Want::default());
        // A BN254 proof of 13,000 s here, in time, then a BLS12-381 one the
        // hub's own prover makes late: a machine taking the first would save
        // it, and none is rented for that.
        commit(1, Suite::Bls12_381, 122, 1_000_000);
        assert!(commit(2, Suite::Bn254, 121, 10_000_000));
        assert_eq!(p.wanted().rent, 0);
        // A machine is given the BN254 proof alone.
        let slot = p.renting(Instant::now());
        {
            let s = p.0.state();
            assert_eq!(p.0.next_for(&s, slot), Some(([2; 32], [7; 32])));
        }
        p.commit(
            &[2; 32],
            [7; 32],
            Suite::Bn254,
            121,
            100,
            1,
            true,
            true,
            100,
        );
        let s = p.0.state();
        assert_eq!(p.0.next_for(&s, slot), None);
        assert_eq!(p.0.next(&s), Some(([1; 32], [7; 32])));
    }

    #[test]
    fn bls12_381_not_ready_takes_no_room_from_bn254() {
        let dir = tempfile::tempdir().unwrap();
        let p = ready(dir.path(), speed(1_000.0));
        let bn254 = (Suite::Bn254, 2_000_000);
        let bls = (Suite::Bls12_381, 2_000_000);
        let alone = p.room(bn254, &[], 11);
        assert_eq!(p.room(bn254, &[bls], 11), alone);
        let e = p.room(bls, &[], 11).unwrap_err();
        assert!(e.contains("BLS12-381"), "{e}");
        p.commit(
            &[1; 32],
            [0; 32],
            Suite::Bls12_381,
            105,
            100,
            1_000_000,
            true,
            false,
            100,
        );
        assert!(p.commit(
            &[2; 32],
            [0; 32],
            Suite::Bn254,
            110,
            100,
            4_000_000,
            true,
            false,
            100
        ));
        let s = p.0.state();
        let fits = plan(&s.committed(), &s.lanes(), s.tip, 600.0);
        assert!(!fits[&[1; 32]] && fits[&[2; 32]]);
        assert_eq!(p.0.next(&s), Some(([2; 32], [0; 32])));
    }

    /// Restarted without its second command: the proofs of BLS12-381
    /// committed to are left as they are, each told of once, and BN254
    /// proves.
    #[test]
    fn restarted_without_a_second_command_its_proofs_are_left_and_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let bls = [[1; 32], [2; 32]];
        for id in &bls {
            let work = dir.path().join("sp1-proofs").join(crate::hex_id(id));
            std::fs::create_dir_all(&work).unwrap();
            for name in ["input.bin", "chain.receipt", "prover.log"] {
                std::fs::write(work.join(name), name).unwrap();
            }
        }
        let p = fake(dir.path(), BN254_SCRIPT);
        let told = told(&p);
        until("ready", || bn254_ready(&p));
        let before: Vec<_> = bls.iter().map(|id| files(&p.dir(id))).collect();
        for _ in 0..3 {
            for id in &bls {
                assert!(p.commit(id, [7; 32], Suite::Bls12_381, 105, 100, 1, true, false, 100));
            }
            start_proof(&p, [3; 32], Suite::Bn254);
            p.polled();
        }
        proved(&p, [3; 32]);
        let after: Vec<_> = bls.iter().map(|id| files(&p.dir(id))).collect();
        assert_eq!(after, before);
        let calls = logged(dir.path(), "calls");
        assert_eq!(calls.iter().filter(|l| l.starts_with("hp-")).count(), 1);
        let told = told.lock().unwrap();
        assert_eq!(told.len(), 2, "{told:?}");
        for (id, message) in bls.iter().zip(told.iter()) {
            assert!(
                message.contains(&crate::hex_id(id))
                    && message.contains("BLS12-381")
                    && message.contains("LICASH_HP_PROVER_BLS12_381"),
                "{message}"
            );
        }
    }

    /// SP1's BLS12-381 proof of licash's signet guest and its verifying
    /// key, of a development setup: for tests only.
    const DEV_KEY: &[u8] = include_bytes!(
        "../../../../crates/licash-contract/tests/data/sp1-bls12-381-dev/sp1_bls12_381_dev_groth16_vk.bin"
    );
    const DEV_PROOF: &[u8] = include_bytes!(
        "../../../../crates/licash-contract/tests/data/sp1-bls12-381-dev/sp1_bls12_381_dev_proof.bin"
    );
    const DEV_JOURNAL: &[u8] = include_bytes!(
        "../../../../crates/licash-contract/tests/data/sp1-bls12-381-dev/sp1_bls12_381_dev_public_values.bin"
    );
    const DEV_PROGRAM: &str = "00f6c4be28cf82dc4d7ef7c9cd3005d331277046b4a693b142a05f633a5d0554";

    fn hub_setups(dir: &Path, checker: String, installer: String) -> Arc<Setups> {
        let limits = setups::Limits {
            memory: 1 << 30,
            time: Duration::from_secs(60),
        };
        let public = dir.join("public");
        let circuit = dir.join("circuit");
        for at in [&public, &circuit] {
            std::fs::create_dir_all(at).unwrap();
            std::fs::write(at.join("groth16_circuit.bin"), b"circuit").unwrap();
        }
        let none = || "false".to_owned();
        let mut s = Setups::with(dir, none(), none(), public, limits).unwrap();
        let held = Arc::get_mut(&mut s).unwrap();
        held.free = |_| Ok(u64::MAX);
        held.take_bls12_381(setups::Bls12381 {
            verifier: checker,
            installer,
            circuit,
        })
        .unwrap();
        s
    }

    /// A holder's setup on BLS12-381, paid and uploaded, is checked and
    /// installed, waits while the second command does not answer, and is
    /// tested by it once it does, whatever problems it reports: ready once
    /// its proof verifies under her key.
    #[test]
    fn a_setup_on_bls12_381_is_tested_by_the_second_command_once_it_answers() {
        use crate::setup::{Part, Status as Setup};
        const BLS: Suite = Suite::Bls12_381;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let checker = stand_in(
            dir,
            "checker.sh",
            r#"mkdir -p "$4" && cp "$(dirname "$0")/vk" "$4/groth16_vk.bin""#,
        );
        let installer = stand_in(
            dir,
            "installer.sh",
            r#"mkdir -p "$3/v6.1.0"
cp "$2/groth16_vk.bin" "$3/v6.1.0/" && : > "$3/v6.1.0/.complete""#,
        );
        std::fs::write(dir.join("vk"), DEV_KEY).unwrap();
        let setups = hub_setups(dir, checker, installer);
        let key = lichen_babe::sp1::Key::from_verified_setup(BLS, DEV_KEY).unwrap();
        let digest = key.digest();
        setups.pay(BLS, &digest, &[1; 32]).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for part in Part::ALL {
            let length = Some(*part.sizes(BLS).start());
            let _room = setups.admit(BLS, &digest, part, length).unwrap();
            let body = axum::body::Body::from("x");
            runtime
                .block_on(setups.keep(BLS, digest, part, 1, body))
                .unwrap();
        }
        setups.round().unwrap();
        setups.round().unwrap();
        assert_eq!(setups.status(BLS, &digest).unwrap(), Setup::Testing);

        let program = lichen_babe::statement::image_id(DEV_PROGRAM);
        let seal = lichen_babe::sp1::seal_under(DEV_PROOF, &key).unwrap();
        let proof = serde_json::json!({
            "image_id": hex::encode(program),
            "seal": hex::encode(seal),
            "journal": hex::encode(DEV_JOURNAL),
        });
        std::fs::write(dir.join("proof.json"), proof.to_string()).unwrap();
        // The first command ready, without which the second is not asked.
        let script = BN254_SCRIPT.replace(&hex::encode([7; 32]), DEV_PROGRAM);
        let first = stand_in(dir, "prover.sh", &script);
        let second = stand_in(
            dir,
            "bls.sh",
            r#"echo "$@" >> "$(dirname "$0")/bls-calls"
case "$1" in
probe) cat "$(dirname "$0")/probe.json" ;;
setup-test) cp "$(dirname "$0")/proof.json" "$2/proof.json" ;;
esac
"#,
        );
        let p = Prover::start_with(dir, first, Some(second), program, &[], 600.0, None);
        let told = told(&p);
        p.test_setups(setups.clone());
        let waiting = || {
            let told = told.lock().unwrap();
            told.iter()
                .filter(|m| m.contains("wait to be tested"))
                .count()
        };
        // No probe answers.
        until("told it waits", || {
            p.0.wake.notify_all();
            waiting() == 1
        });
        for _ in 0..5 {
            p.0.wake.notify_all();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(waiting(), 1);
        assert_eq!(setups.status(BLS, &digest).unwrap(), Setup::Testing);
        let at = setups.dir_of(BLS, &digest);
        assert!(!at.join("tests").exists() && !at.join("test").exists());
        // It answers, with a problem: never ready, it tests the setup.
        let report = serde_json::json!({
            "device": "cuda",
            "suite": "bls12-381",
            "programs": [hex::encode(program)],
            "problems": ["no public setup"],
        });
        std::fs::write(dir.join("probe.json"), report.to_string()).unwrap();
        p.0.state().second.retry = Some(Instant::now());
        until("ready", || {
            p.0.wake.notify_all();
            setups.status(BLS, &digest).unwrap() == Setup::Ready
        });
        assert!(!matches!(p.0.state().second.status, Status::Ready(_)));
        assert_eq!(setups.ready(BLS, &digest).map(|k| k.digest()), Some(digest));
        let kept = format!("setups-bls12-381/{}", hex::encode(digest));
        let tested: Vec<_> = logged(dir, "bls-calls")
            .into_iter()
            .filter(|l| l.starts_with("setup-test"))
            .collect();
        assert_eq!(
            tested,
            [format!(
                "setup-test {kept}/test {} --setup {kept}/sp1 --suite bls12-381",
                hex::encode(program)
            )]
        );
        assert!(!logged(dir, "calls")
            .iter()
            .any(|l| l.starts_with("setup-test")));
    }

    /// A setup on BN254 is tested by the first command, as before, while
    /// BLS12-381 is taken too.
    #[test]
    fn a_setup_on_bn254_is_tested_by_the_first_command_as_before() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let setups = hub_setups(dir, "false".into(), "false".into());
        let digest = [5; 32];
        let installed = setups.installed(Suite::Bn254, &digest).join("v6.1.0");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join(".complete"), b"").unwrap();
        let p = both(dir, BLS_SCRIPT);
        p.test_setups(setups.clone());
        until("tested", || {
            p.0.wake.notify_all();
            !setups.to_test().contains(&(Suite::Bn254, digest))
        });
        let kept = format!("setups/{}", hex::encode(digest));
        let tested: Vec<_> = logged(dir, "calls")
            .into_iter()
            .filter(|l| l.starts_with("setup-test"))
            .collect();
        assert_eq!(
            tested,
            [format!(
                "setup-test {kept}/test {} --setup {kept}/sp1",
                hex::encode([7; 32])
            )]
        );
        assert!(!logged(dir, "bls-calls")
            .iter()
            .any(|l| l.starts_with("setup-test")));
    }
}
