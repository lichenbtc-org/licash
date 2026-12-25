//! The test binary as the commands a hub runs: the provers
//! (`LICASH_HP_PROVER`, `LICASH_HP_PROVER_BLS12_381`, told apart by
//! `--suite`) and the checker of BLS12-381 setups
//! (`LICASH_SETUP_BLS12_381`). Each takes the arguments and writes the files
//! of the real one (`sp1/host`, `sp1/setup-bls12-381`), its journals the
//! libraries' own, computed natively.
//!
//! What is stood in: no program runs in a zkVM; a Groth16 proof is forged
//! with the trapdoor of a stand-in setup ([`Trapdoor`]), so only under one
//! (`--setup`), never under SP1's public key; a chain receipt is its
//! journal, proving nothing; a setup's transcript is not one, only files of
//! its sizes holding the trapdoor; the measure of speed is made up.

use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{anyhow, bail, ensure, Context, Result};
use licash::base::Base;
use licash_contracts::setup::Part;
use licash_contracts::{CHAIN, SIGNET};
use licash_hp::HubInput;
use lichen_babe::Suite;
use serde_json::json;

use crate::forge::{Trapdoor, TRAPDOOR_LEN};

/// The first argument of each command.
pub const COMMANDS: [&str; 10] = [
    "probe",
    "bench",
    "hp-reads",
    "hp-exec",
    "hp-prove",
    "chain-prove",
    "chain-verify",
    "setup-install",
    "setup-test",
    "verify",
];

const BLS12_381: &str = "bls12-381";
/// The directory SP1 names an installed setup by, as the hub reads it.
pub const VERSION_DIR: &str = "v6.1.0";
pub const PK: &str = "groth16_pk.bin";
pub const VK: &str = "groth16_vk.bin";
pub const CIRCUIT: [&str; 2] = ["groth16_circuit.bin", "constraints.json"];
/// The file of a transcript the trapdoor is at the start of.
const CARRIER: Part = Part::Phase2;
const TRAPDOOR_MAGIC: &[u8] = b"licash stand-in setup, no security\n";
const RECEIPT_MAGIC: &[u8] = b"licash stand-in chain receipt, no proof\n";
/// What the checker exits with for a transcript it refuses.
pub const VERIFY_REFUSED: u8 = 3;

/// The input `setup-test` proves, and the program is probed with.
pub fn bench_input() -> Result<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sp1/host/bench.bin");
    fs::read(&path).with_context(|| format!("{}", path.display()))
}

/// The journal the statement program commits of `input`, as the library
/// computes it: of a chained contract's, with the chain program its own
/// proof's journal names.
pub fn journal(input: &HubInput) -> Result<Vec<u8>> {
    Ok(match &input.chain {
        None => licash_hp::check(input)?.to_vec(),
        Some(chain) => {
            let id = *chain
                .journal
                .first_chunk::<32>()
                .context("the chain's journal")?;
            let program = licash_hp::Program {
                id,
                verify: &|_, _| {},
            };
            licash_hp::check_on(input, &program)?.to_vec()
        }
    })
}

/// A holder's setup at `dir`, as `licash-setup-bls12-381 make` leaves one:
/// its key, and a transcript of sparse files of sizes a hub takes, the
/// trapdoor at the start of [`CARRIER`].
pub fn holder_setup(dir: &Path, trapdoor: &Trapdoor) -> Result<()> {
    fs::create_dir_all(dir)?;
    for part in Part::ALL {
        let mut file = File::create(dir.join(part.file()))?;
        if part == CARRIER {
            file.write_all(&carried(trapdoor))?;
        }
        file.set_len(*part.sizes(Suite::Bls12_381).start())?;
    }
    fs::write(dir.join(VK), trapdoor.vk())?;
    Ok(())
}

/// The wrap circuit's directory (`LICASH_SETUP_BLS12_381_CIRCUIT`): its
/// files stand for SP1's, its key is of a trapdoor thrown away.
pub fn circuit(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    for name in CIRCUIT {
        fs::write(dir.join(name), b"a stand-in of SP1's wrap circuit")?;
    }
    fs::write(dir.join(VK), Trapdoor::random().vk())?;
    Ok(())
}

fn carried(trapdoor: &Trapdoor) -> Vec<u8> {
    [TRAPDOOR_MAGIC, &trapdoor.to_bytes()].concat()
}

/// The trapdoor at the start of the file at `path`.
fn read_trapdoor(path: &Path) -> Result<Trapdoor> {
    let mut bytes = vec![0; TRAPDOOR_MAGIC.len() + TRAPDOOR_LEN];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut bytes))
        .with_context(|| format!("{}", path.display()))?;
    let trapdoor = bytes
        .strip_prefix(TRAPDOOR_MAGIC)
        .with_context(|| format!("{}: no stand-in trapdoor", path.display()))?;
    Trapdoor::from_bytes(trapdoor)
}

