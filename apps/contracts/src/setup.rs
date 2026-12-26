//! A holder's own Groth16 setup of SP1's wrap circuit (docs/sp1.md, "A
//! setup of her own"), as she hands it to a hub: what both sides of the
//! upload agree on.
//!
//! She makes it with `licash-setup make` (one contribution to each phase
//! of gnark's MPC setup): a transcript of two parts and its verifying key,
//! whose [`lichen_babe::sp1::Key::digest`] names it. She first pays the
//! hub's fee for such a contract ([`SETUP_PAID`]): a spend of her notes
//! whose public fee is that much beyond the fee due for the spend itself,
//! which buys one verdict on the setup. She then PUTs each part at
//! [`SETUP_PART`]. The hub checks the transcript, derives the keys from it,
//! proves a test statement under them and, once that verifies under her
//! key, holds it ready: GET [`SETUP`] says how far it got ([`Status`]). She
//! then opens contracts under it, the fee more.
//!
//! A hub may take setups on BLS12-381 too, at routes of their own
//! ([`routes`]), made with `licash-setup-bls12-381`. A setup's curve is
//! that of the route it is handed to and of the contract's graph: its
//! files record none.

use lichen_babe::sp1::Key;
use lichen_babe::Suite;
use serde::{Deserialize, Serialize};

/// The key of a setup on `suite`, of its `groth16_vk.bin`.
pub fn key(suite: Suite, vk: &[u8]) -> anyhow::Result<Key> {
    Key::from_verified_setup(suite, vk)
}

/// GET: the [`Status`] of the setup `digest` (hex) at the hub.
pub const SETUP: &str = "/v1/contracts/setups/{digest}";
/// POST a `licash_api::Release`, the spend of notes that pays the setup
/// `digest` (hex): the hub's fee for such a contract at least, besides the
/// fee of the spend itself, both in the spend's public fee (no output pays
/// it). The hub releases it and, if it pays enough, takes the setup for one
/// check: the setup's [`Status`]. One spend pays one setup.
pub const SETUP_PAID: &str = "/v1/contracts/setups/{digest}/paid";
/// The header a hub sets, to [`SPEND_USED`], on its refusal (409) of a
/// spend posted to [`SETUP_PAID`] that it released and that buys no check
/// of the setup, nor ever will: it paid for a check that was had, or for
/// another setup. She pays again on it alone: no other refusal, and
/// nothing a refusal says in words, tells her that a payment is used up.
pub const SPEND: &str = "licash-spend";
/// What [`SPEND`] says of such a spend.
pub const SPEND_USED: &str = "used";
/// PUT a part (`phase1` or `phase2`, [`Part`]) of the transcript of the
/// setup `digest` (hex), its bytes the body, once it is paid: the setup's
/// [`Status`]. Refused with 402 until then.
pub const SETUP_PART: &str = "/v1/contracts/setups/{digest}/{part}";

/// [`SETUP`], of a setup on BLS12-381.
pub const SETUP_BLS12_381: &str = "/v1/contracts/setups-bls12-381/{digest}";
/// [`SETUP_PAID`], of a setup on BLS12-381: the same fee.
pub const SETUP_PAID_BLS12_381: &str = "/v1/contracts/setups-bls12-381/{digest}/paid";
/// [`SETUP_PART`], of a setup on BLS12-381.
pub const SETUP_PART_BLS12_381: &str = "/v1/contracts/setups-bls12-381/{digest}/{part}";

/// The routes of the setups of one curve.
pub struct Routes {
    /// [`SETUP`] or [`SETUP_BLS12_381`].
    pub status: &'static str,
    /// [`SETUP_PAID`] or [`SETUP_PAID_BLS12_381`].
    pub paid: &'static str,
    /// [`SETUP_PART`] or [`SETUP_PART_BLS12_381`].
    pub part: &'static str,
}

/// The routes of the setups on `suite`.
pub const fn routes(suite: Suite) -> Routes {
    match suite {
        Suite::Bn254 => Routes {
            status: SETUP,
            paid: SETUP_PAID,
            part: SETUP_PART,
        },
        Suite::Bls12_381 => Routes {
            status: SETUP_BLS12_381,
            paid: SETUP_PAID_BLS12_381,
            part: SETUP_PART_BLS12_381,
        },
    }
}

/// The domain of SP1's wrap circuit (v6.1.0): 2^24.
const DOMAIN: u64 = 1 << 24;
/// A challenge as gnark writes it.
const CHALLENGE: u64 = 1 + 32;

/// A part of a setup's transcript, as `licash-setup` writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Phase1,
    Phase2,
}

impl Part {
    pub const ALL: [Part; 2] = [Part::Phase1, Part::Phase2];

