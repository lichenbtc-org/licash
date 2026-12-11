//! The early release of a timed lock: every owner of the lock's Pay outputs
//! gives hers up, so that the hub may refund the payer before the lock
//! expires.
//!
//! A release is read by the statement as it reads an owner-signed spend
//! ([`Evidence::Signed`] with no grant): its body begins as a proposal's does
//! (tag, keyset, 33 zero bytes where the ephemeral key is, the identities of
//! the notes it names as inputs), and each owner signs its id under her
//! output's owner key `P`, so the statement voids the items of those
//! identities, whatever they are. After the inputs the body holds only the
//! lock's id: shorter than any proposal's outputs, fee and lock flag, so it
//! never decodes as a proposal ([`Proposal::from_commitment_bytes`]), and an
//! identity signed here is given up to nothing but this lock's release.
//!
//! What the hub checks beyond the statement's reading is the release's own:
//! each identity is the owner of a Pay output of the lock, shown by a proof
//! that the output's commitment opens under the note's `m = H(P, Q)`. The
//! proof hides the amount. The hub knows the discrete logs of its keyset's
//! `Xv` and `Xm`, so the proof binds an identity to an output only against
//! parties without them; the hub is the verifier, and the statement checks
//! the openings of the items it reads itself.

use k256::Scalar;

use crate::{
    address::Received,
    authorization::plain_digest,
    claim::Branch,
    codec::Reader,
    crypto::{self, random_scalar, scalar_from_hash, tagged_hash, Point, ScalarBytes, Signature},
    ec::{msm, Pt},
    note::{Keyset, Message, MESSAGE_BYTES},
    recovery::Evidence,
    spend::{body_id, Proposal, ProposalId, MAX_INPUTS},
    value::{self, note_m, Opening},
    Error,
};

/// The tag a proposal's commitment bytes begin with: a release's body reads
/// as one as far as its inputs ([`crate::spend::body_input`]).
const BODY_TAG: &[u8] = b"LICASH-SP\x03";
/// A body's 33 bytes of ephemeral key: zero, which no proposal's is.
const NO_EPHEMERAL: [u8; 33] = [0; 33];
/// A release's wire tag, which carries its version.
const WIRE_TAG: &[u8] = b"LICASH-RELEASE\x01";
/// An opening proof's bytes: `e`, `s_v`, `s_s`.
pub const OPENING_PROOF_BYTES: usize = 3 * 32;
/// What a release carries of one output: its identity, its position, her
/// signature and its opening proof.
const ENTRY_BYTES: usize = MESSAGE_BYTES + 4 + 64 + OPENING_PROOF_BYTES;

fn bad(reason: &str) -> Error {
    Error::Protocol(format!("release: {reason}"))
}

/// `PK{(v, s): C − m·Xm = v·Xv + s·G}` of a note's commitment `C`: its owner
/// knows the opening of `C` under `m`, and nothing of `v` is revealed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpeningProof {
    e: ScalarBytes,
    s_v: ScalarBytes,
    s_s: ScalarBytes,
}

/// The one thing a proof is of: output `position` of the lock `lock`, of
/// the note `identity`, under `keyset`.
struct Statement<'a> {
    keyset: &'a value::Keyset,
    lock: &'a ProposalId,
    position: u32,
    identity: &'a Message,
    commitment: &'a Point,
}

impl Statement<'_> {
    fn challenge(&self, commit: &Pt) -> Scalar {
        scalar_from_hash(&tagged_hash(
            "licash/value/release",
            &[
                &self.keyset.id(),
                self.lock.as_bytes(),
                &self.position.to_le_bytes(),
                &self.identity.to_bytes(),
                &self.commitment.0,
                &commit.to_point().0,
            ],
        ))
    }

    fn prove(&self, opening: &Opening) -> Result<OpeningProof, Error> {
        let (a, b) = (random_scalar(), random_scalar());
        let commit = msm(&[
            (Pt::from_point(&self.keyset.xv())?, a),
            (Pt::generator(), b),
        ]);
        let e = self.challenge(&commit);
        Ok(OpeningProof {
            e: ScalarBytes::from_scalar(&e),
            s_v: ScalarBytes::from_scalar(&(a + e * Scalar::from(opening.v))),
            s_s: ScalarBytes::from_scalar(&(b + e * opening.s)),
        })
    }

    fn verify(&self, proof: &OpeningProof) -> Result<(), Error> {
        let (e, s_v, s_s) = (
            proof.e.to_scalar()?,
            proof.s_v.to_scalar()?,
            proof.s_s.to_scalar()?,
        );
        let m = note_m(self.identity.owner(), self.identity.hold());
        let y = msm(&[
            (Pt::from_point(self.commitment)?, Scalar::ONE),
            (Pt::from_point(&self.keyset.xm())?, -m),
        ]);
        let commit = msm(&[
            (Pt::from_point(&self.keyset.xv())?, s_v),
            (Pt::generator(), s_s),
            (y, -e),
        ]);
        if self.challenge(&commit) == e {
            Ok(())
        } else {
            Err(Error::BadDleq)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    identity: Message,
    position: u32,
    signature: Signature,
    proof: OpeningProof,
}

/// One owner's early release of some of a lock's Pay outputs: her notes'
/// identities, each signed under its owner key over the release's body, and
/// each shown to be an output of the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    keyset: [u8; 32],
    lock: ProposalId,
    entries: Vec<Entry>,
}

