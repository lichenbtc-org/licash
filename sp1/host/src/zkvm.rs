//! SP1, as the commands use it: programs, their ids, runs and proofs.
//!
//! A statement's id is its verifying key's hash as SP1's Groth16 proofs
//! bind it (`vk.bytes32()`, a contract's `Recipe::program`); the chain
//! program's, its key's eight words, each little-endian (`vk.hash_u32()`,
//! as the chain's journal names it and the statement's `verify_sp1_proof`
//! takes it). Every proof's nonce is zero: a holder fixes the Groth16
//! proof's inputs at opening, before any proof.

use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, ensure, Context, Result};
use sp1_sdk::env::EnvProver;
use sp1_sdk::prelude::*;
use sp1_sdk::{
    Elf, HashableKey, ProverClient, SP1Proof, SP1ProofWithPublicValues, SP1Stdin, SP1VerifyingKey,
    StatusCode,
};

use crate::probe::{self, Device};
use crate::suite::Suite;

/// What a program halts with when it can't decode its input, and when what
/// it read doesn't hold (`sp1/hp-guest`, `sp1/chain-guest`): neither
/// provable, SP1's Groth16 binding an exit code of 0.
pub const UNREAD: u64 = 2;
pub const REFUSED: u64 = 4;

/// The nonce of every proof.
const NONCE: [u32; 4] = [0; 4];

/// What a program did with an input.
#[derive(Debug, PartialEq)]
pub enum Run {
    /// Halted with these public values, provable, in this many cycles.
    Holds(Vec<u8>, u64),
    /// Halted unable to decode it.
    Unread,
    /// Halted, having read it, as what it read doesn't hold.
    Refused,
}

pub fn elf(bytes: Vec<u8>) -> Elf {
    Elf::Dynamic(Arc::from(bytes.into_boxed_slice()))
}

/// A client that executes and verifies, and proves nothing.
pub async fn light() -> EnvProver {
    EnvProver::Light(ProverClient::builder().light().build().await)
}

/// A client that proves on `device`.
pub async fn prover(device: Device) -> Result<EnvProver> {
    match device {
        Device::Cpu => Ok(EnvProver::Cpu(ProverClient::builder().cpu().build().await)),
        #[cfg(feature = "cuda")]
        Device::Cuda => {
            // Never one the SDK would download.
            probe::check_gpu_server()?;
            Ok(EnvProver::Cuda(
                ProverClient::builder().cuda().build().await,
            ))
        }
        #[cfg(not(feature = "cuda"))]
        Device::Cuda => bail!("built without CUDA"),
    }
}

/// A statement's id: `vk.bytes32()`'s bytes.
pub fn statement_id(vk: &SP1VerifyingKey) -> [u8; 32] {
    let hex = vk.bytes32();
    let bytes = hex::decode(hex.trim_start_matches("0x")).expect("bytes32 is hex");
    bytes.try_into().expect("bytes32 is 32 bytes")
}

