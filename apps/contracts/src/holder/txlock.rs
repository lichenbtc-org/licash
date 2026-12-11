//! The locks of a transaction's terms of her wallet's ([`TxWatch`]), read
//! on Bitcoin for a recovery to claim ([`licash_wallet::TxClaim`]).
//!
//! A recovery of a contract of graph 20 or later claims such a lock on the
//! branch its chain shows it owes: the Pay with its transaction `X`
//! included in its window, or by default once the chain reaches its expiry
//! at depth; the Refund with a transaction spending an input of `X`. Her
//! wallet cannot read blocks: [`collect`] reads those of the window from the
//! chain source, records what it finds, and says which locks it shows
//! the statement would owe, by its own rule ([`licash::chain::TxInclusion`],
//! [`licash::chain::Conflict`]). A contract of an earlier graph cannot read
//! such a lock: it is never shown for its claim.

use std::collections::BTreeSet;

use anyhow::{anyhow, ensure, Context as _, Result};
use bitcoin::hashes::Hash as _;
use licash::base::Base;
use licash::chain::{Chain as Headers, Checkpoint, Conflict, Inclusion, TxInclusion, TxReference};
use licash::recovery::Format;
use licash::spend::ProposalId;
use licash_wallet::{Transport, TxEvidence, TxWatch, Wallet};

use super::Chain;

/// The most bytes of a block whose transaction's inclusion is captured.
const MAX_BLOCK_BYTES: usize = 4_000_000;

/// The locks of `wallet`'s that a claim filed under `base` at `tip` may
/// name, shown: their evidence found on `chain` and recorded, or none of it
/// in their whole window and the chain at their expiry at depth. None
/// unless `base` is of a graph that reads transaction locks. The evidence
/// of a lock that no longer holds, as its block left the chain, is
/// forgotten.
pub async fn collect<T: Transport, C: Chain>(
    wallet: &Wallet<T>,
    chain: &C,
    base: &Base,
    tip: u32,
) -> Result<BTreeSet<ProposalId>> {
    let mut shown = BTreeSet::new();
    if !Format::of(base).tx() {
        return Ok(shown);
    }
    let parts = base.parts();
    let keyset = *parts.keyset.id();
    let from = parts.chain.checkpoint.height();
    let max = parts.limits.max_transaction_bytes as usize;
    for watch in wallet.tx_watches()? {
        if watch.claimed || watch.keyset != keyset {
            continue;
        }
        let Some(anchor) = watch.anchor.clone().filter(|a| a.height() >= from) else {
            continue;
        };
        let id = hex::encode(watch.id.as_bytes());
        let found = match find(chain, &watch, tip).await {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(lock = %id, "a transaction lock not read: {e:#}");
                continue;
            }
        };
        wallet.record_tx_evidence(&watch.id, found.as_ref())?;
        match owed(chain, &watch, &anchor, found.as_ref(), tip, max).await {
            Ok(true) => {
                shown.insert(watch.id);
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(lock = %id, "a transaction lock not filed: {e:#}"),
        }
    }
    Ok(shown)
}

/// Whether a claim of `watch`'s lock at `tip` showing `found`, the evidence
/// [`find`] returned, is owed by the statement's own rule: the evidence
/// verified on `chain` and buried at the lock's depth, or none of it and the
/// chain at the lock's expiry at depth.
pub(crate) async fn owed<C: Chain>(
    chain: &C,
    watch: &TxWatch,
    anchor: &Checkpoint,
    found: Option<&TxEvidence>,
    tip: u32,
    max: usize,
) -> Result<bool> {
    let ours = chain
        .checkpoint(anchor.height())
        .await
        .map_err(|e| anyhow!(e))?;
    ensure!(
        ours.commitment() == anchor.commitment(),
        "its anchor, block {}, is not of the chain",
        anchor.height()
    );
    let Some(evidence) = found else {
        let owed = watch.terms.expiry().saturating_add(watch.terms.depth());
        return Ok(tip >= owed);
    };
    // Through the block that buries it at its depth.
    let last = (evidence.height())
        .saturating_add(watch.terms.depth())
        .saturating_sub(1);
    if last > tip {
        return Ok(false);
    }
    let mut headers = Vec::new();
    for height in anchor.height() + 1..=last {
        let header = chain.header(height).await.map_err(|e| anyhow!(e))?;
        let bytes: [u8; 80] = (bitcoin::consensus::serialize(&header).try_into())
            .map_err(|_| anyhow!("a header of other than 80 bytes"))?;
        headers.push(bytes);
    }
    let count = headers.len();
    let headers = Headers::verify(ours, &anchor.commitment(), headers, count)?;
    match evidence {
        TxEvidence::Included(i) => i.verify(&headers, anchor, &watch.terms, max)?,
        TxEvidence::Conflicted(c) => c.verify(&headers, anchor, &watch.terms, max)?,
    }
    Ok(true)
}

