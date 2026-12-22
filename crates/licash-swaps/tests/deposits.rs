//! Deposits on Bitcoin for wallets: a coin hash-locked to the provider
//! under the wallet's hash, paid on as a lock of the provider's notes to
//! the wallet once told of, the coin claimed by its key path, signed with
//! the wallet once its notes are received, else with the preimage the
//! wallet's claim shows; nothing locked for a coin never told of, and the
//! coin left to its payer once the lock is refunded.

use licash::amount::Msat;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::sync::{Arc, Mutex};

use bitcoin::{
    hashes::Hash, key::Secp256k1, secp256k1::SecretKey, transaction, Amount, BlockHash, FeeRate,
    OutPoint, Transaction, TxIn, TxOut, Txid,
};
use licash::spend::{lock_hash, ChainProfile};
use licash_api::{
    swaps::{self, DepositRequest},
    Code, Fee, Funding, Hex, Problem, ReceiveState, SpendFee,
};
use licash_swaps::{Chain, Config, DepositState, DepositTerms, Notice, Provider, RECEIVE_BLOCKS};
use licash_wallet::{Blocks, Response, Transport, Wallet};
use net::{one_time_address, Fault, Link, Net, View};

const A: &str = "http://a.test";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
const TERMS: DepositTerms = DepositTerms {
    fee: Fee {
        base: Msat::sats(1),
        ppm: 0,
    },
    miner: 200,
    min: 100,
    max: 5_000,
    depth: 2,
    window: 6,
    timeout: 400,
    sweep: 10,
    max_open: 3,
};
/// What the provider holds at A to start with.
const HELD: u64 = 3_000;
/// Blocks by which the provider's lock expires before the coin times out,
/// at least: A's depth and reaction (1 and 2), the refund request's
/// confirmation (33), A's window (20), reading the preimage, the provider's
/// margin (12), one and the alert's grace (2), then the sweep.
const LEAD: u32 = 1 + 2 + 33 + 20 + 1 + 12 + 1 + 2;
/// Blocks from the request to the coin's timeout.
const TIMEOUT: u32 = TERMS.window + TERMS.depth + RECEIVE_BLOCKS + LEAD + TERMS.sweep + 3;
/// The payer's refund key.
const REFUND: [u8; 32] = [0x77; 32];

#[tokio::test]
async fn ptlc_split_resumes_without_duplicate_locks_and_sweeps_on_any_leg() {
    use licash::crypto::{generator_mul, Point, ScalarBytes};
    use licash_api::swaps::{PtlcReply, PtlcSign, SplitDeposit, SplitPayment};
    use licash_onchain::ptlc::{start, Spend};
    let mut eco = Eco::new(TERMS).await;
    eco.net.open_point_locks(A);
    eco.mine(0).await;
    let scalar = ScalarBytes([7; 32]).to_scalar().unwrap();
    let point = Point::from_projective(&generator_mul(&scalar));
    let mut plan = SplitDeposit {
        hub: eco.request(100, 1).hub,
        refund: Hex(refund_key().to_vec()),
        point: Hex(point.0.to_vec()),
        blocks: 15,
        payments: [400, 500, 600]
            .into_iter()
            .map(|amount| SplitPayment {
                address: eco.payee.address(),
                amount,
            })
            .collect(),
    };
    let id = plan.id().unwrap();
    let terms = eco
        .provider
        .split_deposit(&plan, None, &eco.pool)
        .await
        .unwrap();
    plan.payments[0].amount += 1;
    assert!(eco
        .provider
        .split_deposit(&plan, None, &eco.pool)
        .await
        .is_err());
    let funding = eco.pay(&id, terms.amount);
    eco.mine(TERMS.depth - 1).await;
    eco.provider
        .deposit_funded(&id, &funding, &eco.pool)
        .await
        .unwrap();
    assert!(eco.provider.deposit_tickets(&id).is_err());
    assert!(eco.provider.wallet().locks().unwrap().is_empty());
    let PtlcReply::Offer { session, tx, nonce } = eco
        .provider
        .sign_ptlc_deposit(&id, &PtlcSign::Start { tx: None }, &eco.pool)
        .await
        .unwrap()
    else {
        panic!()
    };
    let tx: Transaction = bitcoin::consensus::deserialize(&tx.0).unwrap();
    let deposit = eco.provider.deposit_record(&id).unwrap().unwrap();
    let coin = deposit.htlc().unwrap();
    let spend = Spend {
        terms: &coin,
        tx: &tx,
        funding: deposit.funding.unwrap().0,
        value: Amount::from_sat(terms.amount),
        point: point.0,
    };
    let key = SecretKey::from_slice(&REFUND).unwrap();
    let (client, public) = start(&key);
    let partial = client
        .partial(&spend, &key, nonce.0.as_slice().try_into().unwrap())
        .unwrap();
    let finish = PtlcSign::Finish {
        session,
        nonce: Hex(public.to_vec()),
        partial: Hex(partial.to_vec()),
    };
    eco.net.reorg(A, funding.height - 1);
    eco.mine(TERMS.depth).await;
    assert!(eco
        .provider
        .sign_ptlc_deposit(&id, &finish, &eco.pool)
        .await
        .is_err());
    assert!(eco.provider.wallet().locks().unwrap().is_empty());
    assert!(eco.provider.deposit_tickets(&id).is_err());
    eco.net.reorg(A, funding.height - 1);
    let restored = eco.pay(&id, terms.amount);
    assert_eq!(funding.txid, restored.txid);
    eco.mine(TERMS.depth - 1).await;
    let path = eco._dir.path().join("wallet.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER interrupt BEFORE UPDATE OF lock ON provider_ptlc_legs WHEN NEW.idx=1 BEGIN SELECT RAISE(FAIL,'interrupted'); END;").unwrap();
    assert!(eco
        .provider
        .sign_ptlc_deposit(&id, &finish, &eco.pool)
        .await
        .is_err());
    assert!(eco.provider.deposit_tickets(&id).is_err());
    db.execute_batch("DROP TRIGGER interrupt").unwrap();
    drop(db);
    drop(eco.provider);
    let wallet = Wallet::open(&path, Link(eco.net.clone())).unwrap();
    eco.provider = Arc::new(
        Provider::open(wallet, Config::default())
            .unwrap()
            .take_deposits(TERMS)
            .unwrap(),
    );
    eco.follow().await;
    let tickets = eco.provider.deposit_tickets(&id).unwrap();
    assert_eq!(tickets.tickets.len(), 3);
    assert_eq!(eco.provider.wallet().locks().unwrap().len(), 3);
    assert!(eco.net.hub(A).lock_notices(0).unwrap().is_empty());
    let ticket = &tickets.tickets[1];
    let offset = ScalarBytes(ticket.offset.0.as_slice().try_into().unwrap())
        .to_scalar()
        .unwrap();
    let secret = ScalarBytes::from_scalar(&(scalar + offset));
    eco.payee
        .claim(A, &hex::encode(&ticket.lock.0), &secret.0)
        .await
        .unwrap();
    *eco.pool.estimate.lock().unwrap() = Ok(Some(FeeRate::from_sat_per_vb_u32(3)));
    eco.follow().await;
    let spending = eco.pool.waiting();
    assert_eq!(spending.len(), 2);
    assert_eq!(spending[0].compute_txid(), tx.compute_txid());
    assert_eq!(spending[0].input[0].witness.len(), 1);
    assert_eq!(
        spending[1].input[0].previous_output,
        OutPoint::new(tx.compute_txid(), 0)
    );
    eco.pool.mine();
    eco.mine(TERMS.depth - 1).await;
    eco.follow().await;
    assert_eq!(eco.state(&id), DepositState::Swept);
}

/// Hub A admits the provider's lock, answers that it refused it, and
/// refuses to void it: the deposit stays under way.
async fn deposit_refused_falsely() -> (Eco, [u8; 32]) {
    let eco = Eco::new(TERMS).await;
    let request = eco.request(1_000, 5);
    let terms = eco.provider.deposit(&request, None, &eco.pool).await;
    let hash = lock_hash(&[5; 32]);
    let funding = eco.pay(&hash, terms.unwrap().amount);
    eco.mine(TERMS.depth - 1).await;
    eco.net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    eco.net
        .fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let _ = (eco.provider)
        .deposit_funded(&hash, &funding, &eco.pool)
        .await;
    eco.follow().await;
    let lock = eco.provider.wallet().locks().unwrap().remove(0);
    assert!(matches!(lock.state, licash_wallet::LockState::Refused(_)));
    assert_ne!(eco.state(&hash), DepositState::Canceled);
    (eco, hash)
}

#[tokio::test]
async fn a_deposit_whose_lock_was_falsely_refused_and_paid_has_its_coin_claimed() {
    let (eco, hash) = deposit_refused_falsely().await;
    let lock = eco.provider.wallet().locks().unwrap().remove(0).id;
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1);
    eco.pool.mine();
    eco.mine(TERMS.depth - 1).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Swept);
}

#[tokio::test]
async fn a_deposit_whose_lock_was_falsely_refused_is_alerted_before_its_timeout_then_canceled() {
    let (eco, hash) = deposit_refused_falsely().await;
    let timeout = eco.provider.deposit_record(&hash).unwrap().unwrap().timeout;
    eco.mine(timeout - TERMS.sweep - eco.height()).await;
    eco.follow().await;
    eco.follow().await;
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("may keep the preimage"), "{alerts:?}");
    assert_ne!(eco.state(&hash), DepositState::Canceled);
    eco.mine(timeout + 7 - eco.height()).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Canceled);
    assert_eq!(eco.alerts().len(), 1);
}

