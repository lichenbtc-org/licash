//! The public feed of lock notices: who may post one, what it must be, and
//! what the hub keeps of it.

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
    address::{Address, Ephemeral},
    amount::Msat,
    authorization::{Authorization, SignedProposal},
    chain::Checkpoint,
    claim::Branch,
    crypto::{self, Point, ScalarBytes, Signature},
    note::Derivation,
    spend::{
        lock_hash, ChainProfile, LockTerms, Output, Proposal, ProposalId, SignatureTerms,
        SpendWitness, TimedLock, TimedTerms,
    },
};
use licash_api::{
    notices::{Notice, MAX_ENTRIES, SEALED},
    Hex, SpendFee,
};
use licash_hub::{Hub, Policy, Refusal, Timing};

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
            tx_min_depth: 1,
            max_headers: 1000,
            bury: 3,
            max_lag: 3600,
        },
        ..Policy::default()
    }
}

struct Chain {
    blocks: Vec<Block>,
}

impl Chain {
    fn height(&self) -> u32 {
        self.blocks.len() as u32 - 1
    }

    fn mine(&mut self, hub: &Hub) {
        let previous = self.blocks.last().unwrap().header;
        let coinbase = Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::null(),
                script_sig: ScriptBuf::from_bytes(vec![0x01, 0x01]),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(50),
                script_pubkey: ScriptBuf::new_op_return(self.height().to_be_bytes()),
            }],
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
        hub.observe(self.height() + 1, &block).unwrap();
        self.blocks.push(block);
    }
}

fn genesis_checkpoint(chain: &Chain) -> Checkpoint {
    let header = chain.blocks[0].header;
    Checkpoint::new(
        ChainProfile::Core30DefaultRegtest,
        0,
        bitcoin::consensus::serialize(&header).try_into().unwrap(),
        vec![header.time],
        None,
    )
    .unwrap()
}

/// A hub scanned to height 10 that admits point and signature locks.
fn setup() -> (Files, Hub, Chain) {
    let files = files();
    let hub = Hub::open(&files.seed, &files.db, policy()).unwrap();
    let mut chain = Chain {
        blocks: vec![bitcoin::constants::genesis_block(Network::Regtest)],
    };
    hub.add_checkpoint(&genesis_checkpoint(&chain)).unwrap();
    for _ in 0..10 {
        chain.mine(&hub);
    }
    let tip = chain.blocks.last().unwrap().block_hash().to_byte_array();
    assert!(hub.synced(chain.height(), &tip).unwrap());
    hub.read_with(std::sync::Arc::new(|| {
        licash_hub::Reads::wide(100_000)
            .with_point_locks()
            .with_signature_locks()
    }));
    (files, hub, chain)
}

/// A lock admitted by the hub, and the secret of its first input's owner.
struct Locking {
    signed: SignedProposal,
    witness: SpendWitness,
    payer: ScalarBytes,
}

impl Locking {
    fn id(&self) -> ProposalId {
        self.signed.proposal().id()
    }

    fn ephemeral(&self) -> Point {
        self.signed.proposal().ephemeral()
    }
}

fn locking(files: &Files, terms: impl Into<LockTerms>) -> Locking {
    let keys = issuer(files);
    let keyset = keys.keyset().clone();
    let (bob, payer) = (owner(2).address(), owner(1));
    let fees = policy().fees();
    let (pay_fee, refund_fee) = (fees.locking().due(1), fees.refunding().due(1));
    let value = sats(3) + pay_fee;
    let coin = mint(&keys, &payer, value);
    let e = Ephemeral::random();
    let derive = |to: &Address, amount, branch| -> Vec<Derivation> {
        vec![e.derive(to, amount, branch, 0).unwrap()]
    };
    let pay = derive(&bob, sats(3), Branch::Pay);
    let refund = derive(&payer.address(), value - refund_fee, Branch::Refund);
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
        payer: ScalarBytes::from_scalar(&secret),
    }
}

