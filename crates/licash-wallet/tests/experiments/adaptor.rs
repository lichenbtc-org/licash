//! A key path claim of an [`Htlc`] encrypted to a point: both parties' MuSig2
//! partial signatures are made as adaptor signatures of that point, so the
//! claim becomes a valid transaction only with its scalar, and a signed claim
//! gives the scalar back. Both parties are simulated in `prepare`, test-only,
//! each with fresh nonces; no private key is kept.

use bitcoin::{
    hashes::Hash,
    secp256k1::{Parity, SecretKey},
    Amount, OutPoint, Transaction, Witness,
};
use licash_onchain::deposit::Htlc;
use musig2::{
    adaptor::{self, AdaptorSignature},
    secp::{MaybePoint, MaybeScalar, Point, Scalar},
    AggNonce, BinaryEncoding, KeyAggContext, LiftedSignature, PartialSignature, SecNonce,
};
use rand_core::{OsRng, RngCore};

pub(super) struct Adaptor {
    terms: Htlc,
    funding: OutPoint,
    value: Amount,
    unsigned: Transaction,
    point: MaybePoint,
    signature: AdaptorSignature,
}

fn lift(key: &bitcoin::secp256k1::XOnlyPublicKey) -> Point {
    let mut bytes = [2u8; 33];
    bytes[1..].copy_from_slice(&key.serialize());
    Point::from_slice(&bytes).expect("an x-only key lifts")
}

fn even_scalar(secret: &SecretKey) -> Scalar {
    let (_, parity) = secret.x_only_public_key(&bitcoin::key::Secp256k1::signing_only());
    let secret = match parity {
        Parity::Odd => secret.negate(),
        Parity::Even => *secret,
    };
    Scalar::from_slice(&secret.secret_bytes()).expect("a secret key is a nonzero scalar")
}

fn context(terms: &Htlc) -> KeyAggContext {
    let root = terms
        .spend_info()
        .merkle_root()
        .expect("a script tree")
        .to_byte_array();
    let context = KeyAggContext::new([lift(&terms.claim), lift(&terms.refund)])
        .expect("two keys aggregate")
        .with_taproot_tweak(&root)
        .expect("a taproot tweak");
    let output = terms.spend_info().output_key().to_x_only_public_key();
    assert_eq!(
        context.aggregated_pubkey::<Point>().serialize_xonly(),
        output.serialize(),
        "the terms' keys aggregate to its output key"
    );
    context
}

impl Adaptor {
    pub(super) fn prepare(
        terms: &Htlc,
        funding: OutPoint,
        value: Amount,
        unsigned: Transaction,
        claim: &SecretKey,
        refund: &SecretKey,
        point: [u8; 33],
    ) -> Self {
        let secp = bitcoin::key::Secp256k1::signing_only();
        assert_eq!(claim.x_only_public_key(&secp).0, terms.claim);
        assert_eq!(refund.x_only_public_key(&secp).0, terms.refund);
        let point = MaybePoint::Valid(Point::from_slice(&point).expect("a point"));
        let context = context(terms);
        let message = terms
            .key_sighash(&unsigned, funding, value)
            .expect("a spend of the coin alone");
        let aggregated: Point = context.aggregated_pubkey();

        let signers = [claim, refund].map(|secret| {
            let secret = even_scalar(secret);
            let mut seed = [0u8; 32];
            OsRng.fill_bytes(&mut seed);
            let secnonce = SecNonce::build_with_seckey(seed, secret)
                .with_aggregated_pubkey(aggregated)
                .with_message(&message)
                .build();
            (secret, secnonce)
        });
        let public = signers.each_ref().map(|(_, n)| n.public_nonce());
        let nonce = AggNonce::sum(&public);
        let [(claim_secret, claim_nonce), (refund_secret, refund_nonce)] = signers;
        let partials: [PartialSignature; 2] =
            [(claim_secret, claim_nonce), (refund_secret, refund_nonce)].map(
                |(secret, secnonce)| {
                    adaptor::sign_partial(&context, secret, secnonce, &nonce, point, message)
                        .expect("a partial adaptor signature")
                },
            );
        for ((partial, nonce_of), key) in partials
            .into_iter()
            .zip(&public)
            .zip([&terms.claim, &terms.refund])
        {
            adaptor::verify_partial(
                &context,
                partial,
                &nonce,
                point,
                lift(key),
                nonce_of,
                message,
            )
            .expect("a verified partial adaptor signature");
        }
        let signature =
            adaptor::aggregate_partial_signatures(&context, &nonce, point, partials, message)
                .expect("an aggregated adaptor signature");
        adaptor::verify_single(aggregated, &signature, message, point)
            .expect("a verified adaptor signature");
        Self {
            terms: *terms,
            funding,
            value,
            unsigned,
            point,
            signature,
        }
    }

