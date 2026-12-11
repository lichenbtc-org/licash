mod common;

use common::point;
use k256::Scalar;
use licash::{
    authorization::{Authorization, SignedProposal},
    crypto::{self, Signature},
    note::{Derivation, HoldRoot, IssuerKeys, Message, MESSAGE_BYTES},
    source::{self, Certificate, Metadata},
    spend::{
        ChainProfile, LockTerms, Output, PointTerms, Proposal, ProposalId, TimedLock, TimedTerms,
        TxTerms, POINT_TERMS_BYTES, TIMED_TERMS_BYTES, TX_TERMS_BYTES,
    },
    Msat,
};

fn derive(index: u32) -> Derivation {
    Derivation::derive(
        Msat::sats(4),
        point(17),
        HoldRoot::from_seed(&[7; 32]).unwrap().public(),
        &[23; 32],
        index,
    )
    .unwrap()
}
fn owner(index: u32) -> Scalar {
    Scalar::from(17u64)
        + licash::note::derive_output(&point(17), &[23; 32], index)
            .unwrap()
            .tweak
            .to_scalar()
            .unwrap()
}
fn out(keys: &IssuerKeys, index: u32) -> Output {
    Output::from_derivation(keys.keyset(), &derive(index)).unwrap()
}
fn terms() -> TimedTerms {
    TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        [41; 32],
    )
    .unwrap()
}

/// A lock of two inputs (identities 1 then 0, so that the body order is not
/// the sorted one), with its owners' signatures.
fn fixture() -> (IssuerKeys, SignedProposal) {
    let keys = IssuerKeys::random();
    let signed = build(
        &keys,
        vec![1, 0],
        point(19),
        true,
        vec![10, 11],
        vec![12, 13],
    );
    (keys, signed)
}

fn tx_terms() -> TxTerms {
    TxTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        900,
        1_000,
        3,
        [43; 32],
    )
    .unwrap()
}

fn build(
    keys: &IssuerKeys,
    inputs: Vec<u32>,
    eph: licash::crypto::Point,
    locked: bool,
    pay: Vec<u32>,
    refund: Vec<u32>,
) -> SignedProposal {
    let lock = locked.then(|| terms().into());
    build_with(keys, inputs, eph, lock, pay, refund)
}

fn build_with(
    keys: &IssuerKeys,
    inputs: Vec<u32>,
    eph: licash::crypto::Point,
    lock: Option<LockTerms>,
    pay: Vec<u32>,
    refund: Vec<u32>,
) -> SignedProposal {
    let lock = lock.map(|terms| {
        TimedLock::new(
            terms,
            refund.iter().map(|i| out(keys, *i)).collect(),
            Msat::ZERO,
        )
        .unwrap()
    });
    let proposal = Proposal::new(
        keys.keyset(),
        inputs
            .iter()
            .map(|i| derive(*i).message().clone())
            .collect(),
        eph,
        pay.iter().map(|i| out(keys, *i)).collect(),
        Msat::ZERO,
        lock,
    )
    .unwrap();
    let owners: Vec<_> = inputs.iter().map(|i| owner(*i)).collect();
    SignedProposal::sign(keys.keyset(), proposal, Authorization::Plain, &owners).unwrap()
}

fn sorted_inputs(signed: &SignedProposal) -> Vec<Message> {
    let mut inputs = signed.proposal().inputs().to_vec();
    inputs.sort_unstable();
    inputs
}

#[test]
fn public_certificate_roundtrips_and_matches_its_private_authorized_source() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    cert.verify(keyset).unwrap();
    cert.verify_source(keyset, &signed).unwrap();
    let bytes = cert.to_bytes();
    assert_eq!(Certificate::from_bytes(keyset, &bytes).unwrap(), cert);
    assert_eq!(cert.metadata().source_id(), signed.proposal().id());
    assert_eq!(cert.metadata().keyset_id(), keyset.id());
    assert_eq!(
        cert.metadata().terms(),
        signed.proposal().lock().unwrap().terms()
    );
    let ids = sorted_inputs(&signed);
    assert_eq!(cert.metadata().inputs(), ids);
    let mut counted = 2u32.to_be_bytes().to_vec();
    for id in &ids {
        counted.extend(id.to_bytes());
    }
    assert_eq!(
        source::input_root(&ids).unwrap(),
        crypto::tagged_hash("licash/source-inputs/v3", &[&counted])
    );
    let message = crypto::tagged_hash(
        "licash/timed-lock-admission/v1",
        &[
            keyset.id(),
            signed.proposal().id().as_bytes(),
            &source::input_root(&ids).unwrap(),
            &cert.metadata().terms().root(),
        ],
    );
    crypto::schnorr_verify(keyset.issuer(), &message, &cert.signature()).unwrap();
    assert_eq!(format!("{cert:?}"), "SourceCertificate(..)");
    assert_eq!(format!("{:?}", cert.metadata()), "SourceMetadata(..)");
}

