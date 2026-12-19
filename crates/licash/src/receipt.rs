//! A PTLC invoice: an order the recipient has promised to acknowledge, and
//! the acknowledgment that paying it unlocks.
//!
//! The recipient signs an acceptance of the order's commitment (BIP340,
//! under its spend key) and withholds the signature's scalar `s`, publishing
//! only the nonce `R` in the invoice. Anyone can then compute the point
//! `T = R + eP = sG` that a payer locks its payment to. Whoever claims the
//! payment learns `s`, and with it holds the recipient's signature
//! ([`Invoice::complete`]), which [`Invoice::verify_receipt`] checks
//! offline.
//!
//! The signature acknowledges the order only. It does not name the
//! proposal, the lock or the payment that revealed it.

use rand_core::RngCore;

use crate::address::{Address, OwnerKeys, ADDRESS_BYTES};
use crate::amount::Msat;
use crate::codec::Reader;
use crate::crypto::generator_mul;
use crate::crypto::{
    schnorr_challenge, schnorr_sign, schnorr_verify, tagged_hash, Point, Signature,
};
use crate::ec::{msm, Pt};
use crate::note::bound_tweak;
use crate::spend::{ChainProfile, Proposal, ProposalId, SignatureTerms};
use crate::Error;

const ORDER_TAG: &[u8] = b"licash/order/v1";
const INVOICE_TAG: &[u8] = b"licash/invoice/v1";
const COMMITMENT_DOMAIN: &str = "licash/order/commitment/v1";
const ACCEPT_DOMAIN: &str = "licash/invoice/accept/v1";
const AUTH_DOMAIN: &str = "licash/invoice/auth/v1";

/// The bytes of an encoded [`Order`].
pub const ORDER_BYTES: usize = 15 + ADDRESS_BYTES + 32 + 1 + 4 + 8 + 32 + 32;
/// The bytes of an encoded [`Invoice`].
pub const INVOICE_BYTES: usize = 17 + ORDER_BYTES + 32 + 64;

/// What is bought, from whom, and on what terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub recipient: Address,
    pub keyset: [u8; 32],
    pub profile: ChainProfile,
    pub expiry: u32,
    pub amount: Msat,
    /// Fresh random bytes: no two orders share one.
    pub reference: [u8; 32],
    /// An opaque digest of the goods or services; the order does not
    /// interpret it.
    pub description: [u8; 32],
}

impl Order {
    /// An order with a fresh random `reference`.
    pub fn new(
        recipient: Address,
        keyset: [u8; 32],
        profile: ChainProfile,
        expiry: u32,
        amount: Msat,
        description: [u8; 32],
    ) -> Self {
        let mut reference = [0u8; 32];
        rand_core::OsRng.fill_bytes(&mut reference);
        Self {
            recipient,
            keyset,
            profile,
            expiry,
            amount,
            reference,
            description,
        }
    }

    /// Its fixed canonical bytes: the tag, then each field in order, big
    /// endian.
    pub fn to_bytes(&self) -> [u8; ORDER_BYTES] {
        let mut bytes = Vec::with_capacity(ORDER_BYTES);
        bytes.extend(ORDER_TAG);
        bytes.extend(self.recipient.to_bytes());
        bytes.extend(self.keyset);
        bytes.push(self.profile.tag());
        bytes.extend(self.expiry.to_be_bytes());
        bytes.extend(self.amount.msat().to_be_bytes());
        bytes.extend(self.reference);
        bytes.extend(self.description);
        bytes.try_into().expect("fixed width")
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let mut r = Reader::new(bytes, "order", ORDER_TAG)?;
        let recipient = Address::from_bytes(r.take(ADDRESS_BYTES)?)?;
        let keyset = r.array()?;
        let profile = ChainProfile::from_tag(r.byte()?).ok_or_else(|| r.bad("profile"))?;
        let expiry = r.u32()?;
        let amount = Msat::from_msat(r.u64()?);
        let reference = r.array()?;
        let description = r.array()?;
        r.finish()?;
        Ok(Self {
            recipient,
            keyset,
            profile,
            expiry,
            amount,
            reference,
            description,
        })
    }

    /// A domain-separated hash of every field.
    pub fn commitment(&self) -> [u8; 32] {
        tagged_hash(COMMITMENT_DOMAIN, &[&self.to_bytes()])
    }

    fn validate(&self) -> Result<(), Error> {
        if self.amount.is_zero() || self.amount.msat() >= 1 << 48 || self.expiry == 0 {
            return Err(Error::Protocol("invalid order amount or expiry".into()));
        }
        Ok(())
    }

