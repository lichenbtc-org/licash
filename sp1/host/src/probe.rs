//! What this machine proves with: its device, the programs kept, the
//! Groth16 setup, and the memory it may use. The hub reads it at startup
//! (`licash-sp1 probe`), to tell its operator what is missing before a
//! contract needs a proof.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::setup;
use crate::suite::Suite;

/// The memory a proof takes, with some room: 46 GB measured on the CPU
/// with one worker of each kind ([`frugal`]), 30 to 44 GB on a GPU's host.
pub const MIN_MEMORY: u64 = 48_000_000_000;

/// Below this much memory, the CPU proves with one worker of each kind:
/// SP1's default took 93 GB on 32 threads, one of each 46 GB, half again
/// as long.
pub const FRUGAL_BELOW: u64 = 100_000_000_000;

/// The SP1 release's GPU server (`sp1_gpu_server_v6.10.0_x86_64.tar.gz`,
/// sha256 20ee4b96…1bdb): any other is refused. The SDK starts it from
/// `$HOME/.sp1/bin`, and downloads another if it is missing or of another
/// version, which a hub never lets it do.
#[cfg(not(feature = "prove-bls12-381"))]
pub const GPU_SERVER_SHA256: &str =
    "4043fe250c471515e144f4ae722b7ea3afd9bdc257609d3bcd9fea6247f74537";

/// The sha256 of the GPU server this build takes.
#[cfg(not(feature = "prove-bls12-381"))]
const GPU_SERVER_PIN: Option<&str> = Some(GPU_SERVER_SHA256);

/// The sha256 of the GPU server this build takes, given when it is built:
/// SP1 has released none that proves on BLS12-381, and one built from its
/// pull request's `sp1-gpu` reports the release's version, so only its hash
/// tells it apart. Development only (docs/sp1.md).
#[cfg(feature = "prove-bls12-381")]
const GPU_SERVER_PIN: Option<&str> = option_env!("LICASH_SP1_BLS12_381_GPU_SERVER_SHA256");

#[cfg(feature = "prove-bls12-381")]
const _: () = assert!(
    match GPU_SERVER_PIN {
        Some(pin) => is_sha256(pin),
        None => true,
    },
    "LICASH_SP1_BLS12_381_GPU_SERVER_SHA256 is not a sha256: 64 lowercase hex characters, as sha256sum prints it"
);

/// What a server of another hash is not.
#[cfg(not(feature = "prove-bls12-381"))]
const PINNED_SERVER: &str = "SP1 6.10.0's";
#[cfg(feature = "prove-bls12-381")]
const PINNED_SERVER: &str = "the one this build pins";

/// Whether `s` is a sha256 in lowercase hex.
#[cfg(any(feature = "prove-bls12-381", test))]
const fn is_sha256(s: &str) -> bool {
    let s = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if !matches!(s[i], b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
        i += 1;
    }
    s.len() == 64
}

