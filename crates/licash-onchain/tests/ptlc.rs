//! Adaptor signatures of claims of coins by their key path, signed by both
//! keys' holders together (MuSig2), each as its own party.

use bitcoin::{
    hashes::{sha256, Hash},
    key::Secp256k1,
    secp256k1::{SecretKey, XOnlyPublicKey},
    Amount, FeeRate, OutPoint, ScriptBuf, Transaction, Txid,
};
use licash_onchain::{
    deposit::{Error, Htlc},
    ptlc::{start, Spend},
};

const VALUE: Amount = Amount::from_sat(100_000);

fn secret(n: u32) -> SecretKey {
    SecretKey::from_slice(&sha256::Hash::hash(&n.to_be_bytes()).to_byte_array()).unwrap()
}

fn key(secret: &SecretKey) -> XOnlyPublicKey {
    secret.x_only_public_key(&Secp256k1::new()).0
}

fn terms(claim: &SecretKey, refund: &SecretKey) -> Htlc {
    Htlc {
        hash: [0; 32],
        claim: key(claim),
        refund: key(refund),
        timeout: 850_000,
        sized: true,
    }
}

fn funding() -> OutPoint {
    OutPoint {
        txid: Txid::from_byte_array([3; 32]),
        vout: 1,
    }
}

fn unsigned(terms: &Htlc) -> Transaction {
    terms
        .key_claim_capped(
            funding(),
            VALUE,
            ScriptBuf::new_p2tr(&Secp256k1::new(), terms.claim, None),
            FeeRate::from_sat_per_vb_u32(2),
        )
        .unwrap()
}

fn spend<'a>(terms: &'a Htlc, tx: &'a Transaction, point: [u8; 33]) -> Spend<'a> {
    Spend {
        terms,
        tx,
        funding: funding(),
        value: VALUE,
        point,
    }
}

fn point_of(scalar: &SecretKey) -> [u8; 33] {
    scalar.public_key(&Secp256k1::new()).serialize()
}

struct Session {
    claim: SecretKey,
    refund: SecretKey,
    terms: Htlc,
    tx: Transaction,
    scalar: SecretKey,
}

fn session() -> Session {
    let (claim, refund, scalar) = (secret(1), secret(2), secret(3));
    let terms = terms(&claim, &refund);
    let tx = unsigned(&terms);
    Session {
        claim,
        refund,
        terms,
        tx,
        scalar,
    }
}

impl Session {
    fn spend(&self) -> Spend<'_> {
        spend(&self.terms, &self.tx, point_of(&self.scalar))
    }

    fn adaptor(&self, finisher: &SecretKey, signer: &SecretKey) -> [u8; 65] {
        let spend = self.spend();
        let (last, last_nonce) = start(signer);
        let (first, first_nonce) = start(finisher);
        let partial = last.partial(&spend, signer, &first_nonce).unwrap();
        first
            .finish(&spend, finisher, &last_nonce, &partial)
            .unwrap()
    }
}

#[test]
fn each_role_of_either_key_signs_an_adaptor_that_completes_and_reveals() {
    let s = session();
    for (finisher, signer) in [(&s.claim, &s.refund), (&s.refund, &s.claim)] {
        let adaptor = s.adaptor(finisher, signer);
        let spend = s.spend();
        let signed = spend.complete(&adaptor, &s.scalar.secret_bytes()).unwrap();
        assert!(s.terms.spent_by_key(&signed, funding()));
        assert_eq!(signed.input[0].witness.len(), 1);
        assert_eq!(signed.input[0].witness.nth(0).unwrap().len(), 64);
        assert_eq!(
            spend.reveal(&adaptor, &signed),
            Some(s.scalar.secret_bytes())
        );
    }
}

#[test]
fn only_the_scalar_of_the_point_completes_the_adaptor() {
    let s = session();
    let adaptor = s.adaptor(&s.claim, &s.refund);
    let spend = s.spend();
    assert!(spend.complete(&adaptor, &secret(4).secret_bytes()).is_err());
    assert!(spend.complete(&adaptor, &[0; 32]).is_err());
    assert!(spend.complete(&adaptor, &[0xff; 32]).is_err());
}

#[test]
fn a_tampered_adaptor_completes_nothing() {
    let s = session();
    let adaptor = s.adaptor(&s.claim, &s.refund);
    let spend = s.spend();
    for i in [0, 1, 20, 33, 40, 64] {
        let mut bad = adaptor;
        bad[i] ^= 1;
        assert!(
            spend.complete(&bad, &s.scalar.secret_bytes()).is_err(),
            "{i}"
        );
        let signed = spend.complete(&adaptor, &s.scalar.secret_bytes()).unwrap();
        assert_eq!(spend.reveal(&bad, &signed), None, "{i}");
    }
    let other = {
        let mut tx = s.tx.clone();
        tx.output[0].value -= Amount::from_sat(1);
        tx
    };
    let elsewhere = spend_with(&s, &other);
    assert!(elsewhere
        .complete(&adaptor, &s.scalar.secret_bytes())
        .is_err());
}

fn spend_with<'a>(s: &'a Session, tx: &'a Transaction) -> Spend<'a> {
    spend(&s.terms, tx, point_of(&s.scalar))
}

