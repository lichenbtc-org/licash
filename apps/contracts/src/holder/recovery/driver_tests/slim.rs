//! Her forced close of the slim graph ([`licash::recovery::SLIM_FROM`]): no
//! reserve of hers, so no purse and no default close, and her fees are paid
//! from coins of her own, which she is refused it without.
use super::*;

fn rate() -> FeeRate {
    FeeRate::from_sat_per_vb(2).unwrap()
}

impl World {
    fn file(&self) -> std::path::PathBuf {
        self.dir.path().join("wallet.sqlite")
    }

    /// The slim graph's contract.
    fn slim() -> Self {
        let w = Self::of(crate::testing::opened_slim());
        w.store.set_fate(&w.id, Fate::Live).unwrap();
        w
    }

    /// Coins of `values` sat paid to her wallet's address in a block, and
    /// found: their outpoints, in order.
    async fn fund(&self, values: &[u64]) -> Vec<OutPoint> {
        self.wallet.watch_silent(None, 0).unwrap();
        let to = self.wallet.fallback_address().unwrap().script_pubkey();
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
            output: values
                .iter()
                .map(|&value| TxOut {
                    value: Amount::from_sat(value),
                    script_pubkey: to.clone(),
                })
                .collect(),
        };
        let txid = funding.compute_txid();
        self.chain.mine(Some(funding));
        self.wallet
            .scan_silent(None, &self.chain, u32::MAX)
            .await
            .unwrap();
        (0..values.len() as u32)
            .map(|vout| OutPoint { txid, vout })
            .collect()
    }

    async fn run<'a>(&'a self, file: &'a std::path::Path) -> Run<'a, Offline, Ledger> {
        Run::load(
            &self.wallet,
            &self.chain,
            &self.store,
            file,
            &self.id,
            rate(),
        )
        .await
        .unwrap()
    }
}

/// A filing of one note of `sats` under the contract's keyset, as her
/// wallet's recovery makes (`Run::filing`), its claim of `sats`.
pub(super) fn one_note_filing(o: &Opening, sats: u32) -> Filing {
    use licash::note::{Derivation, HoldRoot, IssuerKeys, Note};
    let p = o.base.parts();
    let point =
        |n: u64| licash::crypto::Point::from_projective(&licash::crypto::generator_mul(&n.into()));
    let issuer = IssuerKeys::from_seed(&[7; 32], 0);
    let hold = HoldRoot::from_seed(&[7; 32]).unwrap();
    let d = Derivation::derive(
        Msat::sats(sats.into()),
        point(41),
        hold.public(),
        &[3; 32],
        0,
    )
    .unwrap();
    // Issued in public, as a mint does: the Hub saw its amount.
    let ctx = [0xAB; 32];
    let issued = (issuer.value())
        .issue(&ctx, 0, &d.commitment(&p.keyset))
        .unwrap();
    let note = Note::new(&p.keyset, d.opening(), ctx, 0, issued).unwrap();
    let limit = p.limits.max_authorizations as usize;
    let claim = claim::UnsignedClaim::new(
        claim::Context {
            base: o.base.digest(),
            deposit: p.deposit,
            cap: p.cap,
        },
        &p.keyset,
        sats,
        claim::Parts {
            items: vec![Item::Settled {
                message: d.message().clone(),
                amount: d.amount(),
                blinding: d.blinding(),
            }],
            sources: vec![],
            activations: vec![],
            authorizations: vec![d.message().clone()],
        },
        limit,
    )
    .unwrap();
    let keys = vec![(d.message().clone(), d.hold_key(&hold).unwrap())];
    let publication = Publication::sign(claim, &keys, limit).unwrap();
    Filing::new(
        publication,
        FilingWitness {
            notes: vec![note],
            sources: vec![],
            activations: vec![],
            funded: vec![],
        },
    )
    .unwrap()
}

fn outpoint(n: u8) -> OutPoint {
    OutPoint {
        txid: Txid::from_byte_array([n; 32]),
        vout: 0,
    }
}

async fn ready_to_file() -> World {
    let w = World::slim();
    w.chain
        .mine(Some(w.holder.signed().unwrap().funding.clone()));
    w.fund(&[200_000, 70_000]).await;
    let o = w.holder.signed().unwrap();
    let due = blocks(presign(&o.set, "request").unwrap().tx.input[0].sequence).unwrap();
    w.chain.to(due);
    let state = State {
        amount: 4,
        filing: Some(hex::encode(
            one_note_filing(&o, 4).to_bytes(Format::of(&o.base)),
        )),
        ..State::default()
    };
    w.store
        .start_recovery(&w.id, FORMAT, Stage::Claimed.as_str(), &state.encode())
        .unwrap();
    w
}

impl World {
    /// Her contract's row as funded, as a backup record needs it.
    fn funded_row(&self) {
        let o = self.holder.signed().unwrap();
        let holder = &crate::testing::opened_slim().holder;
        let funding = Some(o.funding.compute_txid());
        (self.store)
            .save(
                &self.id,
                licash_contract::opening::Phase::Funded,
                funding,
                holder,
            )
            .unwrap();
    }

    fn records(&self) -> Vec<crate::holder::backup::ContractRecord> {
        crate::holder::backup::backup_records(&self.wallet, 0).unwrap()
    }
}

