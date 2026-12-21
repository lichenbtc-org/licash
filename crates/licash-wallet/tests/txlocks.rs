#[path = "experiments/delayed.rs"]
mod delayed;
#[allow(dead_code)]
mod net;

use std::sync::Arc;

use bitcoin::{
    absolute::LockTime, hashes::Hash, transaction, Amount, OutPoint, ScriptBuf, Sequence,
    Transaction, TxIn, TxOut, Witness,
};
use licash::claim::Branch;
use licash::spend::ChainProfile;
use licash_api::{Code, Settled, SpendFee};
use licash_hub::Timing;
use licash_wallet::{
    ClaimSlot, Error, LockState, Msat, Protection, TxExpected, TxHandover, TxLockTerms,
    Uncertified, Wallet,
};
use net::{Fault, Link, Net, HUB, TIMING};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};

struct Party {
    _dir: tempfile::TempDir,
    wallet: Wallet<Link>,
}

impl std::ops::Deref for Party {
    type Target = Wallet<Link>;
    fn deref(&self) -> &Wallet<Link> {
        &self.wallet
    }
}

async fn party(net: &Arc<Net>, seed: u8) -> Party {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    Party { _dir: dir, wallet }
}

/// What a wallet of contracts says of a transaction lock.
fn protect(wallet: &Wallet<Link>, net: &Net, protection: Protection) {
    wallet.guard_reveals(Arc::new(move |r| match r.tx {
        Some(_) => Ok(protection.clone()),
        None => Ok(Protection::NoContract),
    }));
    let view = net.view(HUB);
    wallet.see_checkpoints(Arc::new(move |height| {
        let checkpoint = view.checkpoint(height);
        Box::pin(async move { Ok(checkpoint) })
    }));
}

/// The taker Alice with a note of 100, three makers, a gate open.
async fn coinjoin() -> (Arc<Net>, Party, [Party; 3]) {
    let net = Net::new();
    net.start(HUB, FEE);
    net.open_gate(HUB);
    let alice = party(&net, 1).await;
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    let makers = [
        party(&net, 2).await,
        party(&net, 3).await,
        party(&net, 4).await,
    ];
    for maker in &makers {
        protect(maker, &net, Protection::Claimable);
    }
    (net, alice, makers)
}

const AMOUNTS: [u64; 3] = [10, 7, 5];

fn spending(prevs: &[(u8, u32)], tag: u8) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: LockTime::ZERO,
        input: prevs
            .iter()
            .map(|(p, v)| TxIn {
                previous_output: OutPoint {
                    txid: bitcoin::Txid::from_byte_array([*p; 32]),
                    vout: *v,
                },
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            })
            .collect(),
        output: vec![TxOut {
            value: Amount::from_sat(1000 + u64::from(tag)),
            script_pubkey: ScriptBuf::from_bytes(vec![0x51; 1]),
        }],
    }
}

/// The CoinJoin the lock waits for, and a transaction that conflicts with it.
fn x_tx() -> Transaction {
    spending(&[(1, 0), (2, 0)], 1)
}

fn y_tx() -> Transaction {
    spending(&[(2, 0), (3, 0)], 2)
}

fn bytes(tx: &Transaction) -> Vec<u8> {
    bitcoin::consensus::serialize(tx)
}

fn txid(tx: &Transaction) -> [u8; 32] {
    tx.compute_txid().to_byte_array()
}

fn expected(amount: u64, x: &Transaction) -> TxExpected {
    TxExpected {
        txid: txid(x),
        amount: Msat::sats(amount),
        min_depth: 1,
        latest_expiry: u32::MAX,
    }
}

fn payees(makers: &[Party; 3]) -> Vec<(licash::address::Address, Msat)> {
    makers
        .iter()
        .zip(AMOUNTS)
        .map(|(m, a)| (m.address(), Msat::sats(a)))
        .collect()
}

/// A lock on X paying the three makers, and each maker's handover accepted.
async fn locked_and_accepted(
    net: &Arc<Net>,
    alice: &Party,
    makers: &[Party; 3],
) -> (licash_wallet::Lock, Vec<TxHandover>) {
    let x = x_tx();
    let (lock, handovers) = alice
        .lock_tx(HUB, &payees(makers), &bytes(&x), TxLockTerms::default())
        .await
        .unwrap();
    assert_eq!(handovers.len(), 3);
    for ((maker, handover), amount) in makers.iter().zip(&handovers).zip(AMOUNTS) {
        let owed = maker
            .accept_tx_lock(&handover.to_bytes(), &expected(amount, &x))
            .await
            .unwrap();
        assert_eq!(
            (owed.txid, owed.amount, owed.settled),
            (txid(&x), Msat::sats(amount), None)
        );
    }
    let _ = net;
    (lock, handovers)
}

