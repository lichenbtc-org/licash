//! The commands that name a curve, run as the hub runs them: nothing is
//! proven, and a refusal moves, marks and writes nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(feature = "prove-bn254")]
const HOST: &str = env!("CARGO_BIN_EXE_licash-sp1");
#[cfg(feature = "prove-bls12-381")]
const HOST: &str = env!("CARGO_BIN_EXE_licash-sp1-bls12-381");

const BLS_KEY: &[u8] = include_bytes!("../fixtures/sp1_bls12_381_dev_groth16_vk.bin");
const VERSION: &str = "v6.1.0";

fn bn_key() -> &'static [u8] {
    *sp1_verifier::GROTH16_VK_BYTES
}

struct Machine(tempfile::TempDir);

impl Machine {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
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
        walk(self.0.path(), &mut all);
        all
    }

    /// Run the host, its paths relative to this machine: its error, if any.
    fn run(&self, args: &[&str]) -> Result<(), String> {
        let out = Command::new(HOST)
            .current_dir(self.0.path())
            .env("LICASH_SP1_SHARE", self.at("share"))
            .env("SP1_GROTH16_CIRCUIT_PATH", self.at("public"))
            .args(args)
            .output()
            .unwrap();
        match out.status.success() {
            true => Ok(()),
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

    fn installed(&self, setup: &str, file: &str) -> Vec<u8> {
        std::fs::read(self.at(&format!("{setup}/{VERSION}/{file}"))).unwrap()
    }
}

const NOT_BN254: &str = "not a bn254 Groth16 key";
const NOT_BLS: &str = "not a bls12-381 Groth16 key";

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
    m.refused(&["probe", "--suite", "bls12-381"], "--suite is of");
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
    m.refused(&["probe", "--suite", "bls12-381"], "--suite is of");
}
