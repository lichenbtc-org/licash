mod common;

use common::mint;
use k256::Scalar;
use licash::Msat;
use licash::{
    address::{Ephemeral, OwnerKeys},
    authorization::{Authorization, Grant, PreparedGrant, SignedProposal},
    claim::Branch,
    note::{Derivation, IssuerKeys, Note},
    spend::{Output, Proposal},
    value::{ISSUED_PLAIN_BYTES, ISSUED_SEALED_BYTES},
};

const NOTE_TAG: &[u8] = b"LICASH-NT\x07";
/// Tag, `P ‖ Q`, `v`, `s`, context, index, then the issuance: a tag, `U`,
/// `V′` and `π_is` (`e`, `s_x`, `s_u`).
const PLAIN_NOTE_BYTES: usize = 10 + 64 + 8 + 32 + 32 + 4 + ISSUED_PLAIN_BYTES;

struct Fixture {
    keys: IssuerKeys,
    alice: OwnerKeys,
    inputs: Vec<(Derivation, Note)>,
    proposal: Proposal,
}

/// A note of `msat` to `owner`, issued in public.
fn issue(keys: &IssuerKeys, owner: &OwnerKeys, msat: u64) -> (Derivation, Note) {
    let d = Ephemeral::random()
        .derive(&owner.address(), Msat::from_msat(msat), Branch::Pay, 0)
        .unwrap();
    let note = mint(keys, &d);
    (d, note)
}

/// Alice spends 4,000 and 2,000 to Bob's 4,000 and her own 2,000.
fn fixture() -> Fixture {
    let keys = IssuerKeys::random();
    let (alice, bob) = (
        OwnerKeys::from_seed(&[1; 32]).unwrap(),
        OwnerKeys::from_seed(&[2; 32]).unwrap(),
    );
    let inputs = vec![issue(&keys, &alice, 4_000), issue(&keys, &alice, 2_000)];
    let e = Ephemeral::random();
    let out = |to: &OwnerKeys, msat, position| {
        Output::from_derivation(
            keys.keyset(),
            &e.derive(&to.address(), Msat::from_msat(msat), Branch::Pay, position)
                .unwrap(),
        )
        .unwrap()
    };
    let proposal = Proposal::new(
        keys.keyset(),
        inputs.iter().map(|(d, _)| d.message().clone()).collect(),
        e.public(),
        vec![out(&bob, 4_000, 0), out(&alice, 2_000, 1)],
        Msat::ZERO,
        None,
    )
    .unwrap();
    Fixture {
        keys,
        alice,
        inputs,
        proposal,
    }
}

impl Fixture {
    fn owners(&self) -> Vec<Scalar> {
        self.inputs
            .iter()
            .map(|(d, _)| {
                d.ownership()
                    .owner_secret(self.alice.spend_secret())
                    .unwrap()
            })
            .collect()
    }

    fn sign(&self, authorization: Authorization) -> SignedProposal {
        SignedProposal::sign(
            self.keys.keyset(),
            self.proposal.clone(),
            authorization,
            &self.owners(),
        )
        .unwrap()
    }

    fn grant(&self) -> Grant {
        PreparedGrant::new(&self.keys, &self.proposal)
            .unwrap()
            .offer()
    }
}

/// Every proper prefix and one trailing byte are refused by `decode`.
fn refuses_framing_errors(bytes: &[u8], decode: impl Fn(&[u8]) -> bool) {
    for n in 0..bytes.len() {
        assert!(!decode(&bytes[..n]), "prefix of {n} bytes");
    }
    assert!(!decode(&[bytes, &[0]].concat()), "trailing byte");
    let mut tag = bytes.to_vec();
    tag[0] ^= 1;
    assert!(!decode(&tag), "tag");
}

#[test]
fn notes_roundtrip_and_decode_only_under_their_keyset() {
    let f = fixture();
    let keyset = f.keys.keyset();
    let note = &f.inputs[0].1;
    let bytes = note.to_bytes();
    assert_eq!(&bytes[..NOTE_TAG.len()], NOTE_TAG);
    assert_eq!(bytes.len(), PLAIN_NOTE_BYTES);
    assert_eq!(&Note::from_bytes(keyset, &bytes).unwrap(), note);
    refuses_framing_errors(&bytes, |b| Note::from_bytes(keyset, b).is_ok());
    assert!(Note::from_bytes(IssuerKeys::random().keyset(), &bytes).is_err());
}