fn held(wallet: &Wallet<Link>) -> Msat {
    wallet
        .balance()
        .unwrap()
        .first()
        .map_or(Msat::ZERO, |b| b.available)
}

#[tokio::test]
async fn a_taker_locks_three_makers_and_each_accepts_its_handover() {
    let (net, alice, makers) = coinjoin().await;
    let (lock, handovers) = locked_and_accepted(&net, &alice, &makers).await;
    assert!(lock.tx && lock.state == LockState::Locked);
    assert_eq!(lock.amount, Msat::sats(22));
    // Nothing is paid before the transaction is seen.
    for maker in &makers {
        assert_eq!(held(maker), Msat::ZERO);
        assert_eq!(maker.owed_tx_locks().unwrap().len(), 1);
    }
    // A handover is compact bytes, read back whole.
    let first = handovers[0].to_bytes();
    assert_eq!(TxHandover::from_bytes(&first).unwrap(), handovers[0]);
    assert_eq!(&first[..5], b"LCTL\x01");
    // What a claim recovers of it, as the application plans a forced close
    // by: the payee's output, the payer's refund (the more of its two
    // branches).
    let watches = alice.tx_watches().unwrap();
    assert_eq!(
        (watches[0].payer, watches[0].value, watches[0].hub.as_str()),
        (true, Msat::sats(100 - 2), HUB)
    );
    let watches = makers[1].tx_watches().unwrap();
    assert_eq!(
        (watches[0].payer, watches[0].value),
        (false, Msat::sats(AMOUNTS[1]))
    );
    // Accepting it again is the same lock.
    let again = makers[0]
        .accept_tx_lock(&first, &expected(AMOUNTS[0], &x_tx()))
        .await
        .unwrap();
    assert_eq!(makers[0].owed_tx_locks().unwrap(), vec![again]);
}

#[tokio::test]
async fn a_default_transaction_lock_is_buried_as_deep_as_the_hub_asks_of_one() {
    let net = Net::new();
    net.start_timed(
        HUB,
        FEE,
        Timing {
            tx_min_depth: 4,
            ..TIMING
        },
    );
    net.open_gate(HUB);
    let alice = party(&net, 1).await;
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    let maker = party(&net, 2).await;
    protect(&maker, &net, Protection::Claimable);
    let x = x_tx();
    let (_, handovers) = alice
        .lock_tx(
            HUB,
            &[(maker.address(), Msat::sats(AMOUNTS[0]))],
            &bytes(&x),
            TxLockTerms::default(),
        )
        .await
        .unwrap();
    let owed = maker
        .accept_tx_lock(&handovers[0].to_bytes(), &expected(AMOUNTS[0], &x))
        .await
        .unwrap();
    assert_eq!(owed.depth, 4);
    // A depth given above the hub's least stands.
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    let y = y_tx();
    let (_, handovers) = alice
        .lock_tx(
            HUB,
            &[(maker.address(), Msat::sats(AMOUNTS[1]))],
            &bytes(&y),
            TxLockTerms {
                depth: Some(6),
                ..TxLockTerms::default()
            },
        )
        .await
        .unwrap();
    let owed = maker
        .accept_tx_lock(&handovers[0].to_bytes(), &expected(AMOUNTS[1], &y))
        .await
        .unwrap();
    assert_eq!(owed.depth, 6);
}