/// A leg of a split deposit hub A admitted, answering that it refused it:
/// the deposit stays under way, and that leg claimed has its coin claimed.
#[tokio::test]
async fn a_split_deposit_with_a_leg_falsely_refused_and_paid_has_its_coin_claimed() {
    use licash::crypto::{generator_mul, Point, ScalarBytes};
    use licash_api::swaps::{PtlcReply, PtlcSign, SplitDeposit, SplitPayment};
    use licash_onchain::ptlc::{start, Spend};
    let eco = Eco::new(TERMS).await;
    eco.net.open_point_locks(A);
    eco.mine(0).await;
    let scalar = ScalarBytes([7; 32]).to_scalar().unwrap();
    let point = Point::from_projective(&generator_mul(&scalar));
    let payment = |amount| SplitPayment {
        address: eco.payee.address(),
        amount,
    };
    let plan = SplitDeposit {
        hub: eco.request(100, 1).hub,
        refund: Hex(refund_key().to_vec()),
        point: Hex(point.0.to_vec()),
        blocks: 15,
        payments: vec![payment(400), payment(500)],
    };
    let id = plan.id().unwrap();
    let terms = eco.provider.split_deposit(&plan, None, &eco.pool).await;
    let terms = terms.unwrap();
    let funding = eco.pay(&id, terms.amount);
    eco.mine(TERMS.depth - 1).await;
    let funded = eco.provider.deposit_funded(&id, &funding, &eco.pool).await;
    funded.unwrap();
    let begin = PtlcSign::Start { tx: None };
    let offer = eco.provider.sign_ptlc_deposit(&id, &begin, &eco.pool).await;
    let PtlcReply::Offer { session, tx, nonce } = offer.unwrap() else {
        panic!()
    };
    let tx: Transaction = bitcoin::consensus::deserialize(&tx.0).unwrap();
    let deposit = eco.provider.deposit_record(&id).unwrap().unwrap();
    let coin = deposit.htlc().unwrap();
    let spend = Spend {
        terms: &coin,
        tx: &tx,
        funding: deposit.funding.unwrap().0,
        value: Amount::from_sat(terms.amount),
        point: point.0,
    };
    let key = SecretKey::from_slice(&REFUND).unwrap();
    let (client, public) = start(&key);
    let nonce = nonce.0.as_slice().try_into().unwrap();
    let finish = PtlcSign::Finish {
        session,
        nonce: Hex(public.to_vec()),
        partial: Hex(client.partial(&spend, &key, nonce).unwrap().to_vec()),
    };
    eco.net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    eco.net
        .fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let _ = eco
        .provider
        .sign_ptlc_deposit(&id, &finish, &eco.pool)
        .await;
    eco.follow().await;
    let locks = eco.provider.wallet().locks().unwrap();
    let refused =
        |l: &&licash_wallet::Lock| matches!(l.state, licash_wallet::LockState::Refused(_));
    let lock = locks.iter().find(refused).unwrap();
    assert_ne!(eco.state(&id), DepositState::Canceled);

    let db = rusqlite::Connection::open(eco._dir.path().join("wallet.sqlite")).unwrap();
    let offset: [u8; 32] = db
        .query_row(
            "SELECT offset FROM provider_ptlc_legs WHERE lock = ?1",
            [hex::decode(&lock.id).unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let offset = ScalarBytes(offset).to_scalar().unwrap();
    let secret = ScalarBytes::from_scalar(&(scalar + offset));
    eco.payee.claim(A, &lock.id, &secret.0).await.unwrap();
    eco.follow().await;
    assert!(!eco.pool.waiting().is_empty());
    assert_ne!(eco.state(&id), DepositState::Canceled);
}

/// Hub A's chain and a mempool: what is broadcast waits there until a test
/// mines it.
#[derive(Clone)]
struct Pool {
    net: Arc<Net>,
    view: View,
    txs: Arc<Mutex<Vec<Transaction>>>,
    estimate: Arc<Mutex<Result<Option<FeeRate>, String>>>,
    asked: Arc<Mutex<Vec<u16>>>,
    refusing: Arc<Mutex<bool>>,
}

impl Pool {
    /// From now on (or no more) refuses every transaction, as a source
    /// does that holds none of the coins it spends.
    fn refuse(&self, refusing: bool) {
        *self.refusing.lock().unwrap() = refusing;
    }

    fn mine(&self) -> Vec<Transaction> {
        let txs: Vec<Transaction> = std::mem::take(&mut *self.txs.lock().unwrap());
        self.net.confirm(A, txs.clone());
        txs
    }

    fn waiting(&self) -> Vec<Transaction> {
        self.txs.lock().unwrap().clone()
    }
}

impl Blocks for Pool {
    fn height(&self) -> impl std::future::Future<Output = Result<u32, String>> + Send {
        Blocks::height(&self.view)
    }

    fn hash(
        &self,
        height: u32,
    ) -> impl std::future::Future<Output = Result<BlockHash, String>> + Send {
        self.view.hash(height)
    }

    fn filter(
        &self,
        hash: &BlockHash,
    ) -> impl std::future::Future<Output = Result<Option<Vec<u8>>, String>> + Send {
        self.view.filter(hash)
    }

    fn block(
        &self,
        hash: &BlockHash,
    ) -> impl std::future::Future<Output = Result<bitcoin::Block, String>> + Send {
        self.view.block(hash)
    }
}

impl Chain for Pool {
    fn broadcast(
        &self,
        tx: &Transaction,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send {
        if *self.refusing.lock().unwrap() {
            return std::future::ready(Err("missing inputs".to_string()));
        }
        let mut txs = self.txs.lock().unwrap();
        let spends = |t: &Transaction| {
            t.input.iter().any(|i| {
                tx.input
                    .iter()
                    .any(|o| o.previous_output == i.previous_output)
            })
        };
        txs.retain(|t| !spends(t));
        txs.push(tx.clone());
        std::future::ready(Ok(()))
    }

    fn pending_spend(
        &self,
        coin: &OutPoint,
    ) -> impl std::future::Future<Output = Result<Option<Transaction>, String>> + Send {
        let txs = self.txs.lock().unwrap();
        let spends = |t: &&Transaction| t.input.iter().any(|i| i.previous_output == *coin);
        std::future::ready(Ok(txs.iter().find(spends).cloned()))
    }

    fn fee_rate(
        &self,
        blocks: u16,
    ) -> impl std::future::Future<Output = Result<Option<FeeRate>, String>> + Send {
        self.asked.lock().unwrap().push(blocks);
        std::future::ready(self.estimate.lock().unwrap().clone())
    }
}

/// A transaction paying `output` of a coin made up: the hub's chain checks
/// nothing.
fn made_up(output: TxOut) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([0xf0; 32]), 3),
            ..Default::default()
        }],
        output: vec![output],
    }
}

fn refund_key() -> [u8; 32] {
    let secret = SecretKey::from_slice(&REFUND).unwrap();
    secret.x_only_public_key(&Secp256k1::new()).0.serialize()
}

struct Eco {
    net: Arc<Net>,
    _dir: tempfile::TempDir,
    provider: Arc<Provider<Link>>,
    payee: Wallet<Link>,
    pool: Pool,
}

impl Eco {
    /// Hub A, a provider holding 3,000 there taking deposits on `terms`,
    /// and a payee at A.
    async fn new(terms: DepositTerms) -> Self {
        Self::waiting_for_cosigns(terms, std::time::Duration::ZERO).await
    }

    /// As [`Eco::new`], each deposit paid on waiting `grace` for its claim
    /// by the key path.
    async fn waiting_for_cosigns(terms: DepositTerms, grace: std::time::Duration) -> Self {
        let net = Net::new();
        net.start(A, FEE);
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[0x50; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        wallet
            .receive(&net.pay(A, &wallet.address(), HELD))
            .unwrap();
        let provider = Provider::create(wallet, Config::default())
            .unwrap()
            .take_deposits(terms)
            .unwrap()
            .wait_for_cosigned_sweeps(grace);
        let provider = Arc::new(provider);
        let payee = Wallet::create(
            &dir.path().join("payee.sqlite"),
            &[0xd0; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        payee.add_hub(A).await.unwrap();
        let pool = Pool {
            net: net.clone(),
            view: net.view(A),
            txs: Arc::default(),
            estimate: Arc::new(Mutex::new(Ok(Some(FeeRate::from_sat_per_vb_u32(1))))),
            asked: Arc::default(),
            refusing: Arc::default(),
        };
        Self {
            net,
            _dir: dir,
            provider,
            payee,
            pool,
        }
    }

    fn height(&self) -> u32 {
        self.pool.view.height()
    }

    /// `blocks` mined, the provider's view of A following.
    async fn mine(&self, blocks: u32) {
        if blocks > 0 {
            self.net.mine(A, blocks, None);
        }
        self.provider.wallet().add_hub(A).await.unwrap();
    }

    /// The payee's request of a deposit of `amount` under the preimage
    /// `[seed; 32]`.
    fn request(&self, amount: u64, seed: u8) -> DepositRequest {
        DepositRequest {
            hub: self.payee.hubs().unwrap()[0].1.address,
            address: self.payee.address(),
            amount,
            hash: Hex(lock_hash(&[seed; 32]).to_vec()),
            refund: Hex(refund_key().to_vec()),
        }
    }

    /// The coin of the deposit under `hash` paying `value`, confirmed now:
    /// as its wallet tells of it.
    fn pay(&self, hash: &[u8; 32], value: u64) -> Funding {
        let deposit = self.provider.deposit_record(hash).unwrap().unwrap();
        let tx = made_up(TxOut {
            value: Amount::from_sat(value),
            script_pubkey: deposit.htlc().unwrap().script_pubkey(),
        });
        let txid = tx.compute_txid();
        self.net.confirm(A, vec![tx]);
        Funding {
            txid: txid.to_string(),
            vout: 0,
            height: self.height(),
        }
    }

    async fn follow(&self) {
        let pending = self.provider.follow_deposits(&self.pool).await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
    }

    fn state(&self, hash: &[u8; 32]) -> DepositState {
        self.provider.deposit_record(hash).unwrap().unwrap().state
    }

    fn held(&self) -> Msat {
        let balance = self.provider.wallet().balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == A)
            .map_or(Msat::ZERO, |b| b.available)
    }

    fn alerts(&self) -> Vec<String> {
        let events = self.provider.events(0, 100).unwrap();
        events
            .iter()
            .filter_map(|e| match e.notice() {
                Some(Notice::Alert { message }) => Some(message),
                _ => None,
            })
            .collect()
    }

    /// The lock the provider tells the payee to claim.
    fn lock(&self, hash: &[u8; 32]) -> String {
        let status = self.provider.deposit_status(hash).unwrap().unwrap();
        assert_eq!(status.state, ReceiveState::Locked);
        hex::encode(status.lock().unwrap().unwrap().as_bytes())
    }

    /// A deposit of `amount` under the preimage `[seed; 32]`, paid and told
    /// of at depth: its hash.
    async fn funded(&self, amount: u64, seed: u8) -> [u8; 32] {
        let terms = self
            .provider
            .deposit(&self.request(amount, seed), None, &self.pool)
            .await
            .unwrap();
        let hash = lock_hash(&[seed; 32]);
        let funding = self.pay(&hash, terms.amount);
        self.mine(TERMS.depth - 1).await;
        let status = self
            .provider
            .deposit_funded(&hash, &funding, &self.pool)
            .await
            .unwrap();
        assert_eq!(status.state, ReceiveState::Locked);
        hash
    }
}

#[tokio::test]
async fn a_deposit_told_of_is_locked_to_the_wallet_and_its_coin_claimed_once_it_claims() {
    let eco = Eco::new(TERMS).await;
    // Its info tells wallets its terms.
    let deposits = eco.provider.info().unwrap().deposits.unwrap();
    assert_eq!(
        (deposits.miner, deposits.depth, deposits.timeout),
        (200, 2, 400)
    );
    let tip = eco.height();
    let request = eco.request(1_000, 5);
    let terms = eco
        .provider
        .deposit(&request, None, &eco.pool)
        .await
        .unwrap();
    let hash = lock_hash(&[5; 32]);
    // The amount, the fee and the claim's miners, timed out late enough to
    // force the preimage out on Bitcoin should A keep it, then claim.
    assert_eq!(terms.amount, 1_000 + 1 + 200);
    assert_eq!((terms.timeout, terms.fund_by), (tip + TIMEOUT, tip + 6));
    let deposit = eco.provider.deposit_record(&hash).unwrap().unwrap();
    let htlc = deposit.htlc().unwrap();
    assert_eq!(htlc.refund.serialize(), refund_key());
    assert_eq!(htlc.claim.serialize().to_vec(), terms.claim.0);
    assert_eq!(
        terms.address,
        htlc.address(bitcoin::Network::Regtest).to_string()
    );
    assert!(licash_swaps::holds_hash(&eco._dir.path().join("wallet.sqlite"), &hash).unwrap());
    // The same request again answers the same terms; another under its
    // hash is declined.
    let again = eco
        .provider
        .deposit(&request, None, &eco.pool)
        .await
        .unwrap();
    assert_eq!(again, terms);
    let other = DepositRequest {
        amount: 900,
        ..request.clone()
    };
    let declined = eco.provider.deposit(&other, None, &eco.pool).await;
    assert_eq!(declined.unwrap_err().code, Code::Declined);
    // Nothing is locked, nor set aside, until its coin is told of.
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Open);
    assert_eq!(eco.held(), Msat::sats(HELD));
    let funding = eco.pay(&hash, terms.amount);
    // Not deep enough yet.
    let shallow = eco
        .provider
        .deposit_funded(&hash, &funding, &eco.pool)
        .await;
    assert_eq!(shallow.unwrap_err().code, Code::Invalid);
    eco.mine(1).await;
    let told_at = eco.height();
    let status = eco
        .provider
        .deposit_funded(&hash, &funding, &eco.pool)
        .await
        .unwrap();
    assert_eq!(status.state, ReceiveState::Locked);
    let deposit = eco.provider.deposit_record(&hash).unwrap().unwrap();
    assert_eq!(deposit.state, DepositState::Locked);
    // Within A's window, long before the coin times out.
    let expiry = deposit.expiry.unwrap();
    assert!(expiry <= told_at + 20 && expiry + LEAD + TERMS.sweep <= terms.timeout);
    assert!(eco.held() < Msat::sats(HELD - 1_000), "{}", eco.held());
    // Told again, the same.
    let again = eco
        .provider
        .deposit_funded(&hash, &funding, &eco.pool)
        .await
        .unwrap();
    assert_eq!(again, status);
    // The payee claims, showing the provider the preimage, which claims
    // the coin.
    let lock = eco.lock(&hash);
    let received = eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    assert_eq!(received.amount, Msat::sats(1_000));
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    let status = eco.provider.deposit_status(&hash).unwrap().unwrap();
    assert_eq!(status.state, ReceiveState::Settled);
    let claim = eco.pool.waiting();
    assert_eq!(claim.len(), 1);
    let outpoint = OutPoint::new(funding.txid.parse().unwrap(), 0);
    assert_eq!(htlc.preimage_in(&claim[0], outpoint), Some([5; 32]));
    assert!(claim[0].output[0].value.to_sat() > terms.amount - 200);
    let fallback = eco.provider.wallet().fallback_address().unwrap();
    assert_eq!(claim[0].output[0].script_pubkey, fallback.script_pubkey());
    // Claimed once deep enough.
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    eco.mine(1).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Swept);
    assert_eq!(eco.provider.open_deposits().unwrap(), 0);
    assert!(eco.alerts().is_empty());
}

