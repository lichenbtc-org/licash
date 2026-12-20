//! `11-statement.json`: chapter 11, the chain program's leaf, tree, journal and
//! batch, the chain proof and the statement's public values,
//! `docs/spec/11-statement.md`.

use crate::harness::File;
use hex::encode as h;
use k256::Scalar;
use licash::{
    base::{Base, ChainTerms, Close, Fees, GraphTerms, Limits, Parts, Party, Recipe},
    chain::{sha256d, Checkpoint},
    crypto::{self, tagged_hash, Point},
    note::IssuerKeys,
    spend::ChainProfile,
};
use licash_hp::{
    contract,
    headers::{
        extend, path, root_of, Batch, Builder, ChainProof, Hash, Journal, Leaf, Lineage, Opening,
        Origin, Tree, DEPTH, JOURNAL_LEN,
    },
    RequestKeys, C,
};
use licash_statement::{
    btc::{work, OutPoint},
    codec::{R, W},
    Contract, Payout, JOURNAL_LEN as VALUES_LEN,
};
use serde_json::{json, Value};
use std::cell::RefCell;

type Header = [u8; 80];

const CHAIN_ID: &str = "51c887113f7e70209542e502ab5a780e93517422e65d7a46ebde4f4476e0b51d";

fn chain_id() -> Hash {
    hex::decode(CHAIN_ID).unwrap().try_into().unwrap()
}

fn dec(n: u128) -> Value {
    json!(n.to_string())
}

fn node(left: &Hash, right: &Hash) -> Hash {
    tagged_hash("licash/chain/node", &[left, right])
}

fn empties() -> Vec<Hash> {
    let mut out = vec![tagged_hash("licash/chain/empty", &[])];
    for level in 0..DEPTH {
        out.push(node(&out[level], &out[level]));
    }
    out
}

/// The root of the full tree of `leaves`, every other leaf the empty one.
fn full_root(leaves: &[Hash]) -> Hash {
    let empty = empties();
    let mut level = leaves.to_vec();
    for e in &empty[..DEPTH] {
        level = level
            .chunks(2)
            .map(|pair| node(&pair[0], pair.get(1).unwrap_or(e)))
            .collect();
        if level.is_empty() {
            level.push(node(e, e));
        }
    }
    level[0]
}

fn subtree(leaves: &[Hash]) -> Hash {
    match leaves.len() {
        1 => leaves[0],
        n => node(&subtree(&leaves[..n / 2]), &subtree(&leaves[n / 2..])),
    }
}

/// `f_l` of the first `count` leaves, lowest level first.
fn frontier_nodes(leaves: &[Hash]) -> Vec<Hash> {
    let count = leaves.len();
    let mut at = 0;
    let mut found = Vec::new();
    for level in (0..DEPTH).rev() {
        if count >> level & 1 == 1 {
            found.push(subtree(&leaves[at..at + (1 << level)]));
            at += 1 << level;
        }
    }
    found.reverse();
    found
}

fn tree_of(leaves: &[Hash]) -> Tree {
    let mut tree = Tree::default();
    for leaf in leaves {
        tree.push(*leaf).unwrap();
    }
    tree
}

fn tree_bytes(tree: &Tree) -> Vec<u8> {
    let mut w = W::default();
    tree.write(&mut w);
    w.0
}

fn leaf_digests(n: u32) -> Vec<Hash> {
    (0..n)
        .map(|i| {
            Leaf {
                height: i,
                hash: [i as u8 + 1; 32],
                state: [0x80 + i as u8; 32],
                work: u128::from(i) * 1_000,
            }
            .digest()
        })
        .collect()
}

fn hs(list: &[Hash]) -> Vec<String> {
    list.iter().map(h).collect()
}

fn time(header: &Header) -> u32 {
    u32::from_le_bytes(header[68..72].try_into().unwrap())
}

/// A regtest header on `prev`, mined by the first nonce whose hash is under the target.
fn mine(prev: &Hash, time: u32, tag: u8) -> Header {
    let mut header = [0u8; 80];
    header[..4].copy_from_slice(&4i32.to_le_bytes());
    header[4..36].copy_from_slice(prev);
    header[36..68].fill(tag);
    header[68..72].copy_from_slice(&time.to_le_bytes());
    header[72..76].copy_from_slice(&0x207f_ffffu32.to_le_bytes());
    for nonce in 0u32.. {
        header[76..80].copy_from_slice(&nonce.to_le_bytes());
        if sha256d(&header)[31] < 0x7f {
            return header;
        }
    }
    unreachable!()
}