#[tokio::test]
async fn a_handover_that_is_not_what_was_expected_is_refused_and_nothing_recorded() {
    let (net, alice, makers) = coinjoin().await;
    let x = x_tx();
    let (_, handovers) = alice
        .lock_tx(HUB, &payees(&makers), &bytes(&x), TxLockTerms::default())
        .await
        .unwrap();
    let bob = &makers[0];
    let blob = handovers[0].to_bytes();
    let refused = |e: Error, why: &str| {
        assert!(
            matches!(&e, Error::Invalid(m) if m.contains(why)),
            "{e}, not {why}"
        );
    };
    let ask = |blob: Vec<u8>, expected: TxExpected| {
        let bob = &bob;
        async move { bob.accept_tx_lock(&blob, &expected).await.unwrap_err() }
    };
    // The wrong amount.
    let e = ask(blob.clone(), expected(AMOUNTS[0] + 1, &x)).await;
    refused(e, "pays");
    // The wrong transaction.
    let e = ask(blob.clone(), expected(AMOUNTS[0], &y_tx())).await;
    refused(e, "another transaction");
    // Buried less deep than expected.
    let deep = TxExpected {
        min_depth: 2,
        ..expected(AMOUNTS[0], &x)
    };
    refused(ask(blob.clone(), deep).await, "depth");
    // Expiring later than expected.
    let soon = TxExpected {
        latest_expiry: 5,
        ..expected(AMOUNTS[0], &x)
    };
    refused(ask(blob.clone(), soon).await, "expires");
    // Another payee's handover: it pays this wallet nothing there.
    let e = ask(handovers[1].to_bytes(), expected(AMOUNTS[1], &x)).await;
    refused(e, "does not pay the wallet one output");
    // The right handover at the wrong position.
    let moved = TxHandover {
        index: handovers[0].index ^ 1,
        ..handovers[0].clone()
    };
    let e = ask(moved.to_bytes(), expected(AMOUNTS[0], &x)).await;
    refused(e, "does not pay the wallet one output");
    // A certificate or a signature that is not the hub's.
    let mut forged = handovers[0].clone();
    *forged.certificate.last_mut().unwrap() ^= 1;
    assert!(ask(forged.to_bytes(), expected(AMOUNTS[0], &x))
        .await
        .to_string()
        .contains("protocol"));
    let mut forged = handovers[0].clone();
    forged.signatures[0][0] ^= 1;
    assert!(ask(forged.to_bytes(), expected(AMOUNTS[0], &x))
        .await
        .to_string()
        .contains("protocol"));
    // Another transaction's bytes under the same terms.
    let mut swapped = handovers[0].clone();
    swapped.transaction = bytes(&y_tx());
    refused(
        ask(swapped.to_bytes(), expected(AMOUNTS[0], &x)).await,
        "another transaction",
    );
    // Bytes that are not a handover: cut, of another tag, version or longer.
    for bad in [
        blob[..blob.len() - 1].to_vec(),
        [b"XXXX".as_slice(), &blob[4..]].concat(),
        [&blob[..4], &[2], &blob[5..]].concat(),
        [blob.clone(), vec![0]].concat(),
        vec![],
    ] {
        refused(ask(bad, expected(AMOUNTS[0], &x)).await, "handover");
    }
    assert!(bob.owed_tx_locks().unwrap().is_empty());
    let _ = net;
}

#[tokio::test]
async fn a_lock_no_graph_20_contract_protects_is_refused_as_unprotected() {
    let (net, alice, makers) = coinjoin().await;
    let x = x_tx();
    let (_, handovers) = alice
        .lock_tx(HUB, &payees(&makers), &bytes(&x), TxLockTerms::default())
        .await
        .unwrap();
    let blob = handovers[0].to_bytes();
    // No contract known to the wallet at all.
    let bare = party(&net, 2).await;
    let e = bare
        .accept_tx_lock(&blob, &expected(AMOUNTS[0], &x))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("unprotected"), "{e}");
    // Contracts of a graph before 20, or none at this hub.
    for protection in [
        Protection::NoContract,
        Protection::Unclaimable("contract 1 reads graph 19".into()),
    ] {
        protect(&bare, &net, protection);
        let e = bare
            .accept_tx_lock(&blob, &expected(AMOUNTS[0], &x))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("unprotected"), "{e}");
        assert!(bare.owed_tx_locks().unwrap().is_empty());
    }
    // Claimable, but the checkpoint is not of the chain the wallet sees.
    bare.guard_reveals(Arc::new(|_| Ok(Protection::Claimable)));
    let view = net.view(HUB);
    bare.see_checkpoints(Arc::new(move |_| {
        let checkpoint = view.checkpoint(3);
        Box::pin(async move { Ok(checkpoint) })
    }));
    let e = bare
        .accept_tx_lock(&blob, &expected(AMOUNTS[0], &x))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("not of the chain"), "{e}");
}

