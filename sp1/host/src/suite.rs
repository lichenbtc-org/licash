//! The curve a Groth16 setup and its proofs are on, and what differs by it.
//! Named by the caller with `--suite`, BN254 without it: never told from a
//! key or a directory, so a key of another curve than the one named is
//! refused.

use std::path::Path;

use anyhow::{anyhow, bail, ensure, Context, Result};
use ark_groth16::{prepare_verifying_key, Groth16};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Suite {
    #[default]
    Bn254,
    Bls12381,
}

impl Suite {
    /// The curve this build proves Groth16 on.
    pub const PROVER: Suite = if cfg!(feature = "prove-bls12-381") {
        Suite::Bls12381
    } else {
        Suite::Bn254
    };

    pub fn name(self) -> &'static str {
        match self {
            Suite::Bn254 => "bn254",
            Suite::Bls12381 => "bls12-381",
        }
    }

    fn named(name: &str) -> Result<Self> {
        [Suite::Bn254, Suite::Bls12381]
            .into_iter()
            .find(|s| s.name() == name)
            .with_context(|| format!("no suite {name}: bn254 or bls12-381"))
    }

    /// The length of a verifying key of SP1's wrap circuit.
    fn key_len(self) -> usize {
        match self {
            Suite::Bn254 => 492,
            Suite::Bls12381 => 732,
        }
    }

    /// The length of a Groth16 seal.
    pub fn seal_len(self) -> usize {
        match self {
            Suite::Bn254 => 256,
            Suite::Bls12381 => 384,
        }
    }

    /// The release's recursion root, as this curve's proofs carry it.
    pub fn recursion_root(self) -> [u8; 32] {
        match self {
            Suite::Bn254 => *sp1_verifier::VK_ROOT_BYTES,
            Suite::Bls12381 => *sp1_verifier_bls12_381::VK_ROOT_BYTES,
        }
    }

    /// That `key` is a verifying key of the wrap circuit on this curve.
    pub fn check_key(self, key: &[u8]) -> Result<()> {
        ensure!(
            key.len() == self.key_len(),
            "not a {} Groth16 key: {} bytes (bn254's are {}, bls12-381's {})",
            self.name(),
            key.len(),
            Suite::Bn254.key_len(),
            Suite::Bls12381.key_len()
        );
        let loaded = match self {
            Suite::Bn254 => sp1_verifier::load_ark_groth16_verifying_key_from_bytes(key)
                .map(drop)
                .map_err(|e| anyhow!("{e:?}")),
            Suite::Bls12381 => {
                sp1_verifier_bls12_381::load_ark_groth16_verifying_key_from_bytes(key)
                    .map(drop)
                    .map_err(|e| anyhow!("{e:?}"))
            }
        };
        loaded.with_context(|| format!("not a {} Groth16 key", self.name()))
    }

    /// [`Suite::check_key`] of the key in the file at `path`.
    pub fn check_key_at(self, path: &Path) -> Result<()> {
        let key = std::fs::read(path)
            .with_context(|| format!("the Groth16 key at {}", path.display()))?;
        self.check_key(&key)
            .with_context(|| format!("the Groth16 key at {}", path.display()))
    }

    /// That `proof`, a seal, proves under `key` that the program `id` halted
    /// with exit code 0 and `public_values`, under the release's recursion
    /// root and nonce 0.
    pub fn verify(
        self,
        proof: &[u8],
        public_values: &[u8],
        id: &[u8; 32],
        key: &[u8],
    ) -> Result<()> {
        macro_rules! verify {
            ($sp1:ident, $curve:ty) => {{
                let err = |e| anyhow!("{e:?}");
                let ark = $sp1::load_ark_proof_from_bytes(proof).map_err(err)?;
                let vk = $sp1::load_ark_groth16_verifying_key_from_bytes(key).map_err(err)?;
                let inputs = $sp1::load_ark_public_inputs_from_bytes(
                    id,
                    &$sp1::hash_public_inputs(public_values),
                    &[0; 32],
                    &self.recursion_root(),
                    &[0; 32],
                );
                Groth16::<$curve>::verify_proof(&prepare_verifying_key(&vk), &ark, &inputs)?
            }};
        }
        let ok = match self {
            Suite::Bn254 => verify!(sp1_verifier, ark_bn254::Bn254),
            Suite::Bls12381 => verify!(sp1_verifier_bls12_381, ark_bls12_381::Bls12_381),
        };
        ensure!(ok, "the Groth16 proof does not verify under its key");
        Ok(())
    }

    /// That this build proves on this curve, `own` saying whether under a
    /// contract's own setup.
    pub fn check_prover(self, own: bool) -> Result<()> {
        match self {
            Suite::Bls12381 if !own => bail!(
                "SP1 has no public Groth16 setup on BLS12-381 yet: name a contract's own with --setup"
            ),
            suite if suite == Self::PROVER => Ok(()),
            Suite::Bls12381 => bail!(
                "this build does not prove on BLS12-381: it proves with SP1's release, on BN254 \
                 alone (licash-sp1-bls12-381 proves on BLS12-381)"
            ),
            Suite::Bn254 => bail!(
                "this build does not prove on BN254: it proves with SP1's pull request \
                 (succinctlabs/sp1#3086), on BLS12-381 alone (licash-sp1 proves on BN254)"
            ),
        }
    }

    /// That `seal`, a kept export's, in hex, is a seal on this curve: the two
    /// builds keep their exports alike, and one is never taken for the other's.
    pub fn check_kept(self, export: &[u8]) -> Result<()> {
        let export: serde_json::Value = serde_json::from_slice(export).context("the kept proof")?;
        ensure!(
            export["seal"].as_str().map(str::len) == Some(2 * self.seal_len()),
            "the kept proof has no {} seal",
            self.name()
        );
        Ok(())
    }

    /// Before SP1 is asked for a Groth16 proof with the setup at `dir`: that
    /// the pull request's SDK reads it and nothing else. Without `.complete`
    /// it downloads SP1's public setup, which is BN254's, over `dir`; in
    /// development mode it reads another directory.
    #[cfg(any(feature = "prove-bls12-381", test))]
    pub fn check_setup(self, dir: &Path, mode: Option<&str>) -> Result<()> {
        ensure!(
            mode != Some("dev"),
            "SP1_CIRCUIT_MODE=dev proves with development keys, not the setup named: unset it"
        );
        ensure!(
            dir.join(".complete").is_file(),
            "no setup installed at {} (setup-install)",
            dir.display()
        );
        self.check_key_at(&dir.join("groth16_vk.bin"))
    }
}