    fn tweak(&self) -> Result<k256::Scalar, Error> {
        let seed = tagged_hash("licash/receipt-key/v1", &[&self.commitment()]);
        bound_tweak(&self.recipient.spend(), &seed).to_scalar()
    }

    /// The public key specific to this order. The hub sees only this key
    /// and the commitment, while the verifier can check the recipient.
    pub fn signature_key(&self) -> Result<[u8; 32], Error> {
        self.validate()?;
        let point = self.recipient.spend().to_projective()? + generator_mul(&self.tweak()?);
        if point == k256::ProjectivePoint::IDENTITY {
            return Err(Error::InvalidPoint);
        }
        Ok(Point::from_projective(&point).x_only())
    }

    /// The signature condition at the chosen checkpoint and confirmation depth.
    pub fn signature_terms(
        &self,
        checkpoint: [u8; 32],
        depth: u32,
    ) -> Result<SignatureTerms, Error> {
        SignatureTerms::new(
            self.profile,
            checkpoint,
            self.expiry,
            depth,
            self.signature_key()?,
            self.commitment(),
        )
    }

    /// Sign a proposal after the wallet checked its outputs, timing and certificate.
    pub fn accept(&self, keys: &OwnerKeys, proposal: &Proposal) -> Result<Signature, Error> {
        let terms = proposal
            .lock()
            .and_then(|lock| lock.terms().signature())
            .ok_or_else(|| Error::Protocol("expected signature lock".into()))?;
        if keys.address() != self.recipient
            || *proposal.keyset_id() != self.keyset
            || *terms != self.signature_terms(*terms.checkpoint(), terms.depth())?
        {
            return Err(Error::Protocol("signature lock differs from order".into()));
        }
        schnorr_sign(
            &(*keys.spend_secret() + self.tweak()?),
            &terms.digest(&proposal.id()),
        )
    }

    /// Check the signature for this order and the exact proposal ID.
    pub fn verify_acceptance(
        &self,
        source: &ProposalId,
        signature: &Signature,
    ) -> Result<(), Error> {
        let digest = SignatureTerms::acceptance_digest(source, &self.commitment());
        schnorr_verify(&self.signature_key()?, &digest, signature)
    }

    fn spend_x(&self) -> [u8; 32] {
        self.recipient.spend().x_only()
    }

    fn accept_digest(&self) -> [u8; 32] {
        tagged_hash(ACCEPT_DOMAIN, &[&self.commitment()])
    }
}

/// An order with the recipient's nonce for its acceptance, authenticated
/// by the recipient so that a payer knows the nonce is the recipient's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invoice {
    order: Order,
    r_x: [u8; 32],
    auth: Signature,
}

impl Invoice {
    /// Sign the acceptance of `order` once under the recipient's spend key.
    /// The invoice carries the signature's nonce only: the returned
    /// signature is the recipient's to keep until a payment reveals its
    /// scalar to the payer.
    pub fn issue(order: Order, keys: &OwnerKeys) -> Result<(Invoice, Signature), Error> {
        order.validate()?;
        if keys.address() != order.recipient {
            return Err(Error::Protocol("order is not for these keys".into()));
        }
        let accepted = schnorr_sign(keys.spend_secret(), &order.accept_digest())?;
        let r_x: [u8; 32] = accepted.0[..32].try_into().expect("32 bytes");
        let auth = schnorr_sign(keys.spend_secret(), &auth_digest(&order, &r_x))?;
        let invoice = Invoice::checked(order, r_x, auth)?;
        invoice.verify_receipt(&accepted)?;
        Ok((invoice, accepted))
    }

    fn checked(order: Order, r_x: [u8; 32], auth: Signature) -> Result<Invoice, Error> {
        order.validate()?;
        schnorr_verify(&order.spend_x(), &auth_digest(&order, &r_x), &auth)?;
        lift(&r_x)?;
        Ok(Invoice { order, r_x, auth })
    }

    pub fn order(&self) -> &Order {
        &self.order
    }

    /// The point `T = R + eP = sG` of the acceptance signature `(R, s)`,
    /// where `e` is the BIP340 challenge and `P` the recipient's spend key.
    /// A payment locked to it is claimed only with `s`. The identity is
    /// refused.
    pub fn point(&self) -> Result<Point, Error> {
        let x = self.order.spend_x();
        let e = schnorr_challenge(&self.r_x, &x, &self.order.accept_digest());
        let t = msm(&[(lift(&self.r_x)?, k256::Scalar::ONE), (lift(&x)?, e)]);
        if t.is_identity() {
            return Err(Error::InvalidPoint);
        }
        Ok(t.to_point())
    }

