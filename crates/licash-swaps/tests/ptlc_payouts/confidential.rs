use super::*;
use licash::{address::OwnerKeys, spend::ProposalId};
use licash_api::swaps::private::{self, Client};
use licash_swaps::{DepositState, DepositTerms};

const VALUES: [u64; 3] = [1000, 1700, 2300];
const STOCK_NOTES: u64 = 10_000;

#[tokio::test]
async fn a_funded_legacy_ticket_can_still_sign_and_settle_after_upgrade() {
    let eco = Eco::new(STOCK, TERMS).await;
    let coin = funded(&eco).await;
    let db = rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite")).unwrap();
    db.execute_batch(
        "DROP INDEX provider_ptlcs_ephemeral;
         ALTER TABLE provider_ptlcs DROP COLUMN draft;
         ALTER TABLE provider_ptlcs DROP COLUMN ephemeral;
         ALTER TABLE provider_ptlcs DROP COLUMN access;
         UPDATE schema_versions SET version=1 WHERE component='provider_ptlcs';",
    )
    .unwrap();
    drop(db);
    eco.restart();
    protect(&eco);
    assert_eq!(
        eco.provider().payout(&coin.id).unwrap().unwrap().value,
        1000
    );
    let adaptor = sign(&eco, &coin, &coin.tx).await;
    claim_on_chain(&eco, &coin, &adaptor).await;
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
}

struct Split {
    providers: Vec<Eco>,
    ingress: Provider<Link>,
    client: Client,
    sweep: Transaction,
    id: [u8; 32],
}

impl Split {
    async fn new() -> Self {
        let net = Net::new();
        net.start_timed(A, FEE, TIMED);
        net.open_point_locks(A);
        let mut providers = Vec::new();
        for seed in [0x50, 0x51, 0x52] {
            providers.push(Eco::at(net.clone(), STOCK, TERMS, seed).await);
        }
        let eco = &providers[0];
        let wallet = Wallet::create(
            &eco.dir.path().join("ingress.sqlite"),
            &[0x31; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        wallet
            .receive(&net.pay(A, &wallet.address(), STOCK_NOTES))
            .unwrap();
        let ingress = Provider::create(wallet, CONFIG)
            .unwrap()
            .take_deposits(DepositTerms::default())
            .unwrap();
        let refund = SecretKey::from_slice(&[42; 32]).unwrap();
        let offers: Vec<_> = providers
            .iter()
            .map(|e| e.provider().info().unwrap())
            .collect();
        let payments: Vec<_> = offers.iter().zip(VALUES).collect();
        let keys = &net.hub(A).info().keysets[0];
        let plan_for = |info: &swaps::Info| {
            Client::from_offers(
                keys,
                eco.address(A),
                point(),
                refund.x_only_public_key(&Secp256k1::new()).0.serialize(),
                100,
                info,
                &payments,
            )
        };
        let mut info = ingress.info().unwrap();
        let client = plan_for(&info).unwrap();
        info.features.retain(|f| f != private::FEATURE);
        assert!(plan_for(&info).is_err());
        let plan = client.plan();
        let id = plan.id().unwrap();
        let quote = ingress
            .private_deposit(plan, None, &eco.pool)
            .await
            .unwrap();
        assert_eq!(
            ingress
                .private_deposit(plan, None, &eco.pool)
                .await
                .unwrap(),
            quote
        );
        let stored = rusqlite::Connection::open(eco.dir.path().join("ingress.sqlite")).unwrap();
        let request: Vec<u8> = stored
            .query_row(
                "SELECT request FROM provider_ptlcs WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<private::Deposit>(&request).unwrap(),
            *plan
        );
        for (payment, _) in payments {
            assert!(!String::from_utf8_lossy(&request)
                .contains(&hex::encode(payment.address.to_bytes())));
        }
        assert!(ingress.private_challenge(&id, &eco.pool).await.is_err());
        let sweep = fund_deposit(eco, &ingress, id, quote, refund).await;
        Self {
            providers,
            ingress,
            client,
            sweep,
            id,
        }
    }

    fn restart(&mut self) {
        let eco = &self.providers[0];
        let wallet = Wallet::open(
            &eco.dir.path().join("ingress.sqlite"),
            Link(eco.net.clone()),
        )
        .unwrap();
        self.ingress = Provider::open(wallet, CONFIG)
            .unwrap()
            .take_deposits(DepositTerms::default())
            .unwrap();
    }

    async fn lock(&mut self) -> ProposalId {
        let challenge = self
            .ingress
            .private_challenge(&self.id, &self.providers[0].pool)
            .await
            .unwrap();
        self.restart();
        let eco = &self.providers[0];
        assert_eq!(
            self.ingress
                .private_challenge(&self.id, &eco.pool)
                .await
                .unwrap(),
            challenge
        );
        let p = challenge.proposal().unwrap();
        let seen = OwnerKeys::from_seed(&[0x31; 32])
            .unwrap()
            .scan_key()
            .receive(&eco.net.hub(A).info().keysets[0], &p)
            .unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].branch, licash::claim::Branch::Refund);
        let proof = self.client.prove(&challenge).unwrap();
        let status = self
            .ingress
            .prove_private_deposit(&self.id, &proof, &eco.pool)
            .await
            .unwrap();
        assert_eq!(status.lock.as_ref().unwrap().0, p.id().as_bytes());
        assert_eq!(
            self.ingress
                .prove_private_deposit(&self.id, &proof, &eco.pool)
                .await
                .unwrap(),
            status
        );
        assert!(self.ingress.deposit_tickets(&self.id).is_err());
        assert_eq!(self.ingress.wallet().locks().unwrap().len(), 1);
        p.id()
    }
}

