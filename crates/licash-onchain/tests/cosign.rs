//! Claims of hash-locked coins by their key path, signed by both keys'
//! holders together (MuSig2), checked against what a node verifies of a
//! taproot key spend.

use bitcoin::{
    hashes::{sha256, Hash},
    key::Secp256k1,
    secp256k1::{schnorr, Message, SecretKey, XOnlyPublicKey},
    sighash::{Prevouts, SighashCache},
    Amount, FeeRate, OutPoint, ScriptBuf, TapSighashType, Transaction, TxOut, Txid,
};
use licash_onchain::{
    cosign::{sign_last, start},
    deposit::{Error, Htlc},
    silent,
};

const VALUE: Amount = Amount::from_sat(100_000);

fn secret(n: u32) -> SecretKey {
    SecretKey::from_slice(&sha256::Hash::hash(&n.to_be_bytes()).to_byte_array()).unwrap()
}

fn key(secret: &SecretKey) -> XOnlyPublicKey {
    secret.x_only_public_key(&Secp256k1::new()).0
}

fn htlc_of(claim: &SecretKey, refund: &SecretKey) -> Htlc {
    Htlc {
        hash: sha256::Hash::hash(&[7; 32]).to_byte_array(),
        claim: key(claim),
        refund: key(refund),
        timeout: 850_000,
        wait: None,
        sized: true,
    }
}

fn funding() -> OutPoint {
    OutPoint {
        txid: Txid::from_byte_array([3; 32]),
        vout: 1,
    }
}

fn to() -> ScriptBuf {
    ScriptBuf::new_p2tr_tweaked(bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(
        key(&secret(999)),
    ))
}

/// What a node checks of `tx`'s spend of `htlc` by its key path: a
/// signature alone, of the output key, over the spend.
fn verify_key(htlc: &Htlc, tx: &Transaction) {
    let witness: Vec<&[u8]> = tx.input[0].witness.iter().collect();
    assert_eq!(witness.len(), 1);
    assert_eq!(witness[0].len(), 64);
    let output = htlc.script_pubkey();
    let output_key = XOnlyPublicKey::from_slice(&output.as_bytes()[2..]).unwrap();
    let prevout = TxOut {
        value: VALUE,
        script_pubkey: output,
    };
    let sighash = SighashCache::new(tx)
        .taproot_key_spend_signature_hash(0, &Prevouts::All(&[prevout]), TapSighashType::Default)
        .unwrap();
    let message = Message::from_digest(sighash.to_byte_array());
    let signature = schnorr::Signature::from_slice(witness[0]).unwrap();
    Secp256k1::verification_only()
        .verify_schnorr(&signature, &message, &output_key)
        .unwrap();
}

/// `tx` signed by the holders of `first`, who starts, and `last`.
fn cosign(
    htlc: &Htlc,
    tx: &Transaction,
    first: &SecretKey,
    last: &SecretKey,
) -> Result<Transaction, Error> {
    let (started, nonce) = start(htlc, first)?;
    let (theirs, partial) = sign_last(htlc, tx, funding(), VALUE, last, &nonce)?;
    started.finish(tx, funding(), VALUE, &theirs, &partial)
}