/// Where the installed programs and Groth16 setup are:
/// `LICASH_SP1_SHARE`, else `../share/licash-sp1` beside this program.
pub fn share() -> PathBuf {
    if let Some(dir) = std::env::var_os("LICASH_SP1_SHARE") {
        return dir.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let bin = exe.parent().unwrap_or(Path::new("."));
    bin.join("../share/licash-sp1")
}

/// The Groth16 setup's directory, as SP1 names it: that of its circuit's
/// version under `<share>/groth16`, unless `SP1_GROTH16_CIRCUIT_PATH` names
/// another. Set for the SDK ([`use_share`]), which downloads a setup it
/// doesn't find complete there.
pub fn groth16_dir() -> PathBuf {
    let base = std::env::var_os("SP1_GROTH16_CIRCUIT_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| share().join("groth16"));
    base.join(sp1_sdk::SP1_CIRCUIT_VERSION.trim())
}

/// Point the SDK at the installed Groth16 setup, and at the installed GPU
/// server if there is one (`<share>/.sp1/bin/sp1-gpu-server`: the SDK
/// starts the one under `$HOME`, which is set to the share for it), and
/// choose its workers for this machine's memory: once, before it is used.
pub fn use_share() {
    if std::env::var_os("SP1_GROTH16_CIRCUIT_PATH").is_none() {
        std::env::set_var("SP1_GROTH16_CIRCUIT_PATH", share().join("groth16"));
    }
    if share().join(GPU_SERVER).exists() {
        std::env::set_var("HOME", share());
    }
    if device() == Device::Cpu && memory().is_some_and(|m| m < FRUGAL_BELOW) {
        frugal();
    }
}

/// One worker of each kind, of those the operator has not set.
fn frugal() {
    for kind in ["CORE", "RECURSION_PROVER", "SPLICING"] {
        let workers = format!("SP1_WORKER_NUM_{kind}_WORKERS");
        let buffer = format!("SP1_WORKER_{kind}_BUFFER_SIZE");
        for name in [workers, buffer] {
            if std::env::var_os(&name).is_none() {
                std::env::set_var(name, "1");
            }
        }
    }
}

/// The ELF `program` names: a path to one, else a program id kept
/// installed or in this checkout's `sp1/programs`. None: the checkout's
/// own build, `sp1/guests/hp.elf`.
pub fn program(program: Option<&str>) -> Result<Vec<u8>> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let path = match program {
        None => checkout.join("guests/hp.elf"),
        Some(p) if is_id(p) => {
            let installed = share().join(format!("programs/{p}.elf"));
            match installed.exists() {
                true => installed,
                false => checkout.join(format!("programs/{p}.elf")),
            }
        }
        Some(p) => PathBuf::from(p),
    };
    std::fs::read(&path).with_context(|| format!("no program at {}", path.display()))
}

/// Whether `p` is a program id rather than a path: 64 hex digits.
pub fn is_id(p: &str) -> bool {
    p.len() == 64 && p.bytes().all(|c| c.is_ascii_hexdigit())
}

/// With `LICASH_SP1_WITH_PARENT` set, as the hub sets it, this process
/// leads a process group of its own and does not outlive the process that
/// ran it, nor does SP1's GPU server it starts: told its parent ended, it
/// kills its group (the hub stops a proof by killing that group too). On
/// Linux alone.
pub fn with_parent() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("LICASH_SP1_WITH_PARENT").is_some() {
        use rustix::process::{set_parent_process_death_signal, setsid, Signal};
        // The hub runs it as a group's leader already; elsewhere, a session
        // of its own, so that its group is not its caller's.
        let _ = setsid();
        if let Err(e) = set_parent_process_death_signal(Some(Signal::TERM)) {
            eprintln!("LICASH_SP1_WITH_PARENT: {e}");
        }
        tokio::spawn(async {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("a handler of SIGTERM");
            term.recv().await;
            kill_group();
        });
    }
}

/// This process and those of its group: the GPU server, mid-proof.
fn kill_group() {
    let _ = rustix::process::kill_current_process_group(rustix::process::Signal::KILL);
    std::process::exit(137);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Device {
    Cpu,
    Cuda,
}

impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Device::Cpu => "cpu",
            Device::Cuda => "cuda",
        }
    }
}

/// The device this build proves on: the GPU if built for one and the
/// driver lists one (`LICASH_SP1_DEVICE=cpu` keeps it off), else the CPU.
pub fn device() -> Device {
    if !cfg!(feature = "cuda") || std::env::var("LICASH_SP1_DEVICE").as_deref() == Ok("cpu") {
        return Device::Cpu;
    }
    let listed = Command::new("nvidia-smi")
        .arg("-L")
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"GPU "));
    match listed {
        true => Device::Cuda,
        false => Device::Cpu,
    }
}

/// Where the SDK finds its GPU server, under `$HOME`.
const GPU_SERVER: &str = ".sp1/bin/sp1-gpu-server";