/// A recovery past giving up, restored from its contract's backup records
/// into a wallet of the same seed, files the claim it was going to file.
#[tokio::test]
async fn a_recovery_restored_from_its_record_files_the_same_claim() {
    use crate::holder::backup::{import_records, Import};
    let w = ready_to_file().await;
    w.funded_row();
    w.edit(|_| {});
    let row = w.store.recovery(&w.id).unwrap().unwrap();
    assert!(row.irrevocable);
    let records = w.records();
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|r| r.urgent));
    eprintln!(
        "recovery state {} bytes, its record's body {}",
        row.state.len(),
        records[1].body.len()
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet.sqlite");
    let wallet =
        Wallet::create(&file, &[7; 32], ChainProfile::Core30DefaultRegtest, Offline).unwrap();
    let reversed: Vec<_> = records.iter().rev().cloned().collect();
    assert_eq!(
        import_records(&wallet, &reversed).unwrap(),
        vec![Import::RecoveryImported(w.id), Import::Imported(w.id)]
    );
    let store = Store::open(&file).unwrap();
    let restored = store.recovery(&w.id).unwrap().unwrap();
    assert_eq!(restored.state, State::decode(&row).unwrap().encode());
    assert_eq!(store.request_guard(&w.id).unwrap(), None);
    let run = Run::load(&wallet, &w.chain, &store, &file, &w.id, rate())
        .await
        .unwrap();
    let state = State::decode(&restored).unwrap();
    let was = w
        .run(&w.file())
        .await
        .requested(&State::decode(&row).unwrap())
        .unwrap();
    let now = run.requested(&state).unwrap();
    assert_eq!(was.claim_digest, now.claim_digest);
    assert_eq!(was.amount, now.amount);
}

/// Her recovery watching her request go by, block after block, leaves the
/// records of her contract as they were: they are written at once, paid for
/// at every hub, each time they change. Her timeout's step changes them.
#[tokio::test]
async fn a_recovery_that_only_watches_changes_no_record_until_it_steps() {
    let w = World::slim();
    w.funded_row();
    let o = w.holder.signed().unwrap();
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
    assert!(delay > 12, "{delay}");
    w.chain.to(5);
    assert_eq!(w.advance().await[0].stage, Stage::Requested);
    let (first, scanned) = (w.records(), w.state().from);
    assert_eq!(first.len(), 2);
    for tip in [8, 9, 12] {
        w.chain.to(tip);
        assert_eq!(w.advance().await[0].stage, Stage::Requested);
        assert_ne!(w.state().from, scanned, "the cursor moved at {tip}");
        assert_eq!(w.records(), first, "at {tip}");
    }
    w.chain.to(delay - 1);
    assert_eq!(w.advance().await[0].stage, Stage::TimingOut);
    let stepped = w.records();
    assert_ne!(stepped[1], first[1]);
    assert_eq!(stepped[0].body, first[0].body);
}