/// A hub that refuses a transaction lock may hold its request signed: the
/// request is voided, and its refund kept, not its notes freed.
#[tokio::test]
async fn a_transaction_lock_its_hub_refuses_is_voided_and_its_refund_kept() {
    let (net, alice, makers) = coinjoin().await;
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let refused = alice
        .lock_tx(
            HUB,
            &payees(&makers),
            &bytes(&x_tx()),
            TxLockTerms::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, Error::Refused { .. }), "{refused:?}");
    let locks = alice.locks().unwrap();
    assert!(
        matches!(&locks[0].state, LockState::Voided(_)),
        "{:?}",
        locks[0].state
    );
    assert_eq!(held(&alice), Msat::sats(100 - 2));
    let followed = alice.follow_lock(&locks[0].id).await.unwrap();
    assert_eq!(followed.state, locks[0].state);
}

#[tokio::test]
async fn a_hub_without_the_gate_takes_no_transaction_lock_and_nothing_is_taken() {
    let net = Net::new();
    net.start(HUB, FEE);
    let alice = party(&net, 1).await;
    alice.receive(&net.pay(HUB, &alice.address(), 100)).unwrap();
    let makers = [
        party(&net, 2).await,
        party(&net, 3).await,
        party(&net, 4).await,
    ];
    let before = held(&alice);
    let e = alice
        .lock_tx(
            HUB,
            &payees(&makers),
            &bytes(&x_tx()),
            TxLockTerms::default(),
        )
        .await
        .unwrap_err();
    assert!(e.to_string().contains("tx-locks"), "{e}");
    assert_eq!(held(&alice), before);
    assert!(alice.locks().unwrap().is_empty());
}

#[tokio::test]
async fn the_transaction_seen_at_depth_pays_each_maker_and_returns_the_takers_change() {
    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    // Undecided: nothing moves.
    for maker in &makers {
        assert_eq!(
            maker.follow_owed_tx_lock(&lock.id).await.unwrap().settled,
            None
        );
    }
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Locked
    );
    net.confirm(HUB, vec![x_tx()]);
    net.mine(HUB, 2, None);
    for (maker, amount) in makers.iter().zip(AMOUNTS) {
        let owed = maker.follow_owed_tx_lock(&lock.id).await.unwrap();
        assert_eq!(owed.settled, Some(Settled::Pay));
        assert_eq!(held(maker), Msat::sats(amount));
        // Decided once: asking again keeps the same.
        assert_eq!(maker.follow_owed_tx_lock(&lock.id).await.unwrap(), owed);
        assert_eq!(held(maker), Msat::sats(amount));
    }
    let settled = alice.follow_lock(&lock.id).await.unwrap();
    assert_eq!(settled.state, LockState::Paid(txid(&x_tx())));
    // 100 less the three payees, the lock's fee on 4 outputs, kept as change.
    assert_eq!(held(&alice), Msat::sats(100 - 22 - 2));
    // Settled, none is watched for a claim any more.
    assert!(alice.tx_watches().unwrap().is_empty());
    assert!(makers.iter().all(|m| m.tx_watches().unwrap().is_empty()));
}

#[tokio::test]
async fn a_conflict_of_the_transaction_refunds_the_taker_and_pays_no_maker() {
    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    net.confirm(HUB, vec![y_tx()]);
    net.mine(HUB, 2, None);
    let refunded = alice.follow_lock(&lock.id).await.unwrap();
    assert_eq!(refunded.state, LockState::Refunded);
    // All but the refund branch's flat fee.
    assert_eq!(held(&alice), Msat::sats(100 - 2));
    for maker in &makers {
        let owed = maker.follow_owed_tx_lock(&lock.id).await.unwrap();
        assert_eq!(owed.settled, Some(Settled::Refund));
        assert_eq!(held(maker), Msat::ZERO);
    }
}

#[tokio::test]
async fn a_lock_neither_seen_nor_conflicted_pays_by_default_once_expired_at_depth() {
    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    let owed = makers[0].owed_tx_locks().unwrap().remove(0);
    let top = net.view(HUB).height();
    // Not yet decided a block before.
    net.mine(HUB, owed.expiry + owed.depth - top - 1, None);
    assert_eq!(
        makers[0]
            .follow_owed_tx_lock(&lock.id)
            .await
            .unwrap()
            .settled,
        None
    );
    net.mine(HUB, 1, None);
    for (maker, amount) in makers.iter().zip(AMOUNTS) {
        let owed = maker.follow_owed_tx_lock(&lock.id).await.unwrap();
        assert_eq!(owed.settled, Some(Settled::Pay));
        assert_eq!(held(maker), Msat::sats(amount));
    }
    assert_eq!(
        alice.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(txid(&x_tx()))
    );
}