fn point_lock(files: &Files, hub: &Hub, chain: &Chain) -> Locking {
    let scalar = ScalarBytes([9; 32]).to_nonzero().unwrap();
    let terms = licash::spend::PointTerms::new(
        ChainProfile::Core30DefaultRegtest,
        hub.checkpoint().unwrap().commitment(),
        chain.height() + 5,
        1,
        Point::from_projective(&crypto::generator_mul(&scalar)),
    )
    .unwrap();
    locking(files, terms)
}

fn signature_lock(files: &Files, hub: &Hub, chain: &Chain) -> Locking {
    signature_lock_for(files, hub, chain, 5)
}

fn signature_lock_for(files: &Files, hub: &Hub, chain: &Chain, blocks: u32) -> Locking {
    let payee = ScalarBytes([13; 32]).to_nonzero().unwrap();
    let terms = SignatureTerms::new(
        ChainProfile::Core30DefaultRegtest,
        hub.checkpoint().unwrap().commitment(),
        chain.height() + blocks,
        1,
        crypto::x_only_pub(&payee),
        [43; 32],
    )
    .unwrap();
    locking(files, terms)
}

fn point_lock_of(files: &Files, hub: &Hub, chain: &Chain, secret: u8) -> Locking {
    let scalar = ScalarBytes([secret; 32]).to_nonzero().unwrap();
    let terms = licash::spend::PointTerms::new(
        ChainProfile::Core30DefaultRegtest,
        hub.checkpoint().unwrap().commitment(),
        chain.height() + 5,
        1,
        Point::from_projective(&crypto::generator_mul(&scalar)),
    )
    .unwrap();
    locking(files, terms)
}

fn hash_lock(files: &Files, hub: &Hub, chain: &Chain) -> Locking {
    let terms = TimedTerms::new(
        ChainProfile::Core30DefaultRegtest,
        hub.checkpoint().unwrap().commitment(),
        chain.height() + 5,
        1,
        lock_hash(&[7; 32]),
    )
    .unwrap();
    locking(files, terms)
}

fn admitted(hub: &Hub, l: &Locking) {
    hub.lock(&l.signed, &l.witness).unwrap();
}

fn fresh() -> Point {
    Point::from_projective(&crypto::generator_mul(&crypto::random_scalar()))
}

fn sign(secret: &ScalarBytes, mut notice: Notice) -> Notice {
    notice.signature =
        crypto::schnorr_sign(&secret.to_nonzero().unwrap(), &notice.digest()).unwrap();
    notice
}

/// A notice of `l` of `sealed` under `ephemeral`, signed by its payer.
fn notice(l: &Locking, ephemeral: Point, sealed: Vec<u8>) -> Notice {
    sign(
        &l.payer,
        Notice {
            id: Hex(l.id().as_bytes().to_vec()),
            ephemeral,
            sealed: Hex(sealed),
            signature: Signature([0; 64]),
        },
    )
}

fn sealed(fill: u8) -> Vec<u8> {
    vec![fill; SEALED]
}

fn invalid<T>(result: Result<T, licash_hub::Error>) -> &'static str {
    match refused(result) {
        Refusal::Notice(why) => why,
        other => panic!("expected an invalid notice, got {other}"),
    }
}

#[test]
fn a_payer_posts_the_one_notice_of_each_point_or_signature_lock() {
    let (files, hub, chain) = setup();
    let (point, signature) = (
        point_lock(&files, &hub, &chain),
        signature_lock(&files, &hub, &chain),
    );
    admitted(&hub, &point);
    admitted(&hub, &signature);
    assert!(hub.lock_notices(0).unwrap().is_empty());

    let first = notice(&point, fresh(), sealed(1));
    let second = notice(&signature, fresh(), sealed(2));
    hub.post_notice(&first).unwrap();
    hub.post_notice(&second).unwrap();

    let feed = hub.lock_notices(0).unwrap();
    assert_eq!(
        feed.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [1, 2],
        "kept in the order posted"
    );
    assert_eq!(feed[0].notice, first);
    assert_eq!(feed[1].notice, second);
    assert_eq!(hub.lock_notices(1).unwrap().len(), 1);
    assert!(hub.lock_notices(2).unwrap().is_empty());
    assert!(hub.lock_notices(u64::MAX).unwrap().is_empty());
}