#[tokio::test]
async fn a_pending_request_stops_a_new_filing_even_after_eviction() {
    let w = ready_to_file().await;
    let r = w.r();
    *w.chain.mempool.lock().unwrap() = Ok(Some(r.clone()));
    let held = w.advance().await.remove(0);
    assert_eq!(held.stage, Stage::Claimed, "{held:?}");
    assert!(held.error.is_some());
    assert!(w.state().r.is_none());
    *w.chain.mempool.lock().unwrap() = Ok(None);
    assert_eq!(w.advance().await[0].stage, Stage::Claimed);
    assert!(w.chain.sent.lock().unwrap().is_empty());
    w.chain.mine(Some(r));
    assert_eq!(w.advance().await[0].stage, Stage::Lost);
    assert!(w.chain.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pending_request_confirmed_for_the_same_filing_is_adopted() {
    let w = ready_to_file().await;
    let file = w.file();
    let run = w.run(&file).await;
    let request = run.requested(&w.state()).unwrap();
    let r = run
        .o
        .request(&w.keys, request.amount, &request.claim_digest)
        .unwrap();
    *w.chain.mempool.lock().unwrap() = Ok(Some(r.clone()));
    assert_eq!(w.advance().await[0].stage, Stage::Published);
    assert_eq!(w.chain.sent.lock().unwrap()[0], r);
    let height = w.chain.mine(Some(r.clone()));
    let resumed = w.advance().await.remove(0);
    assert_eq!(resumed.error, None, "{resumed:?}");
    assert_eq!(w.state().r_height, Some(height));
    assert_eq!(w.state().r, Some(r));
}

#[tokio::test]
async fn an_invalid_pending_witness_creates_no_durable_guard() {
    let w = ready_to_file().await;
    let mut r = w.r();
    let mut witness: Vec<Vec<u8>> = r.input[0].witness.iter().map(<[u8]>::to_vec).collect();
    witness[0][0] ^= 1;
    r.input[0].witness = Witness::from_slice(&witness);
    *w.chain.mempool.lock().unwrap() = Ok(Some(r));
    let held = w.advance().await.remove(0);
    assert_eq!(held.stage, Stage::Claimed, "{held:?}");
    assert!(held
        .error
        .unwrap()
        .contains("invalid pending request signature"));
    assert_eq!(w.store.request_guard(&w.id).unwrap(), None);
}

#[tokio::test]
async fn a_conflicting_request_seen_after_signing_stops_publication() {
    let w = ready_to_file().await;
    assert_eq!(w.advance().await[0].stage, Stage::Published);
    w.chain.sent.lock().unwrap().clear();
    *w.chain.mempool.lock().unwrap() = Ok(Some(w.r()));
    let held = w.advance().await.remove(0);
    assert_eq!(held.stage, Stage::Published, "{held:?}");
    assert!(held.error.unwrap().contains("different claim"));
    assert!(w.chain.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_mempool_lookup_does_not_hold_an_unmarked_wallet_past_its_deadline() {
    let w = ready_to_file().await;
    *w.chain.mempool.lock().unwrap() = Err("node offline".into());
    let sent = w.advance().await.remove(0);
    assert_eq!(sent.stage, Stage::Published, "{sent:?}");
    let r = w.state().r.unwrap();
    *w.chain.mempool.lock().unwrap() = Ok(Some(r.clone()));
    w.chain.sent.lock().unwrap().clear();
    assert_eq!(w.advance().await[0].stage, Stage::Published);
    assert_eq!(w.chain.sent.lock().unwrap()[0], r);
}

/// Accepted behavior: the owner's confirmation that a restored copy is the
/// only one is the control, not the chain source. Once confirmed, the guard
/// row is gone, and a source that cannot look at pending requests (the
/// phone's light client) holds nothing, so the copy signs its request.
#[tokio::test]
async fn a_confirmed_restored_copy_signs_on_a_chain_source_that_cannot_look() {
    let w = ready_to_file().await;
    let c = licash_store::open(&w.file(), licash_store::Kind::Wallet).unwrap();
    Store::guard_restored(&c).unwrap();
    drop(c);
    assert_eq!(
        w.store.request_guard(&w.id).unwrap(),
        Some(crate::holder::store::RequestGuard::Restored)
    );
    w.store.confirm_unused(&w.id).unwrap();
    assert_eq!(w.store.request_guard(&w.id).unwrap(), None);
    w.chain.cannot_look.store(true, Ordering::SeqCst);
    let sent = w.advance().await.remove(0);
    assert_eq!(sent.stage, Stage::Published, "{sent:?}");
    assert_eq!(sent.error, None, "{sent:?}");
    assert!(w.state().r.is_some());
    assert_eq!(w.chain.sent.lock().unwrap()[0], w.state().r.unwrap());
}

#[tokio::test]
async fn a_block_arriving_after_the_scan_retries_before_signing() {
    let w = ready_to_file().await;
    w.chain.advance_after_mempool.store(true, Ordering::SeqCst);
    let held = w.advance().await.remove(0);
    assert_eq!(held.stage, Stage::Claimed, "{held:?}");
    assert!(held.error.unwrap().contains("chain advanced"));
    assert!(w.chain.sent.lock().unwrap().is_empty());
    assert_eq!(w.advance().await[0].stage, Stage::Published);
}

/// Her commitment's coins are the smallest that pay it, else the largest
/// joined, and a coin for a challenge stays hers besides, if she has one.
#[test]
fn commitment_coins_are_the_smallest_that_pay_and_leave_a_challenge_coin() {
    let sat = Amount::from_sat;
    let coins = [
        (outpoint(1), 200_000),
        (outpoint(2), 70_000),
        (outpoint(3), 20_000),
    ];
    // The smallest that pays, a challenge coin left.
    assert_eq!(
        commit_coins(&coins, sat(30_000), Some(sat(64_000))),
        Some(vec![outpoint(2)])
    );
    assert_eq!(
        commit_coins(&coins, sat(10_000), Some(sat(64_000))),
        Some(vec![outpoint(3)])
    );
    // The challenge coin the only one that pays: joined without it, if
    // they hold it.
    assert_eq!(
        commit_coins(&coins[1..], sat(30_000), Some(sat(64_000))),
        None
    );
    assert_eq!(
        commit_coins(&coins[1..], sat(30_000), None),
        Some(vec![outpoint(2)])
    );
    let joined = commit_coins(&coins, sat(240_000), None).unwrap();
    assert_eq!(joined, vec![outpoint(1), outpoint(2)]);
    // No single coin pays and the challenge's is kept: the others joined.
    let many = [
        (outpoint(1), 100_000),
        (outpoint(2), 15_000),
        (outpoint(3), 14_000),
    ];
    assert_eq!(
        commit_coins(&many, sat(25_000), Some(sat(64_000))),
        Some(vec![outpoint(2), outpoint(3)])
    );
    // Not afforded: nothing, whatever she holds.
    assert_eq!(commit_coins(&many, sat(500_000), None), None);
    assert_eq!(commit_coins(&many, sat(25_000), Some(sat(100_001))), None);
    assert_eq!(
        commit_coins(&many, sat(25_000), Some(sat(100_000))),
        Some(vec![outpoint(2), outpoint(3)])
    );
    assert_eq!(
        commit_coins(&many, sat(25_000), None),
        Some(vec![outpoint(1)])
    );
    assert_eq!(commit_coins(&[], sat(1), None), None);
}

#[test]
fn the_shortfall_leaves_a_separate_challenge_coin() {
    let short = |values: &[u64]| {
        let coins: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, v)| (outpoint(i as u8), *v))
            .collect();
        close_shortfall(&coins, Amount::from_sat(50_000), Amount::from_sat(64_000))
    };
    assert!(short(&[30_000, 30_000]).contains("separate coin of at least 64000"));
    assert!(short(&[200_000]).contains("add 50000 sat for closing fees"));
    assert!(short(&[70_000, 20_000]).contains("add 30000 sat for closing fees"));
    assert!(short(&[20_000]).contains("add 30000 sat for closing fees and a separate coin"));
}

/// No coin of hers on Bitcoin, no forced close: refused before her recovery
/// is kept, her notes taken or anything sent, the error naming what she needs.
#[tokio::test]
async fn a_forced_close_without_coins_of_hers_is_refused_before_anything_is_made() {
    let w = World::slim();
    let file = w.file();
    let refused = force_close(&w.wallet, &w.chain, &file, &w.id, rate())
        .await
        .unwrap_err();
    let refused = format!("{refused:#}");
    assert!(
        refused.contains("no forced close without coins of hers on Bitcoin")
            && refused.contains("holds 0 sat in 0 coin(s)")
            && refused.contains("nothing was started"),
        "{refused}"
    );
    assert!(w.store.recovery(&w.id).unwrap().is_none());
    assert!(w.chain.sent.lock().unwrap().is_empty());
}

/// A contract restored from a backup is not closed with its hub, as it is
/// not forced closed, before its owner confirms the old copy is unused: the
/// stale copy would ask a fold of notes it does not know of.
#[tokio::test]
async fn a_restored_contract_is_not_closed_before_its_copy_is_confirmed_unused() {
    let w = World::slim();
    let file = w.file();
    let c = licash_store::open(&file, licash_store::Kind::Wallet).unwrap();
    Store::guard_restored(&c).unwrap();
    drop(c);
    let refused = crate::holder::close(&w.wallet, &w.chain, &file, &w.id)
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("Restored backup"),
        "{refused:#}"
    );
    assert!(w.store.recovery(&w.id).unwrap().is_none());
    assert!(w.chain.sent.lock().unwrap().is_empty());

    w.store.confirm_unused(&w.id).unwrap();
    let past = crate::holder::close(&w.wallet, &w.chain, &file, &w.id)
        .await
        .unwrap_err();
    assert!(!format!("{past:#}").contains("Restored backup"), "{past:#}");
}

/// A contract ending (the tip at its request deadline) is forced closed by
/// no one: refused before her recovery is kept or anything is sent, so the
/// apps offer no forced close of it, and its reserve comes back at its close.
#[tokio::test]
async fn an_ending_contract_cannot_be_forced_closed() {
    let w = World::slim();
    let file = w.file();
    let deadline = w.holder.signed().unwrap().base.parts().graph.request_height;
    w.chain.to(deadline);
    let refused = force_close(&w.wallet, &w.chain, &file, &w.id, rate())
        .await
        .unwrap_err();
    let refused = format!("{refused:#}");
    assert!(
        refused.contains(&format!("its protection ended at block {deadline}")),
        "{refused}"
    );
    assert!(w.store.recovery(&w.id).unwrap().is_none());
    assert!(w.chain.sent.lock().unwrap().is_empty());
}

/// Coins that pay her publication are not enough without one besides for a
/// challenge's fee, which the gate counts, nor is a coin that pays only that.
#[tokio::test]
async fn the_gate_counts_a_coin_for_a_challenge_besides_the_one_that_pays() {
    for (values, afforded) in [
        (vec![200_000], false),
        (vec![20_000, 70_000], false),
        (vec![1_000, 2_000], false),
        (vec![200_000, 70_000], true),
        (vec![70_000, 70_000], true),
    ] {
        let w = World::slim();
        w.fund(&values).await;
        let file = w.file();
        let run = w.run(&file).await;
        let gate = run.coins_afford_close();
        assert_eq!(gate.is_ok(), afforded, "{values:?}: {gate:?}");
        if !afforded {
            let why = format!("{:#}", gate.unwrap_err());
            let held: u64 = values.iter().sum();
            assert!(
                why.contains(&format!("holds {held} sat")) && why.contains("64000"),
                "{why}"
            );
        }
        // Whichever, nothing set aside, nothing kept.
        assert!(w.store.recovery(&w.id).unwrap().is_none());
        assert!(w
            .wallet
            .silent_coins()
            .unwrap()
            .iter()
            .all(|c| c.spending.is_none()));
    }
    // Before the slim graph, her purse pays and no coin of hers is asked.
    let old = World::new();
    let file = old.file();
    old.run(&file).await.coins_afford_close().unwrap();
}

#[tokio::test]
async fn a_close_cannot_count_another_recoverys_challenge_coin() {
    let w = World::slim();
    let coins = w.fund(&[200_000, 70_000]).await;
    let file = w.file();
    let run = w.run(&file).await;
    run.coins_afford_close().unwrap();
    let other = challenge_marker(&[77; 32]);
    w.wallet.reserve_silent(&coins[1], &other).unwrap();
    assert!(run.coins_afford_close().is_err());
    assert!(w
        .wallet
        .reserve_silent(&coins[1], &challenge_marker(&w.id))
        .is_err());
    assert!(w.chain.sent.lock().unwrap().is_empty());
    w.wallet.abandon_silent(&other).unwrap();
    run.coins_afford_close().unwrap();
}

/// Her request of the slim graph hands her its slot and its anchor and no
/// purse: her commitment spends coins of her wallet's, the smallest that pays
/// it and the coin for a challenge left, and her publication spends R's
/// slot and anchor and her commitment's two outputs, its fee coin the
/// rate's whole, change back to her wallet.
#[tokio::test]
async fn her_publication_is_paid_by_the_coin_her_commitment_spends() {
    let w = World::slim();
    let coins = w.fund(&[200_000, 70_000]).await;
    let file = w.file();
    let run = w.run(&file).await;
    let r = w.r();
    assert_eq!(r.output.len(), PURSE_VOUT as usize, "no purse in R");
    let filing = one_note_filing(&run.o, 4);
    let state = State::default();
    let (p, prevouts, c) = run.build_p(&r, &filing, None, &state, false).unwrap();
    let c = c.expect("a commitment");
    // Her commitment: the coin of 70,000, the filing's coin and the rest
    // hers, at 1 sat/vB; not signed yet (her wallet sets nothing aside).
    assert_eq!(
        c.input
            .iter()
            .map(|i| i.previous_output)
            .collect::<Vec<_>>(),
        vec![coins[1]]
    );
    assert!(c.input.iter().all(|i| unsigned(&i.witness)));
    assert_eq!(c.output[dispute::COMMITTED as usize].value, DUST);
    let fee_script = dispute::fee_script(&w.keys.party.payment).unwrap();
    assert_eq!(
        c.output[dispute::COMMITTED as usize + 1].script_pubkey,
        fee_script
    );
    let c_fee = 70_000 - c.output.iter().map(|o| o.value.to_sat()).sum::<u64>();
    assert_eq!(Amount::from_sat(c_fee), commitment_fee(&c));
    assert!(w
        .wallet
        .silent_coins()
        .unwrap()
        .iter()
        .all(|c| c.spending.is_none()));
    // Her publication spends R's slot and anchor and C's two outputs, and
    // no coin of hers besides: the coin of 200,000 stays for a challenge.
    let at = |tx: &Transaction, vout| OutPoint {
        txid: tx.compute_txid(),
        vout,
    };
    assert_eq!(
        p.input
            .iter()
            .map(|i| i.previous_output)
            .collect::<Vec<_>>(),
        vec![
            at(&r, 2),
            at(&r, 1),
            at(&c, dispute::COMMITTED),
            at(&c, dispute::COMMITTED + 1)
        ]
    );
    assert_eq!(prevouts.len(), 4);
    // Her terminals' fee coin is the rate's, not a share of what R hands her.
    assert_eq!(p.output[0].value, run.terminal_fee().unwrap());
    assert_eq!(p.output[0].script_pubkey, fee_script);
    // The package pays its rate: R, C and P together at 2 sat/vB at least,
    // the hub's P signed as it goes ([`Run::sign`]).
    let request = presign(&run.o.set, "request").unwrap();
    let r_fee = request.prevout.value - r.output.iter().map(|o| o.value).sum::<Amount>();
    let p_fee = prevouts.iter().map(|o| o.value).sum::<Amount>()
        - p.output.iter().map(|o| o.value).sum::<Amount>();
    let mut signed = p.clone();
    for i in 1..signed.input.len() {
        if i != 2 {
            signed.input[i].witness = Witness::from_slice(&[[0u8; 64]]);
        }
    }
    let vsize = (r.vsize() + c.vsize() + signed.vsize()) as u64;
    let paid = r_fee.to_sat() + c_fee + p_fee.to_sat();
    assert!(
        paid >= 2 * vsize - 2 * (c.vsize() as u64),
        "{paid} sat for {vsize} vB"
    );
    // Short of coins, none is made: no coin is signed or left half-spent.
    let poor = World::slim();
    poor.fund(&[1_000]).await;
    let file = poor.file();
    let run = poor.run(&file).await;
    let e = run
        .build_p(&poor.r(), &filing, None, &State::default(), false)
        .unwrap_err();
    assert!(
        format!("{e:#}").contains("no coins of hers on Bitcoin"),
        "{e:#}"
    );
    assert!(e.downcast_ref::<Short>().is_none());
}

/// Her commitment's coins are signed when P is, her wallet setting them
/// aside, and R, C and P go out as one package, C signed; her coin for the
/// challenge set aside once published.
#[tokio::test]
async fn her_commitment_is_signed_by_her_wallet_and_sent_with_her_request() {
    let mut w = World::slim();
    w.chain.packages = true;
    let coins = w.fund(&[200_000, 70_000]).await;
    let file = w.file();
    let (r, filing, p, prevouts, c) = {
        let run = w.run(&file).await;
        let r = w.r();
        let filing = one_note_filing(&run.o, 4);
        let (p, prevouts, c) = run
            .build_p(&r, &filing, None, &State::default(), false)
            .unwrap();
        (r, filing, p, prevouts, c.unwrap())
    };
    w.start(
        Stage::Signing,
        &State {
            amount: 4,
            filing: Some(hex::encode(
                filing.to_bytes(Format::of(&w.holder.signed().unwrap().base)),
            )),
            r: Some(r.clone()),
            p: Some(p.clone()),
            c: Some(c.clone()),
            prevouts,
            ..State::default()
        },
    );
    let progressed = w.advance().await;
    assert_eq!(progressed[0].error, None, "{progressed:?}");
    let state = w.state();
    let signed = state.c.clone().unwrap();
    assert_eq!(signed.compute_txid(), c.compute_txid());
    assert!(signed
        .input
        .iter()
        .all(|i| !unsigned(&i.witness) && i.witness.len() == 1));
    let sent = w.chain.packaged.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{progressed:?}");
    assert_eq!(sent[0][0], r);
    assert_eq!(sent[0][1], signed);
    assert_eq!(sent[0][2].compute_txid(), p.compute_txid());
    let held = w.wallet.silent_coins().unwrap();
    let spending = |op: OutPoint| held.iter().find(|c| c.outpoint == op).unwrap().spending;
    assert_eq!(spending(coins[1]), Some(c.compute_txid()));
    assert_eq!(spending(coins[0]), Some(challenge_marker(&w.id)));
}

/// Her claim's slot reclaimed, P never published: what is left her is R's
/// anchor and her commitment's rest, her own coin and no purse, swept with
/// her payout as any.
#[tokio::test]
async fn a_reclaimed_slot_leaves_her_anchor_and_her_commitments_rest_and_no_purse() {
    let w = World::slim();
    let coins = w.fund(&[70_000]).await;
    let r = w.r();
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
    let c = tx(coins[0], vec![coin(330), coin(60_000)]);
    let payout = tx(OutPoint::null(), vec![coin(1_000)]);
    let rest = OutPoint {
        txid: c.compute_txid(),
        vout: dispute::COMMITTED + 1,
    };
    let anchor = OutPoint {
        txid: r.compute_txid(),
        vout: 1,
    };
    let state = State {
        amount: 4096,
        r: Some(r.clone()),
        r_height: Some(0),
        c: Some(c.clone()),
        reclaimed: true,
        payout: Some(payout.clone()),
        ..State::default()
    };
    // Her terminals' fee coin, and what a sweep takes: no purse of R's.
    assert_eq!(fee_coin(&state).unwrap().0, rest);
    let left: Vec<_> = left_over(&state, rate())
        .unwrap()
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(left, vec![anchor, rest]);
    // The anchor and the rest swept, the payout's own spent coin left out.
    let spent = Transaction {
        input: vec![TxIn {
            previous_output: rest,
            ..TxIn::default()
        }],
        ..payout.clone()
    };
    let left: Vec<_> = left_over(
        &State {
            payout: Some(spent),
            ..state
        },
        rate(),
    )
    .unwrap()
    .into_iter()
    .map(|c| c.0)
    .collect();
    assert_eq!(left, vec![anchor]);
}

/// A fold of a claim of nothing leaves her no output of the slim graph:
/// the hub's alone, not hers, and not taken for it. A claim pays hers first.
#[tokio::test]
async fn a_fold_of_nothing_has_no_output_of_hers_in_the_slim_graph() {
    let w = World::slim();
    let file = w.file();
    let run = w.run(&file).await;
    let hers = ScriptBuf::from_bytes(run.o.base.parts().parties[0].payout_script.clone());
    let none = crate::fold(&run.o.babe, &run.o.funding, Amount::ZERO, Amount::ZERO).unwrap();
    assert_eq!(none.tx.output.len(), 1);
    assert_ne!(none.tx.output[0].script_pubkey, hers);
    assert_eq!(run.fold_output(&State::default()).unwrap(), None);
    let state = State {
        amount: 4096,
        ..State::default()
    };
    let out = run.fold_output(&state).unwrap().unwrap();
    assert_eq!(
        (out.value, out.script_pubkey),
        (Amount::from_sat(4096), hers)
    );
    // Before the slim graph, her reserve was hers in the first output.
    let old = World::new();
    let file = old.file();
    let run = old.run(&file).await;
    assert!(run.fold_output(&State::default()).unwrap().is_some());
}

/// The hub's assertion of the slim graph is signed with a Winternitz key:
/// read by her as the script reads it, its digits of π1 the proof's, no
/// preimages and no π2 and π3 on chain (π1 alone, as since graph 16), which
/// she is shown instead; her challenge reveals what it signed.
#[test]
fn the_hubs_winternitz_assertion_is_read_and_challenged_by_her() {
    let saved = crate::testing::opened_slim();
    let (o, keys) = signed_of(saved);
    let ctx = Context {
        tip: 0,
        trust: Trust::mock(),
    };
    let hub = Hub::load(&saved.hub, &ctx).unwrap();
    let proof = lichen_babe::statement::mock_prove(
        lichen_babe::Suite::Bn254,
        &licash_contract::graph::journal(&o.base),
    );
    let assertion = hub.signed().unwrap().assert(hub.keys(), &proof).unwrap();
    let read = o.babe.assertion(&assertion).unwrap();
    assert!(read.wots.is_some() && read.preimages.is_empty());
    assert_eq!(
        read.digits,
        licash_contract::dispute::asserted_digits(&proof)
    );
    let (pi2, pi3) = lichen_babe::statement::pi23_to_bytes(&proof);
    assert!(o
        .verify_assertion_with(&assertion, &[pi2, pi3].concat())
        .unwrap());
    let challenge = o.challenge(&keys, &assertion).unwrap();
    eprintln!("graph 18 challenge_assert: {} vB", challenge.vsize());
    assert!(challenge.vsize() as u64 <= CHALLENGE_VB);
    // An assertion whose first signature is stripped reads as none.
    let mut altered = assertion.clone();
    let mut witness: Vec<_> = altered.input[0]
        .witness
        .iter()
        .map(<[u8]>::to_vec)
        .collect();
    witness[0] = vec![];
    altered.input[0].witness = Witness::from_slice(&witness);
    assert!(o.babe.assertion(&altered).is_err() || o.challenge(&keys, &altered).is_err());
}

/// A close on a fold, asked to be forced closed instead, is gated as a new
/// one is: without coins of hers it is refused and the fold stays as it
/// was (still folding, no error on its row); with them it moves on.
#[tokio::test]
async fn a_fold_forced_closed_is_gated_like_a_new_forced_close() {
    let w = World::slim();
    let file = w.file();
    let state = State {
        amount: 4,
        ..State::default()
    };
    w.start(Stage::Folding, &state);
    let before = w.store.recovery(&w.id).unwrap().unwrap();
    let refused = force_close(&w.wallet, &w.chain, &file, &w.id, rate())
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("no forced close without coins of hers on Bitcoin"),
        "{refused:#}"
    );
    let after = w.store.recovery(&w.id).unwrap().unwrap();
    assert_eq!(
        (&after.stage, after.irrevocable, &after.state, &after.error),
        (
            &before.stage,
            before.irrevocable,
            &before.state,
            &before.error
        )
    );
    assert_eq!(after.error, None);
    assert!(w.chain.sent.lock().unwrap().is_empty());
    // With coins, it is closed on her claim as it ever was.
    w.fund(&[200_000, 70_000]).await;
    let _ = force_close(&w.wallet, &w.chain, &file, &w.id, rate()).await;
    let moved = w.store.recovery(&w.id).unwrap().unwrap();
    assert_ne!(moved.stage, Stage::Folding.as_str());
}