impl Eco {
    /// A deposit of 1,000 under the preimage `[5; 32]` told of, claimed by
    /// its payee and paid on, its claim of the coin not yet mined: its hash
    /// and the height of its coin.
    async fn paid_on(&self) -> ([u8; 32], u32) {
        let hash = self.funded(1_000, 5).await;
        let lock = self.lock(&hash);
        self.payee.claim(A, &lock, &[5; 32]).await.unwrap();
        self.follow().await;
        assert_eq!(self.state(&hash), DepositState::Paid);
        let (_, height) = self
            .provider
            .deposit_record(&hash)
            .unwrap()
            .unwrap()
            .funding
            .unwrap();
        (hash, height)
    }
}

#[tokio::test]
async fn a_coin_reorganized_out_after_its_deposit_was_paid_on_is_alerted_once() {
    let eco = Eco::new(TERMS).await;
    let (hash, height) = eco.paid_on().await;
    eco.net.reorg(A, height - 1);
    eco.mine(3).await;
    eco.pool.refuse(true);
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    let alerts: Vec<String> = eco
        .alerts()
        .into_iter()
        .filter(|m| m.contains("reorganization"))
        .collect();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains(&hex::encode(hash)) && alerts[0].contains(&format!("height {height}")),
        "{alerts:?}"
    );
}

#[tokio::test]
async fn a_claim_refused_while_its_coin_is_in_its_block_is_not_alerted_as_reorganized() {
    let eco = Eco::new(TERMS).await;
    let (hash, _) = eco.paid_on().await;
    eco.mine(3).await;
    eco.pool.refuse(true);
    eco.follow().await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    assert!(eco.alerts().is_empty(), "{:?}", eco.alerts());
}

#[tokio::test]
async fn a_coin_never_told_of_locks_nothing_and_the_deposit_is_given_up() {
    let eco = Eco::new(TERMS).await;
    let terms = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await
        .unwrap();
    let hash = lock_hash(&[5; 32]);
    eco.pay(&hash, terms.amount);
    eco.mine(TERMS.window + TERMS.depth + RECEIVE_BLOCKS).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Canceled);
    assert!(eco.provider.wallet().locks().unwrap().is_empty());
    assert_eq!(eco.held(), Msat::sats(HELD));
    // Its terms are not answered again.
    let again = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await;
    assert_eq!(again.unwrap_err().code, Code::Declined);
    // Never told paid: forgotten a month later, as never asked.
    assert_eq!(
        eco.provider.forget_canceled(licash_store::now()).unwrap(),
        0
    );
    let later = licash_store::now() + licash_swaps::FORGET_AFTER + 60;
    assert_eq!(eco.provider.forget_canceled(later).unwrap(), 1);
    assert!(eco.provider.deposit_status(&hash).unwrap().is_none());
}

#[tokio::test]
async fn a_coin_of_another_amount_late_or_elsewhere_is_refused() {
    let eco = Eco::new(TERMS).await;
    let terms = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await
        .unwrap();
    let hash = lock_hash(&[5; 32]);
    let short = eco.pay(&hash, terms.amount - 1);
    eco.mine(TERMS.depth).await;
    let refused = eco.provider.deposit_funded(&hash, &short, &eco.pool).await;
    assert_eq!(refused.unwrap_err().code, Code::Invalid);
    // An output of the coin it does not have.
    let elsewhere = Funding { vout: 1, ..short };
    let refused = eco
        .provider
        .deposit_funded(&hash, &elsewhere, &eco.pool)
        .await;
    assert_eq!(refused.unwrap_err().code, Code::Invalid);
    // Confirmed after its window.
    eco.mine(TERMS.window).await;
    let late = eco.pay(&hash, terms.amount);
    eco.mine(TERMS.depth).await;
    let refused = eco.provider.deposit_funded(&hash, &late, &eco.pool).await;
    assert_eq!(refused.unwrap_err().code, Code::Declined);
    assert_eq!(eco.state(&hash), DepositState::Open);
    assert!(eco.provider.wallet().locks().unwrap().is_empty());
    // Of no deposit.
    let none = eco
        .provider
        .deposit_funded(&[9; 32], &late, &eco.pool)
        .await;
    assert_eq!(none.unwrap_err().code, Code::Declined);
}

/// [`Pool`], each block fetched counted, and fetched only once let.
struct Gated {
    pool: Pool,
    fetched: Arc<std::sync::atomic::AtomicUsize>,
    gate: Arc<tokio::sync::Semaphore>,
}

impl Blocks for Gated {
    fn height(&self) -> impl std::future::Future<Output = Result<u32, String>> + Send {
        Blocks::height(&self.pool)
    }

    fn hash(
        &self,
        height: u32,
    ) -> impl std::future::Future<Output = Result<BlockHash, String>> + Send {
        self.pool.hash(height)
    }

    fn filter(
        &self,
        hash: &BlockHash,
    ) -> impl std::future::Future<Output = Result<Option<Vec<u8>>, String>> + Send {
        self.pool.filter(hash)
    }

    fn block(
        &self,
        hash: &BlockHash,
    ) -> impl std::future::Future<Output = Result<bitcoin::Block, String>> + Send {
        self.fetched
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (gate, block) = (self.gate.clone(), self.pool.block(hash));
        async move {
            drop(gate.acquire().await.unwrap());
            block.await
        }
    }
}

impl Chain for Gated {
    fn broadcast(
        &self,
        tx: &Transaction,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send {
        self.pool.broadcast(tx)
    }

    fn pending_spend(
        &self,
        coin: &OutPoint,
    ) -> impl std::future::Future<Output = Result<Option<Transaction>, String>> + Send {
        self.pool.pending_spend(coin)
    }

    fn fee_rate(
        &self,
        blocks: u16,
    ) -> impl std::future::Future<Output = Result<Option<FeeRate>, String>> + Send {
        self.pool.fee_rate(blocks)
    }
}

#[tokio::test]
async fn a_coin_told_of_twice_at_once_is_fetched_once() {
    let eco = Eco::new(TERMS).await;
    let terms = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await
        .unwrap();
    let hash = lock_hash(&[5; 32]);
    let funding = eco.pay(&hash, terms.amount);
    eco.mine(TERMS.depth - 1).await;
    let gated = Gated {
        pool: eco.pool.clone(),
        fetched: Arc::default(),
        gate: Arc::new(tokio::sync::Semaphore::new(0)),
    };
    let (first, second, ()) = tokio::join!(
        eco.provider.deposit_funded(&hash, &funding, &gated),
        eco.provider.deposit_funded(&hash, &funding, &gated),
        async {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            gated.gate.add_permits(10);
        }
    );
    assert_eq!(gated.fetched.load(std::sync::atomic::Ordering::SeqCst), 1);
    let (done, refused) = if first.is_ok() {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(done.unwrap().state, ReceiveState::Locked);
    assert_eq!(refused.unwrap_err().code, Code::Unavailable);
}

#[tokio::test]
async fn a_coin_told_of_while_its_hubs_locks_are_unknown_waits_for_them() {
    let eco = Eco::new(TERMS).await;
    let terms = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await
        .unwrap();
    let hash = lock_hash(&[5; 32]);
    let funding = eco.pay(&hash, terms.amount);
    eco.mine(TERMS.depth - 1).await;
    // The hub's locks not known now, as a hub answering none.
    rusqlite::Connection::open(eco._dir.path().join("wallet.sqlite"))
        .unwrap()
        .execute("UPDATE hubs SET info = json_remove(info, '$.locks')", [])
        .unwrap();
    eco.provider
        .deposit_funded(&hash, &funding, &eco.pool)
        .await
        .unwrap();
    assert_eq!(eco.state(&hash), DepositState::Open, "not given up");
    assert!(eco.provider.wallet().locks().unwrap().is_empty());
    // Known again: locked.
    eco.mine(0).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Locked);
}

#[tokio::test]
async fn a_lock_never_claimed_is_refunded_and_the_coin_left_to_its_payer() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let expiry = eco
        .provider
        .deposit_record(&hash)
        .unwrap()
        .unwrap()
        .expiry
        .unwrap();
    eco.mine(expiry - eco.height() + 1).await;
    for _ in 0..4 {
        eco.mine(1).await;
        eco.follow().await;
    }
    assert_eq!(eco.state(&hash), DepositState::Canceled);
    let status = eco.provider.deposit_status(&hash).unwrap().unwrap();
    assert_eq!(status.state, ReceiveState::Canceled);
    assert!(eco.pool.waiting().is_empty());
    // The provider holds what it held, but the hub's fees.
    assert!(eco.held() >= Msat::sats(HELD - 2), "{}", eco.held());
    // Told paid and locked to: never forgotten.
    let later = licash_store::now() + licash_swaps::FORGET_AFTER + 60;
    assert_eq!(eco.provider.forget_canceled(later).unwrap(), 0);
    assert_eq!(eco.state(&hash), DepositState::Canceled);
}

/// The payer's refund of the coin of `deposit`.
fn taken_back(eco: &Eco, deposit: &licash_swaps::Deposit) -> Transaction {
    let (outpoint, _) = deposit.funding.unwrap();
    deposit
        .htlc()
        .unwrap()
        .refund_tx(
            outpoint,
            Amount::from_sat(deposit.pays),
            eco.payee_script(),
            FeeRate::from_sat_per_vb_u32(1),
            &SecretKey::from_slice(&REFUND).unwrap(),
        )
        .unwrap()
}

#[tokio::test]
async fn a_coin_taken_back_after_the_lock_was_claimed_is_lost_and_alerted() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let deposit = eco.provider.deposit_record(&hash).unwrap().unwrap();
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    // The provider follows no more until the coin timed out, and its payer
    // took it back.
    eco.mine(deposit.timeout + 1 - eco.height()).await;
    eco.net.confirm(A, vec![taken_back(&eco, &deposit)]);
    eco.mine(0).await;
    for _ in 1..6 {
        eco.follow().await;
        assert_eq!(eco.state(&hash), DepositState::Paid);
        assert!(eco.alerts().is_empty(), "{:?}", eco.alerts());
        eco.mine(1).await;
    }
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Lost);
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("is lost"), "{alerts:?}");
}

#[tokio::test]
async fn a_coin_taken_back_by_a_block_then_replaced_is_claimed_again() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let deposit = eco.provider.deposit_record(&hash).unwrap().unwrap();
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1);
    // The claim is never mined, and the network drops it.
    eco.mine(deposit.timeout + 1 - eco.height()).await;
    eco.pool.txs.lock().unwrap().clear();
    eco.net.confirm(A, vec![taken_back(&eco, &deposit)]);
    eco.mine(0).await;
    let height = eco.height();
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    assert!(eco.pool.waiting().is_empty());
    eco.net.reorg(A, height - 1);
    eco.mine(2).await;
    eco.follow().await;
    let waiting = eco.pool.waiting();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting[0].input[0].previous_output,
        deposit.funding.unwrap().0
    );
    eco.net.confirm(A, waiting);
    eco.mine(TERMS.depth).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Swept);
}