#[tokio::test]
async fn three_providers_collect_their_own_shares_of_one_confidential_lock() {
    let mut split = Split::new().await;
    let id = split.lock().await;
    let mut claims = Vec::new();
    for (i, eco) in split.providers.iter().enumerate() {
        eco.net.mine(A, 2, None);
        protect(eco);
        let key = SecretKey::from_slice(&[3 + i as u8; 32]).unwrap();
        let mut req = request(eco, &id, &key);
        req.value = VALUES[i];
        let address = eco.provider().wallet().address();
        let other = split.providers[(i + 1) % 3].provider().wallet().address();
        let take = split.client.authorize(&address, &id, req.clone()).unwrap();
        let wrong = split.client.authorize(&other, &id, req.clone()).unwrap();
        assert!(eco
            .provider()
            .take_ptlc_payout(&req, &eco.pool)
            .await
            .is_err());
        assert!(eco
            .provider()
            .take_private_payout(&wrong, &eco.pool)
            .await
            .is_err());
        assert!(eco
            .provider()
            .release(&swaps::ReleaseRequest::new(&req.from, &id))
            .await
            .is_err());
        assert!(eco.pool.waiting().is_empty());
        eco.provider()
            .take_private_payout(&take, &eco.pool)
            .await
            .unwrap();
        eco.pool.mine();
        eco.follow().await;
        eco.restart();
        protect(eco);
        let status = split.client.authorize(&address, &id, ()).unwrap();
        let wrong_status = split.client.authorize(&other, &id, ()).unwrap();
        let provider = eco.provider();
        assert_eq!(provider.payout(&id).unwrap(), None);
        assert!(provider.private_payout(&id, &wrong_status).is_err());
        assert!(provider.take_ptlc_payout(&req, &eco.pool).await.is_err());
        assert!(provider
            .take_private_payout(&wrong, &eco.pool)
            .await
            .is_err());
        let swap = provider.private_payout(&id, &status).unwrap();
        assert_eq!(swap.value, VALUES[i]);
        assert_eq!(
            provider
                .take_private_payout(&take, &eco.pool)
                .await
                .unwrap(),
            swap
        );
        let coin = funded_from(swap, id, key);
        let wrong_sign = split.client.authorize(&other, &id, ask(&coin.tx)).unwrap();
        assert!(provider
            .sign_private_payout(&id, &wrong_sign, &eco.pool)
            .await
            .is_err());
        let adaptor = sign_with(eco, &coin, &coin.tx, Some(&split.client)).await;
        assert!(provider
            .sign_ptlc_payout(&id, &ask(&coin.tx), &eco.pool)
            .await
            .is_err());
        assert!(provider
            .sign_private_payout(&id, &wrong_sign, &eco.pool)
            .await
            .is_err());
        let claim = coin.spend(&coin.tx).complete(&adaptor, &SCALAR).unwrap();
        assert_eq!(claim.input[0].witness.len(), 1);
        claims.push(claim);
    }
    let first = &split.providers[0];
    assert_eq!(revealed_at_hub(first, &id), None);
    for (eco, claim) in split.providers.iter().zip(claims) {
        eco.pool.broadcast(&claim).await.unwrap();
        assert_eq!(eco.pool.mine(), [claim]);
        eco.follow().await;
        assert_eq!(revealed_at_hub(eco, &id), Some(SCALAR));
        assert_eq!(eco.stage(), Stage::Done);
    }
    for (eco, value) in split.providers.iter().zip(VALUES) {
        assert_eq!(eco.provider_held(), TERMS.pays(value));
    }
    assert!(first.net.hub(A).refund(&id).is_err());
    assert!(split
        .ingress
        .follow_deposits(&first.pool)
        .await
        .unwrap()
        .is_empty());
    let sweep = first.pool.mine();
    assert_eq!(sweep[0].compute_txid(), split.sweep.compute_txid());
    first.net.mine(A, 2, None);
    split.ingress.follow_deposits(&first.pool).await.unwrap();
    assert_eq!(
        split
            .ingress
            .deposit_record(&split.id)
            .unwrap()
            .unwrap()
            .state,
        DepositState::Swept
    );
}

