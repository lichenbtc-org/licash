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

use lichen_babe::sp1::Key;
use serde::{Deserialize, Serialize};

/// The key of a setup, of its `groth16_vk.bin`. Its files record no curve,
/// and no contract is in hand where they are read: every setup is of the
/// curve of the first graph Licash builds.
pub fn key(vk: &[u8]) -> anyhow::Result<Key> {
    let graph = licash::recovery::PI1_ALONE_FROM;
    Key::from_verified_setup(licash_contract::suite(graph), vk)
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

/// The domain of SP1's wrap circuit (v6.1.0): 2^24.
const DOMAIN: u64 = 1 << 24;
/// A compressed BN254 point of G1, and of G2.
const G1: u64 = 32;
const G2: u64 = 64;
/// A contribution's proof of knowledge, and a challenge as gnark writes it.
const PROOF: u64 = G1 + G2;
const CHALLENGE: u64 = 1 + 32;
/// The most bytes of a Phase 2 transcript a hub keeps: its commitments to
/// the circuit's private wires (32 bytes each) and its Z (2^24 - 1 points)
/// are about 1 GB. `licash-setup verify` checks its exact size before it
/// reads it.
const PHASE2_MAX: u64 = 2 << 30;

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

    /// The sizes in bytes a part may be, for SP1's circuit and one
    /// contribution to each phase: Phase 1 exactly (`licash-setup`'s
    /// `phase1Size`), Phase 2 at most `PHASE2_MAX`. A part of another is
    /// refused before a byte of it is kept.
    pub fn sizes(self) -> std::ops::RangeInclusive<u64> {
        let n = DOMAIN;
        match self {
            // its three proofs, n, [β]₂, [τⁱ]₁ (2n-2), [τⁱ]₂ (n-1),
            // [βτⁱ]₁ and [ατⁱ]₁ (n each), its challenge
            Part::Phase1 => {
                let size =
                    3 * PROOF + 8 + G2 + (2 * n - 2) * G1 + (n - 1) * G2 + 2 * n * G1 + CHALLENGE;
                size..=size
            }
            // no commitments, [δ]₁, then at least Z (n-1), [δ]₂, its
            // proof, its challenge
            Part::Phase2 => (2 + G1 + 8 + (n - 1) * G1 + G2 + PROOF + CHALLENGE)..=PHASE2_MAX,
        }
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
        assert_eq!(Part::Phase1.sizes(), 3_221_225_737..=3_221_225_737);
        assert!(Part::Phase2.sizes().contains(&(1 << 30)));
        assert_eq!(Part::parse("phase2"), Some(Part::Phase2));
        assert_eq!(Part::parse("phase3"), None);
        assert_eq!(Part::Phase2.file(), "phase2.bin");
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
