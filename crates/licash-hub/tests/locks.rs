//! Timed locks: admission, settlement, refunds and the scan that decides
//! between them, on self-mined regtest blocks.

mod common;

use bitcoin::{
    absolute::LockTime,
    block::{Header, Version},
    hashes::Hash,
    pow::CompactTarget,
    transaction, Amount, Block, Network, OutPoint, ScriptBuf, Sequence, Transaction, TxIn,
    TxMerkleNode, TxOut, Witness,
};
use common::*;
use licash::{
    address::{self, Address, Ephemeral},
    amount::Msat,
    authorization::{Authorization, SignedProposal},
    chain::{activation_script, Checkpoint},
    claim::Branch,
    note::{Derivation, Keyset, Note},
    spend::{
        lock_hash, ChainProfile, FundedOutput, Output, Proposal, ProposalId, SpendWitness,
        TimedLock, TimedTerms,
    },
    value::{public_prove, Issued},
};
use licash_api::SpendFee;
use licash_hub::{
    own_lock_context, Error, Forwarded, Hub, Ledger, MovementKind, Notice, Policy, Refusal,
    Settled, Timing,
};

const SECRET: [u8; 32] = [7; 32];

fn policy() -> Policy {
    Policy {
        lock: SpendFee { base: sats(1) },
        refund: SpendFee {
            base: Msat::from_msat(500),
        },
        output_msat: Msat::from_msat(100),
        timing: Timing {
            window: 50,
            reaction: 2,
            min_depth: 1,
            max_headers: 1000,
            bury: 3,
            max_lag: 3600,
        },
        ..Policy::default()
    }
}

/// The regtest chain the hub scans, genesis first.
struct Chain {
    blocks: Vec<Block>,
    /// Makes each block's coinbase unique, across forks too.
    mined: u32,
}

impl Chain {
    fn new() -> Self {
        Self {
            blocks: vec![bitcoin::constants::genesis_block(Network::Regtest)],
            mined: 0,
        }
    }

    fn height(&self) -> u32 {
        self.blocks.len() as u32 - 1
    }

    fn block(&mut self, activation: Option<[u8; 32]>) -> Block {
        self.mined += 1;
        let previous = self.blocks.last().unwrap().header;
        let mut output = vec![TxOut {
            value: Amount::from_sat(50),
            script_pubkey: ScriptBuf::new_op_return(self.mined.to_be_bytes()),
        }];
        if let Some(secret) = activation {
            output.push(TxOut {
                value: Amount::ZERO,
                script_pubkey: ScriptBuf::from_bytes(activation_script(&secret)),
            });
        }
        let coinbase = Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::null(),
                script_sig: ScriptBuf::from_bytes(vec![0x01, 0x01]),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output,
        };
        let mut block = Block {
            header: Header {
                version: Version::from_consensus(0x2000_0000),
                prev_blockhash: previous.block_hash(),
                merkle_root: TxMerkleNode::all_zeros(),
                time: previous.time + 600,
                bits: CompactTarget::from_consensus(0x207f_ffff),
                nonce: 0,
            },
            txdata: vec![coinbase],
        };
        block.header.merkle_root = block.compute_merkle_root().unwrap();
        while block.header.validate_pow(block.header.target()).is_err() {
            block.header.nonce += 1;
        }
        block
    }

    /// Mine `n` blocks and have the hub scan them.
    fn mine(&mut self, hub: &Hub, n: u32) {
        for _ in 0..n {
            let block = self.block(None);
            hub.observe(self.height() + 1, &block).unwrap();
            self.blocks.push(block);
        }
    }

    /// Mine a block that activates `secret`: its height.
    fn activate(&mut self, hub: &Hub, secret: [u8; 32]) -> u32 {
        let block = self.block(Some(secret));
        hub.observe(self.height() + 1, &block).unwrap();
        self.blocks.push(block);
        self.height()
    }

    /// Tell the hub the backend's tip is this chain's.
    fn sync(&self, hub: &Hub) {
        let tip = self.blocks.last().unwrap().block_hash().to_byte_array();
        assert!(hub.synced(self.height(), &tip).unwrap());
    }

    /// Drop the blocks from `height` on, for the hub too.
    fn reorg(&mut self, hub: &Hub, height: u32) {
        hub.rewind(height).unwrap();
        self.blocks.truncate(height as usize);
    }

    /// The checkpoint at `height`.
    fn checkpoint(&self, height: u32) -> Checkpoint {
        let headers = &self.blocks[..=height as usize];
        let times = headers
            .iter()
            .rev()
            .take(11)
            .rev()
            .map(|b| b.header.time)
            .collect();
        let bytes = bitcoin::consensus::serialize(&headers[height as usize].header);
        Checkpoint::new(
            ChainProfile::Core30DefaultRegtest,
            height,
            bytes.try_into().unwrap(),
            times,
            None,
        )
        .unwrap()
    }
}

