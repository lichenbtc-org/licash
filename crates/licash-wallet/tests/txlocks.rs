#[allow(dead_code)]
mod net;

use std::sync::Arc;

use bitcoin::{
    absolute::LockTime, hashes::Hash, transaction, Amount, OutPoint, ScriptBuf, Sequence,
    Transaction, TxIn, TxOut, Witness,
};
use licash::spend::ChainProfile;
use licash_api::{Settled, SpendFee};
use licash_wallet::{
    ClaimSlot, Error, LockState, Msat, Protection, TxExpected, TxHandover, TxLockTerms, Wallet,
};
use net::{Link, Net, HUB};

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
    // Accepting it again is the same lock.
    let again = makers[0]
        .accept_tx_lock(&first, &expected(AMOUNTS[0], &x_tx()))
        .await
        .unwrap();
    assert_eq!(makers[0].owed_tx_locks().unwrap(), vec![again]);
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
async fn a_transaction_lock_is_never_in_a_claim_of_graph_19() {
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
    let owed = makers[0].owed_tx_locks().unwrap().remove(0);
    let late = owed.expiry + owed.depth + 10;
    let (_, locks) = makers[0]
        .claim_with_locks(&id, &[slot], late, Some(&any), true)
        .unwrap();
    assert!(locks.is_empty());
    let (_, locks) = alice
        .claim_with_locks(&id, &[slot], late, Some(&any), true)
        .unwrap();
    assert!(locks.is_empty(), "the payer's lock {} claimed", lock.id);
}