#[test]
fn a_spend_reveals_only_when_it_is_the_one_signed_by_the_key_path() {
    let s = session();
    let adaptor = s.adaptor(&s.claim, &s.refund);
    let spend = s.spend();
    assert_eq!(spend.reveal(&adaptor, &s.tx), None);

    let signed = spend.complete(&adaptor, &s.scalar.secret_bytes()).unwrap();
    let mut extra = signed.clone();
    extra.input[0].witness.push([1u8]);
    assert_eq!(spend.reveal(&adaptor, &extra), None);

    let mut flipped = signed.clone();
    let mut bytes = flipped.input[0].witness.nth(0).unwrap().to_vec();
    bytes[40] ^= 1;
    flipped.input[0].witness = bitcoin::Witness::from_slice(&[bytes]);
    assert_eq!(spend.reveal(&adaptor, &flipped), None);

    let mut sighash = signed.clone();
    let mut bytes = sighash.input[0].witness.nth(0).unwrap().to_vec();
    bytes.push(0x01);
    sighash.input[0].witness = bitcoin::Witness::from_slice(&[bytes]);
    assert_eq!(spend.reveal(&adaptor, &sighash), None);

    let mut elsewhere = signed.clone();
    elsewhere.output[0].value -= Amount::from_sat(1);
    assert_eq!(spend.reveal(&adaptor, &elsewhere), None);

    let other = Session {
        scalar: secret(5),
        ..session()
    };
    let other_adaptor = other.adaptor(&other.claim, &other.refund);
    let foreign = other
        .spend()
        .complete(&other_adaptor, &other.scalar.secret_bytes())
        .unwrap();
    assert_eq!(spend.reveal(&adaptor, &foreign), None);
}

#[test]
fn a_tampered_partial_or_nonce_is_refused() {
    let s = session();
    let spend = s.spend();
    let round = || {
        let (last, last_nonce) = start(&s.refund);
        let (first, first_nonce) = start(&s.claim);
        let partial = last.partial(&spend, &s.refund, &first_nonce).unwrap();
        (first, last_nonce, partial)
    };
    let (first, nonce, partial) = round();
    assert!(first.finish(&spend, &s.claim, &nonce, &partial).is_ok());

    for i in [0, 15, 31] {
        let (first, nonce, mut partial) = round();
        partial[i] ^= 1;
        assert!(first.finish(&spend, &s.claim, &nonce, &partial).is_err());
    }
    let (first, nonce, partial) = round();
    let mut bad = nonce;
    bad[40] ^= 1;
    assert!(first.finish(&spend, &s.claim, &bad, &partial).is_err());
    for bytes in [[0xff; 66], [0; 66]] {
        let (first, _, partial) = round();
        assert!(first.finish(&spend, &s.claim, &bytes, &partial).is_err());
    }
    let (first, nonce, _) = round();
    assert!(first.finish(&spend, &s.claim, &nonce, &[0xff; 32]).is_err());
}

#[test]
fn a_partial_of_another_spend_or_point_is_refused() {
    let s = session();
    let (last, last_nonce) = start(&s.refund);
    let (first, first_nonce) = start(&s.claim);
    let partial = last.partial(&s.spend(), &s.refund, &first_nonce).unwrap();

    let other_point = spend(&s.terms, &s.tx, point_of(&secret(9)));
    assert!(first
        .finish(&other_point, &s.claim, &last_nonce, &partial)
        .is_err());

    let mut tx = s.tx.clone();
    tx.output[0].value -= Amount::from_sat(1);
    let (first, _) = start(&s.claim);
    assert!(first
        .finish(&spend_with(&s, &tx), &s.claim, &last_nonce, &partial)
        .is_err());
}

#[test]
fn a_nonce_that_is_ones_own_is_refused() {
    let s = session();
    let (a, nonce) = start(&s.claim);
    assert!(a.partial(&s.spend(), &s.claim, &nonce).is_err());
}

#[test]
fn terms_a_point_lock_does_not_have_are_refused() {
    let s = session();
    let (_, nonce) = start(&s.refund);
    let point = point_of(&s.scalar);

    let hashed = Htlc {
        hash: [1; 32],
        ..s.terms
    };
    let loose = Htlc {
        sized: false,
        ..s.terms
    };
    let same = Htlc {
        refund: s.terms.claim,
        ..s.terms
    };
    for terms in [hashed, loose, same] {
        let tx = unsigned(&terms);
        let (me, _) = start(&s.claim);
        let spend = spend(&terms, &tx, point);
        assert!(matches!(
            me.partial(&spend, &s.claim, &nonce),
            Err(Error::Signing(_))
        ));
        assert!(spend.complete(&[2; 65], &s.scalar.secret_bytes()).is_err());
        assert_eq!(spend.reveal(&[2; 65], &tx), None);
    }
}

#[test]
fn a_key_of_neither_party_or_a_bad_point_is_refused() {
    let s = session();
    let (_, nonce) = start(&s.refund);
    let (me, _) = start(&s.claim);
    assert!(matches!(
        me.partial(&s.spend(), &secret(7), &nonce),
        Err(Error::Key)
    ));

    for point in [[0u8; 33], [0xffu8; 33], {
        let mut p = point_of(&s.scalar);
        p[0] = 5;
        p
    }] {
        let (me, _) = start(&s.claim);
        let spend = spend(&s.terms, &s.tx, point);
        assert!(me.partial(&spend, &s.claim, &nonce).is_err());
    }
}

#[test]
fn a_spend_of_another_coin_or_more_is_refused() {
    let s = session();
    let (_, nonce) = start(&s.refund);
    let (me, _) = start(&s.claim);
    let spend = Spend {
        funding: OutPoint {
            vout: 2,
            ..funding()
        },
        ..s.spend()
    };
    assert!(me.partial(&spend, &s.claim, &nonce).is_err());
}

#[test]
fn started_nonces_are_random() {
    let k = secret(1);
    let (_, a) = start(&k);
    let (_, b) = start(&k);
    assert_ne!(a, b);
}
