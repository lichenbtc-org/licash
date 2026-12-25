//! Each party's secrets for one contract: its own only.
//!
//! The holder's sign her side of the graph, her request (`b` and `E`, one
//! time each) and her claim's publication, and garble her instances; the
//! hub's sign its side, its response (`b′`, one time) and its assertion
//! (a key for π1, Winternitz from graph 18 and Lamport before it), and
//! pre-sign her challenge (adaptor keys).
//!
//! Each side derives all of them from one secret of the opening's, under
//! [`DERIVATION`]: the holder from her seed and the opening's id, the hub
//! from a secret it draws for that opening alone. A resumed opening
//! derives them again (her instances too, from her garbler's seed), so the
//! derivation is a stored format: a known-answer test pins it.
//!
//! Neither root takes the opening's curve: the opening requires instead
//! that no root be of two openings, of one curve or of two. Her id is
//! drawn fresh by [`Holder::start`](crate::opening::Holder::start) and the
//! hub's secret by [`Hub::new`](crate::opening::Hub::new), each from the
//! system's randomness, and each is stored with its quote, whose graph is
//! of one curve ([`crate::suite`]): a snapshot of another curve than its
//! format says, or a message of the other curve's version, is refused, so
//! a resumed opening derives its keys on the curve it began on. A caller
//! deriving keys itself owes the same: a curve in the root would guard
//! only a root used twice, which on one curve already can compromise the
//! one-time keys and her garbler's kept secrets. Of the keys made here,
//! only the hub's for π1 and its adaptor keys take the curve, by its
//! digits.
//!
//! No key here is any wallet root's: her claim key is the contract's own,
//! so a claim names no note owner beyond the contract.

use licash::crypto::tagged_hash;
use lichen_babe::reveal::{AdaptorKeys, LamportKey, WotsKey};
use lichen_btc::bitcoin::key::Keypair;
use lichen_btc::bitcoin::secp256k1::XOnlyPublicKey;
use lichen_btc::keys::{xonly, Seed};
use lichen_contract::{PartyKeys, Role};
use lichen_wots::{WotsParams, WotsSecret};

use crate::graph::{HolderPub, HubPi1, HubPub, Pi1Signed};

/// The version of the derivations below. Another derivation is another
/// version: a stored opening says which it was derived under.
pub const DERIVATION: u8 = 2;

/// The holder's secrets for one contract.
pub struct HolderKeys {
    pub party: PartyKeys,
    /// Her one-time keys for `b` (4 bytes: the payout's bits read it) and
    /// `E` (32 bytes, her claim's digest).
    pub b: WotsSecret,
    pub e: WotsSecret,
    /// The key her claim's publication is signed with.
    pub claim: Keypair,
    /// Her instances' seed: her dealing and every instance come from it.
    pub garbler: Seed,
    /// The bytes of `garbler`, which a seed does not give: for a job of
    /// garbling sent to another worker ([`crate::garbling`]).
    pub garbler_bytes: [u8; 32],
}

impl HolderKeys {
    /// The holder's keys of opening `id`, from her seed: the same on
    /// resuming it, another opening's keys under another id.
    pub fn derive(seed: &[u8; 32], id: &[u8; 32]) -> Self {
        let root = Seed::new(tagged_hash(
            "licash/contract/holder",
            &[&[DERIVATION], seed, id],
        ));
        Self {
            party: PartyKeys::from_seed(Role::User, root.child("party")),
            b: WotsSecret::from_entropy(WotsParams::for_bytes(4), root.derive_bytes("b")),
            e: WotsSecret::from_entropy(WotsParams::for_bytes(32), root.derive_bytes("e")),
            claim: root.keypair("claim"),
            garbler: root.child("garbler"),
            garbler_bytes: root.derive_bytes("child/garbler"),
        }
    }

    /// Her one-time keys' public halves, which the graph compiles with.
    pub fn public(&self) -> HolderPub {
        HolderPub {
            b_key: self.b.public(),
            e_key: self.e.public(),
        }
    }

    pub fn claim_key(&self) -> XOnlyPublicKey {
        xonly(&self.claim)
    }

