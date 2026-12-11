//! The early release of a timed lock: its owners' signatures, its opening
//! proofs, its bytes, and that its body can only be read as what it is.

use k256::Scalar;
use licash::{
    address::{Ephemeral, OwnerKeys, Received},
    chain::Checkpoint,
    claim::Branch,
    note::{IssuerKeys, Message},
    release::{covers_pay, Release},
    spend::{body_id, body_input, ChainProfile, Output, Proposal, TimedLock, TimedTerms},
    Error, Msat,
};
use sha2::{Digest, Sha256};

const WIRE_TAG_BYTES: usize = 15;
const HEAD: usize = WIRE_TAG_BYTES + 32 + 32 + 4;
const ENTRY: usize = 64 + 4 + 64 + 96;
const LOCK_AT: usize = WIRE_TAG_BYTES + 32;
const POSITION_AT: usize = 64;
const SIGNATURE_AT: usize = 68;
const PROOF_AT: usize = 132;

fn keys() -> IssuerKeys {
    static KEYS: std::sync::OnceLock<IssuerKeys> = std::sync::OnceLock::new();
    KEYS.get_or_init(IssuerKeys::random).clone()
}

fn owner(seed: u8) -> OwnerKeys {
    OwnerKeys::from_seed(&[seed; 32]).unwrap()
}

fn terms() -> TimedTerms {
    let cp = Checkpoint::genesis(ChainProfile::Core30DefaultRegtest).unwrap();
    TimedTerms::new(
        cp.profile(),
        cp.commitment(),
        4,
        3,
        Sha256::digest([83u8; 32]).into(),
    )
    .unwrap()
}

/// A lock of the payer's note whose Pay outputs go to `payees`, in order
/// (position `i` holds `4 + i` sats), and whose refund returns to the payer.
/// `ephemeral` tells locks of the same payees apart.
fn lock_of(payees: &[&OwnerKeys], ephemeral: u64) -> Proposal {
    let keyset = keys().keyset().clone();
    let eph = Ephemeral::from_scalar(Scalar::from(ephemeral)).unwrap();
    let pay = |i: usize, to: &OwnerKeys| {
        let d = eph
            .derive(&to.address(), Msat::sats(4 + i as u64), Branch::Pay, i)
            .unwrap();
        Output::from_derivation(&keyset, &d).unwrap()
    };
    let outputs = payees.iter().enumerate().map(|(i, p)| pay(i, p)).collect();
    let payer = owner(1);
    let refund = eph
        .derive(&payer.address(), Msat::sats(9), Branch::Refund, 0)
        .unwrap();
    let lock = TimedLock::new(
        terms(),
        vec![Output::from_derivation(&keyset, &refund).unwrap()],
        Msat::ZERO,
    )
    .unwrap();
    let input = eph
        .derive(&payer.address(), Msat::sats(9), Branch::Pay, 40)
        .unwrap();
    Proposal::new(
        &keyset,
        vec![input.message().clone()],
        eph.public(),
        outputs,
        Msat::ZERO,
        Some(lock),
    )
    .unwrap()
}

fn pay_outputs(of: &OwnerKeys, lock: &Proposal) -> Vec<Received> {
    of.scan_key()
        .receive(keys().keyset(), lock)
        .unwrap()
        .into_iter()
        .filter(|r| r.branch == Branch::Pay)
        .collect()
}

fn release_of(of: &OwnerKeys, lock: &Proposal) -> Release {
    Release::sign(
        keys().keyset(),
        lock,
        of.spend_secret(),
        &pay_outputs(of, lock),
    )
    .unwrap()
}

fn verify(release: &Release, lock: &Proposal) -> Result<(), Error> {
    release.verify(keys().keyset(), lock)
}

/// `release` with `edit` applied to its bytes, decoded again.
fn edited(release: &Release, edit: impl FnOnce(&mut Vec<u8>)) -> Result<Release, Error> {
    let mut bytes = release.to_bytes();
    edit(&mut bytes);
    Release::from_bytes(&bytes)
}

#[test]
fn owners_release_the_pay_outputs_of_a_lock_and_together_cover_them() {
    let (a, b) = (owner(2), owner(3));
    let lock = lock_of(&[&a, &b, &a], 43);
    let (ra, rb) = (release_of(&a, &lock), release_of(&b, &lock));
    assert_eq!(ra.positions().collect::<Vec<_>>(), [0, 2]);
    assert_eq!(rb.positions().collect::<Vec<_>>(), [1]);
    assert_eq!(ra.lock_id(), &lock.id());
    assert!(verify(&ra, &lock).is_ok() && verify(&rb, &lock).is_ok());
    let keyset = keys().keyset().clone();
    assert!(covers_pay(&keyset, &lock, &[ra.clone(), rb.clone()]).is_ok());
    assert!(covers_pay(&keyset, &lock, &[rb, ra]).is_ok());
}

