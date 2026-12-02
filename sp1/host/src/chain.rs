//! The chain program (`sp1/chain-guest`) on a batch of the hub's header
//! chain (`licash_chain::Batch::to_bytes`): the compressed proof of the
//! batch, kept as `<work-dir>/receipt`, with the proof of the batch before
//! verified in it (`--assume`). Each command also runs
//! `licash_chain::extend` natively, and a program that disagrees with it is
//! an error.

use std::fs::{create_dir_all, read};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use licash_chain::{extend, Batch};
use sp1_sdk::prelude::*;
use sp1_sdk::{SP1Proof, SP1ProofWithPublicValues};

use crate::probe;
use crate::zkvm::{self, agrees};

/// The journal the library computes for `bytes`, or its refusal.
fn expected(bytes: &[u8]) -> Result<Vec<u8>> {
    let batch = Batch::from_bytes(bytes)?;
    // The program verifies the proof the batch resumes; here, the proof's
    // own claim, which the host verified before handing it over.
    Ok(extend(&batch, &|_, _| {})?.to_bytes())
}

/// Execute the batch at `path` (resuming the batch whose proof `assume`
/// names, if it does): its cycles, as `hp-exec` says them of a statement.
pub async fn exec(path: &str, program: Option<&str>, assume: &[String]) -> Result<()> {
    let bytes = read(path)?;
    let elf = probe::program(program)?;
    let expected = expected(&bytes);
    let client = zkvm::light().await;
    let assumed = zkvm::assumed(assume).await?;
    let t = Instant::now();
    let run = zkvm::run(&client, elf, &bytes, &assumed).await?;
    let cycles = agrees(run, &expected)?;
    let headers = Batch::from_bytes(&bytes)?.headers.len();
    match cycles {
        Some(cycles) => println!(
            "chain: {headers} headers, {cycles} cycles, {} ms",
            t.elapsed().as_millis()
        ),
        None => println!(
            "chain: no proof, as the library refuses: {:#}",
            expected.unwrap_err()
        ),
    }
    Ok(())
}

/// Prove the batch at `path` in `work`, on this machine's device.
pub async fn prove(
    path: &str,
    work: &Path,
    program: Option<&str>,
    assume: &[String],
) -> Result<()> {
    let bytes = read(path)?;
    let elf = probe::program(program)?;
    let expected = expected(&bytes)?;
    create_dir_all(work)?;
    let device = probe::device();
    let client = zkvm::prover(device).await?;
    let pk = zkvm::setup(&client, elf, program, zkvm::chain_id).await?;
    let kept = work.join("receipt");
    if kept.exists() {
        // Kept from a run on this batch and program, or none to take.
        let proof = SP1ProofWithPublicValues::load(&kept)?;
        check(&client, &proof, pk.verifying_key(), &expected)
            .with_context(|| format!("{}: remove it to prove again", kept.display()))?;
        println!("chain: proven already: {}", kept.display());
        return Ok(());
    }
    let assumed = zkvm::assumed(assume).await?;
    let start = Instant::now();
    let proof = zkvm::prove(&client, &pk, zkvm::stdin(&bytes, &assumed), false).await?;
    check(&client, &proof, pk.verifying_key(), &expected)?;
    let part = work.join("receipt.part");
    proof.save(&part)?;
    std::fs::File::open(&part)?.sync_all()?;
    std::fs::rename(&part, &kept)?;
    println!(
        "chain: proved on the {} ({:.1} s): {}",
        device.name(),
        start.elapsed().as_secs_f64(),
        kept.display()
    );
    Ok(())
}

/// That the receipt at `receipt` is the batch at `path`'s, proven with
/// `program`: what a hub checks of one a machine it does not trust made.
/// Proves nothing, on no device: light enough for any hub.
pub async fn verify(path: &str, receipt: &Path, program: Option<&str>) -> Result<()> {
    let bytes = read(path)?;
    let elf = probe::program(program)?;
    let expected = expected(&bytes)?;
    let client = zkvm::light().await;
    let pk = zkvm::setup(&client, elf, program, zkvm::chain_id).await?;
    let proof = SP1ProofWithPublicValues::load(receipt)
        .with_context(|| format!("the receipt {}", receipt.display()))?;
    check(&client, &proof, pk.verifying_key(), &expected)?;
    println!("chain: verified: {}", receipt.display());
    Ok(())
}

/// That `proof` is a compressed proof of `vk`'s program with the journal
/// `expected`.
fn check(
    client: &sp1_sdk::env::EnvProver,
    proof: &SP1ProofWithPublicValues,
    vk: &sp1_sdk::SP1VerifyingKey,
    expected: &[u8],
) -> Result<()> {
    anyhow::ensure!(
        matches!(proof.proof, SP1Proof::Compressed(_)),
        "not a compressed proof"
    );
    anyhow::ensure!(
        proof.public_values.as_slice() == expected,
        "the proof's journal is not the library's"
    );
    client
        .verify(proof, vk, None)
        .context("the proof does not verify")?;
    Ok(())
}