#[test]
fn note_decoding_verifies_the_amount_the_blinding_and_the_issuance() {
    let f = fixture();
    let keyset = f.keys.keyset();
    let bytes = f.inputs[0].1.to_bytes();
    // Any change to the message, the amount, the blinding, the context, the
    // index or the issuance is refused: each is in the commitment or the
    // proof.
    for at in (NOTE_TAG.len()..bytes.len()).step_by(3) {
        let mut b = bytes.clone();
        b[at] ^= 1;
        assert!(Note::from_bytes(keyset, &b).is_err(), "byte {at}");
    }
    // An unknown kind of issuance frames nowhere.
    let kind = bytes.len() - ISSUED_PLAIN_BYTES;
    let mut unknown = bytes.clone();
    unknown[kind] = 7;
    assert!(Note::from_bytes(keyset, &unknown).is_err());
    // A plain issuance's bytes are not a sealed one's.
    let mut sealed = bytes.clone();
    sealed[kind] = 1;
    sealed.extend([0; ISSUED_SEALED_BYTES - ISSUED_PLAIN_BYTES]);
    assert!(Note::from_bytes(keyset, &sealed).is_err());
}

#[test]
fn a_decoded_note_that_is_unverified_proves_nothing() {
    let f = fixture();
    let keyset = f.keys.keyset();
    let note = &f.inputs[0].1;
    let mut bytes = note.to_bytes();
    let amount_at = NOTE_TAG.len() + 64;
    bytes[amount_at..amount_at + 8].copy_from_slice(&1_000_000u64.to_be_bytes());
    let claimed = Note::from_bytes_unverified(&bytes).unwrap();
    assert_eq!(claimed.amount(), Msat::from_msat(1_000_000));
    assert!(claimed.verify(keyset).is_err());
    assert!(Note::from_bytes(keyset, &bytes).is_err());
}

#[test]
fn grants_roundtrip_structurally_and_verify_after_decoding() {
    let f = fixture();
    let keyset = f.keys.keyset();
    let grant = f.grant();
    let bytes = grant.to_bytes().unwrap();
    let decoded = Grant::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, grant);
    decoded.verify(keyset, &f.proposal).unwrap();
    assert_eq!(decoded.commitment().unwrap(), grant.commitment().unwrap());
    refuses_framing_errors(&bytes, |b| Grant::from_bytes(b).is_ok());
    // A changed byte still decodes, and verification refuses it.
    for at in (10..bytes.len()).step_by(11) {
        let mut b = bytes.clone();
        b[at] ^= 1;
        if let Ok(g) = Grant::from_bytes(&b) {
            assert!(g.verify(keyset, &f.proposal).is_err(), "byte {at}");
        }
    }
}

#[test]
fn signed_proposals_roundtrip_with_both_authorizations() {
    let f = fixture();
    let keyset = f.keys.keyset();
    for authorization in [
        Authorization::Plain,
        Authorization::Granted(Box::new(f.grant())),
    ] {
        let signed = f.sign(authorization.clone());
        let bytes = signed.to_bytes();
        let decoded = SignedProposal::from_bytes(keyset, &bytes).unwrap();
        assert_eq!(decoded.proposal(), signed.proposal());
        assert_eq!(decoded.authorization(), &authorization);
        assert_eq!(decoded.signatures(), signed.signatures());
        assert_eq!(decoded.to_bytes(), bytes);
        refuses_framing_errors(&bytes, |b| SignedProposal::from_bytes(keyset, b).is_ok());
        assert!(SignedProposal::from_bytes(IssuerKeys::random().keyset(), &bytes).is_err());
        // A changed signature byte is refused.
        let mut b = bytes.clone();
        let last = b.len() - 1;
        b[last] ^= 1;
        assert!(SignedProposal::from_bytes(keyset, &b).is_err());
    }
}