/// The hub did not fold by the block a forced close is planned for: without
/// coins of hers the close is not started and the fold is kept (told what she
/// needs and by when, nothing sent); each round asks again, and her coins
/// moving it on to the claim filed on Bitcoin, the message gone.
#[tokio::test]
async fn an_unfolded_close_waits_for_her_coins_then_files_her_claim() {
    let w = World::slim();
    let file = w.file();
    w.start(
        Stage::Folding,
        &State {
            amount: 4096,
            ..State::default()
        },
    );
    // Her contract's funding in a block, its collateral unspent.
    w.chain
        .mine(Some(w.holder.signed().unwrap().funding.clone()));
    let force_at = w.run(&file).await.force_at(0).unwrap();
    w.chain.to(force_at);
    let held = w.advance().await.remove(0);
    assert_eq!(held.stage, Stage::Folding, "{held:?}");
    let told = held.error.as_deref().unwrap();
    let deadline = w.holder.signed().unwrap().base.parts().graph.request_height;
    assert!(
        told.contains("the hub did not fold her contract in time")
            && told.contains("no forced close without coins of hers on Bitcoin")
            && told.contains(&format!("by block {deadline}")),
        "{told}"
    );
    assert!(w.chain.sent.lock().unwrap().is_empty());
    assert!(w.store.recovery(&w.id).unwrap().unwrap().irrevocable);
    // Asked again: the same.
    assert_eq!(w.advance().await[0].stage, Stage::Folding);
    // Coins: on to her claim, as ever.
    w.fund(&[200_000, 70_000]).await;
    let moved = w.advance().await.remove(0);
    assert_ne!(moved.stage, Stage::Folding, "{moved:?}");
    assert!(
        !moved
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no forced close without coins")),
        "{moved:?}"
    );
}