#[test]
fn a_release_is_refused_for_any_other_lock_keyset_or_key() {
    let (a, b) = (owner(2), owner(3));
    let lock = lock_of(&[&a, &b], 43);
    let ra = release_of(&a, &lock);
    let elsewhere = lock_of(&[&a, &b], 44);
    assert!(verify(&ra, &elsewhere).is_err());
    assert!(ra.verify(IssuerKeys::random().keyset(), &lock).is_err());
    // Signed under a spend root that is not hers.
    let forged = Release::sign(
        keys().keyset(),
        &lock,
        b.spend_secret(),
        &pay_outputs(&a, &lock),
    )
    .unwrap();
    assert!(verify(&forged, &lock).is_err());
    // A proposal that is no lock is nothing to release.
    let keyset = keys().keyset().clone();
    let plain = Proposal::new(
        &keyset,
        lock.inputs().to_vec(),
        lock.ephemeral(),
        lock.outputs().to_vec(),
        Msat::ZERO,
        None,
    )
    .unwrap();
    assert!(Release::sign(&keyset, &plain, a.spend_secret(), &pay_outputs(&a, &lock)).is_err());
}

#[test]
fn a_release_names_only_outputs_the_lock_pays_to_the_notes_it_gives() {
    let (a, b) = (owner(2), owner(3));
    let lock = lock_of(&[&a, &b], 43);
    let keyset = keys().keyset().clone();
    let sign = |received: Vec<Received>| Release::sign(&keyset, &lock, a.spend_secret(), &received);
    let mine = pay_outputs(&a, &lock);
    assert!(sign(mine.clone()).is_ok());
    assert!(sign(vec![]).is_err());
    // Not at the position she holds, nor of the Pay branch.
    let mut moved = mine.clone();
    moved[0].position = 1;
    assert!(sign(moved).is_err());
    let mut beyond = mine.clone();
    beyond[0].position = 7;
    assert!(sign(beyond).is_err());
    let mut refund = mine.clone();
    refund[0].branch = Branch::Refund;
    assert!(sign(refund).is_err());
    // Not the amount the output commits to.
    let eph = Ephemeral::from_scalar(Scalar::from(43u64)).unwrap();
    let wrong = eph
        .derive(&a.address(), Msat::sats(99), Branch::Pay, 0)
        .unwrap();
    let mut other = mine;
    other[0].derivation = wrong;
    assert!(sign(other).is_err());
}

#[test]
fn an_opening_proof_of_another_identity_position_or_lock_is_refused() {
    let a = owner(2);
    let lock = lock_of(&[&a, &a], 43);
    let both = release_of(&a, &lock);
    assert!(verify(&both, &lock).is_ok());
    assert_eq!(both.positions().collect::<Vec<_>>(), [0, 1]);

    // Each identity with the other's proof.
    let swapped = edited(&both, |bytes| {
        let (first, second) = (HEAD + PROOF_AT, HEAD + ENTRY + PROOF_AT);
        for i in 0..96 {
            bytes.swap(first + i, second + i);
        }
    })
    .unwrap();
    assert_eq!(verify(&swapped, &lock), Err(Error::BadDleq));

    // One output, named at the position of the other: the signature is of
    // the body, which names no position, and only the proof refuses it.
    let one = release_of(&owner(3), &lock_of(&[&owner(3), &a], 43));
    let other_lock = lock_of(&[&owner(3), &a], 43);
    assert!(verify(&one, &other_lock).is_ok());
    let moved = edited(&one, |bytes| bytes[HEAD + POSITION_AT + 3] = 1).unwrap();
    assert_eq!(verify(&moved, &other_lock), Err(Error::BadDleq));
    let beyond = edited(&one, |bytes| bytes[HEAD + POSITION_AT + 3] = 9).unwrap();
    assert!(verify(&beyond, &other_lock).is_err());

    // Another lock's id: the body changes, so the signature does not hold,
    // and the lock it names is not the one shown.
    let relocked = edited(&both, |bytes| bytes[LOCK_AT] ^= 1).unwrap();
    assert!(verify(&relocked, &lock).is_err());

    // Another identity: not the owner key that signed.
    let theirs = release_of(&a, &other_lock);
    let identity = theirs.to_bytes()[HEAD..HEAD + 64].to_vec();
    let renamed = edited(&one, |bytes| {
        bytes[HEAD..HEAD + 64].copy_from_slice(&identity)
    })
    .unwrap();
    assert!(verify(&renamed, &other_lock).is_err());

    // A signature that is not hers.
    let forged = edited(&both, |bytes| bytes[HEAD + SIGNATURE_AT + 40] ^= 1).unwrap();
    assert!(verify(&forged, &lock).is_err());
}

