//! How fast this machine proves: the hub's measure of its prover, to plan
//! the proofs it commits to (`licash-sp1 bench <out.json> [program]`). It
//! proves a kept input in Groth16, as a contract's proof is, then
//! compressed: the seconds a unit of [`UNIT`] cycles takes, and those of the wrap
//! every proof ends with. About two minutes on a GPU, the better part of an
//! hour on a CPU. On BLS12-381, under a stand-in setup
//! ([`probe::bench_setup`]): the speed is the circuit's, whoever's the keys.

use std::fs::read;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use serde_json::json;

use crate::probe;
use crate::suite::Suite;
use crate::zkvm::{self, keep, Run};
use sp1_sdk::ProvingKey;

/// The cycles the measure's unit holds (the hub's "segment"): proving
/// scales with them; the wrap, and the shrink before it, does not.
pub const UNIT: u64 = 1 << 22;

/// The kept input: the statement's tests' answered claim
/// (`export_inputs`, docs/sp1.md).
pub(crate) fn input() -> Result<Vec<u8>> {
    let installed = probe::share().join("bench.bin");
    let path = match installed.exists() {
        true => installed,
        false => Path::new(env!("CARGO_MANIFEST_DIR")).join("bench.bin"),
    };
    read(&path).with_context(|| format!("no input to measure with at {}", path.display()))
}

/// The measure: written to `out`, saying in `suite` the curve `named`.
pub async fn bench(out: &Path, program: Option<&str>, named: Option<Suite>) -> Result<()> {
    let bytes = input()?;
    let elf = probe::program(program)?;
    let expected = crate::hp::expected(&bytes)?;
    let cycles = match zkvm::run(&zkvm::light().await, elf.clone(), &bytes, &[]).await? {
        Run::Holds(values, cycles) if values == expected => cycles,
        other => anyhow::bail!("the program does not prove the measure's input: {other:?}"),
    };
    let device = probe::device();
    let client = zkvm::prover(device).await?;
    let pk = zkvm::setup(&client, elf, program, zkvm::statement_id).await?;
    // A proof first, as each of the hub's is, a process of its own: on a
    // GPU, its server's first proof reads its keys (18 s more on a 3090),
    // which the tail counts. Then the same compressed, the keys read.
    let t = Instant::now();
    let proof = zkvm::prove(&client, &pk, zkvm::stdin(&bytes, &[]), true).await?;
    let groth16 = t.elapsed().as_secs_f64();
    println!("bench: Groth16, {groth16:.1} s");
    let t = Instant::now();
    zkvm::prove(&client, &pk, zkvm::stdin(&bytes, &[]), false).await?;
    let compressed = t.elapsed().as_secs_f64();
    println!("bench: compressed, {compressed:.1} s");
    zkvm::seal(
        Suite::PROVER,
        &proof.bytes(),
        proof.public_values.as_slice(),
        &zkvm::statement_id(pk.verifying_key()),
        &zkvm::groth16_key()?,
    )?;
    let mut report = report(device, cycles, compressed, groth16);
    if let Some(suite) = named {
        report["suite"] = suite.name().into();
    }
    println!("bench: {report}");
    keep(out, &serde_json::to_vec(&report)?)?;
    Ok(())
}

/// The hub's measure (`Speed`): `segment` seconds a unit of
/// `segment_cycles`, of a compressed proof of `cycles` in `compressed`
/// seconds, and the `tail` a Groth16 proof of them took more.
fn report(device: probe::Device, cycles: u64, compressed: f64, groth16: f64) -> serde_json::Value {
    let units = cycles as f64 / UNIT as f64;
    json!({
        "device": device.name(),
        "cycles": cycles,
        "segment_cycles": UNIT,
        "segment": compressed / units.max(1.0),
        "tail": (groth16 - compressed).max(1.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kept input is a statement today's library proves: the Base and the
    /// statement's input have changed since it was last made, and a benchmark
    /// that fails to decode its input leaves a hub's prover not ready.
    /// Made again by `export_inputs` (docs/sp1.md): `answered.bin`.
    #[test]
    fn the_benchmarks_input_is_a_statement_the_library_proves() {
        let bytes = read(Path::new(env!("CARGO_MANIFEST_DIR")).join("bench.bin")).unwrap();
        let input = licash_hp::HubInput::from_bytes(&bytes).expect("it decodes");
        assert!(input.chain.is_none(), "a program of any graph reads it");
        licash_hp::check(&input).expect("it is proven");
        assert!(input.to_bytes() == bytes, "written otherwise");
    }

    #[test]
    fn the_measure_is_of_units_of_cycles_and_a_tail() {
        let r = report(probe::Device::Cuda, 3 * UNIT, 30.0, 75.0);
        assert_eq!(r["segment_cycles"], UNIT);
        assert_eq!(r["segment"], 10.0);
        assert_eq!(r["tail"], 45.0);
        // A tail never measured as nothing, nor a unit as more than a proof.
        let r = report(probe::Device::Cpu, UNIT / 2, 30.0, 20.0);
        assert_eq!(
            (r["segment"].as_f64(), r["tail"].as_f64()),
            (Some(30.0), Some(1.0))
        );
    }
}