/// Both keys' holders sign a claim by the key path together, whichever
/// starts, whatever the parity of each key, of their aggregate and of the
/// output key, sized or not, refunded by height or by wait.
#[test]
fn both_holders_sign_a_claim_by_the_key_path_of_every_parity() {
    let secp = Secp256k1::new();
    let rate = FeeRate::from_sat_per_vb(2).unwrap();
    let mut seen = std::collections::HashSet::new();
    let mut n: u32 = 0;
    while seen.len() < 16 {
        n += 1;
        assert!(n < 2000, "parities seen: {seen:?}");
        let (claim, refund) = (secret(2 * n), secret(2 * n + 1));
        let htlc = Htlc {
            sized: n.is_multiple_of(2),
            wait: n.is_multiple_of(3).then_some(2016),
            ..htlc_of(&claim, &refund)
        };
        let parities = (
            claim.x_only_public_key(&secp).1,
            refund.x_only_public_key(&secp).1,
            htlc.key_agg().point.x_only_public_key().1,
            htlc.spend_info().output_key_parity(),
        );
        if !seen.insert(format!("{parities:?}")) {
            continue;
        }
        let tx = htlc.key_claim_capped(funding(), VALUE, to(), rate).unwrap();
        assert!(tx.input[0].witness.is_empty());
        for (first, last) in [(&claim, &refund), (&refund, &claim)] {
            let signed = cosign(&htlc, &tx, first, last).unwrap();
            verify_key(&htlc, &signed);
            assert_eq!(signed.compute_txid(), tx.compute_txid());
            // Enforcing no time, replaceable, as a claim by its script.
            assert_eq!(signed.lock_time, bitcoin::absolute::LockTime::ZERO);
            assert_eq!(
                signed.input[0].sequence,
                bitcoin::Sequence::ENABLE_RBF_NO_LOCKTIME
            );
            // Its fee at the rate, of itself as signed.
            let fee = VALUE - signed.output[0].value;
            assert_eq!(fee, rate.fee_wu(signed.weight()).unwrap());
        }
    }
}

/// A claim by the key path shows no script, hash or preimage: told from
/// claims by the script and refunds, of the same txid as the claim by the
/// script paying as much, lighter.
#[test]
fn a_claim_by_the_key_path_shows_nothing_of_the_terms() {
    let (claim, refund) = (secret(1), secret(2));
    let htlc = htlc_of(&claim, &refund);
    let amount = Amount::from_sat(99_000);
    let tx = htlc
        .key_claim_exact(funding(), VALUE, to(), amount)
        .unwrap();
    let by_key = cosign(&htlc, &tx, &claim, &refund).unwrap();
    verify_key(&htlc, &by_key);
    let by_script = htlc
        .claim_exact(funding(), VALUE, to(), amount, &claim, &[7; 32])
        .unwrap();
    assert_eq!(by_key.compute_txid(), by_script.compute_txid());
    assert_ne!(by_key.compute_wtxid(), by_script.compute_wtxid());
    assert!(by_key.weight() < by_script.weight());
    let witness: Vec<u8> = by_key.input[0].witness.iter().flatten().copied().collect();
    for shown in [&htlc.hash[..], &[7; 32], htlc.claim_script().as_bytes()] {
        assert!(!witness.windows(shown.len()).any(|w| w == shown));
    }

    assert!(htlc.spent_by_key(&by_key, funding()));
    assert!(!htlc.claimed_by(&by_key, funding()));
    assert_eq!(htlc.preimage_in(&by_key, funding()), None);
    assert!(!htlc.spent_by_key(&by_script, funding()));
    let refunded = htlc
        .refund_tx(
            funding(),
            VALUE,
            to(),
            FeeRate::from_sat_per_vb(1).unwrap(),
            &refund,
        )
        .unwrap();
    assert!(!htlc.spent_by_key(&refunded, funding()));
    let other = OutPoint {
        vout: 0,
        ..funding()
    };
    assert!(!htlc.spent_by_key(&by_key, other));
}

