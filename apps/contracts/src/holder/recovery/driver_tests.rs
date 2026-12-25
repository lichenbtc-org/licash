//! Lifecycle tests after selection, on an explicit mock statement and a
//! synthetic chain. The real graph's signatures and amounts are retained.
use super::*;
use bitcoin::{block, hashes::Hash as _, Block, BlockHash, Network, ScriptBuf};
use licash::spend::ChainProfile;
use licash_contract::opening::{Hub, Trust};
use licash_wallet::{Blocks, Response as HttpResponse};
use lichen_contract::payout::Word;
use std::{collections::BTreeMap, sync::Mutex};

struct Offline;
thread_local! {
    /// The π2 and π3 the hub shows her of its assertion, if it does.
    static SHOWN: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
}
impl Transport for Offline {
    async fn request(&self, url: &str, _: Option<Vec<u8>>) -> Result<HttpResponse, String> {
        match SHOWN.with_borrow(Clone::clone) {
            Some(body) if url.ends_with("/proof") => Ok(HttpResponse { status: 200, body }),
            _ => Err("no network in a driver test".into()),
        }
    }
}
struct Ledger {
    blocks: Mutex<BTreeMap<u32, Block>>,
    sent: Mutex<Vec<Transaction>>,
    /// Told apart, the blocks of each branch.
    branch: std::sync::atomic::AtomicU32,
    /// A transaction the mempool's minimum refuses alone, as R's 1 sat/vB.
    below_minimum: Mutex<Option<Txid>>,
    /// Whether the chain takes packages, else each is sent in turn.
    packages: bool,
    /// The packages taken.
    packaged: Mutex<Vec<Vec<Transaction>>>,
    mempool: Mutex<Result<Option<Transaction>, String>>,
    advance_after_mempool: AtomicBool,
    /// Whether the chain source cannot look at pending requests at all, as
    /// the phone's light client: its `in_mempool` answers `Ok(None)`.
    cannot_look: AtomicBool,
}
impl Ledger {
    fn new() -> Self {
        Self {
            below_minimum: Mutex::new(None),
            packages: false,
            packaged: Mutex::new(vec![]),
            mempool: Mutex::new(Ok(None)),
            advance_after_mempool: AtomicBool::new(false),
            cannot_look: AtomicBool::new(false),
            blocks: Mutex::new(BTreeMap::from([(
                0,
                bitcoin::blockdata::constants::genesis_block(Network::Regtest),
            )])),
            sent: Mutex::new(vec![]),
            branch: Default::default(),
        }
    }
    /// The blocks above `height` replaced by none, for others to be mined.
    fn reorg(&self, height: u32) {
        self.blocks.lock().unwrap().retain(|&h, _| h <= height);
        self.branch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    fn mine(&self, tx: Option<Transaction>) -> u32 {
        let mut blocks = self.blocks.lock().unwrap();
        let (&height, previous) = blocks.last_key_value().unwrap();
        let tx = tx.unwrap_or(Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: vec![TxIn::default()],
            output: vec![TxOut {
                value: Amount::ZERO,
                script_pubkey: ScriptBuf::new(),
            }],
        });
        let mut next = Block {
            header: block::Header {
                prev_blockhash: previous.block_hash(),
                time: previous.header.time + 600,
                nonce: self.branch.load(std::sync::atomic::Ordering::SeqCst),
                ..previous.header
            },
            txdata: vec![tx],
        };
        next.header.merkle_root = next.compute_merkle_root().unwrap();
        blocks.insert(height + 1, next);
        height + 1
    }
    fn to(&self, height: u32) {
        while *self.blocks.lock().unwrap().last_key_value().unwrap().0 < height {
            self.mine(None);
        }
    }
    fn last(&self) -> Transaction {
        self.sent.lock().unwrap().last().unwrap().clone()
    }
}
impl Blocks for Ledger {
    async fn height(&self) -> Result<u32, String> {
        Ok(*self.blocks.lock().unwrap().last_key_value().unwrap().0)
    }
    async fn hash(&self, height: u32) -> Result<BlockHash, String> {
        self.blocks
            .lock()
            .unwrap()
            .get(&height)
            .map(Block::block_hash)
            .ok_or("no block".into())
    }
    async fn filter(&self, _: &BlockHash) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    async fn block(&self, hash: &BlockHash) -> Result<Block, String> {
        self.blocks
            .lock()
            .unwrap()
            .values()
            .find(|b| b.block_hash() == *hash)
            .cloned()
            .ok_or("no block".into())
    }
}
impl Chain for Ledger {
    async fn in_mempool(&self, txid: &Txid) -> Result<Option<bool>, String> {
        if self.cannot_look.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let answer = self
            .mempool
            .lock()
            .unwrap()
            .clone()
            .map(|seen| seen.map(|tx| tx.compute_txid() == *txid));
        if self.advance_after_mempool.swap(false, Ordering::SeqCst) {
            self.mine(None);
        }
        answer
    }
    async fn pending_transaction(&self, txid: &Txid) -> Result<Transaction, String> {
        self.mempool
            .lock()
            .unwrap()
            .clone()?
            .filter(|tx| tx.compute_txid() == *txid)
            .ok_or_else(|| "no pending transaction".into())
    }

    async fn checkpoint(&self, _: u32) -> Result<licash::chain::Checkpoint, String> {
        Err("selection already completed".into())
    }
    async fn broadcast(&self, tx: &Transaction) -> Result<(), String> {
        if self.below_minimum.lock().unwrap().as_ref() == Some(&tx.compute_txid()) {
            return Err("mempool min fee not met".into());
        }
        self.sent.lock().unwrap().push(tx.clone());
        Ok(())
    }
    async fn broadcast_package(&self, txs: &[Transaction]) -> Result<(), String> {
        if !self.packages {
            for tx in txs {
                self.broadcast(tx).await?;
            }
            return Ok(());
        }
        // One at a time, a package is judged as a whole: its parents'
        // rate is paid for by its child.
        self.packaged.lock().unwrap().push(txs.to_vec());
        self.sent.lock().unwrap().extend(txs.iter().cloned());
        Ok(())
    }
}

/// A contract opened, its hub's and her machines loaded, no recovery yet,
/// on a chain of its genesis alone.
struct World {
    dir: tempfile::TempDir,
    wallet: Wallet<Offline>,
    holder: Holder,
    hub: Hub,
    keys: HolderKeys,
    store: Store,
    chain: Ledger,
    id: [u8; 32],
}
impl World {
    fn new() -> Self {
        Self::of(crate::testing::opened())
    }
    /// A contract opened as `saved`.
    fn of(saved: &crate::testing::Opened) -> Self {
        use super::super::store::New;
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Offline,
        )
        .unwrap();
        assert_eq!(wallet.contract_secrets().seed, saved.seed);
        let ctx = Context {
            tip: 0,
            trust: Trust::mock(),
        };
        let holder = Holder::load(&saved.holder, &saved.seed, &ctx).unwrap();
        let hub = Hub::load(&saved.hub, &ctx).unwrap();
        let id = holder.id();
        let keys = HolderKeys::derive(&saved.seed, &id);
        let store = Store::open(&crate::testing::wallet_file(dir.path())).unwrap();
        let o = holder.signed().unwrap();
        let deposit = o.base.deposit_outpoint();
        store
            .insert(&New {
                id,
                hub: "http://hub.example",
                mock: true,
                deposit: OutPoint {
                    txid: Txid::from_byte_array(deposit.txid),
                    vout: deposit.index,
                },
                value: 60000,
                price: 23000,
                cap: o.base.parts().cap,
                assert_height: o.base.parts().graph.request_height,
                close_height: o.base.parts().graph.close_height,
                since: 0,
                state: &saved.holder,
            })
            .unwrap();
        Self {
            dir,
            wallet,
            holder,
            hub,
            keys,
            store,
            chain: Ledger::new(),
            id,
        }
    }
    /// Her publication, as it reads: its claim, then her fee coin.
    fn p(&self) -> Transaction {
        Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: vec![TxIn::default()],
            output: vec![
                TxOut {
                    value: Amount::ZERO,
                    script_pubkey: ScriptBuf::new(),
                },
                TxOut {
                    value: Amount::from_sat(20000),
                    script_pubkey: dispute::fee_script(&self.keys.party.payment).unwrap(),
                },
            ],
        }
    }
    /// Her request of 4096, in the genesis block, as the chain reads.
    fn r(&self) -> Transaction {
        let o = self.holder.signed().unwrap();
        o.request(&self.keys, 4096, &[22; 32]).unwrap()
    }
    /// Her recovery at `stage` with `state`, irrevocable.
    fn start(&self, stage: Stage, state: &State) {
        let bytes = state.encode();
        (self.store)
            .start_recovery(&self.id, FORMAT, stage.as_str(), &bytes)
            .unwrap();
        assert!(self
            .store
            .save_recovery(
                &self.id,
                (stage.as_str(), &bytes),
                stage.as_str(),
                true,
                &bytes
            )
            .unwrap());
    }
    fn state(&self) -> State {
        State::decode(&self.store.recovery(&self.id).unwrap().unwrap()).unwrap()
    }
    /// Her state edited by `edit`, at the stage it is at.
    fn edit(&self, edit: impl FnOnce(&mut State)) {
        let row = self.store.recovery(&self.id).unwrap().unwrap();
        let mut state = State::decode(&row).unwrap();
        edit(&mut state);
        assert!(self
            .store
            .save_recovery(
                &self.id,
                (&row.stage, &row.state),
                &row.stage,
                true,
                &state.encode()
            )
            .unwrap());
    }
    async fn advance(&self) -> Vec<Recovery> {
        let rate = FeeRate::from_sat_per_vb(2).unwrap();
        advance(
            &self.wallet,
            &self.chain,
            &self.dir.path().join("wallet.sqlite"),
            rate,
        )
        .await
        .unwrap()
    }
    fn tip(&self) -> u32 {
        *self
            .chain
            .blocks
            .lock()
            .unwrap()
            .last_key_value()
            .unwrap()
            .0
    }
}

mod slim;

/// `tx` with its first input's witness told apart from any made anew,
/// its txid the same.
fn marked(tx: &Transaction) -> Transaction {
    let mut tx = tx.clone();
    let mut items: Vec<Vec<u8>> = tx.input[0].witness.iter().map(<[u8]>::to_vec).collect();
    items.push(vec![0xee; 3]);
    tx.input[0].witness = Witness::from_slice(&items);
    tx
}