#[test]
fn a_notice_posted_again_changes_nothing_and_another_is_taken() {
    let (files, hub, chain) = setup();
    let l = point_lock(&files, &hub, &chain);
    admitted(&hub, &l);
    let ephemeral = fresh();
    let first = notice(&l, ephemeral, sealed(1));
    hub.post_notice(&first).unwrap();
    hub.post_notice(&first).unwrap();
    // The payer retrying signs it anew: its signature differs, the notice
    // does not.
    hub.post_notice(&notice(&l, ephemeral, sealed(1))).unwrap();
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);
    assert_eq!(hub.lock_notices(0).unwrap()[0].notice, first);

    for other in [
        notice(&l, ephemeral, sealed(2)),
        notice(&l, fresh(), sealed(1)),
    ] {
        assert_eq!(refused(hub.post_notice(&other)), Refusal::NoticeTaken);
    }
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);
    assert_eq!(hub.lock_notices(0).unwrap()[0].notice, first);
}

#[test]
fn a_notice_must_be_of_its_size_its_key_and_its_payer() {
    let (files, hub, chain) = setup();
    let (l, other) = (
        point_lock(&files, &hub, &chain),
        signature_lock(&files, &hub, &chain),
    );
    admitted(&hub, &l);
    admitted(&hub, &other);

    for size in [0, 1, SEALED - 1, SEALED + 1, 2 * SEALED] {
        let short = notice(&l, fresh(), vec![5; size]);
        assert_eq!(
            invalid(hub.post_notice(&short)),
            "the sealed message is not 1536 bytes"
        );
    }
    let mut short_id = notice(&l, fresh(), sealed(1));
    short_id.id = Hex(short_id.id.0[..31].to_vec());
    assert_eq!(
        invalid(hub.post_notice(&sign(&l.payer, short_id))),
        "the id is not 32 bytes"
    );

    let off_curve = (1..=u8::MAX)
        .map(|x| {
            let mut bytes = [0; 33];
            (bytes[0], bytes[32]) = (0x02, x);
            Point(bytes)
        })
        .find(|p| p.to_projective().is_err())
        .unwrap()
        .0;
    let mut compact = fresh().0;
    compact[0] = 0x05;
    for bad in [[0; 33], off_curve, compact, [0xff; 33]] {
        assert_eq!(
            invalid(hub.post_notice(&notice(&l, Point(bad), sealed(1)))),
            "the ephemeral key is not a valid point"
        );
    }
    assert_eq!(
        invalid(hub.post_notice(&notice(&l, l.ephemeral(), sealed(1)))),
        "the ephemeral key is the lock's own"
    );

    let forged = [
        sign(&ScalarBytes([77; 32]), notice(&l, fresh(), sealed(1))),
        Notice {
            sealed: Hex(sealed(2)),
            ..notice(&l, fresh(), sealed(1))
        },
        Notice {
            ephemeral: fresh(),
            ..notice(&l, fresh(), sealed(1))
        },
        Notice {
            id: Hex(other.id().as_bytes().to_vec()),
            ..notice(&l, fresh(), sealed(1))
        },
        Notice {
            signature: Signature([0; 64]),
            ..notice(&l, fresh(), sealed(1))
        },
        sign(&other.payer, notice(&l, fresh(), sealed(1))),
    ];
    for forged in forged {
        assert_eq!(invalid(hub.post_notice(&forged)), "not signed by the payer");
    }
    assert!(hub.lock_notices(0).unwrap().is_empty());
    hub.post_notice(&notice(&l, fresh(), sealed(1))).unwrap();
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);
}