#[tokio::test]
async fn a_hub_neither_paying_nor_refunding_a_deposits_lock_is_alerted() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let expiry = eco
        .provider
        .deposit_record(&hash)
        .unwrap()
        .unwrap()
        .expiry
        .unwrap();
    // Expired at depth and A's reaction: A owes the refund, and withholds
    // it. Not told on that block, A refunds on its tick after it: two
    // blocks later.
    eco.mine(expiry + 1 + 2 + 1 - eco.height()).await;
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(
        eco.provider.follow_deposits(&eco.pool).await.unwrap().len(),
        1
    );
    assert!(eco.alerts().is_empty());
    eco.mine(1).await;
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    let pending = eco.provider.follow_deposits(&eco.pool).await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("may keep the preimage"), "{alerts:?}");
    assert!(alerts[0].contains("claim the deposit's coin"), "{alerts:?}");
    assert_eq!(eco.state(&hash), DepositState::Locked);
}

/// The depth signed into the lock times the alert, not the one the hub
/// announces since: else its refund request could not confirm in time.
#[tokio::test]
async fn a_hub_deepening_its_locks_after_the_lock_cannot_delay_the_alert() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let expiry = eco
        .provider
        .deposit_record(&hash)
        .unwrap()
        .unwrap()
        .expiry
        .unwrap();
    *eco.net.depth.lock().unwrap() = Some(100);
    eco.mine(expiry + 1 + 2 + 1 - eco.height()).await;
    let hubs = eco.provider.wallet().hubs().unwrap();
    assert_eq!(hubs[0].1.locks.as_ref().unwrap().min_depth, 100);
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(
        eco.provider.follow_deposits(&eco.pool).await.unwrap().len(),
        1
    );
    assert!(eco.alerts().is_empty());
    eco.mine(1).await;
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    let pending = eco.provider.follow_deposits(&eco.pool).await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("may keep the preimage"), "{alerts:?}");
    assert!(
        alerts[0].contains(&format!("confirmed after height {}", expiry + 1)),
        "{alerts:?}"
    );
}

/// A hub asking a deeper lock when locking than its lead counted leaves
/// the lock unmade: the coin is left to its payer.
#[tokio::test]
async fn a_hub_asking_a_deeper_lock_than_the_lead_counted_is_not_locked_to() {
    let eco = Eco::new(TERMS).await;
    let terms = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await
        .unwrap();
    let hash = lock_hash(&[5; 32]);
    let funding = eco.pay(&hash, terms.amount);
    eco.mine(TERMS.depth - 1).await;
    *eco.net.depth.lock().unwrap() = Some(40);
    let asked = eco.net.asked.lock().unwrap().len();
    let status = eco
        .provider
        .deposit_funded(&hash, &funding, &eco.pool)
        .await
        .unwrap();
    assert_ne!(status.state, ReceiveState::Locked);
    assert_eq!(eco.state(&hash), DepositState::Canceled);
    let reason = eco.provider.deposit_record(&hash).unwrap().unwrap().reason;
    assert!(
        reason.as_deref().is_some_and(|r| r.contains("not locked")),
        "{reason:?}"
    );
    assert!(eco.provider.wallet().locks().unwrap().is_empty());
    assert_eq!(eco.held(), Msat::sats(HELD));
    let sent = eco.net.asked.lock().unwrap()[asked..].to_vec();
    assert!(
        sent.iter().all(|(url, _)| !url.ends_with(licash_api::LOCK)),
        "{sent:?}"
    );
}

/// A hub that stops reporting a rising height is alerted on all the same,
/// by the chain's tip (as the reporter of F-301, Argus, found it was not).
#[tokio::test]
async fn a_hub_whose_reported_height_froze_is_alerted_on_by_the_chains_tip() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let expiry = eco
        .provider
        .deposit_record(&hash)
        .unwrap()
        .unwrap()
        .expiry
        .unwrap();
    // The chain moves on, the provider's view of A does not: its wallet
    // is not asked of A again.
    let alert_at = expiry + 1 + 2 + 2;
    let quietly = |blocks: u32| {
        eco.net.mine(A, blocks, None);
        for _ in 0..10 {
            eco.net.fail(licash_api::INFO, Fault::Lost);
        }
    };
    quietly(alert_at - 1 - eco.height());
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(
        eco.provider.follow_deposits(&eco.pool).await.unwrap().len(),
        1
    );
    assert!(eco.alerts().is_empty());
    quietly(1);
    eco.net.fail(licash_api::REFUND, Fault::Lost);
    assert_eq!(
        eco.provider.follow_deposits(&eco.pool).await.unwrap().len(),
        1
    );
    let alerts = eco.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("may keep the preimage"), "{alerts:?}");
}

#[tokio::test]
async fn deposits_are_declined_past_what_the_provider_holds_or_its_timeout() {
    let eco = Eco::new(TERMS).await;
    let declined = eco
        .provider
        .deposit(&eco.request(HELD, 5), None, &eco.pool)
        .await;
    assert_eq!(declined.unwrap_err().code, Code::Declined);
    let invalid = eco
        .provider
        .deposit(&eco.request(TERMS.max + 1, 5), None, &eco.pool)
        .await;
    assert_eq!(invalid.unwrap_err().code, Code::Invalid);
    // A's windows need more blocks than the provider gives a coin.
    let eco = Eco::new(DepositTerms {
        timeout: TIMEOUT - 1,
        ..TERMS
    })
    .await;
    let declined = eco
        .provider
        .deposit(&eco.request(1_000, 5), None, &eco.pool)
        .await;
    let problem = declined.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(problem.message.contains("time out"), "{}", problem.message);
}

#[tokio::test]
async fn deposits_told_of_once_too_little_is_left_lock_nothing() {
    let eco = Eco::new(TERMS).await;
    let first = eco
        .provider
        .deposit(&eco.request(2_000, 5), None, &eco.pool)
        .await
        .unwrap();
    let second = eco
        .provider
        .deposit(&eco.request(2_000, 6), None, &eco.pool)
        .await
        .unwrap();
    let (one, two) = (lock_hash(&[5; 32]), lock_hash(&[6; 32]));
    let paid_one = eco.pay(&one, first.amount);
    let paid_two = eco.pay(&two, second.amount);
    eco.mine(TERMS.depth).await;
    let status = eco
        .provider
        .deposit_funded(&one, &paid_one, &eco.pool)
        .await
        .unwrap();
    assert_eq!(status.state, ReceiveState::Locked);
    let status = eco
        .provider
        .deposit_funded(&two, &paid_two, &eco.pool)
        .await
        .unwrap();
    assert_eq!(status.state, ReceiveState::Canceled);
    assert_eq!(eco.state(&two), DepositState::Canceled);
    assert_eq!(eco.provider.wallet().locks().unwrap().len(), 1);
}

impl Eco {
    /// A script of the payee's on Bitcoin.
    fn payee_script(&self) -> bitcoin::ScriptBuf {
        self.payee.fallback_address().unwrap().script_pubkey()
    }
}

/// Where a wallet reaches the provider.
const PROVIDER: &str = "http://provider.test";

/// A wallet's way to the hubs and the provider, which follows A's chain.
#[derive(Clone)]
struct Client {
    net: Arc<Net>,
    provider: Arc<Provider<Link>>,
    pool: Pool,
}

impl Client {
    async fn serve(&self, path: &str, body: Option<Vec<u8>>) -> Result<Vec<u8>, Problem> {
        let provider = &self.provider;
        let json = |v: &dyn erased::Json| v.json();
        match (path, body) {
            (swaps::SWAPS_INFO, None) => Ok(json(&provider.info().unwrap())),
            (swaps::DEPOSITS, Some(body)) => {
                let request: DepositRequest = serde_json::from_slice(&body).unwrap();
                Ok(json(&provider.deposit(&request, None, &self.pool).await?))
            }
            (path, Some(body)) if path.ends_with("/cosign") || path.ends_with("/sweep") => {
                let (rest, what) = path[swaps::DEPOSITS.len() + 1..].split_once('/').unwrap();
                let hash = licash_api::hash_of(rest)?;
                if what == "cosign" {
                    let ask = serde_json::from_slice(&body).unwrap();
                    return Ok(json(
                        &provider.cosign_deposit(&hash, &ask, &self.pool).await?,
                    ));
                }
                let ask = serde_json::from_slice(&body).unwrap();
                provider.deposit_swept(&hash, &ask, &self.pool).await?;
                Ok(json(&serde_json::json!({})))
            }
            (path, body) => {
                let hash = licash_api::hash_of(&path[swaps::DEPOSITS.len() + 1..])?;
                if let Some(body) = body {
                    let funding: Funding = serde_json::from_slice(&body).unwrap();
                    let status = provider.deposit_funded(&hash, &funding, &self.pool);
                    return Ok(json(&status.await?));
                }
                match provider.deposit_status(&hash).unwrap() {
                    Some(status) => Ok(json(&status)),
                    None => Err(Problem::new(Code::UnknownLock, "no deposit")),
                }
            }
        }
    }
}

mod erased {
    pub trait Json {
        fn json(&self) -> Vec<u8>;
    }

    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> Vec<u8> {
            serde_json::to_vec(self).unwrap()
        }
    }
}

impl Transport for Client {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (client, url) = (self.clone(), url.to_owned());
        async move {
            let Some(path) = url.strip_prefix(PROVIDER) else {
                return client.net.serve(&url, body);
            };
            Ok(match client.serve(path, body).await {
                Ok(body) => Response { status: 200, body },
                Err(problem) => Response {
                    status: problem.code.status(),
                    body: serde_json::to_vec(&problem).unwrap(),
                },
            })
        }
    }
}

impl Eco {
    /// A wallet at A reaching the provider at [`PROVIDER`].
    async fn client(&self, seed: u8) -> Wallet<Client> {
        let client = Client {
            net: self.net.clone(),
            provider: self.provider.clone(),
            pool: self.pool.clone(),
        };
        let wallet = Wallet::create(
            &self._dir.path().join(format!("client-{seed}.sqlite")),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            client,
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        wallet
    }

    /// A coin paying `value` to `address`, confirmed now.
    fn pay_to(&self, address: &str, value: u64) -> Txid {
        let address: bitcoin::Address<bitcoin::address::NetworkUnchecked> =
            address.parse().unwrap();
        let tx = made_up(TxOut {
            value: Amount::from_sat(value),
            script_pubkey: address.assume_checked().script_pubkey(),
        });
        let txid = tx.compute_txid();
        self.net.confirm(A, vec![tx]);
        txid
    }
}

#[tokio::test]
async fn a_wallet_deposits_on_bitcoin_through_a_provider_and_claims_its_notes() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x61).await;
    let offer = wallet.deposit_offer(PROVIDER, A).await.unwrap();
    // What it holds at A, but A's fee on its lock.
    assert_eq!((offer.terms.min, offer.max), (100, HELD - 1));
    let refused = wallet.deposit_through(PROVIDER, A, 99).await;
    assert!(matches!(refused, Err(licash_wallet::Error::Invalid(_))));
    let tip = eco.height();
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    assert_eq!(deposit.provider.as_deref(), Some(PROVIDER));
    assert_eq!(deposit.state, licash_wallet::DepositState::Open);
    let terms = deposit.terms.clone().unwrap();
    assert_eq!((terms.pays, terms.timeout), (1_201, tip + TIMEOUT));
    let hash: [u8; 32] = hex::decode(&deposit.hash).unwrap().try_into().unwrap();
    // A coin of another amount is no payment of it.
    eco.pay_to(&terms.address, terms.pays - 1);
    eco.mine(TERMS.depth).await;
    let (followed, _) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert_eq!(followed.len(), 1);
    assert_eq!(followed[0].funding, None);
    // Paid exactly: told of once deep enough, then locked and claimed.
    let txid = eco.pay_to(&terms.address, terms.pays);
    let paid_at = eco.height();
    let (followed, _) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert_eq!(followed[0].funding, None);
    assert_eq!(eco.state(&hash), DepositState::Open);
    eco.mine(TERMS.depth - 1).await;
    let (followed, pending) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    let deposit = &followed[0];
    assert_eq!(deposit.state, licash_wallet::DepositState::Received);
    assert_eq!(deposit.funding, Some((OutPoint::new(txid, 0), paid_at)));
    let balance = wallet.balance().unwrap();
    assert_eq!(
        balance.iter().find(|b| b.hub == A).unwrap().available,
        Msat::sats(1_000)
    );
    // The provider claims the coin by its key path, signed with the wallet
    // once it received its notes, and is paid on with the preimage the
    // wallet's claim showed.
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    assert_eq!(eco.pool.waiting().len(), 1);
    // Done: nothing more is followed.
    let (followed, _) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(followed.is_empty());
    assert!(wallet.deposits_to_refund(terms.timeout).unwrap().is_empty());
}