#[tokio::test]
async fn a_hub_asking_a_deeper_lock_than_the_provider_knows_gets_no_private_challenge() {
    let split = Split::new().await;
    let eco = &split.providers[0];
    *eco.net.depth.lock().unwrap() = Some(40);
    let refused = split.ingress.private_challenge(&split.id, &eco.pool).await;
    let problem = refused.unwrap_err();
    assert!(problem.message.contains("lock depth"), "{problem:?}");
    assert!(split.ingress.wallet().locks().unwrap().is_empty());
    *eco.net.depth.lock().unwrap() = None;
    let challenge = split
        .ingress
        .private_challenge(&split.id, &eco.pool)
        .await
        .unwrap();
    assert!(split.client.prove(&challenge).is_ok());
}

#[tokio::test]
async fn a_reorganized_deposit_cannot_issue_the_proved_lock() {
    let split = Split::new().await;
    let eco = &split.providers[0];
    let challenge = split
        .ingress
        .private_challenge(&split.id, &eco.pool)
        .await
        .unwrap();
    let proof = split.client.prove(&challenge).unwrap();
    let height = eco.pool.view.height();
    eco.net.reorg(A, height - 3);
    eco.net.mine(A, 3, None);
    let problem = split
        .ingress
        .prove_private_deposit(&split.id, &proof, &eco.pool)
        .await
        .unwrap_err();
    assert!(problem.message.contains("reorganized"), "{problem:?}");
    assert!(split.ingress.wallet().locks().unwrap().is_empty());
}

#[tokio::test]
async fn restart_finds_the_signed_lock_before_the_provider_has_recorded_its_id() {
    let mut split = Split::new().await;
    let id = split.lock().await;
    let eco = &split.providers[0];
    let db = rusqlite::Connection::open(eco.dir.path().join("ingress.sqlite")).unwrap();
    db.execute(
        "UPDATE provider_deposits SET state='open',lock=NULL WHERE hash=?1",
        [split.id],
    )
    .unwrap();
    drop(db);
    split.restart();
    let eco = &split.providers[0];
    assert!(split
        .ingress
        .follow_deposits(&eco.pool)
        .await
        .unwrap()
        .is_empty());
    let d = split.ingress.deposit_record(&split.id).unwrap().unwrap();
    assert_eq!(d.lock, Some(*id.as_bytes()));
    assert_eq!(d.state, DepositState::Locked);
    assert_eq!(split.ingress.wallet().locks().unwrap().len(), 1);
}

#[tokio::test]
async fn ingress_recovers_one_note_after_expiry_without_the_client() {
    let mut split = Split::new().await;
    let id = split.lock().await;
    split.restart();
    let eco = &split.providers[0];
    let hub = eco.net.hub(A);
    let p = hub.locked(&id).unwrap().proposal;
    let terms = p.lock().unwrap().terms().point().unwrap();
    assert!(hub.refund(&id).is_err());
    eco.mine_to(terms.expiry() + terms.depth());
    assert!(split
        .ingress
        .follow_deposits(&eco.pool)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        split
            .ingress
            .deposit_record(&split.id)
            .unwrap()
            .unwrap()
            .state,
        DepositState::Canceled
    );
    assert_eq!(hub.refund(&id).unwrap().len(), 1);
    assert!(hub.settle(&id, &SCALAR).is_err());
    assert_eq!(
        split.ingress.wallet().balance().unwrap()[0].available,
        Msat::sats(STOCK_NOTES - 2)
    );
}

#[tokio::test]
async fn ingress_refuses_bad_balances_and_misplaced_range_proofs_before_signing() {
    let split = Split::new().await;
    let eco = &split.providers[0];
    let challenge = split
        .ingress
        .private_challenge(&split.id, &eco.pool)
        .await
        .unwrap();
    let mut proof = split.client.prove(&challenge).unwrap();
    proof.ranges.swap(0, 1);
    assert!(split
        .ingress
        .prove_private_deposit(&split.id, &proof, &eco.pool)
        .await
        .is_err());
    proof.ranges.swap(0, 1);
    proof.balance.e.0[0] ^= 1;
    assert!(split
        .ingress
        .prove_private_deposit(&split.id, &proof, &eco.pool)
        .await
        .is_err());
    assert!(split.ingress.wallet().locks().unwrap().is_empty());
}