/// A hub following a chain from genesis, scanned to height 10.
fn setup(policy: Policy) -> (Files, Hub, Chain) {
    let files = files();
    let hub = Hub::open(&files.seed, &files.db, policy).unwrap();
    let mut chain = Chain::new();
    hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
    chain.mine(&hub, 10);
    chain.sync(&hub);
    (files, hub, chain)
}

/// A payer's lock and the derivations of its two branches.
struct Locking {
    signed: SignedProposal,
    witness: SpendWitness,
    pay: Vec<Derivation>,
    refund: Vec<Derivation>,
    input: Coin,
}

impl Locking {
    fn id(&self) -> ProposalId {
        self.signed.proposal().id()
    }
}

/// A lock of one note of the payer's that makes up `pay` and `pay_fee`, and
/// `refund` and `refund_fee`.
fn locking(
    files: &Files,
    pay: &[(Address, Msat)],
    pay_fee: Msat,
    refund: &[(Address, Msat)],
    refund_fee: Msat,
    terms: impl Into<licash::spend::LockTerms>,
) -> Locking {
    let keys = issuer(files);
    let keyset = keys.keyset().clone();
    let payer = owner(1);
    let total = |outs: &[(Address, Msat)], fee: Msat| outs.iter().fold(fee, |t, (_, a)| t + *a);
    let value = total(pay, pay_fee);
    assert_eq!(value, total(refund, refund_fee), "both branches balance");
    let coin = mint(&keys, &payer, value);
    let e = Ephemeral::random();
    let derive = |outputs: &[(Address, Msat)], branch| -> Vec<Derivation> {
        (0..)
            .zip(outputs)
            .map(|(i, (to, amount))| e.derive(to, *amount, branch, i).unwrap())
            .collect()
    };
    let (pay, refund) = (derive(pay, Branch::Pay), derive(refund, Branch::Refund));
    let outputs = |ds: &[Derivation]| -> Vec<Output> {
        ds.iter()
            .map(|d| Output::from_derivation(&keyset, d).unwrap())
            .collect()
    };
    let lock = TimedLock::new(terms, outputs(&refund), refund_fee).unwrap();
    let proposal = Proposal::new(
        &keyset,
        vec![coin.note.message().clone()],
        e.public(),
        outputs(&pay),
        pay_fee,
        Some(lock),
    )
    .unwrap();
    let openings: Vec<_> = pay
        .iter()
        .chain(&refund)
        .map(|d| d.opening().clone())
        .collect();
    let witness = SpendWitness::prove(
        &keyset,
        &proposal,
        &[coin.note.to_value().unwrap()],
        &openings,
    )
    .unwrap();
    let secret = coin
        .derivation
        .ownership()
        .owner_secret(payer.spend_secret())
        .unwrap();
    let signed = SignedProposal::sign(&keyset, proposal, Authorization::Plain, &[secret]).unwrap();
    Locking {
        signed,
        witness,
        pay,
        refund,
        input: coin,
    }
}

/// What the policy's pay branch owes for `outputs` outputs, and its refund
/// branch.
fn due(outputs: usize) -> (Msat, Msat) {
    let fees = policy().fees();
    (fees.locking().due(outputs), fees.refunding().due(outputs))
}

/// Bob 2 and 1 if it pays; the payer the rest if it refunds, each branch
/// at the fee it owes.
fn standard(files: &Files, terms: TimedTerms) -> Locking {
    let (bob, payer) = (owner(2).address(), owner(1).address());
    let pay = [(bob, sats(2)), (bob, sats(1))];
    let (pay_fee, _) = due(2);
    let (_, refund_fee) = due(1);
    let value = sats(3) + pay_fee;
    locking(
        files,
        &pay,
        pay_fee,
        &[(payer, value - refund_fee)],
        refund_fee,
        terms,
    )
}

fn terms(hub: &Hub, expiry: u32, depth: u32) -> TimedTerms {
    let checkpoint = hub.checkpoint().unwrap().commitment();
    TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        checkpoint,
        expiry,
        depth,
        lock_hash(&SECRET),
    )
    .unwrap()
}

/// The notes of `ds` the hub issued for lock `id`, verified.
fn opened(
    keyset: &Keyset,
    id: &ProposalId,
    branch: Branch,
    issued: &[Issued],
    ds: &[Derivation],
) -> Vec<Note> {
    assert_eq!(issued.len(), ds.len());
    issued
        .iter()
        .zip(ds)
        .enumerate()
        .map(|(i, (issued, d))| {
            Note::new(
                keyset,
                d.opening(),
                *id.as_bytes(),
                address::index(branch, i).unwrap(),
                *issued,
            )
            .unwrap()
        })
        .collect()
}