/// What `chain` shows of `watch`'s lock in its window, up to `tip`: the
/// first block, above its start and below its expiry, holding its
/// transaction (included) or another spending one of its inputs
/// (conflicted). Her chain source serves whole blocks and no filter can
/// name the coins of another's transaction, so each block of the window is
/// read.
pub(crate) async fn find<C: Chain>(
    chain: &C,
    watch: &TxWatch,
    tip: u32,
) -> Result<Option<TxEvidence>> {
    let x: bitcoin::Transaction = bitcoin::consensus::deserialize(&watch.transaction)
        .context("a transaction lock's transaction")?;
    let xid = x.compute_txid();
    ensure!(
        xid.to_byte_array() == *watch.terms.txid(),
        "a transaction lock's transaction is not the terms'"
    );
    let last = tip.min(watch.terms.expiry().saturating_sub(1));
    for height in watch.terms.start().saturating_add(1)..=last {
        let hash = chain.hash(height).await.map_err(|e| anyhow!(e))?;
        let block = chain.block(&hash).await.map_err(|e| anyhow!(e))?;
        ensure!(
            block.block_hash() == hash && block.check_merkle_root(),
            "block {hash} does not match its header"
        );
        for (index, tx) in block.txdata.iter().enumerate().skip(1) {
            let txid = tx.compute_txid();
            let included = txid == xid;
            let spends = !included
                && (tx.input.iter()).any(|i| {
                    x.input
                        .iter()
                        .any(|s| s.previous_output == i.previous_output)
                });
            if !included && !spends {
                continue;
            }
            let reference = TxReference {
                height,
                block_hash: hash.to_byte_array(),
                txid: txid.to_byte_array(),
            };
            let inclusion = Inclusion::capture(
                &bitcoin::consensus::serialize(&block),
                index,
                MAX_BLOCK_BYTES,
            )?;
            return Ok(Some(match included {
                true => TxEvidence::Included(TxInclusion {
                    reference,
                    inclusion,
                }),
                false => TxEvidence::Conflicted(Conflict {
                    unsigned: watch.transaction.clone(),
                    reference,
                    inclusion,
                }),
            }));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use bitcoin::{
        absolute,
        block::{Header, Version},
        hashes::sha256d,
        pow::CompactTarget,
        transaction, Amount, Block, BlockHash, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid,
    };
    use k256::Scalar;
    use licash::amount::Msat;
    use licash::authorization::{Authorization, SignedProposal};
    use licash::claim::{Branch, Item, Source};
    use licash::crypto::{self, Point};
    use licash::note::{Derivation, HoldRoot, IssuerKeys};
    use licash::recovery::SourceWitness;
    use licash::request::Request;
    use licash::source::Certificate;
    use licash::spend::{ChainProfile, Output, Proposal, TimedLock, TxTerms};
    use licash_contract::opening::{Context, Holder, Opening};
    use licash_wallet::{LockClaim, TxClaim, TxWatch};

    use super::*;
    use crate::holder::recovery::{build_filing, owed_whole};
    use crate::testing;

    const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
    const START: u32 = 1;
    const EXPIRY: u32 = 10;
    const DEPTH: u32 = 2;

    fn point(value: u64) -> Point {
        Point::from_projective(&crypto::generator_mul(&Scalar::from(value)))
    }

    fn hold() -> HoldRoot {
        HoldRoot::from_seed(&[7; 32]).unwrap()
    }

    fn derive(root: u64, sats: u64, shared: u8, index: u32) -> Derivation {
        Derivation::derive(
            Msat::sats(sats),
            point(root),
            hold().public(),
            &[shared; 32],
            index,
        )
        .unwrap()
    }

    fn owner(root: u64, shared: u8, index: u32) -> Scalar {
        Scalar::from(root)
            + licash::note::derive_output(&point(root), &[shared; 32], index)
                .unwrap()
                .tweak
                .to_scalar()
                .unwrap()
    }

    fn spending(inputs: &[(u8, u32)], outputs: usize, tag: u8) -> Transaction {
        Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: inputs
                .iter()
                .map(|(txid, vout)| TxIn {
                    previous_output: OutPoint {
                        txid: Txid::from_byte_array([*txid; 32]),
                        vout: *vout,
                    },
                    ..Default::default()
                })
                .collect(),
            output: (0..outputs)
                .map(|i| TxOut {
                    value: Amount::from_sat(1_000 + i as u64),
                    script_pubkey: ScriptBuf::from_bytes(
                        [&[0x51, 0x20][..], &[tag; 32][..]].concat(),
                    ),
                })
                .collect(),
        }
    }

    /// A CoinJoin of 10 inputs and 13 outputs, and a conflict of the same
    /// size spending one of its inputs.
    fn coinjoin() -> Transaction {
        let inputs: Vec<_> = (1..=10).map(|n| (n, 0)).collect();
        spending(&inputs, 13, 50)
    }

    fn conflicting() -> Transaction {
        let mut inputs: Vec<_> = (21..=29).map(|n| (n, 0)).collect();
        inputs.push((10, 0));
        spending(&inputs, 13, 51)
    }

    fn unsigned(tx: &Transaction) -> Vec<u8> {
        let mut bare = tx.clone();
        bare.input.iter_mut().for_each(|i| i.witness.clear());
        bitcoin::consensus::serialize(&bare)
    }

    fn pair(a: &[u8; 32], b: &[u8; 32]) -> [u8; 32] {
        sha256d::Hash::hash(&[a.as_slice(), b.as_slice()].concat()).to_byte_array()
    }

    fn merkle(mut hashes: Vec<[u8; 32]>) -> [u8; 32] {
        while hashes.len() > 1 {
            if hashes.len() % 2 == 1 {
                hashes.push(*hashes.last().unwrap());
            }
            hashes = hashes.chunks(2).map(|p| pair(&p[0], &p[1])).collect();
        }
        hashes[0]
    }

    /// Regtest blocks 1 to `tip` on the genesis, each holding the
    /// transactions placed at its height, as the chain source serves them.
    struct World(Vec<Block>);

    fn world(placed: &[(u32, &Transaction)], tip: u32) -> World {
        let cp = Checkpoint::genesis(REGTEST).unwrap();
        let mut previous: Header = bitcoin::consensus::deserialize(cp.header()).unwrap();
        let mut blocks = vec![];
        for height in 1..=tip {
            let reserved = [7; 32];
            let mut txdata = vec![Transaction {
                version: transaction::Version::TWO,
                lock_time: absolute::LockTime::ZERO,
                input: vec![TxIn {
                    previous_output: OutPoint::null(),
                    script_sig: ScriptBuf::from_bytes(vec![1, height as u8, 0]),
                    witness: bitcoin::Witness::from_slice(&[reserved]),
                    ..Default::default()
                }],
                output: vec![TxOut {
                    value: Amount::from_sat(50_000),
                    script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
                }],
            }];
            txdata.extend(
                (placed.iter())
                    .filter(|(at, _)| *at == height)
                    .map(|(_, tx)| (*tx).clone()),
            );
            let mut wtxids: Vec<_> = txdata
                .iter()
                .map(|tx| tx.compute_wtxid().to_byte_array())
                .collect();
            wtxids[0] = [0; 32];
            let mut script = vec![0x6a, 0x24, 0xaa, 0x21, 0xa9, 0xed];
            script.extend(pair(&merkle(wtxids), &reserved));
            txdata[0].output.push(TxOut {
                value: Amount::ZERO,
                script_pubkey: ScriptBuf::from_bytes(script),
            });
            let mut block = Block {
                header: Header {
                    version: Version::from_consensus(4),
                    prev_blockhash: previous.block_hash(),
                    merkle_root: previous.merkle_root,
                    time: previous.time + 600,
                    bits: CompactTarget::from_consensus(0x207fffff),
                    nonce: 0,
                },
                txdata,
            };
            block.header.merkle_root = block.compute_merkle_root().unwrap();
            while block.header.validate_pow(block.header.target()).is_err() {
                block.header.nonce += 1;
            }
            previous = block.header;
            blocks.push(block);
        }
        World(blocks)
    }

    fn genesis() -> Checkpoint {
        Checkpoint::genesis(REGTEST).unwrap()
    }

    fn genesis_hash() -> BlockHash {
        let header: Header = bitcoin::consensus::deserialize(genesis().header()).unwrap();
        header.block_hash()
    }

    impl licash_wallet::Blocks for World {
        async fn height(&self) -> Result<u32, String> {
            Ok(self.0.len() as u32)
        }
        async fn hash(&self, height: u32) -> Result<BlockHash, String> {
            match height {
                0 => Ok(genesis_hash()),
                h => (self.0.get(h as usize - 1))
                    .map(Block::block_hash)
                    .ok_or_else(|| "no such block".into()),
            }
        }
        async fn filter(&self, _: &BlockHash) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }
        async fn block(&self, hash: &BlockHash) -> Result<Block, String> {
            (self.0.iter().find(|b| b.block_hash() == *hash))
                .cloned()
                .ok_or_else(|| "no such block".into())
        }
    }

    impl Chain for World {
        async fn checkpoint(&self, height: u32) -> Result<Checkpoint, String> {
            match height {
                0 => Ok(genesis()),
                _ => Err("only the genesis is asked".into()),
            }
        }
        async fn broadcast(&self, _: &Transaction) -> Result<(), String> {
            Err("not asked".into())
        }
    }

    fn issuer() -> &'static IssuerKeys {
        static KEYS: OnceLock<IssuerKeys> = OnceLock::new();
        KEYS.get_or_init(|| IssuerKeys::from_seed(&[7; 32], 0))
    }

    fn opening() -> Opening {
        let opening = opening_of(testing::opened_wide());
        assert!(licash::recovery::tx_locks(opening.base.parts().graph.id));
        opening
    }

    fn opening_of(saved: &testing::Opened) -> Opening {
        let ctx = Context {
            tip: 0,
            trust: crate::trust(REGTEST).unwrap(),
        };
        let opening = Holder::load(&saved.holder, &saved.seed, &ctx)
            .unwrap()
            .signed()
            .unwrap();
        assert_eq!(opening.base.parts().keyset.id(), issuer().keyset().id());
        opening
    }

    /// A lock of `X` paying three payees 5, 4 and 3 and the payer's change
    /// 2, refunding the payer 11, certified by the hub.
    struct Lock {
        signed: SignedProposal,
        cert: Certificate,
        pay: Vec<Derivation>,
        refund: Derivation,
    }

    fn lock(x: &Transaction) -> Lock {
        let keyset = issuer().keyset();
        let pay = vec![
            derive(41, 5, 61, 0),
            derive(43, 4, 62, 1),
            derive(47, 3, 63, 2),
            derive(53, 2, 64, 3),
        ];
        let refund = derive(53, 11, 65, 0);
        let input = derive(59, 14, 66, 0);
        let terms = TxTerms::new(
            REGTEST,
            genesis().commitment(),
            START,
            EXPIRY,
            DEPTH,
            x.compute_txid().to_byte_array(),
        )
        .unwrap();
        let out = |d: &Derivation| Output::from_derivation(keyset, d).unwrap();
        let timed = TimedLock::new(terms, vec![out(&refund)], Msat::ZERO).unwrap();
        let proposal = Proposal::new(
            keyset,
            vec![input.message().clone()],
            point(71),
            pay.iter().map(out).collect(),
            Msat::ZERO,
            Some(timed),
        )
        .unwrap();
        let signed =
            SignedProposal::sign(keyset, proposal, Authorization::Plain, &[owner(59, 66, 0)])
                .unwrap();
        let cert = Certificate::attest(issuer(), &signed).unwrap();
        Lock {
            signed,
            cert,
            pay,
            refund,
        }
    }

    impl Lock {
        fn id(&self) -> licash::spend::ProposalId {
            self.signed.proposal().id()
        }

        /// The claim of the payee at `position` of the pay branch (or the
        /// payer's refund), showing `evidence`.
        fn claim(
            &self,
            branch: Branch,
            position: usize,
            evidence: Option<TxEvidence>,
        ) -> LockClaim {
            let d = match branch {
                Branch::Pay => &self.pay[position],
                Branch::Refund => &self.refund,
            };
            let payer = branch == Branch::Refund;
            LockClaim {
                id: self.id(),
                branch,
                items: vec![Item::Pending {
                    message: d.message().clone(),
                    amount: d.amount(),
                    source: self.id(),
                    branch,
                    index: if payer { 0 } else { position as u32 },
                    blinding: d.blinding(),
                    preimage: None,
                }],
                source: Source::Admitted(self.cert.clone()),
                witness: match payer {
                    true => SourceWitness::Signed {
                        signed: self.signed.clone(),
                        notes: vec![],
                    },
                    false => SourceWitness::Certified {
                        proposal: self.signed.proposal().clone(),
                        signatures: self.signed.signatures().to_vec(),
                    },
                },
                keys: vec![(d.message().clone(), d.hold_key(&hold()).unwrap())],
                value: d.amount(),
                activation: None,
                tx: Some(TxClaim {
                    anchor: genesis(),
                    evidence,
                    payer,
                }),
            }
        }
    }

    fn watch(lock: &Lock, x: &Transaction) -> TxWatch {
        TxWatch {
            id: lock.id(),
            hub: "http://hub.example".to_owned(),
            value: Msat::sats(5),
            payer: false,
            keyset: *issuer().keyset().id(),
            terms: lock
                .signed
                .proposal()
                .lock()
                .unwrap()
                .terms()
                .tx()
                .unwrap()
                .clone(),
            transaction: unsigned(x),
            anchor: Some(genesis()),
            evidence: None,
            claimed: false,
        }
    }

    /// What her statement owes a claim of `claim` at `tip`: whole, or why
    /// not.
    async fn decided(
        world: &World,
        opening: &Opening,
        claim: LockClaim,
        tip: u32,
    ) -> Result<usize, String> {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            REGTEST,
            testing::Offline,
        )
        .unwrap();
        let amount = claim.value.sat_floor() as u32;
        let filing = build_filing(&wallet, opening, &[], &[], &[claim], amount)
            .map_err(|e| format!("{e:#}"))?;
        let request = Request {
            amount,
            claim_digest: *filing.publication().claim().digest(),
        };
        let filed = filing.to_bytes(Format::of(&opening.base));
        assert!(filed.len() <= opening.base.parts().limits.max_publication_bytes as usize);
        owed_whole(world, &opening.base, &request, &filed, tip)
            .await
            .unwrap()
            .map(|()| filed.len())
    }

    #[tokio::test]
    async fn a_payees_pay_is_owed_with_the_transaction_included_at_depth() {
        let (x, opening) = (coinjoin(), opening());
        let lock = lock(&x);
        let world = world(&[(4, &x)], 12);
        let w = watch(&lock, &x);
        let found = find(&world, &w, 5).await.unwrap().unwrap();
        assert!(matches!(&found, TxEvidence::Included(i) if i.reference.height == 4));
        // Not buried at its depth yet at block 4: not shown, nor owed.
        let max = opening.base.parts().limits.max_transaction_bytes as usize;
        assert!(!owed(&world, &w, &genesis(), Some(&found), 4, max)
            .await
            .unwrap());
        assert!(owed(&world, &w, &genesis(), Some(&found), 5, max)
            .await
            .unwrap());
        for position in 0..3 {
            let claim = lock.claim(Branch::Pay, position, Some(found.clone()));
            decided(&world, &opening, claim, 5).await.unwrap();
        }
        // The same claim without what it shows is owed nothing before the
        // lock expired at depth.
        let bare = lock.claim(Branch::Pay, 1, None);
        let why = decided(&world, &opening, bare, 5).await.unwrap_err();
        assert!(why.contains("owe"), "{why}");
    }

    #[tokio::test]
    async fn a_payees_pay_is_owed_by_default_once_the_chain_reaches_expiry_at_depth() {
        let (x, opening) = (coinjoin(), opening());
        let lock = lock(&x);
        // Nothing of it in its window.
        let world = world(&[], 14);
        let w = watch(&lock, &x);
        assert!(find(&world, &w, 14).await.unwrap().is_none());
        let max = opening.base.parts().limits.max_transaction_bytes as usize;
        let owed_at = EXPIRY + DEPTH;
        assert!(!owed(&world, &w, &genesis(), None, owed_at - 1, max)
            .await
            .unwrap());
        assert!(owed(&world, &w, &genesis(), None, owed_at, max)
            .await
            .unwrap());
        let claim = lock.claim(Branch::Pay, 0, None);
        decided(&world, &opening, claim.clone(), owed_at)
            .await
            .unwrap();
        let why = decided(&world, &opening, claim, owed_at - 1)
            .await
            .unwrap_err();
        assert!(why.contains("owe"), "{why}");
    }

    #[tokio::test]
    async fn a_payers_refund_is_owed_with_a_conflict_and_a_conflicted_pay_is_not_shown() {
        let (x, y, opening) = (coinjoin(), conflicting(), opening());
        let lock = lock(&x);
        let world = world(&[(4, &y)], 14);
        let w = watch(&lock, &x);
        let found = find(&world, &w, 14).await.unwrap().unwrap();
        assert!(matches!(&found, TxEvidence::Conflicted(c) if c.reference.height == 4));
        let max = opening.base.parts().limits.max_transaction_bytes as usize;
        assert!(owed(&world, &w, &genesis(), Some(&found), 5, max)
            .await
            .unwrap());
        let refund = lock.claim(Branch::Refund, 0, Some(found.clone()));
        let size = decided(&world, &opening, refund, 5).await.unwrap();
        // The conflict, the CoinJoin it names and a 3-payee lock: within
        // what a publication may hold.
        assert!(
            size < licash::recovery::MAX_PUBLICATION_BYTES,
            "{size} bytes"
        );
        // Never the Refund by expiry alone, nor the Pay with a conflict.
        let bare = lock.claim(Branch::Refund, 0, None);
        let why = decided(&world, &opening, bare, 14).await.unwrap_err();
        assert!(why.contains("owe"), "{why}");
        let pay = lock.claim(Branch::Pay, 0, Some(found));
        let why = decided(&world, &opening, pay, 14).await.unwrap_err();
        assert!(why.contains("transaction lock record"), "{why}");
    }

    /// A contract of an earlier graph reads no transaction lock: her
    /// holder shows none for its claim, and its statement owes one nothing.
    #[tokio::test]
    async fn a_contract_before_graph_20_is_shown_no_transaction_lock_and_owed_none() {
        let (x, earlier) = (coinjoin(), opening_of(testing::opened()));
        assert!(!licash::recovery::tx_locks(earlier.base.parts().graph.id));
        let lock = lock(&x);
        let world = world(&[], 14);
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            REGTEST,
            testing::Offline,
        )
        .unwrap();
        assert!(collect(&wallet, &world, &earlier.base, 14)
            .await
            .unwrap()
            .is_empty());
        let claim = lock.claim(Branch::Pay, 0, None);
        let why = decided(&world, &earlier, claim, 14).await.unwrap_err();
        assert!(why.contains("owe"), "{why}");
    }
}