/// What the provider is asked to pay is a one-time address, derived from
/// the seed, not the one the wallet reuses; the notes of its lock are spent
/// as any.
#[tokio::test]
async fn a_deposit_asks_its_provider_to_pay_a_one_time_address_whose_notes_are_spendable() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x6c).await;
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    let terms = deposit.terms.clone().unwrap();
    eco.pay_to(&terms.address, terms.pays);
    eco.mine(TERMS.depth).await;
    let (_, pending) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    let file = rusqlite::Connection::open(eco._dir.path().join("wallet.sqlite")).unwrap();
    let address: Vec<u8> = file
        .query_row("SELECT address FROM provider_deposits", [], |r| r.get(0))
        .unwrap();
    assert_eq!(address, one_time_address(0x6c, 0));
    assert_ne!(address, wallet.address().to_bytes().to_vec());
    let held = || -> Msat { wallet.balance().unwrap().iter().map(|b| b.available).sum() };
    assert_eq!(held(), Msat::sats(1_000));
    wallet
        .send(A, &eco.payee.address(), Msat::sats(900))
        .await
        .unwrap();
    assert!(held() <= Msat::sats(100));
}

/// Terms whose coin could time out after her contracts are closed are
/// never paid: the deposit is canceled with nothing kept of the terms, and
/// terms within the horizon, or none protecting, are kept as ever.
#[tokio::test]
async fn terms_timing_out_after_her_contracts_close_are_refused_before_a_coin_is_paid() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x6d).await;
    let horizon = |h: Option<u32>| Arc::new(move |_: &[String], _: u32| Ok::<_, String>(h));
    wallet.guard_locks(horizon(Some(0)));
    let refused = wallet.deposit_through(PROVIDER, A, 1_000).await;
    assert!(
        matches!(
            &refused,
            Err(licash_wallet::Error::Unprotected { horizon: 0, .. })
        ),
        "{refused:?}"
    );
    let kept = wallet.deposits().unwrap();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].terms.is_none());
    assert!(matches!(
        kept[0].state,
        licash_wallet::DepositState::Canceled(_)
    ));
    wallet.guard_locks(horizon(Some(u32::MAX)));
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    assert!(deposit.terms.is_some());
    wallet.guard_locks(horizon(None));
    assert!(wallet
        .deposit_through(PROVIDER, A, 1_000)
        .await
        .unwrap()
        .terms
        .is_some());
}

/// A deposit whose provider does not answer when its payment is told of
/// is said to be waiting, until it is followed again.
#[tokio::test]
async fn a_deposit_whose_provider_does_not_answer_is_waiting_until_it_does() {
    let eco = Eco::new(TERMS).await;
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wallet = Wallet::create(
        &eco._dir.path().join("muted.sqlite"),
        &[0x6e; 32],
        ChainProfile::Core30DefaultRegtest,
        Mute {
            client: wallet_client(&eco),
            down: down.clone(),
        },
    )
    .unwrap();
    wallet.add_hub(A).await.unwrap();
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    assert_eq!(wallet.deposit_waiting(&deposit.hash), None);
    let terms = deposit.terms.clone().unwrap();
    eco.pay_to(&terms.address, terms.pays);
    eco.mine(TERMS.depth).await;
    down.store(true, std::sync::atomic::Ordering::Relaxed);
    let (_, pending) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert!(wallet.deposit_waiting(&deposit.hash).is_some());
    down.store(false, std::sync::atomic::Ordering::Relaxed);
    let (_, pending) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    assert_eq!(wallet.deposit_waiting(&deposit.hash), None);
}

/// A provider that answers as [`Client`] does, but of a deposit asked
/// about while `down`, not at all.
#[derive(Clone)]
struct Mute {
    client: Client,
    down: Arc<std::sync::atomic::AtomicBool>,
}

impl Transport for Mute {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let this = self.clone();
        let url = url.to_owned();
        async move {
            let asked = url.len() > PROVIDER.len() + swaps::DEPOSITS.len() + 1;
            let down = this.down.load(std::sync::atomic::Ordering::Relaxed);
            if down && asked && url.starts_with(PROVIDER) {
                return Err("provider down".into());
            }
            this.client.request(&url, body).await
        }
    }
}

/// A wallet asking where a deposit stands that its provider canceled and
/// forgot, never paid, finds it canceled once it is older than a provider
/// keeps one: pending until then, as a provider that lost it.
#[tokio::test]
async fn a_deposit_forgotten_by_its_provider_is_canceled_once_that_old() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x62).await;
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    let hash: [u8; 32] = hex::decode(&deposit.hash).unwrap().try_into().unwrap();
    eco.mine(TERMS.window + TERMS.depth + RECEIVE_BLOCKS + 1)
        .await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Canceled);
    let later = licash_store::now() + licash_swaps::FORGET_AFTER + 60;
    assert_eq!(eco.provider.forget_canceled(later).unwrap(), 1);
    let (followed, pending) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert_eq!(followed[0].state, licash_wallet::DepositState::Open);
    assert!(pending[0].1.contains("UnknownLock"), "{pending:?}");
    let db = rusqlite::Connection::open(eco._dir.path().join("client-98.sqlite")).unwrap();
    let aged = licash_store::now() - licash_api::swaps::FORGOTTEN_AFTER - 60;
    db.execute("UPDATE deposits SET created_at = ?1", [aged])
        .unwrap();
    let (followed, _) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(matches!(
        &followed[0].state,
        licash_wallet::DepositState::Canceled(why) if why.contains("forgotten")
    ));
}

#[tokio::test]
async fn a_deposit_never_paid_through_a_provider_is_canceled_and_a_late_payment_refunded() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x61).await;
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    let terms = deposit.terms.clone().unwrap();
    let hash: [u8; 32] = hex::decode(&deposit.hash).unwrap().try_into().unwrap();
    // Paid after its window: never told of, and given up by the provider.
    eco.mine(TERMS.window + 1).await;
    let txid = eco.pay_to(&terms.address, terms.pays);
    eco.mine(TERMS.depth + RECEIVE_BLOCKS).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Canceled);
    let (followed, _) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(matches!(
        followed[0].state,
        licash_wallet::DepositState::Canceled(_)
    ));
    assert!(wallet.locks().unwrap().is_empty());
    // Its payer takes the coin back after its timeout.
    assert!(wallet
        .deposits_to_refund(terms.timeout - 1)
        .unwrap()
        .is_empty());
    let due = wallet.deposits_to_refund(terms.timeout).unwrap();
    assert_eq!(due.len(), 1);
    let to = wallet.fallback_address().unwrap().script_pubkey();
    let refund = wallet
        .refund_deposit(
            &deposit.hash,
            OutPoint::new(txid, 0),
            Amount::from_sat(terms.pays),
            to,
            FeeRate::from_sat_per_vb_u32(1),
        )
        .unwrap();
    assert_eq!(refund.lock_time.to_consensus_u32(), terms.timeout);
    assert!(matches!(
        wallet.deposit_of(&deposit.hash).unwrap().state,
        licash_wallet::DepositState::Refunded(_)
    ));

    // Its owner speeds it up: at the fee quoted, of the same coin to the
    // same address, recorded in its place.
    let value = Amount::from_sat(terms.pays);
    let at = |vb: u32| FeeRate::from_sat_per_vb_u32(vb);
    let paid = |tx: &bitcoin::Transaction| tx.output.iter().map(|o| o.value.to_sat()).sum::<u64>();
    let quoted = wallet
        .speed_up_refund_fee(&deposit.hash, value, at(5))
        .unwrap();
    let faster = wallet.speed_up_refund(&deposit.hash, value, at(5)).unwrap();
    assert_eq!(terms.pays - paid(&faster), quoted);
    assert_eq!(quoted, at(5).fee_wu(faster.weight()).unwrap().to_sat());
    assert_eq!(
        faster.input[0].previous_output,
        refund.input[0].previous_output
    );
    assert_eq!(
        faster.output[0].script_pubkey,
        refund.output[0].script_pubkey
    );
    assert_eq!(faster.lock_time, refund.lock_time);
    assert_eq!(
        wallet.deposit_refund(&deposit.hash).unwrap(),
        Some(faster.clone())
    );
    assert_eq!(
        wallet.deposit_of(&deposit.hash).unwrap().state,
        licash_wallet::DepositState::Refunded(faster.compute_txid())
    );
    // At no higher rate: the least that takes its place.
    let least = wallet.speed_up_refund(&deposit.hash, value, at(1)).unwrap();
    let least_fee = terms.pays - paid(&least);
    assert!(
        least_fee >= quoted + least.vsize() as u64,
        "{least_fee} {quoted}"
    );
    assert!(
        least_fee <= quoted + least.vsize() as u64 + 1,
        "{least_fee} {quoted}"
    );
    // None found in a block: none settled on but the latest.
    assert_eq!(wallet.settle_refund(&deposit.hash).unwrap(), None);
    assert_eq!(wallet.deposit_refund(&deposit.hash).unwrap(), Some(least));
}

#[tokio::test]
async fn a_deposit_refund_is_sped_up_only_once_made_and_while_its_coin_can_pay() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x61).await;
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    let terms = deposit.terms.clone().unwrap();
    let value = Amount::from_sat(terms.pays);
    let at = |vb: u32| FeeRate::from_sat_per_vb_u32(vb);
    // No refund made: nothing to speed up, nothing recorded.
    let none = wallet.speed_up_refund(&deposit.hash, value, at(5));
    assert!(
        matches!(none, Err(licash_wallet::Error::Invalid(_))),
        "{none:?}"
    );
    assert_eq!(wallet.settle_refund(&deposit.hash).unwrap(), None);
    let to = wallet.fallback_address().unwrap().script_pubkey();
    let funding = OutPoint::new(bitcoin::Txid::from_byte_array([7; 32]), 0);
    let refund = wallet
        .refund_deposit(&deposit.hash, funding, value, to, at(3))
        .unwrap();
    // More than the coin can pay, its refund left but dust: refused, the
    // refund kept.
    let much = wallet.speed_up_refund(&deposit.hash, value, at(1_000));
    assert!(
        matches!(much, Err(licash_wallet::Error::Invalid(_))),
        "{much:?}"
    );
    assert_eq!(wallet.deposit_refund(&deposit.hash).unwrap(), Some(refund));
}

#[tokio::test]
async fn terms_a_provider_answers_for_another_payment_are_never_paid() {
    let eco = Eco::new(TERMS).await;
    let wallet = eco.client(0x61).await;
    // The provider asks more for its claim's miners than it says.
    let mut info = eco.provider.info().unwrap();
    info.deposits.as_mut().unwrap().miner = 100;
    let lying = Wallet::create(
        &eco._dir.path().join("lied-to.sqlite"),
        &[0x62; 32],
        ChainProfile::Core30DefaultRegtest,
        Lying {
            client: wallet_client(&eco),
            info,
        },
    )
    .unwrap();
    lying.add_hub(A).await.unwrap();
    let deposit = lying.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    match &deposit.state {
        licash_wallet::DepositState::Canceled(why) => {
            assert!(why.contains("of 1201 for 1101"), "{why}")
        }
        state => panic!("{state:?}"),
    }
    assert!(deposit.terms.is_none());
    drop(wallet);
}