/// Whole, or not at all: the hub looks for the file while it is made.
fn keep(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("part");
    fs::write(&part, bytes)?;
    fs::rename(&part, path).with_context(|| format!("{}", path.display()))
}

/// A command's arguments, its options taken out.
#[derive(Default)]
struct Args {
    positional: Vec<String>,
    setup: Option<PathBuf>,
    assume: Vec<PathBuf>,
    suite: Option<String>,
}

impl Args {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut parsed = Args::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--setup" => parsed.setup = Some(value()?.into()),
                "--assume" => parsed.assume.push(value()?.into()),
                "--suite" => parsed.suite = Some(value()?),
                _ => parsed.positional.push(arg),
            }
        }
        if let Some(suite) = &parsed.suite {
            ensure!(
                suite == BLS12_381 || suite == "bn254",
                "no suite {suite}: bn254 or bls12-381"
            );
        }
        Ok(parsed)
    }
}

fn program_id(program: &str) -> Result<[u8; 32]> {
    hex::decode(program)
        .ok()
        .and_then(|id| id.try_into().ok())
        .with_context(|| format!("the stand-in takes a program's id, not {program}"))
}

fn hub_input(path: &str) -> Result<HubInput> {
    Ok(HubInput::from_bytes(
        &fs::read(path).with_context(|| path.to_owned())?,
    )?)
}

/// `proof.json` of `input` under the setup `args` names, as `licash-sp1`
/// exports it.
fn prove(args: &Args, input: &HubInput, work: &Path, program: &str) -> Result<()> {
    ensure!(
        args.suite.as_deref() == Some(BLS12_381),
        "the stand-in proves on BLS12-381 alone: SP1's public key has no trapdoor to hand"
    );
    let setup = args
        .setup
        .as_ref()
        .context("BLS12-381 is proven under --setup alone")?;
    let at = setup.join(VERSION_DIR);
    ensure!(
        at.join(".complete").exists(),
        "no setup installed at {} (setup-install)",
        setup.display()
    );
    let trapdoor = read_trapdoor(&at.join(PK))?;
    ensure!(
        fs::read(at.join(VK))? == trapdoor.vk(),
        "the setup's keys are not of one another"
    );
    if let Some(chain) = &input.chain {
        let receipt = [RECEIPT_MAGIC, &chain.journal].concat();
        ensure!(
            args.assume
                .iter()
                .any(|path| fs::read(path).is_ok_and(|kept| kept == receipt)),
            "no --assume is the receipt of the chain the input's journal names"
        );
    }
    let id = program_id(program)?;
    let journal = journal(input)?;
    let seal = trapdoor.seal(&id, &journal)?;
    let export = json!({
        "image_id": hex::encode(id),
        "journal": hex::encode(journal),
        "seal": hex::encode(seal),
    });
    fs::create_dir_all(work)?;
    keep(
        &work.join("proof.json"),
        &serde_json::to_vec_pretty(&export)?,
    )
}

/// The receipt of the batch at `path`: its journal, as the library extends
/// the chain. A batch resuming another takes that one's receipt in `assume`.
fn receipt(path: &str, assume: Option<&[PathBuf]>) -> Result<Vec<u8>> {
    let batch = licash_chain::Batch::from_bytes(&fs::read(path).with_context(|| path.to_owned())?)?;
    if let (Some(assume), licash_chain::Origin::Resume { journal, .. }) = (assume, &batch.from) {
        let resumed = [RECEIPT_MAGIC, &journal.to_bytes()].concat();
        ensure!(
            matches!(assume, [kept] if fs::read(kept).is_ok_and(|kept| kept == resumed)),
            "--assume is not the receipt of the chain the batch resumes"
        );
    }
    let journal = licash_chain::extend(&batch, &|_, _| {})?;
    Ok([RECEIPT_MAGIC, &journal.to_bytes()].concat())
}

/// Lay out the keys at `keys` as a setup at `dir`, the circuit's files
/// linked, marked complete last. Done once.
fn install(keys: &Path, dir: &Path, circuit: &Path) -> Result<()> {
    let to = dir.join(VERSION_DIR);
    if to.join(".complete").exists() {
        return Ok(());
    }
    fs::create_dir_all(&to)?;
    for name in CIRCUIT {
        let link = to.join(name);
        if !link.exists() {
            std::os::unix::fs::symlink(circuit.join(name).canonicalize()?, link)?;
        }
    }
    for key in [PK, VK] {
        let (from, at) = (keys.join(key), to.join(key));
        if from.exists() {
            fs::rename(&from, &at)?;
        }
        ensure!(at.exists(), "no {key} at {}", keys.display());
    }
    fs::write(to.join(".complete"), b"")?;
    Ok(())
}

