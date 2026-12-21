//! A note owned by aggregates (MuSig2, BIP327 n-of-n): its spend root and its
//! hold root are aggregates of different participants' legs, so its one-time
//! keys `P` and `Q` are those roots plainly tweaked (`Derivation::spend_tweak`,
//! `hold_tweak`), and each authorizes with one BIP340 signature that Licash
//! verifies unchanged. An independent aggregate is the key of a signature lock.

use bitcoin::hashes::{sha256, Hash};
use licash::{
    address::{Address, Ephemeral, OwnerKeys, ScanKey},
    authorization::{granted_digest, plain_digest, Authorization, PreparedGrant, SignedProposal},
    claim::Branch,
    crypto::{scalar_from_hash, x_only_pub, Point as LPoint, Signature},
    hold::{authorization_root, Context, Envelope, Record},
    note::{Derivation, IssuerKeys, Message},
    spend::{ChainProfile, Output, Proposal, ProposalId, SignatureTerms, TimedLock},
    Msat,
};
use musig2::{
    secp::{Point, Scalar},
    FirstRound, KeyAggContext, LiftedSignature, PartialSignature, SecNonceSpices,
};
use rand_core::{OsRng, RngCore};

fn legs(name: &str, size: usize) -> Vec<Scalar> {
    (0..size)
        .map(|i| {
            let hash = sha256::Hash::hash(format!("{name}/{i}").as_bytes());
            Scalar::from_slice(&hash.to_byte_array()).unwrap()
        })
        .collect()
}

fn aggregate(secrets: &[Scalar]) -> KeyAggContext {
    KeyAggContext::new(secrets.iter().map(|s| s.base_point_mul())).unwrap()
}

fn x_only(ctx: &KeyAggContext) -> [u8; 32] {
    ctx.aggregated_pubkey::<Point>().serialize_xonly()
}

/// The BIP327 session of `ctx`'s signers over `message`, each signing with
/// the leg `secrets[i]` of its position `i` only.
fn cosign(
    ctx: &KeyAggContext,
    secrets: &[Scalar],
    message: &[u8; 32],
) -> Result<[u8; 64], Box<dyn std::error::Error>> {
    let mut rounds = Vec::new();
    for (i, secret) in secrets.iter().enumerate() {
        let mut seed = [0u8; 32];
        OsRng.fill_bytes(&mut seed);
        let spices = SecNonceSpices::new()
            .with_seckey(*secret)
            .with_message(message);
        rounds.push(FirstRound::new(ctx.clone(), seed, i, spices)?);
    }
    let nonces: Vec<_> = rounds.iter().map(FirstRound::our_public_nonce).collect();
    let mut seconds = Vec::new();
    for (mut round, secret) in rounds.into_iter().zip(secrets) {
        for (j, nonce) in nonces.iter().enumerate() {
            round.receive_nonce(j, nonce.clone())?;
        }
        seconds.push(round.finalize(*secret, *message)?);
    }
    let partials: Vec<PartialSignature> = seconds.iter().map(|s| s.our_signature()).collect();
    let mut first = seconds.remove(0);
    for (j, partial) in partials.iter().enumerate() {
        first.receive_signature(j, *partial)?;
    }
    Ok(first.finalize::<LiftedSignature>()?.serialize())
}

struct Fixture {
    keys: IssuerKeys,
    spend_legs: Vec<Scalar>,
    hold_legs: Vec<Scalar>,
    scan: ScanKey,
    note: Derivation,
    message: Message,
    p: KeyAggContext,
    q: KeyAggContext,
}