#[tokio::test]
async fn resume_takes_on_the_locks_of_both_roles() {
    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    net.confirm(HUB, vec![x_tx()]);
    net.mine(HUB, 2, None);
    alice.resume().await.unwrap();
    assert_eq!(
        alice.locks().unwrap()[0].state,
        LockState::Paid(txid(&x_tx()))
    );
    for (maker, amount) in makers.iter().zip(AMOUNTS) {
        maker.resume().await.unwrap();
        assert_eq!(held(maker), Msat::sats(amount));
        assert_eq!(
            maker.owed_tx_locks().unwrap()[0].settled,
            Some(Settled::Pay)
        );
    }
    assert_eq!(lock.id, alice.locks().unwrap()[0].id);
}

#[tokio::test]
async fn a_transaction_lock_is_claimed_only_where_the_application_keeps_it() {
    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let id = [7; 32];
    let slot = ClaimSlot {
        id,
        keyset,
        cap: 1_000,
        max: 32,
    };
    let any = |_: &licash_wallet::LockClaim| true;
    let none = |claim: &licash_wallet::LockClaim| claim.tx.is_none();
    let owed = makers[0].owed_tx_locks().unwrap().remove(0);
    let late = owed.expiry + owed.depth;
    let take =
        |wallet: &Wallet<Link>, pays: Option<&dyn Fn(&licash_wallet::LockClaim) -> bool>, tip| {
            let (_, locks) = wallet
                .claim_with_locks(&id, &[slot], tip, pays, Uncertified::Whole)
                .unwrap();
            wallet.unclaim_notes(&id).unwrap();
            locks
        };
    // Of a graph before 20, the application keeps none: none is claimed,
    // whatever the chain says.
    assert!(take(&makers[0], None, late).is_empty());
    assert!(take(&makers[0], Some(&none), late).is_empty());
    assert!(take(&alice, Some(&none), late).is_empty());
    // Not owed before it expired at depth, nothing seen.
    assert!(take(&makers[0], Some(&any), late - 1).is_empty());
    // By default after it, the payee's Pay: its one output, with its anchor
    // and no fact.
    let locks = take(&makers[0], Some(&any), late);
    let [claim] = &locks[..] else {
        panic!("{}", locks.len())
    };
    assert_eq!(
        (claim.branch, claim.items.len(), claim.value),
        (Branch::Pay, 1, Msat::sats(AMOUNTS[0]))
    );
    let tx = claim.tx.as_ref().unwrap();
    assert!(!tx.payer && tx.evidence.is_none() && tx.record(claim.id).is_none());
    assert_eq!(hex::encode(claim.id.as_bytes()), lock.id);
    // The payer's own: its change, as a Pay.
    let locks = take(&alice, Some(&any), late);
    let [claim] = &locks[..] else {
        panic!("{}", locks.len())
    };
    assert_eq!(
        (claim.branch, claim.tx.as_ref().unwrap().payer),
        (Branch::Pay, true)
    );
    // Taken, read back, given back.
    let (_, taken) = makers[0]
        .claim_with_locks(&id, &[slot], late, Some(&any), Uncertified::Whole)
        .unwrap();
    assert_eq!(taken.len(), 1);
    assert_eq!(makers[0].claimed_locks(&id, &keyset).unwrap().len(), 1);
    makers[0].unclaim_notes(&id).unwrap();
    assert!(makers[0].claimed_locks(&id, &keyset).unwrap().is_empty());
}

/// The evidence of `tx` in the last block the hub at `HUB` scanned: its
/// reference and inclusion, as an application reads them off the chain.
async fn evidence_of(
    net: &Net,
    tx: &Transaction,
) -> (licash::chain::TxReference, licash::chain::Inclusion) {
    use licash_wallet::Blocks;
    let view = net.view(HUB);
    let height = Blocks::height(&view).await.unwrap();
    let hash = Blocks::hash(&view, height).await.unwrap();
    let block = Blocks::block(&view, &hash).await.unwrap();
    let index = block.txdata.iter().position(|t| t == tx).unwrap();
    let raw = bitcoin::consensus::serialize(&block);
    (
        licash::chain::TxReference {
            height,
            block_hash: hash.to_byte_array(),
            txid: txid(tx),
        },
        licash::chain::Inclusion::capture(&raw, index, raw.len()).unwrap(),
    )
}