fn wallet_client(eco: &Eco) -> Client {
    Client {
        net: eco.net.clone(),
        provider: eco.provider.clone(),
        pool: eco.pool.clone(),
    }
}

/// A provider saying `info` of itself, answering as [`Client`] otherwise.
#[derive(Clone)]
struct Lying {
    client: Client,
    info: licash_api::swaps::Info,
}

impl Transport for Lying {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let this = self.clone();
        let url = url.to_owned();
        async move {
            if url == format!("{PROVIDER}{}", swaps::SWAPS_INFO) {
                let body = serde_json::to_vec(&this.info).unwrap();
                return Ok(Response { status: 200, body });
            }
            this.client.request(&url, body).await
        }
    }
}

/// A claim by the key path: a signature alone in its witness.
fn by_key(tx: &Transaction) -> bool {
    let witness: Vec<&[u8]> = tx.input[0].witness.iter().collect();
    matches!(witness.as_slice(), [signature] if signature.len() == 64)
}

impl Eco {
    /// The claim of the deposit `hash`'s coin by the key path the provider
    /// offers, signed by its wallet (of [`REFUND`]) as it is offered, and
    /// as `tamper` changes it after.
    async fn cosigned(&self, hash: &[u8; 32], tamper: impl Fn(&mut Transaction)) -> Transaction {
        let deposit = self.provider.deposit_record(hash).unwrap().unwrap();
        let htlc = deposit.htlc().unwrap();
        let (outpoint, _) = deposit.funding.unwrap();
        let secret = SecretKey::from_slice(&REFUND).unwrap();
        let (started, nonce) = licash_onchain::cosign::start(&htlc, &secret).unwrap();
        let ask = licash_api::CosignStart::new(nonce);
        let offer = self
            .provider
            .cosign_deposit(hash, &ask, &self.pool)
            .await
            .unwrap();
        let tx: Transaction = bitcoin::consensus::deserialize(&offer.tx.0).unwrap();
        let (nonce, partial) = (offer.part.nonce().unwrap(), offer.part.partial().unwrap());
        let value = Amount::from_sat(deposit.pays);
        let mut signed = started
            .finish(&tx, outpoint, value, &nonce, &partial)
            .unwrap();
        tamper(&mut signed);
        signed
    }

    async fn hand_back(&self, hash: &[u8; 32], tx: &Transaction) -> Result<(), Problem> {
        let ask = licash_api::Cosigned {
            tx: Hex(bitcoin::consensus::serialize(tx)),
        };
        self.provider.deposit_swept(hash, &ask, &self.pool).await
    }
}

/// A wallet whose provider cosigns signs the provider's claim of the
/// deposit's coin by the key path once it received its notes: on Bitcoin
/// a signature alone, paying the provider, which takes it as its claim.
#[tokio::test]
async fn a_deposits_coin_claimed_by_its_key_path_shows_nothing_of_its_terms() {
    let eco = Eco::new(TERMS).await;
    let features = eco.provider.info().unwrap().features;
    assert!(
        features.iter().any(|f| f == swaps::FEATURE_COSIGN),
        "{features:?}"
    );
    let wallet = eco.client(0x61).await;
    let deposit = wallet.deposit_through(PROVIDER, A, 1_000).await.unwrap();
    let terms = deposit.terms.clone().unwrap();
    let hash: [u8; 32] = hex::decode(&deposit.hash).unwrap().try_into().unwrap();
    eco.pay_to(&terms.address, terms.pays);
    eco.mine(TERMS.depth - 1).await;
    let (followed, pending) = wallet.follow_deposits_through(&eco.pool).await.unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    assert_eq!(followed[0].state, licash_wallet::DepositState::Received);
    // Handed back as soon as the notes were received, the provider not
    // told of the preimage yet.
    assert_eq!(eco.state(&hash), DepositState::Locked);
    let claim = eco.pool.waiting();
    assert_eq!(claim.len(), 1);
    assert!(by_key(&claim[0]), "{claim:?}");
    let fallback = eco.provider.wallet().fallback_address().unwrap();
    assert_eq!(claim[0].output[0].script_pubkey, fallback.script_pubkey());
    let shown = bitcoin::consensus::serialize(&claim[0]);
    assert!(!shown.windows(32).any(|w| w == hash.as_slice()));
    let record = eco.provider.deposit_record(&hash).unwrap().unwrap();
    assert_eq!(record.sweep.as_ref(), Some(&claim[0]));
    // Paid on, its claim stands: broadcast again, the same.
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    assert_eq!(eco.pool.waiting(), claim);
    eco.pool.mine();
    eco.mine(1).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Swept);
    assert!(eco.alerts().is_empty());
}

/// The provider keeps a claim by the key path handed back only signed
/// whole of the coin's output key over the claim it offered, paying it:
/// one changed after is refused, nothing recorded.
#[tokio::test]
async fn a_provider_keeps_a_claim_by_the_key_path_only_signed_whole_and_paying_it() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let elsewhere = eco.payee_script();
    let redirected = eco
        .cosigned(&hash, |tx| tx.output[0].script_pubkey = elsewhere.clone())
        .await;
    let refused = eco.hand_back(&hash, &redirected).await.unwrap_err();
    assert_eq!(refused.code, Code::Invalid);
    let unsigned = eco
        .cosigned(&hash, |tx| tx.input[0].witness = bitcoin::Witness::new())
        .await;
    assert_eq!(
        eco.hand_back(&hash, &unsigned).await.unwrap_err().code,
        Code::Invalid
    );
    assert_eq!(
        eco.provider.deposit_record(&hash).unwrap().unwrap().sweep,
        None
    );
    assert!(eco.pool.waiting().is_empty());
    let signed = eco.cosigned(&hash, |_| {}).await;
    eco.hand_back(&hash, &signed).await.unwrap();
    assert_eq!(eco.pool.waiting(), vec![signed.clone()]);
    // Handed back again, the same: no higher fee, refused.
    let again = eco.hand_back(&hash, &signed).await.unwrap_err();
    assert_eq!(again.code, Code::Declined);
    let unknown = eco.hand_back(&[9; 32], &signed).await.unwrap_err();
    assert_eq!(unknown.code, Code::UnknownLock);
    // Paid on and claimed by the key path: swept.
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), vec![signed]);
    eco.pool.mine();
    eco.mine(1).await;
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Swept);
}

/// Once its claim by the script is out, the provider offers no claim by
/// the key path at a rate no higher: same-rate, it would not replace it.
#[tokio::test]
async fn a_claim_by_the_script_out_first_is_left_to_confirm() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(1_000, 5).await;
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    let claim = eco.pool.waiting();
    assert!(!by_key(&claim[0]));
    let deposit = eco.provider.deposit_record(&hash).unwrap().unwrap();
    let secret = SecretKey::from_slice(&REFUND).unwrap();
    let (_, nonce) = licash_onchain::cosign::start(&deposit.htlc().unwrap(), &secret).unwrap();
    let declined = eco
        .provider
        .cosign_deposit(&hash, &licash_api::CosignStart::new(nonce), &eco.pool)
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert_eq!(eco.pool.waiting(), claim);
}

/// A provider waiting for its deposits' claims by the key path claims
/// none by the script for a while once paid on: the wallet's, handed back
/// meanwhile, is its claim.
#[tokio::test]
async fn a_deposit_paid_on_waits_a_little_for_its_claim_by_the_key_path() {
    let grace = std::time::Duration::from_secs(3_600);
    let eco = Eco::waiting_for_cosigns(TERMS, grace).await;
    let hash = eco.funded(1_000, 5).await;
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    assert!(eco.pool.waiting().is_empty());
    let signed = eco.cosigned(&hash, |_| {}).await;
    eco.hand_back(&hash, &signed).await.unwrap();
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), vec![signed]);
}

/// Claims of deposits' coins while the chain's fee estimate moves: the
/// provider claims before the coin times out whatever the estimate does,
/// each claim replacing the last only by paying more.
const SPIKED: u64 = 2_000;

/// A rate of `sat_per_vb` sat/vB in sat/kwu.
fn per_vb(sat_per_vb: u64) -> u64 {
    sat_per_vb * 250
}

/// What `kwu` sat/kwu pays a transaction of `tx`'s weight.
fn fee_at(tx: &Transaction, kwu: u64) -> u64 {
    FeeRate::from_sat_per_kwu(kwu)
        .fee_wu(tx.weight())
        .unwrap()
        .to_sat()
}

/// The blocks asked of the estimate `left` blocks before the deadline.
fn target(left: u32) -> u16 {
    (left / 2).clamp(1, 144) as u16
}

impl Eco {
    fn estimate_is(&self, estimate: Result<Option<FeeRate>, String>) {
        *self.pool.estimate.lock().unwrap() = estimate;
    }

    fn estimate_kwu(&self, kwu: u64) {
        self.estimate_is(Ok(Some(FeeRate::from_sat_per_kwu(kwu))));
    }

    fn pays(&self, hash: &[u8; 32]) -> u64 {
        self.provider.deposit_record(hash).unwrap().unwrap().pays
    }

    fn fee_of(&self, hash: &[u8; 32], tx: &Transaction) -> u64 {
        let paid: u64 = tx.output.iter().map(|o| o.value.to_sat()).sum();
        self.pays(hash) - paid
    }

    fn dust(&self, tx: &Transaction) -> u64 {
        tx.output[0].script_pubkey.minimal_non_dust().to_sat()
    }

    /// A deposit of [`SPIKED`] told of, its notes claimed by its wallet,
    /// the provider not yet following.
    async fn claimed(&self, seed: u8) -> [u8; 32] {
        let hash = self.funded(SPIKED, seed).await;
        let lock = self.lock(&hash);
        self.payee.claim(A, &lock, &[seed; 32]).await.unwrap();
        hash
    }

    /// Blocks mined until `left` remain before the deposit's coin times
    /// out.
    async fn until_left(&self, hash: &[u8; 32], left: u32) {
        let timeout = self.provider.deposit_record(hash).unwrap().unwrap().timeout;
        self.mine(timeout - left - self.height()).await;
    }

    fn left(&self, hash: &[u8; 32]) -> u32 {
        let timeout = self.provider.deposit_record(hash).unwrap().unwrap().timeout;
        timeout - self.height()
    }

    /// The one claim waiting in the mempool, the one the provider keeps.
    fn only_claim(&self, hash: &[u8; 32]) -> Transaction {
        let waiting = self.pool.waiting();
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        let record = self.provider.deposit_record(hash).unwrap().unwrap();
        assert_eq!(record.sweep.as_ref(), Some(&waiting[0]));
        waiting[0].clone()
    }

    /// `new` takes the place of `old` in a node's mempool: the same coin
    /// and payee, the fee higher by the relay's increment and the rate
    /// higher.
    fn assert_replaces(&self, hash: &[u8; 32], old: &Transaction, new: &Transaction) {
        assert_eq!(new.input[0].previous_output, old.input[0].previous_output);
        assert_eq!(new.output.len(), 1);
        assert_eq!(new.output[0].script_pubkey, old.output[0].script_pubkey);
        assert_ne!(new.compute_txid(), old.compute_txid());
        let (new_fee, old_fee) = (self.fee_of(hash, new), self.fee_of(hash, old));
        assert!(
            new_fee >= old_fee + new.vsize() as u64,
            "{new_fee} for {old_fee}"
        );
        assert!(
            u128::from(new_fee) * u128::from(old.weight().to_wu())
                > u128::from(old_fee) * u128::from(new.weight().to_wu())
        );
        assert!(new.output[0].value.to_sat() >= self.dust(new));
    }

    /// The claim mined, the deposit swept once deep enough, nothing lost.
    async fn settles(&self, hash: &[u8; 32], claim: &Transaction) {
        assert_eq!(self.pool.mine(), vec![claim.clone()]);
        self.follow().await;
        assert_eq!(self.state(hash), DepositState::Paid);
        self.mine(1).await;
        self.follow().await;
        assert_eq!(self.state(hash), DepositState::Swept);
        assert_eq!(self.provider.open_deposits().unwrap(), 0);
        let fallback = self.provider.wallet().fallback_address().unwrap();
        assert_eq!(claim.output[0].script_pubkey, fallback.script_pubkey());
    }
}

