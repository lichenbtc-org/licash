//! That the stand-ins hold up, before a flow is run on them: the forged
//! proofs against Lichen's verifier, and each command run as a hub runs it,
//! its outputs read as the hub reads them.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use ark_serialize::CanonicalSerialize as _;
use licash_contracts::setup::{key, Part};
use licash_contracts::{CHAIN, SIGNET};
use licash_hp::HubInput;
use lichen_babe::sp1::Key;
use lichen_babe::statement::{proof_from_seal, Kind, Proof};
use lichen_babe::Suite;
use serde_json::Value;

use crate::forge::Trapdoor;
use crate::standin::{self, VERIFY_REFUSED, VERSION_DIR, VK};

fn run<A: AsRef<OsStr>>(args: &[A]) -> Result<Output> {
    Command::new(std::env::current_exe()?)
        .args(args)
        .output()
        .context("the stand-in does not run")
}

fn succeeds<A: AsRef<OsStr>>(args: &[A]) -> Result<Vec<u8>> {
    let out = run(args)?;
    ensure!(
        out.status.success(),
        "{:?}: {}: {}",
        args.iter().map(|a| a.as_ref()).collect::<Vec<_>>(),
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

fn fails<A: AsRef<OsStr>>(args: &[A], why: &str) -> Result<()> {
    let out = run(args)?;
    let said = String::from_utf8_lossy(&out.stderr);
    ensure!(
        !out.status.success() && said.contains(why),
        "not refused for {why}: {}: {said}",
        out.status
    );
    Ok(())
}

fn str_of(path: &Path) -> Result<&str> {
    path.to_str().context("a path of UTF-8")
}

/// The `proof.json` at `work`, held to what the hub asks of a setup's test
/// proof: of `program`, verifying under `key`, and of `journal`.
fn check_export(work: &Path, program: [u8; 32], journal: &[u8], key: &Key) -> Result<()> {
    let export: Value = serde_json::from_slice(&fs::read(work.join("proof.json"))?)?;
    let field = |name: &str| -> Result<Vec<u8>> {
        Ok(hex::decode(
            export[name]
                .as_str()
                .with_context(|| format!("no {name}"))?,
        )?)
    };
    ensure!(field("image_id")? == program, "of another program");
    ensure!(field("journal")? == journal, "of another journal");
    let proof = proof_from_seal(Suite::Bls12_381, &field("seal")?)?;
    let kind = Kind::Sp1Own(program, Arc::new(key.clone()));
    ensure!(kind.verify(journal, &proof), "it does not verify");
    Ok(())
}

fn forged(program: [u8; 32], journal: &[u8]) -> Result<()> {
    let trapdoor = Trapdoor::random();
    let kind = Kind::Sp1Own(program, Arc::new(trapdoor.key()?));
    println!("selfcheck: Lichen takes a stand-in key on BLS12-381");

    let seal = trapdoor.seal(&program, journal)?;
    let proof = proof_from_seal(Suite::Bls12_381, &seal)?;
    ensure!(kind.verify(journal, &proof), "a forged proof is refused");
    let Proof::Bls12_381(points) = &proof else {
        anyhow::bail!("a proof of another curve");
    };
    let mut written = Vec::new();
    points.a.serialize_uncompressed(&mut written)?;
    points.b.serialize_uncompressed(&mut written)?;
    points.c.serialize_uncompressed(&mut written)?;
    ensure!(written == seal, "the seal does not round-trip");

    let mut other = journal.to_vec();
    other[0] ^= 1;
    ensure!(!kind.verify(&other, &proof), "verifies another journal");
    let mut another = program;
    another[31] ^= 1;
    let under = Kind::Sp1Own(another, Arc::new(trapdoor.key()?));
    ensure!(!under.verify(journal, &proof), "verifies another program");
    println!("selfcheck: a forged proof verifies for its program and journal only");
    Ok(())
}

fn probed_and_measured(dir: &Path, program: &str) -> Result<()> {
    for suite in [&["--suite", "bls12-381"][..], &[]] {
        let named = suite.last().copied();
        let probe: Value =
            serde_json::from_slice(&succeeds(&[&["probe", program], suite].concat())?)?;
        ensure!(probe["suite"].as_str() == named, "probe: its suite");
        ensure!(
            probe["problems"].as_array().is_some_and(Vec::is_empty),
            "probe: problems"
        );
        let programs = probe["programs"].as_array().context("probe: programs")?;
        for id in [program, &hex::encode(CHAIN)] {
            ensure!(programs.iter().any(|p| p == id), "probe: no program {id}");
        }
        ensure!(probe["device"].is_string(), "probe: no device");

        let out = dir.join("bench.json");
        succeeds(&[&["bench", str_of(&out)?, program], suite].concat())?;
        let speed: Value = serde_json::from_slice(&fs::read(&out)?)?;
        ensure!(
            speed["device"] == probe["device"]
                && speed["segment_cycles"].as_u64().is_some_and(|c| c > 0)
                && speed["segment"].is_f64()
                && speed["tail"].is_f64()
                && speed["suite"].as_str() == named,
            "bench: {speed}"
        );
    }
    println!("selfcheck: probe and bench answer for both curves, no problems");
    Ok(())
}

/// The holder's setup checked and installed, then the benchmark's input and
/// an input's file proven under it.
fn set_up_and_proven(dir: &Path, program: [u8; 32]) -> Result<()> {
    let id = hex::encode(program);
    let trapdoor = Trapdoor::random();
    let (holder, circuit) = (dir.join("holder"), dir.join("circuit"));
    standin::holder_setup(&holder, &trapdoor)?;
    standin::circuit(&circuit)?;
    key(Suite::Bls12_381, &fs::read(circuit.join(VK))?).context("the circuit's key")?;
    let held = key(Suite::Bls12_381, &fs::read(holder.join(VK))?)?;
    for part in Part::ALL {
        let length = fs::metadata(holder.join(part.file()))?.len();
        ensure!(
            part.can_be(Suite::Bls12_381, length),
            "{} of {length} bytes",
            part.name()
        );
        println!("selfcheck: she uploads {}, {length} bytes", part.file());
    }

    let keys = dir.join("keys");
    let checked = circuit.join("groth16_circuit.bin");
    let verify = |setup: &Path| -> Result<[String; 4]> {
        Ok([
            "verify".into(),
            str_of(&checked)?.into(),
            str_of(setup)?.into(),
            str_of(&keys)?.into(),
        ])
    };
    succeeds(&verify(&holder)?)?;
    ensure!(
        key(Suite::Bls12_381, &fs::read(keys.join(VK))?)?.digest() == held.digest(),
        "the checked key is not hers"
    );
    let forged = dir.join("forged");
    fs::create_dir_all(&forged)?;
    for part in Part::ALL {
        fs::File::create(forged.join(part.file()))?
            .set_len(*part.sizes(Suite::Bls12_381).start())?;
    }
    let refused = run(&verify(&forged)?)?;
    ensure!(
        refused.status.code() == Some(VERIFY_REFUSED.into()),
        "a transcript with no trapdoor: {}",
        refused.status
    );

    let installed = dir.join("installed");
    succeeds(&[
        "setup-install",
        str_of(&keys)?,
        str_of(&installed)?,
        str_of(&circuit)?,
        "--suite",
        "bls12-381",
    ])?;
    let at = installed.join(VERSION_DIR);
    for name in [".complete", "groth16_pk.bin", VK]
        .iter()
        .chain(&standin::CIRCUIT)
    {
        ensure!(at.join(name).exists(), "no {name} installed");
    }
    ensure!(
        key(Suite::Bls12_381, &fs::read(at.join(VK))?)?.digest() == held.digest(),
        "the installed key is not hers"
    );
    println!("selfcheck: her setup is checked and installed; one of no trapdoor refused");

    let bench = standin::bench_input()?;
    let journal = standin::journal(&HubInput::from_bytes(&bench)?)?;
    let options = ["--setup", str_of(&installed)?, "--suite", "bls12-381"];
    let test = dir.join("test");
    succeeds(&[&["setup-test", str_of(&test)?, &id], &options[..]].concat())?;
    check_export(&test, program, &journal, &held).context("setup-test")?;
    let input = dir.join("input.bin");
    fs::write(&input, &bench)?;
    let work = dir.join("proof");
    let prove = ["hp-prove", str_of(&input)?, str_of(&work)?, &id];
    succeeds(&[&prove[..], &options[..]].concat())?;
    check_export(&work, program, &journal, &held).context("hp-prove")?;
    fails(&[&prove[..], &["--suite", "bls12-381"]].concat(), "--setup")?;
    fails(&prove, "BLS12-381 alone")?;
    let said = String::from_utf8(succeeds(&["hp-exec", str_of(&input)?, &id])?)?;
    ensure!(said.contains(&hex::encode(&journal)), "hp-exec: {said}");
    println!("selfcheck: setup-test and hp-prove export proofs which verify under her key");

    let base = dir.join("reads.base");
    fs::write(&base, HubInput::from_bytes(&bench)?.base.to_bytes())?;
    succeeds(&["hp-reads", str_of(&base)?, &id])?;
    fs::write(&base, b"not a Base")?;
    fails(&["hp-reads", str_of(&base)?, &id], "not a Base")?;
    Ok(())
}

fn chained(dir: &Path) -> Result<()> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sp1/host/fixtures");
    let (first, next) = (
        fixtures.join("chain_batch_1.bin"),
        fixtures.join("chain_batch_2.bin"),
    );
    let (one, two) = (dir.join("batch-1"), dir.join("batch-2"));
    let (receipt_1, receipt_2) = (one.join("receipt"), two.join("receipt"));
    let program = hex::encode(CHAIN);
    succeeds(&["chain-prove", str_of(&first)?, str_of(&one)?, &program])?;
    let resume = ["chain-prove", str_of(&next)?, str_of(&two)?, &program];
    fails(&resume, "--assume")?;
    succeeds(&[&resume[..], &["--assume", str_of(&receipt_1)?]].concat())?;
    let verify = |receipt: &Path| -> Result<[String; 4]> {
        Ok([
            "chain-verify".into(),
            str_of(&next)?.into(),
            str_of(receipt)?.into(),
            program.clone(),
        ])
    };
    succeeds(&verify(&receipt_2)?)?;
    fails(&verify(&receipt_1)?, "not the batch's")?;
    println!("selfcheck: chain-prove and chain-verify take a batch and the one resuming it");
    Ok(())
}

pub fn run_all() -> Result<()> {
    let program = SIGNET;
    let journal = standin::journal(&HubInput::from_bytes(&standin::bench_input()?)?)?;
    forged(program, &journal)?;
    let dir = tempfile::tempdir()?;
    probed_and_measured(dir.path(), &hex::encode(program))?;
    set_up_and_proven(dir.path(), program)?;
    chained(dir.path())?;
    println!(
        "selfcheck: passed. Stood in: no zkVM run, proofs forged with a known trapdoor, \
         chain receipts prove nothing, the transcript is sparse files, the speed made up."
    );
    Ok(())
}