    /// The recipient's acceptance signature from its scalar `s`, once it is
    /// shown to verify.
    pub fn complete(&self, secret: &[u8; 32]) -> Result<Signature, Error> {
        let mut sig = [0u8; 64];
        sig[..32].copy_from_slice(&self.r_x);
        sig[32..].copy_from_slice(secret);
        let sig = Signature(sig);
        self.verify_receipt(&sig)?;
        Ok(sig)
    }

    /// Whether `sig` is the recipient's acceptance of this invoice's order
    /// with this invoice's nonce.
    pub fn verify_receipt(&self, sig: &Signature) -> Result<(), Error> {
        if sig.0[..32] != self.r_x {
            return Err(Error::BadSignature);
        }
        schnorr_verify(&self.order.spend_x(), &self.order.accept_digest(), sig)
    }

    /// Its fixed canonical bytes: the tag, the order, the nonce and the
    /// authentication.
    pub fn to_bytes(&self) -> [u8; INVOICE_BYTES] {
        let mut bytes = Vec::with_capacity(INVOICE_BYTES);
        bytes.extend(INVOICE_TAG);
        bytes.extend(self.order.to_bytes());
        bytes.extend(self.r_x);
        bytes.extend(self.auth.0);
        bytes.try_into().expect("fixed width")
    }

    /// Decode and authenticate: an invoice that is not the recipient's own
    /// is refused.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let mut r = Reader::new(bytes, "invoice", INVOICE_TAG)?;
        let order = Order::from_bytes(r.take(ORDER_BYTES)?)?;
        let r_x = r.array()?;
        let auth = Signature(r.array()?);
        r.finish()?;
        Invoice::checked(order, r_x, auth)
    }
}

fn auth_digest(order: &Order, r_x: &[u8; 32]) -> [u8; 32] {
    tagged_hash(AUTH_DOMAIN, &[&order.commitment(), r_x])
}