fn body(keyset: &[u8; 32], identities: &[&Message], lock: &ProposalId) -> Vec<u8> {
    let mut body = BODY_TAG.to_vec();
    body.extend(keyset);
    body.extend(NO_EPHEMERAL);
    body.extend((identities.len() as u32).to_be_bytes());
    for identity in identities {
        body.extend(identity.to_bytes());
    }
    body.extend(lock.as_bytes());
    body
}

impl Release {
    /// The release of the Pay outputs `received` (as
    /// [`crate::address::ScanKey::receive`] finds them) of `lock`, signed
    /// under the one-time owner keys of the spend root whose secret is
    /// `spend`. Each must be an output of the lock, of the commitment its
    /// derivation gives under `keyset`, and at most [`MAX_INPUTS`] are
    /// released at once.
    pub fn sign(
        keyset: &Keyset,
        lock: &Proposal,
        spend: &Scalar,
        received: &[Received],
    ) -> Result<Self, Error> {
        if lock.lock().is_none() || lock.keyset_id() != keyset.id() {
            return Err(bad("not a lock of this keyset"));
        }
        let mut owned: Vec<&Received> = received.iter().collect();
        owned.sort_by_key(|r| r.position);
        let lock_id = lock.id();
        let identities: Vec<&Message> = owned.iter().map(|r| r.derivation.message()).collect();
        let body = body(keyset.id(), &identities, &lock_id);
        let digest = plain_digest(&body_id(&body));
        let mut entries = Vec::with_capacity(owned.len());
        for r in owned {
            let output = (r.branch == Branch::Pay)
                .then(|| lock.outputs().get(r.position as usize))
                .flatten()
                .ok_or_else(|| bad("not a Pay output of the lock"))?;
            let commitment = r.derivation.commitment(keyset);
            if commitment != output.commitment() {
                return Err(bad("not the lock's output at its position"));
            }
            let secret = r.derivation.ownership().owner_secret(spend)?;
            let identity = r.derivation.message();
            let statement = Statement {
                keyset: keyset.value(),
                lock: &lock_id,
                position: r.position,
                identity,
                commitment: &commitment,
            };
            entries.push(Entry {
                identity: identity.clone(),
                position: r.position,
                signature: crypto::schnorr_sign(&secret, &digest)?,
                proof: statement.prove(r.derivation.opening())?,
            });
        }
        let release = Self {
            keyset: *keyset.id(),
            lock: lock_id,
            entries,
        };
        release.check_shape()?;
        Ok(release)
    }

    /// The id of the lock released.
    pub fn lock_id(&self) -> &ProposalId {
        &self.lock
    }

    /// The positions of the Pay outputs it releases, increasing.
    pub fn positions(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries.iter().map(|e| e.position)
    }

    /// The identities of the notes it releases, in body order.
    pub fn identities(&self) -> impl Iterator<Item = &Message> {
        self.entries.iter().map(|e| &e.identity)
    }

    /// What the owners signed: `tag ‖ keyset ‖ 33 zero bytes ‖ n ‖
    /// identities ‖ lock id`.
    pub fn body(&self) -> Vec<u8> {
        let identities: Vec<&Message> = self.identities().collect();
        body(&self.keyset, &identities, &self.lock)
    }

    /// The id of the body, which each signature is over
    /// ([`plain_digest`]).
    pub fn id(&self) -> ProposalId {
        body_id(&self.body())
    }

    /// The evidence the statement reads: an owner-signed spend of the
    /// identities released, each signature at its input's index.
    pub fn to_evidence(&self) -> Evidence {
        Evidence::Signed {
            body: self.body(),
            signers: self
                .entries
                .iter()
                .enumerate()
                .map(|(i, e)| (i as u32, e.signature))
                .collect(),
            grant: None,
        }
    }

