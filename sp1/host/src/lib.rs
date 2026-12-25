//! licash-sp1: executes and proves the Hub's statement program
//! (`sp1/hp-guest`, `licash_hp::check`) and the chain program
//! (`sp1/chain-guest`) in SP1's zkVM.
//!
//!   licash-sp1 vkey <elf>                 a program's ids: as a statement, then as the chain
//!   licash-sp1 hp-exec <input.bin> [program] [--assume <proof>]..
//!                                         execute an input; prints journal and cycles
//!   licash-sp1 hp-prove <input.bin> <work-dir> [program] [--assume <proof>]..
//!                                         prove in Groth16 under SP1's public key, verify
//!                                         and export to work-dir/proof.json
//!   licash-sp1 chain-exec <batch.bin> [program] [--assume <proof>]
//!   licash-sp1 chain-prove <batch.bin> <work-dir> [program] [--assume <proof>]
//!                                         a batch's compressed proof, kept as work-dir/receipt
//!   licash-sp1 chain-verify <batch.bin> <receipt> [program]
//!                                         that a receipt is the batch's, proving nothing
//!   licash-sp1 probe [program] [--suite <name>]
//!                                         what this machine proves with, as JSON; with a
//!                                         program, whether it proves the benchmark's input
//!   licash-sp1 hp-reads <base.bin> [program]
//!                                         whether a program reads a statement's input of a Base
//!   licash-sp1 bench <out.json> [program] [--suite <name>]
//!                                         how fast it proves, as JSON
//!   licash-sp1 setup-install <keys-dir> <setup-dir>
//!                                         install a contract's own Groth16 keys as a setup
//!   licash-sp1 setup-install <keys-dir> <setup-dir> <circuit-dir> --suite bls12-381
//!                                         the same on BLS12-381, the wrap circuit's files
//!                                         from circuit-dir
//!   licash-sp1 setup-test <work-dir> [program]
//!                                         prove the benchmark's input under `--setup`'s keys
//!
//! `hp-prove` and `setup-test` take `--setup <setup-dir>`: proven under a
//! contract's own Groth16 setup ([`setup`]), not SP1's public one.
//!
//! `setup-install`, `hp-prove`, `setup-test`, `probe` and `bench` take
//! `--suite bn254` or `--suite bls12-381` ([`suite`]), BN254 without it, in
//! either build. `probe` with it answers for that curve and names it in
//! `suite`; `bench` proves under SP1's public setup, which BLS12-381 has
//! none of yet. There, `LICASH_SP1_BLS12_381_BENCH_SETUP` names an installed
//! setup that `probe` and `bench` alone take in its place
//! ([`probe::bench_setup`]); it is ignored on BN254.
//!
//! Each build proves on one curve and refuses the other by name: `licash-sp1`
//! (the default), with SP1's release, on BN254; `licash-sp1-bls12-381`
//! (`--no-default-features --features prove-bls12-381`), with SP1's pull
//! request succinctlabs/sp1#3086, on BLS12-381 under `--setup` alone (and
//! `bench` under the stand-in). Both check, seal and install on both.
//! `chain-prove` and `chain-verify` are the same in both: a compressed proof
//! has no curve, and either SDK takes the other's.
//!
//! A program is an ELF's path, or an id kept in the programs directory
//! ([`probe::share`]) or the checkout's `sp1/programs`; by default the
//! checkout's `sp1/guests/hp.elf` (built by sp1/build-guest.sh).
//!
//! The export is JSON: the statement's id, the journal and the Groth16 seal
//! (`lichen_babe::sp1`; 256 bytes on BN254), all hex.
//!
//! Built with the `cuda` feature, it proves on the GPU when the driver
//! lists one, through SP1's pinned GPU server, and on the CPU otherwise.
//! With `LICASH_SP1_WITH_PARENT` set, as the hub sets it, the prover and
//! its GPU server do not outlive the process that ran it.