/// A group whose spend legs and hold legs belong to different participants,
/// with a scan key of its own, paid one note whose tweaks its scan agent
/// hands the signers.
fn fixture() -> Fixture {
    let keys = IssuerKeys::random();
    let spend_legs = legs("spend", 2);
    let hold_legs = legs("hold", 3);
    let (spend_root, hold_root) = (aggregate(&spend_legs), aggregate(&hold_legs));
    let scan_secret = sha256::Hash::hash(b"scan").to_byte_array();
    let scan = ScanKey::new(
        scalar_from_hash(&scan_secret),
        LPoint(spend_root.aggregated_pubkey::<Point>().serialize()),
        LPoint(hold_root.aggregated_pubkey::<Point>().serialize()),
    )
    .unwrap();

    let x = |seed: u8| x_only_pub(&scalar_from_hash(&[seed; 32]));
    let source = Message::new(x(17), x(19)).unwrap();
    let eph = Ephemeral::random();
    let paid = eph
        .derive(&scan.address(), Msat::sats(4), Branch::Pay, 0)
        .unwrap();
    let funding = Proposal::new(
        keys.keyset(),
        vec![source],
        eph.public(),
        vec![Output::from_derivation(keys.keyset(), &paid).unwrap()],
        Msat::ZERO,
        None,
    )
    .unwrap();

    let received = scan.receive(keys.keyset(), &funding).unwrap();
    let stranger = OwnerKeys::from_seed(&[9; 32]).unwrap();
    assert!(stranger
        .scan_key()
        .receive(keys.keyset(), &funding)
        .unwrap()
        .is_empty());
    let note = received[0].derivation.clone();
    let message = note.message().clone();
    let tweak = |bytes: [u8; 32]| Scalar::from_slice(&bytes).unwrap();
    let p = spend_root
        .with_plain_tweak(tweak(note.spend_tweak().0))
        .unwrap();
    let q = hold_root
        .with_plain_tweak(tweak(note.hold_tweak().0))
        .unwrap();
    Fixture {
        keys,
        spend_legs,
        hold_legs,
        scan,
        note,
        message,
        p,
        q,
    }
}

impl Fixture {
    /// A spend of the note to a payee, locked by `terms` if given, whose
    /// refund pays the group back.
    fn spend(&self, terms: Option<&SignatureTerms>) -> Proposal {
        let (keyset, eph) = (self.keys.keyset(), Ephemeral::random());
        let output = |to: &Address, branch| {
            let d = eph.derive(to, Msat::sats(4), branch, 0).unwrap();
            Output::from_derivation(keyset, &d).unwrap()
        };
        let payee = OwnerKeys::from_seed(&[2; 32]).unwrap().address();
        let lock = terms.map(|terms| {
            let refund = vec![output(&self.scan.address(), Branch::Refund)];
            TimedLock::new(terms.clone(), refund, Msat::ZERO).unwrap()
        });
        let outputs = vec![output(&payee, Branch::Pay)];
        let inputs = vec![self.message.clone()];
        Proposal::new(keyset, inputs, eph.public(), outputs, Msat::ZERO, lock).unwrap()
    }

    fn accepts(&self, proposal: &Proposal, auth: Authorization, sig: [u8; 64]) -> bool {
        SignedProposal::from_parts(
            self.keys.keyset(),
            proposal.clone(),
            auth,
            vec![Signature(sig)],
        )
        .is_ok()
    }
}

const CLAIM: Context = Context {
    base: [1; 32],
    deposit: [2; 36],
    amount: 4,
    claim_digest: [3; 32],
};

fn claim_accepts(note: &Message, sig: [u8; 64]) -> bool {
    let root = authorization_root(std::slice::from_ref(note), 1).unwrap();
    let record = Record {
        message: note.clone(),
        sig: Signature(sig),
    };
    Envelope::from_records(CLAIM, &root, vec![record], 1).is_ok()
}

#[test]
fn the_tweaked_aggregates_are_the_notes_keys_and_the_scan_key_only_recognizes_it() {
    let f = fixture();
    assert_eq!(&x_only(&f.p), f.message.owner());
    assert_eq!(&x_only(&f.q), f.message.hold());
    let address = f.scan.address();
    f.note
        .ownership()
        .verify(&address.spend(), &f.message)
        .unwrap();
}