    fn check_shape(&self) -> Result<(), Error> {
        if self.entries.is_empty() || self.entries.len() > MAX_INPUTS {
            return Err(bad("count of released outputs"));
        }
        if self
            .entries
            .windows(2)
            .any(|w| w[0].position >= w[1].position)
        {
            return Err(bad("positions not increasing"));
        }
        let mut seen = std::collections::BTreeSet::new();
        if !self.identities().all(|i| seen.insert(i.to_bytes())) {
            return Err(bad("duplicate identity"));
        }
        Ok(())
    }

    /// It releases outputs of `lock`, a timed lock of `keyset`: its shape,
    /// each signature over its body by the owner key of its identity, and
    /// each identity's proof of opening the lock's Pay output at its
    /// position.
    pub fn verify(&self, keyset: &Keyset, lock: &Proposal) -> Result<(), Error> {
        self.check_shape()?;
        if lock.lock().is_none() || lock.keyset_id() != keyset.id() || self.keyset != *keyset.id() {
            return Err(bad("not a release of a lock of this keyset"));
        }
        if lock.id() != self.lock {
            return Err(bad("another lock"));
        }
        let digest = plain_digest(&self.id());
        for entry in &self.entries {
            let output = lock
                .outputs()
                .get(entry.position as usize)
                .ok_or_else(|| bad("position beyond the lock's Pay outputs"))?;
            crypto::schnorr_verify(entry.identity.owner(), &digest, &entry.signature)?;
            Statement {
                keyset: keyset.value(),
                lock: &self.lock,
                position: entry.position,
                identity: &entry.identity,
                commitment: &output.commitment(),
            }
            .verify(&entry.proof)?;
        }
        Ok(())
    }

    /// `tag ‖ keyset ‖ lock id ‖ n ‖` per output `identity ‖ position ‖
    /// signature ‖ e ‖ s_v ‖ s_s`, positions increasing.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = WIRE_TAG.to_vec();
        bytes.extend(self.keyset);
        bytes.extend(self.lock.as_bytes());
        bytes.extend((self.entries.len() as u32).to_be_bytes());
        for e in &self.entries {
            bytes.extend(e.identity.to_bytes());
            bytes.extend(e.position.to_be_bytes());
            bytes.extend(e.signature.0);
            bytes.extend(e.proof.e.0);
            bytes.extend(e.proof.s_v.0);
            bytes.extend(e.proof.s_s.0);
        }
        bytes
    }

    /// Exactly what [`Release::to_bytes`] writes: structure only, as
    /// [`Release::verify`] is the check of what it says.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let mut r = Reader::new(bytes, "release", WIRE_TAG)?;
        let keyset = r.array()?;
        let lock = ProposalId::from_bytes(r.array()?);
        let n = r.count(ENTRY_BYTES)?;
        let mut entries = Vec::with_capacity(n.min(MAX_INPUTS));
        for _ in 0..n.min(MAX_INPUTS + 1) {
            let identity = Message::from_bytes(r.take(MESSAGE_BYTES)?)?;
            let position = r.u32()?;
            let signature = Signature(r.array()?);
            let proof = OpeningProof {
                e: ScalarBytes(r.array()?),
                s_v: ScalarBytes(r.array()?),
                s_s: ScalarBytes(r.array()?),
            };
            for s in [&proof.e, &proof.s_v, &proof.s_s] {
                s.to_scalar()?;
            }
            entries.push(Entry {
                identity,
                position,
                signature,
                proof,
            });
        }
        if n > MAX_INPUTS {
            return Err(bad("count of released outputs"));
        }
        r.finish()?;
        let release = Self {
            keyset,
            lock,
            entries,
        };
        release.check_shape()?;
        Ok(release)
    }
}

/// `releases` together give up every Pay output of `lock` and each once:
/// each verifies ([`Release::verify`]), and the positions they release are
/// exactly the positions of the lock's Pay outputs. What lets the hub refund
/// the payer before the lock expires.
pub fn covers_pay(keyset: &Keyset, lock: &Proposal, releases: &[Release]) -> Result<(), Error> {
    let mut released = vec![false; lock.outputs().len()];
    for release in releases {
        release.verify(keyset, lock)?;
        for position in release.positions() {
            let slot = &mut released[position as usize];
            if *slot {
                return Err(bad("a Pay output released twice"));
            }
            *slot = true;
        }
    }
    if released.iter().all(|r| *r) {
        Ok(())
    } else {
        Err(bad("a Pay output not released"))
    }
}