/// `args` without `--suite <name>`, and that suite, if named.
pub fn take_suite(args: Vec<String>) -> Result<(Vec<String>, Option<Suite>)> {
    let mut rest = Vec::new();
    let mut suite = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--suite" => {
                ensure!(suite.is_none(), "--suite given twice");
                suite = Some(Suite::named(&args.next().context("--suite needs a name")?)?);
            }
            _ => rest.push(arg),
        }
    }
    Ok((rest, suite))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A real Groth16 proof of the signet statement program on BLS12-381:
    /// its verifying key, the proof as SP1's SDK wrote it and the public
    /// values. The keys are a single party's development setup, never to be
    /// trusted: tests only.
    pub(crate) const BLS_KEY: &[u8] =
        include_bytes!("../fixtures/sp1_bls12_381_dev_groth16_vk.bin");
    pub(crate) const BLS_PROOF: &[u8] = include_bytes!("../fixtures/sp1_bls12_381_dev_proof.bin");
    pub(crate) const BLS_VALUES: &[u8] =
        include_bytes!("../fixtures/sp1_bls12_381_dev_public_values.bin");

    #[test]
    fn a_suite_is_named_apart_from_the_command() {
        let args = |a: &[&str]| take_suite(a.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            args(&["setup-test", "--suite", "bls12-381", "work"]).unwrap(),
            (
                vec!["setup-test".into(), "work".into()],
                Some(Suite::Bls12381)
            )
        );
        assert_eq!(
            args(&["--suite", "bn254", "probe"]).unwrap(),
            (vec!["probe".into()], Some(Suite::Bn254))
        );
        assert_eq!(args(&["probe"]).unwrap(), (vec!["probe".into()], None));
        for bad in [
            &["--suite"][..],
            &["--suite", "bls"],
            &["--suite", "bn254", "--suite", "bn254"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_key_is_of_the_named_curve_or_refused() {
        let bn = *sp1_verifier::GROTH16_VK_BYTES;
        Suite::Bn254.check_key(bn).unwrap();
        Suite::Bls12381.check_key(BLS_KEY).unwrap();
        for (suite, key) in [(Suite::Bn254, BLS_KEY), (Suite::Bls12381, bn)] {
            let e = format!("{:#}", suite.check_key(key).unwrap_err());
            assert!(e.contains("bn254") && e.contains("bls12-381"), "{e}");
            assert!(e.starts_with(&format!("not a {} ", suite.name())), "{e}");
        }
        for suite in [Suite::Bn254, Suite::Bls12381] {
            assert!(suite.check_key(&vec![0xff; suite.key_len()]).is_err());
        }
    }

    #[cfg(feature = "prove-bn254")]
    #[test]
    fn this_build_proves_on_bn254_alone() {
        Suite::Bn254.check_prover(false).unwrap();
        Suite::Bn254.check_prover(true).unwrap();
        let e = Suite::Bls12381.check_prover(false).unwrap_err();
        assert!(e.to_string().contains("no public Groth16 setup"), "{e}");
        let e = Suite::Bls12381.check_prover(true).unwrap_err();
        assert!(e.to_string().contains("does not prove"), "{e}");
    }

    #[cfg(feature = "prove-bls12-381")]
    #[test]
    fn this_build_proves_on_bls12_381_under_a_setup_alone() {
        Suite::Bls12381.check_prover(true).unwrap();
        let e = Suite::Bls12381.check_prover(false).unwrap_err();
        assert!(e.to_string().contains("no public Groth16 setup"), "{e}");
        for own in [false, true] {
            let e = Suite::Bn254.check_prover(own).unwrap_err();
            assert!(e.to_string().contains("does not prove on BN254"), "{e}");
        }
    }

    #[test]
    fn sp1_is_asked_to_prove_only_with_a_complete_setup_of_the_curve() {
        let dir = tempfile::tempdir().unwrap();
        let check = |mode| {
            Suite::Bls12381
                .check_setup(dir.path(), mode)
                .map_err(|e| format!("{e:#}"))
        };
        let keep = |name: &str, bytes: &[u8]| std::fs::write(dir.path().join(name), bytes).unwrap();
        keep("groth16_vk.bin", BLS_KEY);
        assert!(check(None).unwrap_err().contains("no setup installed"));
        keep(".complete", b"");
        check(None).unwrap();
        check(Some("release")).unwrap();
        assert!(check(Some("dev")).unwrap_err().contains("SP1_CIRCUIT_MODE"));
        keep("groth16_vk.bin", *sp1_verifier::GROTH16_VK_BYTES);
        assert!(check(None)
            .unwrap_err()
            .contains("not a bls12-381 Groth16 key"));
    }

    #[test]
    fn a_kept_export_is_of_its_curve_alone() {
        let export = |len| serde_json::json!({ "seal": "00".repeat(len) }).to_string();
        for suite in [Suite::Bn254, Suite::Bls12381] {
            suite
                .check_kept(export(suite.seal_len()).as_bytes())
                .unwrap();
        }
        for (suite, other) in [(Suite::Bn254, 384), (Suite::Bls12381, 256)] {
            assert!(suite.check_kept(export(other).as_bytes()).is_err());
            assert!(suite.check_kept(b"{}").is_err());
        }
    }
}
