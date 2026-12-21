//! A claim of a hash-locked coin ([`Htlc`]) by its key path, signed by
//! both its keys' holders together with MuSig2 (BIP327): on Bitcoin a
//! signature alone, of its output key, showing none of its script, hash or
//! preimage. Its internal key is already BIP327's `KeyAgg` of its claim
//! key, then its refund key ([`Htlc::key_agg`]), tweaked as BIP341 tweaks
//! it, so every coin paid so far is spent so.
//!
//! No secret leaves its holder: each signs its part of one spend, whose
//! signature hash it computes itself of the spend and the coin, only a
//! spend of that coin alone. Of two signers, one starts with a random
//! nonce, kept in memory only and spent by value as it signs ([`start`],
//! [`Started::finish`]), drawn before the spend is known; the other signs
//! last, of a nonce BIP327's `DeterministicSign` derives of its key, the
//! other's nonce, the key and the spend, keeping nothing ([`sign_last`]).
//! A wallet always starts; a hub or a swap provider always signs last.
//! A nonce never signs twice: the first is consumed, the last differs for
//! any other nonce or spend. What is kept after is only the spend signed
//! whole; any failure leaves the coin to its script paths.

use crate::deposit::{even, Error, Htlc};
use crate::key_agg::tagged;
use bitcoin::{
    hashes::Hash,
    key::Secp256k1,
    secp256k1::{schnorr, Message, SecretKey},
    sighash::{Prevouts, SighashCache, TapSighashType},
    Amount, OutPoint, Transaction, TxOut, Witness,
};
use musig2::{
    secp::{MaybeScalar, Point, Scalar},
    AggNonce, KeyAggContext, PartialSignature, PubNonce, SecNonce,
};
use rand_core::{OsRng, RngCore};

/// A signer's public nonce: two points, compressed.
pub type Nonce = [u8; 66];
/// A signer's partial signature: a scalar.
pub type Partial = [u8; 32];

pub(crate) fn signing(e: impl std::fmt::Display) -> Error {
    Error::Signing(e.to_string())
}

impl Htlc {
    /// The signature hash of `tx`'s spend of `funding`, worth `value`, by
    /// its key path: refused unless `tx` spends `funding` alone.
    pub fn key_sighash(
        &self,
        tx: &Transaction,
        funding: OutPoint,
        value: Amount,
    ) -> Result<[u8; 32], Error> {
        if tx.input.len() != 1 || tx.input[0].previous_output != funding {
            return Err(signing("not a spend of the coin alone"));
        }
        let prevout = TxOut {
            value,
            script_pubkey: self.script_pubkey(),
        };
        let sighash = SighashCache::new(tx)
            .taproot_key_spend_signature_hash(
                0,
                &Prevouts::All(&[prevout]),
                TapSighashType::Default,
            )
            .map_err(signing)?;
        Ok(sighash.to_byte_array())
    }

    /// `tx`, its spend of `funding` worth `value` by the key path, with
    /// `signature`: refused unless of its output key over the spend.
    pub fn with_key_signature(
        &self,
        mut tx: Transaction,
        funding: OutPoint,
        value: Amount,
        signature: &[u8; 64],
    ) -> Result<Transaction, Error> {
        let message = Message::from_digest(self.key_sighash(&tx, funding, value)?);
        let parsed = schnorr::Signature::from_slice(signature).map_err(signing)?;
        let key = self.spend_info().output_key().to_x_only_public_key();
        Secp256k1::verification_only()
            .verify_schnorr(&parsed, &message, &key)
            .map_err(|_| signing("not the output key's signature of the spend"))?;
        let mut witness = Witness::new();
        witness.push(signature);
        tx.input[0].witness = witness;
        Ok(tx)
    }

    /// Its keys aggregated as its internal key is, tweaked to its output
    /// key.
    pub(crate) fn key_agg_context(&self) -> Result<KeyAggContext, Error> {
        let lift = |key: &bitcoin::secp256k1::XOnlyPublicKey| {
            let mut bytes = [2u8; 33];
            bytes[1..].copy_from_slice(&key.serialize());
            Point::from_slice(&bytes).map_err(signing)
        };
        let context =
            KeyAggContext::new([lift(&self.claim)?, lift(&self.refund)?]).map_err(signing)?;
        let root = self
            .spend_info()
            .merkle_root()
            .map(|r| r.to_byte_array())
            .ok_or_else(|| signing("no script tree"))?;
        let context = context.with_taproot_tweak(&root).map_err(signing)?;
        let output = self
            .spend_info()
            .output_key()
            .to_x_only_public_key()
            .serialize();
        if context.aggregated_pubkey::<Point>().serialize_xonly() != output {
            return Err(signing("its keys do not aggregate to its output key"));
        }
        Ok(context)
    }
}

/// The key `secret` is of, of `htlc`'s two, as a scalar of its key of
/// even y, and the other key, of even y.
pub(crate) fn signer(htlc: &Htlc, secret: &SecretKey) -> Result<(Scalar, Point), Error> {
    let mine = secret.x_only_public_key(&Secp256k1::signing_only()).0;
    let other = match mine {
        k if k == htlc.claim => htlc.refund,
        k if k == htlc.refund => htlc.claim,
        _ => return Err(Error::Key),
    };
    let mut other_bytes = [2u8; 33];
    other_bytes[1..].copy_from_slice(&other.serialize());
    Ok((
        Scalar::from_slice(&even(secret).secret_bytes()).map_err(signing)?,
        Point::from_slice(&other_bytes).map_err(signing)?,
    ))
}