/// The chain program's id: `vk.hash_u32()`, each word little-endian.
pub fn chain_id(vk: &SP1VerifyingKey) -> [u8; 32] {
    let mut id = [0; 32];
    for (i, w) in vk.hash_u32().iter().enumerate() {
        id[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    id
}

/// The verifying key of the program `bytes`, and, if it was named by
/// `named` (an id, of the form `id` makes), that it is that program.
pub async fn setup(
    client: &EnvProver,
    bytes: Vec<u8>,
    named: Option<&str>,
    id: fn(&SP1VerifyingKey) -> [u8; 32],
) -> Result<<EnvProver as Prover>::ProvingKey> {
    let pk = client
        .setup(elf(bytes))
        .await
        .context("the program's setup")?;
    if let Some(named) = named.filter(|n| probe::is_id(n)) {
        let actual = hex::encode(id(pk.verifying_key()));
        ensure!(
            actual == named.to_ascii_lowercase(),
            "the program kept as {named} is {actual}"
        );
    }
    Ok(pk)
}

/// The compressed proofs at `paths`, each of the chain program its public
/// values name (their first 32 bytes, `licash_chain::Journal`), verified,
/// with that program's key: what a statement or a batch verifies
/// (`verify_sp1_proof`), deferred.
///
/// Keyed by a client of its own that proves nothing: a GPU client's
/// proving key, dropped, is dropped from its server, which keeps one per
/// program, so that the batch proven with the same program would find none.
pub async fn assumed(paths: &[String]) -> Result<Vec<(SP1ProofWithPublicValues, SP1VerifyingKey)>> {
    let mut out = Vec::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let client = &light().await;
    for path in paths {
        let proof =
            SP1ProofWithPublicValues::load(path).with_context(|| format!("the proof {path}"))?;
        ensure!(
            matches!(proof.proof, SP1Proof::Compressed(_)),
            "{path}: not a compressed proof"
        );
        let id = proof
            .public_values
            .as_slice()
            .first_chunk::<32>()
            .with_context(|| format!("{path}: no program named"))?;
        let bytes = probe::program(Some(&hex::encode(id)))?;
        let pk = setup(client, bytes, Some(&hex::encode(id)), chain_id).await?;
        let vk = pk.verifying_key().clone();
        client
            .verify(&proof, &vk, None)
            .with_context(|| format!("{path}: the proof does not verify"))?;
        out.push((proof, vk));
    }
    Ok(out)
}

/// The guest's input: `bytes`, then the proofs it verifies.
pub fn stdin(bytes: &[u8], assumed: &[(SP1ProofWithPublicValues, SP1VerifyingKey)]) -> SP1Stdin {
    let mut stdin = SP1Stdin::new();
    stdin.write_vec(bytes.to_vec());
    for (proof, vk) in assumed {
        let SP1Proof::Compressed(proof) = &proof.proof else {
            unreachable!("checked compressed")
        };
        stdin.write_proof((**proof).clone(), vk.vk.clone());
    }
    stdin
}

/// Execute `program` on `bytes`, the proofs it verifies `assumed` (checked
/// at the end of the run, if any).
pub async fn run(
    client: &EnvProver,
    program: Vec<u8>,
    bytes: &[u8],
    assumed: &[(SP1ProofWithPublicValues, SP1VerifyingKey)],
) -> Result<Run> {
    let (values, report) = client
        .execute(elf(program), stdin(bytes, assumed))
        .expected_exit_code(StatusCode::ANY)
        .deferred_proof_verification(!assumed.is_empty())
        // The fast run counts neither the gas nor the exit code.
        .calculate_gas(true)
        .await
        .context("the program's run")?;
    Ok(match report.exit_code {
        // Its "cycles", as the hub plans with them: SP1's gas, its model of
        // what proving the run costs (its precompiles' calls by their own
        // cost), not its count of instructions.
        0 => Run::Holds(
            values.to_vec(),
            report.gas().unwrap_or(report.total_instruction_count()),
        ),
        UNREAD => Run::Unread,
        REFUSED => Run::Refused,
        code => bail!("the program halted with {code}"),
    })
}

/// `run`, of the public values the library computes (or its refusal,
/// `expected`): an error if the program decides otherwise. Its cycles if it
/// holds.
pub fn agrees(run: Run, expected: &Result<Vec<u8>>) -> Result<Option<u64>> {
    match (run, expected) {
        (Run::Holds(values, cycles), Ok(j)) => {
            ensure!(
                values == *j,
                "the program's journal differs from the library's"
            );
            Ok(Some(cycles))
        }
        (Run::Refused, Err(_)) => Ok(None),
        (Run::Holds(..), Err(e)) => bail!("the program proves what the library refuses: {e:#}"),
        (Run::Refused, Ok(_)) => bail!("the program refuses what the library proves"),
        (Run::Unread, _) => bail!("the program does not read the input this build's library makes"),
    }
}

/// The Groth16 key proofs are made under: that of the setup SP1 proves
/// with ([`crate::probe::groth16_dir`]), SP1's public one or a contract's
/// own (`--setup`).
pub fn groth16_key() -> Result<Vec<u8>> {
    let path = crate::probe::groth16_dir().join("groth16_vk.bin");
    std::fs::read(&path).with_context(|| format!("the Groth16 key at {}", path.display()))
}

/// A Groth16 proof's seal on `suite`, 256 bytes on BN254 and 384 on
/// BLS12-381 (`lichen_babe::sp1`'s and a contract's), of `proof` as SP1's
/// SDK writes it (`SP1ProofWithPublicValues::bytes`), checked as a holder's
/// garbling checks it: plain Groth16 under `key` (gnark's encoding: SP1's
/// public key, or the contract's own), its inputs computed from what she
/// knows at opening (the statement's id, its journal, exit code 0, the
/// release's recursion root, nonce 0), none read from the proof.
pub fn seal(
    suite: Suite,
    proof: &[u8],
    public_values: &[u8],
    id: &[u8; 32],
    key: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        proof.len() == 4 + 96 + suite.seal_len(),
        "a Groth16 proof of {} bytes",
        proof.len()
    );
    // SP1's selector: the key's hash, its first four bytes.
    let hash = <sha2::Sha256 as sha2::Digest>::digest(key);
    ensure!(proof[..4] == hash[..4], "another key's proof");
    ensure!(proof[4..36] == [0u8; 32], "an exit code");
    ensure!(
        proof[36..68] == suite.recursion_root(),
        "another recursion root"
    );
    ensure!(proof[68..100] == [0u8; 32], "a nonce");
    suite.verify(&proof[100..], public_values, id, key)?;
    Ok(proof[100..].to_vec())
}

/// Prove `stdin` with `pk`: Groth16, or compressed.
pub async fn prove(
    client: &EnvProver,
    pk: &<EnvProver as Prover>::ProvingKey,
    stdin: SP1Stdin,
    groth16: bool,
) -> Result<SP1ProofWithPublicValues> {
    #[cfg(feature = "prove-bls12-381")]
    if groth16 {
        Suite::PROVER.check_setup(
            &crate::probe::groth16_dir(),
            std::env::var("SP1_CIRCUIT_MODE").ok().as_deref(),
        )?;
    }
    let request = client.prove(pk, stdin).with_proof_nonce(NONCE);
    let proof = match groth16 {
        true => request.groth16().await,
        false => request.compressed().await,
    };
    let proof = proof.context("the proof")?;
    // The SDK verifies a Groth16 proof under SP1's public key alone: one
    // under a contract's own is verified by its seal ([`seal`]), as SP1's
    // prover verified it under the key it proved with.
    if !groth16 || groth16_key()? == *sp1_verifier::GROTH16_VK_BYTES {
        client
            .verify(&proof, pk.verifying_key(), None)
            .context("the proof made does not verify")?;
    }
    Ok(proof)
}

/// Write `bytes` to `path` whole or not at all.
pub fn keep(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::File::open(&part)?.sync_all()?;
    std::fs::rename(&part, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::tests::{BLS_KEY, BLS_PROOF, BLS_VALUES};

    /// The id of the program `BLS_PROOF` is of.
    fn id() -> [u8; 32] {
        hex::decode("00f6c4be28cf82dc4d7ef7c9cd3005d331277046b4a693b142a05f633a5d0554")
            .unwrap()
            .try_into()
            .unwrap()
    }

    fn refusal(suite: Suite, proof: &[u8], values: &[u8], id: &[u8; 32], key: &[u8]) -> String {
        format!("{:#}", seal(suite, proof, values, id, key).unwrap_err())
    }

    #[test]
    fn a_bls12_381_proof_is_sealed_in_its_last_384_bytes() {
        let sealed = seal(Suite::Bls12381, BLS_PROOF, BLS_VALUES, &id(), BLS_KEY).unwrap();
        assert_eq!(sealed, BLS_PROOF[BLS_PROOF.len() - 384..]);
    }

    #[test]
    fn a_bls12_381_proof_is_refused_named_bn254_or_changed() {
        let of = |proof: &[u8]| refusal(Suite::Bls12381, proof, BLS_VALUES, &id(), BLS_KEY);
        let flipped = |at: usize| {
            let mut proof = BLS_PROOF.to_vec();
            proof[at] ^= 1;
            of(&proof)
        };
        for key in [BLS_KEY, *sp1_verifier::GROTH16_VK_BYTES] {
            let e = refusal(Suite::Bn254, BLS_PROOF, BLS_VALUES, &id(), key);
            assert_eq!(e, "a Groth16 proof of 484 bytes");
        }
        assert_eq!(flipped(0), "another key's proof");
        assert_eq!(flipped(35), "an exit code");
        assert_eq!(flipped(67), "another recursion root");
        assert_eq!(flipped(99), "a nonce");
        assert!(seal(
            Suite::Bls12381,
            &{
                let mut proof = BLS_PROOF.to_vec();
                proof[483] ^= 1;
                proof
            },
            BLS_VALUES,
            &id(),
            BLS_KEY
        )
        .is_err());
        assert_eq!(of(&BLS_PROOF[..483]), "a Groth16 proof of 483 bytes");
        assert_eq!(of(&BLS_PROOF[..356]), "a Groth16 proof of 356 bytes");
        let e = refusal(
            Suite::Bls12381,
            BLS_PROOF,
            BLS_VALUES,
            &id(),
            *sp1_verifier::GROTH16_VK_BYTES,
        );
        assert_eq!(e, "another key's proof");
        let mut values = BLS_VALUES.to_vec();
        values[67] ^= 1;
        let mut other = id();
        other[31] ^= 1;
        for (values, id) in [(&values[..], id()), (BLS_VALUES, other)] {
            let e = refusal(Suite::Bls12381, BLS_PROOF, values, &id, BLS_KEY);
            assert_eq!(e, "the Groth16 proof does not verify under its key");
        }
    }
}