#[test]
fn a_notice_is_of_an_admitted_point_or_signature_lock_only() {
    let (files, hub, chain) = setup();
    let unknown = point_lock(&files, &hub, &chain);
    assert_eq!(
        refused(hub.post_notice(&notice(&unknown, fresh(), sealed(1)))),
        Refusal::UnknownLock
    );

    let hashed = hash_lock(&files, &hub, &chain);
    admitted(&hub, &hashed);
    assert_eq!(
        invalid(hub.post_notice(&notice(&hashed, fresh(), sealed(1)))),
        "only a point or signature lock has a notice"
    );
    assert!(hub.lock_notices(0).unwrap().is_empty());

    admitted(&hub, &unknown);
    hub.post_notice(&notice(&unknown, fresh(), sealed(1)))
        .unwrap();
}

#[test]
fn an_ephemeral_key_is_used_by_one_notice_only() {
    let (files, hub, chain) = setup();
    let (a, b) = (
        point_lock(&files, &hub, &chain),
        signature_lock(&files, &hub, &chain),
    );
    admitted(&hub, &a);
    admitted(&hub, &b);
    let ephemeral = fresh();
    hub.post_notice(&notice(&a, ephemeral, sealed(1))).unwrap();
    assert_eq!(
        invalid(hub.post_notice(&notice(&b, ephemeral, sealed(2)))),
        "the ephemeral key was used before"
    );
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);
}

#[test]
fn a_page_holds_at_most_thirty_two_and_numbers_only_grow() {
    let (files, hub, chain) = setup();
    let l = point_lock(&files, &hub, &chain);
    admitted(&hub, &l);
    hub.post_notice(&notice(&l, fresh(), sealed(1))).unwrap();
    let kept = hub.lock_notices(0).unwrap()[0].notice.clone();

    let db = sql(&files.db);
    for n in 1..=40u32 {
        db.execute(
            "INSERT INTO notices (id, ephemeral, sealed, signature) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                [n as u8; 32].as_slice(),
                [n as u8 + 1; 33].as_slice(),
                sealed(3),
                [0u8; 64].as_slice()
            ],
        )
        .unwrap();
    }
    assert_eq!(MAX_ENTRIES, 32);
    let page = hub.lock_notices(0).unwrap();
    assert_eq!(page.len(), 32);
    assert_eq!(page[0].notice, kept);
    assert_eq!(
        page.iter().map(|e| e.seq).collect::<Vec<_>>(),
        (1..=32).collect::<Vec<_>>()
    );
    let next = hub.lock_notices(32).unwrap();
    assert_eq!(
        next.iter().map(|e| e.seq).collect::<Vec<_>>(),
        (33..=41).collect::<Vec<_>>()
    );

    db.execute("DELETE FROM notices WHERE seq > 30", [])
        .unwrap();
    let other = signature_lock(&files, &hub, &chain);
    admitted(&hub, &other);
    hub.post_notice(&notice(&other, fresh(), sealed(4)))
        .unwrap();
    let last = hub.lock_notices(30).unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].seq, 42, "a number is never used twice");
}