    pub(super) fn complete(&self, scalar: [u8; 32]) -> Option<Transaction> {
        let scalar = Scalar::from_slice(&scalar).ok()?;
        let signature: LiftedSignature = self.signature.adapt(scalar)?;
        self.terms
            .with_key_signature(
                self.unsigned.clone(),
                self.funding,
                self.value,
                &signature.to_bytes(),
            )
            .ok()
    }

    pub(super) fn reveal(&self, signed: &Transaction) -> Option<[u8; 32]> {
        let input = signed
            .input
            .iter()
            .find(|i| i.previous_output == self.funding)?;
        let witness: &Witness = &input.witness;
        if witness.len() != 1 {
            return None;
        }
        let signature = LiftedSignature::from_bytes(witness.nth(0)?).ok()?;
        let scalar: Scalar = match self.signature.reveal_secret::<MaybeScalar>(&signature)? {
            MaybeScalar::Valid(scalar) => scalar,
            MaybeScalar::Zero => return None,
        };
        (MaybePoint::from(scalar.base_point_mul()) == self.point).then(|| scalar.serialize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::{FeeRate, ScriptBuf, Txid};

    fn secret() -> SecretKey {
        let mut bytes = [0u8; 32];
        loop {
            OsRng.fill_bytes(&mut bytes);
            if let Ok(key) = SecretKey::from_slice(&bytes) {
                return key;
            }
        }
    }

    fn fixture() -> (Adaptor, [u8; 32]) {
        let secp = bitcoin::key::Secp256k1::new();
        let (claim, refund) = (secret(), secret());
        let mut hash = [0u8; 32];
        OsRng.fill_bytes(&mut hash);
        let terms = Htlc {
            hash,
            claim: claim.x_only_public_key(&secp).0,
            refund: refund.x_only_public_key(&secp).0,
            timeout: 900_000,
            sized: true,
        };
        let funding = OutPoint::new(Txid::from_byte_array([7; 32]), 1);
        let value = Amount::from_sat(100_000);
        let unsigned = terms
            .key_claim_capped(
                funding,
                value,
                ScriptBuf::new_p2tr(&secp, terms.claim, None),
                FeeRate::from_sat_per_vb_u32(2),
            )
            .expect("an unsigned claim");
        let scalar = secret();
        let point = scalar.public_key(&secp).serialize();
        let adaptor = Adaptor::prepare(&terms, funding, value, unsigned, &claim, &refund, point);
        (adaptor, scalar.secret_bytes())
    }

    #[test]
    fn scalar_completes_the_claim_and_a_signed_claim_reveals_it() {
        let (adaptor, scalar) = fixture();
        let signed = adaptor
            .complete(scalar)
            .expect("the right scalar completes");
        assert!(adaptor.terms.spent_by_key(&signed, adaptor.funding));
        assert_eq!(adaptor.reveal(&signed), Some(scalar));
    }

    #[test]
    fn wrong_scalar_completes_nothing_and_unrelated_spends_reveal_nothing() {
        let (adaptor, scalar) = fixture();
        assert!(adaptor.complete(secret().secret_bytes()).is_none());
        assert!(adaptor.complete([0; 32]).is_none());
        assert_eq!(adaptor.reveal(&adaptor.unsigned), None);
        let (other, other_scalar) = fixture();
        let foreign = other.complete(other_scalar).expect("its own scalar");
        assert_eq!(adaptor.reveal(&foreign), None);
        assert!(adaptor.complete(scalar).is_some());
    }
}