/// The point with x-coordinate `x` and even y (BIP340's lift).
fn lift(x: &[u8; 32]) -> Result<Pt, Error> {
    let mut enc = [0u8; 33];
    enc[0] = 0x02;
    enc[1..].copy_from_slice(x);
    Pt::from_point(&Point(enc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{generator_mul, ScalarBytes};

    fn keys(n: u8) -> OwnerKeys {
        OwnerKeys::from_seed(&[n; 32]).unwrap()
    }

    fn order_for(keys: &OwnerKeys) -> Order {
        Order::new(
            keys.address(),
            [7; 32],
            ChainProfile::Core30Signet,
            900_000,
            Msat::sats(21),
            [9; 32],
        )
    }

    fn issued(n: u8) -> (Invoice, Signature, OwnerKeys) {
        let k = keys(n);
        let (invoice, sig) = Invoice::issue(order_for(&k), &k).unwrap();
        (invoice, sig, k)
    }

    #[test]
    fn an_order_roundtrips_and_commits_to_every_field() {
        let k = keys(1);
        let order = order_for(&k);
        assert_eq!(Order::from_bytes(&order.to_bytes()), Ok(order.clone()));
        let base = order.commitment();
        assert_eq!(base, order.commitment());

        let mut changed = Vec::new();
        let mut o = order.clone();
        o.recipient = keys(2).address();
        changed.push(o);
        let mut o = order.clone();
        o.keyset[0] ^= 1;
        changed.push(o);
        let mut o = order.clone();
        o.profile = ChainProfile::Mutinynet;
        changed.push(o);
        let mut o = order.clone();
        o.expiry += 1;
        changed.push(o);
        let mut o = order.clone();
        o.amount = Msat::sats(22);
        changed.push(o);
        let mut o = order.clone();
        o.reference[31] ^= 1;
        changed.push(o);
        let mut o = order.clone();
        o.description[0] ^= 1;
        changed.push(o);
        for o in changed {
            assert_ne!(o.commitment(), base);
            assert_ne!(o.to_bytes(), order.to_bytes());
        }
    }

    #[test]
    fn orders_have_fresh_references() {
        let k = keys(1);
        assert_ne!(order_for(&k).reference, order_for(&k).reference);
    }

    #[test]
    fn an_order_refuses_bad_bytes() {
        let order = order_for(&keys(1));
        let bytes = order.to_bytes();
        assert!(Order::from_bytes(&bytes[..ORDER_BYTES - 1]).is_err());
        let mut long = bytes.to_vec();
        long.push(0);
        assert!(Order::from_bytes(&long).is_err());
        let mut tagged = bytes;
        tagged[0] ^= 1;
        assert!(Order::from_bytes(&tagged).is_err());
        let mut profile = bytes;
        profile[15 + ADDRESS_BYTES + 32] = 2;
        assert!(Order::from_bytes(&profile).is_err());
    }

    #[test]
    fn paying_reveals_a_signature_the_invoice_verifies() {
        for n in 1..=6 {
            let (invoice, sig, _) = issued(n);
            invoice.verify_receipt(&sig).unwrap();

            let secret: [u8; 32] = sig.0[32..].try_into().unwrap();
            let s = ScalarBytes(secret).to_scalar().unwrap();
            assert_eq!(
                invoice.point().unwrap(),
                Point::from_projective(&generator_mul(&s))
            );
            assert_eq!(invoice.complete(&secret), Ok(sig));
        }
    }

    #[test]
    fn an_invoice_roundtrips_in_bytes() {
        let (invoice, sig, _) = issued(1);
        let bytes = invoice.to_bytes();
        let back = Invoice::from_bytes(&bytes).unwrap();
        assert_eq!(back, invoice);
        assert_eq!(back.order(), invoice.order());
        assert_eq!(back.point(), invoice.point());
        back.verify_receipt(&sig).unwrap();
        assert!(!format!("{invoice:?}").contains(&hex::encode(&sig.0[32..])));
        assert!(!bytes.windows(32).any(|w| w == &sig.0[32..]));
    }

    #[test]
    fn a_tampered_invoice_is_refused() {
        let (invoice, _, _) = issued(1);
        let bytes = invoice.to_bytes();
        for i in 0..INVOICE_BYTES {
            let mut t = bytes;
            t[i] ^= 1;
            assert!(Invoice::from_bytes(&t).is_err(), "byte {i}");
        }
        assert!(Invoice::from_bytes(&bytes[..INVOICE_BYTES - 1]).is_err());
        let mut long = bytes.to_vec();
        long.push(0);
        assert!(Invoice::from_bytes(&long).is_err());
    }

    #[test]
    fn an_invoice_by_another_key_is_refused() {
        let (invoice, _, _) = issued(1);
        let other = keys(2);
        let mut forged = order_for(&other);
        forged.recipient = invoice.order.recipient;
        assert!(Invoice::issue(forged, &other).is_err());

        let mut spliced = invoice.clone();
        spliced.auth = Invoice::issue(order_for(&other), &other).unwrap().0.auth;
        assert!(Invoice::from_bytes(&spliced.to_bytes()).is_err());
    }

    #[test]
    fn a_receipt_is_for_its_invoice_alone() {
        let (invoice, sig, k) = issued(1);

        let (again, again_sig) = Invoice::issue(invoice.order.clone(), &k).unwrap();
        assert_ne!(again.r_x, invoice.r_x);
        assert!(invoice.verify_receipt(&again_sig).is_err());
        assert!(again.verify_receipt(&sig).is_err());

        let (other, other_sig, _) = issued(1);
        assert_ne!(other.order.reference, invoice.order.reference);
        assert!(invoice.verify_receipt(&other_sig).is_err());

        let mut tampered = sig;
        tampered.0[63] ^= 1;
        assert!(invoice.verify_receipt(&tampered).is_err());
        let mut moved = invoice.clone();
        moved.order.amount = Msat::sats(1);
        assert!(moved.verify_receipt(&sig).is_err());
    }

    #[test]
    fn a_wrong_scalar_does_not_complete() {
        let (invoice, sig, _) = issued(1);
        let mut secret: [u8; 32] = sig.0[32..].try_into().unwrap();
        secret[31] ^= 1;
        assert_eq!(invoice.complete(&secret), Err(Error::BadSignature));
        assert!(invoice.complete(&[0; 32]).is_err());
        assert!(invoice.complete(&[0xff; 32]).is_err());
    }

    #[test]
    fn the_acceptance_and_the_authentication_use_different_domains() {
        let (invoice, _, _) = issued(1);
        assert_ne!(
            invoice.order.accept_digest(),
            auth_digest(&invoice.order, &invoice.r_x)
        );
        assert!(invoice.verify_receipt(&invoice.auth).is_err());
    }
}
