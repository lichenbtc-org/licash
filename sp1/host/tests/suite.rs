//! The commands that name a curve, run as the hub runs them: nothing is
//! proven, and a refusal moves, marks and writes nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

#[cfg(feature = "prove-bn254")]
const HOST: &str = env!("CARGO_BIN_EXE_licash-sp1");
#[cfg(feature = "prove-bls12-381")]
const HOST: &str = env!("CARGO_BIN_EXE_licash-sp1-bls12-381");

const BLS_KEY: &[u8] = include_bytes!("../fixtures/sp1_bls12_381_dev_groth16_vk.bin");
const VERSION: &str = "v6.1.0";

fn bn_key() -> &'static [u8] {
    *sp1_verifier::GROTH16_VK_BYTES
}

struct Machine {
    dir: tempfile::TempDir,
    /// What `LICASH_SP1_BLS12_381_BENCH_SETUP` names, if set.
    stand_in: Option<&'static str>,
}

impl Machine {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            stand_in: None,
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.at(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// The keys a setup's verification writes, `vk` their verifying key.
    fn keys(&self, name: &str, vk: &[u8]) {
        self.write(&format!("{name}/groth16_pk.bin"), b"own pk");
        self.write(&format!("{name}/groth16_vk.bin"), vk);
    }

    /// SP1's public setup on BN254.
    fn public(&self) {
        for file in ["groth16_circuit.bin", "constraints.json", ".complete"] {
            self.write(&format!("public/{VERSION}/{file}"), file.as_bytes());
        }
        self.write(&format!("public/{VERSION}/groth16_vk.bin"), bn_key());
    }

    /// The wrap circuit's files as SP1 builds them, `vk` its key.
    fn circuit(&self, name: &str, vk: &[u8]) {
        for file in ["groth16_circuit.bin", "constraints.json", "groth16_pk.bin"] {
            self.write(&format!("{name}/{file}"), file.as_bytes());
        }
        self.write(&format!("{name}/groth16_vk.bin"), vk);
    }

    /// Every file and link, with what it holds.
    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let kind = path.symlink_metadata().unwrap().file_type();
                if kind.is_dir() {
                    into.insert(path.clone(), Vec::new());
                    walk(&path, into);
                } else if kind.is_symlink() {
                    let to = std::fs::read_link(&path).unwrap();
                    into.insert(path, to.into_os_string().into_encoded_bytes());
                } else {
                    into.insert(path.clone(), std::fs::read(path).unwrap());
                }
            }
        }
        let mut all = BTreeMap::new();
        walk(self.dir.path(), &mut all);
        all
    }

    /// Run the host, its paths relative to this machine: what it printed,
    /// else its error.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut host = Command::new(HOST);
        host.current_dir(self.dir.path())
            .env("LICASH_SP1_SHARE", self.at("share"))
            .env("SP1_GROTH16_CIRCUIT_PATH", self.at("public"))
            .env("LICASH_SP1_DEVICE", "cpu")
            .env_remove("SP1_CIRCUIT_MODE")
            .env_remove("LICASH_SP1_BLS12_381_BENCH_SETUP")
            .args(args);
        if let Some(dir) = self.stand_in {
            host.env("LICASH_SP1_BLS12_381_BENCH_SETUP", dir);
        }
        let out = host.output().unwrap();
        match out.status.success() {
            true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
            false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
        }
    }

    /// `args` refused, saying `why`, with nothing changed.
    fn refused(&self, args: &[&str], why: &str) {
        let before = self.snapshot();
        let e = self.run(args).expect_err("refused");
        assert!(e.contains(why), "{args:?}: {e}");
        assert!(self.snapshot() == before, "{args:?} changed something");
    }

    /// `probe`'s report, without what this machine's memory decides.
    fn probe(&self, args: &[&str]) -> Value {
        let printed = self.run(&[&["probe"], args].concat()).unwrap();
        let mut report: Value = serde_json::from_str(&printed).unwrap();
        *report.get_mut("memory").expect("memory") = Value::Null;
        report["problems"].as_array_mut().unwrap().retain(|p| {
            let p = p.as_str().unwrap();
            !p.contains("of memory, short of") && !p.contains("of shared memory")
        });
        report
    }

    fn installed(&self, setup: &str, file: &str) -> Vec<u8> {
        std::fs::read(self.at(&format!("{setup}/{VERSION}/{file}"))).unwrap()
    }
}

