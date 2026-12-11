//! What the hub may retire notes for: only a spend its contracts can cite.
//!
//! A note the hub retires is one it must later show spent, should its
//! holder claim it on Bitcoin: its statement reads the spend as evidence
//! ([`licash::recovery::evidence_from_bytes`]) under its Base's limits, and
//! a spend it cannot read is no evidence. The hub would then answer nothing,
//! and her timeout pay her for a note already spent. So nothing is retired
//! but by a [`Citable`]: the spend as the hub cites it, by its owners'
//! signatures ([`licash::recovery::Evidence::Signed`]), every one of them,
//! encoded, read back under limits every contract's statement admits, no
//! larger than [`MAX_EVIDENCE_BYTES`], and verified as the statement does.

use licash::{
    authorization::{SignedProposal, Unlock},
    note::Keyset,
    recovery::{
        by_signature, evidence_from_bytes, evidence_to_bytes, voids_note, MAX_PUBLICATION_BYTES,
        WIDE_FROM,
    },
    spend::MAX_INPUTS,
};

use crate::{Error, Refusal};

/// The most bytes a spend's evidence may be: what a statement reads of one
/// publication, so that the proof of a response citing it stays as the hub
/// plans it.
pub const MAX_EVIDENCE_BYTES: usize = MAX_PUBLICATION_BYTES;

/// The identities a spend retires, checked citable: as its evidence it
/// encodes within [`MAX_EVIDENCE_BYTES`] and reads back under what every
/// Base admits.
pub(crate) struct Citable {
    ys: Vec<[u8; 64]>,
}

impl Citable {
    /// `signed`, with its `unlock` if granted, as the ledger would cite it:
    /// refused if any statement could not read it.
    pub(crate) fn check(
        keyset: &Keyset,
        signed: &SignedProposal,
        unlock: Option<Unlock>,
    ) -> Result<Self, Error> {
        let inputs = signed.proposal().inputs();
        if inputs.len() > MAX_INPUTS {
            return Err(Refusal::TooLarge.into());
        }
        let evidence = by_signature(signed, unlock, &(0..inputs.len()).collect())?;
        let bytes = evidence_to_bytes(std::slice::from_ref(&evidence));
        if bytes.len() > MAX_EVIDENCE_BYTES {
            return Err(Refusal::TooLarge.into());
        }
        let [read] = <[_; 1]>::try_from(evidence_from_bytes(keyset, WIDE_FROM, &bytes)?)
            .map_err(|_| Error::Invalid(licash::Error::Protocol("one spend cited".into())))?;
        // As a statement would: every signature, and the unlock of a grant.
        if !voids_note(keyset, &inputs[0], &read)? {
            return Err(Error::Invalid(licash::Error::Protocol(
                "a spend cited does not void its input".into(),
            )));
        }
        let ys = inputs.iter().map(|message| message.to_bytes()).collect();
        Ok(Self { ys })
    }

    /// The identities of its inputs, in order.
    pub(crate) fn ys(&self) -> &[[u8; 64]] {
        &self.ys
    }
}
