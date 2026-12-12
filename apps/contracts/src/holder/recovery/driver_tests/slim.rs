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

/// A filing of one note of 4 sat under the contract's keyset, as her
/// wallet's recovery makes (`Run::filing`), its claim of 4.
fn one_note_filing(o: &Opening) -> Filing {
    use licash::note::{Derivation, HoldRoot, IssuerKeys, Note};
    let p = o.base.parts();
    let point =
        |n: u64| licash::crypto::Point::from_projective(&licash::crypto::generator_mul(&n.into()));
    let issuer = IssuerKeys::from_seed(&[7; 32], 0);
    let hold = HoldRoot::from_seed(&[7; 32]).unwrap();
    let d = Derivation::derive(Msat::sats(4), point(41), hold.public(), &[3; 32], 0).unwrap();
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
        4,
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
    assert_eq!(commit_coins(&[], sat(1), None), None);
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
    let filing = one_note_filing(&run.o);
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
        let filing = one_note_filing(&run.o);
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
    let proof = lichen_babe::statement::mock_prove(&licash_contract::graph::journal(&o.base));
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