#[test]
fn public_metadata_contains_identities_and_terms_not_the_payer_note_openings() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let metadata = cert.metadata().unsigned_bytes();
    let expected_len = 32 + 32 + 4 + 2 * MESSAGE_BYTES + TIMED_TERMS_BYTES;
    assert_eq!(metadata.len(), expected_len);
    assert_eq!(&metadata[..32], keyset.id());
    assert_eq!(&metadata[32..64], signed.proposal().id().as_bytes());
    assert_eq!(&metadata[64..68], &2u32.to_be_bytes());
    assert_eq!(
        &metadata[metadata.len() - TIMED_TERMS_BYTES..],
        &cert.metadata().terms().to_bytes()
    );
    // No blinding, no amount of the notes it spends.
    for i in [0, 1] {
        let d = derive(i);
        assert!(!metadata.windows(32).any(|w| w == d.blinding().0));
        assert!(!metadata
            .windows(8)
            .any(|w| w == d.opening().v.to_be_bytes()));
    }
    assert!(!metadata
        .windows(64)
        .any(|window| window == cert.signature().0));
}

#[test]
fn certificate_rejects_changed_source_input_root_terms_issuer_and_keyset() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let m = cert.metadata();
    let other = IssuerKeys::random();
    assert!(cert.verify(other.keyset()).is_err());
    for field in 0..8 {
        let mut inputs = m.inputs().to_vec();
        let mut terms = m.terms().to_bytes();
        let mut source = m.source_id();
        let mut keyset_id = *keyset.id();
        match field {
            0 => source = ProposalId::from_bytes([43; 32]),
            1 => {
                inputs[0] = derive(47).message().clone();
                inputs.sort_unstable();
            }
            2 => terms[0] = 0,
            3 => terms[1] ^= 1,
            4 => terms[36] ^= 1,
            5 => terms[40] ^= 1,
            6 => terms[41] ^= 1,
            _ => keyset_id[0] ^= 1,
        }
        let changed = Metadata::new(
            keyset_id,
            source,
            inputs,
            TimedTerms::from_bytes(&terms).unwrap(),
        )
        .unwrap();
        assert!(
            Certificate::from_parts(keyset, changed, cert.signature()).is_err(),
            "field {field}"
        );
    }
    assert!(Certificate::from_parts(keyset, m.clone(), Signature([0; 64])).is_err());
}

#[test]
fn canonical_input_sets_are_nonempty_strictly_sorted() {
    let (keys, signed) = fixture();
    let terms = signed.proposal().lock().unwrap().terms();
    let mut inputs = vec![derive(0).message().clone(), derive(1).message().clone()];
    inputs.sort_unstable();
    assert!(Metadata::new(
        *keys.id(),
        signed.proposal().id(),
        inputs.clone(),
        terms.clone()
    )
    .is_ok());
    for bad in [
        vec![],
        vec![inputs[0].clone(), inputs[0].clone()],
        vec![inputs[1].clone(), inputs[0].clone()],
    ] {
        assert!(Metadata::new(*keys.id(), signed.proposal().id(), bad, terms.clone()).is_err());
    }
}

#[test]
fn strict_certificate_framing_has_no_count_fallback() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let body = cert.to_bytes();
    for n in 0..body.len() {
        assert!(Certificate::from_bytes(keyset, &body[..n]).is_err());
    }
    let tag_len = b"LICASH-SRC\x03".len();
    for field in 0..8 {
        let mut changed = body.clone();
        let start = tag_len + 68;
        match field {
            0 => changed[0] ^= 1,
            1 => changed.push(0),
            2 => changed[tag_len + 64..start].copy_from_slice(&u32::MAX.to_be_bytes()),
            3 => changed[tag_len + 64..start].fill(0),
            4 => changed[start..start + 64].fill(0xff),
            5 => {
                let first = changed[start..start + 64].to_vec();
                changed[start + 64..start + 128].copy_from_slice(&first);
            }
            6 => changed[start + 128] = 2,
            _ => changed[start + 128 + 37..start + 128 + 41].fill(0),
        }
        assert!(
            Certificate::from_bytes(keyset, &changed).is_err(),
            "{field}"
        );
    }
}