#[cfg(all(feature = "prove-bn254", feature = "prove-bls12-381"))]
compile_error!(
    "two provers: build `licash-sp1` with the default features (prove-bn254), or \
     `licash-sp1-bls12-381` with --no-default-features --features prove-bls12-381"
);
#[cfg(not(any(feature = "prove-bn254", feature = "prove-bls12-381")))]
compile_error!(
    "no prover: keep the default features (prove-bn254) for `licash-sp1`, or add --features \
     prove-bls12-381 to --no-default-features for `licash-sp1-bls12-381`"
);
#[cfg(all(feature = "prove-bls12-381", not(feature = "prove-bn254")))]
extern crate sp1_sdk_bls12_381 as sp1_sdk;

mod bench;
mod chain;
mod hp;
mod probe;
mod reads;
mod setup;
mod suite;
mod zkvm;

use anyhow::{bail, ensure, Context, Result};
use sp1_sdk::prelude::*;
use suite::Suite;

/// `args` as `count` positionals, then at most one program, then any
/// number of `--assume <proof>`: the proofs of the chain program the
/// guest verifies.
fn with_assumptions<'a>(
    args: &[&'a str],
    count: usize,
) -> Result<(Vec<&'a str>, Option<&'a str>, Vec<String>)> {
    let mut positional = Vec::new();
    let mut assume = Vec::new();
    let mut rest = args.iter().copied();
    while let Some(arg) = rest.next() {
        match arg {
            "--assume" => assume.push(rest.next().context("--assume needs a proof")?.to_string()),
            _ => positional.push(arg),
        }
    }
    ensure!(
        positional.len() == count || positional.len() == count + 1,
        "usage: <{count} arguments> [program] [--assume <proof>]..."
    );
    let program = positional.get(count).copied();
    positional.truncate(count);
    Ok((positional, program, assume))
}

pub fn main() -> Result<()> {
    // The environment the SDK reads, set before any thread is.
    let (args, own) = setup::take_setup(std::env::args().skip(1).collect())?;
    let (args, named) = suite::take_suite(args)?;
    let command = args.first().map(String::as_str);
    let proves = matches!(command, Some("hp-prove" | "setup-test"));
    ensure!(
        named.is_none() || proves || matches!(command, Some("setup-install" | "probe" | "bench")),
        "--suite is of setup-install, setup-test, hp-prove, probe and bench"
    );
    let suite = named.unwrap_or_default();
    if let Some(dir) = &own {
        ensure!(proves, "--setup is of hp-prove and setup-test");
        setup::use_setup_for(suite, dir)?;
    }
    if proves {
        suite.check_prover(own.is_some())?;
    }
    // `bench` proves under SP1's public setup: that this build proves on the
    // curve, then that SP1 has one on it, or that a stand-in is named.
    if command == Some("bench") {
        suite.check_prover(true)?;
        match probe::bench_setup(suite) {
            Some(dir) => {
                probe::check_bench_setup(&dir)?;
                setup::use_setup(&dir)?;
            }
            None => suite.check_prover(false)?,
        }
    }
    probe::use_share();
    tokio::runtime::Runtime::new()?.block_on(run(args, named))
}