#[tokio::test]
async fn a_recovery_of_the_other_mode_is_left_with_its_reason_and_stops_no_other() {
    let w = World::new();
    let o = w.holder.signed().unwrap();
    let response = (w.hub.signed().unwrap())
        .respond(w.hub.keys(), 4096)
        .unwrap();
    let contest = o.contest(&w.keys).unwrap();
    let suite = licash_contract::suite(o.base.parts().graph.id).unwrap();
    let proof =
        lichen_babe::statement::mock_prove(suite, &licash_contract::graph::journal(&o.base));
    let assertion = (w.hub.signed().unwrap())
        .assert(w.hub.keys(), &proof)
        .unwrap();
    w.chain.mine(Some(response.clone()));
    w.chain.mine(Some(contest.clone()));
    w.start(
        Stage::Contested,
        &State {
            amount: 4096,
            reduced: Some(4096),
            r: Some(w.r()),
            r_height: Some(0),
            response: Some(response),
            response_height: Some(1),
            contest: Some(contest),
            contest_height: Some(2),
            p: Some(w.p()),
            from: Some(2),
            ..State::default()
        },
    );
    let theirs = super::super::tests::keep_other_mode(&w.store, "http://hub.example");
    (w.store)
        .start_recovery(
            &theirs,
            FORMAT,
            Stage::Claiming.as_str(),
            &State::default().encode(),
        )
        .unwrap();

    let file = w.dir.path().join("wallet.sqlite");
    let rate = FeeRate::from_sat_per_vb(2).unwrap();
    let needs = fee_needs(&w.wallet, &w.chain, &file, rate).await.unwrap();
    assert_eq!(needs.iter().map(|n| n.id).collect::<Vec<_>>(), [w.id]);

    w.chain.mine(Some(assertion));
    let error = || w.store.recovery(&theirs).unwrap().unwrap().error;
    for _ in 0..2 {
        assert_eq!(w.advance().await.len(), 2);
        let why = error().unwrap();
        assert!(why.contains("--contracts-experimental-bls12-381"), "{why}");
    }
    assert_eq!(w.state().verified, Some(false));
    let row = w.store.recovery(&theirs).unwrap().unwrap();
    assert_eq!(row.stage, Stage::Claiming.as_str());
}

/// Off regtest there is no other mode, and no recovery's contract is looked
/// up for one: a row of another contract the store cannot read stops none
/// there, as before the experiment.
#[test]
fn off_regtest_no_recovery_is_looked_up_for_its_mode() {
    let w = World::new();
    let theirs = super::super::tests::keep_other_mode(&w.store, "http://hub.example");
    rusqlite::Connection::open(w.dir.path().join("wallet.sqlite"))
        .unwrap()
        .execute("UPDATE contracts SET phase = 99 WHERE id = ?1", [theirs])
        .unwrap();
    assert!(w.store.list().is_err());
    for profile in ChainProfile::ALL {
        let left = left_to(&w.store, profile, &w.id);
        match profile == ChainProfile::Core30DefaultRegtest {
            true => assert!(left.is_err(), "{profile}"),
            false => assert_eq!(left.unwrap(), None, "{profile}"),
        }
    }
}

async fn lifecycle(amount: u32, answer: bool, reorged: bool) {
    lifecycle_of(crate::testing::opened(), amount, answer, reorged).await
}