#[test]
fn covers_pay_refuses_a_missing_or_a_doubled_position() {
    let (a, b, c) = (owner(2), owner(3), owner(4));
    let lock = lock_of(&[&a, &b, &c], 43);
    let keyset = keys().keyset().clone();
    let (ra, rb, rc) = (
        release_of(&a, &lock),
        release_of(&b, &lock),
        release_of(&c, &lock),
    );
    assert!(covers_pay(&keyset, &lock, &[ra.clone(), rb.clone(), rc.clone()]).is_ok());
    assert!(covers_pay(&keyset, &lock, &[]).is_err());
    assert!(covers_pay(&keyset, &lock, &[ra.clone(), rb.clone()]).is_err());
    assert!(covers_pay(&keyset, &lock, &[ra.clone(), ra.clone(), rb, rc]).is_err());
    // A release of another lock covers nothing of this one.
    let elsewhere = lock_of(&[&a, &owner(3), &owner(4)], 44);
    assert!(covers_pay(&keyset, &lock, &[release_of(&a, &elsewhere)]).is_err());
}

#[test]
fn a_releases_body_is_no_proposal_and_each_identity_reads_back() {
    let (a, b) = (owner(2), owner(3));
    let lock = lock_of(&[&a, &b, &a], 43);
    let release = release_of(&a, &lock);
    let body = release.body();
    let identities: Vec<Message> = release.identities().cloned().collect();
    assert_eq!(identities.len(), 2);

    let mut expected = b"LICASH-SP\x03".to_vec();
    expected.extend(keys().keyset().id());
    expected.extend([0u8; 33]);
    expected.extend(2u32.to_be_bytes());
    for identity in &identities {
        expected.extend(identity.to_bytes());
    }
    expected.extend(lock.id().as_bytes());
    assert_eq!(body, expected);
    assert_eq!(release.id(), body_id(&body));

    assert!(Proposal::from_commitment_bytes(&body).is_err());
    for (i, identity) in identities.iter().enumerate() {
        let read = body_input(
            keys().keyset().id(),
            &body,
            i as u32,
            licash::recovery::max_body_bytes(19),
        )
        .unwrap();
        assert_eq!(&read, identity);
    }
    assert!(body_input(
        keys().keyset().id(),
        &body,
        2,
        licash::recovery::max_body_bytes(19)
    )
    .is_err());
    assert!(body_input(&[0; 32], &body, 0, licash::recovery::max_body_bytes(19)).is_err());
}

#[test]
fn a_release_round_trips_in_bytes_and_decodes_strictly() {
    let (a, b) = (owner(2), owner(3));
    let lock = lock_of(&[&a, &b, &a], 43);
    let release = release_of(&a, &lock);
    let bytes = release.to_bytes();
    assert_eq!(bytes.len(), HEAD + 2 * ENTRY);
    let decoded = Release::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, release);
    assert_eq!(decoded.to_bytes(), bytes);
    assert!(verify(&decoded, &lock).is_ok());

    for n in 0..bytes.len() {
        assert!(Release::from_bytes(&bytes[..n]).is_err(), "{n}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Release::from_bytes(&trailing).is_err());
    let mut tagged = bytes.clone();
    tagged[WIRE_TAG_BYTES - 1] = 2;
    assert!(Release::from_bytes(&tagged).is_err());

    // No outputs, or positions out of order or repeated.
    let none = edited(&release, |b| {
        b[HEAD - 4..HEAD].copy_from_slice(&0u32.to_be_bytes());
        b.truncate(HEAD);
    });
    assert!(none.is_err());
    let reversed = edited(&release, |b| {
        let (first, second) = (HEAD..HEAD + ENTRY, HEAD + ENTRY..HEAD + 2 * ENTRY);
        let swap = b[first.clone()].to_vec();
        b.copy_within(second, first.start);
        b[HEAD + ENTRY..].copy_from_slice(&swap);
    });
    assert!(reversed.is_err());
    let repeated = edited(&release, |b| {
        b.copy_within(HEAD..HEAD + ENTRY, HEAD + ENTRY)
    });
    assert!(repeated.is_err());

    // A response of the proof that is no scalar.
    let unreduced = edited(&release, |b| {
        b[HEAD + PROOF_AT..HEAD + PROOF_AT + 32].fill(0xff)
    });
    assert!(unreduced.is_err());
}

#[test]
fn a_release_names_at_most_max_inputs_outputs() {
    let a = owner(2);
    let lock = lock_of(&[&a], 43);
    let bytes = release_of(&a, &lock).to_bytes();
    let entry = bytes[HEAD..].to_vec();
    let with = |n: usize| {
        let mut out = bytes[..HEAD - 4].to_vec();
        out.extend((n as u32).to_be_bytes());
        for _ in 0..n {
            out.extend(&entry);
        }
        out
    };
    // Repeated entries are refused as repeated; the count is refused first.
    let most = licash::spend::MAX_INPUTS;
    let error = Release::from_bytes(&with(most + 1))
        .unwrap_err()
        .to_string();
    assert!(error.contains("count of released outputs"), "{error}");
    let error = Release::from_bytes(&with(2)).unwrap_err().to_string();
    assert!(error.contains("positions not increasing"), "{error}");
    // A count beyond the bytes there are.
    let mut short = with(1);
    short[HEAD - 4..HEAD].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(Release::from_bytes(&short).is_err());
}