/// The hub's fold, late, while her close is held for lack of coins, settles
/// it as any fold does.
#[tokio::test]
async fn a_late_fold_settles_a_close_held_for_lack_of_coins() {
    let w = World::slim();
    let file = w.file();
    let state = State {
        amount: 4096,
        ..State::default()
    };
    w.start(Stage::Folding, &state);
    // Her contract's funding in a block, its collateral unspent.
    w.chain
        .mine(Some(w.holder.signed().unwrap().funding.clone()));
    let force_at = w.run(&file).await.force_at(0).unwrap();
    w.chain.to(force_at);
    assert_eq!(w.advance().await[0].stage, Stage::Folding);
    let o = w.holder.signed().unwrap();
    let mut fold = crate::fold(&o.babe, &o.funding, Amount::from_sat(4096), Amount::ZERO)
        .unwrap()
        .tx;
    fold.input[0].witness = Witness::from_slice(&[[1u8; 64]]);
    w.chain.mine(Some(fold));
    let done = w.advance().await.remove(0);
    assert_eq!(done.stage, Stage::Done, "{done:?}");
    assert!(w.chain.sent.lock().unwrap().is_empty());
}

impl World {
    /// Notes of `sats` each (whole satoshis) under the contract's keyset,
    /// held in her wallet at its hub, which it reaches by no network: a close
    /// can plan with them, not consolidate them.
    fn hold(&self, sats: &[u64]) {
        let keyset = *self.holder.signed().unwrap().base.parts().keyset.id();
        let c = rusqlite::Connection::open(self.file()).unwrap();
        c.execute(
            "INSERT INTO hubs (id, info, updated_at) VALUES (1, '{}', 0)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO keysets (id, hub, bytes) VALUES (?1, 1, x'00')",
            [keyset.as_slice()],
        )
        .unwrap();
        for (i, sat) in sats.iter().enumerate() {
            let mut id = [0u8; 64];
            id[0] = i as u8 + 1;
            c.execute(
                "INSERT INTO notes (id, keyset, amount, blinding, issuance, proposal, ephemeral,
                    branch, position, added_at)
                 VALUES (?1, ?2, ?3, zeroblob(32), x'00', x'00', x'00', 0, ?4, 0)",
                rusqlite::params![
                    id.as_slice(),
                    keyset.as_slice(),
                    (sat * 1000) as i64,
                    i as i64
                ],
            )
            .unwrap();
        }
    }

    fn untaken(&self) -> usize {
        let c = rusqlite::Connection::open(self.file()).unwrap();
        c.query_row(
            "SELECT COUNT(*) FROM notes WHERE spent_by IS NULL",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap() as usize
    }
}

