//! Timed source metadata and issuer certification for counter-visible carriers.
//!
//! Public verification does not prove private source consistency, activation,
//! ownership of a claimed output, or a durable spent record. The holder matches
//! the actual authorized source separately. authenticate_source permits that
//! match without payer Note evidence only under the debtor's explicit monetary
//! admission signature. It never yields issuance evidence or input-hold rights.

use std::collections::BTreeMap;

use crate::{
    authorization::{verify_owner_signatures, Authorization, SignedProposal},
    crypto::{self, Signature},
    note::{IssuerKeys, Keyset, Message, MESSAGE_BYTES},
    spend::{
        LockTerms, PointTerms, Proposal, ProposalId, SignatureTerms, TimedTerms, TxTerms,
        POINT_TERMS_BYTES, SIGNATURE_TERMS_BYTES, TIMED_TERMS_BYTES, TX_TERMS_BYTES,
    },
    Error,
};

/// The wire tag of a certificate of a hash lock.
const TAG: &[u8] = b"LICASH-SRC\x03";
/// The wire tag of a certificate of a transaction lock.
const TX_TAG: &[u8] = b"LICASH-SRC\x04";
/// The wire tag of a certificate of a point lock.
const POINT_TAG: &[u8] = b"LICASH-SRC\x05";
/// The wire tag of a certificate of a signature lock.
const SIGNATURE_TAG: &[u8] = b"LICASH-SRC\x06";
const HEAD_BYTES: usize = TAG.len() + 32 + 32 + 4;

fn bad(reason: &str) -> Error {
    Error::Protocol(reason.into())
}

/// Counter-visible metadata only: the identities of the source's inputs, and
/// not their amounts, blinding, root secrets or issuance.
#[derive(Clone, PartialEq, Eq)]
pub struct Metadata {
    keyset: [u8; 32],
    source: ProposalId,
    inputs: Vec<Message>,
    terms: LockTerms,
}

impl std::fmt::Debug for Metadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SourceMetadata(..)")
    }
}

impl Metadata {
    pub fn new(
        keyset: [u8; 32],
        source: ProposalId,
        inputs: Vec<Message>,
        terms: impl Into<LockTerms>,
    ) -> Result<Self, Error> {
        input_root(&inputs)?;
        Ok(Self {
            keyset,
            source,
            inputs,
            terms: terms.into(),
        })
    }

    /// Private holder/native consistency check, including owner authorization.
    /// This returns sorted Ys without reordering the signed source itself.
    pub fn from_source(keyset: &Keyset, signed: &SignedProposal) -> Result<Self, Error> {
        signed.verify(keyset)?;
        Self::from_proposal(keyset, signed.proposal())
    }

    fn from_proposal(keyset: &Keyset, proposal: &Proposal) -> Result<Self, Error> {
        let mut inputs = proposal.inputs().to_vec();
        let lock = proposal
            .lock()
            .ok_or_else(|| bad("timed certificate needs a timed source"))?;
        inputs.sort_unstable();
        Self::new(*keyset.id(), proposal.id(), inputs, lock.terms().clone())
    }

    pub fn keyset_id(&self) -> &[u8; 32] {
        &self.keyset
    }
    pub fn source_id(&self) -> ProposalId {
        self.source
    }
    pub fn inputs(&self) -> &[Message] {
        &self.inputs
    }
    /// Its lock's terms: a hash, point, signature or transaction lock's.
    pub fn terms(&self) -> &LockTerms {
        &self.terms
    }

    /// Counted, unsigned claim-digest component. This is not a complete claim
    /// or proof of publication; every exact publication must carry signatures.
    pub fn unsigned_bytes(&self) -> Vec<u8> {
        let mut bytes = self.keyset.to_vec();
        bytes.extend(self.source.as_bytes());
        bytes.extend(
            u32::try_from(self.inputs.len())
                .expect("validated input count")
                .to_be_bytes(),
        );
        for input in &self.inputs {
            bytes.extend(input.to_bytes());
        }
        bytes.extend(self.terms.to_bytes());
        bytes
    }

    fn certificate_message(&self) -> Result<[u8; 32], Error> {
        let domain = match self.terms {
            LockTerms::Hash(_) => "licash/timed-lock-admission/v1",
            LockTerms::Tx(_) => "licash/tx-lock-admission/v1",
            LockTerms::Point(_) => "licash/point-lock-admission/v1",
            LockTerms::Signature(_) => "licash/signature-lock-admission/v1",
        };
        Ok(crypto::tagged_hash(
            domain,
            &[
                &self.keyset,
                self.source.as_bytes(),
                &input_root(&self.inputs)?,
                &self.terms.root(),
            ],
        ))
    }
}

