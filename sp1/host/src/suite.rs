//! The curve a Groth16 setup and its proofs are on, and what differs by it.
//! Named by the caller with `--suite`, BN254 without it: never told from a
//! key or a directory, so a key of another curve than the one named is
//! refused.

use std::path::Path;

use anyhow::{anyhow, bail, ensure, Context, Result};
use ark_groth16::{prepare_verifying_key, Groth16};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Suite {
    Bn254,
    Bls12381,
}

impl Suite {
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

    /// That this build proves Groth16 on this curve, `own` saying whether
    /// under a contract's own setup.
    pub fn check_prover(self, own: bool) -> Result<()> {
        match self {
            Suite::Bn254 => Ok(()),
            Suite::Bls12381 if !own => bail!(
                "SP1 has no public Groth16 setup on BLS12-381 yet: name a contract's own with --setup"
            ),
            Suite::Bls12381 => bail!(
                "this build does not prove on BLS12-381: it proves with SP1's release, on BN254 \
                 alone, and SP1's prover on BLS12-381 (succinctlabs/sp1#3086) is not built in"
            ),
        }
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

    #[test]
    fn this_build_proves_on_bn254_alone() {
        Suite::Bn254.check_prover(false).unwrap();
        Suite::Bn254.check_prover(true).unwrap();
        let e = Suite::Bls12381.check_prover(false).unwrap_err();
        assert!(e.to_string().contains("no public Groth16 setup"), "{e}");
        let e = Suite::Bls12381.check_prover(true).unwrap_err();
        assert!(e.to_string().contains("does not prove"), "{e}");
    }
}