/// `n` regtest headers on its genesis.
fn headers(n: u8) -> (Checkpoint, Vec<Header>) {
    let start = Checkpoint::genesis(ChainProfile::Core30DefaultRegtest).unwrap();
    let (mut prev, mut t) = (sha256d(start.header()), time(start.header()));
    let mut out = Vec::new();
    for tag in 1..=n {
        t += 600;
        let header = mine(&prev, t, tag);
        prev = sha256d(&header);
        out.push(header);
    }
    (start, out)
}

fn builder(start: &Checkpoint, headers: &[Header]) -> (Builder, Vec<Leaf>) {
    let mut builder = Builder::start(start.clone()).unwrap();
    let mut leaves = Vec::new();
    for header in headers {
        leaves.push(builder.push(*header).unwrap());
    }
    (builder, leaves)
}

fn journal_json(journal: &Journal) -> Value {
    json!({
        "journal": h(journal.to_bytes()),
        "chain": h(journal.chain),
        "start": journal.start,
        "count": journal.count,
        "root": h(journal.root),
        "frontier": h(journal.frontier),
        "tip": h(journal.tip),
        "work": dec(journal.work),
    })
}

fn leaf_json(leaf: &Leaf) -> Value {
    json!({
        "height": leaf.height,
        "hash": h(leaf.hash),
        "state": h(leaf.state),
        "work": dec(leaf.work),
        "digest": h(leaf.digest()),
    })
}

fn refused(f: &mut File, name: &str, section: &str, bytes: &[u8]) {
    f.vector(
        name,
        section,
        json!({"bytes": h(bytes)}),
        json!({"valid": false}),
    );
}

#[test]
fn statement() {
    let mut f = File::new("11-statement", "11-statement.md");
    works(&mut f);
    leaves(&mut f);
    trees(&mut f);
    journals(&mut f);
    batches(&mut f);
    proofs(&mut f);
    values(&mut f);
    f.check();
}

fn works(f: &mut File) {
    for (label, bits) in [
        ("mainnet-limit", 0x1d00_ffffu32),
        ("mainnet-block-170000", 0x1a05_db8b),
        ("mainnet-2024", 0x1703_5a8e),
        ("signet-limit", 0x1e03_77ae),
        ("signet-quarter", 0x1e00_ddeb),
        ("regtest", 0x207f_ffff),
        ("target-2-to-the-248", 0x2200_0001),
        ("target-beyond-256-bits", 0x2300_0001),
        ("target-2-to-the-32", 0x1f00_0001),
        ("target-2-to-the-24", 0x1e00_0001),
        ("shift-128", 0x1300_7fff),
        ("shift-136", 0x127f_ffff),
        ("shift-144", 0x117f_ffff),
        ("shift-144-overflows", 0x1100_0001),
        ("shift-152-saturates", 0x1000_0001),
        ("target-1", 0x0300_0001),
        ("exponent-2-mantissa-0x0100-is-used-as-it-is", 0x0200_0100),
        ("target-zero-by-the-shift", 0x0100_0001),
        ("mantissa-nonzero-byte-at-byte-33", 0x2300_ffff),
        ("mantissa-nonzero-byte-at-byte-32", 0x2200_ffff),
        ("mantissa-up-to-byte-31", 0x2100_ffff),
        ("sign-bit", 0x1d80_ffff),
        ("zero-mantissa", 0x1d00_0000),
        ("exponent-0", 0x0000_0001),
        ("all-ones", 0xffff_ffff),
    ] {
        let w = work(bits);
        let (e, m) = (bits >> 24, u128::from(bits & 0x00ff_ffff));
        let shift = 256 - 8 * (e as i32 - 3);
        if (0..128).contains(&shift) && w != 0 {
            assert_eq!(w, (1u128 << shift) / m, "{label}");
        }
        if shift >= 151 && w != 0 {
            assert_eq!(w, u128::MAX, "{label}");
        }
        f.vector(
            &format!("work/{label}"),
            "Work",
            json!({"bits": bits}),
            json!({"work": dec(w)}),
        );
    }
}