    /// Her BIP340 signature of `digest` with the claim key: what asks the
    /// hub for the evidence of its response, which only she is shown.
    pub fn sign_as_claim(&self, digest: &[u8; 32]) -> [u8; 64] {
        use lichen_btc::bitcoin::secp256k1::{Message, Secp256k1};
        let message = Message::from_digest(*digest);
        Secp256k1::signing_only()
            .sign_schnorr_no_aux_rand(&message, &self.claim)
            .serialize()
    }
}

/// The hub's secrets for one contract.
pub struct HubKeys {
    pub party: PartyKeys,
    /// Its one-time key for `b′`.
    pub b: WotsSecret,
    /// Its one-time key for π1, which its graph says how (Lamport or
    /// Winternitz), and its adaptor keys, one a digit and value.
    pub pi1: Pi1Key,
    pub adaptor: AdaptorKeys,
}

/// The hub's one-time key for π1: the kind its graph's `assert` verifies
/// ([`licash::recovery::pi1_wots`]).
pub enum Pi1Key {
    Lamport(LamportKey),
    Wots(WotsKey),
}

impl Pi1Key {
    pub fn public(&self) -> HubPi1 {
        match self {
            Pi1Key::Lamport(key) => HubPi1::Lamport(key.public()),
            Pi1Key::Wots(key) => HubPi1::Wots(key.public()),
        }
    }

    /// The signature on π1's `digits`.
    pub fn sign(&self, digits: &[u8]) -> Pi1Signed {
        match self {
            Pi1Key::Lamport(key) => Pi1Signed::Lamport(key.sign(digits)),
            Pi1Key::Wots(key) => Pi1Signed::Wots(key.sign(digits)),
        }
    }
}

impl HubKeys {
    /// The hub's keys of one opening of a graph before the slim one
    /// ([`licash::recovery::SLIM_FROM`]), a Lamport key for π1: as
    /// [`HubKeys::for_graph`] of any such graph.
    pub fn from_secret(secret: &[u8; 32]) -> Self {
        Self::for_graph(secret, 0)
    }

    /// The hub's keys of one opening of graph `graph`, from a secret drawn
    /// for it alone: a one-time key signs once, and two openings under one
    /// secret would share it. Its key for π1 is the one `graph` verifies,
    /// derived under a child of the prover's of its own; no other is made.
    pub fn for_graph(secret: &[u8; 32], graph: u32) -> Self {
        let root = Seed::new(tagged_hash("licash/contract/hub", &[&[DERIVATION], secret]));
        let prover = root.child("prover");
        let suite = crate::suite(graph).expect("keys of a graph whose curve its caller checked");
        let pi1 = match licash::recovery::pi1_wots(graph) {
            true => Pi1Key::Wots(WotsKey::new(suite, &prover.child("pi1-wots"))),
            false => Pi1Key::Lamport(LamportKey::new(&prover, suite.digits())),
        };
        Self {
            party: PartyKeys::from_seed(Role::Hub, root.child("party")),
            b: WotsSecret::from_entropy(WotsParams::for_bytes(4), root.derive_bytes("b")),
            pi1,
            adaptor: AdaptorKeys::new(&prover, suite.digits()),
        }
    }