#[test]
fn a_file_of_before_gets_the_table_empty_and_keeps_its_notices_across_restarts() {
    let (files, hub, chain) = setup();
    let l = signature_lock(&files, &hub, &chain);
    admitted(&hub, &l);
    let posted = notice(&l, fresh(), sealed(1));
    hub.post_notice(&posted).unwrap();
    drop(hub);

    let hub = open(&files, policy());
    assert_eq!(hub.lock_notices(0).unwrap()[0].notice, posted);
    drop(hub);

    sql(&files.db)
        .execute_batch(
            "DROP TABLE notices;
             DELETE FROM schema_versions WHERE component = 'notices';",
        )
        .unwrap();
    let locks = rows(&files.db, "locks");
    let hub = open(&files, policy());
    assert!(hub.lock_notices(0).unwrap().is_empty());
    assert_eq!(rows(&files.db, "locks"), locks);
    assert_eq!(rows(&files.db, "notices"), 0);
    let version: i64 = sql(&files.db)
        .query_row(
            "SELECT version FROM schema_versions WHERE component = 'notices'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 1);
}

fn mined(hub: &Hub, chain: &mut Chain, blocks: u32) {
    for _ in 0..blocks {
        chain.mine(hub);
    }
}

#[test]
fn a_new_notice_of_a_settled_lock_is_refused_and_a_kept_one_answers_again() {
    let (files, hub, mut chain) = setup();
    let (refunded, paid, kept) = (
        signature_lock(&files, &hub, &chain),
        point_lock(&files, &hub, &chain),
        point_lock_of(&files, &hub, &chain, 4),
    );
    for l in [&refunded, &paid, &kept] {
        admitted(&hub, l);
    }
    let stored = notice(&kept, fresh(), sealed(1));
    hub.post_notice(&stored).unwrap();
    hub.settle(&kept.id(), &[4; 32]).unwrap();
    hub.post_notice(&stored).unwrap();
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);

    hub.settle(&paid.id(), &[9; 32]).unwrap();
    assert_eq!(
        refused(hub.post_notice(&notice(&paid, fresh(), sealed(2)))),
        Refusal::Settled
    );
    mined(&hub, &mut chain, 6);
    hub.refund(&refunded.id()).unwrap();
    assert_eq!(
        refused(hub.post_notice(&notice(&refunded, fresh(), sealed(3)))),
        Refusal::Settled
    );
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);
}

#[test]
fn a_new_notice_of_a_lock_whose_expiry_the_tip_reached_is_refused() {
    let (files, hub, mut chain) = setup();
    let (early, late, stored) = (
        signature_lock(&files, &hub, &chain),
        signature_lock(&files, &hub, &chain),
        signature_lock(&files, &hub, &chain),
    );
    for l in [&early, &late, &stored] {
        admitted(&hub, l);
    }
    let kept = notice(&stored, fresh(), sealed(1));
    hub.post_notice(&kept).unwrap();
    mined(&hub, &mut chain, 4);
    hub.post_notice(&notice(&early, fresh(), sealed(2)))
        .unwrap();
    chain.mine(&hub);
    assert_eq!(
        refused(hub.post_notice(&notice(&late, fresh(), sealed(3)))),
        Refusal::LockExpired
    );
    hub.post_notice(&kept).unwrap();
    assert_eq!(hub.lock_notices(0).unwrap().len(), 2);
}

#[test]
fn notices_of_dead_locks_are_deleted_sixty_four_to_a_post_and_numbers_stay() {
    let (files, hub, mut chain) = setup();
    let dead: Vec<Locking> = (0..66)
        .map(|_| signature_lock(&files, &hub, &chain))
        .collect();
    let live = signature_lock_for(&files, &hub, &chain, 30);
    for l in dead.iter().chain([&live]) {
        admitted(&hub, l);
    }
    for l in &dead {
        hub.post_notice(&notice(l, fresh(), sealed(1))).unwrap();
    }
    let kept_live = notice(&live, fresh(), sealed(2));
    hub.post_notice(&kept_live).unwrap();
    assert_eq!(hub.lock_notices(0).unwrap().len(), 32);
    assert_eq!(rows(&files.db, "notices"), 67, "nothing is dead yet");

    mined(&hub, &mut chain, 6);
    for l in &dead[..33] {
        hub.refund(&l.id()).unwrap();
    }
    assert_eq!(rows(&files.db, "notices"), 67, "deleted by a post only");

    let next = signature_lock_for(&files, &hub, &chain, 30);
    admitted(&hub, &next);
    hub.post_notice(&notice(&next, fresh(), sealed(3))).unwrap();
    let seqs = |after| {
        hub.lock_notices(after)
            .unwrap()
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(&files.db, "notices"), 67 - 64 + 1);
    assert_eq!(seqs(0), [65, 66, 67, 68], "the oldest dead went first");

    let last = signature_lock_for(&files, &hub, &chain, 30);
    admitted(&hub, &last);
    hub.post_notice(&notice(&last, fresh(), sealed(4))).unwrap();
    assert_eq!(seqs(0), [67, 68, 69], "only the live ones are left");
    assert_eq!(
        seqs(10),
        [67, 68, 69],
        "a cursor on a deleted number reads on"
    );
    assert_eq!(seqs(67), [68, 69]);
    assert_eq!(hub.lock_notices(0).unwrap()[0].notice, kept_live);
}