/// The lifecycle of the contract `saved`, to her payout swept. Its `assert`
/// carries π1 alone, so nothing of it proves on chain: it is challenged
/// after the hub shows no proof of it. Of the slim graph, whose `assert`
/// signs π1 with a Winternitz key, no coin of hers is asked of her notes.
async fn lifecycle_of(saved: &crate::testing::Opened, amount: u32, answer: bool, reorged: bool) {
    let w = World::of(saved);
    let slim = licash::recovery::reserve_free(w.holder.signed().unwrap().base.parts().graph.id);
    let World {
        dir,
        wallet,
        holder,
        hub,
        keys: _,
        store,
        chain,
        id,
    } = &w;
    let id = *id;
    let o = holder.signed().unwrap();
    let ho = hub.signed().unwrap();
    let response = ho.respond(hub.keys(), amount).unwrap();
    let contest = o.contest(&w.keys).unwrap();
    let suite = licash_contract::suite(o.base.parts().graph.id).unwrap();
    let proof =
        lichen_babe::statement::mock_prove(suite, &licash_contract::graph::journal(&o.base));
    let assertion = ho.assert(hub.keys(), &proof).unwrap();
    chain.mine(Some(response.clone()));
    // She contested: only a contested response is proven.
    chain.mine(Some(contest.clone()));
    let state = State {
        amount: 4096,
        reduced: Some(amount),
        r: Some(w.r()),
        r_height: Some(0),
        response: Some(response),
        response_height: Some(1),
        contest: Some(contest),
        contest_height: Some(2),
        p: Some(w.p()),
        from: Some(2),
        ..State::default()
    };
    w.start(Stage::Contested, &state);
    // A fee payout awaited, of no payout of the wallet's: nothing waits on
    // it, the stage and the rest of the state as they were.
    expect_fee(
        &dir.path().join("wallet.sqlite"),
        &id,
        FeeFor::Challenge,
        "cd",
    )
    .unwrap();
    let row = store.recovery(&id).unwrap().unwrap();
    assert_eq!(row.stage, Stage::Contested.as_str());
    let expected = State::decode(&row).unwrap();
    assert_eq!(expected.challenge_payout.as_deref(), Some("cd"));
    assert_eq!(expected.fee_payout, None);
    assert_eq!(expected.r, state.r);
    let rate = FeeRate::from_sat_per_vb(2).unwrap();
    let needs = fee_needs(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
        .await
        .unwrap();
    // No coin of hers for a challenge, none under way: one to pay out, of
    // twice the challenge's fee at 2 sat/vB less what it pays itself, as
    // the hub's reserve alone makes its stake more.
    // (From the slim graph her coins pay, and were asked for as she forced
    // the close: nothing is paid out of her notes.)
    let expected = match slim {
        true => vec![],
        false => vec![FeeNeed {
            id,
            purpose: FeeFor::Challenge,
            amount: Amount::from_sat(64_000),
            by: None,
        }],
    };
    assert_eq!(needs, expected);
    assert_eq!(
        challenge_reserve(lichen_babe::Suite::Bn254, rate, None),
        Amount::from_sat(64_000)
    );
    let mined = assertion.clone();
    let asserted_at = chain.mine(Some(mined.clone()));
    let mut progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
        .await
        .unwrap();
    let mut observed = State::decode(&store.recovery(&id).unwrap().unwrap()).unwrap();
    assert_eq!(observed.verified, Some(false));
    if progressed[0].stage == Stage::Asserted {
        // Offline the hub shows her no π2 and π3: she waits half her time,
        // then challenges (at once, if her time is short).

        let g = &o.base.parts().graph;
        let delay = blocks(presign(&o.set, "success").unwrap().tx.input[0].sequence).unwrap();
        let by = (asserted_at + delay - 1).saturating_sub(g.deadline_margin);
        chain.to(asserted_at + by.saturating_sub(asserted_at) / 2);
        progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
            .await
            .unwrap();
        observed = State::decode(&store.recovery(&id).unwrap().unwrap()).unwrap();
    }
    assert_eq!(progressed[0].stage, Stage::Challenging, "{progressed:?}");
    let pinned = observed.assertion.clone();
    advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
        .await
        .unwrap();
    assert_eq!(
        State::decode(&store.recovery(&id).unwrap().unwrap())
            .unwrap()
            .assertion,
        pinned,
        "retry must not select a different assertion or amount"
    );
    let paid_at = {
        let challenge = observed_challenge(store, &id);
        let mut challenged_at = chain.mine(Some(challenge.clone()));
        let progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
            .await
            .unwrap();
        assert_eq!(progressed[0].stage, Stage::Challenged, "{progressed:?}");
        if reorged {
            // The assertion's block and her challenge's replaced, the
            // assertion in a later one: her challenge the same again,
            // nothing revealed anew.
            // Told apart from one made anew: kept, not made again.
            w.edit(|s| s.challenge = Some(marked(&challenge)));
            let tip = w.tip();
            chain.reorg(asserted_at - 1);
            chain.mine(None);
            chain.mine(Some(mined.clone()));
            chain.to(tip);
            let progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
                .await
                .unwrap();
            assert_eq!(progressed[0].stage, Stage::Challenging, "{progressed:?}");
            assert_eq!(observed_challenge(store, &id), marked(&challenge));
            challenged_at = chain.mine(Some(challenge.clone()));
            let progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
                .await
                .unwrap();
            assert_eq!(progressed[0].stage, Stage::Challenged, "{progressed:?}");
        }
        if answer {
            // Pi2/Pi3 are not signed. Even if a miner alters them, the hub
            // retains its original proof and can answer the challenge.
            let i = ho.kept[0];
            let bytes = holder.instance(i).unwrap();
            let tx = ho
                // Of π1 alone, the proof is the hub's own, not the chain's.
                .answer(&assertion, Some(proof.clone()), &challenge, i, &bytes)
                .unwrap()
                .unwrap();
            chain.mine(Some(tx))
        } else {
            let delay = blocks(presign(&o.set, "failure").unwrap().tx.input[0].sequence).unwrap();
            chain.to(challenged_at + delay - 1);
            let progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
                .await
                .unwrap();
            assert_eq!(progressed[0].stage, Stage::TimingOut, "{progressed:?}");
            chain.mine(Some(chain.last()))
        }
    };
    let progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
        .await
        .unwrap();
    if progressed[0].stage != Stage::Sweeping {
        assert!(
            matches!(progressed[0].stage, Stage::Paid | Stage::TimedOut),
            "{progressed:?}"
        );
        chain.to(progressed[0]
            .next_at
            .unwrap_or(paid_at + 6)
            .saturating_sub(1));
        let progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
            .await
            .unwrap();
        assert_eq!(progressed[0].stage, Stage::Sweeping, "{progressed:?}");
    }
    let sweep = chain.last();
    if reorged {
        // The payout's block replaced, the payout in a later one: found
        // there again, and the same sweep posted.
        let pinned = w.state();
        assert_eq!(pinned.sweep.as_ref(), Some(&sweep));
        let payout = pinned.payout.clone().unwrap();
        // Told apart from one made anew: kept, not made again.
        w.edit(|s| s.sweep = Some(marked(&sweep)));
        let tip = w.tip();
        chain.reorg(paid_at - 1);
        chain.mine(None);
        let again = chain.mine(Some(payout.clone()));
        // As long as the chain she saw, at least: no sign till then.
        chain.to(tip);
        let mut progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
            .await
            .unwrap();
        let state = State::decode(&store.recovery(&id).unwrap().unwrap()).unwrap();
        assert_eq!(state.payout_height, Some(again), "{progressed:?}");
        assert_eq!(state.payout, Some(payout));
        if progressed[0].stage != Stage::Sweeping {
            chain.to(progressed[0].next_at.unwrap() - 1);
            progressed = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
                .await
                .unwrap();
        }
        assert_eq!(progressed[0].stage, Stage::Sweeping, "{progressed:?}");
        assert_eq!(chain.last(), marked(&sweep));
        assert_eq!(w.state().sweep, Some(marked(&sweep)));
    }
    assert!(sweep.output[0].value >= sweep.output[0].script_pubkey.minimal_non_dust());
    let received = sweep.output[0].value.to_sat();
    chain.mine(Some(sweep));
    let done = advance(wallet, chain, &dir.path().join("wallet.sqlite"), rate)
        .await
        .unwrap();
    assert_eq!(done[0].stage, Stage::Done, "{done:?}");
    assert_eq!(done[0].corrected, Some(amount as u64));
    assert_eq!(done[0].received, Some(received));
    assert_eq!(done[0].claimed, 4096);
    assert_eq!(
        State::decode(&store.recovery(&id).unwrap().unwrap())
            .unwrap()
            .reduced,
        Some(amount)
    );
}

/// The hub's assertion of `statement` (hers if none) in a contract of
/// graph `graph`, contested and mined, the π2 and π3 of its proof shown her:
/// the world at half the time she has to challenge it, and that proof.
async fn asserted_and_shown(
    graph: u32,
    statement: Option<&[u8]>,
) -> (World, Transaction, lichen_babe::statement::Proof, u32) {
    let saved = crate::testing::build_for(graph, crate::testing::opened().seed);
    let w = World::of(&saved);
    let o = w.holder.signed().unwrap();
    let ho = w.hub.signed().unwrap();
    let journal = licash_contract::graph::journal(&o.base);
    let proof = lichen_babe::statement::mock_prove(
        licash_contract::suite(graph).unwrap(),
        statement.unwrap_or(&journal),
    );
    let (pi2, pi3) = lichen_babe::statement::pi23_to_bytes(&proof);
    SHOWN.set(Some([pi2, pi3].concat()));
    let response = ho.respond(w.hub.keys(), 4096).unwrap();
    let contest = o.contest(&w.keys).unwrap();
    let assertion = ho.assert(w.hub.keys(), &proof).unwrap();
    w.chain.mine(Some(response.clone()));
    w.chain.mine(Some(contest.clone()));
    w.start(
        Stage::Contested,
        &State {
            amount: 4096,
            reduced: Some(4096),
            r: Some(w.r()),
            r_height: Some(0),
            response: Some(response),
            response_height: Some(1),
            contest: Some(contest),
            contest_height: Some(2),
            p: Some(w.p()),
            from: Some(2),
            ..State::default()
        },
    );
    let asserted_at = w.chain.mine(Some(assertion.clone()));
    w.advance().await;
    let delay = blocks(presign(&o.set, "success").unwrap().tx.input[0].sequence).unwrap();
    let by = (asserted_at + delay - 1).saturating_sub(o.base.parts().graph.deadline_margin);
    w.chain.to(asserted_at + by.saturating_sub(asserted_at) / 2);
    w.advance().await;
    (w, assertion, proof, asserted_at)
}

#[tokio::test]
async fn an_assertion_the_shown_pair_proves_is_left_alone_on_each_curve() {
    for graph in [
        licash::recovery::SIGNED_INPUTS_FROM,
        licash_contract::BLS12_381_GRAPH,
    ] {
        let (w, ..) = asserted_and_shown(graph, None).await;
        let state = w.state();
        assert_eq!(state.verified, Some(true), "{graph}");
        assert!(state.challenge.is_none(), "{graph}");
        let row = w.store.recovery(&w.id).unwrap().unwrap();
        assert_eq!(row.stage, Stage::Asserted.as_str(), "{graph}");
    }
}

/// Of another statement, she challenges it, and the hub's kept instance
/// decrypts nothing to answer with: her claim is paid at the timeout.
#[tokio::test]
async fn an_assertion_of_another_statement_is_challenged_on_each_curve() {
    for graph in [
        licash::recovery::SIGNED_INPUTS_FROM,
        licash_contract::BLS12_381_GRAPH,
    ] {
        let (w, assertion, proof, _) = asserted_and_shown(graph, Some(b"another")).await;
        assert_eq!(w.state().verified, Some(false), "{graph}");
        let challenge = observed_challenge(&w.store, &w.id);
        let challenged_at = w.chain.mine(Some(challenge.clone()));
        assert_eq!(w.advance().await[0].stage, Stage::Challenged, "{graph}");
        let ho = w.hub.signed().unwrap();
        for &i in &ho.kept {
            let bytes = w.holder.instance(i).unwrap();
            let e = ho
                .answer(&assertion, Some(proof.clone()), &challenge, i, &bytes)
                .unwrap_err();
            assert!(e.to_string().contains("doesn't answer"), "{graph}: {e}");
        }
        let o = w.holder.signed().unwrap();
        let delay = blocks(presign(&o.set, "failure").unwrap().tx.input[0].sequence).unwrap();
        w.chain.to(challenged_at + delay - 1);
        assert_eq!(w.advance().await[0].stage, Stage::TimingOut, "{graph}");
    }
}

/// As [`a_retained_hub_receipt_answers_a_challenge_and_collects`], of the
/// graph on BLS12-381: a valid assertion challenged, the hub answering with
/// a kept instance.
#[tokio::test]
async fn a_bls12_381_challenge_is_answered_and_collects() {
    let seed = crate::testing::opened().seed;
    let saved = crate::testing::build_for(licash_contract::BLS12_381_GRAPH, seed);
    lifecycle_of(&saved, 4096, true, false).await
}

/// Her timeout in a block, then that block replaced by one of the hub's
/// answer: followed as answered, her payout forgotten.
#[tokio::test]
async fn a_timeout_a_reorganization_swaps_for_the_hubs_answer_is_followed_as_answered() {
    let w = World::new();
    let o = w.holder.signed().unwrap();
    let ho = w.hub.signed().unwrap();
    let response = ho.respond(w.hub.keys(), 4096).unwrap();
    w.start(
        Stage::Requested,
        &State {
            amount: 4096,
            r: Some(w.r()),
            r_height: Some(0),
            p: Some(w.p()),
            p_height: Some(0),
            from: Some(0),
            ..State::default()
        },
    );
    let delay = blocks(presign(&o.set, "request_timeout").unwrap().tx.input[0].sequence).unwrap();
    w.chain.to(delay - 1);
    let progressed = w.advance().await;
    assert_eq!(progressed[0].stage, Stage::TimingOut, "{progressed:?}");
    let paid_at = w.chain.mine(Some(w.chain.last()));
    let progressed = w.advance().await;
    assert_eq!(progressed[0].stage, Stage::TimedOut, "{progressed:?}");
    let tip = w.tip() + 1;
    w.chain.reorg(paid_at - 1);
    w.chain.mine(Some(response.clone()));
    w.chain.to(tip);
    let progressed = w.advance().await;
    // Offline she cannot check what it responded on, and her window gone
    // she contests it.
    assert_eq!(progressed[0].stage, Stage::Contesting, "{progressed:?}");
    let state = w.state();
    assert_eq!((state.payout, state.payout_name), (None, None));
    assert_eq!(state.response_height, Some(paid_at));
    assert_eq!(state.response, Some(response));
}

/// Her recovery just published (R in no block), with `c` her commitment
/// if any, on a chain that refuses R alone for the mempool's minimum:
/// advanced once, what was sent.
async fn published_below_minimum(
    packages: bool,
    c: Option<Transaction>,
) -> (World, Vec<Recovery>, Transaction) {
    let mut w = World::new();
    w.chain.packages = packages;
    let r = w.r();
    *w.chain.below_minimum.lock().unwrap() = Some(r.compute_txid());
    let mut p = w.p();
    p.input[0].previous_output = OutPoint {
        txid: r.compute_txid(),
        vout: 2,
    };
    let o = w.holder.signed().unwrap();
    let filing = slim::one_note_filing(&o, 4096).to_bytes(Format::of(&o.base));
    w.start(
        Stage::Published,
        &State {
            amount: 4096,
            filing: Some(hex::encode(filing)),
            r: Some(r),
            p: Some(p.clone()),
            c,
            prevouts: vec![TxOut {
                value: Amount::from_sat(50000),
                script_pubkey: ScriptBuf::new(),
            }],
            ..State::default()
        },
    );
    let progressed = w.advance().await;
    (w, progressed, p)
}

/// R presigned at 1 sat/vB falls below a node's mempool minimum alone, and
/// P, a child of it paying for both, then lacks its parent: sent as one
/// package, in order, R, her commitment, P.
#[tokio::test]
async fn a_request_below_the_mempools_minimum_goes_with_its_publication_as_a_package() {
    for c in [None, Some(marked(&World::new().r()))] {
        let (w, progressed, p) = published_below_minimum(true, c.clone()).await;
        let r = w.r();
        let mut expected = vec![r];
        expected.extend(c);
        expected.push(p);
        assert_eq!(*w.chain.packaged.lock().unwrap(), vec![expected.clone()]);
        assert_eq!(*w.chain.sent.lock().unwrap(), expected);
        assert_eq!(progressed[0].error, None, "{progressed:?}");
    }
}

/// R in a block, her commitment and her publication, its child, in none:
/// sent as one package, the commitment first.
#[tokio::test]
async fn a_commitment_and_its_publication_after_a_confirmed_request_go_as_a_package() {
    let mut w = World::new();
    w.chain.packages = true;
    let c = marked(&w.r());
    let p = w.p();
    w.start(
        Stage::Published,
        &State {
            amount: 4096,
            r: Some(w.r()),
            r_height: Some(0),
            p: Some(p.clone()),
            c: Some(c.clone()),
            prevouts: vec![TxOut {
                value: Amount::from_sat(50000),
                script_pubkey: ScriptBuf::new(),
            }],
            from: Some(0),
            ..State::default()
        },
    );
    let progressed = w.advance().await;
    assert_eq!(*w.chain.packaged.lock().unwrap(), vec![vec![c, p]]);
    assert_eq!(progressed[0].error, None, "{progressed:?}");
}

/// A manual forced close is told how many blocks it has to the request
/// deadline and whether it is past her margin, and refused nothing for it.
#[tokio::test]
async fn a_forced_close_is_told_its_margin_to_the_request_deadline() {
    let w = World::new();
    let deadline = w.holder.signed().unwrap().base.parts().graph.request_height;
    let file = w.dir.path().join("wallet.sqlite");
    let (wallet, chain, file, id) = (&w.wallet, &w.chain, &file, &w.id);
    let margin = |exit_margin| async move {
        request_margin(wallet, chain, file, id, exit_margin)
            .await
            .unwrap()
    };
    // A margin of none: past only after the hub's window and a timeout's
    // slack before the deadline.
    let early = margin(0).await;
    assert_eq!((early.deadline, early.left), (deadline, deadline));
    assert!(!early.past && early.safe_by.is_some_and(|by| by < deadline));
    // One longer than the contract: never fits, past at once, and more
    // time left all the same.
    let long = margin(deadline).await;
    assert_eq!((long.safe_by, long.past, long.left), (None, true, deadline));
    // The tip past the margin, not past the deadline.
    w.chain.to(early.safe_by.unwrap() + 1);
    let late = margin(0).await;
    assert!(late.past && late.left > 0 && late.left < early.left);
}

/// A chain that takes no package gets each in turn as ever: R's refusal
/// told, the rest still sent.
#[tokio::test]
async fn without_packages_a_request_and_its_publication_are_sent_each_in_turn() {
    let (w, progressed, p) = published_below_minimum(false, None).await;
    assert!(w.chain.packaged.lock().unwrap().is_empty());
    assert_eq!(*w.chain.sent.lock().unwrap(), vec![p]);
    let error = progressed[0].error.as_deref().unwrap();
    assert!(error.contains("mempool min fee not met"), "{error}");
}

/// The hub's response in a block and its disclosure in the next, her
/// verdict that it is borne out made on them: that next block replaced by
/// one with no disclosure, the verdict is made again, and she contests
/// before her deadline. (Kept, she waited out her window and let the
/// hub's terminal pay a response nothing bore out.)
#[tokio::test]
async fn a_disclosure_a_reorganization_takes_alone_is_checked_again_and_the_response_contested() {
    let w = World::new();
    let o = w.holder.signed().unwrap();
    let ho = w.hub.signed().unwrap();
    let response = ho.respond(w.hub.keys(), 4096).unwrap();
    let h = w.chain.mine(Some(response.clone()));
    let disclosure = Transaction {
        version: bitcoin::transaction::Version::TWO,
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: response.compute_txid(),
                vout: 2,
            },
            ..Default::default()
        }],
        output: vec![TxOut {
            value: Amount::ZERO,
            script_pubkey: ScriptBuf::new(),
        }],
    };
    w.chain.mine(Some(disclosure));
    let delay = blocks(presign(&o.set, "respond_timeout").unwrap().tx.input[0].sequence).unwrap();
    let due = h + delay;
    let by = due - 1 - o.base.parts().graph.deadline_margin;
    w.start(
        Stage::Answered,
        &State {
            amount: 4096,
            reduced: Some(4096),
            r: Some(w.r()),
            r_height: Some(0),
            response: Some(response),
            response_height: Some(h),
            deadline: Some(due),
            accepted: Some(true),
            p: Some(w.p()),
            p_height: Some(0),
            from: Some(h),
            ..State::default()
        },
    );
    let progressed = w.advance().await;
    assert_eq!(progressed[0].stage, Stage::Answered, "{progressed:?}");
    assert_eq!(w.state().accepted, Some(true));
    // Her check borne out, nothing of hers is due before her terminal.
    w.chain.to(by - 1);
    let progressed = w.advance().await;
    assert_eq!(progressed[0].stage, Stage::Answered, "{progressed:?}");
    assert_eq!(w.state().accepted, Some(true));
    // The disclosure's block replaced, the response's staying.
    let tip = w.tip();
    w.chain.reorg(h);
    w.chain.to(tip);
    let progressed = w.advance().await;
    assert_eq!(progressed[0].stage, Stage::Contesting, "{progressed:?}");
    let state = w.state();
    assert_eq!(state.accepted, Some(false));
    assert_eq!(state.response_height, Some(h));
    assert!(state.contest.is_some());
}

