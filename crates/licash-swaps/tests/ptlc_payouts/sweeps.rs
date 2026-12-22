//! The provider's sweep of a split's deposit, signed at one fee rate, until
//! it is mined or its payer took the coin back.

use super::*;
use licash_api::swaps::{SplitDeposit, SplitPayment};
use licash_swaps::{DepositState, DepositTerms};

struct Sweep {
    eco: Eco,
    ingress: Provider<Link>,
    id: [u8; 32],
    refund: SecretKey,
    /// The coin's value.
    value: u64,
    tx: Transaction,
}

impl Sweep {
    /// A split whose payout is claimed, its sweep signed at 1 sat/vB and
    /// not broadcast yet.
    async fn new() -> Self {
        let eco = Eco::new(STOCK, TERMS).await;
        eco.net.open_point_locks(A);
        protect(&eco);
        let wallet = Wallet::create(
            &eco.dir.path().join("ingress.sqlite"),
            &[0x31; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(eco.net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        wallet
            .receive(&eco.net.pay(A, &wallet.address(), 5_000))
            .unwrap();
        let ingress = Provider::create(wallet, CONFIG)
            .unwrap()
            .take_deposits(DepositTerms::default())
            .unwrap();
        let refund = SecretKey::from_slice(&[42; 32]).unwrap();
        let refund_key = refund.x_only_public_key(&Secp256k1::new()).0;
        let plan = SplitDeposit {
            hub: eco.address(A),
            point: Hex(point().0.to_vec()),
            refund: Hex(refund_key.serialize().to_vec()),
            blocks: 100,
            payments: vec![
                SplitPayment {
                    address: eco.provider().wallet().address(),
                    amount: TERMS.pays(1_000).sat_floor(),
                },
                SplitPayment {
                    address: eco.client.address(),
                    amount: 1_100,
                },
            ],
        };
        let id = plan.id().unwrap();
        let quote = ingress.split_deposit(&plan, None, &eco.pool).await.unwrap();
        let value = quote.amount;
        let tx = fund_deposit(&eco, &ingress, id, quote, refund).await;
        let ticket = ingress.deposit_tickets(&id).unwrap().tickets.remove(0);
        let offset = ScalarBytes(ticket.offset.0.as_slice().try_into().unwrap());
        let secret = ScalarBytes(SCALAR).to_scalar().unwrap() + offset.to_scalar().unwrap();
        let lock = licash_api::lock_id(&hex::encode(&ticket.lock.0)).unwrap();
        silent_for(&eco, 6).await;
        let key = SecretKey::from_slice(&[3; 32]).unwrap();
        eco.provider()
            .take_ptlc_payout(&request(&eco, &lock, &key), &eco.pool)
            .await
            .unwrap();
        eco.pool.mine();
        eco.follow().await;
        let mut payout = funded_after(&eco, lock, key).await;
        payout.point = Point::from_projective(&generator_mul(&secret)).0;
        let adaptor = sign(&eco, &payout, &payout.tx).await;
        let claim = payout
            .spend(&payout.tx)
            .complete(&adaptor, &ScalarBytes::from_scalar(&secret).0)
            .unwrap();
        eco.pool.broadcast(&claim).await.unwrap();
        eco.pool.mine();
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        Self {
            eco,
            ingress,
            id,
            refund,
            value,
            tx,
        }
    }

    async fn follow(&self) {
        self.ingress.follow_deposits(&self.eco.pool).await.unwrap();
    }

    /// The coin timed out and its payer's refund of it mined, the sweep in
    /// no block.
    async fn refunded(&self) {
        self.follow().await;
        let deposit = self.ingress.deposit_record(&self.id).unwrap().unwrap();
        self.eco.mine_to(deposit.timeout);
        self.eco.pool.mine_if(|_| false);
        let to = ScriptBuf::new_p2tr(
            &Secp256k1::new(),
            self.refund.x_only_public_key(&Secp256k1::new()).0,
            None,
        );
        let refund = deposit
            .htlc()
            .unwrap()
            .refund_tx(
                self.tx.input[0].previous_output,
                Amount::from_sat(self.value),
                to,
                ONE_SAT,
                &self.refund,
            )
            .unwrap();
        self.eco.net.confirm(A, vec![refund]);
    }

    fn state(&self) -> DepositState {
        let deposit = self.ingress.deposit_record(&self.id).unwrap();
        deposit.unwrap().state
    }

    /// The child waiting with the sweep.
    fn child(&self) -> Option<Transaction> {
        let txid = self.tx.compute_txid();
        let waiting = self.eco.pool.waiting();
        assert!(waiting.iter().any(|t| t.compute_txid() == txid));
        waiting
            .into_iter()
            .find(|t| t.input[0].previous_output.txid == txid)
    }
}

#[tokio::test]
async fn a_sweep_out_of_reach_of_the_rate_keeps_the_largest_child_it_affords() {
    let sweep = Sweep::new().await;
    let dust = sweep.tx.output[0].script_pubkey.minimal_non_dust().to_sat();
    let mut paid = Vec::new();
    // Past what the sweep's output affords, higher yet, and back down.
    for vb in [2, 6, 30, 100, 3, 1] {
        sweep.eco.pool.estimate(Some(rate(vb)));
        sweep.follow().await;
        let child = sweep.child().unwrap_or_else(|| panic!("none at {vb}"));
        paid.push(sweep.value - pays(&child));
    }
    assert!(paid.is_sorted(), "{paid:?}");
    assert!(paid[0] < paid[1] && paid[1] < paid[2], "{paid:?}");
    assert_eq!(paid[2..], [sweep.value - dust; 4]);
    sweep.eco.pool.mine();
    sweep.eco.net.mine(A, 2, None);
    sweep.follow().await;
    assert_eq!(sweep.state(), DepositState::Swept);
}

#[tokio::test]
async fn a_split_refunded_by_a_block_then_replaced_is_swept() {
    let sweep = Sweep::new().await;
    sweep.refunded().await;
    let height = sweep.eco.pool.view.height();
    sweep.follow().await;
    assert_eq!(sweep.state(), DepositState::Paid);
    sweep.eco.net.reorg(A, height - 1);
    sweep.eco.net.mine(A, 2, None);
    sweep.follow().await;
    sweep.child();
    sweep.eco.pool.mine();
    sweep.eco.net.mine(A, 2, None);
    sweep.follow().await;
    assert_eq!(sweep.state(), DepositState::Swept);
}

#[tokio::test]
async fn a_split_refunded_is_lost_once_no_reorganization_undoes_it() {
    let sweep = Sweep::new().await;
    sweep.refunded().await;
    for _ in 1..6 {
        sweep.follow().await;
        assert_eq!(sweep.state(), DepositState::Paid);
        sweep.eco.net.mine(A, 1, None);
    }
    sweep.follow().await;
    assert_eq!(sweep.state(), DepositState::Lost);
}