/// The GPU server the SDK starts: `$HOME/.sp1/bin/sp1-gpu-server`, the
/// installed one if there is one ([`use_share`]).
pub fn gpu_server() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(GPU_SERVER)
}

/// That the GPU server is the pinned one.
pub fn check_gpu_server() -> Result<()> {
    check_server(&gpu_server(), GPU_SERVER_PIN)
}

/// That the file at `path` has the sha256 `pin`: with none, no server is
/// taken, and none read.
fn check_server(path: &Path, pin: Option<&str>) -> Result<()> {
    let pin = pin.context(
        "this build pins no GPU server for BLS12-381, as SP1 has released none: build the host \
         with LICASH_SP1_BLS12_381_GPU_SERVER_SHA256 set to the sha256 of a server built from \
         SP1's pull request (docs/sp1.md)",
    )?;
    let bytes = std::fs::read(path)
        .with_context(|| format!("no GPU server at {} (docs/sp1.md)", path.display()))?;
    let sum = hex::encode(Sha256::digest(&bytes));
    anyhow::ensure!(
        sum == pin,
        "the GPU server at {} is not {PINNED_SERVER} (sha256 {sum})",
        path.display()
    );
    Ok(())
}

/// The memory this process may use, in bytes: the least of the machine's
/// and its control group's limit (a container's).
pub fn memory() -> Option<u64> {
    let total = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| {
        let line = m.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    });
    let limit = [
        "/sys/fs/cgroup/memory.max",
        "/sys/fs/cgroup/memory/memory.limit_in_bytes",
    ]
    .iter()
    .find_map(|p| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok());
    match (total, limit) {
        (Some(t), Some(l)) => Some(t.min(l)),
        (t, l) => t.or(l),
    }
}

/// The shared memory (`/dev/shm`) SP1's executor maps a run in: a
/// container has 64 MB unless given more, and the benchmark's run crashes
/// (SIGBUS) in 128 MB, not in 192 MB. A proof's need is not measured: this
/// keeps a margin.
pub const MIN_SHM: u64 = 1_000_000_000;

/// The size of `/dev/shm`, in bytes, if known.
fn shm() -> Option<u64> {
    let s = rustix::fs::statvfs("/dev/shm").ok()?;
    Some(s.f_blocks * s.f_frsize)
}

/// The ids of the programs installed.
fn programs() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(share().join("programs")) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = dir
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            Some(name.strip_suffix(".elf")?.to_owned())
        })
        .filter(|id| is_id(id))
        .collect();
    ids.sort();
    ids
}

/// What keeps the Groth16 setup from proving: none if it is complete and
/// SP1's public one (the key every proof's verifier holds).
fn groth16_problem() -> Option<String> {
    let dir = groth16_dir();
    if !dir.join(".complete").exists() {
        return Some(format!(
            "no Groth16 setup at {} (docs/sp1.md)",
            dir.display()
        ));
    }
    match std::fs::read(dir.join("groth16_vk.bin")) {
        Ok(vk) if vk == *sp1_verifier::GROTH16_VK_BYTES => None,
        Ok(_) => Some(format!(
            "the Groth16 setup at {} is not SP1's public one",
            dir.display()
        )),
        Err(e) => Some(format!("the Groth16 setup at {}: {e}", dir.display())),
    }
}

/// Names a setup, laid out as `setup-install` does, that `probe` and `bench`
/// take on BLS12-381 in place of the public one SP1 has not published.
const BENCH_SETUP: &str = "LICASH_SP1_BLS12_381_BENCH_SETUP";

/// The stand-in setup [`BENCH_SETUP`] names, if `suite` is BLS12-381 and
/// this build proves on it; unset or empty, none. Never taken by `hp-prove`
/// or `setup-test`: a contract's proof is made under its own setup alone.
pub fn bench_setup(suite: Suite) -> Option<PathBuf> {
    if (suite, Suite::PROVER) != (Suite::Bls12381, Suite::Bls12381) {
        return None;
    }
    let dir = std::env::var_os(BENCH_SETUP)?;
    (!dir.is_empty()).then(|| dir.into())
}