fn kinds(hub: &Hub) -> Vec<String> {
    let events = hub.events(0, 100).unwrap();
    events.into_iter().map(|e| e.kind).collect()
}

#[test]
fn a_lock_is_certified_once_and_paid_on_its_preimage() {
    let (files, hub, chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let l = standard(&files, terms(&hub, chain.height() + 5, 1));
    let certificate = hub.lock(&l.signed, &l.witness).unwrap();
    certificate.verify(&keyset).unwrap();
    assert_eq!(certificate.metadata().source_id(), l.id());
    // Asked again, the same certificate; the input is spent.
    let again = hub.lock(&l.signed, &l.witness).unwrap();
    assert_eq!(again.to_bytes(), certificate.to_bytes());
    assert_eq!(
        hub.spent(&[l.input.note.message().clone()]).unwrap(),
        [true]
    );
    let lock = hub.locked(&l.id()).unwrap();
    assert_eq!((lock.settled, lock.preimage, lock.own), (None, None, false));
    assert!(lock.proposal == *l.signed.proposal());

    assert_eq!(refused(hub.settle(&l.id(), &[8; 32])), Refusal::Preimage);
    let paid = hub.settle(&l.id(), &SECRET).unwrap();
    let notes = opened(&keyset, &l.id(), Branch::Pay, &paid, &l.pay);
    assert_eq!(notes.iter().map(Note::amount).sum::<Msat>(), sats(3));
    // Settled again, the same issuances; never refunded.
    let replayed = hub.settle(&l.id(), &SECRET).unwrap();
    assert_eq!(
        replayed.iter().map(Issued::to_bytes).collect::<Vec<_>>(),
        paid.iter().map(Issued::to_bytes).collect::<Vec<_>>()
    );
    assert_eq!(refused(hub.refund(&l.id())), Refusal::Settled);
    let lock = hub.locked(&l.id()).unwrap();
    assert_eq!(
        (lock.settled, lock.preimage),
        (Some(Settled::Pay), Some(SECRET))
    );

    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.locks, stats.open_locks, stats.spent), (1, 0, 1));
    // Two outputs to Bob; the refund branch stays reserved. The pay
    // branch's flat fee is the income.
    assert_eq!((stats.issued, stats.income), (2, due(2).0));
    assert_eq!(kinds(&hub), ["started", "locked", "settled"]);
    // What a lock moves is hidden from the hub, as it pays others.
    let settled = hub.events(0, 10).unwrap()[2].notice();
    assert_eq!(
        settled,
        Some(Notice::Settled {
            proposal: hex::encode(l.id().as_bytes()),
            amount: None,
            fee: due(2).0,
            branch: Settled::Pay
        })
    );
}

#[test]
fn each_branch_owes_its_flat_fee_and_is_counted_when_issued() {
    let (files, hub, chain) = setup(policy());
    let (bob, payer) = (owner(2).address(), owner(1).address());
    let (pay_due, _) = due(1);
    let (_, refund_due) = due(1);
    let short = Msat::from_msat(1);
    let make = |pay_fee: Msat, refund_fee: Msat| {
        let value = sats(2) + pay_fee;
        locking(
            &files,
            &[(bob, sats(2))],
            pay_fee,
            &[(payer, value - refund_fee)],
            refund_fee,
            terms(&hub, chain.height() + 5, 1),
        )
    };
    // The pay branch short of what it owes.
    let l = make(pay_due - short, refund_due);
    assert_eq!(
        refused(hub.lock(&l.signed, &l.witness)),
        Refusal::Fee {
            due: pay_due,
            paid: pay_due - short
        }
    );
    // The refund branch short of what it owes.
    let l = make(pay_due, refund_due - short);
    assert_eq!(
        refused(hub.lock(&l.signed, &l.witness)),
        Refusal::Fee {
            due: refund_due,
            paid: refund_due - short
        }
    );
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.locks, stats.spent), (0, 0));
    // Both branches at their fees: only the branch settled counts.
    let l = make(pay_due, refund_due);
    hub.lock(&l.signed, &l.witness).unwrap();
    hub.settle(&l.id(), &SECRET).unwrap();
    assert_eq!(
        Ledger::open(&files.db).unwrap().stats().unwrap().income,
        pay_due
    );
}