const NOT_BN254: &str = "not a bn254 Groth16 key";
const NOT_BLS: &str = "not a bls12-381 Groth16 key";
const NO_BN254_PROVER: &str = "this build does not prove on BN254: it proves with SP1's pull \
    request (succinctlabs/sp1#3086), on BLS12-381 alone (licash-sp1 proves on BN254)";
const NO_BLS_PROVER: &str = "this build does not prove on BLS12-381: it proves with SP1's \
    release, on BN254 alone (licash-sp1-bls12-381 proves on BLS12-381)";
const NO_BLS_SETUP: &str = "SP1 has no public Groth16 setup on BLS12-381 yet: name a \
    contract's own with --setup";

/// What keeps this build from proving on `suite` at all, if anything.
fn build_problem(suite: &str) -> Option<&'static str> {
    match (suite, cfg!(feature = "prove-bls12-381")) {
        ("bn254", true) => Some(NO_BN254_PROVER),
        ("bls12-381", false) => Some(NO_BLS_PROVER),
        _ => None,
    }
}

#[test]
fn a_bn254_setup_installs_as_before_and_takes_no_other_curves_key() {
    let m = Machine::new();
    m.public();
    m.keys("bls-keys", BLS_KEY);
    for suite in [&[][..], &["--suite", "bn254"]] {
        let args = [&["setup-install", "bls-keys", "own"][..], suite].concat();
        m.refused(&args, NOT_BN254);
    }
    m.keys("keys", bn_key());
    m.run(&["setup-install", "keys", "own"]).unwrap();
    assert_eq!(m.installed("own", "groth16_vk.bin"), bn_key());
    assert_eq!(m.installed("own", ".complete"), b"");
    assert!(!m.at("keys/groth16_pk.bin").exists());
    let before = m.snapshot();
    m.run(&["setup-install", "keys", "own"]).unwrap();
    assert!(m.snapshot() == before);
}

#[test]
fn a_bls12_381_setup_installs_from_the_circuit_named_and_takes_no_other_curves_key() {
    let m = Machine::new();
    m.circuit("circuit", BLS_KEY);
    m.circuit("bn-circuit", bn_key());
    m.keys("keys", BLS_KEY);
    m.keys("bn-keys", bn_key());
    let install = |keys, circuit| {
        [
            "setup-install",
            keys,
            "own",
            circuit,
            "--suite",
            "bls12-381",
        ]
    };
    m.refused(&install("bn-keys", "circuit"), NOT_BLS);
    m.refused(&install("keys", "bn-circuit"), NOT_BLS);
    m.refused(&install("keys", "none"), "no groth16_circuit.bin");
    m.refused(&install("none", "circuit"), "the Groth16 key at");
    m.refused(
        &["setup-install", "keys", "own", "--suite", "bls12-381"],
        "<circuit-dir>",
    );
    m.run(&install("keys", "circuit")).unwrap();
    assert_eq!(m.installed("own", "groth16_vk.bin"), BLS_KEY);
    assert_eq!(m.installed("own", "groth16_pk.bin"), b"own pk");
    assert_eq!(
        m.installed("own", "groth16_circuit.bin"),
        b"groth16_circuit.bin"
    );
    assert_eq!(m.installed("own", ".complete"), b"");
    assert!(m.at("circuit/groth16_pk.bin").exists());
    let before = m.snapshot();
    m.run(&install("keys", "circuit")).unwrap();
    assert!(m.snapshot() == before);
    m.public();
    m.refused(&["setup-install", "keys", "own"], NOT_BN254);
}

/// A setup of each curve, installed.
fn installed() -> Machine {
    let m = Machine::new();
    m.write(&format!("bn/{VERSION}/.complete"), b"");
    m.write(&format!("bn/{VERSION}/groth16_vk.bin"), bn_key());
    m.write(&format!("bls/{VERSION}/.complete"), b"");
    m.write(&format!("bls/{VERSION}/groth16_vk.bin"), BLS_KEY);
    m
}