/// That the stand-in setup at `dir` is one to prove under.
pub fn check_bench_setup(dir: &Path) -> Result<()> {
    let mode = std::env::var("SP1_CIRCUIT_MODE").ok();
    Suite::Bls12381.check_setup(&setup::version_dir(dir), mode.as_deref())
}

/// What keeps this build from proving on `suite` under SP1's public setup,
/// or `stand_in`'s in its place on BLS12-381, where SP1 has published none:
/// when it does, its check goes here.
fn curve_problems(suite: Suite, stand_in: Option<&Path>) -> Vec<String> {
    let why = |e: anyhow::Error| format!("{e:#}");
    let build = suite.check_prover(true).err().map(why);
    let setup = match (suite, stand_in) {
        (Suite::Bn254, _) => groth16_problem(),
        (Suite::Bls12381, Some(dir)) => check_bench_setup(dir).err().map(why),
        (Suite::Bls12381, None) => suite.check_prover(false).err().map(why),
    };
    build.into_iter().chain(setup).collect()
}

/// The probe's report: `device` ("cuda" or "cpu"), `programs` (ids),
/// `memory` (bytes, if known) and `problems`, what keeps it from proving:
/// none when ready. With `program`, installed, a problem too if it doesn't
/// prove the benchmark's input, made by this build's library, as the
/// library does: built before a change of format, it would prove nothing of
/// a contract opened under it. `problems` answers for the curve `named`,
/// which the report then says in `suite`, else for BN254. A stand-in setup
/// answered for ([`bench_setup`]) is named in `bench_setup`.
pub async fn probe(program: Option<&str>, named: Option<Suite>) -> Value {
    let device = device();
    let suite = named.unwrap_or_default();
    let stand_in = bench_setup(suite);
    let mut problems = curve_problems(suite, stand_in.as_deref());
    if device == Device::Cuda {
        if let Err(e) = check_gpu_server() {
            problems.push(format!("{e:#}"));
        }
    }
    let programs = programs();
    if programs.is_empty() {
        problems.push(format!(
            "no programs in {}",
            share().join("programs").display()
        ));
    }
    let shm = shm();
    if let Some(shm) = shm.filter(|s| *s < MIN_SHM) {
        problems.push(format!(
            "{} MB of shared memory (/dev/shm), short of the {} MB SP1's executor \
             maps its runs in: give the container more (--shm-size 2g, Compose's \
             shm_size)",
            shm / 1_000_000,
            MIN_SHM / 1_000_000
        ));
    }
    // A run crashes without it: no program would seem to prove.
    let runs = shm.is_none_or(|s| s >= MIN_SHM);
    if let Some(program) = program.filter(|p| runs && programs.iter().any(|q| q == p)) {
        if let Err(e) = crate::reads::proves_bench(program).await {
            problems.push(format!(
                "the program {program} does not prove the statement this build makes \
                 ({e:#}): install the program of this build (docs/sp1.md)"
            ));
        }
    }
    let memory = memory();
    if memory.is_some_and(|m| m < MIN_MEMORY) {
        problems.push(format!(
            "{} MB of memory, short of the {} MB a proof takes",
            memory.unwrap_or(0) / 1_000_000,
            MIN_MEMORY / 1_000_000
        ));
    }
    let mut report = json!({
        "device": device.name(),
        "programs": programs,
        "memory": memory,
        "problems": problems,
    });
    if let Some(suite) = named {
        report["suite"] = suite.name().into();
    }
    if let Some(dir) = stand_in {
        report["bench_setup"] = dir.display().to_string().into();
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_a_path_or_a_kept_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.elf");
        std::fs::write(&path, b"elf").unwrap();
        assert_eq!(program(Some(path.to_str().unwrap())).unwrap(), b"elf");
        let unknown = "00".repeat(32);
        assert!(program(Some(&unknown)).is_err());
        assert!(is_id(&unknown) && !is_id("00") && !is_id(&"0g".repeat(32)));
    }

    #[test]
    fn a_stand_in_setup_answers_for_the_public_one_bls12_381_lacks() {
        use crate::suite::tests::BLS_KEY;

        let dir = tempfile::tempdir().unwrap();
        let build = usize::from(Suite::Bls12381.check_prover(true).is_err());
        let found = |stand_in| curve_problems(Suite::Bls12381, stand_in).split_off(build);
        let one = |stand_in, why: &str| {
            let found = found(stand_in);
            assert!(found.len() == 1 && found[0].contains(why), "{found:?}");
        };
        let at = setup::version_dir(dir.path());
        std::fs::create_dir_all(&at).unwrap();
        let keep = |name: &str, bytes: &[u8]| std::fs::write(at.join(name), bytes).unwrap();
        one(None, "SP1 has no public Groth16 setup on BLS12-381");
        keep("groth16_vk.bin", BLS_KEY);
        one(Some(dir.path()), "no setup installed");
        keep(".complete", b"");
        assert_eq!(found(Some(dir.path())), Vec::<String>::new());
        keep("groth16_vk.bin", *sp1_verifier::GROTH16_VK_BYTES);
        one(Some(dir.path()), "not a bls12-381 Groth16 key");
        assert_eq!(
            curve_problems(Suite::Bn254, Some(dir.path())),
            curve_problems(Suite::Bn254, None)
        );
    }

    #[test]
    fn a_gpu_server_is_taken_by_its_pinned_hash_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sp1-gpu-server");
        std::fs::write(&path, b"server").unwrap();
        let pin = hex::encode(Sha256::digest(b"server"));
        let refused =
            |path: &Path, pin: Option<&str>| format!("{:#}", check_server(path, pin).unwrap_err());

        check_server(&path, Some(&pin)).unwrap();
        let other = hex::encode(Sha256::digest(b"another"));
        let pinned = match Suite::PROVER {
            Suite::Bn254 => "SP1 6.10.0's",
            Suite::Bls12381 => "the one this build pins",
        };
        assert_eq!(
            refused(&path, Some(&other)),
            format!(
                "the GPU server at {} is not {pinned} (sha256 {pin})",
                path.display()
            )
        );
        let missing = dir.path().join("none");
        let why = refused(&missing, Some(&pin));
        assert!(
            why.starts_with(&format!(
                "no GPU server at {} (docs/sp1.md): ",
                missing.display()
            )),
            "{why}"
        );
        for path in [&path, &missing] {
            let why = refused(path, None);
            assert!(
                why.starts_with("this build pins no GPU server for BLS12-381")
                    && why.contains("LICASH_SP1_BLS12_381_GPU_SERVER_SHA256")
                    && why.ends_with("(docs/sp1.md)"),
                "{why}"
            );
        }
    }

    #[test]
    fn a_pin_is_a_sha256_in_lowercase_hex() {
        assert!(is_sha256(&"0af9".repeat(16)));
        for bad in [
            "0AF9".repeat(16),
            "0g".repeat(32),
            "0".repeat(63),
            "0".repeat(65),
        ] {
            assert!(!is_sha256(&bad), "{bad}");
        }
    }

    #[test]
    fn the_memory_is_known_on_linux() {
        assert!(memory().is_some_and(|m| m > 0));
    }

    #[test]
    fn the_groth16_setup_is_found_where_sp1_names_its_version() {
        let dir = groth16_dir();
        assert!(
            dir.ends_with(sp1_sdk::SP1_CIRCUIT_VERSION.trim()),
            "{}",
            dir.display()
        );
    }
}
