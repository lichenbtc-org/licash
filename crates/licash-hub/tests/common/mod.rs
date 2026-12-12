//! Fixtures shared by the hub's tests: its files, value notes issued as the
//! hub issues them, and spends with their witnesses.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use licash::{
    address::{Address, Ephemeral, OwnerKeys},
    amount::Msat,
    authorization::{Authorization, Grant, SignedProposal},
    claim::Branch,
    crypto::tagged_hash,
    note::{Derivation, IssuerKeys, Keyset, Note},
    spend::{Output, Proposal, SpendWitness},
};
use licash_hub::{Error, Hub, Notice, Policy, Refusal};

pub struct Files {
    pub _dir: tempfile::TempDir,
    pub seed: PathBuf,
    pub db: PathBuf,
}

pub fn files() -> Files {
    let dir = tempfile::tempdir().unwrap();
    let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
    Hub::init(&seed, &db).unwrap();
    Files {
        _dir: dir,
        seed,
        db,
    }
}

pub fn open(files: &Files, policy: Policy) -> Hub {
    Hub::open(&files.seed, &files.db, policy).unwrap()
}

/// The hub's issuer keys, from its seed file: what it issued earlier.
pub fn issuer(files: &Files) -> IssuerKeys {
    let mut seed = [0; 32];
    hex::decode_to_slice(
        std::fs::read_to_string(&files.seed).unwrap().trim(),
        &mut seed,
    )
    .unwrap();
    IssuerKeys::from_seed(&seed, 0)
}

pub fn owner(seed: u8) -> OwnerKeys {
    OwnerKeys::from_seed(&[seed; 32]).unwrap()
}

/// A note held, with what its owner needs to spend it.
#[derive(Clone)]
pub struct Coin {
    pub note: Note,
    pub derivation: Derivation,
    pub owner: OwnerKeys,
}

/// A note of `amount` to `to`, as issued before the hub's ledger began.
pub fn mint(keys: &IssuerKeys, to: &OwnerKeys, amount: Msat) -> Coin {
    let d = Ephemeral::random()
        .derive(&to.address(), amount, Branch::Pay, 0)
        .unwrap();
    let c = d.commitment(keys.keyset());
    let ctx = tagged_hash("test/mint", &[&c.0]);
    let issued = keys.value().issue(&ctx, 0, &c).unwrap();
    let note = Note::new(keys.keyset(), d.opening(), ctx, 0, issued).unwrap();
    Coin {
        note,
        derivation: d,
        owner: to.clone(),
    }
}

pub fn sats(n: u64) -> Msat {
    Msat::sats(n)
}

/// A spend of `inputs` to `outputs`, with the derivations of its outputs.
pub struct Spend {
    pub inputs: Vec<Coin>,
    pub proposal: Proposal,
    pub outputs: Vec<Derivation>,
    pub keyset: Keyset,
}

impl Spend {
    /// The outputs make up the inputs less `fee`: the caller's to balance.
    pub fn new(keyset: &Keyset, inputs: &[Coin], outputs: &[(Address, Msat)], fee: Msat) -> Self {
        let e = Ephemeral::random();
        let outputs: Vec<Derivation> = outputs
            .iter()
            .enumerate()
            .map(|(i, (to, amount))| e.derive(to, *amount, Branch::Pay, i).unwrap())
            .collect();
        let proposal = Proposal::new(
            keyset,
            inputs.iter().map(|c| c.note.message().clone()).collect(),
            e.public(),
            outputs
                .iter()
                .map(|d| Output::from_derivation(keyset, d).unwrap())
                .collect(),
            fee,
            None,
        )
        .unwrap();
        Self {
            inputs: inputs.to_vec(),
            proposal,
            outputs,
            keyset: keyset.clone(),
        }
    }

    pub fn witness(&self) -> SpendWitness {
        let notes: Vec<_> = self
            .inputs
            .iter()
            .map(|c| c.note.to_value().unwrap())
            .collect();
        let openings: Vec<_> = self.outputs.iter().map(|d| d.opening().clone()).collect();
        SpendWitness::prove(&self.keyset, &self.proposal, &notes, &openings).unwrap()
    }

    pub fn offer(&self, hub: &Hub) -> Result<Grant, Error> {
        hub.offer(&self.proposal, &self.witness())
    }

    /// [`Spend::offer`], signed by each input's hold key: its owner's offer.
    pub fn offer_held(&self, hub: &Hub) -> Result<Grant, Error> {
        let holds: Vec<_> = self
            .inputs
            .iter()
            .map(|c| {
                let key = c.derivation.hold_key(c.owner.hold_root()).unwrap();
                licash::offer::sign(&self.proposal.id(), c.note.message(), &key).unwrap()
            })
            .collect();
        hub.offer_held(&self.proposal, &self.witness(), Some(&holds))
    }

    pub fn sign(&self, authorization: Authorization) -> SignedProposal {
        let secrets: Vec<_> = (self.inputs.iter())
            .map(|c| {
                (c.derivation.ownership())
                    .owner_secret(c.owner.spend_secret())
                    .unwrap()
            })
            .collect();
        SignedProposal::sign(&self.keyset, self.proposal.clone(), authorization, &secrets).unwrap()
    }

