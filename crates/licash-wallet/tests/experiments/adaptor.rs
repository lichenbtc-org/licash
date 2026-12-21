//! A key path claim of an [`Htlc`] encrypted to a point, through
//! `licash_onchain::ptlc`: both parties' MuSig2 parts are made as adaptor
//! signatures of that point, so the claim becomes a valid transaction only
//! with its scalar, and a signed claim gives the scalar back. Both parties
//! are simulated in `prepare`, test-only, each with fresh nonces; no private
//! key is kept.

use bitcoin::{secp256k1::SecretKey, Amount, OutPoint, Transaction};
use licash_onchain::{
    deposit::Htlc,
    ptlc::{start, Spend},
};

pub(super) struct Adaptor {
    terms: Htlc,
    funding: OutPoint,
    value: Amount,
    unsigned: Transaction,
    point: [u8; 33],
    signature: [u8; 65],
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
        let spend = Spend {
            terms,
            tx: &unsigned,
            funding,
            value,
            point,
        };
        let (first, first_nonce) = start(claim);
        let (second, second_nonce) = start(refund);
        let partial = first
            .partial(&spend, claim, &second_nonce)
            .expect("a partial adaptor signature");
        let signature = second
            .finish(&spend, refund, &first_nonce, &partial)
            .expect("an adaptor signature");
        Self {
            terms: *terms,
            funding,
            value,
            unsigned,
            point,
            signature,
        }
    }

    fn spend<'a>(&'a self, tx: &'a Transaction) -> Spend<'a> {
        Spend {
            terms: &self.terms,
            tx,
            funding: self.funding,
            value: self.value,
            point: self.point,
        }
    }

    pub(super) fn complete(&self, scalar: [u8; 32]) -> Option<Transaction> {
        self.spend(&self.unsigned)
            .complete(&self.signature, &scalar)
            .ok()
    }

    pub(super) fn reveal(&self, signed: &Transaction) -> Option<[u8; 32]> {
        self.spend(&self.unsigned).reveal(&self.signature, signed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::{hashes::Hash, FeeRate, ScriptBuf, Txid};
    use rand_core::{OsRng, RngCore};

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
        let terms = Htlc {
            hash: [0; 32],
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