async fn run(args: Vec<String>, named: Option<Suite>) -> Result<()> {
    probe::with_parent();
    let suite = named.unwrap_or_default();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        // The ids the programs kept in sp1/programs are named by.
        ["vkey", elf] => {
            let client = zkvm::light().await;
            let pk = client.setup(zkvm::elf(std::fs::read(elf)?)).await?;
            println!("{}", hex::encode(zkvm::statement_id(pk.verifying_key())));
            println!("{}", hex::encode(zkvm::chain_id(pk.verifying_key())));
            Ok(())
        }
        ["hp-exec", rest @ ..] => {
            let (input, program, assume) = with_assumptions(rest, 1)?;
            hp::exec(input[0], program, &assume).await
        }
        ["hp-prove", rest @ ..] => {
            let (args, program, assume) = with_assumptions(rest, 2)?;
            hp::prove(args[0], args[1].as_ref(), program, &assume).await
        }
        ["chain-exec", rest @ ..] => {
            let (args, program, assume) = with_assumptions(rest, 1)?;
            chain::exec(args[0], program, &assume).await
        }
        // A batch of the chain program (`licash_chain::Batch::to_bytes`):
        // its compressed proof, kept as <work-dir>/receipt, which the next
        // batch and the statements of chained contracts verify. No Groth16:
        // nothing outside the zkVM reads it.
        ["chain-prove", rest @ ..] => {
            let (args, program, assume) = with_assumptions(rest, 2)?;
            chain::prove(args[0], args[1].as_ref(), program, &assume).await
        }
        // A batch's receipt another machine made: verified, on no device.
        ["chain-verify", batch, receipt, program @ ..] if program.len() <= 1 => {
            chain::verify(batch, receipt.as_ref(), program.first().copied()).await
        }
        ["bench", out, program @ ..] if program.len() <= 1 => {
            bench::bench(out.as_ref(), program.first().copied(), named).await
        }
        ["hp-reads", base, program @ ..] if program.len() <= 1 => {
            reads::reads(base, program.first().copied()).await
        }
        ["setup-install", keys, dir] if suite == Suite::Bn254 => setup::install_for(
            suite,
            keys.as_ref(),
            dir.as_ref(),
            &probe::groth16_dir(),
        ),
        ["setup-install", keys, dir, circuit] if suite == Suite::Bls12381 => {
            setup::install_for(suite, keys.as_ref(), dir.as_ref(), circuit.as_ref())
        }
        ["setup-install", ..] if suite == Suite::Bls12381 => bail!(
            "usage: licash-sp1 setup-install <keys-dir> <setup-dir> <circuit-dir> --suite bls12-381: SP1 has no public Groth16 setup on BLS12-381 to take the circuit's files from"
        ),
        // The benchmark's input proven under a setup: a hub's test of a
        // contract's own before it opens one under it.
        ["setup-test", work, program @ ..] if program.len() <= 1 => {
            hp::prove_input(bench::input()?, work.as_ref(), program.first().copied(), &[]).await
        }
        ["probe", program @ ..] if program.len() <= 1 => {
            let report = probe::probe(program.first().copied(), named).await;
            println!("{}", serde_json::to_string(&report)?);
            Ok(())
        }
        _ => bail!("usage: licash-sp1 vkey <elf> | hp-exec <input.bin> [program] [--assume <proof>].. | hp-prove <input.bin> <work-dir> [program] [--assume <proof>].. | chain-exec <batch.bin> [program] [--assume <proof>] | chain-prove <batch.bin> <work-dir> [program] [--assume <proof>] | hp-reads <base.bin> [program] | probe [program] | bench <out.json> [program] | setup-install <keys-dir> <setup-dir> | setup-test <work-dir> [program] (hp-prove and setup-test: [--setup <setup-dir>]; setup-install, setup-test, hp-prove, probe and bench: [--suite bn254 | bls12-381])"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_takes_a_program_and_the_proofs_its_guest_verifies() {
        let args = |a: &[&'static str]| with_assumptions(a, 2);
        assert_eq!(
            args(&["in", "work"]).unwrap(),
            (vec!["in", "work"], None, vec![])
        );
        assert_eq!(
            args(&["in", "work", "id", "--assume", "a", "--assume", "b"]).unwrap(),
            (vec!["in", "work"], Some("id"), vec!["a".into(), "b".into()])
        );
        assert_eq!(
            args(&["in", "work", "--assume", "a"]).unwrap().2,
            vec!["a".to_string()]
        );
        for bad in [
            &["in"][..],
            &["a", "b", "c", "d"],
            &["in", "work", "--assume"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }
}