    /// Offer, sign and release: the notes of the outputs.
    pub fn complete(&self, hub: &Hub) -> Vec<Note> {
        let grant = self.offer(hub).unwrap();
        let signed = self.sign(Authorization::Granted(Box::new(grant)));
        let unlock = hub.release(&signed, &self.witness()).unwrap();
        (0..self.outputs.len())
            .map(|i| {
                signed
                    .open_granted_output(&self.keyset, i, &self.outputs[i], &unlock)
                    .unwrap()
            })
            .collect()
    }

    pub fn coin(&self, notes: &[Note], index: usize, owner: &OwnerKeys) -> Coin {
        Coin {
            note: notes[index].clone(),
            derivation: self.outputs[index].clone(),
            owner: owner.clone(),
        }
    }
}

pub fn refused<T>(result: Result<T, Error>) -> Refusal {
    match result {
        Err(Error::Refused(refusal)) => refusal,
        Err(e) => panic!("expected a refusal, got {e}"),
        Ok(_) => panic!("expected a refusal"),
    }
}

#[track_caller]
pub fn setup_error<T>(result: Result<T, Error>) -> String {
    match result {
        Err(Error::Setup(why)) => why,
        Err(e) => panic!("expected a setup error, got {e}"),
        Ok(_) => panic!("expected a setup error"),
    }
}

pub fn notices(hub: &Hub) -> Vec<Notice> {
    hub.events(0, 100)
        .unwrap()
        .into_iter()
        .map(|e| e.notice().unwrap())
        .collect()
}

pub fn sql(db: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(db).unwrap()
}

/// A claim of `coins` in the contract of Base digest `base`: each an item,
/// as its holder opens it.
pub fn claim_in(base: [u8; 32], keyset: &Keyset, coins: &[&Coin]) -> licash::claim::UnsignedClaim {
    use licash::claim::{Context, Item, Parts, UnsignedClaim};
    let items: Vec<_> = coins
        .iter()
        .map(|c| Item::Settled {
            message: c.note.message().clone(),
            amount: c.derivation.amount(),
            blinding: c.derivation.blinding(),
        })
        .collect();
    let mut authorizations: Vec<_> = items.iter().map(|i| i.message().clone()).collect();
    authorizations.sort();
    let context = Context {
        base,
        deposit: [8; 36],
        cap: 1_000,
    };
    let parts = Parts {
        items,
        sources: vec![],
        activations: vec![],
        authorizations,
    };
    UnsignedClaim::new(context, keyset, 1, parts, 128).unwrap()
}

/// The claim of `coins` as published, each signed by its hold key.
pub fn filed(base: [u8; 32], keyset: &Keyset, coins: &[&Coin]) -> licash::recovery::Publication {
    let holds: Vec<_> = coins
        .iter()
        .map(|c| {
            (
                c.note.message().clone(),
                c.derivation.hold_key(c.owner.hold_root()).unwrap(),
            )
        })
        .collect();
    licash::recovery::Publication::sign(claim_in(base, keyset, coins), &holds, 128).unwrap()
}

/// A lock of her own notes `coins` that the hub never served, as a claim
/// shows it: signed by their owners, paying Bob and refunding each owner.
pub fn shown_lock(keyset: &Keyset, coins: &[Coin]) -> licash::recovery::Evidence {
    use licash::spend::{ChainProfile, TimedLock, TimedTerms};
    let terms = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [31; 32],
        1_000,
        3,
        [41; 32],
    )
    .unwrap();
    let e = Ephemeral::random();
    let bob = owner(2).address();
    let outputs = |branch| -> Vec<Output> {
        (0..)
            .zip(coins)
            .map(|(i, c)| {
                let to = match branch {
                    Branch::Pay => bob,
                    Branch::Refund => c.owner.address(),
                };
                let d = e.derive(&to, c.note.amount(), branch, i).unwrap();
                Output::from_derivation(keyset, &d).unwrap()
            })
            .collect()
    };
    let lock = TimedLock::new(terms, outputs(Branch::Refund), Msat::ZERO).unwrap();
    let proposal = Proposal::new(
        keyset,
        coins.iter().map(|c| c.note.message().clone()).collect(),
        e.public(),
        outputs(Branch::Pay),
        Msat::ZERO,
        Some(lock),
    )
    .unwrap();
    let secrets: Vec<_> = coins
        .iter()
        .map(|c| {
            c.derivation
                .ownership()
                .owner_secret(c.owner.spend_secret())
                .unwrap()
        })
        .collect();
    licash::recovery::Evidence::Spend {
        signed: SignedProposal::sign(keyset, proposal, Authorization::Plain, &secrets).unwrap(),
        unlock: None,
    }
}

pub fn rows(db: &Path, table: &str) -> i64 {
    sql(db)
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// The ledger's write count: what each commit raises.
pub fn commits(db: &Path) -> i64 {
    sql(db)
        .query_row("SELECT seq FROM meta", [], |r| r.get(0))
        .unwrap()
}

pub fn unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// An inquiry of `coin` signed by its hold key.
pub fn ask(
    keyset: &Keyset,
    at: u64,
    coin: &Coin,
) -> (licash::note::Message, licash::crypto::Signature) {
    let key = coin.derivation.hold_key(coin.owner.hold_root()).unwrap();
    let sig = licash::inquiry::sign(keyset.id(), at, coin.note.message(), &key).unwrap();
    (coin.note.message().clone(), sig)
}

/// The identity of `coin`'s note.
pub fn id(coin: &Coin) -> licash::note::Message {
    coin.note.message().clone()
}