fn leaves(f: &mut File) {
    let s = "The chain program";
    for (label, leaf) in [
        (
            "block-0",
            Leaf {
                height: 0,
                hash: [1; 32],
                state: [2; 32],
                work: 0,
            },
        ),
        (
            "block-1000000",
            Leaf {
                height: 1_000_000,
                hash: [0xab; 32],
                state: [0xcd; 32],
                work: 0x0123_4567_89ab_cdef_0011_2233_4455_6677,
            },
        ),
        (
            "largest",
            Leaf {
                height: u32::MAX,
                hash: [0xff; 32],
                state: [0xff; 32],
                work: u128::MAX,
            },
        ),
    ] {
        let mut bytes = leaf.height.to_be_bytes().to_vec();
        bytes.extend(leaf.hash);
        bytes.extend(leaf.state);
        bytes.extend(leaf.work.to_be_bytes());
        assert_eq!(bytes.len(), 84);
        assert_eq!(leaf.digest(), tagged_hash("licash/chain/leaf", &[&bytes]));
        f.vector(
            &format!("leaf/{label}"),
            s,
            json!({
                "height": leaf.height,
                "hash": h(leaf.hash),
                "state": h(leaf.state),
                "work": dec(leaf.work),
            }),
            json!({"bytes": h(&bytes), "digest": h(leaf.digest())}),
        );
    }
}

fn trees(f: &mut File) {
    let s = "The chain program";
    let empty = empties();
    let siblings = path(&[], 0);
    assert_eq!(siblings, empty[..DEPTH]);
    assert_eq!(Tree::default().root(), empty[DEPTH]);
    f.vector(
        "tree/empty-subtrees",
        s,
        json!({"depth": DEPTH}),
        json!({"empty": hs(&empty)}),
    );

    let all = leaf_digests(8);
    for n in [1usize, 2, 3, 4, 5, 7, 8] {
        let leaves = &all[..n];
        let tree = tree_of(leaves);
        let nodes = frontier_nodes(leaves);
        assert_eq!(tree.root(), full_root(leaves));
        let mut expected = (n as u32).to_be_bytes().to_vec();
        for node in &nodes {
            expected.extend(node);
        }
        assert_eq!(tree_bytes(&tree), expected);
        let mut parts: Vec<&[u8]> = vec![&expected[..4]];
        parts.extend(nodes.iter().map(|n| &n[..]));
        assert_eq!(tree.digest(), tagged_hash("licash/chain/frontier", &parts));
        let tree_in = hs(leaves);
        f.vector(
            &format!("tree/leaves-{n}"),
            s,
            json!({"leaves": tree_in}),
            json!({
                "count": n,
                "root": h(tree.root()),
                "frontier": h(tree.digest()),
                "frontier_nodes": hs(&nodes),
                "tree": h(&expected),
            }),
        );
    }

    for (index, n) in [(0usize, 1usize), (2, 5), (4, 5), (6, 7)] {
        let leaves = &all[..n];
        let siblings = path(leaves, index);
        let root = tree_of(leaves).root();
        assert_eq!(root_of(&leaves[index], index as u32, &siblings), Some(root));
        f.vector(
            &format!("tree/opening-{index}-of-{n}"),
            s,
            json!({"leaves": hs(leaves), "index": index}),
            json!({"siblings": hs(&siblings), "root": h(root)}),
        );
    }

    let leaves = &all[..5];
    let mut siblings = path(leaves, 2);
    siblings.pop();
    assert_eq!(root_of(&leaves[2], 2, &siblings), None);
    f.vector(
        "tree/refuse/opening-of-31-siblings",
        s,
        json!({"leaf": h(leaves[2]), "index": 2, "siblings": hs(&siblings)}),
        json!({"valid": false}),
    );
    let mut wrong = path(leaves, 2);
    wrong[1][0] ^= 1;
    assert_ne!(root_of(&leaves[2], 2, &wrong), Some(tree_of(leaves).root()));
    f.vector(
        "tree/refuse/opening-with-a-wrong-sibling",
        s,
        json!({"leaf": h(leaves[2]), "index": 2, "siblings": hs(&wrong), "root": h(tree_of(leaves).root())}),
        json!({"valid": false}),
    );

    let mut bytes = tree_bytes(&tree_of(&all[..3]));
    bytes.truncate(bytes.len() - 1);
    assert!(Tree::read(&mut R(&bytes)).is_err());
    refused(f, "tree/refuse/frontier-truncated", s, &bytes);
}