#[test]
fn public_attestation_does_not_replace_matching_the_actual_private_source() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let other_source = build(
        &keys,
        vec![1, 0],
        point(53),
        true,
        vec![10, 11],
        vec![12, 13],
    );
    cert.verify(keyset).unwrap();
    assert!(cert.verify_source(keyset, &other_source).is_err());
    let plain = build(&keys, vec![1, 0], point(19), false, vec![10, 11], vec![]);
    assert!(Certificate::attest(&keys, &plain).is_err());
    assert!(Certificate::attest(&IssuerKeys::random(), &signed).is_err());
}

#[test]
fn unsigned_source_set_roots_are_counted_order_independent_and_deduplicate_sources() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let a = Certificate::attest(&keys, &signed).unwrap();
    let changed = build(
        &keys,
        vec![1, 0],
        point(59),
        true,
        vec![10, 11],
        vec![12, 13],
    );
    let b = Certificate::attest(&keys, &changed).unwrap();
    let ab = source::metadata_root(keyset, &[a.clone(), b.clone()]).unwrap();
    assert_eq!(
        source::metadata_root(keyset, &[b.clone(), a.clone(), a.clone()]).unwrap(),
        ab
    );
    assert_ne!(source::metadata_root(keyset, &[a]).unwrap(), ab);
    assert_eq!(
        source::metadata_root(keyset, &[]).unwrap(),
        crypto::tagged_hash("licash/claim-sources/v2", &[&0u32.to_be_bytes()])
    );
    assert!(source::metadata_root(IssuerKeys::random().keyset(), &[b]).is_err());
}

#[test]
fn public_timed_term_codec_preserves_existing_proposal_commitment_bytes() {
    let (_, signed) = fixture();
    let terms = signed.proposal().lock().unwrap().terms();
    let mut old_encoding = vec![1u8];
    old_encoding.extend([31; 32]);
    old_encoding.extend(1_000u32.to_be_bytes());
    old_encoding.extend(3u32.to_be_bytes());
    old_encoding.extend([41; 32]);
    assert_eq!(terms.to_bytes().as_slice(), old_encoding);
    assert_eq!(
        TimedTerms::from_bytes(&old_encoding).unwrap(),
        *terms.hash().unwrap()
    );
    for n in 0..old_encoding.len() {
        assert!(TimedTerms::from_bytes(&old_encoding[..n]).is_err());
    }
    old_encoding.push(0);
    assert!(TimedTerms::from_bytes(&old_encoding).is_err());
    let bytes = signed.proposal().commitment_bytes();
    assert_eq!(
        Proposal::from_commitment_bytes(&bytes).unwrap().id(),
        signed.proposal().id()
    );
}

#[test]
fn receipt_body_and_owner_signatures_authenticate_without_any_payer_note() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let body = signed.proposal().commitment_bytes();
    let signatures = signed.signatures().to_vec();
    drop(signed);
    let received = Proposal::from_commitment_bytes(&body).unwrap();
    cert.authenticate_source(keyset, &received, &signatures)
        .unwrap();
    // The same body and signatures are the signed proposal itself: a
    // certified source needs no note of the payer's at all.
    SignedProposal::from_parts(keyset, received, Authorization::Plain, signatures).unwrap();
}

#[test]
fn receipt_authentication_requires_all_owner_signatures_in_body_order() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    for signatures in [
        vec![],
        vec![signed.signatures()[0]],
        vec![signed.signatures()[0]; 3],
        vec![signed.signatures()[1], signed.signatures()[0]],
        vec![Signature([0; 64]), signed.signatures()[1]],
    ] {
        assert!(cert
            .authenticate_source(keyset, signed.proposal(), &signatures)
            .is_err());
    }
}

#[test]
fn a_valid_certificate_cannot_authenticate_a_different_authorized_source() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    for field in 0..5 {
        let (mut eph, mut inputs) = (point(19), vec![1, 0]);
        let (mut pay, mut refund) = (vec![10, 11], vec![12, 13]);
        let mut expiry = 1_000;
        match field {
            0 => eph = point(53),
            1 => inputs.reverse(),
            2 => pay.reverse(),
            3 => expiry += 1,
            _ => refund.reverse(),
        }
        let lock = TimedLock::new(
            TimedTerms::new(
                ChainProfile::Core30DefaultRegtest,
                [31; 32],
                expiry,
                3,
                [41; 32],
            )
            .unwrap(),
            refund.iter().map(|i| out(&keys, *i)).collect(),
            Msat::ZERO,
        )
        .unwrap();
        let proposal = Proposal::new(
            keyset,
            inputs
                .iter()
                .map(|i| derive(*i).message().clone())
                .collect(),
            eph,
            pay.iter().map(|i| out(&keys, *i)).collect(),
            Msat::ZERO,
            Some(lock),
        )
        .unwrap();
        let owners: Vec<_> = inputs.iter().map(|i| owner(*i)).collect();
        let other = SignedProposal::sign(keyset, proposal, Authorization::Plain, &owners).unwrap();
        assert_eq!(
            cert.authenticate_source(keyset, other.proposal(), other.signatures())
                .unwrap_err(),
            licash::Error::Protocol("source certificate authorized-body mismatch".into()),
            "field {field}"
        );
    }
}