/// Start signing a spend of `htlc` by its key path, as the holder of
/// `secret`, the secret of its claim key or of its refund key, before the
/// spend is known: a random nonce, kept in what is answered, and its
/// public part for the other signer, who signs last
/// ([`sign_last`]).
pub fn start(htlc: &Htlc, secret: &SecretKey) -> Result<(Started, Nonce), Error> {
    let (secret, other) = signer(htlc, secret)?;
    let context = htlc.key_agg_context()?;
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let aggregated: Point = context.aggregated_pubkey();
    let secnonce = SecNonce::build_with_seckey(seed, secret)
        .with_aggregated_pubkey(aggregated)
        .build();
    let nonce = secnonce.public_nonce().serialize();
    let started = Started {
        htlc: *htlc,
        context,
        secret,
        other,
        secnonce,
    };
    Ok((started, nonce))
}

/// Sign `tx`, a spend of `funding` alone, worth `value`, of `htlc` by its
/// key path, as the holder of `secret` (as [`start`]), last, once the
/// other started with `theirs`: of a nonce BIP327's `DeterministicSign`
/// derives, keeping nothing. This signer's nonce and partial signature,
/// for the other to finish with ([`Started::finish`]).
pub fn sign_last(
    htlc: &Htlc,
    tx: &Transaction,
    funding: OutPoint,
    value: Amount,
    secret: &SecretKey,
    theirs: &Nonce,
) -> Result<(Nonce, Partial), Error> {
    let (secret, _) = signer(htlc, secret)?;
    let context = htlc.key_agg_context()?;
    let message = htlc.key_sighash(tx, funding, value)?;
    let theirs = PubNonce::from_bytes(theirs).map_err(signing)?;
    let aggregated: Point = context.aggregated_pubkey();
    let k = |i: u8| {
        let digest = deterministic_nonce(
            &secret.serialize(),
            &theirs.serialize(),
            &aggregated.serialize_xonly(),
            &message,
            i,
        );
        match MaybeScalar::reduce_from(&digest) {
            MaybeScalar::Valid(k) => Ok(k),
            MaybeScalar::Zero => Err(signing("a zero nonce")),
        }
    };
    let secnonce = SecNonce::new(k(0)?, k(1)?, secret.base_point_mul());
    let mine = secnonce.public_nonce();
    let nonce = AggNonce::sum([&theirs, &mine]);
    let partial: PartialSignature =
        musig2::sign_partial(&context, secret, secnonce, &nonce, message).map_err(signing)?;
    Ok((mine.serialize(), partial.serialize()))
}

/// BIP327's `DeterministicSign` nonce hash, without `rand`, of the secret
/// key `secret`, the others' nonces aggregated `others`, the aggregate key
/// tweaked `key` and the message `message`, for the nonce's `i`-th
/// secret.
fn deterministic_nonce(
    secret: &[u8; 32],
    others: &[u8; 66],
    key: &[u8; 32],
    message: &[u8],
    i: u8,
) -> [u8; 32] {
    tagged(
        "MuSig/deterministic/nonce",
        &[
            secret,
            others,
            key,
            &(message.len() as u64).to_be_bytes(),
            message,
            &[i],
        ],
    )
}

/// A signer that started, holding its nonce: in memory only, never
/// copied, spent as it signs.
pub struct Started {
    htlc: Htlc,
    context: KeyAggContext,
    secret: Scalar,
    /// The other key, of even y.
    other: Point,
    secnonce: SecNonce,
}

impl Started {
    /// `tx`, a spend of `funding` alone worth `value` by the key path,
    /// signed whole, of the other signer's nonce `theirs` and partial
    /// signature `partial` ([`sign_last`]): checked, then this signer's own
    /// part signed and both aggregated into the output key's signature.
    pub fn finish(
        self,
        tx: &Transaction,
        funding: OutPoint,
        value: Amount,
        theirs: &Nonce,
        partial: &Partial,
    ) -> Result<Transaction, Error> {
        let Started {
            htlc,
            context,
            secret,
            other,
            secnonce,
        } = self;
        let message = htlc.key_sighash(tx, funding, value)?;
        let theirs = PubNonce::from_bytes(theirs).map_err(signing)?;
        let partial = MaybeScalar::from_slice(partial).map_err(signing)?;
        let mine = secnonce.public_nonce();
        let nonce = AggNonce::sum([&mine, &theirs]);
        musig2::verify_partial(&context, partial, &nonce, other, &theirs, message)
            .map_err(|_| signing("not the other key's part of the signature"))?;
        let own: PartialSignature =
            musig2::sign_partial(&context, secret, secnonce, &nonce, message).map_err(signing)?;
        let signature: musig2::LiftedSignature =
            musig2::aggregate_partial_signatures(&context, &nonce, [own, partial], message)
                .map_err(signing)?;
        let mut unsigned = tx.clone();
        unsigned.input[0].witness = Witness::new();
        htlc.with_key_signature(unsigned, funding, value, &signature.serialize())
    }
}