/// The nonempty counted, strictly increasing root of input identities.
pub fn input_root(inputs: &[Message]) -> Result<[u8; 32], Error> {
    if inputs.is_empty() || inputs.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(bad("noncanonical source inputs"));
    }
    let n = u32::try_from(inputs.len()).map_err(|_| bad("source input count overflow"))?;
    let mut bytes = n.to_be_bytes().to_vec();
    for input in inputs {
        bytes.extend(input.to_bytes());
    }
    Ok(crypto::tagged_hash("licash/source-inputs/v3", &[&bytes]))
}

/// Issuer attestation of exact public input/lock metadata. In the target
/// protocol this commits the issuer to source admission. The signing primitive
/// below does not write spent state; a service must commit that state first.
/// The Schnorr issuer key is monetary admission authority, not a metadata-only
/// key: its signature can acknowledge capped Admitted pending liabilities
/// without credential secrets. Protect it with equivalent custody. A cert
/// is the debtor's acknowledgment, never evidence that input notes were issued.
#[derive(Clone, PartialEq, Eq)]
pub struct Certificate {
    metadata: Metadata,
    sig: Signature,
}

impl std::fmt::Debug for Certificate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SourceCertificate(..)")
    }
}

impl Certificate {
    /// Stateless signing only. Never use this as a replacement for recording
    /// the exact consumed input set and admission/replay policy durably.
    pub fn attest(keys: &IssuerKeys, signed: &SignedProposal) -> Result<Self, Error> {
        let metadata = Metadata::from_source(keys.keyset(), signed)?;
        let sig = crypto::schnorr_sign(keys.issuer_secret(), &metadata.certificate_message()?)?;
        Ok(Self { metadata, sig })
    }

    pub fn from_parts(keyset: &Keyset, metadata: Metadata, sig: Signature) -> Result<Self, Error> {
        let certificate = Self { metadata, sig };
        certificate.verify(keyset)?;
        Ok(certificate)
    }

    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }
    pub fn signature(&self) -> Signature {
        self.sig
    }

    /// The expected keyset/issuer must be authenticated external context.
    /// This public check cannot establish source-body consistency by itself.
    pub fn verify(&self, keyset: &Keyset) -> Result<(), Error> {
        if self.metadata.keyset_id() != keyset.id() {
            return Err(bad("source certificate keyset"));
        }
        crypto::schnorr_verify(
            keyset.issuer(),
            &self.metadata.certificate_message()?,
            &self.sig,
        )
    }

    pub fn verify_source(&self, keyset: &Keyset, signed: &SignedProposal) -> Result<(), Error> {
        self.verify(keyset)?;
        if self.metadata != Metadata::from_source(keyset, signed)? {
            return Err(bad("source certificate private-body mismatch"));
        }
        Ok(())
    }

    /// Match certified timed admission to the exact plain-authorized body,
    /// without any note of the payer's. The expected issuer must be the
    /// debtor or its monetary admission key. This does not construct a
    /// SignedProposal, Note or issuance.
    ///
    /// The certified holder/public paths must keep this same boundary: require
    /// matching metadata and owner signatures, then separately check the claimed
    /// output opening/ownership, preimage and advertised activation. This is not
    /// valid for OwnInputs, Plain cash validation, grants or release. It proves
    /// no durable spent state, coverage allocation or acceptability of terms.
    pub fn authenticate_source(
        &self,
        keyset: &Keyset,
        proposal: &Proposal,
        owner_signatures: &[Signature],
    ) -> Result<(), Error> {
        self.verify(keyset)?;
        proposal.names(keyset)?;
        verify_owner_signatures(keyset, proposal, &Authorization::Plain, owner_signatures)?;
        if self.metadata != Metadata::from_proposal(keyset, proposal)? {
            return Err(bad("source certificate authorized-body mismatch"));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = match self.metadata.terms {
            LockTerms::Hash(_) => TAG,
            LockTerms::Tx(_) => TX_TAG,
            LockTerms::Point(_) => POINT_TAG,
            LockTerms::Signature(_) => SIGNATURE_TAG,
        }
        .to_vec();
        bytes.extend(self.metadata.unsigned_bytes());
        bytes.extend(self.sig.0);
        bytes
    }

    /// Bounded exact framing; no input-only certificate fallback.
    pub fn from_bytes(keyset: &Keyset, bytes: &[u8]) -> Result<Self, Error> {
        let (tag, terms_bytes) = match bytes.get(..TAG.len()) {
            Some(tag) if tag == TAG => (TAG, TIMED_TERMS_BYTES),
            Some(tag) if tag == TX_TAG => (TX_TAG, TX_TERMS_BYTES),
            Some(tag) if tag == POINT_TAG => (POINT_TAG, POINT_TERMS_BYTES),
            Some(tag) if tag == SIGNATURE_TAG => (SIGNATURE_TAG, SIGNATURE_TERMS_BYTES),
            _ => return Err(bad("source certificate framing")),
        };
        let fixed_bytes = HEAD_BYTES + terms_bytes + 64;
        if bytes.len() < fixed_bytes {
            return Err(bad("source certificate framing"));
        }
        let at = TAG.len();
        let count_at = at + 64;
        let n = usize::try_from(u32::from_be_bytes(
            bytes[count_at..count_at + 4]
                .try_into()
                .expect("checked header"),
        ))
        .map_err(|_| bad("source input count overflow"))?;
        let point_bytes = n
            .checked_mul(MESSAGE_BYTES)
            .ok_or_else(|| bad("source input length overflow"))?;
        if n == 0 || fixed_bytes.checked_add(point_bytes) != Some(bytes.len()) {
            return Err(bad("source certificate length"));
        }
        let start = count_at + 4;
        let inputs = bytes[start..start + point_bytes]
            .as_chunks::<MESSAGE_BYTES>()
            .0
            .iter()
            .map(|p| Message::from_bytes(p))
            .collect::<Result<Vec<_>, _>>()?;
        let terms = &bytes[start + point_bytes..start + point_bytes + terms_bytes];
        let metadata = Metadata::new(
            bytes[at..at + 32].try_into().expect("checked header"),
            ProposalId::from_bytes(bytes[at + 32..count_at].try_into().expect("checked header")),
            inputs,
            match tag {
                TX_TAG => LockTerms::Tx(TxTerms::from_bytes(terms)?),
                POINT_TAG => LockTerms::Point(PointTerms::from_bytes(terms)?),
                SIGNATURE_TAG => LockTerms::Signature(SignatureTerms::from_bytes(terms)?),
                _ => LockTerms::Hash(TimedTerms::from_bytes(terms)?),
            },
        )?;
        Self::from_parts(
            keyset,
            metadata,
            Signature(
                bytes[bytes.len() - 64..]
                    .try_into()
                    .expect("checked signature length"),
            ),
        )
    }
}