/// A contract of hers holding no notes is previewed as a fold of her reserve
/// alone: no claim, no notes, no consolidation, nothing kept at the hub.
#[test]
fn a_close_of_no_notes_is_previewed_as_her_reserve_alone() {
    let w = World::slim();
    let preview = crate::holder::close_preview(&w.wallet, &w.file(), &w.id, 0).unwrap();
    assert_eq!(
        preview,
        crate::holder::ClosePreview {
            claim: 0,
            reserve: Some(0),
            notes: 0,
            consolidation_fee_msat: None,
            kept_msat: 0,
            pinned: false,
        }
    );
    let w = World::new();
    let preview = crate::holder::close_preview(&w.wallet, &w.file(), &w.id, 0).unwrap();
    assert!(preview.reserve.is_some_and(|r| r > 0), "{preview:?}");
    assert_eq!((preview.claim, preview.notes), (0, 0));
}

/// Her notes of the contract's keyset are previewed whole, within its cap,
/// as the close will take them: what is left of them is kept at the hub.
#[test]
fn a_close_is_previewed_with_the_notes_it_takes_and_what_it_leaves() {
    let w = World::slim();
    let cap = u64::from(w.holder.signed().unwrap().base.parts().cap);
    assert!(cap > 3000);
    w.hold(&[2000, 1000, cap]);
    let preview = crate::holder::close_preview(&w.wallet, &w.file(), &w.id, 0).unwrap();
    assert_eq!((preview.claim, preview.notes), (cap, 1));
    assert_eq!(preview.consolidation_fee_msat, None);
    assert_eq!(preview.kept_msat, 3000 * 1000);
    assert!(!preview.pinned);
}

