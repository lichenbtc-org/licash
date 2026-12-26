//! The Hub's statement program (`sp1/hp-guest`) on exported inputs
//! (`licash_hp::HubInput::to_bytes`): execute, or prove and export the
//! Groth16 seal the holder's garbling opens to. Each command also runs
//! `licash_hp::check` natively, and a program that disagrees with it is an
//! error.
//!
//! A proof is made whole in one run (about a minute on a GPU, a quarter of
//! an hour or more on a CPU): stopped, it is made again.

use std::fs::{create_dir_all, read};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use licash_hp::HubInput;

use crate::probe;
use crate::suite::Suite;
use crate::zkvm::{self, agrees, keep};
use sp1_sdk::ProvingKey;

/// The public values the library computes for this input, or its refusal.
/// Of a chained contract's input, with the chain program its own proof's
/// journal names: the program is built with one id, and refuses an input
/// whose proof is of another, which the library does not (so `hp-exec`
/// says so).
pub(crate) fn expected(bytes: &[u8]) -> Result<Vec<u8>> {
    let input = HubInput::from_bytes(bytes)?;
    match &input.chain {
        None => Ok(licash_hp::check(&input)?.to_vec()),
        Some(chain) => {
            let id = *chain
                .journal
                .first_chunk::<32>()
                .context("the chain's journal")?;
            let program = licash_hp::Program {
                id,
                verify: &|_, _| {},
            };
            Ok(licash_hp::check_on(&input, &program)?.to_vec())
        }
    }
}

pub async fn exec(path: &str, program: Option<&str>, assume: &[String]) -> Result<()> {
    let bytes = read(path)?;
    let elf = probe::program(program)?;
    let expected = expected(&bytes);
    let client = zkvm::light().await;
    let assumed = zkvm::assumed(assume).await?;
    let t = Instant::now();
    let run = zkvm::run(&client, elf, &bytes, &assumed).await?;
    let ms = t.elapsed().as_millis();
    match (agrees(run, &expected)?, expected) {
        (Some(cycles), Ok(j)) => println!(
            "hp: journal {}, {} input bytes, {cycles} cycles, {ms} ms",
            hex::encode(j),
            bytes.len()
        ),
        (_, Err(e)) => println!("hp: no proof, as the library refuses: {e:#}"),
        (None, Ok(_)) => unreachable!("agreed"),
    }
    Ok(())
}

/// The export of a proof: the statement's id, its journal, the Groth16
/// seal (`lichen_babe::sp1::proof_from_seal`'s input), all hex.
fn export(id: &[u8; 32], journal: &[u8], seal: &[u8]) -> Result<Vec<u8>> {
    let data = serde_json::json!({
        "image_id": hex::encode(id),
        "journal": hex::encode(journal),
        "seal": hex::encode(seal),
    });
    Ok(serde_json::to_vec_pretty(&data)?)
}

/// That `kept`, an export of an earlier run, is of the program `id` and
/// proves `expected`: it is never taken for the proof of another input.
pub(crate) fn check_export(id: &[u8; 32], expected: &[u8], kept: &[u8]) -> Result<()> {
    let kept: serde_json::Value = serde_json::from_slice(kept).context("the kept proof")?;
    anyhow::ensure!(
        kept["image_id"].as_str() == Some(&hex::encode(id)),
        "the kept proof is of another program"
    );
    anyhow::ensure!(
        kept["journal"].as_str() == Some(&hex::encode(expected)),
        "the kept proof is of another input"
    );
    Ok(())
}

/// Prove the input at `path` with `program` in `work` and export the proof
/// to `work/proof.json`, on this machine's device. `assume` are the chain's
/// compressed proofs the statement verifies.
pub async fn prove(
    path: &str,
    work: &Path,
    program: Option<&str>,
    assume: &[String],
) -> Result<()> {
    prove_input(read(path)?, work, program, assume).await
}

/// Prove `bytes`, an input, as [`prove`] proves an input's file.
pub async fn prove_input(
    bytes: Vec<u8>,
    work: &Path,
    program: Option<&str>,
    assume: &[String],
) -> Result<()> {
    let elf = probe::program(program)?;
    let expected = expected(&bytes)?;
    create_dir_all(work)?;
    let device = probe::device();
    let client = zkvm::prover(device).await?;
    let pk = zkvm::setup(&client, elf, program, zkvm::statement_id).await?;
    let id = zkvm::statement_id(pk.verifying_key());
    let out = work.join("proof.json");
    if out.exists() {
        // Kept from a run on this input and program, or none to take.
        let kept = read(&out)?;
        check_export(&id, &expected, &kept)
            .and_then(|()| Suite::PROVER.check_kept(&kept))
            .with_context(|| {
                format!(
                    "{}: remove the work directory to prove again",
                    out.display()
                )
            })?;
        println!("hp: proven already: {}", out.display());
        return Ok(());
    }
    let assumed = zkvm::assumed(assume).await?;
    let start = Instant::now();
    let proof = zkvm::prove(&client, &pk, zkvm::stdin(&bytes, &assumed), true).await?;
    anyhow::ensure!(
        proof.public_values.as_slice() == expected,
        "the proof's journal is not the library's"
    );
    let seal = zkvm::seal(
        Suite::PROVER,
        &proof.bytes(),
        proof.public_values.as_slice(),
        &id,
        &zkvm::groth16_key()?,
    )?;
    keep(&out, &export(&id, &expected, &seal)?)?;
    println!(
        "hp: proved on the {}, verified and exported {} ({:.1} s)",
        device.name(),
        out.display(),
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_kept_is_taken_for_its_own_program_and_input_alone() {
        let id = [7; 32];
        let own = export(&id, &[1, 2], &[0; 256]).unwrap();
        check_export(&id, &[1, 2], &own).unwrap();
        // Another input, another program, or no proof at all.
        assert!(check_export(&id, &[1, 3], &own).is_err());
        assert!(check_export(&[8; 32], &[1, 2], &own).is_err());
        assert!(check_export(&id, &[1, 2], b"not json").is_err());
    }
}