#[test]
fn receipt_authentication_rechecks_the_expected_keyset() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let other = IssuerKeys::random();
    assert!(cert
        .authenticate_source(other.keyset(), signed.proposal(), signed.signatures())
        .is_err());
    let mut bytes = signed.proposal().commitment_bytes();
    let keyset_at = b"LICASH-SP\x03".len();
    bytes[keyset_at..keyset_at + 32].copy_from_slice(other.id());
    let wrong_context = Proposal::from_commitment_bytes(&bytes).unwrap();
    assert_eq!(
        cert.authenticate_source(keyset, &wrong_context, signed.signatures())
            .unwrap_err(),
        licash::Error::Protocol("proposal keyset".into())
    );
}

#[test]
fn receipt_authentication_cannot_turn_an_untimed_source_into_timed_admission() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    let plain = build(&keys, vec![1, 0], point(19), false, vec![10, 11], vec![]);
    assert_eq!(
        cert.authenticate_source(keyset, plain.proposal(), plain.signatures())
            .unwrap_err(),
        licash::Error::Protocol("timed certificate needs a timed source".into())
    );
}

fn tx_signed(keys: &IssuerKeys) -> SignedProposal {
    build_with(
        keys,
        vec![1, 0],
        point(19),
        Some(tx_terms().into()),
        vec![10, 11],
        vec![12, 13],
    )
}

#[test]
fn a_transaction_lock_certificate_roundtrips_under_its_own_tag_and_domain() {
    let keys = IssuerKeys::random();
    let signed = tx_signed(&keys);
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    cert.verify(keyset).unwrap();
    cert.verify_source(keyset, &signed).unwrap();
    cert.authenticate_source(keyset, signed.proposal(), signed.signatures())
        .unwrap();
    assert_eq!(cert.metadata().terms().tx(), Some(&tx_terms()));
    assert!(cert.metadata().terms().hash().is_none());

    let bytes = cert.to_bytes();
    assert_eq!(&bytes[..b"LICASH-SRC\x04".len()], b"LICASH-SRC\x04");
    assert_eq!(
        bytes.len(),
        b"LICASH-SRC\x04".len() + 32 + 32 + 4 + 2 * MESSAGE_BYTES + TX_TERMS_BYTES + 64
    );
    assert_eq!(Certificate::from_bytes(keyset, &bytes).unwrap(), cert);
    for n in 0..bytes.len() {
        assert!(Certificate::from_bytes(keyset, &bytes[..n]).is_err(), "{n}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Certificate::from_bytes(keyset, &trailing).is_err());

    let ids = sorted_inputs(&signed);
    let message = crypto::tagged_hash(
        "licash/tx-lock-admission/v1",
        &[
            keyset.id(),
            signed.proposal().id().as_bytes(),
            &source::input_root(&ids).unwrap(),
            &tx_terms().root(),
        ],
    );
    crypto::schnorr_verify(keyset.issuer(), &message, &cert.signature()).unwrap();

    let mut tampered = cert.metadata().clone();
    let (keyset_id, id, inputs) = (*tampered.keyset_id(), tampered.source_id(), ids);
    tampered = Metadata::new(
        keyset_id,
        id,
        inputs,
        TxTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [31; 32],
            901,
            1_000,
            3,
            [43; 32],
        )
        .unwrap(),
    )
    .unwrap();
    assert!(Certificate::from_parts(keyset, tampered, cert.signature()).is_err());
}

/// The same fields under the other kind never verify: the domain and the
/// wire tag differ by kind, whatever the terms' bytes.
#[test]
fn a_hash_certificate_never_verifies_as_a_transaction_one_nor_the_reverse() {
    let (keys, signed) = fixture();
    let keyset = keys.keyset();
    let hash_cert = Certificate::attest(&keys, &signed).unwrap();
    let tx_signed = tx_signed(&keys);
    let tx_cert = Certificate::attest(&keys, &tx_signed).unwrap();

    let reread = |of: &Certificate, terms: LockTerms| {
        let metadata = of.metadata();
        Metadata::new(
            *metadata.keyset_id(),
            metadata.source_id(),
            metadata.inputs().to_vec(),
            terms,
        )
        .unwrap()
    };
    let as_tx = reread(&hash_cert, tx_terms().into());
    assert!(Certificate::from_parts(keyset, as_tx, hash_cert.signature()).is_err());
    let as_hash = reread(&tx_cert, terms().into());
    assert!(Certificate::from_parts(keyset, as_hash, tx_cert.signature()).is_err());

    let tag = b"LICASH-SRC\x03".len();
    let mut flipped = hash_cert.to_bytes();
    flipped[tag - 1] = 4;
    assert!(Certificate::from_bytes(keyset, &flipped).is_err());
    let mut flipped = tx_cert.to_bytes();
    flipped[tag - 1] = 3;
    assert!(Certificate::from_bytes(keyset, &flipped).is_err());
    assert_eq!(
        hash_cert.to_bytes().len() + TX_TERMS_BYTES - TIMED_TERMS_BYTES,
        tx_cert.to_bytes().len()
    );
}

#[test]
fn a_transaction_certificate_does_not_authenticate_a_hash_lock_body_nor_the_reverse() {
    let (keys, hash_signed) = fixture();
    let keyset = keys.keyset();
    let tx_signed = tx_signed(&keys);
    let hash_cert = Certificate::attest(&keys, &hash_signed).unwrap();
    let tx_cert = Certificate::attest(&keys, &tx_signed).unwrap();
    assert!(hash_cert.verify_source(keyset, &tx_signed).is_err());
    assert!(tx_cert.verify_source(keyset, &hash_signed).is_err());
}

fn point_lock_terms() -> PointTerms {
    PointTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        point(61),
    )
    .unwrap()
}