/// A close signed before is previewed as it was pinned, whatever her notes
/// have become.
#[test]
fn a_close_signed_before_is_previewed_as_pinned() {
    let w = World::slim();
    w.hold(&[1000]);
    w.start(
        Stage::Folding,
        &State {
            amount: 1500,
            notes: vec!["aa".into(), "bb".into()],
            ..State::default()
        },
    );
    let preview = crate::holder::close_preview(&w.wallet, &w.file(), &w.id, 0).unwrap();
    assert_eq!(
        (preview.claim, preview.notes, preview.pinned),
        (1500, 2, true)
    );
    assert_eq!(preview.consolidation_fee_msat, None);
    assert_eq!(preview.kept_msat, 1000 * 1000);
}

/// A close that pays her less than the `least` she was shown is refused
/// before a row is kept, a note taken or anything sent.
#[tokio::test]
async fn a_close_that_pays_less_than_shown_is_refused_before_anything_is_taken() {
    let w = World::slim();
    w.hold(&[2000, 1000]);
    let shown = crate::holder::close_preview(&w.wallet, &w.file(), &w.id, 0).unwrap();
    assert_eq!(shown.claim, 3000);
    let refused = crate::holder::close_at_least(&w.wallet, &w.chain, &w.file(), &w.id, 3001)
        .await
        .unwrap_err();
    assert_eq!(format!("{refused:#}"), crate::holder::CLAIM_CHANGED);
    assert!(w.store.recovery(&w.id).unwrap().is_none());
    assert!(w.chain.sent.lock().unwrap().is_empty());
    assert_eq!(w.untaken(), 2);
}

/// A close that no notes make pays less than any `least` above nothing.
#[tokio::test]
async fn a_close_of_no_notes_refuses_any_claim_asked() {
    let w = World::slim();
    let refused = crate::holder::close_at_least(&w.wallet, &w.chain, &w.file(), &w.id, 1)
        .await
        .unwrap_err();
    assert_eq!(format!("{refused:#}"), crate::holder::CLAIM_CHANGED);
    assert!(w.store.recovery(&w.id).unwrap().is_none());
}