/// A reorganization deeper than her scan looks back puts the hub's
/// assertion below where she scanned to, her request's answer standing:
/// found all the same.
#[tokio::test]
async fn an_assertion_a_reorganization_puts_below_her_scan_is_found() {
    let w = World::new();
    let o = w.holder.signed().unwrap();
    let ho = w.hub.signed().unwrap();
    let response = ho.respond(w.hub.keys(), 4096).unwrap();
    let contest = o.contest(&w.keys).unwrap();
    let proof = lichen_babe::statement::mock_prove(
        lichen_babe::Suite::Bn254,
        &licash_contract::graph::journal(&o.base),
    );
    let assertion = ho.assert(w.hub.keys(), &proof).unwrap();
    w.chain.mine(Some(response.clone()));
    w.chain.mine(Some(contest.clone()));
    w.start(
        Stage::Contested,
        &State {
            amount: 4096,
            reduced: Some(4096),
            r: Some(w.r()),
            r_height: Some(0),
            response: Some(response),
            response_height: Some(1),
            contest: Some(contest),
            contest_height: Some(2),
            p: Some(w.p()),
            from: Some(2),
            ..State::default()
        },
    );
    assert_eq!(w.advance().await[0].stage, Stage::Contested);
    // As far as she waits for it, her contest's timeout not yet due.
    let due = 2 + blocks(presign(&o.set, "contest_timeout").unwrap().tx.input[0].sequence).unwrap();
    let tip = due - 2;
    assert!(tip > 3 + OVERLAP + 1, "a timeout of {due} leaves no room");
    w.chain.to(tip);
    assert_eq!(w.advance().await[0].stage, Stage::Contested);
    assert!(
        w.state().from > Some(3 + OVERLAP),
        "scanned past where it lands"
    );
    w.chain.reorg(2);
    let asserted_at = w.chain.mine(Some(assertion));
    w.chain.to(tip);
    let progressed = w.advance().await;
    // Found, past the contest: the hub shows her no π2 and π3 of it (offline
    // here) and her time is short, so she challenges it at once.
    assert_eq!(progressed[0].stage, Stage::Challenging, "{progressed:?}");
    assert_eq!(w.state().assertion_height, Some(asserted_at));
}

/// Her claim answered `amount` and proven, P confirmed with her fee coin
/// worth `fee`: the hub's `success` (no fee coin of hers) mined instead
/// of hers, then advanced until her sweep is posted, if any. What she
/// was at last, and the sweep.
async fn the_hub_pays_success(amount: u32, fee: u64) -> (World, Recovery, Option<Transaction>) {
    let w = World::new();
    let o = w.holder.signed().unwrap();
    let ho = w.hub.signed().unwrap();
    let response = ho.respond(w.hub.keys(), amount).unwrap();
    let contest = o.contest(&w.keys).unwrap();
    let proof = lichen_babe::statement::mock_prove(
        lichen_babe::Suite::Bn254,
        &licash_contract::graph::journal(&o.base),
    );
    let assertion = ho.assert(w.hub.keys(), &proof).unwrap();
    let mut p = w.p();
    p.output[1].value = Amount::from_sat(fee);
    w.chain.mine(Some(response.clone()));
    w.chain.mine(Some(contest.clone()));
    let asserted_at = w.chain.mine(Some(assertion.clone()));
    // Asserted, and the hub showed her the π2 and π3 that prove it: she
    // leaves it alone.
    w.start(
        Stage::Asserted,
        &State {
            amount: 4096,
            reduced: Some(amount),
            r: Some(w.r()),
            r_height: Some(0),
            response: Some(response),
            response_height: Some(1),
            contest: Some(contest),
            contest_height: Some(2),
            p: Some(p),
            p_height: Some(0),
            assertion: Some(assertion),
            assertion_height: Some(asserted_at),
            verified: Some(true),
            from: Some(asserted_at),
            ..State::default()
        },
    );
    assert_eq!(w.advance().await[0].stage, Stage::Asserted);
    let delay = blocks(presign(&o.set, "success").unwrap().tx.input[0].sequence).unwrap();
    w.chain.to(asserted_at + delay - 1);
    assert_eq!(w.advance().await[0].stage, Stage::Succeeding);
    // The hub's, its own fee coin paying it: none of hers spent.
    let hubs = o.finish("success", vec![]).unwrap();
    let paid_at = w.chain.mine(Some(hubs.clone()));
    let mut progressed = w.advance().await.remove(0);
    if progressed.stage != Stage::Sweeping && !progressed.stage.over() {
        w.chain
            .to(progressed.next_at.unwrap_or(paid_at + 6).saturating_sub(1));
        progressed = w.advance().await.remove(0);
    }
    assert_eq!(w.state().payout, Some(hubs));
    let sweep = (progressed.stage == Stage::Sweeping).then(|| w.chain.last());
    (w, progressed, sweep)
}

/// The hub's terminal paying her, not hers: the fee coin P left her for
/// it is swept with her payout, not left on an address her wallet never
/// looks at (1,338 sat of a Mutinynet claim were).
#[tokio::test]
async fn the_fee_coin_left_by_the_hubs_terminal_is_swept_with_her_payout() {
    let (w, progressed, sweep) = the_hub_pays_success(4096, 4096).await;
    assert_eq!(progressed.stage, Stage::Sweeping, "{progressed:?}");
    let sweep = sweep.unwrap();
    let p = w.state().p.unwrap();
    let fee_coin = OutPoint {
        txid: p.compute_txid(),
        vout: 1,
    };
    assert_eq!(sweep.input.last().unwrap().previous_output, fee_coin);
    assert!(sweep.output[0].value.to_sat() > 4096, "{sweep:?}");
    let received = sweep.output[0].value.to_sat();
    w.chain.mine(Some(sweep));
    let done = w.advance().await.remove(0);
    assert_eq!(done.stage, Stage::Done, "{done:?}");
    assert_eq!(done.received, Some(received));
}