#[tokio::test]
async fn a_claim_names_what_the_application_recorded_of_the_chain() {
    use licash::chain::{Conflict, TxInclusion};
    use licash::claim::TxFact;
    use licash_wallet::TxEvidence;

    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let keyset = *net.hub(HUB).info().keysets[0].id();
    let slot = ClaimSlot {
        id: [7; 32],
        keyset,
        cap: 1_000,
        max: 32,
    };
    let any = |_: &licash_wallet::LockClaim| true;
    let claim_of = |wallet: &Wallet<Link>, tip| {
        let (_, locks) = wallet
            .claim_with_locks(&slot.id, &[slot], tip, Some(&any), Uncertified::Whole)
            .unwrap();
        wallet.unclaim_notes(&slot.id).unwrap();
        locks
    };

    // X included: the payee's Pay is owed at once, advertising it.
    net.confirm(HUB, vec![x_tx()]);
    let (reference, inclusion) = evidence_of(&net, &x_tx()).await;
    let included = TxEvidence::Included(TxInclusion {
        reference,
        inclusion,
    });
    assert!(claim_of(&makers[0], reference.height).is_empty());
    makers[0].record_tx_evidence(&id, Some(&included)).unwrap();
    let locks = claim_of(&makers[0], reference.height);
    let [claim] = &locks[..] else {
        panic!("{}", locks.len())
    };
    assert_eq!(claim.branch, Branch::Pay);
    let record = claim.tx.as_ref().unwrap().record(claim.id).unwrap();
    assert_eq!(record.fact, TxFact::Included(reference));
    assert!(matches!(
        claim.tx.as_ref().unwrap().witness().proof,
        Some(licash::recovery::TxProof::Included(_))
    ));
    // Forgotten, it is owed again only by default.
    makers[0].record_tx_evidence(&id, None).unwrap();
    assert!(claim_of(&makers[0], reference.height).is_empty());
    // Read from a store, as another process left it.
    makers[0].record_tx_evidence(&id, Some(&included)).unwrap();
    assert_eq!(
        makers[0].tx_watches().unwrap()[0]
            .evidence
            .as_ref()
            .map(TxEvidence::height),
        Some(reference.height)
    );

    // The payer's change is a Pay too, as the transaction is included.
    alice.record_tx_evidence(&id, Some(&included)).unwrap();
    let locks = claim_of(&alice, reference.height);
    assert_eq!(locks.len(), 1);
    assert!(locks[0].tx.as_ref().unwrap().payer && locks[0].branch == Branch::Pay);

    // A lock a recovery took keeps what it showed.
    let (_, taken) = makers[0]
        .claim_with_locks(
            &slot.id,
            &[slot],
            reference.height,
            Some(&any),
            Uncertified::Whole,
        )
        .unwrap();
    assert_eq!(taken.len(), 1);
    let e = makers[0].record_tx_evidence(&id, None).unwrap_err();
    assert!(e.to_string().contains("no unclaimed"), "{e}");
    makers[0].unclaim_notes(&slot.id).unwrap();

    // A conflict instead: the payer's Refund, and no Pay of a payee.
    let (net, alice, makers) = coinjoin().await;
    let (lock, _) = locked_and_accepted(&net, &alice, &makers).await;
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let slot = ClaimSlot {
        keyset: *net.hub(HUB).info().keysets[0].id(),
        ..slot
    };
    let claim_of = |wallet: &Wallet<Link>, tip| {
        let (_, locks) = wallet
            .claim_with_locks(&slot.id, &[slot], tip, Some(&any), Uncertified::Whole)
            .unwrap();
        wallet.unclaim_notes(&slot.id).unwrap();
        locks
    };
    net.confirm(HUB, vec![y_tx()]);
    let (reference, inclusion) = evidence_of(&net, &y_tx()).await;
    let conflicted = TxEvidence::Conflicted(Conflict {
        unsigned: bytes(&x_tx()),
        reference,
        inclusion,
    });
    alice.record_tx_evidence(&id, Some(&conflicted)).unwrap();
    makers[0]
        .record_tx_evidence(&id, Some(&conflicted))
        .unwrap();
    let locks = claim_of(&alice, reference.height);
    let [claim] = &locks[..] else {
        panic!("{}", locks.len())
    };
    assert_eq!(
        (claim.branch, claim.value),
        (Branch::Refund, Msat::sats(100 - 2))
    );
    assert_eq!(
        claim.tx.as_ref().unwrap().record(claim.id).unwrap().fact,
        TxFact::Conflicted(reference)
    );
    assert!(claim_of(&makers[0], reference.height).is_empty());
}