#[test]
fn a_point_lock_certificate_roundtrips_under_its_own_tag_and_domain() {
    let keys = IssuerKeys::random();
    let signed = build_with(
        &keys,
        vec![1, 0],
        point(19),
        Some(point_lock_terms().into()),
        vec![10, 11],
        vec![12, 13],
    );
    let keyset = keys.keyset();
    let cert = Certificate::attest(&keys, &signed).unwrap();
    cert.verify(keyset).unwrap();
    cert.verify_source(keyset, &signed).unwrap();
    cert.authenticate_source(keyset, signed.proposal(), signed.signatures())
        .unwrap();
    assert_eq!(cert.metadata().terms().point(), Some(&point_lock_terms()));
    assert!(cert.metadata().terms().hash().is_none() && cert.metadata().terms().tx().is_none());

    let bytes = cert.to_bytes();
    let tag = b"LICASH-SRC\x05";
    assert_eq!(&bytes[..tag.len()], tag);
    assert_eq!(
        bytes.len(),
        tag.len() + 32 + 32 + 4 + 2 * MESSAGE_BYTES + POINT_TERMS_BYTES + 64
    );
    assert_eq!(Certificate::from_bytes(keyset, &bytes).unwrap(), cert);
    for n in 0..bytes.len() {
        assert!(Certificate::from_bytes(keyset, &bytes[..n]).is_err(), "{n}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Certificate::from_bytes(keyset, &trailing).is_err());
    for other in [3u8, 4] {
        let mut crossed = bytes.clone();
        crossed[tag.len() - 1] = other;
        assert!(
            Certificate::from_bytes(keyset, &crossed).is_err(),
            "{other}"
        );
    }

    let ids = sorted_inputs(&signed);
    let message = crypto::tagged_hash(
        "licash/point-lock-admission/v1",
        &[
            keyset.id(),
            signed.proposal().id().as_bytes(),
            &source::input_root(&ids).unwrap(),
            &point_lock_terms().root(),
        ],
    );
    crypto::schnorr_verify(keyset.issuer(), &message, &cert.signature()).unwrap();

    let hash_signed = build(
        &keys,
        vec![1, 0],
        point(19),
        true,
        vec![10, 11],
        vec![12, 13],
    );
    let hash = Certificate::attest(&keys, &hash_signed).unwrap();
    let as_hash = Metadata::new(
        *hash.metadata().keyset_id(),
        hash.metadata().source_id(),
        hash.metadata().inputs().to_vec(),
        LockTerms::from(point_lock_terms()),
    )
    .unwrap();
    assert!(Certificate::from_parts(keyset, as_hash, hash.signature()).is_err());
}
