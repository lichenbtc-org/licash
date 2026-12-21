//! A key path claim of a [`Htlc`] encrypted to a point (a point time-locked
//! coin, PTLC): both keys' holders sign one spend together with MuSig2
//! (BIP327) as an adaptor signature of the point, a signature that becomes
//! the output key's valid one only with the point's scalar, and a spend
//! signed so gives the scalar back to whoever holds the adaptor signature.
//! The coin's terms carry no hash: a zero one, sized, of two distinct keys,
//! as no script path of it is meant to be used but the refund's.
//!
//! As [`crate::cosign`], no secret leaves its holder, and each computes the
//! signature hash of the spend itself. Both draw a random nonce
//! ([`start`]) before the spend is known, kept in memory only and consumed
//! by value by the one step that signs with it, so none signs twice. One
//! then signs its part ([`Started::partial`]) and the other, who checks it,
//! signs its own and aggregates ([`Started::finish`]) the adaptor
//! signature, which both can check against the point ([`Spend::complete`]
//! checks it).

use crate::cosign::{signer, signing};
use crate::deposit::{even, Error, Htlc};
use bitcoin::{secp256k1::SecretKey, Amount, OutPoint, Transaction};
use musig2::{
    adaptor::{self, AdaptorSignature},
    secp::{MaybePoint, MaybeScalar, Point, Scalar},
    AggNonce, BinaryEncoding, KeyAggContext, LiftedSignature, PartialSignature, PubNonce, SecNonce,
};
use rand_core::{OsRng, RngCore};

/// One spend of a coin by its key path, encrypted to a point.
#[derive(Clone, Copy, Debug)]
pub struct Spend<'a> {
    /// The coin's terms: a zero hash, sized, of two distinct keys.
    pub terms: &'a Htlc,
    /// The unsigned spend: of `funding` alone.
    pub tx: &'a Transaction,
    /// The coin spent.
    pub funding: OutPoint,
    /// What the coin is worth.
    pub value: Amount,
    /// The adaptor point, compressed.
    pub point: [u8; 33],
}

/// What every party to a [`Spend`] computes of it: the keys' context, the
/// signature hash and the point.
struct Checked {
    context: KeyAggContext,
    message: [u8; 32],
    point: MaybePoint,
}

impl Spend<'_> {
    fn checked(&self) -> Result<Checked, Error> {
        let terms = self.terms;
        if terms.hash != [0u8; 32] {
            return Err(signing("a coin of a point lock has no hash"));
        }
        if !terms.sized {
            return Err(signing("a coin of a point lock is sized"));
        }
        if terms.claim == terms.refund {
            return Err(signing("a coin of two keys needs them distinct"));
        }
        if !matches!(self.point[0], 2 | 3) {
            return Err(signing("the point is not compressed"));
        }
        let point = Point::from_slice(&self.point).map_err(signing)?;
        Ok(Checked {
            context: terms.key_agg_context()?,
            message: terms.key_sighash(self.tx, self.funding, self.value)?,
            point: MaybePoint::Valid(point),
        })
    }

    fn adaptor(&self, checked: &Checked, bytes: &[u8; 65]) -> Result<AdaptorSignature, Error> {
        let signature = AdaptorSignature::from_bytes(bytes).map_err(signing)?;
        let aggregated: Point = checked.context.aggregated_pubkey();
        adaptor::verify_single(aggregated, &signature, checked.message, checked.point)
            .map_err(|_| signing("not the adaptor signature of the spend"))?;
        Ok(signature)
    }

    /// `tx` signed whole, its key path's signature the adaptor signature
    /// `adaptor` ([`Started::finish`]) decrypted with `secret`, the scalar
    /// of the point: refused unless `adaptor` is the spend's, and `secret`
    /// the point's.
    pub fn complete(&self, adaptor: &[u8; 65], secret: &[u8; 32]) -> Result<Transaction, Error> {
        let checked = self.checked()?;
        let signature = self.adaptor(&checked, adaptor)?;
        let secret = Scalar::from_slice(secret).map_err(signing)?;
        if MaybePoint::from(secret.base_point_mul()) != checked.point {
            return Err(signing("not the scalar of the point"));
        }
        let signature: LiftedSignature = signature
            .adapt(secret)
            .ok_or_else(|| signing("an adapted nonce at infinity"))?;
        self.terms.with_key_signature(
            self.tx.clone(),
            self.funding,
            self.value,
            &signature.to_bytes(),
        )
    }

    /// The scalar of the point, of `signed`, a spend of the coin by its key
    /// path whose signature is the decryption of `adaptor`: none unless
    /// `signed` is the spend, signed by the output key, whose signature
    /// `adaptor` encrypts.
    pub fn reveal(&self, adaptor: &[u8; 65], signed: &Transaction) -> Option<[u8; 32]> {
        let checked = self.checked().ok()?;
        let encrypted = self.adaptor(&checked, adaptor).ok()?;
        if signed.input.len() != 1 || signed.input[0].witness.len() != 1 {
            return None;
        }
        let bytes = signed.input[0].witness.nth(0)?;
        let key_signed = self
            .terms
            .with_key_signature(
                signed.clone(),
                self.funding,
                self.value,
                bytes.try_into().ok()?,
            )
            .ok()?;
        if key_signed != *signed
            || self
                .terms
                .key_sighash(signed, self.funding, self.value)
                .ok()?
                != checked.message
        {
            return None;
        }
        let signature = LiftedSignature::from_bytes(bytes).ok()?;
        match encrypted.reveal_secret::<MaybeScalar>(&signature)? {
            MaybeScalar::Valid(scalar)
                if MaybePoint::from(scalar.base_point_mul()) == checked.point =>
            {
                Some(scalar.serialize())
            }
            _ => None,
        }
    }
}