fn test(setup: &str) -> [&str; 5] {
    ["setup-test", "work", "no.elf", "--setup", setup]
}

fn bls<'a>(args: &[&'a str]) -> Vec<&'a str> {
    [args, &["--suite", "bls12-381"]].concat()
}

#[cfg(feature = "prove-bn254")]
#[test]
fn a_setup_is_proven_under_on_its_own_curve_alone() {
    let m = installed();

    m.refused(&test("bls"), NOT_BN254);
    m.refused(&test("bn"), "no program at");
    m.refused(&bls(&test("bn")), NOT_BLS);
    m.refused(&bls(&test("bls")), "does not prove on BLS12-381");
    m.refused(
        &bls(&["hp-prove", "in", "work", "--setup", "bls"]),
        "does not prove on BLS12-381",
    );
    m.refused(&bls(&test("none")), "no setup installed");
    for args in [&["setup-test", "work"][..], &["hp-prove", "in", "work"]] {
        m.refused(
            &[args, &["--suite", "bls12-381"]].concat(),
            "SP1 has no public Groth16 setup on BLS12-381",
        );
    }
    m.refused(&["hp-exec", "in", "--suite", "bn254"], "--suite is of");
    m.refused(&["setup-test", "work", "--suite", "p256"], "no suite p256");
}

/// Refused before SP1's prover is reached, and so before it could download
/// SP1's public BN254 setup over a directory without `.complete`.
#[cfg(feature = "prove-bls12-381")]
#[test]
fn a_setup_is_proven_under_on_its_own_curve_alone() {
    let m = installed();
    m.write(&format!("half/{VERSION}/groth16_vk.bin"), BLS_KEY);
    // Accepted up to the program, which there is none of.
    m.refused(&bls(&test("bls")), "no program at");
    m.refused(&bls(&test("bn")), NOT_BLS);
    m.refused(&bls(&test("half")), "no setup installed");
    m.refused(&bls(&test("none")), "no setup installed");
    for args in [&["setup-test", "work"][..], &["hp-prove", "in", "work"]] {
        m.refused(&bls(args), "SP1 has no public Groth16 setup on BLS12-381");
        m.refused(args, "does not prove on BN254");
    }
    for args in [
        &test("bn")[..],
        &["hp-prove", "in", "work", "--setup", "bn"],
        &["bench", "out.json"],
    ] {
        m.refused(args, "does not prove on BN254");
    }
    // A compressed proof has no curve: refused for the missing batch alone.
    m.refused(&["chain-prove", "in", "work"], "No such file or directory");
    m.refused(&test("bls"), NOT_BN254);
    m.refused(&["hp-exec", "in", "--suite", "bls12-381"], "--suite is of");
}

#[test]
fn a_probe_without_a_suite_reports_as_before() {
    let m = Machine::new();
    let no_setup = format!(
        "no Groth16 setup at {} (docs/sp1.md)",
        m.at("public").join(VERSION).display()
    );
    let no_programs = format!("no programs in {}", m.at("share/programs").display());
    let report = |found: &[&str]| {
        let problems: Vec<&str> = build_problem("bn254")
            .into_iter()
            .chain(found.iter().copied())
            .collect();
        json!({ "device": "cpu", "memory": null, "programs": [], "problems": problems })
    };
    assert_eq!(m.probe(&[]), report(&[&no_setup, &no_programs]));
    m.public();
    assert_eq!(m.probe(&[]), report(&[&no_programs]));
}

#[test]
fn a_probe_answers_for_the_curve_named() {
    let m = Machine::new();
    let no_programs = format!("no programs in {}", m.at("share/programs").display());
    let problems: Vec<&str> = build_problem("bls12-381")
        .into_iter()
        .chain([NO_BLS_SETUP, no_programs.as_str()])
        .collect();
    let bls = json!({
        "device": "cpu",
        "memory": null,
        "programs": [],
        "problems": problems,
        "suite": "bls12-381",
    });
    // SP1's public setup on BN254 changes BN254's answer alone.
    for public in [false, true] {
        if public {
            m.public();
        }
        let mut bn254 = m.probe(&[]);
        bn254["suite"] = "bn254".into();
        assert_eq!(m.probe(&["--suite", "bn254"]), bn254);
        assert_eq!(m.probe(&["--suite", "bls12-381"]), bls);
    }
}