fn journals(f: &mut File) {
    let s = "The chain program";
    for n in [0u8, 3] {
        let (start, hs_) = headers(n);
        let (b, leaves) = builder(&start, &hs_);
        let journal = b.journal(chain_id());
        let digests: Vec<Hash> = std::iter::once(Leaf {
            height: 0,
            hash: sha256d(start.header()),
            state: start.commitment(),
            work: 0,
        })
        .chain(leaves.iter().copied())
        .map(|l| l.digest())
        .collect();
        assert_eq!(journal.root, full_root(&digests));
        assert_eq!(journal.count as usize, digests.len());
        let mut parts = vec![(digests.len() as u32).to_be_bytes().to_vec()];
        parts.extend(frontier_nodes(&digests).iter().map(|n| n.to_vec()));
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        assert_eq!(
            journal.frontier,
            tagged_hash("licash/chain/frontier", &parts)
        );
        assert_eq!(journal.work, 2 * u128::from(n));
        assert_eq!(work(0x207f_ffff), 2);
        let bytes = journal.to_bytes();
        assert_eq!(bytes.len(), 152);
        assert_eq!(bytes.len(), JOURNAL_LEN);
        assert_eq!(Journal::from_bytes(&bytes), Some(journal.clone()));
        let mut after = start.clone();
        let mut states = Vec::new();
        for header in &hs_ {
            after.push(*header).unwrap();
            states.push(after.commitment());
        }
        for (leaf, state) in leaves.iter().zip(&states) {
            assert_eq!(&leaf.state, state);
        }
        assert_eq!(journal.tip, after.commitment());
        let mut output = journal_json(&journal);
        output["valid"] = json!(true);
        output["leaves"] = json!(leaves.iter().map(leaf_json).collect::<Vec<_>>());
        f.vector(
            &format!("journal/regtest-{}-blocks-after-the-start", n),
            s,
            json!({
                "chain": h(chain_id()),
                "checkpoint": h(start.to_bytes()),
                "headers": hs_.iter().map(h).collect::<Vec<_>>(),
            }),
            output,
        );
    }

    let (start, hs_) = headers(2);
    let (b, _) = builder(&start, &hs_);
    let journal = b.journal(chain_id());
    let read = |f: &mut File, name: &str, journal: &Journal| {
        let bytes = journal.to_bytes();
        let back = Journal::from_bytes(&bytes);
        let mut output = json!({"valid": back.is_some()});
        if let Some(back) = back {
            assert_eq!(&back, journal);
            output = journal_json(&back);
            output["valid"] = json!(true);
        }
        f.vector(name, s, json!({"bytes": h(&bytes)}), output);
    };
    let edge = Journal {
        start: u32::MAX,
        count: 1,
        ..journal.clone()
    };
    read(f, "journal/read/last-height-is-u32-max", &edge);
    let high = Journal {
        start: u32::MAX - 2,
        count: 3,
        work: u128::MAX,
        ..journal.clone()
    };
    read(f, "journal/read/largest-work", &high);
    let zero = Journal {
        count: 0,
        ..journal.clone()
    };
    assert!(Journal::from_bytes(&zero.to_bytes()).is_none());
    refused(f, "journal/refuse/count-0", s, &zero.to_bytes());
    let over = Journal {
        start: u32::MAX,
        count: 2,
        ..journal.clone()
    };
    assert!(Journal::from_bytes(&over.to_bytes()).is_none());
    refused(
        f,
        "journal/refuse/last-height-overflows",
        s,
        &over.to_bytes(),
    );
    let mut short = journal.to_bytes();
    short.pop();
    assert!(Journal::from_bytes(&short).is_none());
    refused(f, "journal/refuse/151-bytes", s, &short);
    let mut long = journal.to_bytes();
    long.push(0);
    assert!(Journal::from_bytes(&long).is_none());
    refused(f, "journal/refuse/153-bytes", s, &long);
}

fn resume_bytes(
    chain: &Hash,
    journal: &[u8],
    tip: &[u8],
    tree: &[u8],
    headers: &[Header],
) -> Vec<u8> {
    let mut w = W::default();
    w.put(chain);
    w.put(&[0]);
    w.bytes(journal);
    w.bytes(tip);
    w.put(tree);
    w.list(headers);
    w.0
}