/// A signer that started, holding its nonce: in memory only, never
/// copied, consumed as it signs.
pub struct Started {
    secnonce: SecNonce,
}

/// Start signing a spend of a coin as the holder of `key`, the secret of
/// either of its keys, before the spend is known: a random nonce, kept in
/// what is answered, and its public part for the other signer.
pub fn start(key: &SecretKey) -> (Started, [u8; 66]) {
    let secret =
        Scalar::from_slice(&even(key).secret_bytes()).expect("a secret key is a nonzero scalar");
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let secnonce = SecNonce::build_with_seckey(seed, secret).build();
    let nonce = secnonce.public_nonce().serialize();
    (Started { secnonce }, nonce)
}

impl Started {
    /// This signer's adaptor part of `spend`, with `key` (as [`start`]),
    /// once the other started with `other_nonce`: for the other to
    /// [`Started::finish`] with.
    pub fn partial(
        self,
        spend: &Spend,
        key: &SecretKey,
        other_nonce: &[u8; 66],
    ) -> Result<[u8; 32], Error> {
        let (checked, secret, _, nonce, _) = self.session(spend, key, other_nonce)?;
        let partial: PartialSignature = adaptor::sign_partial(
            &checked.context,
            secret,
            self.secnonce,
            &nonce,
            checked.point,
            checked.message,
        )
        .map_err(signing)?;
        Ok(partial.serialize())
    }

    /// The adaptor signature of `spend` whole, 33 bytes of a nonce and 32 of
    /// a scalar: of `other_partial`, the other's part, checked against its
    /// nonce `other_nonce`, and this signer's own, signed with `key` (as
    /// [`start`]) and aggregated.
    pub fn finish(
        self,
        spend: &Spend,
        key: &SecretKey,
        other_nonce: &[u8; 66],
        other_partial: &[u8; 32],
    ) -> Result<[u8; 65], Error> {
        let (checked, secret, other, nonce, theirs) = self.session(spend, key, other_nonce)?;
        let partial = MaybeScalar::from_slice(other_partial).map_err(signing)?;
        adaptor::verify_partial(
            &checked.context,
            partial,
            &nonce,
            checked.point,
            other,
            &theirs,
            checked.message,
        )
        .map_err(|_| signing("not the other key's part of the signature"))?;
        let own: PartialSignature = adaptor::sign_partial(
            &checked.context,
            secret,
            self.secnonce,
            &nonce,
            checked.point,
            checked.message,
        )
        .map_err(signing)?;
        let signature: AdaptorSignature = adaptor::aggregate_partial_signatures(
            &checked.context,
            &nonce,
            checked.point,
            [own, partial],
            checked.message,
        )
        .map_err(signing)?;
        let bytes = signature.to_bytes();
        spend.adaptor(&checked, &bytes)?;
        Ok(bytes)
    }

    fn session(
        &self,
        spend: &Spend,
        key: &SecretKey,
        other_nonce: &[u8; 66],
    ) -> Result<(Checked, Scalar, Point, AggNonce, PubNonce), Error> {
        let checked = spend.checked()?;
        let (secret, other) = signer(spend.terms, key)?;
        let theirs = PubNonce::from_bytes(other_nonce).map_err(signing)?;
        let mine = self.secnonce.public_nonce();
        if theirs == mine {
            return Err(signing("the other's nonce is this signer's own"));
        }
        let nonce = AggNonce::sum([&mine, &theirs]);
        Ok((checked, secret, other, nonce, theirs))
    }
}