#[test]
fn a_benchmark_on_bls12_381_is_refused_before_anything() {
    let m = Machine::new();
    let why = build_problem("bls12-381").unwrap_or(NO_BLS_SETUP);
    m.refused(&["bench", "out.json", "--suite", "bls12-381"], why);
    if let Some(why) = build_problem("bn254") {
        m.refused(&["bench", "out.json", "--suite", "bn254"], why);
    }
}

#[cfg(feature = "prove-bls12-381")]
#[test]
fn a_benchmark_takes_a_sound_stand_in_setup_alone() {
    let mut m = installed();
    m.write(&format!("half/{VERSION}/groth16_vk.bin"), BLS_KEY);
    let bench = bls(&["bench", "out.json", "no.elf"]);
    for (stand_in, why) in [
        ("none", "no setup installed"),
        ("half", "no setup installed"),
    ] {
        m.stand_in = Some(stand_in);
        m.refused(&bench, why);
    }
    m.stand_in = Some("bn");
    m.refused(&bench, NOT_BLS);
    m.stand_in = Some("");
    m.refused(&bench, NO_BLS_SETUP);
    // Accepted up to the program, which there is none of.
    m.stand_in = Some("bls");
    m.refused(&bench, "no program at");
    m.refused(&["bench", "out.json", "no.elf"], "does not prove on BN254");
}

#[cfg(feature = "prove-bn254")]
#[test]
fn a_stand_in_setup_changes_nothing_on_a_bn254_build() {
    let mut m = installed();
    m.public();
    let asked: [&[&str]; 3] = [&[], &["--suite", "bn254"], &["--suite", "bls12-381"]];
    let before = asked.map(|args| m.probe(args));
    for stand_in in ["none", "bls"] {
        m.stand_in = Some(stand_in);
        assert_eq!(asked.map(|args| m.probe(args)), before);
        m.refused(&["bench", "out.json", "no.elf"], "no program at");
        m.refused(&bls(&["bench", "out.json"]), NO_BLS_PROVER);
    }
}

#[cfg(feature = "prove-bls12-381")]
#[test]
fn a_probe_answers_for_the_stand_in_setup_on_bls12_381_alone() {
    let mut m = installed();
    let no_programs = format!("no programs in {}", m.at("share/programs").display());
    let bn254 = m.probe(&["--suite", "bn254"]);
    let unnamed = m.probe(&[]);
    let report = |dir: &str, found: &[&str]| {
        let problems: Vec<&str> = found
            .iter()
            .copied()
            .chain([no_programs.as_str()])
            .collect();
        json!({
            "device": "cpu",
            "memory": null,
            "programs": [],
            "problems": problems,
            "suite": "bls12-381",
            "bench_setup": dir,
        })
    };
    let missing = format!("no setup installed at none/{VERSION} (setup-install)");
    for (stand_in, found) in [("bls", &[][..]), ("none", &[missing.as_str()])] {
        m.stand_in = Some(stand_in);
        assert_eq!(m.probe(&["--suite", "bls12-381"]), report(stand_in, found));
        assert_eq!(m.probe(&["--suite", "bn254"]), bn254);
        assert_eq!(m.probe(&[]), unnamed);
    }
    m.stand_in = Some("bn");
    let other = m.probe(&["--suite", "bls12-381"]);
    let why = other["problems"][0].as_str().unwrap();
    assert!(why.contains(NOT_BLS), "{why}");
}

#[test]
fn a_stand_in_setup_is_never_a_contracts_to_prove_under() {
    let mut m = installed();
    m.stand_in = Some("bls");
    for args in [&["setup-test", "work"][..], &["hp-prove", "in", "work"]] {
        m.refused(&bls(args), NO_BLS_SETUP);
    }
}
