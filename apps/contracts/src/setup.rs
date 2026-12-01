//! A holder's own Groth16 setup of SP1's wrap circuit (docs/sp1.md, "A
//! setup of her own"), as she hands it to a hub: what both sides of the
//! upload agree on.
//!
//! She makes it with `licash-setup make` (one contribution to each phase
//! of gnark's MPC setup): a transcript of two parts and its verifying key,
//! whose [`lichen_babe::sp1::Key::digest`] names it. She PUTs each part at
//! [`SETUP_PART`], signing for each with a confirmed coin of hers worth the
//! hub's fee for such a contract at least ([`upload_digest`]): the hub
//! takes one setup per coin, ever. The hub checks the transcript, derives
//! the keys from it, proves a test statement under them and, once that
//! verifies under her key, holds it ready: GET [`SETUP`] says how far it
//! got ([`Status`]). She then opens contracts under it, the fee more.

use serde::{Deserialize, Serialize};

/// GET: the [`Status`] of the setup `digest` (hex) at the hub.
pub const SETUP: &str = "/v1/contracts/setups/{digest}";
/// PUT a part (`phase1` or `phase2`, [`Part`]) of the transcript of the
/// setup `digest` (hex), its bytes the body, signed for with
/// [`COIN_HEADER`] and [`SIG_HEADER`]: the setup's [`Status`].
pub const SETUP_PART: &str = "/v1/contracts/setups/{digest}/{part}";
/// The coin an upload is signed for with, `<txid>:<vout>`: a confirmed
/// P2TR coin worth the hub's fee for her own setup at least.
pub const COIN_HEADER: &str = "licash-setup-coin";
/// The BIP-340 signature (hex) of [`upload_digest`] by the output key of
/// the coin [`COIN_HEADER`] names.
pub const SIG_HEADER: &str = "licash-setup-sig";

/// The tag of what the coin of an upload signs.
const UPLOAD_TAG: &str = "licash/setup-upload/v1";

/// What the coin `txid:vout` signs to upload the setup `digest`: that
/// setup and no other is the coin's at a hub.
pub fn upload_digest(digest: &[u8; 32], txid: &bitcoin::Txid, vout: u32) -> [u8; 32] {
    use bitcoin::hashes::Hash as _;
    licash::crypto::tagged_hash(
        UPLOAD_TAG,
        &[digest, &txid.to_byte_array(), &vout.to_be_bytes()],
    )
}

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
    /// `phase1Size`), Phase 2 at most [`PHASE2_MAX`]. A part of another is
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
    /// The hub holds nothing of it.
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
    use bitcoin::hashes::Hash as _;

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

    /// What a coin signs binds the setup and the coin.
    #[test]
    fn an_upload_binds_its_setup_and_coin() {
        let txid = bitcoin::Txid::from_byte_array([1; 32]);
        let one = upload_digest(&[2; 32], &txid, 0);
        assert_ne!(one, upload_digest(&[3; 32], &txid, 0));
        assert_ne!(one, upload_digest(&[2; 32], &txid, 1));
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
        let failed = Status::Failed {
            reason: "no".into(),
        };
        let back: Status = serde_json::from_value(serde_json::to_value(&failed).unwrap()).unwrap();
        assert_eq!(back, failed);
    }
}