/// Owed nothing, the hub's terminal pays her nothing: her fee coin is
/// swept alone, and the sweep followed as any.
#[tokio::test]
async fn her_fee_coin_alone_is_swept_when_the_hubs_terminal_pays_her_nothing() {
    let (w, progressed, sweep) = the_hub_pays_success(0, 4096).await;
    assert_eq!(progressed.stage, Stage::Sweeping, "{progressed:?}");
    let sweep = sweep.unwrap();
    assert_eq!(sweep.input.len(), 1);
    assert_eq!(
        sweep.input[0].previous_output.txid,
        w.state().p.unwrap().compute_txid()
    );
    let received = sweep.output[0].value.to_sat();
    assert!(received < 4096 && received > 3_000, "{received}");
    // The payout's block replaced, the payout in a later one: the same
    // sweep posted again, as a block may hold it.
    w.edit(|s| s.sweep = Some(marked(&sweep)));
    let payout = w.state().payout.unwrap();
    let paid_at = w.state().payout_height.unwrap();
    let tip = w.tip();
    w.chain.reorg(paid_at - 1);
    w.chain.mine(None);
    w.chain.mine(Some(payout));
    w.chain.to(tip);
    let mut progressed = w.advance().await.remove(0);
    if progressed.stage != Stage::Sweeping {
        w.chain.to(progressed.next_at.unwrap() - 1);
        progressed = w.advance().await.remove(0);
    }
    assert_eq!(progressed.stage, Stage::Sweeping, "{progressed:?}");
    assert_eq!(w.state().sweep, Some(marked(&sweep)));
    w.chain.mine(Some(sweep));
    let done = w.advance().await.remove(0);
    assert_eq!(done.stage, Stage::Done, "{done:?}");
    assert_eq!(done.received, Some(received));
}

/// Her request's claim slot spent by `leaf` of its tree, paying `output`:
/// its witness a signature (unchecked here), the leaf and its control
/// block, as the chain shows any.
fn slot_spend(w: &World, r: &Transaction, leaf: &str, output: Vec<TxOut>) -> Transaction {
    let tree = w.holder.signed().unwrap().babe.slot().unwrap();
    let script = tree.leaf(leaf).unwrap().script.clone();
    let control = tree.control_block(leaf).unwrap().serialize();
    Transaction {
        version: bitcoin::transaction::Version::TWO,
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: r.compute_txid(),
                vout: 2,
            },
            witness: Witness::from_slice(&[vec![1; 64], script.to_bytes(), control]),
            ..TxIn::default()
        }],
        output,
    }
}

/// Her claim's slot spent while P waits, under a leaf carrier (her fee
/// coin P's first output): by the hub's reclaim, even one paying a copy
/// of her fee coin beside its own, her claim reads as never published;
/// by another version of P under her claim key, as published.
#[tokio::test]
async fn her_claims_slot_is_told_spent_by_her_or_the_hub_by_its_leaf() {
    for (leaf, hers) in [("reclaim", false), ("publish", true)] {
        let w = World::new();
        let r = w.r();
        let mut p = w.p();
        p.output.swap(0, 1);
        let c = Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: vec![TxIn::default()],
            output: vec![TxOut {
                value: Amount::from_sat(330),
                script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
            }],
        };
        w.start(
            Stage::Published,
            &State {
                amount: 4096,
                r: Some(r.clone()),
                r_height: Some(0),
                c: Some(c),
                p: Some(p.clone()),
                from: Some(0),
                ..State::default()
            },
        );
        let mut paid = vec![p.output[0].clone()];
        paid.push(TxOut {
            value: Amount::from_sat(5_000),
            script_pubkey: ScriptBuf::from_bytes(vec![0x52]),
        });
        let spent_at = w.chain.mine(Some(slot_spend(&w, &r, leaf, paid)));
        let progressed = w.advance().await.remove(0);
        assert_eq!(progressed.stage, Stage::Requested, "{leaf}: {progressed:?}");
        let state = w.state();
        assert_eq!(
            (state.reclaimed, state.p_height),
            (!hers, hers.then_some(spent_at)),
            "{leaf}"
        );
    }
}

/// Her claim's slot reclaimed after her commitment was made: a sweep of
/// what is left her that spends the commitment's change (her purse) first
/// is followed to its end as any, not stuck on an input it cannot place.
#[tokio::test]
async fn a_sweep_of_her_commitments_change_first_is_followed_to_its_end() {
    let w = World::new();
    let coin = |value: u64| TxOut {
        value: Amount::from_sat(value),
        script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
    };
    let tx = |input: OutPoint, output: Vec<TxOut>| Transaction {
        version: bitcoin::transaction::Version::TWO,
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: input,
            ..TxIn::default()
        }],
        output,
    };
    let r = w.r();
    let c = tx(
        OutPoint {
            txid: r.compute_txid(),
            vout: PURSE_VOUT,
        },
        vec![coin(330), coin(9_000)],
    );
    let payout = tx(OutPoint::null(), vec![coin(1_000)]);
    let purse = OutPoint {
        txid: c.compute_txid(),
        vout: dispute::COMMITTED + 1,
    };
    let sweep = tx(purse, vec![coin(8_000)]);
    w.chain.mine(Some(c.clone()));
    let paid_at = w.chain.mine(Some(payout.clone()));
    w.start(
        Stage::Sweeping,
        &State {
            amount: 4096,
            r: Some(r),
            r_height: Some(0),
            c: Some(c),
            reclaimed: true,
            payout: Some(payout),
            payout_name: Some("request_timeout".into()),
            payout_height: Some(paid_at),
            sweep: Some(sweep.clone()),
            from: Some(paid_at),
            ..State::default()
        },
    );
    let swept_at = w.chain.mine(Some(sweep));
    w.chain.to(swept_at + 10);
    let done = w.advance().await.remove(0);
    assert_eq!(done.stage, Stage::Done, "{done:?}");
    assert_eq!(w.state().swept_height, Some(swept_at));
}

/// A fee coin worth more than its input's fee but too little to sweep
/// alone: nothing posted, done as before, not stuck trying.
#[tokio::test]
async fn a_fee_coin_too_small_to_sweep_alone_is_left_and_the_recovery_done() {
    let (_w, progressed, sweep) = the_hub_pays_success(0, 400).await;
    assert_eq!(progressed.stage, Stage::Done, "{progressed:?}");
    assert_eq!(sweep, None);
    assert_eq!(progressed.received, Some(0));
}

/// The smallest output of a payout, a bit leaf spent with a WOTS signature
/// (about 330 vB as an input), is worth less than its fee at 2 sat/vB: it
/// is left, her fee coin swept alone, and the recovery done as with any
/// output left.
#[tokio::test]
async fn a_payout_output_worth_less_than_its_input_is_left_and_the_rest_swept() {
    let (w, progressed, sweep) = the_hub_pays_success(512, 4096).await;
    assert_eq!(progressed.stage, Stage::Sweeping, "{progressed:?}");
    let sweep = sweep.unwrap();
    let payout = w.state().payout.unwrap();
    assert_eq!(sweep.input.len(), 1);
    assert_eq!(
        sweep.input[0].previous_output.txid,
        w.state().p.unwrap().compute_txid()
    );
    assert!(payout.output[0].value.to_sat() <= 512);
    let received = sweep.output[0].value.to_sat();
    w.chain.mine(Some(sweep));
    let done = w.advance().await.remove(0);
    assert_eq!(done.stage, Stage::Done, "{done:?}");
    assert_eq!(done.received, Some(received));
}

/// Nothing of hers worth its fee at the rate: nothing is posted, the
/// recovery is neither done nor paid, its status says why, and a lower
/// rate sweeps it.
#[tokio::test]
async fn a_payout_worth_less_than_its_fee_waits_for_a_lower_rate() {
    // Her fee coin of 400 is worth its input but, alone, not a payment
    // above dust: with the payout's 512 it is, at 1 sat/vB.
    let (w, progressed, sweep) = the_hub_pays_success(512, 400).await;
    assert_eq!(sweep, None);
    assert!(!progressed.stage.over(), "{progressed:?}");
    assert_eq!(progressed.received, None);
    let error = progressed.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("worth less than their fee at 2 sat/vB: waiting for lower fees"),
        "{error:?}"
    );
    assert_eq!(w.state().sweep, None);
    // Again, later: still waiting, nothing broadcast.
    w.chain.to(w.tip() + 20);
    let again = w.advance().await.remove(0);
    assert_eq!(again.stage, progressed.stage, "{again:?}");
    assert!(again.error.is_some());
    let paid = w.state().payout.unwrap().compute_txid();
    let spends_it = |t: &Transaction| t.input.iter().any(|i| i.previous_output.txid == paid);
    assert!(!w.chain.sent.lock().unwrap().iter().any(spends_it));
    // At 1 sat/vB the same output is worth its input.
    let path = w.dir.path().join("wallet.sqlite");
    let rate = FeeRate::from_sat_per_vb(1).unwrap();
    let mut cheaper = advance(&w.wallet, &w.chain, &path, rate)
        .await
        .unwrap()
        .remove(0);
    if cheaper.stage != Stage::Sweeping {
        w.chain.to(cheaper.next_at.unwrap_or(w.tip() + 6));
        cheaper = advance(&w.wallet, &w.chain, &path, rate)
            .await
            .unwrap()
            .remove(0);
    }
    assert_eq!(cheaper.stage, Stage::Sweeping, "{cheaper:?}");
    assert_eq!(cheaper.error, None);
    let sweep = w.chain.last();
    assert_eq!(
        sweep.input[0].previous_output.txid,
        w.state().payout.unwrap().compute_txid()
    );
}

/// Her forced close through an on-chain fee spike: a payout worth less than
/// its fee at the rate waits as the rate rises past it, and again as it
/// falls back toward it, and is swept only when it is worth it.
#[tokio::test]
async fn a_payout_waits_through_a_fee_spike_and_is_swept_when_it_falls_to_its_worth() {
    let (w, waiting, sweep) = the_hub_pays_success(512, 400).await;
    assert_eq!((sweep, waiting.stage.over()), (None, false));
    let path = w.dir.path().join("wallet.sqlite");
    let paid = w.state().payout.unwrap().compute_txid();
    let spends_it = |t: &Transaction| t.input.iter().any(|i| i.previous_output.txid == paid);
    let rate = |sat| FeeRate::from_sat_per_vb(sat).unwrap();
    for sat in [10, 500, 100_000, 500, 10, 2] {
        w.chain.to(w.tip() + 20);
        let held = advance(&w.wallet, &w.chain, &path, rate(sat))
            .await
            .unwrap()
            .remove(0);
        let error = held.error.as_deref().unwrap_or_default();
        assert!(
            !held.stage.over()
                && error.contains(&format!(
                    "worth less than their fee at {sat} sat/vB: waiting for lower fees"
                )),
            "{sat}: {held:?}"
        );
        assert_eq!((held.received, w.state().sweep), (None, None), "{sat}");
        assert!(!w.chain.sent.lock().unwrap().iter().any(spends_it), "{sat}");
    }
    w.chain.to(w.tip() + 20);
    let mut swept = advance(&w.wallet, &w.chain, &path, rate(1))
        .await
        .unwrap()
        .remove(0);
    if swept.stage != Stage::Sweeping {
        w.chain.to(swept.next_at.unwrap_or(w.tip() + 6));
        swept = advance(&w.wallet, &w.chain, &path, rate(1))
            .await
            .unwrap()
            .remove(0);
    }
    assert_eq!((swept.stage, swept.error), (Stage::Sweeping, None));
    assert!(spends_it(&w.chain.last()));
}