/// A component for future E, not E itself or authorization to hold inputs.
/// Verify every exact signature, sort by source ID, deduplicate identical
/// metadata, and reject conflicting descriptions even when both are signed.
pub fn metadata_root(keyset: &Keyset, sources: &[Certificate]) -> Result<[u8; 32], Error> {
    let mut unique = BTreeMap::new();
    for source in sources {
        source.verify(keyset)?;
        let metadata = source.metadata();
        if let Some(previous) = unique.insert(metadata.source, metadata) {
            if previous != metadata {
                return Err(bad("conflicting certified source metadata"));
            }
        }
    }
    let n = u32::try_from(unique.len()).map_err(|_| bad("source count overflow"))?;
    let mut bytes = n.to_be_bytes().to_vec();
    for metadata in unique.into_values() {
        bytes.extend(metadata.unsigned_bytes());
    }
    Ok(crypto::tagged_hash("licash/claim-sources/v2", &[&bytes]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spend::ChainProfile;
    use k256::Scalar;

    fn identity() -> Message {
        let key = |k: u64| crypto::x_only_pub(&Scalar::from(k));
        Message::new(key(17), key(19)).unwrap()
    }

    fn metadata(keys: &IssuerKeys) -> Metadata {
        Metadata::new(
            *keys.keyset().id(),
            ProposalId::from_bytes([37; 32]),
            vec![identity()],
            TimedTerms::new(
                ChainProfile::Core30DefaultRegtest,
                [31; 32],
                1_000,
                3,
                [41; 32],
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn certify(keys: &IssuerKeys, metadata: Metadata) -> Certificate {
        let sig = crypto::schnorr_sign(
            keys.issuer_secret(),
            &metadata.certificate_message().unwrap(),
        )
        .unwrap();
        Certificate::from_parts(keys.keyset(), metadata, sig).unwrap()
    }

    #[test]
    fn valid_signature_variants_leave_unsigned_roots_unchanged_but_exact_bytes_differ() {
        let keys = IssuerKeys::random();
        let keyset = keys.keyset();
        let a = certify(&keys, metadata(&keys));
        let b = certify(&keys, metadata(&keys));
        assert_ne!(a.signature(), b.signature());
        assert_ne!(a.to_bytes(), b.to_bytes());
        assert_eq!(a.metadata().unsigned_bytes(), b.metadata().unsigned_bytes());
        assert_eq!(
            metadata_root(keyset, std::slice::from_ref(&a)).unwrap(),
            metadata_root(keyset, &[a.clone(), b]).unwrap()
        );
        assert_eq!(a.clone().to_bytes(), a.to_bytes());
        assert_eq!(Certificate::from_bytes(keyset, &a.to_bytes()).unwrap(), a);
    }

    #[test]
    fn even_signed_conflicting_sources_and_input_only_certificates_are_refused() {
        let keys = IssuerKeys::random();
        let keyset = keys.keyset();
        let original = metadata(&keys);
        let mut changed = original.clone();
        changed.terms = TimedTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            1_001,
            3,
            [41; 32],
        )
        .unwrap()
        .into();
        let a = certify(&keys, original.clone());
        let b = certify(&keys, changed);
        a.verify(keyset).unwrap();
        b.verify(keyset).unwrap();
        assert!(metadata_root(keyset, &[a, b]).is_err());
        let old_message = crypto::tagged_hash(
            "licash/lock-admission/v2",
            &[
                keyset.id(),
                original.source_id().as_bytes(),
                &input_root(original.inputs()).unwrap(),
            ],
        );
        let old_sig = crypto::schnorr_sign(keys.issuer_secret(), &old_message).unwrap();
        assert!(Certificate::from_parts(keyset, original, old_sig).is_err());
    }

    #[test]
    fn a_signature_of_one_kind_domain_does_not_verify_in_the_other() {
        use crate::spend::TxTerms;
        let keys = IssuerKeys::random();
        let keyset = keys.keyset();
        let hash = metadata(&keys);
        let tx = Metadata::new(
            *keys.keyset().id(),
            hash.source_id(),
            hash.inputs().to_vec(),
            TxTerms::new(
                ChainProfile::Core30DefaultRegtest,
                [31; 32],
                900,
                1_000,
                3,
                [41; 32],
            )
            .unwrap(),
        )
        .unwrap();
        let (a, b) = (certify(&keys, hash.clone()), certify(&keys, tx.clone()));
        a.verify(keyset).unwrap();
        b.verify(keyset).unwrap();
        let under = |domain: &str, of: &Metadata| {
            let message = crypto::tagged_hash(
                domain,
                &[
                    keyset.id(),
                    of.source_id().as_bytes(),
                    &input_root(of.inputs()).unwrap(),
                    &of.terms().root(),
                ],
            );
            crypto::schnorr_sign(keys.issuer_secret(), &message).unwrap()
        };
        let wrong = under("licash/timed-lock-admission/v1", &tx);
        assert!(Certificate::from_parts(keyset, tx.clone(), wrong).is_err());
        let wrong = under("licash/tx-lock-admission/v1", &hash);
        assert!(Certificate::from_parts(keyset, hash.clone(), wrong).is_err());
        let right = under("licash/tx-lock-admission/v1", &tx);
        Certificate::from_parts(keyset, tx, right).unwrap();
    }

    fn signature_metadata(keys: &IssuerKeys) -> Metadata {
        Metadata::new(
            *keys.keyset().id(),
            ProposalId::from_bytes([37; 32]),
            vec![identity()],
            SignatureTerms::new(
                ChainProfile::Core30DefaultRegtest,
                [31; 32],
                1_000,
                3,
                crypto::x_only_pub(&Scalar::from(9u64)),
                [43; 32],
            )
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn signature_lock_certificate_round_trips_under_tag_six_and_its_own_domain() {
        let keys = IssuerKeys::random();
        let keyset = keys.keyset();
        let metadata = signature_metadata(&keys);
        let certificate = certify(&keys, metadata.clone());
        let bytes = certificate.to_bytes();
        assert_eq!(&bytes[..SIGNATURE_TAG.len()], b"LICASH-SRC\x06");
        assert_eq!(
            bytes.len(),
            SIGNATURE_TAG.len() + 32 + 32 + 4 + MESSAGE_BYTES + SIGNATURE_TERMS_BYTES + 64
        );
        assert_eq!(
            Certificate::from_bytes(keyset, &bytes).unwrap(),
            certificate
        );
        let mut retagged = bytes.clone();
        retagged[SIGNATURE_TAG.len() - 1] = 5;
        assert!(Certificate::from_bytes(keyset, &retagged).is_err());
        let message = |domain: &str| {
            crypto::tagged_hash(
                domain,
                &[
                    keyset.id(),
                    metadata.source_id().as_bytes(),
                    &input_root(metadata.inputs()).unwrap(),
                    &metadata.terms().root(),
                ],
            )
        };
        let wrong = crypto::schnorr_sign(
            keys.issuer_secret(),
            &message("licash/point-lock-admission/v1"),
        )
        .unwrap();
        assert!(Certificate::from_parts(keyset, metadata.clone(), wrong).is_err());
        let right = crypto::schnorr_sign(
            keys.issuer_secret(),
            &message("licash/signature-lock-admission/v1"),
        )
        .unwrap();
        Certificate::from_parts(keyset, metadata, right).unwrap();
    }
}