/// A lock of `pay` outputs of 1 sat on its pay branch and one on its refund
/// branch, each at the fee it owes, less `short` on the pay branch's.
fn wide_locking(files: &Files, hub: &Hub, chain: &Chain, pay: usize, short: Msat) -> Locking {
    let (bob, payer) = (owner(2).address(), owner(1).address());
    let (pay_fee, _) = due(pay);
    let (_, refund_fee) = due(1);
    let value = sats(pay as u64) + pay_fee;
    locking(
        files,
        &vec![(bob, sats(1)); pay],
        pay_fee - short,
        &[(payer, value - refund_fee - short)],
        refund_fee,
        terms(hub, chain.height() + 5, 1),
    )
}

/// A lock whose branch has more than 16 outputs is refused while the
/// contracts allow no more, before its witness is read, and certified once
/// they do.
#[test]
fn a_lock_of_more_than_16_outputs_waits_for_the_contracts_and_is_refused_before_its_witness() {
    let (files, hub, chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let sixteen = wide_locking(&files, &hub, &chain, 16, Msat::ZERO);
    hub.lock(&sixteen.signed, &sixteen.witness).unwrap();

    let seventeen = wide_locking(&files, &hub, &chain, 17, Msat::ZERO);
    assert_eq!(
        refused(hub.lock(&seventeen.signed, &seventeen.witness)),
        Refusal::Outputs { most: 16 }
    );
    // Not read: a witness of another lock changes nothing.
    assert_eq!(
        refused(hub.lock(&seventeen.signed, &sixteen.witness)),
        Refusal::Outputs { most: 16 }
    );

    hub.limit_outputs_with(std::sync::Arc::new(|| 64));
    let certificate = hub.lock(&seventeen.signed, &seventeen.witness).unwrap();
    certificate.verify(&keyset).unwrap();
}

/// A fee short on a branch is refused whatever the witness: it is not
/// verified first.
#[test]
fn a_lock_short_of_its_fee_is_refused_before_its_witness_is_verified() {
    let (files, hub, chain) = setup(policy());
    let short = Msat::from_msat(1);
    let l = wide_locking(&files, &hub, &chain, 2, short);
    let other = wide_locking(&files, &hub, &chain, 3, Msat::ZERO);
    let (pay_due, _) = due(2);
    assert_eq!(
        refused(hub.lock(&l.signed, &other.witness)),
        Refusal::Fee {
            due: pay_due,
            paid: pay_due - short
        }
    );
    // At its fees, the witness of another lock is what is refused.
    let paying = wide_locking(&files, &hub, &chain, 2, Msat::ZERO);
    let invalid = hub.lock(&paying.signed, &other.witness);
    assert!(matches!(invalid, Err(Error::Invalid(_))), "{invalid:?}");
}

/// A transaction lock is not a hash lock: the hub refuses it whole and
/// retires nothing of it, until it serves them.
#[test]
fn a_transaction_lock_is_refused_and_retires_nothing() {
    let (files, hub, chain) = setup(policy());
    let (bob, payer) = (owner(2).address(), owner(1).address());
    let (pay_fee, _) = due(1);
    let (_, refund_fee) = due(1);
    let terms = licash::spend::TxTerms::new(
        ChainProfile::Core30DefaultRegtest,
        hub.checkpoint().unwrap().commitment(),
        chain.height(),
        chain.height() + 5,
        1,
        [43; 32],
    )
    .unwrap();
    let l = locking(
        &files,
        &[(bob, sats(2))],
        pay_fee,
        &[(payer, sats(2) + pay_fee - refund_fee)],
        refund_fee,
        terms,
    );
    assert_eq!(refused(hub.lock(&l.signed, &l.witness)), Refusal::TxLock);
    assert_eq!(
        hub.spent(&[l.input.note.message().clone()]).unwrap(),
        [false]
    );
    assert!(hub.locked(&l.id()).is_err());
}

#[test]
fn a_refund_waits_for_the_expiry_at_depth_and_excludes_payment() {
    let (files, hub, mut chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let l = standard(&files, terms(&hub, chain.height() + 5, 1));
    hub.lock(&l.signed, &l.witness).unwrap();
    assert_eq!(refused(hub.refund(&l.id())), Refusal::Unexpired);
    chain.mine(&hub, 5);
    assert_eq!(refused(hub.refund(&l.id())), Refusal::Unexpired);
    chain.mine(&hub, 1);
    let refunded = hub.refund(&l.id()).unwrap();
    let notes = opened(&keyset, &l.id(), Branch::Refund, &refunded, &l.refund);
    assert_eq!(notes[0].amount(), l.refund[0].amount());
    // The branch not paid: never both.
    assert_eq!(refused(hub.settle(&l.id(), &SECRET)), Refusal::Settled);
    assert_eq!(hub.locked(&l.id()).unwrap().settled, Some(Settled::Refund));
    // Only the refund branch's fee is counted.
    assert_eq!(
        Ledger::open(&files.db).unwrap().stats().unwrap().income,
        due(1).1
    );
}

#[test]
fn an_activation_in_time_pays_and_forbids_the_refund() {
    let (files, hub, mut chain) = setup(policy());
    let l = standard(&files, terms(&hub, chain.height() + 5, 1));
    hub.lock(&l.signed, &l.witness).unwrap();
    chain.activate(&hub, SECRET);
    chain.mine(&hub, 6);
    chain.sync(&hub);
    assert_eq!(refused(hub.refund(&l.id())), Refusal::Activated);
    hub.settle(&l.id(), &SECRET).unwrap();
    assert!(notices(&hub).iter().any(|n| matches!(
        n,
        Notice::Activated {
            refunded: false,
            ..
        }
    )));
}

#[test]
fn admission_checks_the_terms_against_the_chain_and_the_timing() {
    let (files, hub, chain) = setup(policy());
    let h = chain.height();
    let make = |expiry, depth| standard(&files, terms(&hub, expiry, depth));
    let timing = |e: Error| matches!(e, Error::Refused(Refusal::Timing(_)));
    // Beyond the window the hub answers within.
    let l = make(h + 60, 1);
    assert!(timing(hub.lock(&l.signed, &l.witness).unwrap_err()));
    // A depth below the hub's least.
    let strict = Policy {
        timing: Timing {
            min_depth: 2,
            ..policy().timing
        },
        ..policy()
    };
    let (files2, hub2, chain2) = setup(strict);
    let l = standard(&files2, terms(&hub2, chain2.height() + 5, 1));
    assert!(timing(hub2.lock(&l.signed, &l.witness).unwrap_err()));
    // A checkpoint the hub does not follow.
    let other = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        [9; 32],
        h + 5,
        1,
        lock_hash(&SECRET),
    )
    .unwrap();
    let l = standard(&files, other);
    assert!(matches!(
        hub.lock(&l.signed, &l.witness),
        Err(Error::Refused(Refusal::Checkpoint(_)))
    ));
    // Nothing of these was kept, and their note is not spent.
    assert_eq!(
        hub.spent(&[l.input.note.message().clone()]).unwrap(),
        [false]
    );
    // A lock plainly authorized only.
    let l = make(h + 5, 1);
    hub.lock(&l.signed, &l.witness).unwrap();
}

/// A wallet's outputs of the hub's own lock, as its payee derived them,
/// with the public proofs of their amounts at the context the hub checks.
fn funded(
    keyset: &Keyset,
    to: &Address,
    amounts: &[Msat],
    hash: &[u8; 32],
) -> (
    Ephemeral,
    Vec<Derivation>,
    Vec<(FundedOutput, u64, licash::value::PublicProof)>,
) {
    let e = Ephemeral::random();
    let ctx = own_lock_context(hash);
    let ds: Vec<_> = (0..)
        .zip(amounts)
        .map(|(i, a)| e.derive(to, *a, Branch::Pay, i).unwrap())
        .collect();
    let outputs = ds
        .iter()
        .enumerate()
        .map(|(i, d)| {
            (
                FundedOutput::from_opening(keyset, d.opening()).unwrap(),
                d.masked_amount(),
                public_prove(keyset.value(), &ctx, i as u32, d.opening()),
            )
        })
        .collect();
    (e, ds, outputs)
}

/// A deposit's note is a public-amount issuance: the amount proven public
/// at the context of its hash, issued once the hub's own lock pays, and
/// verified as any note is.
#[test]
fn a_deposit_issues_its_public_amount_notes_at_the_lock_of_its_hash() {
    let (files, hub, chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let bob = owner(2).address();
    let t = terms(&hub, chain.height() + 5, 1);
    let (e, ds, outputs) = funded(&keyset, &bob, &[sats(5), sats(2)], t.hash());
    let lock = hub
        .lock_own(keyset.id(), e.public(), outputs.clone(), t.clone())
        .unwrap();
    assert!(lock.own);
    let id = lock.proposal.id();
    assert_eq!(hub.live_own_locks().unwrap().len(), 1);
    // Its outputs carry the masked amounts their builder gave, so that its
    // payee finds them as it finds any output.
    let found = owner(2)
        .scan_key()
        .receive(&keyset, &lock.proposal)
        .unwrap();
    let amounts: Vec<_> = found.iter().map(|r| r.derivation.amount()).collect();
    assert_eq!(amounts, [sats(5), sats(2)]);
    // The same request, the same lock; another one under its hash, none.
    assert_eq!(
        hub.lock_own(keyset.id(), e.public(), outputs.clone(), t.clone())
            .unwrap()
            .proposal
            .id(),
        id
    );
    let (e2, _, other) = funded(&keyset, &bob, &[sats(5)], t.hash());
    assert_eq!(
        refused(hub.lock_own(keyset.id(), e2.public(), other, t.clone())),
        Refusal::Exists
    );
    // Issued at the lock's id and each output's position, they verify.
    let paid = hub.settle(&id, &SECRET).unwrap();
    let notes = opened(&keyset, &id, Branch::Pay, &paid, &ds);
    assert_eq!(notes[0].amount(), sats(5));
    assert_eq!(notes[1].amount(), sats(2));
    for note in &notes {
        note.verify(&keyset).unwrap();
    }
    // A public amount is the lock's, which the hub knows and tells.
    assert_eq!(
        notices(&hub).iter().find_map(|n| match n {
            Notice::Locked {
                amount, own: true, ..
            } => *amount,
            _ => None,
        }),
        Some(sats(7))
    );
    // No fee on a lock of the hub's own, and its pay is value issued.
    let totals = Ledger::open(&files.db).unwrap().totals().unwrap();
    assert_eq!((totals.issued, totals.fees), (sats(7), Msat::ZERO));
    assert!(Ledger::open(&files.db)
        .unwrap()
        .movements()
        .unwrap()
        .iter()
        .any(|m| m.kind == MovementKind::Issued && m.amount == sats(7)));
    assert!(hub.live_own_locks().unwrap().is_empty());
}

#[test]
fn a_public_amount_that_is_not_proven_is_not_issued() {
    let (files, hub, chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let bob = owner(2).address();
    let t = terms(&hub, chain.height() + 5, 1);
    let invalid = |r: Result<_, Error>| matches!(r, Err(Error::Invalid(_)));
    // A proof of another amount than the output names.
    let (e, _, mut outputs) = funded(&keyset, &bob, &[sats(5)], t.hash());
    outputs[0].0 = FundedOutput::new(outputs[0].0.commitment(), sats(6)).unwrap();
    assert!(invalid(hub.lock_own(
        keyset.id(),
        e.public(),
        outputs,
        t.clone()
    )));
    // A proof under another hash's context.
    let (e, _, outputs) = funded(&keyset, &bob, &[sats(5)], &[1; 32]);
    assert!(invalid(hub.lock_own(
        keyset.id(),
        e.public(),
        outputs,
        t.clone()
    )));
    // A proof at another position.
    let (e, _, mut outputs) = funded(&keyset, &bob, &[sats(5), sats(1)], t.hash());
    outputs.swap(0, 1);
    assert!(invalid(hub.lock_own(
        keyset.id(),
        e.public(),
        outputs,
        t.clone()
    )));
    // An amount out of a note's range, or none.
    let (e, _, outputs) = funded(&keyset, &bob, &[sats(5)], t.hash());
    let huge = FundedOutput::new(outputs[0].0.commitment(), Msat::from_msat(1 << 48));
    if let Ok(huge) = huge {
        assert!(invalid(hub.lock_own(
            keyset.id(),
            e.public(),
            vec![(huge, outputs[0].1, outputs[0].2)],
            t.clone()
        )));
    }
    assert!(hub.own_lock_of(t.hash()).unwrap().is_none());
}

#[test]
fn own_locks_refund_nothing_and_count_no_fee() {
    let (files, hub, mut chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let bob = owner(2).address();
    let t = terms(&hub, chain.height() + 5, 1);
    let (e, _, outputs) = funded(&keyset, &bob, &[sats(5)], t.hash());
    let lock = hub.lock_own(keyset.id(), e.public(), outputs, t).unwrap();
    let id = lock.proposal.id();
    assert_eq!(hub.live_own_locks().unwrap().len(), 1);
    chain.mine(&hub, 6);
    chain.sync(&hub);
    // The refund returns to the hub, which issues nothing on it.
    assert!(hub.refund(&id).unwrap().is_empty());
    assert!(hub.live_own_locks().unwrap().is_empty());
    let stats = Ledger::open(&files.db).unwrap().stats().unwrap();
    assert_eq!((stats.issued, stats.income), (0, Msat::ZERO));
}

#[test]
fn minted_notes_pay_their_address_once_within_the_bound() {
    let (files, hub, chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let bob = owner(2);
    let t = terms(&hub, chain.height() + 5, 1);
    let lock = hub
        .mint(&bob.address(), sats(5), &SECRET, t.clone(), Some(sats(8)))
        .unwrap();
    assert_eq!(hub.minted_total().unwrap(), sats(5));
    let minted = hub.minted(t.hash()).unwrap().unwrap();
    assert_eq!((minted.amount, minted.preimage), (sats(5), SECRET));
    // Settled at once: Bob reads his note off the lock and opens it.
    let id = lock.proposal.id();
    assert_eq!(lock.proposal.id(), hub.locked(&id).unwrap().proposal.id());
    let received = bob.scan_key().receive(&keyset, &lock.proposal).unwrap();
    assert_eq!(received.len(), 1);
    let issued = hub.settle(&id, &SECRET).unwrap();
    let note = opened(
        &keyset,
        &id,
        Branch::Pay,
        &issued,
        &[received[0].derivation.clone()],
    );
    assert_eq!(note[0].amount(), sats(5));
    // Again under the same preimage, the same lock, minted once.
    let again = hub
        .mint(&bob.address(), sats(5), &SECRET, t.clone(), Some(sats(8)))
        .unwrap();
    assert_eq!(again.proposal.id(), id);
    assert_eq!(hub.minted_total().unwrap(), sats(5));
    // Past the bound: refused, with what was minted.
    let t2 = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        hub.checkpoint().unwrap().commitment(),
        chain.height() + 5,
        1,
        lock_hash(&[9; 32]),
    )
    .unwrap();
    assert_eq!(
        refused(hub.mint(&bob.address(), sats(4), &[9; 32], t2.clone(), Some(sats(8)))),
        Refusal::Allowance {
            minted: sats(5),
            bound: sats(8)
        }
    );
    // Nothing, or more than a note holds, is no mint.
    assert!(hub
        .mint(&bob.address(), Msat::ZERO, &[9; 32], t2.clone(), None)
        .is_err());
    assert!(hub
        .mint(&bob.address(), Msat::from_msat(1 << 48), &[9; 32], t2, None)
        .is_err());
}

/// A lock that pays the hub alone is paid by a payment outside the ledger:
/// its amount is what the hub, and it alone, reads in its outputs.
fn to_hub(files: &Files, hub: &Hub, terms: TimedTerms) -> Locking {
    let payer = owner(1).address();
    let (pay_fee, _) = due(1);
    let (_, refund_fee) = due(1);
    let value = sats(3) + pay_fee;
    locking(
        files,
        &[(hub.info().address, sats(3))],
        pay_fee,
        &[(payer, value - refund_fee)],
        refund_fee,
        terms,
    )
}

#[test]
fn a_forward_settles_its_lock_on_the_preimage_it_bought() {
    let (files, hub, mut chain) = setup(policy());
    let l = to_hub(&files, &hub, terms(&hub, chain.height() + 8, 1));
    hub.lock(&l.signed, &l.witness).unwrap();
    // The hub reads what the lock pays it, and tells it.
    assert!(notices(&hub).iter().any(|n| matches!(
        n,
        Notice::Locked { amount: Some(a), own: false, .. } if *a == sats(3)
    )));
    let hash = lock_hash(&SECRET);
    // Less than the least it must pay is a fee short.
    assert!(matches!(
        refused(hub.forward(&l.id(), &hash, "lnbc1", "node", sats(4))),
        Refusal::Fee { .. }
    ));
    let forward = hub
        .forward(&l.id(), &hash, "lnbc1", "node", sats(1))
        .unwrap();
    assert_eq!(
        (forward.amount, forward.state),
        (sats(3), Forwarded::Pending)
    );
    // While it is under way, the lock is not refunded.
    chain.mine(&hub, 10);
    chain.sync(&hub);
    assert_eq!(refused(hub.refund(&l.id())), Refusal::Forwarding);
    hub.forward_paid(&l.id(), &SECRET).unwrap();
    assert_eq!(hub.forwards().unwrap().len(), 0);
    assert_eq!(
        hub.forward_of(&l.id()).unwrap().unwrap().state,
        Forwarded::Paid(SECRET)
    );
    assert_eq!(hub.locked(&l.id()).unwrap().settled, Some(Settled::Pay));
    let ledger = Ledger::open(&files.db).unwrap();
    let totals = ledger.totals().unwrap();
    assert_eq!((totals.forwarded, totals.fees), (sats(3), due(1).0));
    assert_eq!(ledger.forwards().unwrap()[0].amount, sats(3));
    assert_eq!(ledger.locks().unwrap()[0].amount, Some(sats(3)));
}

#[test]
fn a_failed_forward_refunds_its_lock_at_once() {
    let (files, hub, chain) = setup(policy());
    let keyset = issuer(&files).keyset().clone();
    let l = to_hub(&files, &hub, terms(&hub, chain.height() + 20, 1));
    hub.lock(&l.signed, &l.witness).unwrap();
    let hash = lock_hash(&SECRET);
    hub.forward(&l.id(), &hash, "lnbc1", "node", sats(1))
        .unwrap();
    hub.forward_failed(&l.id(), "no route").unwrap();
    assert_eq!(hub.locked(&l.id()).unwrap().settled, Some(Settled::Refund));
    let refunded = hub.refund(&l.id()).unwrap();
    opened(&keyset, &l.id(), Branch::Refund, &refunded, &l.refund);
    assert_eq!(refused(hub.settle(&l.id(), &SECRET)), Refusal::Settled);
}

#[test]
fn only_a_lock_paying_the_hub_alone_is_forwarded() {
    let (files, hub, chain) = setup(policy());
    let l = standard(&files, terms(&hub, chain.height() + 8, 1));
    hub.lock(&l.signed, &l.witness).unwrap();
    let hash = lock_hash(&SECRET);
    assert!(matches!(
        refused(hub.forward(&l.id(), &hash, "lnbc1", "node", Msat::ZERO)),
        Refusal::Forward(_)
    ));
}

#[test]
fn settlements_and_refunds_replay_after_a_restart() {
    let (files, hub, chain) = setup(policy());
    let paid = standard(&files, terms(&hub, chain.height() + 5, 1));
    hub.lock(&paid.signed, &paid.witness).unwrap();
    let issued = hub.settle(&paid.id(), &SECRET).unwrap();
    drop(hub);
    let hub = Hub::open(&files.seed, &files.db, policy()).unwrap();
    let replayed = hub.settle(&paid.id(), &SECRET).unwrap();
    assert_eq!(
        replayed.iter().map(Issued::to_bytes).collect::<Vec<_>>(),
        issued.iter().map(Issued::to_bytes).collect::<Vec<_>>()
    );
    assert_eq!(
        hub.checkpoint().unwrap().commitment(),
        chain.checkpoint(0).commitment()
    );
    chain.sync(&hub);
}

#[test]
fn a_hub_proves_its_identity_once_it_follows_a_chain() {
    let files = files();
    let hub = Hub::open(&files.seed, &files.db, policy()).unwrap();
    assert!(hub.advertise().unwrap().proof.is_none());
    let chain = Chain::new();
    hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
    let advertised = hub.advertise().unwrap();
    assert!(advertised
        .proved(ChainProfile::Core30DefaultRegtest)
        .unwrap());
}

#[test]
fn a_refunded_lock_activated_in_time_after_a_reorganization_is_alerted() {
    let (files, hub, mut chain) = setup(policy());
    let h = chain.height();
    let l = standard(&files, terms(&hub, h + 5, 1));
    hub.lock(&l.signed, &l.witness).unwrap();
    chain.mine(&hub, 6);
    chain.sync(&hub);
    hub.refund(&l.id()).unwrap();
    // The chain the hub refunded on is replaced by one that activated the
    // lock in time: it owes both branches, and tells its operator.
    chain.reorg(&hub, h + 1);
    chain.activate(&hub, SECRET);
    assert!(notices(&hub)
        .iter()
        .any(|n| matches!(n, Notice::Activated { refunded: true, .. })));
}

#[test]
fn a_settle_or_refund_asked_again_commits_nothing() {
    let (files, hub, mut chain) = setup(policy());
    let expiry = chain.height() + 5;
    let paid = standard(&files, terms(&hub, expiry, 1));
    hub.lock(&paid.signed, &paid.witness).unwrap();
    let settled = hub.settle(&paid.id(), &SECRET).unwrap();
    let back = standard(&files, terms(&hub, expiry, 1));
    hub.lock(&back.signed, &back.witness).unwrap();
    chain.mine(&hub, expiry + 1 - chain.height());
    let refunded = hub.refund(&back.id()).unwrap();

    let seq = || -> i64 {
        rusqlite::Connection::open(&files.db)
            .unwrap()
            .query_row("SELECT seq FROM meta", [], |r| r.get(0))
            .unwrap()
    };
    let bytes =
        |issued: &[Issued]| -> Vec<Vec<u8>> { issued.iter().map(Issued::to_bytes).collect() };
    let before = seq();
    assert_eq!(
        bytes(&hub.settle(&paid.id(), &SECRET).unwrap()),
        bytes(&settled)
    );
    assert_eq!(bytes(&hub.refund(&back.id()).unwrap()), bytes(&refunded));
    assert_eq!(refused(hub.refund(&paid.id())), Refusal::Settled);
    assert_eq!(refused(hub.settle(&back.id(), &SECRET)), Refusal::Settled);
    assert_eq!(refused(hub.settle(&paid.id(), &[9; 32])), Refusal::Preimage);
    assert_eq!(seq(), before);
}
