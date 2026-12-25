//! A contract's own Groth16 setup of SP1's wrap circuit (docs/sp1.md, "A
//! setup of her own"), as SP1 proves with it: a directory laid out as SP1's
//! public one (`<dir>/<circuit version>/`), its proving and verifying keys
//! the contract's, the circuit's files SP1's. `--setup <dir>` points
//! `hp-prove` and `setup-test` at it. Its key is checked to be of the curve
//! the caller names ([`Suite`]) before anything is moved, marked or proven.
//!
//! SP1 takes a version directory with `.complete` in it as installed, and
//! downloads its public setup over one without: written last, once the
//! rest is in place.

use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};

use crate::suite::Suite;

/// The keys a setup's verification writes (`licash-setup verify`), the
/// contract's: the rest of a setup is the circuit's, SP1's.
const KEYS: [&str; 2] = ["groth16_pk.bin", "groth16_vk.bin"];

const VK: &str = "groth16_vk.bin";

/// The circuit's files SP1 proves with, beside the keys.
const CIRCUIT: [&str; 2] = ["groth16_circuit.bin", "constraints.json"];

/// The version directory of a setup at `dir`: as SP1 names it under
/// `SP1_GROTH16_CIRCUIT_PATH`.
pub fn version_dir(dir: &Path) -> PathBuf {
    dir.join(sp1_sdk::SP1_CIRCUIT_VERSION.trim())
}

/// Point SP1 at the setup at `dir`: before the SDK is used, and before
/// any thread is ([`probe::use_share`] leaves it).
pub fn use_setup(dir: &Path) -> Result<()> {
    let complete = version_dir(dir).join(".complete");
    ensure!(
        complete.exists(),
        "no setup installed at {} (setup-install)",
        dir.display()
    );
    std::env::set_var("SP1_GROTH16_CIRCUIT_PATH", dir);
    Ok(())
}

/// [`use_setup`] on `suite`: an installed setup's key checked first.
pub fn use_setup_for(suite: Suite, dir: &Path) -> Result<()> {
    let at = version_dir(dir);
    if at.join(".complete").exists() {
        suite.check_key_at(&at.join(VK))?;
    }
    use_setup(dir)
}

/// [`install`] on `suite`, the key it would install, or has, checked first.
/// On BLS12-381 SP1 has no public setup: `circuit` is a directory of the
/// wrap circuit's files as SP1 built them, its key of that curve.
pub fn install_for(suite: Suite, keys: &Path, dir: &Path, circuit: &Path) -> Result<()> {
    let to = version_dir(dir);
    let installed = to.join(".complete").exists();
    // Still to be moved, or moved by an install interrupted or done.
    let own = match !installed && keys.join(VK).exists() {
        true => keys.join(VK),
        false => to.join(VK),
    };
    if installed || own.exists() || suite != Suite::Bn254 {
        suite.check_key_at(&own)?;
    }
    if installed || suite == Suite::Bn254 {
        return install(keys, dir, circuit);
    }
    for name in CIRCUIT {
        ensure!(
            circuit.join(name).exists(),
            "no {name} of the wrap circuit at {}",
            circuit.display()
        );
    }
    suite.check_key_at(&circuit.join(VK))?;
    lay_out(keys, dir, circuit)
}

/// Install the keys at `keys` (a verification's output) as a setup at
/// `dir`, beside the circuit's files of SP1's public setup at `public`
/// (its version directory), linked: moved there, not copied (gigabytes).
/// Done once: again, it changes nothing.
pub fn install(keys: &Path, dir: &Path, public: &Path) -> Result<()> {
    let to = version_dir(dir);
    if to.join(".complete").exists() {
        println!("setup: installed already at {}", dir.display());
        return Ok(());
    }
    ensure!(
        public.join(".complete").exists(),
        "no public setup at {} to take the circuit's files from",
        public.display()
    );
    lay_out(keys, dir, public)
}

/// The circuit's files at `circuit` linked into the setup at `dir`, the keys
/// moved there, then the setup marked complete.
fn lay_out(keys: &Path, dir: &Path, circuit: &Path) -> Result<()> {
    let to = version_dir(dir);
    std::fs::create_dir_all(&to)?;
    for entry in std::fs::read_dir(circuit)? {
        let entry = entry?;
        let name = entry.file_name();
        let link = to.join(&name);
        if KEYS.iter().any(|k| name == *k) || name == ".complete" || link.exists() {
            continue;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(entry.path().canonicalize()?, &link)
            .with_context(|| format!("link {}", link.display()))?;
    }
    for key in KEYS {
        let (from, at) = (keys.join(key), to.join(key));
        if from.exists() {
            std::fs::rename(&from, &at).with_context(|| format!("move {}", from.display()))?;
        }
        ensure!(at.exists(), "no {key} at {}", keys.display());
    }
    let complete = to.join(".complete");
    std::fs::write(&complete, b"")?;
    std::fs::File::open(&to)?.sync_all()?;
    println!("setup: installed at {}", dir.display());
    Ok(())
}

/// `args` without `--setup <dir>`, and that dir.
pub fn take_setup(args: Vec<String>) -> Result<(Vec<String>, Option<PathBuf>)> {
    let mut rest = Vec::new();
    let mut setup = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--setup" => {
                ensure!(setup.is_none(), "--setup given twice");
                setup = Some(args.next().context("--setup needs a directory")?.into());
            }
            _ => rest.push(arg),
        }
    }
    Ok((rest, setup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_is_named_apart_from_the_command() {
        let args = |a: &[&str]| take_setup(a.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            args(&["hp-prove", "in", "--setup", "d", "work"]).unwrap(),
            (
                vec!["hp-prove".into(), "in".into(), "work".into()],
                Some("d".into())
            )
        );
        assert_eq!(args(&["probe"]).unwrap(), (vec!["probe".into()], None));
        assert!(args(&["hp-prove", "--setup"]).is_err());
        assert!(args(&["--setup", "a", "--setup", "b"]).is_err());
    }

    /// Installed beside the public setup's circuit, the keys moved, then
    /// marked complete; again, nothing changes; without keys, nothing is
    /// marked.
    #[test]
    fn a_setup_installs_its_keys_beside_the_public_circuit_once() {
        let tmp = std::env::temp_dir().join(format!("licash-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let public = tmp.join("public");
        let version = version_dir(&public);
        std::fs::create_dir_all(&version).unwrap();
        for f in [
            "groth16_circuit.bin",
            "constraints.json",
            "groth16_pk.bin",
            "groth16_vk.bin",
            ".complete",
        ] {
            std::fs::write(version.join(f), f).unwrap();
        }
        let keys = tmp.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        let own = tmp.join("own");
        assert!(install(&keys, &own, &version).is_err());
        assert!(!version_dir(&own).join(".complete").exists());
        for k in KEYS {
            std::fs::write(keys.join(k), format!("own {k}")).unwrap();
        }
        install(&keys, &own, &version).unwrap();
        let at = version_dir(&own);
        assert_eq!(
            std::fs::read(at.join("groth16_vk.bin")).unwrap(),
            b"own groth16_vk.bin"
        );
        assert_eq!(
            std::fs::read(at.join("groth16_circuit.bin")).unwrap(),
            b"groth16_circuit.bin"
        );
        assert!(at
            .join("groth16_circuit.bin")
            .symlink_metadata()
            .unwrap()
            .is_symlink());
        assert!(at.join(".complete").exists());
        assert!(!keys.join("groth16_pk.bin").exists());
        install(&keys, &own, &version).unwrap();
        assert!(use_setup(&tmp.join("none")).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