/// The checker's `verify <circuit> <setup> <keys>`: the keys of the setup
/// at `setup`, or why it is refused.
fn verify(circuit: &Path, setup: &Path, keys: &Path) -> Result<Result<(), String>> {
    ensure!(circuit.is_file(), "no circuit at {}", circuit.display());
    for part in Part::ALL {
        let path = setup.join(part.file());
        let length = fs::metadata(&path)
            .with_context(|| format!("{}", path.display()))?
            .len();
        if !part.can_be(Suite::Bls12_381, length) {
            return Ok(Err(format!("{}: no size of one", part.name())));
        }
    }
    let trapdoor = match read_trapdoor(&setup.join(CARRIER.file())) {
        Ok(trapdoor) => trapdoor,
        Err(e) => return Ok(Err(format!("{e:#}"))),
    };
    fs::create_dir_all(keys)?;
    fs::write(keys.join(PK), carried(&trapdoor))?;
    fs::write(keys.join(VK), trapdoor.vk())?;
    Ok(Ok(()))
}

/// The seconds a stand-in proof takes: none unless set, as the flow sets
/// it, so that its pause of mining while the hub proves runs too.
pub const PROVE_SECONDS: &str = "LICASH_TEST_STANDIN_PROVE_SECONDS";

fn take_time() {
    let seconds = std::env::var(PROVE_SECONDS)
        .ok()
        .and_then(|s| s.parse().ok());
    std::thread::sleep(std::time::Duration::from_secs(seconds.unwrap_or(0)));
}

fn command(name: &str, args: Args) -> Result<ExitCode> {
    let positional: Vec<&str> = args.positional.iter().map(String::as_str).collect();
    let device = "cpu";
    let report = |mut report: serde_json::Value| {
        if let Some(suite) = &args.suite {
            report["suite"] = suite.as_str().into();
        }
        report
    };
    match (name, positional.as_slice()) {
        ("probe", program @ ([] | [_])) => {
            let mut programs = vec![hex::encode(SIGNET), hex::encode(CHAIN)];
            if let [program] = program {
                program_id(program)?;
                programs.push((*program).to_owned());
            }
            programs.sort();
            programs.dedup();
            let probe = json!({
                "device": device,
                "programs": programs,
                "memory": null,
                "problems": [],
            });
            println!("{}", report(probe));
        }
        ("bench", [out] | [out, _]) => {
            let speed = json!({
                "device": device,
                "cycles": 1 << 22,
                "segment_cycles": 1 << 22,
                "segment": 1.0,
                "tail": 1.0,
            });
            keep(out.as_ref(), &serde_json::to_vec(&report(speed))?)?;
        }
        ("hp-reads", [base] | [base, _]) => {
            let bytes = fs::read(base).with_context(|| format!("the Base at {base}"))?;
            Base::from_bytes(&bytes).map_err(|e| anyhow!("not a Base: {e}"))?;
            println!("hp: the program reads a statement's input of this Base");
        }
        ("hp-exec", [input] | [input, _]) => {
            println!("hp: journal {}", hex::encode(journal(&hub_input(input)?)?));
        }
        ("hp-prove", [input, work, program]) => {
            take_time();
            prove(&args, &hub_input(input)?, work.as_ref(), program)?;
        }
        ("setup-test", [work, program]) => {
            let input = HubInput::from_bytes(&bench_input()?)?;
            prove(&args, &input, work.as_ref(), program)?;
        }
        ("chain-prove", [batch, work] | [batch, work, _]) => {
            take_time();
            let receipt = receipt(batch, Some(&args.assume))?;
            fs::create_dir_all(work)?;
            // Kept beside the work, which the hub removes: a real prover's
            // input, to try it on.
            fs::copy(batch, format!("{work}.batch.bin"))?;
            keep(&Path::new(work).join("receipt"), &receipt)?;
        }
        ("chain-verify", [batch, made] | [batch, made, _]) => {
            ensure!(
                fs::read(made).with_context(|| format!("the receipt {made}"))?
                    == receipt(batch, None)?,
                "the receipt is not the batch's"
            );
        }
        ("setup-install", [keys, dir, circuit]) => {
            ensure!(
                args.suite.as_deref() == Some(BLS12_381),
                "the stand-in installs a setup on BLS12-381 alone"
            );
            install(keys.as_ref(), dir.as_ref(), circuit.as_ref())?;
        }
        ("verify", [circuit, setup, keys]) => {
            if let Err(why) = verify(circuit.as_ref(), setup.as_ref(), keys.as_ref())? {
                println!("{why}");
                return Ok(ExitCode::from(VERIFY_REFUSED));
            }
        }
        _ => bail!("the stand-in {name} takes no such arguments: {positional:?}"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Run the command `args`, its first one of [`COMMANDS`].
pub fn run(mut args: Vec<String>) -> ExitCode {
    let name = args.remove(0);
    Args::parse(args)
        .and_then(|args| command(&name, args))
        .unwrap_or_else(|e| {
            eprintln!("Error: {e:#}");
            ExitCode::FAILURE
        })
}