/// A close the hub left unfolded waits on her coins, which the rate sets
/// the worth of: through a spike (the rate rising, then falling) it stays
/// held with nothing spent or sent while her coins fall short at the rate,
/// and moves on to her claim at the highest rate they pay, whatever it was
/// before.
#[tokio::test]
async fn an_unfolded_close_stays_held_through_a_fee_spike_and_starts_at_the_rate_her_coins_pay() {
    let w = World::of(crate::testing::opened_slim());
    w.store.set_fate(&w.id, Fate::Live).unwrap();
    let path = w.dir.path().join("wallet.sqlite");
    w.wallet.watch_silent(None, 0).unwrap();
    let funding = Transaction {
        version: bitcoin::transaction::Version::TWO,
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: Txid::from_byte_array([9; 32]),
                vout: 0,
            },
            ..TxIn::default()
        }],
        output: [200_000, 70_000]
            .map(|value| TxOut {
                value: Amount::from_sat(value),
                script_pubkey: w.wallet.fallback_address().unwrap().script_pubkey(),
            })
            .to_vec(),
    };
    w.chain.mine(Some(funding));
    w.wallet
        .scan_silent(None, &w.chain, u32::MAX)
        .await
        .unwrap();
    w.start(
        Stage::Folding,
        &State {
            amount: 4096,
            ..State::default()
        },
    );
    w.chain
        .mine(Some(w.holder.signed().unwrap().funding.clone()));
    let run_at = |sat| {
        let (w, path) = (&w, &path);
        async move {
            let rate = FeeRate::from_sat_per_vb(sat).unwrap();
            Run::load(&w.wallet, &w.chain, &w.store, path, &w.id, rate)
                .await
                .unwrap()
        }
    };
    // A higher rate cannot make an unaffordable close affordable again.
    let mut afforded = vec![];
    for sat in 1..=20 {
        if run_at(sat).await.coins_afford_close().is_ok() {
            afforded.push(sat);
        }
    }
    let most = *afforded.last().unwrap();
    assert_eq!(afforded, (1..=most).collect::<Vec<_>>());
    assert!(afforded.contains(&2) && most < 20, "{afforded:?}");
    let force_at = run_at(most).await.force_at(0).unwrap();
    w.chain.to(force_at);
    for sat in [
        most + 1,
        most * 3,
        1_000,
        100_000,
        1_000,
        most * 3,
        most + 1,
    ] {
        let held = advance(
            &w.wallet,
            &w.chain,
            &path,
            FeeRate::from_sat_per_vb(sat).unwrap(),
        )
        .await
        .unwrap()
        .remove(0);
        let told = held.error.as_deref().unwrap_or_default();
        assert_eq!(held.stage, Stage::Folding, "{sat}: {held:?}");
        assert!(
            told.contains("no forced close without coins of hers on Bitcoin")
                && told.contains(&format!("at {sat} sat/vB")),
            "{sat}: {told}"
        );
        assert!(w.chain.sent.lock().unwrap().is_empty(), "{sat}");
        assert!(w
            .wallet
            .silent_coins()
            .unwrap()
            .iter()
            .all(|c| c.spending.is_none()));
    }
    // A rate no fee can be computed at is refused, not a panic.
    let unpayable = run_at_rate(&w, &path, FeeRate::MAX).await;
    assert!(unpayable.coins_afford_close().is_err());
    let moved = advance(
        &w.wallet,
        &w.chain,
        &path,
        FeeRate::from_sat_per_vb(most).unwrap(),
    )
    .await
    .unwrap()
    .remove(0);
    assert_ne!(moved.stage, Stage::Folding, "{moved:?}");
    assert!(!moved
        .error
        .as_deref()
        .is_some_and(|e| e.contains("no forced close without coins")));
}

async fn run_at_rate<'a>(
    w: &'a World,
    path: &'a std::path::Path,
    rate: FeeRate,
) -> Run<'a, Offline, Ledger> {
    Run::load(&w.wallet, &w.chain, &w.store, path, &w.id, rate)
        .await
        .unwrap()
}

fn observed_challenge(store: &Store, id: &[u8; 32]) -> Transaction {
    State::decode(&store.recovery(id).unwrap().unwrap())
        .unwrap()
        .challenge
        .unwrap()
}

#[tokio::test]
async fn hub_receipts_collect_the_selected_amount_including_zero() {
    lifecycle(0, false, false).await;
    lifecycle(4096, false, false).await;
}
#[tokio::test]
async fn an_invalid_assertion_pays_the_claim_when_no_answer_arrives() {
    lifecycle(15, false, false).await;
}
#[tokio::test]
async fn a_payout_whose_block_leaves_the_chain_is_found_again_and_swept_alike() {
    lifecycle(4096, false, true).await;
    lifecycle(15, false, true).await;
}
#[tokio::test]
#[ignore = "reconstructs garbled instances; run in release mode"]
async fn a_retained_hub_receipt_answers_a_challenge_and_collects() {
    // Not 15: corrected to that, her payout rounds down to no output of
    // hers, nothing to collect.
    lifecycle(4096, true, false).await;
}

/// The same of the slim graph: the hub's Winternitz-signed π1 challenged,
/// answered, and her payout collected, no output of hers but her bits'.
#[tokio::test]
#[ignore = "reconstructs garbled instances; run in release mode"]
async fn a_slim_graph_challenge_is_answered_and_collects() {
    lifecycle_of(crate::testing::opened_slim(), 4096, true, false).await;
}

fn signed() -> (Opening, HolderKeys) {
    signed_of(crate::testing::opened())
}

fn signed_of(saved: &crate::testing::Opened) -> (Opening, HolderKeys) {
    let ctx = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let holder = Holder::load(&saved.holder, &saved.seed, &ctx).unwrap();
    let keys = HolderKeys::derive(&saved.seed, &holder.id());
    (holder.signed().unwrap(), keys)
}

/// `request` pays her all her reserve but the dust limit (at most half
/// the hub's), for her forced close's fees, at the vout after its slot; where the hub's proof stands
/// she gets that much less of her reserve, and the hub's is as before.
#[test]
fn a_request_pays_her_purse_of_her_reserve_and_each_ends_with_what_it_would() {
    let (o, keys) = signed();
    let g = &o.base.parts().graph;
    let (r_a, r_h, dust) = (g.reserve_alice, g.reserve_hub, g.dust);
    let purse = o.babe.purse().unwrap().to_sat();
    assert_eq!(purse, (r_a - dust).min(r_h / 2));
    let r = o.request(&keys, 4096, &[22; 32]).unwrap();
    assert_eq!(r.output.len(), 4);
    // Her claim's slot just before it, where the statement reads it.
    assert_eq!(r.output[PURSE_VOUT as usize - 1].value.to_sat(), 330);
    let mine = dispute::fee_script(&keys.party.payment).unwrap();
    assert_eq!(r.output[PURSE_VOUT as usize].value.to_sat(), purse);
    assert_eq!(r.output[PURSE_VOUT as usize].script_pubkey, mine);
    let value = o.babe.value().to_sat();
    let bits = (g.low_bits..g.bits).count();
    let paid = |name: &str| {
        let p = presign(&o.set, name).unwrap();
        // What the links before it took of the contract, her purse too.
        (p.tx.output.clone(), value - p.prevout.value.to_sat())
    };
    // Her claim stands: both reserves less what the links took, her purse
    // among it, which she has. (`request_timeout` returns the hub its
    // reserve: [`a_silent_hub_of_a_returning_graph_pays_her_claim_and_gets_its_reserve_back`].)
    for name in ["contest_timeout", "failure"] {
        let (outs, taken) = paid(name);
        assert_eq!(outs[bits].value.to_sat(), r_a + r_h - taken, "{name}");
    }
    // The hub's response stands, uncontested or proven: her reserve less
    // her purse, to her payout script; the hub's less the links' floors
    // alone.
    for name in ["respond_timeout", "success", "wrongly_challenged_0"] {
        let (outs, taken) = paid(name);
        assert_eq!(outs[bits].value.to_sat(), r_a - purse, "{name}");
        assert_eq!(outs[bits].script_pubkey, o.babe.core().pubs[0].payout_spk);
        assert_eq!(
            outs[bits + 1].value.to_sat(),
            r_h - (taken - purse),
            "{name}"
        );
    }
}

/// From graph id `RETURNING` on (every graph Licash builds), a hub that never
/// responds pays her claim
/// and her request's fees but keeps the rest of its reserve:
/// `request_timeout` pays her bits as before, all her reserve, her purse
/// refunded, to her reserve output, and the hub its reserve less what the
/// links took, her purse among it; the other exits pay as before.
#[test]
fn a_silent_hub_of_a_returning_graph_pays_her_claim_and_gets_its_reserve_back() {
    let (o, _) = signed_of(crate::testing::opened());
    let g = &o.base.parts().graph;
    assert!(g.id >= licash_contract::graph::RETURNING);
    let (r_a, r_h) = (g.reserve_alice, g.reserve_hub);
    let purse = o.babe.purse().unwrap().to_sat();
    let value = o.babe.value().to_sat();
    let bits = (g.low_bits..g.bits).count();
    let paid = |name: &str| {
        let p = presign(&o.set, name).unwrap();
        (p.tx.clone(), value - p.prevout.value.to_sat())
    };
    let (timeout, taken) = paid("request_timeout");
    let (responded, _) = paid("contest_timeout");
    assert_eq!(timeout.output[..bits], responded.output[..bits]);
    assert_eq!(timeout.output[bits].value.to_sat(), r_a);
    assert_eq!(
        timeout.output[bits].script_pubkey,
        responded.output[bits].script_pubkey
    );
    let pubs = &o.babe.core().pubs;
    // With the bits below `low_bits`, the hub's as on every exit.
    let below = (1u64 << g.low_bits) - 1;
    assert_eq!(timeout.output[bits + 1].value.to_sat(), r_h - taken + below);
    assert_eq!(timeout.output[bits + 1].script_pubkey, pubs[1].payout_spk);
    assert_eq!(timeout.output.len(), bits + 2);
    // Hers to sweep: her bits and her reserve output, as on any exit she
    // signed.
    let core = o.babe.core();
    let owned = core
        .owned(
            &timeout,
            &o.holder.b_key,
            Role::User,
            Word::new(4096),
            Role::User,
        )
        .unwrap();
    let reserve = owned
        .iter()
        .find(|out| out.leaf == "alice_reserve")
        .unwrap();
    assert_eq!(reserve.out.value.to_sat(), r_a);
    assert!(taken > purse);
    // Her claim stands on the others: both reserves, as before.
    for name in ["contest_timeout", "failure"] {
        let (tx, taken) = paid(name);
        assert_eq!(tx.output[bits].value.to_sat(), r_a + r_h - taken, "{name}");
    }
}