/// The estimate rising: each claim is replaced by one at the new rate, a
/// rise too small to replace it by one paying the relay's increment more,
/// and a falling estimate leaves the last claim be.
#[tokio::test]
async fn fee_spike_a_deposits_claim_is_replaced_as_the_estimate_rises_and_settles() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.claimed(5).await;
    let left = eco.left(&hash);
    assert!(left > 100, "{left}");
    eco.estimate_kwu(per_vb(2));
    eco.follow().await;
    assert_eq!(eco.state(&hash), DepositState::Paid);
    assert_eq!(eco.pool.asked.lock().unwrap().last(), Some(&target(left)));
    let first = eco.only_claim(&hash);
    assert_eq!(eco.fee_of(&hash, &first), fee_at(&first, per_vb(2)));
    // The same estimate: nothing replaced.
    eco.mine(1).await;
    eco.follow().await;
    assert_eq!(eco.only_claim(&hash), first);

    let mut last = first;
    for rate in [4, 8] {
        eco.mine(1).await;
        eco.estimate_kwu(per_vb(rate));
        eco.follow().await;
        let claim = eco.only_claim(&hash);
        eco.assert_replaces(&hash, &last, &claim);
        assert_eq!(eco.fee_of(&hash, &claim), fee_at(&claim, per_vb(rate)));
        last = claim;
    }

    // Too small a rise to replace it by the rate: by the relay's increment.
    eco.estimate_kwu(per_vb(8) + 10);
    eco.follow().await;
    let bumped = eco.only_claim(&hash);
    eco.assert_replaces(&hash, &last, &bumped);
    let fee = eco.fee_of(&hash, &bumped);
    assert!(fee <= eco.fee_of(&hash, &last) + bumped.vsize() as u64 + 3);
    last = bumped;

    // Falling, missing, failing: the claim out stays.
    for estimate in [
        Ok(Some(FeeRate::from_sat_per_vb_u32(3))),
        Ok(None),
        Err("estimator down".to_owned()),
    ] {
        eco.mine(1).await;
        eco.estimate_is(estimate);
        eco.follow().await;
        assert_eq!(eco.only_claim(&hash), last);
    }
    assert!(eco.alerts().is_empty());
    eco.settles(&hash, &last).await;
    assert!(eco.alerts().is_empty());
}

async fn claim_without_an_estimate(estimate: Result<Option<FeeRate>, String>) {
    let eco = Eco::new(TERMS).await;
    eco.estimate_is(estimate);
    let hash = eco.claimed(5).await;
    eco.follow().await;
    // The operator's floor of 1 sat/vB while the deadline is far.
    let mut last = eco.only_claim(&hash);
    assert_eq!(eco.fee_of(&hash, &last), fee_at(&last, per_vb(1)));
    let cap = eco.pays(&hash) - eco.dust(&last);
    // The rate doubles for each 3 blocks fewer than 12 left.
    for (left, factor) in [(12, 1), (9, 2), (6, 4), (3, 8), (1, 16)] {
        eco.until_left(&hash, left).await;
        eco.follow().await;
        let claim = eco.only_claim(&hash);
        if factor == 1 {
            assert_eq!(claim, last);
            continue;
        }
        eco.assert_replaces(&hash, &last, &claim);
        let expected = fee_at(&claim, per_vb(factor)).min(cap);
        // At the rate, or by the relay's increment where that is more.
        let paid = eco.fee_of(&hash, &claim);
        let most = (expected + 3).min(cap);
        assert!(
            (expected..=most).contains(&paid),
            "{left} blocks left: {paid}"
        );
        // Alerted once, when the payer's refund is near.
        assert_eq!(eco.alerts().len(), usize::from(left <= TERMS.sweep / 2));
        last = claim;
    }
    // Paying all but dust at the end: the most the coin affords.
    assert_eq!(last.output[0].value.to_sat(), eco.dust(&last));
    eco.follow().await;
    assert_eq!(eco.only_claim(&hash), last);
    assert_eq!(eco.alerts().len(), 1);
    assert!(
        eco.alerts()[0].contains("unconfirmed"),
        "{:?}",
        eco.alerts()
    );
    eco.settles(&hash, &last).await;
}

/// Without an estimate the claim rises on the deadline alone, to all of
/// the coin but dust.
#[tokio::test]
async fn fee_spike_a_deposits_claim_without_an_estimate_rises_to_the_deadline() {
    claim_without_an_estimate(Ok(None)).await;
}

#[tokio::test]
async fn fee_spike_a_deposits_claim_with_a_failing_estimator_rises_to_the_deadline() {
    claim_without_an_estimate(Err("estimator down".to_owned())).await;
}

/// An estimate past what the coin can pay claims it for all but dust, and
/// no later one, however high, makes the provider claim again.
#[tokio::test]
async fn fee_spike_an_extreme_estimate_claims_all_of_the_coin_but_dust_once() {
    for estimate in [per_vb(1_000), FeeRate::MAX.to_sat_per_kwu()] {
        let eco = Eco::new(TERMS).await;
        let hash = eco.claimed(5).await;
        eco.estimate_kwu(estimate);
        eco.follow().await;
        let claim = eco.only_claim(&hash);
        assert_eq!(claim.output[0].value.to_sat(), eco.dust(&claim));
        assert_eq!(
            eco.fee_of(&hash, &claim),
            eco.pays(&hash) - eco.dust(&claim)
        );
        eco.estimate_kwu(FeeRate::MAX.to_sat_per_kwu());
        eco.follow().await;
        assert_eq!(eco.only_claim(&hash), claim);
        eco.until_left(&hash, 1).await;
        eco.follow().await;
        assert_eq!(eco.only_claim(&hash), claim);
        eco.settles(&hash, &claim).await;
    }
}

/// A spike after a claim went out at the old estimate, then a fall: the
/// claim stands through the fall, and the deadline raises it past the
/// fallen estimate only once its rate does.
#[tokio::test]
async fn fee_spike_a_fall_after_the_spike_leaves_the_claim_until_the_deadline_outbids_it() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.claimed(5).await;
    eco.estimate_kwu(per_vb(10));
    eco.follow().await;
    let spiked = eco.only_claim(&hash);
    assert_eq!(eco.fee_of(&hash, &spiked), fee_at(&spiked, per_vb(10)));
    for fallen in [5, 1] {
        eco.mine(1).await;
        eco.estimate_kwu(per_vb(fallen));
        eco.follow().await;
        assert_eq!(eco.only_claim(&hash), spiked);
    }
    // 8 times the fallen estimate is below the spiked claim's rate still.
    eco.until_left(&hash, 3).await;
    eco.follow().await;
    assert_eq!(eco.only_claim(&hash), spiked);
    // 16 times it is above.
    eco.until_left(&hash, 1).await;
    eco.follow().await;
    let late = eco.only_claim(&hash);
    eco.assert_replaces(&hash, &spiked, &late);
    eco.settles(&hash, &late).await;
}

/// A claim by the key path and one by the script replace one another as
/// the estimate rises, whichever is out first, and a stale claim signed
/// at a lower rate cannot take the place of the higher one out.
#[tokio::test]
async fn fee_spike_claims_by_the_key_path_and_by_the_script_replace_each_other() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.funded(SPIKED, 5).await;
    eco.estimate_kwu(per_vb(2));
    let stale = eco.cosigned(&hash, |_| {}).await;
    assert!(by_key(&stale));
    assert_eq!(eco.fee_of(&hash, &stale), fee_at(&stale, per_vb(2)));
    eco.hand_back(&hash, &stale).await.unwrap();
    assert_eq!(eco.only_claim(&hash), stale);
    // Spiked: offered again at the new rate, and it takes the place.
    eco.estimate_kwu(per_vb(8));
    let high = eco.cosigned(&hash, |_| {}).await;
    assert!(by_key(&high));
    assert_eq!(eco.fee_of(&hash, &high), fee_at(&high, per_vb(8)));
    eco.hand_back(&hash, &high).await.unwrap();
    eco.assert_replaces(&hash, &stale, &high);
    assert_eq!(eco.only_claim(&hash), high);
    // The stale one handed back late, and no new offer at the same rate.
    let late = eco.hand_back(&hash, &stale).await.unwrap_err();
    assert_eq!(late.code, Code::Declined);
    assert_eq!(eco.only_claim(&hash), high);
    let secret = SecretKey::from_slice(&REFUND).unwrap();
    let htlc = eco
        .provider
        .deposit_record(&hash)
        .unwrap()
        .unwrap()
        .htlc()
        .unwrap();
    let ask = |nonce| licash_api::CosignStart::new(nonce);
    let (_, nonce) = licash_onchain::cosign::start(&htlc, &secret).unwrap();
    let same = eco
        .provider
        .cosign_deposit(&hash, &ask(nonce), &eco.pool)
        .await;
    assert_eq!(same.unwrap_err().code, Code::Declined);
    // Spiked again once its notes are claimed: the provider's own claim
    // by the script, heavier, takes the place of the one by the key path.
    let lock = eco.lock(&hash);
    eco.payee.claim(A, &lock, &[5; 32]).await.unwrap();
    eco.estimate_kwu(per_vb(12));
    eco.follow().await;
    let script = eco.only_claim(&hash);
    assert!(!by_key(&script));
    assert_eq!(eco.fee_of(&hash, &script), fee_at(&script, per_vb(12)));
    eco.assert_replaces(&hash, &high, &script);
    // A fall: no claim by the key path is offered at a lower rate.
    eco.estimate_kwu(per_vb(3));
    let (_, nonce) = licash_onchain::cosign::start(&htlc, &secret).unwrap();
    let fallen = eco
        .provider
        .cosign_deposit(&hash, &ask(nonce), &eco.pool)
        .await;
    assert_eq!(fallen.unwrap_err().code, Code::Declined);
    eco.follow().await;
    assert_eq!(eco.only_claim(&hash), script);
    assert!(eco.alerts().is_empty());
    eco.settles(&hash, &script).await;
}

/// A claim by the script out, a spike makes the provider's offer of one by
/// the key path at the new rate: lighter, and replacing it.
#[tokio::test]
async fn fee_spike_a_claim_by_the_script_is_replaced_by_one_by_the_key_path() {
    let eco = Eco::new(TERMS).await;
    let hash = eco.claimed(5).await;
    eco.estimate_kwu(per_vb(4));
    eco.follow().await;
    let script = eco.only_claim(&hash);
    assert!(!by_key(&script));
    eco.estimate_kwu(per_vb(10));
    let key = eco.cosigned(&hash, |_| {}).await;
    assert!(by_key(&key));
    eco.hand_back(&hash, &key).await.unwrap();
    eco.assert_replaces(&hash, &script, &key);
    assert_eq!(eco.only_claim(&hash), key);
    assert!(key.vsize() < script.vsize());
    // Following does not undo it.
    eco.follow().await;
    assert_eq!(eco.only_claim(&hash), key);
    eco.settles(&hash, &key).await;
}

/// The claim by the key path of the deposit `hash`, as its wallet signs it,
/// offered then handed back, with no other part of the fixture: an offer
/// refused, or a deposit busy, is the provider keeping the claim it has.
async fn cosign_and_hand_back(
    provider: Arc<Provider<Link>>,
    pool: Pool,
    hash: [u8; 32],
) -> Result<(), Problem> {
    let deposit = provider.deposit_record(&hash).unwrap().unwrap();
    let htlc = deposit.htlc().unwrap();
    let (outpoint, _) = deposit.funding.unwrap();
    let secret = SecretKey::from_slice(&REFUND).unwrap();
    let (started, nonce) = licash_onchain::cosign::start(&htlc, &secret).unwrap();
    let ask = licash_api::CosignStart::new(nonce);
    let offer = provider.cosign_deposit(&hash, &ask, &pool).await?;
    let tx: Transaction = bitcoin::consensus::deserialize(&offer.tx.0).unwrap();
    let (nonce, partial) = (offer.part.nonce().unwrap(), offer.part.partial().unwrap());
    let signed = started
        .finish(
            &tx,
            outpoint,
            Amount::from_sat(deposit.pays),
            &nonce,
            &partial,
        )
        .unwrap();
    assert!(by_key(&signed));
    let handed = licash_api::Cosigned {
        tx: Hex(bitcoin::consensus::serialize(&signed)),
    };
    provider.deposit_swept(&hash, &handed, &pool).await
}