    /// Its name in [`SETUP_PART`], and its file's without `.bin`.
    pub fn name(self) -> &'static str {
        match self {
            Part::Phase1 => "phase1",
            Part::Phase2 => "phase2",
        }
    }

    pub fn parse(name: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Its file, as `licash-setup` writes it.
    pub fn file(self) -> String {
        format!("{}.bin", self.name())
    }

    /// The sizes in bytes a part may be on `suite`, for SP1's circuit and
    /// one contribution to each phase: Phase 1 exactly (`phase1Size` of
    /// `licash-setup`, of `licash-setup-bls12-381`), Phase 2 at most 2 GiB
    /// on BN254 and 3 GiB on BLS12-381 (its commitments to the circuit's
    /// private wires and its 2^24 - 1 points of Z: the checker checks its
    /// exact size before it reads it). A part of another is refused before
    /// a byte of it is kept.
    pub fn sizes(self, suite: Suite) -> std::ops::RangeInclusive<u64> {
        let n = DOMAIN;
        // A compressed point of G1 and of G2, and the most of Phase 2.
        let (g1, g2, most) = match suite {
            Suite::Bn254 => (32, 64, 2 << 30),
            Suite::Bls12_381 => (48, 96, 3 << 30),
        };
        // A contribution's proof of knowledge.
        let proof = g1 + g2;
        match self {
            // its three proofs, n, [β]₂, [τⁱ]₁ (2n-2), [τⁱ]₂ (n-1),
            // [βτⁱ]₁ and [ατⁱ]₁ (n each), its challenge
            Part::Phase1 => {
                let size =
                    3 * proof + 8 + g2 + (2 * n - 2) * g1 + (n - 1) * g2 + 2 * n * g1 + CHALLENGE;
                size..=size
            }
            // no commitments, [δ]₁, then at least Z (n-1), [δ]₂, its
            // proof, its challenge
            Part::Phase2 => (2 + g1 + 8 + (n - 1) * g1 + g2 + proof + CHALLENGE)..=most,
        }
    }

    /// Whether a part can be of `length` bytes on `suite`: within
    /// [`Part::sizes`] and, of Phase 2, its least and a whole number of
    /// compressed points of G1. `phase2Size(pkk, z)` of `sp1/setup` and of
    /// `sp1/setup-bls12-381` is that least and a point for each of the `pkk`
    /// private wires of the circuit, and their `verify` refuses a transcript
    /// of any other size. A hub checks an upload against [`Part::sizes`]
    /// alone.
    pub fn can_be(self, suite: Suite, length: u64) -> bool {
        let point = match suite {
            Suite::Bn254 => 32,
            Suite::Bls12_381 => 48,
        };
        let sizes = self.sizes(suite);
        sizes.contains(&length) && (length - sizes.start()).is_multiple_of(point)
    }
}

/// How far a setup got at a hub ([`SETUP`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    /// Not paid for: nothing of it is taken ([`SETUP_PAID`]).
    Unpaid,
    /// Paid for, and the hub holds nothing of it.
    Absent,
    /// The parts of its transcript the hub holds whole: the others to PUT.
    Uploading { parts: Vec<Part> },
    /// Whole, waiting for its check.
    Queued,
    /// Its transcript being checked, and the keys derived (hours).
    Verifying,
    /// Its keys installed, a test statement being proven under them.
    Testing,
    /// Contracts open under it.
    Ready,
    /// Refused, and why: no contract opens under it.
    Failed { reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts' sizes are those `licash-setup` writes for SP1's circuit:
    /// Phase 1 as the spike measured it (3,221,225,737 bytes).
    #[test]
    fn a_parts_size_is_that_of_sp1s_circuit() {
        assert_eq!(
            Part::Phase1.sizes(Suite::Bn254),
            3_221_225_737..=3_221_225_737
        );
        assert!(Part::Phase2.sizes(Suite::Bn254).contains(&(1 << 30)));
        assert_eq!(Part::parse("phase2"), Some(Part::Phase2));
        assert_eq!(Part::parse("phase3"), None);
        assert_eq!(Part::Phase2.file(), "phase2.bin");
    }

    /// On BLS12-381 they are those of `phase1Size` and of `phase2Size`
    /// (`sp1/setup-bls12-381`) with no wire committed to, gnark's points of
    /// 48 and 96 bytes.
    #[test]
    fn a_parts_size_on_bls12_381_is_that_of_its_points() {
        let n: u64 = 1 << 24;
        let (g1, g2, proof, challenge) = (48, 96, 48 + 96, 1 + 32);
        let phase1 = 3 * proof + 8 + g2 + (2 * n - 2) * g1 + (n - 1) * g2 + 2 * n * g1 + challenge;
        assert_eq!(phase1, 4_831_838_585);
        assert_eq!(Part::Phase1.sizes(Suite::Bls12_381), phase1..=phase1);
        let least = 2 + g1 + 4 + 4 + (n - 1) * g1 + g2 + proof + challenge;
        assert_eq!(Part::Phase2.sizes(Suite::Bls12_381), least..=3 << 30);
    }

    #[test]
    fn a_part_can_be_of_its_least_and_whole_points_of_g1_alone() {
        for (suite, point) in [(Suite::Bn254, 32), (Suite::Bls12_381, 48)] {
            let (least, most) = Part::Phase2.sizes(suite).into_inner();
            let can = |length| Part::Phase2.can_be(suite, length);
            assert!(can(least) && can(least + point));
            assert!(!can(least - point) && !can(least + 1) && !can(least + point - 1));
            let last = most - (most - least) % point;
            assert!(last < most && can(last));
            assert!(!can(most) && !can(last + point));

            let exact = *Part::Phase1.sizes(suite).start();
            assert!(Part::Phase1.can_be(suite, exact));
            for off in [exact - point, exact - 1, exact + 1, exact + point] {
                assert!(!Part::Phase1.can_be(suite, off));
            }
        }
    }

    #[test]
    fn a_status_says_its_state_by_name() {
        let s = serde_json::to_value(Status::Uploading {
            parts: vec![Part::Phase1],
        })
        .unwrap();
        assert_eq!(
            s,
            serde_json::json!({"state": "uploading", "parts": ["phase1"]})
        );
        assert_eq!(
            serde_json::to_value(Status::Unpaid).unwrap(),
            serde_json::json!({"state": "unpaid"})
        );
        let failed = Status::Failed {
            reason: "no".into(),
        };
        let back: Status = serde_json::from_value(serde_json::to_value(&failed).unwrap()).unwrap();
        assert_eq!(back, failed);
    }
}