fn batches(f: &mut File) {
    let s = "The chain program";
    let (start, hs_) = headers(4);
    let chain = chain_id();
    let ignore: &dyn Fn(&Hash, &[u8]) = &|_, _| {};

    let (whole, _) = builder(&start, &hs_);
    let whole = whole.journal(chain);

    let first = Batch {
        chain,
        from: Origin::Start(start.clone()),
        headers: hs_[..2].to_vec(),
    };
    let first_journal = extend(&first, ignore).unwrap();
    let bytes = first.to_bytes();
    let back = Batch::from_bytes(&bytes).unwrap();
    assert_eq!(back.to_bytes(), bytes);
    f.vector(
        "batch/start",
        s,
        json!({
            "chain": h(chain),
            "from": 1,
            "checkpoint": h(start.to_bytes()),
            "headers": hs_[..2].iter().map(h).collect::<Vec<_>>(),
        }),
        json!({"valid": true, "bytes": h(&bytes), "journal": h(first_journal.to_bytes())}),
    );

    let (b2, _) = builder(&start, &hs_[..2]);
    let (tip, tree) = (b2.tip().clone(), b2.tree().clone());
    let second = Batch {
        chain,
        from: Origin::Resume {
            journal: first_journal.clone(),
            tip: tip.clone(),
            tree: tree.clone(),
        },
        headers: hs_[2..].to_vec(),
    };
    let seen = RefCell::new(Vec::new());
    let verify = |id: &Hash, journal: &[u8]| seen.borrow_mut().push((*id, journal.to_vec()));
    let second_journal = extend(&second, &verify).unwrap();
    assert_eq!(second_journal, whole);
    assert_eq!(*seen.borrow(), vec![(chain, first_journal.to_bytes())]);
    let bytes = second.to_bytes();
    assert_eq!(Batch::from_bytes(&bytes).unwrap().to_bytes(), bytes);
    assert_eq!(
        bytes,
        resume_bytes(
            &chain,
            &first_journal.to_bytes(),
            &tip.to_bytes(),
            &tree_bytes(&tree),
            &hs_[2..]
        )
    );
    f.vector(
        "batch/resume",
        s,
        json!({
            "chain": h(chain),
            "from": 0,
            "journal": h(first_journal.to_bytes()),
            "tip": h(tip.to_bytes()),
            "tree": h(tree_bytes(&tree)),
            "headers": hs_[2..].iter().map(h).collect::<Vec<_>>(),
        }),
        json!({
            "valid": true,
            "bytes": h(&bytes),
            "journal": h(second_journal.to_bytes()),
            "verifies": h(first_journal.to_bytes()),
        }),
    );

    let decoded = |f: &mut File, name: &str, bytes: &[u8]| {
        assert!(Batch::from_bytes(bytes).is_err(), "{name}");
        refused(f, name, s, bytes);
    };
    let start_bytes = first.to_bytes();
    let mut flag = start_bytes.clone();
    flag[32] = 2;
    decoded(f, "batch/refuse/from-2", &flag);
    let mut cut = start_bytes.clone();
    cut.pop();
    decoded(f, "batch/refuse/truncated", &cut);
    let mut extra = start_bytes.clone();
    extra.push(0);
    decoded(f, "batch/refuse/trailing-byte", &extra);
    let mut count = start_bytes.clone();
    let at = count.len() - 2 * 80 - 4;
    count[at..at + 4].copy_from_slice(&3u32.to_be_bytes());
    decoded(f, "batch/refuse/header-count-above-the-bytes", &count);
    let mut bad_start = W::default();
    bad_start.put(&chain);
    bad_start.put(&[1]);
    bad_start.bytes(&start.to_bytes()[1..]);
    bad_start.list::<80>(&[]);
    decoded(f, "batch/refuse/start-is-not-a-checkpoint", &bad_start.0);

    let (journal_bytes, tip_bytes, tree_b) =
        (first_journal.to_bytes(), tip.to_bytes(), tree_bytes(&tree));
    decoded(
        f,
        "batch/refuse/journal-151-bytes",
        &resume_bytes(&chain, &journal_bytes[..151], &tip_bytes, &tree_b, &[]),
    );
    let zero = Journal {
        count: 0,
        ..first_journal.clone()
    };
    decoded(
        f,
        "batch/refuse/journal-count-0",
        &resume_bytes(&chain, &zero.to_bytes(), &tip_bytes, &tree_b, &[]),
    );
    decoded(
        f,
        "batch/refuse/tip-is-not-a-checkpoint",
        &resume_bytes(&chain, &journal_bytes, &[1, 2, 3, 4, 5], &tree_b, &[]),
    );
    decoded(
        f,
        "batch/refuse/tree-truncated",
        &resume_bytes(
            &chain,
            &journal_bytes,
            &tip_bytes,
            &tree_b[..tree_b.len() - 1],
            &[],
        ),
    );

    let refused_run = |f: &mut File, name: &str, batch: &Batch| {
        let bytes = batch.to_bytes();
        assert!(Batch::from_bytes(&bytes).is_ok(), "{name} decodes");
        assert!(extend(batch, ignore).is_err(), "{name}");
        refused(f, name, s, &bytes);
    };
    let resume = |journal: Journal, tip: Checkpoint, tree: Tree, headers: Vec<Header>| Batch {
        chain,
        from: Origin::Resume { journal, tip, tree },
        headers,
    };
    let rest = hs_[2..].to_vec();
    let mutate = |change: &dyn Fn(&mut Journal)| {
        let mut journal = first_journal.clone();
        change(&mut journal);
        resume(journal, tip.clone(), tree.clone(), rest.clone())
    };
    refused_run(
        f,
        "extend/refuse/journal-of-another-program",
        &mutate(&|j| j.chain = [0xee; 32]),
    );
    refused_run(
        f,
        "extend/refuse/tip-is-not-the-journals",
        &mutate(&|j| j.tip[0] ^= 1),
    );
    refused_run(
        f,
        "extend/refuse/frontier-is-not-the-journals",
        &mutate(&|j| j.frontier[0] ^= 1),
    );
    refused_run(
        f,
        "extend/refuse/root-is-not-the-journals",
        &mutate(&|j| j.root[0] ^= 1),
    );
    refused_run(
        f,
        "extend/refuse/count-is-not-the-trees",
        &mutate(&|j| j.count = 4),
    );
    refused_run(
        f,
        "extend/refuse/start-is-not-the-tips-height-less-count",
        &mutate(&|j| j.start += 1),
    );
    refused_run(
        f,
        "extend/refuse/work-overflows",
        &mutate(&|j| j.work = u128::MAX - 1),
    );
    let (one, _) = builder(&start, &hs_[..1]);
    refused_run(
        f,
        "extend/refuse/tip-of-an-earlier-block",
        &resume(
            first_journal.clone(),
            one.tip().clone(),
            tree.clone(),
            rest.clone(),
        ),
    );
    refused_run(
        f,
        "extend/refuse/header-not-on-the-tip",
        &resume(
            first_journal.clone(),
            tip.clone(),
            tree.clone(),
            vec![hs_[3]],
        ),
    );
    refused_run(
        f,
        "extend/refuse/start-with-a-header-not-on-the-start",
        &Batch {
            chain,
            from: Origin::Start(start.clone()),
            headers: vec![hs_[1]],
        },
    );
}