/// `work` run to its end on a thread of its own, with its own runtime:
/// really at once with the others.
fn on_thread<F, T>(work: impl FnOnce() -> F + Send + 'static) -> std::thread::JoinHandle<T>
where
    F: std::future::Future<Output = T>,
    T: Send + 'static,
{
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(work())
    })
}

/// Many deposits' coins claimed at once while the estimate spikes, and
/// falls, from well before their timeouts: the provider's rounds run
/// together, as do their wallets' claims by the key path. Each coin is
/// claimed by one claim at a time, its fee never falling, paying the
/// provider, and all are mined in time and swept, none lost.
#[tokio::test]
async fn fee_spike_many_deposits_claimed_concurrently_all_confirm_before_their_timeouts() {
    const DEPOSITS: u8 = 8;
    let eco = Eco::new(DepositTerms {
        max_open: 20,
        ..TERMS
    })
    .await;
    let own = eco.provider.wallet();
    own.receive(&eco.net.pay(A, &own.address(), 20_000))
        .unwrap();
    let mut hashes = Vec::new();
    for seed in 1..=DEPOSITS {
        hashes.push(eco.claimed(seed).await);
    }
    let timeouts: Vec<u32> = hashes
        .iter()
        .map(|h| eco.provider.deposit_record(h).unwrap().unwrap().timeout)
        .collect();
    let first = timeouts.iter().copied().min().unwrap();
    let fallback = own.fallback_address().unwrap().script_pubkey();

    // 30 blocks before the first coin times out.
    eco.mine(first - 30 - eco.height()).await;
    eco.estimate_kwu(per_vb(1));
    let mut fees = vec![0u64; hashes.len()];

    let spikes = [(30, 2), (26, 4), (22, 8), (18, 3), (14, 12), (10, 2)];
    let mut rate = 1;
    // One handed back alone, then racing the provider's rounds.
    cosign_and_hand_back(eco.provider.clone(), eco.pool.clone(), hashes[0])
        .await
        .unwrap();
    for left in (2..30).rev() {
        eco.mine(1).await;
        if let Some((_, spiked)) = spikes.iter().find(|(at, _)| *at == left) {
            rate = *spiked;
            eco.estimate_kwu(per_vb(rate));
        }
        let rounds: Vec<_> = (0..2)
            .map(|_| {
                let (provider, pool) = (eco.provider.clone(), eco.pool.clone());
                on_thread(move || async move { provider.follow_deposits(&pool).await })
            })
            .collect();
        let keys: Vec<_> = hashes
            .iter()
            .step_by(2)
            .map(|hash| {
                let (provider, pool, hash) = (eco.provider.clone(), eco.pool.clone(), *hash);
                on_thread(move || cosign_and_hand_back(provider, pool, hash))
            })
            .collect();
        for round in rounds {
            let pending = round.join().unwrap().unwrap();
            assert!(pending.is_empty(), "{pending:?}");
        }
        for key in keys {
            if let Err(p) = key.join().unwrap() {
                assert!(
                    matches!(p.code, Code::Declined | Code::Unavailable),
                    "{p:?}"
                );
            }
        }

        let waiting = eco.pool.waiting();
        assert_eq!(waiting.len(), hashes.len(), "{left} left: {waiting:?}");
        for (i, hash) in hashes.iter().enumerate() {
            let record = eco.provider.deposit_record(hash).unwrap().unwrap();
            let (outpoint, _) = record.funding.unwrap();
            let claims: Vec<_> = waiting
                .iter()
                .filter(|t| t.input[0].previous_output == outpoint)
                .collect();
            assert_eq!(claims.len(), 1, "{left} left: {claims:?}");
            let claim = claims[0];
            // A claim by the key path handed back while its deposit was
            // busy leaves it for the next round to take as paid on.
            match record.state {
                DepositState::Paid => {}
                DepositState::Locked => assert!(by_key(claim) && i % 2 == 0),
                other => panic!("{left} left: {other:?}"),
            }
            assert_eq!(record.sweep.as_ref(), Some(claim));
            assert_eq!(claim.input.len(), 1);
            assert_eq!(claim.output.len(), 1);
            assert_eq!(claim.output[0].script_pubkey, fallback);
            assert!(claim.output[0].value.to_sat() >= eco.dust(claim));
            let fee = eco.fee_of(hash, claim);
            assert!(fee >= fees[i], "{left} left: {fee} after {}", fees[i]);
            fees[i] = fee;
        }
    }

    // One last round, alone: every claim pays the rate the estimate asks,
    // or all of the coin but dust.
    eco.follow().await;
    let waiting = eco.pool.waiting();
    assert_eq!(waiting.len(), hashes.len());
    for hash in &hashes {
        assert_eq!(eco.state(hash), DepositState::Paid);
        let record = eco.provider.deposit_record(hash).unwrap().unwrap();
        let claim = record.sweep.unwrap();
        assert!(waiting.contains(&claim));
        let cap = eco.pays(hash) - eco.dust(&claim);
        let wanted = fee_at(&claim, per_vb(rate)).min(cap);
        assert!(eco.fee_of(hash, &claim) >= wanted);
    }

    // All mined together, before the first coin times out.
    assert!(eco.height() + 1 < first);
    let mined = eco.pool.mine();
    assert_eq!(mined.len(), hashes.len());
    assert!(timeouts.iter().all(|t| eco.height() < *t));
    eco.follow().await;
    for hash in &hashes {
        assert_eq!(eco.state(hash), DepositState::Paid);
    }
    eco.mine(1).await;
    eco.follow().await;
    for hash in &hashes {
        assert_eq!(eco.state(hash), DepositState::Swept);
    }
    assert_eq!(eco.provider.open_deposits().unwrap(), 0);
    assert!(eco.pool.waiting().is_empty());
    let alerts = eco.alerts();
    assert!(alerts.iter().all(|a| !a.contains("lost")), "{alerts:?}");
}

/// The point of the splits of [`split_quoted_at`].
fn split_point() -> [u8; 33] {
    use licash::crypto::{generator_mul, Point, ScalarBytes};
    let scalar = ScalarBytes([7; 32]).to_scalar().unwrap();
    Point::from_projective(&generator_mul(&scalar)).0
}

/// A split of 1,500 in three, quoted at `vb` sat/vB and funded at depth:
/// its id.
async fn split_quoted_at(eco: &Eco, vb: u32) -> [u8; 32] {
    use licash_api::swaps::{SplitDeposit, SplitPayment};
    eco.net.open_point_locks(A);
    eco.mine(0).await;
    let plan = SplitDeposit {
        hub: eco.request(100, 1).hub,
        refund: Hex(refund_key().to_vec()),
        point: Hex(split_point().to_vec()),
        blocks: 15,
        payments: [400, 500, 600]
            .into_iter()
            .map(|amount| SplitPayment {
                address: eco.payee.address(),
                amount,
            })
            .collect(),
    };
    let id = plan.id().unwrap();
    *eco.pool.estimate.lock().unwrap() = Ok(Some(FeeRate::from_sat_per_vb_u32(vb)));
    let quote = eco
        .provider
        .split_deposit(&plan, None, &eco.pool)
        .await
        .unwrap();
    let funding = eco.pay(&id, quote.amount);
    eco.mine(TERMS.depth - 1).await;
    eco.provider
        .deposit_funded(&id, &funding, &eco.pool)
        .await
        .unwrap();
    id
}

/// Whether the split's sweep is offered to sign at `vb` sat/vB.
async fn split_offered_at(eco: &Eco, id: &[u8; 32], vb: u32) -> bool {
    use licash_api::swaps::PtlcSign;
    *eco.pool.estimate.lock().unwrap() = Ok(Some(FeeRate::from_sat_per_vb_u32(vb)));
    let start = PtlcSign::Start { tx: None };
    match eco.provider.sign_ptlc_deposit(id, &start, &eco.pool).await {
        Ok(_) => true,
        Err(problem) => {
            assert_eq!(problem.code, Code::Declined, "{problem:?}");
            assert!(problem.message.contains("do not cover"), "{problem:?}");
            false
        }
    }
}

#[tokio::test]
async fn a_split_funded_before_a_fee_rise_is_signed_up_to_twice_the_rate_of_its_quote() {
    use licash_api::swaps::{PtlcReply, PtlcSign};
    use licash_onchain::ptlc::{start, Spend};

    let eco = Eco::new(TERMS).await;
    let id = split_quoted_at(&eco, 2).await;
    // At 5 its sweep could yet pay for a child.
    for (vb, offered) in [(1, true), (2, true), (3, true), (4, true), (5, false)] {
        assert_eq!(split_offered_at(&eco, &id, vb).await, offered, "at {vb}");
    }
    *eco.pool.estimate.lock().unwrap() = Ok(Some(FeeRate::from_sat_per_vb_u32(4)));
    let PtlcReply::Offer { session, tx, nonce } = eco
        .provider
        .sign_ptlc_deposit(&id, &PtlcSign::Start { tx: None }, &eco.pool)
        .await
        .unwrap()
    else {
        panic!("no offer")
    };
    let tx: Transaction = bitcoin::consensus::deserialize(&tx.0).unwrap();
    let deposit = eco.provider.deposit_record(&id).unwrap().unwrap();
    assert!(tx.output[0].value < Amount::from_sat(deposit.amount));
    let spend = Spend {
        terms: &deposit.htlc().unwrap(),
        tx: &tx,
        funding: deposit.funding.unwrap().0,
        value: Amount::from_sat(deposit.pays),
        point: split_point(),
    };
    let key = SecretKey::from_slice(&REFUND).unwrap();
    let (client, public) = start(&key);
    let partial = client
        .partial(&spend, &key, nonce.0.as_slice().try_into().unwrap())
        .unwrap();
    let finish = PtlcSign::Finish {
        session,
        nonce: Hex(public.to_vec()),
        partial: Hex(partial.to_vec()),
    };
    eco.provider
        .sign_ptlc_deposit(&id, &finish, &eco.pool)
        .await
        .unwrap();
    assert_eq!(eco.state(&id), DepositState::Locked);
}

#[tokio::test]
async fn a_split_whose_sweep_affords_no_child_is_not_signed_within_twice_its_quote() {
    let eco = Eco::new(TERMS).await;
    let id = split_quoted_at(&eco, 5).await;
    assert!(split_offered_at(&eco, &id, 6).await);
    assert!(!split_offered_at(&eco, &id, 8).await);
}

#[tokio::test]
async fn a_split_whose_fee_covers_the_sweep_is_signed_past_twice_its_quote() {
    let eco = Eco::new(DepositTerms {
        miner: 500,
        ..TERMS
    })
    .await;
    let id = split_quoted_at(&eco, 1).await;
    assert!(split_offered_at(&eco, &id, 4).await);
    assert!(!split_offered_at(&eco, &id, 5).await);
}

#[tokio::test]
async fn a_split_quoted_before_rates_were_recorded_is_signed_only_within_its_fee() {
    let eco = Eco::new(TERMS).await;
    let id = split_quoted_at(&eco, 2).await;
    let db = rusqlite::Connection::open(eco._dir.path().join("wallet.sqlite")).unwrap();
    db.execute_batch("DELETE FROM provider_split_rates")
        .unwrap();
    assert!(split_offered_at(&eco, &id, 1).await);
    assert!(!split_offered_at(&eco, &id, 2).await);
    db.execute_batch(
        "DROP TABLE provider_split_rates;
         DELETE FROM schema_versions WHERE component = 'provider_split_rates';",
    )
    .unwrap();
    assert!(split_offered_at(&eco, &id, 1).await);
    assert!(!split_offered_at(&eco, &id, 2).await);
}