/// Each signer signs a spend of the coin alone, of a key of its own, and
/// takes only the other key's part: anything else is refused, and the
/// signature is checked of the output key before the spend is kept.
#[test]
fn a_cosigner_refuses_what_is_not_its_part() {
    let (claim, refund) = (secret(1), secret(2));
    let htlc = htlc_of(&claim, &refund);
    let rate = FeeRate::from_sat_per_vb(1).unwrap();
    let tx = htlc.key_claim_capped(funding(), VALUE, to(), rate).unwrap();
    // A key of neither.
    assert!(matches!(start(&htlc, &secret(3)), Err(Error::Key)));
    let (_, nonce) = start(&htlc, &claim).unwrap();
    assert!(matches!(
        sign_last(&htlc, &tx, funding(), VALUE, &secret(3), &nonce),
        Err(Error::Key)
    ));
    // Secrets negated are of the same x-only keys.
    let signed = cosign(&htlc, &tx, &claim.negate(), &refund.negate()).unwrap();
    verify_key(&htlc, &signed);
    // A spend of another coin, or of more than the coin.
    let other = OutPoint {
        vout: 7,
        ..funding()
    };
    assert!(sign_last(&htlc, &tx, other, VALUE, &refund, &nonce).is_err());
    let mut more = tx.clone();
    more.input.push(more.input[0].clone());
    more.input[1].previous_output = other;
    assert!(sign_last(&htlc, &more, funding(), VALUE, &refund, &nonce).is_err());
    let (started, _) = start(&htlc, &claim).unwrap();
    let (theirs, partial) = sign_last(&htlc, &tx, funding(), VALUE, &refund, &nonce).unwrap();
    assert!(started
        .finish(&more, funding(), VALUE, &theirs, &partial)
        .is_err());

    // A partial signature of another spend, or of another nonce.
    let (started, nonce) = start(&htlc, &claim).unwrap();
    let dearer = htlc
        .key_claim_capped(funding(), VALUE, to(), FeeRate::from_sat_per_vb(5).unwrap())
        .unwrap();
    let (theirs, partial) = sign_last(&htlc, &dearer, funding(), VALUE, &refund, &nonce).unwrap();
    assert!(started
        .finish(&tx, funding(), VALUE, &theirs, &partial)
        .is_err());
    let (started, _) = start(&htlc, &claim).unwrap();
    let (theirs, partial) = sign_last(&htlc, &tx, funding(), VALUE, &refund, &nonce).unwrap();
    assert!(started
        .finish(&tx, funding(), VALUE, &theirs, &partial)
        .is_err());
    // Of another worth: another signature hash.
    let (started, nonce) = start(&htlc, &claim).unwrap();
    let more_worth = VALUE + Amount::from_sat(1);
    let (theirs, partial) = sign_last(&htlc, &tx, funding(), more_worth, &refund, &nonce).unwrap();
    assert!(started
        .finish(&tx, funding(), VALUE, &theirs, &partial)
        .is_err());
    // A signature of anything but the output key over the spend.
    assert!(htlc
        .with_key_signature(tx.clone(), funding(), VALUE, &[1; 64])
        .is_err());
}

/// The last signer's nonce is of its key, the other's nonce and the spend:
/// the same for the same, another for any other, so it never signs two
/// spends of one nonce.
#[test]
fn the_last_signers_nonce_is_derived_of_the_other_nonce_and_the_spend() {
    let (claim, refund) = (secret(1), secret(2));
    let htlc = htlc_of(&claim, &refund);
    let at = |rate| {
        htlc.key_claim_capped(
            funding(),
            VALUE,
            to(),
            FeeRate::from_sat_per_vb(rate).unwrap(),
        )
        .unwrap()
    };
    let (tx, other) = (at(1), at(2));
    let last =
        |tx: &Transaction, nonce| sign_last(&htlc, tx, funding(), VALUE, &refund, nonce).unwrap();
    let (_, a) = start(&htlc, &claim).unwrap();
    let (_, b) = start(&htlc, &claim).unwrap();
    assert_ne!(a, b, "a starter's nonce is random");
    assert_eq!(last(&tx, &a), last(&tx, &a));
    assert_ne!(last(&tx, &a).0, last(&tx, &b).0);
    assert_ne!(last(&tx, &a).0, last(&other, &a).0);
}

/// A payout's claim by the key path counts for silent payments as its
/// claim by the script does: the same input key, so the same tweak.
#[test]
fn a_claim_by_the_key_path_counts_for_silent_payments_as_by_the_script() {
    let (claim, refund) = (secret(1), secret(2));
    let htlc = htlc_of(&claim, &refund);
    let amount = Amount::from_sat(99_000);
    let tx = htlc
        .key_claim_exact(funding(), VALUE, to(), amount)
        .unwrap();
    let by_key = cosign(&htlc, &tx, &claim, &refund).unwrap();
    let by_script = htlc
        .claim_exact(funding(), VALUE, to(), amount, &claim, &[7; 32])
        .unwrap();
    let prevout = htlc.script_pubkey();
    let tweak = |tx: &Transaction| silent::tweak(tx, &[prevout.as_script()]);
    assert!(tweak(&by_key).is_some());
    assert_eq!(tweak(&by_key), tweak(&by_script));
}