/// A contract the hub signed under another graph (opened before `request`
/// paid her purse, say): no forced close, as its request would be invalid.
#[test]
fn a_request_the_hub_signed_under_another_graph_is_refused() {
    let (mut o, keys) = signed();
    let respond = o.offer.sigs["respond"].clone();
    o.offer.sigs.insert("request".into(), respond);
    let refused = o.request(&keys, 4096, &[22; 32]).unwrap_err();
    assert!(
        format!("{refused:#}").contains("opened under an older protocol"),
        "{refused:#}"
    );
}

/// What each transaction of a dispute weighs, as the chain would see it,
/// from the graph's own builders: the table `docs/sp1.md` quotes, and
/// bounds that keep it from growing unnoticed. The publication's claim is
/// not here (its size is its filing's), nor the hub's disclosure (1 024
/// bytes of nulldata).
#[test]
fn a_dispute_is_made_of_transactions_of_known_size() {
    let (o, keys) = signed();
    let w = World::new();
    let ho = w.hub.signed().unwrap();
    let proof = lichen_babe::statement::mock_prove(
        lichen_babe::Suite::Bn254,
        &licash_contract::graph::journal(&o.base),
    );
    let r = o.request(&keys, 4096, &[22; 32]).unwrap();
    let respond = ho.respond(w.hub.keys(), 2048).unwrap();
    let contest = o.contest(&keys).unwrap();
    let assertion = ho.assert(w.hub.keys(), &proof).unwrap();
    let challenge = o.challenge(&keys, &assertion).unwrap();
    // Each terminal with its fee coin, as its poster broadcasts it.
    let fee = |name: &str| {
        let p = presign(&o.set, name).unwrap();
        let coin = TxOut {
            value: DUST,
            script_pubkey: dispute::fee_script(&keys.party.payment).unwrap(),
        };
        dispute::add_fee(
            o.finish(name, vec![]).unwrap(),
            p.prevout.clone(),
            (OutPoint::null(), coin),
            &keys.party.payment,
        )
        .unwrap()
    };
    let table: Vec<(&str, usize, usize)> = vec![
        ("request", r.vsize(), 2_300),
        ("respond", respond.vsize(), 600),
        ("contest", contest.vsize(), 300),
        ("assert", assertion.vsize(), 8_000),
        ("challenge_assert", challenge.vsize(), 21_500),
        ("respond_timeout", fee("respond_timeout").vsize(), 800),
        ("contest_timeout", fee("contest_timeout").vsize(), 800),
        ("request_timeout", fee("request_timeout").vsize(), 800),
        ("success", fee("success").vsize(), 800),
        ("failure", fee("failure").vsize(), 800),
    ];
    for (name, vsize, most) in table {
        eprintln!("{name:>18}: {vsize:>6} vB");
        assert!(vsize <= most, "{name} weighs {vsize} vB, more than {most}");
    }
    // Each terminal weighs no more than her reserve counts for it, with the
    // margin her fee coin is made at, of this graph and of the widest: its
    // payout's outputs added, the rest's too, each like the others.
    let mut g = o.base.parts().graph.clone();
    let paid = (g.low_bits..g.bits).count();
    let mut widest = 0;
    for name in [
        "respond_timeout",
        "contest_timeout",
        "request_timeout",
        "success",
        "failure",
    ] {
        let mut tx = fee(name);
        widest = widest.max(tx.vsize() as u64);
        let counted = licash_contract::reserve::terminal_vsize(&g);
        assert!(
            TIMEOUT_FEE_MARGIN * tx.vsize() as u64 <= counted,
            "{name} of {paid} outputs"
        );
        let output = tx.output[0].clone();
        for _ in paid..(31 - g.low_bits as usize + 1) {
            tx.output.insert(0, output.clone());
        }
        let mut wide = g.clone();
        wide.bits = 31;
        let counted = licash_contract::reserve::terminal_vsize(&wide);
        assert!(
            TIMEOUT_FEE_MARGIN * tx.vsize() as u64 <= counted,
            "{name} of 31 bits and a rest"
        );
    }
    // The widest exactly as counted of as many outputs, a bit fewer and a
    // rest's, at her margin.
    g.bits -= 1;
    let counted = licash_contract::reserve::terminal_vsize(&g);
    assert_eq!(TIMEOUT_FEE_MARGIN * widest, counted);
}

/// Each way a forced close ends, in transactions as the chain would see
/// them: how many, the largest, the largest carrier (nulldata output, or
/// leaf envelope script), and what they weigh in all, with her publication
/// at one, eight and 32 settled notes (`publication_vsize`'s bytes a note)
/// and the hub's disclosure at its most (1 024 bytes). Fee inputs and
/// payout sweeps are not counted; under a leaf carrier her commitment C,
/// which her publication spends, is, and the hub's disclosure counts its
/// fee coin, the envelope. `--nocapture` prints the tables `docs/sp1.md`
/// quotes.
#[test]
fn each_exit_weighs_its_transactions_and_its_largest_carrier_in_leaf_envelopes() {
    exits_weighed(crate::testing::opened());
}

/// The hub's assertion of a graph that carries π1 alone: π1's preimages
/// its only arguments, lighter by π2 and π3 than the graph before's, and no
/// proof to read from the chain. She checks it with the π2 and π3 the hub
/// shows her, which prove only if they are its proof's, and can challenge
/// it all the same.
#[test]
fn an_assertion_of_pi1_alone_is_checked_with_the_pi2_and_pi3_the_hub_shows() {
    let ctx = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let asserted = |saved: &crate::testing::Opened| {
        let (o, keys) = signed_of(saved);
        let hub = Hub::load(&saved.hub, &ctx).unwrap();
        let proof = lichen_babe::statement::mock_prove(
            lichen_babe::Suite::Bn254,
            &licash_contract::graph::journal(&o.base),
        );
        let assertion = hub.signed().unwrap().assert(hub.keys(), &proof).unwrap();
        (o, keys, proof, assertion)
    };
    let (o, keys, proof, alone) = asserted(crate::testing::opened());
    let args = licash_contract::graph::link_args(&alone);
    assert_eq!(args.len(), lichen_babe::Suite::Bn254.digits());
    assert!(args.iter().all(|a| a.len() == 20));
    // No proof on chain; the hub's π2 and π3 prove, another proof's don't.
    let (pi2, pi3) = lichen_babe::statement::pi23_to_bytes(&proof);
    assert!(o
        .verify_assertion_with(&alone, &[pi2, pi3].concat())
        .unwrap());
    let other = lichen_babe::statement::mock_prove(lichen_babe::Suite::Bn254, b"another statement");
    let (pi2, pi3) = lichen_babe::statement::pi23_to_bytes(&other);
    assert!(!o
        .verify_assertion_with(&alone, &[pi2.clone(), pi3].concat())
        .unwrap());
    assert!(!o.verify_assertion_with(&alone, &pi2).unwrap());
    assert!(!o.verify_assertion_with(&alone, &[]).unwrap());
    // Her challenge reads π1 alone.
    o.challenge(&keys, &alone).unwrap();
}

/// Her two requests of one txid but another `b` (a reorganization mining
/// one in place of the other): her payout's every output, each bit's and
/// the reserve's, swept by `equiv_b` in one standard transaction with her
/// two signatures, none with one.
#[test]
fn her_payout_of_a_b_she_signed_twice_is_swept_by_equiv_b() {
    let ctx = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let saved = crate::testing::opened();
    let (o, keys) = signed_of(saved);
    let hub = Hub::load(&saved.hub, &ctx).unwrap();
    let ho = hub.signed().unwrap();
    let [first, other] = [4096, 2048].map(|b| o.request(&keys, b, &[22; 32]).unwrap());
    assert_eq!(first.compute_txid(), other.compute_txid());
    let wire = |r: &Transaction| {
        let args = licash_contract::graph::link_args(r);
        let (b, _) = licash_contract::graph::HubProves::read_request(&args).unwrap();
        licash_contract::graph::HubProves::b_wire(&b)
    };
    let (a, b) = (wire(&first), wire(&other));
    assert_ne!(a, b);
    let p = presign(&o.set, "request_timeout").unwrap();
    let coin = TxOut {
        value: DUST,
        script_pubkey: dispute::fee_script(&keys.party.payment).unwrap(),
    };
    let payout = dispute::add_fee(
        o.finish("request_timeout", vec![]).unwrap(),
        p.prevout.clone(),
        (OutPoint::null(), coin),
        &keys.party.payment,
    )
    .unwrap();
    let owned = dispute::equivocated(&ho.babe, &payout, &ho.holder.b_key).unwrap();
    let bits = ho.babe.core().terms.payout().paid_bits();
    assert_eq!(owned.len(), bits.len() + 1);
    let names: Vec<_> = owned.iter().map(|o| o.leaf.clone()).collect();
    assert_eq!(names.first().unwrap(), &format!("equiv_b_{}", bits.start));
    assert_eq!(names.last().unwrap(), &format!("equiv_b_{}", bits.end));
    let to = dispute::fee_script(&hub.keys().party.payment).unwrap();
    let rate = bitcoin::FeeRate::from_sat_per_vb(3).unwrap();
    let key = &hub.keys().party.payment;
    // At a rate low enough (a tenth of a sat/vB) every output is worth its
    // input, each of about 590 vB.
    let low = bitcoin::FeeRate::from_sat_per_kwu(25);
    let all = dispute::sweep_equivocated(&owned, key, [&a, &b], to.clone(), low)
        .unwrap()
        .unwrap();
    assert_eq!(all.input.len(), owned.len());
    let input_fee = |witness: &Witness| {
        // Outpoint, empty script and sequence at full weight, and the witness.
        let weight = bitcoin::Weight::from_wu(41 * 4 + witness.size() as u64);
        rate.fee_wu(weight).unwrap().to_sat()
    };
    // At 3 sat/vB those worth less than their input's fee are left, those
    // worth more taken.
    let sweep = dispute::sweep_equivocated(&owned, key, [&a, &b], to.clone(), rate)
        .unwrap()
        .unwrap();
    let (mut kept, mut left) = (vec![], vec![]);
    for (o, input) in owned.iter().zip(&all.input) {
        let worth = o.out.value.to_sat() > input_fee(&input.witness);
        assert_eq!(
            sweep.input.iter().any(|i| i.previous_output == o.op),
            worth,
            "{} sat at {}",
            o.out.value,
            o.leaf
        );
        match worth {
            true => kept.push(o.op),
            false => left.push(o.op),
        }
    }
    assert!(!kept.is_empty() && !left.is_empty(), "{kept:?} {left:?}");
    assert_eq!(sweep.input.len(), kept.len());
    let widest = sweep.input.iter().map(|i| i.witness.size()).max().unwrap();
    eprintln!(
        "equiv_b sweep: {} inputs, {} vB, widest witness {widest} B",
        sweep.input.len(),
        sweep.vsize()
    );
    assert!(sweep.weight().to_wu() <= 400_000, "{} WU", sweep.weight());
    // Each input's witness: both wires, her signature, the leaf and its
    // control block.
    let leaf = sweep.input[0].witness.len();
    assert_eq!(leaf, a.len() + b.len() + 3);
    // At a rate nothing is worth its input, nothing is built.
    let high = bitcoin::FeeRate::from_sat_per_vb(10_000).unwrap();
    let none = dispute::sweep_equivocated(&owned, key, [&a, &b], to.clone(), high).unwrap();
    assert!(none.is_none());
    assert!(dispute::sweep_equivocated(&owned, key, [&a, &a], to.clone(), rate).is_err());
    assert!(dispute::sweep_equivocated(&[], key, [&a, &b], to, rate).is_err());
}