#[test]
fn a_deleted_notice_is_not_posted_again() {
    let (files, hub, mut chain) = setup();
    let (a, b) = (
        signature_lock(&files, &hub, &chain),
        signature_lock_for(&files, &hub, &chain, 30),
    );
    admitted(&hub, &a);
    admitted(&hub, &b);
    let first = notice(&a, fresh(), sealed(1));
    hub.post_notice(&first).unwrap();
    mined(&hub, &mut chain, 6);
    hub.post_notice(&notice(&b, fresh(), sealed(2))).unwrap();
    assert_eq!(hub.lock_notices(0).unwrap().len(), 1);
    assert_eq!(refused(hub.post_notice(&first)), Refusal::LockExpired);
}

#[test]
fn a_ledger_restored_from_an_older_copy_numbers_its_notices_above_those_read() {
    let (files, hub, chain) = setup();
    let locks: Vec<Locking> = (0..3)
        .map(|_| signature_lock(&files, &hub, &chain))
        .collect();
    for l in &locks {
        admitted(&hub, l);
    }
    drop(hub);
    let older = files.db.with_extension("older");
    sql(&files.db)
        .execute("VACUUM INTO ?1", [older.to_str().unwrap()])
        .unwrap();

    let last = |hub: &Hub| hub.lock_notices(0).unwrap().last().unwrap().seq;
    let mut read = 0;
    for (n, l) in locks.iter().enumerate() {
        let hub = open(&files, policy());
        hub.post_notice(&notice(l, fresh(), sealed(1))).unwrap();
        assert_eq!(hub.lock_notices(read).unwrap().len(), 1);
        assert_eq!(hub.lock_notices(0).unwrap().len(), n + 1);
        read = last(&hub);
        assert!(read < 1 << 53);
    }

    for suffix in ["-wal", "-shm"] {
        let mut file = files.db.clone().into_os_string();
        file.push(suffix);
        let _ = std::fs::remove_file(file);
    }
    std::fs::rename(&older, &files.db).unwrap();
    let hub = open(&files, policy());
    assert!(hub.lock_notices(0).unwrap().is_empty());
    hub.post_notice(&notice(&locks[0], fresh(), sealed(2)))
        .unwrap();
    assert_eq!(
        hub.lock_notices(read).unwrap().len(),
        1,
        "found by a wallet that read the notices lost"
    );
}

#[test]
fn a_hub_whose_clock_went_back_still_numbers_its_notices_up() {
    let (files, hub, chain) = setup();
    let l = signature_lock(&files, &hub, &chain);
    admitted(&hub, &l);
    hub.post_notice(&notice(&l, fresh(), sealed(1))).unwrap();
    let next = signature_lock(&files, &hub, &chain);
    admitted(&hub, &next);
    drop(hub);
    let ahead = 1i64 << 52;
    sql(&files.db)
        .execute(
            "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'notices'",
            [ahead],
        )
        .unwrap();
    let hub = open(&files, policy());
    hub.post_notice(&notice(&next, fresh(), sealed(2))).unwrap();
    let seqs: Vec<u64> = (hub.lock_notices(0).unwrap().iter())
        .map(|e| e.seq)
        .collect();
    assert_eq!(seqs, [1, ahead as u64 + 1]);
}