#[test]
fn membership_order_missing_and_wrong_legs_are_refused() {
    let f = fixture();
    let digest = [7; 32];
    cosign(&f.p, &f.spend_legs, &digest).unwrap();
    cosign(&f.q, &f.hold_legs, &digest).unwrap();
    let members = |ctx: &KeyAggContext, own: &[Scalar], other: &[Scalar]| {
        for (i, leg) in own.iter().enumerate() {
            assert_eq!(ctx.pubkey_index(leg.base_point_mul()), Some(i));
        }
        assert!(other
            .iter()
            .all(|l| ctx.pubkey_index(l.base_point_mul()).is_none()));
    };
    members(&f.p, &f.spend_legs, &f.hold_legs);
    members(&f.q, &f.hold_legs, &f.spend_legs);

    let swapped = [f.spend_legs[1], f.spend_legs[0]];
    assert!(cosign(&f.p, &swapped, &digest).is_err());
    assert!(cosign(&f.p, &f.spend_legs[..1], &digest).is_err());
    assert!(cosign(&f.q, &f.hold_legs[..2], &digest).is_err());
    assert!(cosign(&f.p, &f.hold_legs[..2], &digest).is_err());
    let one_wrong = [f.spend_legs[0], f.hold_legs[0]];
    assert!(cosign(&f.p, &one_wrong, &digest).is_err());
    assert_ne!(
        x_only(&aggregate(&swapped)),
        x_only(&aggregate(&f.spend_legs))
    );
}

#[test]
fn a_normal_granted_payment_is_authorized_by_the_spend_aggregate_alone() {
    let f = fixture();
    let proposal = f.spend(None);
    let grant = PreparedGrant::new(&f.keys, &proposal).unwrap().offer();
    let digest = granted_digest(&proposal.id(), &grant.head().unwrap());
    let granted = || Authorization::Granted(Box::new(grant.clone()));

    let sig = cosign(&f.p, &f.spend_legs, &digest).unwrap();
    assert!(f.accepts(&proposal, granted(), sig));

    let plain = cosign(&f.p, &f.spend_legs, &plain_digest(&proposal.id())).unwrap();
    assert!(!f.accepts(&proposal, granted(), plain));
    let hold = cosign(&f.q, &f.hold_legs, &digest).unwrap();
    assert!(!f.accepts(&proposal, granted(), hold));
    let root = cosign(&aggregate(&f.spend_legs), &f.spend_legs, &digest).unwrap();
    assert!(!f.accepts(&proposal, granted(), root));
    assert!(!f.accepts(&f.spend(None), granted(), sig));
}

#[test]
fn the_hold_aggregate_authorizes_a_claim_and_the_spend_aggregate_does_not() {
    let f = fixture();
    let digest = CLAIM.signing_digest(&f.message);
    let sig = cosign(&f.q, &f.hold_legs, &digest).unwrap();
    assert!(claim_accepts(&f.message, sig));

    let spend = cosign(&f.p, &f.spend_legs, &digest).unwrap();
    assert!(!claim_accepts(&f.message, spend));
    let other = Context { amount: 5, ..CLAIM };
    let moved = cosign(&f.q, &f.hold_legs, &other.signing_digest(&f.message)).unwrap();
    assert!(!claim_accepts(&f.message, moved));
}

#[test]
fn an_independent_aggregate_signs_the_signature_lock_of_a_plainly_authorized_timed_lock() {
    let f = fixture();
    let attesters = legs("alice-bob", 2);
    let attest = aggregate(&attesters);
    let key = x_only(&attest);
    let terms = |expiry, depth| {
        SignatureTerms::new(
            ChainProfile::Core30DefaultRegtest,
            [9; 32],
            expiry,
            depth,
            key,
            [43; 32],
        )
        .unwrap()
    };
    let lock_terms = terms(1_000, 3);
    assert_ne!(lock_terms.root(), terms(2_000, 3).root());

    let proposal = f.spend(Some(&lock_terms));
    assert!(PreparedGrant::new(&f.keys, &proposal).is_err());
    let source = proposal.id();
    let owner = cosign(&f.p, &f.spend_legs, &plain_digest(&source)).unwrap();
    assert!(f.accepts(&proposal, Authorization::Plain, owner));

    let lock_digest = lock_terms.digest(&source);
    assert_ne!(lock_digest, plain_digest(&source));
    let paid = cosign(&attest, &attesters, &lock_digest).unwrap();
    assert!(lock_terms.pays(&source, &Signature(paid)));

    assert!(!lock_terms.pays(&ProposalId::from_bytes([5; 32]), &Signature(paid)));
    assert!(!lock_terms.pays(&source, &Signature(owner)));
    let alone = cosign(&aggregate(&attesters[..1]), &attesters[..1], &lock_digest).unwrap();
    assert!(!lock_terms.pays(&source, &Signature(alone)));
    assert!(cosign(&attest, &attesters[..1], &lock_digest).is_err());
}