    pub fn public(&self) -> HubPub {
        HubPub {
            b_key: self.b.public(),
            pi1: self.pi1.public(),
            adaptor: self.adaptor.public(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Writer;
    use lichen_btc::bitcoin::hashes::{sha256, Hash as _};

    fn hex(bytes: &[u8]) -> String {
        sha256::Hash::hash(bytes).to_string()
    }

    /// A resumed opening derives its keys again, her instances too: what
    /// a secret derives must never change.
    #[test]
    fn a_secret_derives_the_same_keys_always() {
        let a = HolderKeys::derive(&[1; 32], &[2; 32]);
        let mut w = Writer::default();
        w.party(&a.party.public());
        w.holder_pub(&a.public());
        w.bytes(&a.claim_key().serialize());
        w.bytes(&a.garbler.derive_bytes("probe"));
        let holder = hex(&w.0);

        let h = HubKeys::from_secret(&[4; 32]);
        let mut w = Writer::default();
        w.party(&h.party.public());
        w.hub_pub(&h.public());
        let hub = hex(&w.0);
        assert_eq!(
            [holder.as_str(), hub.as_str()],
            [
                "1782c609cc8b8dd029aca152570717e3de400cc38d8cddddd4e30351e1e64267",
                "1cd67206c983e810b11ffd28b82f1aa26dfb7b45a3a4c623fea26e0b104f269c"
            ],
            "derivation {DERIVATION} changed"
        );
    }

    /// A graph of the Winternitz π1 derives its key under a child of the
    /// prover's of its own: the adaptor keys, the party and `b′` are the
    /// graph before's, the key for π1 is a Winternitz one of its own, and
    /// only the kind its graph asks is made. Pinned, as it is stored by
    /// seed.
    #[test]
    fn the_slim_graph_derives_a_winternitz_key_beside_unchanged_keys() {
        use licash::recovery::SLIM_FROM;
        let before = HubKeys::for_graph(&[4; 32], SLIM_FROM - 1);
        let slim = HubKeys::for_graph(&[4; 32], SLIM_FROM);
        assert!(matches!(before.pi1, Pi1Key::Lamport(_)));
        assert!(matches!(slim.pi1, Pi1Key::Wots(_)));
        assert_eq!(before.party.public().funding, slim.party.public().funding);
        assert_eq!(before.b.public(), slim.b.public());
        assert_eq!(before.adaptor.public(), slim.adaptor.public());
        assert_eq!(
            HubKeys::from_secret(&[4; 32]).public(),
            before.public(),
            "the keys of the graphs before are as they were"
        );
        let mut w = Writer::default();
        w.hub_pub(&slim.public());
        assert_eq!(
            hex(&w.0),
            "6dac67fd767290340efec532abfacc70cac519ddbeee81c597b09e89ae18e528",
            "derivation {DERIVATION} of graph 18 changed"
        );
    }

    /// The graph on BLS12-381 derives the hub's keys under the root of
    /// every graph: the party and `b′` are graph 18's, the key for π1 and
    /// the adaptor keys are of its curve's digits. Pinned, as a resumed
    /// opening of it derives them again.
    #[test]
    fn the_graph_on_bls12_381_derives_its_keys_under_the_same_root() {
        use licash::recovery::SLIM_FROM;
        let slim = HubKeys::for_graph(&[4; 32], SLIM_FROM);
        let bls = HubKeys::for_graph(&[4; 32], crate::BLS12_381_GRAPH);
        assert!(matches!(bls.pi1, Pi1Key::Wots(_)));
        assert_eq!(slim.party.public(), bls.party.public());
        assert_eq!(slim.b.public(), bls.b.public());
        assert_ne!(slim.public().pi1, bls.public().pi1);
        assert_ne!(slim.adaptor.public(), bls.adaptor.public());
        let mut w = Writer::default();
        w.hub_pub(&bls.public());
        assert_eq!(
            hex(&w.0),
            "b8e7f63f5a5ca5416f378e41bf0e56185a008b9893af117a94748d3f289a2d9d",
            "derivation {DERIVATION} of graph {} changed",
            crate::BLS12_381_GRAPH
        );
    }

    /// One opening's keys are no other's: the holder's under another id,
    /// the hub's under another secret.
    #[test]
    fn each_opening_has_keys_of_its_own() {
        let claim = |k: &HolderKeys| k.claim_key();
        let a = HolderKeys::derive(&[1; 32], &[2; 32]);
        assert_eq!(claim(&a), claim(&HolderKeys::derive(&[1; 32], &[2; 32])));
        assert_ne!(claim(&a), claim(&HolderKeys::derive(&[1; 32], &[3; 32])));
        assert_ne!(claim(&a), claim(&HolderKeys::derive(&[3; 32], &[2; 32])));
        assert_ne!(claim(&a), a.party.public().payment);
        let (h, other) = (
            HubKeys::from_secret(&[4; 32]),
            HubKeys::from_secret(&[5; 32]),
        );
        assert_ne!(h.public().pi1, other.public().pi1);
        assert_ne!(h.party.public().funding, other.party.public().funding);
    }

    /// The bytes kept of her garbler's seed are the seed's: a worker given
    /// them garbles the same instances.
    #[test]
    fn the_garbler_bytes_are_the_garblers_seed() {
        let keys = HolderKeys::derive(&[1; 32], &[2; 32]);
        let again = Seed::new(keys.garbler_bytes);
        for label in ["garbler", "dealing", "instance/1"] {
            assert_eq!(again.derive_bytes(label), keys.garbler.derive_bytes(label));
        }
    }
}