/// `before`, then `published`, then `after`.
fn joined<'a>(
    published: &[&'a Transaction],
    before: &[&'a Transaction],
    after: &[&'a Transaction],
) -> Vec<&'a Transaction> {
    [before, published, after].concat()
}

fn exits_weighed(saved: &crate::testing::Opened) {
    use licash::recovery::Format;
    use licash_contract::reserve::publication_vsize;

    let ctx = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let (o, keys) = signed_of(saved);
    let hub = Hub::load(&saved.hub, &ctx).unwrap();
    let ho = hub.signed().unwrap();
    assert_eq!(o.carrier(), licash_statement::Carrier::Leaf);
    let proof = lichen_babe::statement::mock_prove(
        lichen_babe::Suite::Bn254,
        &licash_contract::graph::journal(&o.base),
    );
    let fee = |name: &str| {
        let p = presign(&o.set, name).unwrap();
        let coin = TxOut {
            value: DUST,
            script_pubkey: dispute::fee_script(&keys.party.payment).unwrap(),
        };
        dispute::add_fee(
            o.finish(name, vec![]).unwrap(),
            p.prevout.clone(),
            (OutPoint::null(), coin),
            &keys.party.payment,
        )
        .unwrap()
    };
    // The bytes a transaction carries: its OP_RETURN outputs' scripts, or
    // the envelope scripts its inputs reveal.
    let carried = |tx: &Transaction| {
        let returns = (tx.output.iter())
            .filter(|o| o.script_pubkey.is_op_return())
            .map(|o| o.script_pubkey.len());
        let envelopes = (tx.input.iter())
            .filter_map(|i| i.witness.nth(1))
            .filter(|s| licash_statement::enveloped(s).is_some())
            .map(|s| s.len());
        returns.chain(envelopes).max().unwrap_or(0)
    };
    let request = o.request(&keys, 4096, &[22; 32]).unwrap();
    let respond = ho.respond(hub.keys(), 2048).unwrap();
    let contest = o.contest(&keys).unwrap();
    let assertion = ho.assert(hub.keys(), &proof).unwrap();
    let challenge = o.challenge(&keys, &assertion).unwrap();
    let disclosure = {
        let bytes = [7; 1024];
        let tx = ho.disclosure(hub.keys(), &bytes, vec![]).unwrap();
        let key = &hub.keys().party.payment;
        let tree = dispute::envelope_tree(key, &bytes).unwrap();
        let slot = presign(&ho.set, "respond").unwrap().tx.output
            [licash_statement::SLOT_VOUT as usize]
            .clone();
        let coin = TxOut {
            value: Amount::from_sat(5_000),
            script_pubkey: tree.script_pubkey(),
        };
        let tree = dispute::CoinTree::Envelope(tree);
        let mut tx = dispute::add_fee_of(
            tx,
            slot.clone(),
            (OutPoint::null(), coin.clone()),
            key,
            &tree,
        )
        .unwrap();
        ho.seal(hub.keys(), &mut tx, &[slot, coin]).unwrap();
        tx
    };
    let wrongly = ho
        .finish(
            "wrongly_challenged_0",
            licash_contract::graph::HubProves::wrongly_wire(&[5; 32]),
        )
        .unwrap();
    // Her publication and the commitment it spends.
    let publication = |notes: u32| -> Vec<Transaction> {
        // Her filing's bytes, as the reserve sizes them: a vB a byte in
        // nulldata, but for the transaction around them.
        let bytes = vec![9; publication_vsize(Format::Lean, notes) as usize - 120];
        let fee_script = dispute::fee_script(&keys.party.payment).unwrap();
        let c = o
            .commitment(&keys, &request, &bytes, Amount::from_sat(344))
            .unwrap();
        let out = |value| TxOut {
            value: Amount::from_sat(value),
            script_pubkey: fee_script.clone(),
        };
        let mut p = o
            .publication(&keys, &bytes, vec![out(DUST.to_sat()), out(10_000)])
            .unwrap();
        let slot = presign(&o.set, "request").unwrap().tx.output
            [licash_statement::SLOT_VOUT as usize]
            .clone();
        let mut prevouts = vec![slot, request.output[1].clone()];
        p.input.push(TxIn {
            previous_output: OutPoint {
                txid: request.compute_txid(),
                vout: 1,
            },
            sequence: bitcoin::Sequence::ENABLE_RBF_NO_LOCKTIME,
            ..Default::default()
        });
        for vout in [dispute::COMMITTED, dispute::COMMITTED + 1] {
            p.input.push(TxIn {
                previous_output: OutPoint {
                    txid: c.compute_txid(),
                    vout,
                },
                sequence: bitcoin::Sequence::ENABLE_RBF_NO_LOCKTIME,
                ..Default::default()
            });
            prevouts.push(c.output[vout as usize].clone());
        }
        o.sign_publication(&keys, &mut p, &prevouts, &bytes)
            .unwrap();
        for i in [1, 3] {
            dispute::sign_fee_input(&keys.party.payment, &mut p, i, &prevouts).unwrap();
        }
        vec![c, p]
    };
    let (one, eight, most) = (publication(1), publication(8), publication(32));
    let [request_timeout, respond_timeout, contest_timeout, success, failure] = [
        "request_timeout",
        "respond_timeout",
        "contest_timeout",
        "success",
        "failure",
    ]
    .map(fee);
    let vsize = |txs: &[Transaction]| txs.iter().map(|t| t.vsize()).sum::<usize>();
    for (name, txs) in [("1", &one), ("8", &eight), ("32", &most)] {
        eprintln!(
            "publication of {name:>2} notes: {:>6} vB in {} txs, carrier {:>6} B",
            vsize(txs),
            txs.len(),
            txs.iter().map(&carried).max().unwrap()
        );
    }
    eprintln!(
        "disclosure: {} vB, carrier {} B",
        disclosure.vsize(),
        carried(&disclosure)
    );
    let published: Vec<&Transaction> = most.iter().collect();
    let paths: Vec<(&str, Vec<&Transaction>)> = vec![
        (
            "the hub silent",
            joined(&published, &[&request], &[&request_timeout]),
        ),
        (
            "uncontested",
            joined(&published, &[&request], &[&respond, &respond_timeout]),
        ),
        (
            "uncontested, disclosed",
            joined(
                &published,
                &[&request],
                &[&respond, &disclosure, &respond_timeout],
            ),
        ),
        (
            "contested, the hub silent",
            joined(
                &published,
                &[&request],
                &[&respond, &contest, &contest_timeout],
            ),
        ),
        (
            "asserted, unchallenged",
            joined(
                &published,
                &[&request],
                &[&respond, &disclosure, &contest, &assertion, &success],
            ),
        ),
        (
            "challenged, unanswered",
            joined(
                &published,
                &[&request],
                &[
                    &respond,
                    &disclosure,
                    &contest,
                    &assertion,
                    &challenge,
                    &failure,
                ],
            ),
        ),
        (
            "challenged, answered",
            joined(
                &published,
                &[&request],
                &[
                    &respond,
                    &disclosure,
                    &contest,
                    &assertion,
                    &challenge,
                    &wrongly,
                ],
            ),
        ),
    ];
    for (name, txs) in &paths {
        let total: usize = txs.iter().map(|t| t.vsize()).sum();
        let largest = txs.iter().map(|t| t.vsize()).max().unwrap();
        let carrier = txs.iter().map(|t| carried(t)).max().unwrap();
        eprintln!(
            "{name:>26}: {:>2} txs, {total:>6} vB, largest {largest:>6} vB, carrier {carrier:>6} B",
            txs.len()
        );
        // Every one standard by size (100 kvB), and the whole within the
        // most a contested close was measured at.
        assert!(largest <= 100_000 && total <= 50_000, "{name}: {total} vB");
    }
    // The largest carrier is her filing's, at the most notes; the hub's
    // disclosure is a kB.
    assert!(carried(&disclosure) <= 1_100);
    assert!(carried(&most[most.len() - 1]) <= 14_000);
    assert!(wrongly.vsize() <= 800, "{}", wrongly.vsize());
    // As the reserve weighs C and P.
    let weighed = vsize(&most) as u64;
    let model = licash_contract::reserve::leaf_publication_vsize(32);
    assert!(
        (model - 150..=model).contains(&weighed),
        "{weighed} of {model}"
    );
}

/// A claim its statement would find wrong, and owe nothing, is told so
/// before anything of it is published.
#[tokio::test]
async fn a_claim_its_statement_would_owe_nothing_is_told_before_it_is_filed() {
    let w = World::new();
    let o = w.holder.signed().unwrap();
    let request = Request {
        amount: 4096,
        claim_digest: [22; 32],
    };
    let refused = owed_whole(&w.chain, &o.base, &request, &[1, 2, 3], w.tip())
        .await
        .unwrap();
    let why = refused.unwrap_err();
    assert!(why.contains("would owe her claim nothing"), "{why}");
}