fn proofs(f: &mut File) {
    let s = "The chain proof";
    let (start, hs_) = headers(4);
    let mut lineage = Lineage::new(start.clone()).unwrap();
    for header in &hs_ {
        lineage.push(*header).unwrap();
    }
    let height = lineage.tip_height();
    let (journal, tip) = lineage.through(chain_id(), height).unwrap();
    let count = journal.count;

    let mut encoded = Vec::new();
    for at in [0u32, 3] {
        let opening = lineage.open(at, count).unwrap();
        let leaf = lineage.leaf(at).unwrap();
        assert_eq!(opening.leaf(), *leaf);
        assert_eq!(opening.path.len(), DEPTH);
        assert_eq!(
            root_of(&opening.leaf().digest(), at - journal.start, &opening.path),
            Some(journal.root)
        );
        let mut w = W::default();
        opening.write(&mut w);
        assert_eq!(w.0.len(), 4 + 32 + 16 + 80 + 32 * 32);
        assert_eq!(Opening::read(&mut R(&w.0)).unwrap(), opening);
        f.vector(
            &format!("opening/height-{at}"),
            s,
            json!({
                "journal": h(journal.to_bytes()),
                "checkpoint": h(start.to_bytes()),
                "headers": hs_.iter().map(h).collect::<Vec<_>>(),
                "height": at,
            }),
            json!({
                "bytes": h(&w.0),
                "leaf": leaf_json(leaf),
                "siblings": hs(&opening.path),
                "root": h(journal.root),
            }),
        );
        encoded.push((opening, w.0));
    }

    let proof = ChainProof {
        journal: journal.to_bytes(),
        tip: tip.to_bytes(),
        openings: encoded.iter().map(|(o, _)| o.clone()).collect(),
    };
    let mut w = W::default();
    proof.write(&mut w);
    let bytes = w.0;
    assert_eq!(ChainProof::read(&mut R(&bytes)).unwrap(), proof);
    f.vector(
        "chain-proof/two-openings",
        s,
        json!({
            "journal": h(&proof.journal),
            "tip": h(&proof.tip),
            "openings": encoded.iter().map(|(_, b)| h(b)).collect::<Vec<_>>(),
        }),
        json!({"valid": true, "bytes": h(&bytes)}),
    );

    let decoded = |f: &mut File, name: &str, bytes: &[u8]| {
        assert!(ChainProof::read(&mut R(bytes)).is_err(), "{name}");
        refused(f, name, s, bytes);
    };
    let at = 4 + proof.journal.len() + 4 + proof.tip.len();
    let mut many = bytes.clone();
    many[at..at + 4].copy_from_slice(&3u32.to_be_bytes());
    decoded(f, "chain-proof/refuse/count-above-the-bytes", &many);
    let mut cut = bytes.clone();
    cut.pop();
    decoded(f, "chain-proof/refuse/last-opening-truncated", &cut);
    let mut journal_long = bytes.clone();
    journal_long[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    decoded(
        f,
        "chain-proof/refuse/journal-longer-than-the-bytes",
        &journal_long,
    );

    let (opening, _) = &encoded[1];
    let mut wrong = opening.clone();
    wrong.path[0][0] ^= 1;
    assert_ne!(
        root_of(&wrong.leaf().digest(), 3, &wrong.path),
        Some(journal.root)
    );
    let mut w = W::default();
    wrong.write(&mut w);
    f.vector(
        "opening/refuse/path-does-not-fold-to-the-root",
        s,
        json!({"journal": h(journal.to_bytes()), "opening": h(&w.0)}),
        json!({"valid": false}),
    );
    let mut moved = opening.clone();
    moved.height = 2;
    assert_ne!(
        root_of(&moved.leaf().digest(), 2, &moved.path),
        Some(journal.root)
    );
    let mut w = W::default();
    moved.write(&mut w);
    f.vector(
        "opening/refuse/height-is-not-the-leafs",
        s,
        json!({"journal": h(journal.to_bytes()), "opening": h(&w.0)}),
        json!({"valid": false}),
    );
}

fn point(value: u64) -> Point {
    Point::from_projective(&crypto::generator_mul(&Scalar::from(value)))
}

fn party(value: u64) -> Party {
    let mut script = vec![0x51, 0x20];
    script.extend(point(value + 3).x_only());
    Party {
        funding: point(value).x_only(),
        payment: point(value + 1).x_only(),
        delayed: point(value + 2).x_only(),
        payout_script: script,
    }
}

fn base(checkpoint: Checkpoint, deposit_txid: u8, vout: u32, work_depth: u32) -> Base {
    let id = 21;
    let keys = RequestKeys::new(vec![[1; 20]; 10], vec![[2; 20]; 67]).unwrap();
    let mut deposit = [deposit_txid; 36];
    deposit[32..].copy_from_slice(&vout.to_le_bytes());
    let free = licash::recovery::reserve_free(id);
    let hub = IssuerKeys::from_seed(&std::array::from_fn(|i| i as u8), 0);
    Base::new(Parts {
        nonce: [7; 32],
        holder_wots: keys.digest(),
        funded: [1; 32],
        claim_key: point(19).x_only(),
        keyset: hub.keyset().clone(),
        deposit,
        cap: 128,
        parties: [party(23), party(29)],
        graph: GraphTerms {
            id,
            unit_sats: 1,
            bits: 21,
            low_bits: 9,
            deposit_units: 4,
            close_height: 10_000,
            reserve_alice: if free { 0 } else { 20_000 },
            reserve_hub: 100_000,
            to_self_delay: 6,
            commit_fee: 1_000,
            presign_fee: 1_000,
            dust: 330,
            delta: 6,
            delta_prime: 6,
            deadline_margin: 8,
            request_height: 800,
            response_window: 12,
            publication_window: 3,
            contest_window: 12,
            assert_window: (work_depth + 2) as _,
            challenge_window: 24,
            answer_window: 12,
        },
        recipe: Recipe {
            graph_version: 3,
            program: [11; 32],
            setup: [13; 32],
            instances: 4,
            kept: 2,
        },
        chain: ChainTerms {
            checkpoint,
            funding_depth: 1,
            work_depth,
            max_headers: 2_000,
        },
        limits: Limits {
            max_transaction_bytes: 100_000,
            max_publication_bytes: 64_000,
            max_authorizations: 128,
            max_source_inputs: 128,
        },
        fees: Fees {
            max_rate_sat_per_kvb: 10_000,
            opening_fee_quote: 3_000,
        },
        close: match free {
            true => Close {
                script: vec![],
                fee: 0,
            },
            false => Close {
                script: vec![0x51, 0x20, 3, 3, 3],
                fee: 1_000,
            },
        },
    })
    .unwrap()
}

fn values(f: &mut File) {
    let s = "Public values";
    let regtest = Checkpoint::genesis(ChainProfile::Core30DefaultRegtest).unwrap();
    let signet = Checkpoint::genesis(ChainProfile::Core30Signet).unwrap();
    let mainnet = Checkpoint::genesis(ChainProfile::Core30Mainnet).unwrap();
    for (label, checkpoint, txid, vout, depth) in [
        ("regtest-genesis", regtest, 0x31, 7, 6),
        ("signet-genesis", signet, 0x32, 0, 20),
        ("mainnet-genesis", mainnet, 0x33, 1, 100),
    ] {
        let base = base(checkpoint.clone(), txid, vout, depth);
        let bytes = base.to_bytes();
        assert_eq!(base.digest(), tagged_hash("licash/base/v8", &[&bytes]));
        let c = contract(&base);
        let d = tagged_hash("licash/hp/word", &[&base.digest()]);
        let header_hash = sha256d(checkpoint.header());
        let bits = u32::from_le_bytes(checkpoint.header()[72..76].try_into().unwrap());
        let w = u128::from(depth).saturating_mul(work(bits));
        let mut deposit = [txid; 36];
        deposit[32..].copy_from_slice(&vout.to_le_bytes());
        let hh = tagged_hash(
            "lichen/hp/contract",
            &[
                &deposit,
                &checkpoint.height().to_be_bytes(),
                &header_hash,
                &w.to_be_bytes(),
            ],
        );
        assert_eq!(c.c, C);
        assert_eq!(c.d, d);
        assert_eq!(c.work, w);
        assert_eq!(
            c.deposit,
            OutPoint {
                txid: [txid; 32],
                vout,
            }
        );
        assert_eq!(c.checkpoint.hash, header_hash);
        assert_eq!(c.digest(), hh);
        let journal = c.journal();
        assert_eq!(journal.len(), VALUES_LEN);
        assert_eq!(journal.len(), 68);
        assert_eq!(journal[..4], [0, 0, 0, 0]);
        assert_eq!(journal[4..36], d);
        assert_eq!(journal[36..], hh);
        f.vector(
            &format!("values/{label}"),
            s,
            json!({"base": h(&bytes), "work_depth": depth}),
            json!({
                "base_digest": h(base.digest()),
                "c": 0,
                "D": h(d),
                "deposit": h(deposit),
                "checkpoint_height": checkpoint.height(),
                "checkpoint_hash": h(header_hash),
                "work_per_block": dec(work(bits)),
                "W": dec(w),
                "H": h(hh),
                "journal": h(journal),
            }),
        );
    }

    let direct = Contract {
        c: 0,
        d: [0xd0; 32],
        deposit: OutPoint {
            txid: [0xaa; 32],
            vout: 0x0102_0304,
        },
        checkpoint: licash_statement::Checkpoint {
            height: 0x0a0b_0c0d,
            hash: [0xbb; 32],
        },
        work: (1u128 << 64) + 5,
        payout: Payout {
            bits: 21,
            low_bits: 9,
            rest: 0,
        },
        minimal_sizes: false,
    };
    let mut deposit = [0xaa; 36];
    deposit[32..].copy_from_slice(&0x0102_0304u32.to_le_bytes());
    let mut w = (1u128 << 64).to_be_bytes();
    w[15] = 5;
    let hh = tagged_hash(
        "lichen/hp/contract",
        &[&deposit, &0x0a0b_0c0du32.to_be_bytes(), &[0xbb; 32], &w],
    );
    assert_eq!(direct.digest(), hh);
    let journal = direct.journal();
    assert_eq!(journal[36..], hh);
    f.vector(
        "values/byte-orders",
        s,
        json!({
            "D": h([0xd0u8; 32]),
            "deposit": h(deposit),
            "checkpoint_height": 0x0a0b_0c0du32,
            "checkpoint_hash": h([0xbbu8; 32]),
            "W": dec(direct.work),
        }),
        json!({"H": h(hh), "journal": h(journal)}),
    );
}
