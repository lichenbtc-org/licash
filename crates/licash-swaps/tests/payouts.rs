//! Payouts on Bitcoin through a provider in process: its coins and its
//! clients' claims on the hub's own chain, which a mempool here holds until
//! the tests mine it.

use licash::amount::Msat;
mod hashed;
#[allow(dead_code)]
#[path = "../../licash-wallet/tests/net/mod.rs"]
mod net;

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use bitcoin::{
    hashes::Hash, transaction, Amount, BlockHash, FeeRate, OutPoint, Transaction, TxIn, TxOut, Txid,
};
use hashed::point_under_a_hash;
use licash::spend::{lock_hash, ChainProfile};
use licash_api::{
    swaps::{self, ChainRequest, Part},
    Code, Fee, Problem, SpendFee,
};
use licash_hub::Timing;
use licash_onchain::deposit::Htlc;
use licash_swaps::{Chain, Config, PayoutLimits, Provider, Stage, NO_SHOW_VSIZE};
use licash_wallet::{Blocks, Error, Payee, Payout, PayoutState, Response, Transport, Wallet};
use net::{Fault, Link, Net, View, TIMING};

const A: &str = "http://a.test";
const B: &str = "http://b.test";
const PROVIDER: &str = "http://swaps.test";
const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};
/// Locks of up to 141 blocks, room for a payout's coin to time out first.
const TIMED: Timing = Timing {
    window: 144,
    ..TIMING
};
const CONFIG: Config = Config {
    fee: Fee {
        base: Msat::sats(1),
        ppm: 0,
    },
    min: Msat::sats(5),
    max: Msat::sats(150),
    margin: 6,
    confirm: 4,
};
const TERMS: swaps::Chain = swaps::Chain {
    fee: Fee {
        base: Msat::sats(1),
        ppm: 10_000,
    },
    miner: 200,
    rate: 1_000,
    min: 500,
    max: 50_000,
    margin: 36,
};
/// What the client holds at A to start with: notes of up to 64 each.
const HELD: u64 = 3_000;
/// What the provider holds on chain to start with.
const STOCK: u64 = 100_000;
/// A regtest address, P2WPKH: BIP173's.
const PAYEE: &str = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080";
const MAX_FEE: u64 = 2_000;
const ONE_SAT: FeeRate = FeeRate::from_sat_per_vb_u32(1);

/// The hub's chain and a mempool: what is broadcast waits there until a
/// test mines it.
#[derive(Clone)]
struct Pool {
    net: Arc<Net>,
    view: View,
    txs: Arc<Mutex<Vec<Transaction>>>,
    /// The fee rate the chain estimates, for any blocks.
    estimate: Arc<Mutex<Option<FeeRate>>>,
    /// Blocks the chain's height is said to be behind its tip by, as a
    /// lagging chain source says.
    lag: Arc<Mutex<u32>>,
    /// Whether it refuses a transaction in place of one it holds, as a node
    /// does whose fee a child of the held one raises beyond.
    pinned: Arc<AtomicBool>,
    /// Whether it fails to say what waits, as a source without the lookup.
    blind: Arc<AtomicBool>,
}

impl Pool {
    fn estimate(&self, rate: Option<FeeRate>) {
        *self.estimate.lock().unwrap() = rate;
    }

    /// Mine what waits, but what `keep` refuses, in one block.
    fn mine_if(&self, keep: impl Fn(&Transaction) -> bool) -> Vec<Transaction> {
        let txs: Vec<Transaction> = std::mem::take(&mut *self.txs.lock().unwrap());
        let (mined, dropped): (Vec<_>, Vec<_>) = txs.into_iter().partition(|tx| keep(tx));
        self.net.confirm(A, mined.clone());
        drop(dropped);
        mined
    }

    fn mine(&self) -> Vec<Transaction> {
        self.mine_if(|_| true)
    }

    fn waiting(&self) -> Vec<Transaction> {
        self.txs.lock().unwrap().clone()
    }
}

impl Blocks for Pool {
    fn height(&self) -> impl std::future::Future<Output = Result<u32, String>> + Send {
        let lag = *self.lag.lock().unwrap();
        let height = Blocks::height(&self.view);
        async move { height.await.map(|h| h.saturating_sub(lag)) }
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
        let mut txs = self.txs.lock().unwrap();
        if !txs.iter().any(|t| t.compute_txid() == tx.compute_txid()) {
            // In place of those spending a coin it spends.
            let spends = |t: &Transaction| {
                t.input.iter().any(|i| {
                    tx.input
                        .iter()
                        .any(|o| o.previous_output == i.previous_output)
                })
            };
            if self.pinned.load(Ordering::Relaxed) && txs.iter().any(spends) {
                return std::future::ready(Err("insufficient fee".to_owned()));
            }
            txs.retain(|t| !spends(t));
            txs.push(tx.clone());
        }
        std::future::ready(Ok(()))
    }

    fn pending_spend(
        &self,
        coin: &OutPoint,
    ) -> impl std::future::Future<Output = Result<Option<Transaction>, String>> + Send {
        if self.blind.load(Ordering::Relaxed) {
            return std::future::ready(Err("no such method".to_owned()));
        }
        let txs = self.txs.lock().unwrap();
        let spends = |t: &&Transaction| t.input.iter().any(|i| i.previous_output == *coin);
        std::future::ready(Ok(txs.iter().find(spends).cloned()))
    }

    fn fee_rate(
        &self,
        _blocks: u16,
    ) -> impl std::future::Future<Output = Result<Option<FeeRate>, String>> + Send {
        std::future::ready(Ok(*self.estimate.lock().unwrap()))
    }
}

/// The provider, as its clients reach it.
struct Desk {
    provider: Mutex<Option<Arc<Provider<Link>>>>,
    pool: Pool,
    /// Whether it serves its clients' claims to cosign: as the service
    /// does, unless a test of the claims by the script turns it off, its
    /// clients claiming by the script as of a provider not cosigning.
    cosign: Mutex<Cosigning>,
    /// The last claim asked to cosign.
    asked: Mutex<Option<swaps::PayoutCosign>>,
    /// Whether it gives up the locks it will not use ([`swaps::RELEASE`]).
    releases: AtomicBool,
    /// Features it leaves out of what it says of itself.
    without: Mutex<Vec<&'static str>>,
    /// Requests to URLs that start so are lost.
    cut: Mutex<Option<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cosigning {
    /// No answer there: as a provider before the feature, or one failing.
    Off,
    On,
    /// Kept, then refused.
    Kept,
    /// Answered to ask again once, as a provider busy with the payout in
    /// its own round, then on.
    Busy,
}

impl Desk {
    fn provider(&self) -> Arc<Provider<Link>> {
        self.provider.lock().unwrap().clone().unwrap()
    }

    async fn serve(&self, path: &str, body: Option<Vec<u8>>) -> Result<Response, String> {
        let provider = self.provider();
        let answer = match (path, body) {
            (swaps::SWAPS_INFO, None) => {
                let mut info = provider.info().unwrap();
                let without = self.without.lock().unwrap().clone();
                info.features.retain(|f| !without.contains(&f.as_str()));
                Ok(serde_json::to_vec(&info).unwrap())
            }
            (swaps::RELEASE, Some(body)) if self.releases.load(Ordering::Relaxed) => {
                let request: swaps::ReleaseRequest = serde_json::from_slice(&body).unwrap();
                (provider.release(&request).await).map(|r| serde_json::to_vec(&r).unwrap())
            }
            (swaps::CHAIN_SWAPS, Some(body)) => {
                let request: ChainRequest = serde_json::from_slice(&body).unwrap();
                provider
                    .take_payout(&request, &self.pool)
                    .await
                    .map(|swap| serde_json::to_vec(&swap).unwrap())
            }
            (path, Some(body))
                if *self.cosign.lock().unwrap() != Cosigning::Off
                    && path.starts_with(swaps::CHAIN_SWAPS)
                    && path.ends_with("/cosign") =>
            {
                let id = path
                    .trim_start_matches(swaps::CHAIN_SWAPS)
                    .trim_start_matches('/')
                    .trim_end_matches("/cosign");
                let id = licash_api::lock_id(id).unwrap();
                let ask: swaps::PayoutCosign = serde_json::from_slice(&body).unwrap();
                *self.asked.lock().unwrap() = Some(ask.clone());
                let how = *self.cosign.lock().unwrap();
                match how {
                    Cosigning::Kept => Err(Problem::new(Code::Unavailable, "not now")),
                    Cosigning::Busy => {
                        *self.cosign.lock().unwrap() = Cosigning::On;
                        Err(Problem::new(
                            Code::Unavailable,
                            "the payout is busy: ask again",
                        ))
                    }
                    _ => provider
                        .cosign_payout(&id, &ask, &self.pool)
                        .await
                        .map(|part| serde_json::to_vec(&part).unwrap()),
                }
            }
            _ => Err(Problem::invalid("no such route")),
        };
        Ok(match answer {
            Ok(body) => Response { status: 200, body },
            Err(problem) => Response {
                status: problem.code.status(),
                body: serde_json::to_vec(&problem).unwrap(),
            },
        })
    }
}

/// A client's way to the hub and the provider.
#[derive(Clone)]
struct Client(Arc<Net>, Arc<Desk>);

impl Transport for Client {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (net, desk, url) = (self.0.clone(), self.1.clone(), url.to_owned());
        async move {
            let cut = desk.cut.lock().unwrap().clone();
            if cut.is_some_and(|cut| url.starts_with(&cut)) {
                return Err("connection refused".into());
            }
            match url.strip_prefix(PROVIDER) {
                Some(path) => desk.serve(path, body).await,
                None => net.serve(&url, body),
            }
        }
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

struct Eco {
    net: Arc<Net>,
    desk: Arc<Desk>,
    dir: tempfile::TempDir,
    client: Wallet<Client>,
    pool: Pool,
}

impl Eco {
    /// Hub A at height 3, a provider holding `stock` on chain and paying
    /// out on `terms`, and a client holding 3,000 at A.
    async fn new(stock: u64, terms: swaps::Chain) -> Self {
        let net = Net::new();
        net.start_timed(A, FEE, TIMED);
        Self::at(net, stock, terms, 0x50).await
    }

    async fn at(net: Arc<Net>, stock: u64, terms: swaps::Chain, seed: u8) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        wallet.watch_silent(None, 0).unwrap();
        if stock > 0 {
            let to = wallet.fallback_address().unwrap().script_pubkey();
            let output = TxOut {
                value: Amount::from_sat(stock),
                script_pubkey: to,
            };
            net.confirm(A, vec![made_up(output)]);
        }
        let provider = Provider::create(wallet, CONFIG).unwrap().pay_out(terms);
        let pool = Pool {
            net: net.clone(),
            view: net.view(A),
            txs: Arc::default(),
            estimate: Arc::new(Mutex::new(Some(ONE_SAT))),
            lag: Arc::default(),
            pinned: Arc::default(),
            blind: Arc::default(),
        };
        let desk = Arc::new(Desk {
            provider: Mutex::new(Some(Arc::new(provider))),
            pool: pool.clone(),
            cosign: Mutex::new(Cosigning::On),
            asked: Mutex::default(),
            releases: AtomicBool::default(),
            without: Mutex::default(),
            cut: Mutex::default(),
        });
        let link = Client(net.clone(), desk.clone());
        let client = Wallet::create(
            &dir.path().join("client.sqlite"),
            &[0xc1; 32],
            ChainProfile::Core30DefaultRegtest,
            link,
        )
        .unwrap();
        client.add_hub(A).await.unwrap();
        client
            .receive(&net.pay(A, &client.address(), HELD))
            .unwrap();
        let eco = Self {
            net,
            desk,
            dir,
            client,
            pool,
        };
        eco.follow().await;
        eco
    }

    fn provider(&self) -> Arc<Provider<Link>> {
        self.desk.provider()
    }

    /// The provider, stopped and opened again.
    fn restart(&self) {
        let provider = self.desk.provider.lock().unwrap().take().unwrap();
        drop(Arc::into_inner(provider).expect("the provider is held once"));
        let wallet = Wallet::open(
            &self.dir.path().join("wallet.sqlite"),
            Link(self.net.clone()),
        )
        .unwrap();
        let provider = Provider::open(wallet, CONFIG).unwrap().pay_out(TERMS);
        *self.desk.provider.lock().unwrap() = Some(Arc::new(provider));
    }

    /// The provider, opened again with its payouts bounded by `limits`.
    fn limit(&self, limits: PayoutLimits) {
        let provider = self.desk.provider.lock().unwrap().take().unwrap();
        drop(Arc::into_inner(provider).expect("the provider is held once"));
        let wallet = Wallet::open(
            &self.dir.path().join("wallet.sqlite"),
            Link(self.net.clone()),
        )
        .unwrap();
        let provider = Provider::open(wallet, CONFIG)
            .unwrap()
            .pay_out(TERMS)
            .limit_payouts(limits);
        *self.desk.provider.lock().unwrap() = Some(Arc::new(provider));
    }

    /// The provider follows its payouts: none pending.
    async fn follow(&self) {
        let pending = self.provider().follow_payouts(&self.pool).await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
        self.provider().step().await.unwrap();
    }

    async fn pay_out(&self, amount: u64) -> Payout {
        let quote = self
            .client
            .payout_quote(PROVIDER, A, PAYEE, amount, Msat::sats(MAX_FEE), ONE_SAT)
            .await
            .unwrap();
        let payout = self.client.payout(&quote).await.unwrap();
        assert!(payout.lock.is_some(), "{payout:?}");
        payout
    }

    /// The client follows `payout`, and broadcasts its claims: where it
    /// stands.
    async fn client_follows(&self, payout: &Payout) -> Payout {
        let followed = self
            .client
            .follow_payout(&payout.hash, &self.pool.view)
            .await;
        for claim in self.client.payout_claims().unwrap() {
            self.pool.broadcast(&claim).await.unwrap();
        }
        match followed {
            Ok(payout) => payout,
            Err(Error::Pending { .. }) => self.client.payouts().unwrap().remove(0),
            Err(e) => panic!("{e}"),
        }
    }

    fn stage(&self) -> Stage {
        self.provider().records(1).unwrap()[0].stage
    }

    fn mine_to(&self, height: u32) {
        let tip = self.pool.view.height();
        assert!(tip <= height, "{tip} past {height}");
        self.net.mine(A, height - tip, None);
    }

    /// What the provider holds at A.
    fn provider_held(&self) -> Msat {
        let balance = self.provider().wallet().balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == A)
            .map_or(Msat::ZERO, |b| b.available)
    }

    /// What the provider's coins on chain pay.
    fn provider_coins(&self) -> u64 {
        let coins = self.provider().wallet().silent_coins().unwrap();
        coins.iter().map(|c| c.value).sum()
    }
}

/// The coin of a payout, as its provider says.
fn timeout(eco: &Eco) -> u32 {
    eco.provider().records(1).unwrap()[0].expiry
}

fn is_claim(tx: &Transaction) -> bool {
    tx.output.len() == 1 && tx.output[0].value == Amount::from_sat(1_000)
}

/// A client of a provider not cosigning claims its coin by the script, by
/// a claim leaf taking a preimage of 32 bytes only: the provider reads the
/// preimage off the claim and is paid its lock.
#[tokio::test]
async fn a_payout_claimed_by_the_script_pays_the_provider_its_lock() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.cosigning(Cosigning::Off);
    let info = eco.provider().info().unwrap().chain.unwrap();
    assert_eq!(info, TERMS);
    let payout = eco.pay_out(1_000).await;
    let value = payout.amount + payout.budget;
    assert_eq!(eco.stage(), Stage::Accepted);
    // The coin waits to be mined: nothing claimed before.
    let coin = eco.pool.waiting();
    assert_eq!(coin.len(), 1);
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Open);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    let claimed = eco.client_follows(&payout).await;
    assert_eq!(claimed.state, PayoutState::Claimed);
    assert_eq!(claimed.funding.unwrap().txid, coin[0].compute_txid());
    let mined = eco.pool.mine();
    assert!(mined.iter().any(is_claim), "{mined:?}");
    // By a claim leaf taking a preimage of 32 bytes only.
    let claim = mined.iter().find(|tx| is_claim(tx)).unwrap();
    let leaf = claim.input[0].witness.taproot_leaf_script().unwrap();
    assert_eq!(leaf.script.as_bytes()[..4], [0x82, 0x01, 0x20, 0x88]);
    eco.follow().await;
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.stage, Stage::Done);
    assert_eq!(record.amount, Msat::sats(value));
    assert_eq!(record.fee, TERMS.pays(value) - Msat::sats(value));
    assert_eq!(eco.provider_held(), record.paid);
    let stats = eco.provider().stats().unwrap();
    assert_eq!((stats.done, stats.earned), (1, record.fee));
    // Its change found once mined: what it held less the coin and its
    // miners.
    let change = eco.provider_coins();
    assert!(
        change < STOCK - value && change > STOCK - value - 500,
        "{change}"
    );
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Done);
    // The same request again answers where it stands.
    let lock = licash::spend::ProposalId::from_bytes(
        hex::decode(payout.lock.as_ref().unwrap())
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let answer = eco.provider().payout(&lock).unwrap().unwrap();
    assert_eq!(answer.state, swaps::State::Done);
    assert!(eco.provider().swap(&lock).unwrap().is_none());
}

#[tokio::test]
async fn a_payouts_coin_is_told_of_before_it_confirms() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    let coin = eco.pool.waiting();
    assert_eq!(coin.len(), 1);
    let txid = coin[0].compute_txid();
    let lock = licash::spend::ProposalId::from_bytes(
        hex::decode(payout.lock.as_ref().unwrap())
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let answer = eco.provider().payout(&lock).unwrap().unwrap();
    assert_eq!(answer.funding, None);
    assert_eq!(answer.txid, Some(txid.to_string()));
    // The client shows it at once, in no block yet.
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Open);
    let progress = eco.client.payout_progress(&payout.hash).unwrap();
    assert_eq!((progress.coin, progress.coin_height), (Some(txid), None));
    eco.pool.mine();
    eco.follow().await;
    let claimed = eco.client_follows(&payout).await;
    assert_eq!(claimed.state, PayoutState::Claimed);
    let progress = eco.client.payout_progress(&payout.hash).unwrap();
    assert_eq!(progress.coin, Some(txid));
    assert_eq!(progress.coin_height, Some(eco.pool.view.height()));
}

#[tokio::test]
async fn a_coin_never_claimed_is_taken_back_once_timed_out() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    let value = payout.amount + payout.budget;
    eco.pool.mine();
    eco.follow().await;
    let held = eco.provider_coins();
    let timeout = timeout(&eco);
    eco.mine_to(timeout - 1);
    eco.follow().await;
    assert!(eco.pool.waiting().is_empty(), "taken back too early");
    eco.mine_to(timeout);
    eco.follow().await;
    let refund = eco.pool.waiting();
    assert_eq!(refund.len(), 1);
    assert_eq!(refund[0].lock_time.to_consensus_u32(), timeout);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
    let back = eco.provider_coins() - held;
    assert!(back < value && back > value - 500, "{back}");
    assert_eq!(eco.provider().stats().unwrap().refunded, 1);
    // The client's lock is the client's again once expired.
    let lock = eco.client.locks().unwrap().remove(0);
    eco.mine_to(lock.expiry + 1);
    eco.client.resume().await.unwrap();
    let left = eco.client.balance().unwrap()[0].available;
    assert_eq!(left, Msat::sats(HELD) - FEE.base - FEE.base);
}

/// A claim by the script, its provider not cosigning, mined past the
/// coin's timeout but inside the claim margin: the provider, which took
/// the coin back meanwhile, reads the preimage off it and is paid.
#[tokio::test]
async fn a_claim_mined_late_still_pays_the_provider_inside_the_claim_margin() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.cosigning(Cosigning::Off);
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(
        eco.client_follows(&payout).await.state,
        PayoutState::Claimed
    );
    // The claim stays out of the blocks past the coin's timeout, its
    // refund out of them all.
    let claim = eco.pool.waiting();
    eco.pool.mine_if(|_| false);
    eco.mine_to(timeout(&eco));
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1, "a refund");
    let lock = eco.client.locks().unwrap().remove(0);
    eco.mine_to(lock.expiry - licash_wallet::CLAIM_MARGIN - 1);
    eco.pool.mine_if(|_| false);
    for tx in &claim {
        eco.pool.broadcast(tx).await.unwrap();
    }
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert!(eco.provider_held() > Msat::sats(1_000));
}

fn rate(vb: u32) -> FeeRate {
    FeeRate::from_sat_per_vb_u32(vb)
}

/// What `tx` pays, all its outputs.
fn pays(tx: &Transaction) -> u64 {
    tx.output.iter().map(|o| o.value.to_sat()).sum()
}

#[tokio::test]
async fn a_payouts_coin_pays_the_chains_estimate_or_else_the_operators_rate() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.pool.estimate(Some(rate(3)));
    eco.pay_out(1_000).await;
    let coin = eco.pool.waiting().remove(0);
    let (fee, vsize) = (STOCK - pays(&coin), coin.vsize() as u64);
    assert!(fee >= 3 * vsize && fee < 4 * vsize, "{fee} for {vsize}");
    // No estimate, on regtest: the operator's.
    let eco = Eco::new(STOCK, TERMS).await;
    eco.pool.estimate(None);
    eco.pay_out(1_000).await;
    let coin = eco.pool.waiting().remove(0);
    let (fee, vsize) = (STOCK - pays(&coin), coin.vsize() as u64);
    assert!(fee >= vsize && fee < 2 * vsize, "{fee} for {vsize}");
}

#[tokio::test]
async fn a_lock_declined_for_a_payout_is_released_but_one_whose_coin_was_funded_is_not() {
    let eco = Eco::new(STOCK, TERMS).await;
    let from = eco.net.hub(A).info().address;
    let to = eco.provider().wallet().address();
    let soon = eco
        .client
        .lock(
            A,
            &to,
            Msat::sats(1_300),
            lock_hash(&[7; 32]),
            Some(eco.pool.view.height() + 36 + 18),
        )
        .await
        .unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&soon.id).unwrap().try_into().unwrap());
    let request = ChainRequest::new(&from, &id, [2; 32], 1_000);
    let declined = eco
        .provider()
        .take_payout(&request, &eco.pool)
        .await
        .unwrap_err();
    assert!(declined.message.contains("too soon"), "{declined:?}");
    let released = eco
        .provider()
        .release(&swaps::ReleaseRequest::new(&from, &id))
        .await
        .unwrap();
    let refunded = eco
        .client
        .refund_released(&soon.id, vec![released.decode().unwrap()])
        .await
        .unwrap();
    assert_eq!(refunded.state, licash_wallet::LockState::Refunded);
    let declined = eco
        .provider()
        .take_payout(&request, &eco.pool)
        .await
        .unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(declined.message.contains("released"), "{declined:?}");
    assert!(eco.provider().records(10).unwrap().is_empty());

    // A payout whose coin was made, under way or failed after, is not.
    let payout = eco.pay_out(1_000).await;
    let id = lock_of(&payout);
    let release = swaps::ReleaseRequest::new(&from, &id);
    let declined = eco.provider().release(&release).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    let db = rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite")).unwrap();
    db.execute("UPDATE provider_swaps SET state = 'failed'", [])
        .unwrap();
    let declined = eco.provider().release(&release).await.unwrap_err();
    assert_eq!(declined.code, Code::Declined);
    assert!(!eco
        .provider()
        .wallet()
        .gave_up(&payout.lock.unwrap())
        .unwrap());
}

#[tokio::test]
async fn a_coin_left_out_of_the_blocks_is_canceled_before_it_times_out() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    let coin = eco.pool.waiting().remove(0);
    let timeout = timeout(&eco);
    // Broadcast as it is until 12 blocks before its timeout.
    eco.mine_to(timeout - 13);
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), std::slice::from_ref(&coin));
    // Then its coins paid back to the provider in its place, paying more.
    eco.mine_to(timeout - 12);
    eco.follow().await;
    let cancel = eco.pool.waiting().remove(0);
    assert_eq!(eco.pool.waiting().len(), 1);
    let spent = |tx: &Transaction| -> Vec<OutPoint> {
        let mut spent: Vec<OutPoint> = tx.input.iter().map(|i| i.previous_output).collect();
        spent.sort();
        spent
    };
    assert_eq!(spent(&cancel), spent(&coin));
    assert_eq!(cancel.output.len(), 1);
    let fee = STOCK - pays(&cancel);
    assert!(fee >= STOCK - pays(&coin) + cancel.vsize() as u64, "{fee}");
    // Not again within the block, nor while its rate stands.
    eco.follow().await;
    eco.mine_to(timeout - 11);
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), std::slice::from_ref(&cancel));
    // Made again as the blocks left run out, at a rising rate: four times
    // the estimate 8 blocks before.
    eco.mine_to(timeout - 8);
    eco.follow().await;
    let higher = eco.pool.waiting().remove(0);
    let higher_fee = STOCK - pays(&higher);
    assert!(higher_fee >= 4 * higher.vsize() as u64, "{higher_fee}");
    assert!(higher_fee > fee, "{higher_fee}");
    assert_eq!(eco.stage(), Stage::Accepted);
    // Mined: the payout failed, the provider's coins back less the fee.
    eco.pool.mine();
    eco.follow().await;
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.stage, Stage::Failed);
    assert!(
        record.reason.as_deref().unwrap_or("").contains("canceled"),
        "{record:?}"
    );
    assert_eq!(eco.provider_coins(), STOCK - higher_fee);
    assert!(eco.pool.waiting().is_empty());
    // The client's lock is the client's again once expired.
    assert!(matches!(
        eco.client_follows(&payout).await.state,
        PayoutState::Failed(_)
    ));
}

#[tokio::test]
async fn fee_spike_while_canceling_an_unconfirmed_payout() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.pay_out(1_000).await;
    let funding = eco.pool.waiting().remove(0);
    eco.mine_to(timeout(&eco) - 12);
    let mut previous = funding;
    for vb in [10, 50, 200] {
        eco.pool.estimate(Some(rate(vb)));
        eco.follow().await;
        let waiting = eco.pool.waiting();
        assert_eq!(waiting.len(), 1);
        let cancel = &waiting[0];
        assert_eq!(
            cancel.input[0].previous_output,
            previous.input[0].previous_output
        );
        let fee = STOCK - pays(cancel);
        assert!(fee >= rate(vb).fee_wu(cancel.weight()).unwrap().to_sat());
        assert!(fee >= STOCK - pays(&previous) + cancel.vsize() as u64);
        previous = cancel.clone();
    }
    eco.restart();
    eco.pool.estimate(None);
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), std::slice::from_ref(&previous));
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    assert_eq!(eco.provider_coins(), pays(&previous));
}

/// A cancel the provider's wallet found in a block a chain source behind it
/// does not reach yet: not counted buried, so the payout waits, and fails
/// once the source catches up.
#[tokio::test]
async fn a_cancel_beyond_a_lagging_chains_tip_is_not_counted_buried() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.pay_out(1_000).await;
    eco.pool.txs.lock().unwrap().clear();
    eco.mine_to(timeout(&eco) - 12);
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1);
    eco.pool.mine();
    let wallet = eco.provider();
    let wallet = wallet.wallet();
    while {
        let scanned = wallet.scan_silent(None, &eco.pool, 100).await.unwrap();
        scanned.next <= scanned.height
    } {}
    *eco.pool.lag.lock().unwrap() = 2;
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Accepted);
    *eco.pool.lag.lock().unwrap() = 0;
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
}

#[tokio::test]
async fn a_coin_mined_after_all_while_canceled_is_followed_as_ever() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    let coin = eco.pool.waiting().remove(0);
    eco.mine_to(timeout(&eco) - 12);
    eco.follow().await;
    assert_ne!(eco.pool.waiting(), std::slice::from_ref(&coin));
    eco.pool.txs.lock().unwrap().clear();
    eco.net.confirm(A, vec![coin]);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    // Its cancel given up, broadcast no more.
    assert!(eco.pool.waiting().is_empty(), "{:?}", eco.pool.waiting());
    // Too late for its client to claim, it is taken back once timed out.
    let state = eco.client_follows(&payout).await.state;
    assert!(matches!(state, PayoutState::Failed(_)), "{state:?}");
    eco.mine_to(timeout(&eco));
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
}

#[tokio::test]
async fn a_refund_left_out_of_the_blocks_is_made_again_at_a_rising_rate() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.pay_out(1_000).await;
    let coin = eco.pool.mine().remove(0);
    eco.follow().await;
    let timeout = timeout(&eco);
    eco.mine_to(timeout);
    eco.follow().await;
    let refund = eco.pool.waiting().remove(0);
    let value = coin.output[refund.input[0].previous_output.vout as usize]
        .value
        .to_sat();
    let fee = value - pays(&refund);
    assert!(fee >= refund.vsize() as u64 && fee < 2 * refund.vsize() as u64);
    // Not again while the rate stands.
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), std::slice::from_ref(&refund));
    // The chain's estimate risen: made again at it.
    eco.pool.estimate(Some(rate(2)));
    eco.follow().await;
    let again = eco.pool.waiting().remove(0);
    assert_eq!(again.lock_time, refund.lock_time);
    let again_fee = value - pays(&again);
    assert!(again_fee >= 2 * again.vsize() as u64, "{again_fee}");
    assert!(again_fee >= fee + again.vsize() as u64, "{again_fee}");
    // Close to the client's lock's expiry, past which the client's claim
    // would pay the provider nothing: all of it but dust, if the rate
    // takes more.
    let lock = eco.client.locks().unwrap().remove(0);
    eco.mine_to(lock.expiry - licash_wallet::CLAIM_MARGIN - 2);
    eco.follow().await;
    let last = eco.pool.waiting().remove(0);
    let dust = last.output[0].script_pubkey.minimal_non_dust().to_sat();
    assert_eq!(pays(&last), dust);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
}

#[tokio::test]
async fn fee_spike_across_outstanding_refunds_survives_a_restart() {
    const COUNT: u32 = 6;
    let eco = Eco::new(STOCK, TERMS).await;
    let mut coins = Vec::new();
    for _ in 0..COUNT {
        eco.client
            .receive(&eco.net.pay(A, &eco.client.address(), HELD))
            .unwrap();
        eco.pay_out(2_000).await;
        let funded = eco.pool.mine();
        assert_eq!(funded.len(), 1);
        coins.push(funded[0].compute_txid());
        eco.follow().await;
    }
    let records = eco.provider().records(COUNT).unwrap();
    eco.mine_to(records.iter().map(|r| r.expiry).max().unwrap());
    eco.follow().await;
    let first = eco.pool.waiting();
    assert_eq!(first.len(), coins.len());
    eco.pool.estimate(Some(rate(500)));
    eco.follow().await;
    let refunds = eco.pool.waiting();
    assert_eq!(refunds.len(), coins.len());
    for coin in &coins {
        let spends = |tx: &&Transaction| tx.input[0].previous_output.txid == *coin;
        let old = first.iter().find(spends).unwrap();
        let new = refunds.iter().find(spends).unwrap();
        assert_eq!(new.input[0].previous_output, old.input[0].previous_output);
        assert_eq!(new.output[0].script_pubkey, old.output[0].script_pubkey);
        assert!(pays(new) < pays(old));
        assert_eq!(
            new.output[0].value,
            new.output[0].script_pubkey.minimal_non_dust()
        );
    }
    eco.restart();
    for estimate in [None, Some(ONE_SAT)] {
        eco.pool.estimate(estimate);
        eco.follow().await;
        assert_eq!(eco.pool.waiting(), refunds);
    }
    let balance = eco.provider_coins();
    eco.pool.mine();
    eco.follow().await;
    let settled = eco.provider().records(COUNT).unwrap();
    assert_eq!(settled.len(), coins.len());
    assert!(settled.iter().all(|r| r.stage == Stage::Refunded));
    assert_eq!(
        eco.provider_coins(),
        balance + refunds.iter().map(pays).sum::<u64>()
    );
    assert!(eco.pool.waiting().is_empty());
}

/// A payout's coin looked through to three blocks past its own, which
/// Bitcoin then replaces with others, its client's claim in the first:
/// the provider takes the claim and is paid. `legacy`: the file holds no
/// hash of the block looked through to, as a provider of a version before
/// left it. Of a provider not cosigning, which learns the preimage only
/// from the claim on Bitcoin.
async fn claimed_in_blocks_replacing_those_looked_through(legacy: bool) {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.cosigning(Cosigning::Off);
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    let coin_at = eco.pool.view.height();
    assert_eq!(
        eco.client_follows(&payout).await.state,
        PayoutState::Claimed
    );
    let claim = eco.pool.waiting();
    eco.pool.mine_if(|_| false);
    eco.mine_to(coin_at + 3);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    if legacy {
        rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite"))
            .unwrap()
            .execute("UPDATE provider_payout_scans SET hash = NULL", [])
            .unwrap();
    }
    eco.net.reorg(A, coin_at);
    for tx in &claim {
        eco.pool.broadcast(tx).await.unwrap();
    }
    assert!(eco.pool.mine().iter().any(is_claim));
    eco.mine_to(coin_at + 4);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert!(eco.provider_held() > Msat::sats(1_000));
}

#[tokio::test]
async fn a_claim_mined_in_blocks_replacing_those_looked_through_pays_the_provider() {
    claimed_in_blocks_replacing_those_looked_through(false).await;
}

#[tokio::test]
async fn a_claim_mined_in_blocks_replacing_those_a_provider_before_looked_through_pays_it() {
    claimed_in_blocks_replacing_those_looked_through(true).await;
}

/// The payout under way made again as a provider before payout coins were
/// sized left it: its coin unsized, the only one paid, its funding recorded
/// if `recorded`, else not, as a provider stopped between paying the coin
/// and recording it left it; then the provider opened again, upgraded. The
/// coin's terms, and its transaction, broadcast.
async fn made_unsized(eco: &Eco, recorded: bool) -> (Htlc, Transaction) {
    use bitcoin::{
        consensus::{deserialize, serialize},
        secp256k1::{Secp256k1, SecretKey, XOnlyPublicKey},
    };
    use rusqlite::params;

    let db = rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite")).unwrap();
    type Row = (Vec<u8>, [u8; 32], u32, [u8; 32], [u8; 32], Vec<u8>, u32);
    let (id, hash, timeout, claim, refund, sized, vout): Row = db
        .query_row(
            "SELECT s.id, s.hash, s.expiry_height, p.claim_key, p.refund_key, f.tx, f.vout
             FROM provider_swaps s JOIN provider_payouts p ON p.id = s.id
             JOIN provider_payout_fundings f ON f.id = s.id",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap();
    let sized: Transaction = deserialize(&sized).unwrap();
    let refund = SecretKey::from_slice(&refund).unwrap();
    let legacy = Htlc {
        hash,
        claim: XOnlyPublicKey::from_slice(&claim).unwrap(),
        refund: refund.x_only_public_key(&Secp256k1::new()).0,
        timeout,
        sized: false,
    };
    let output = &sized.output[vout as usize];
    let script = legacy.script_pubkey();
    assert_eq!(
        output.script_pubkey,
        Htlc {
            sized: true,
            ..legacy
        }
        .script_pubkey()
    );
    // The sized coin never paid: its coins the provider's again.
    eco.pool.txs.lock().unwrap().clear();
    let txid = sized.compute_txid().to_byte_array();
    db.execute(
        "UPDATE silent_coins SET spent_by = NULL WHERE spent_by = ?1",
        [txid],
    )
    .unwrap();
    db.execute("DELETE FROM silent_spends WHERE txid = ?1", [txid])
        .unwrap();
    eco.restart();
    let paid = eco
        .provider()
        .wallet()
        .spend_silent(
            Payee::Script(script.clone()),
            Some(output.value.to_sat()),
            ONE_SAT,
        )
        .unwrap();
    let at = paid.output.iter().position(|o| o.script_pubkey == script);
    db.execute(
        "UPDATE provider_swaps SET address = ?2 WHERE id = ?1",
        params![id, script.as_bytes()],
    )
    .unwrap();
    match recorded {
        true => db.execute(
            "UPDATE provider_payout_fundings SET tx = ?2, vout = ?3 WHERE id = ?1",
            params![id, serialize(&paid), at.unwrap() as u32],
        ),
        false => db.execute("DELETE FROM provider_payout_fundings WHERE id = ?1", [&id]),
    }
    .unwrap();
    drop(db);
    eco.restart();
    eco.pool.broadcast(&paid).await.unwrap();
    (legacy, paid)
}

/// A coin made unsized before the provider was upgraded, claimed by its
/// client after by the script: the provider reads the preimage off the
/// claim, by the unsized claim leaf, and is paid its lock.
#[tokio::test]
async fn a_coin_made_unsized_before_an_upgrade_is_followed_to_its_claim() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.cosigning(Cosigning::Off);
    let payout = eco.pay_out(1_000).await;
    let (legacy, coin) = made_unsized(&eco, true).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    let claimed = eco.client_follows(&payout).await;
    assert_eq!(claimed.state, PayoutState::Claimed);
    assert_eq!(claimed.funding.unwrap().txid, coin.compute_txid());
    let mined = eco.pool.mine();
    let claim = mined.iter().find(|tx| is_claim(tx)).expect("its claim");
    let leaf = claim.input[0].witness.taproot_leaf_script().unwrap();
    assert_eq!(leaf.script, legacy.claim_script().as_script());
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert!(eco.provider_held() > Msat::sats(1_000));
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Done);
}

/// A payout whose recorded coin pays neither its terms nor them unsized, as
/// payouts made before a coin's keys were aggregated: said pending each
/// follow, never failed nor taken back on a guess, and followed again once
/// its coin is as recorded.
#[tokio::test]
async fn a_coin_of_other_terms_than_its_own_is_left_as_it_stands() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    let db = rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite")).unwrap();
    let address: Vec<u8> = db
        .query_row("SELECT address FROM provider_swaps", [], |r| r.get(0))
        .unwrap();
    let other = bitcoin::ScriptBuf::new_p2tr_tweaked(
        bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(
            bitcoin::XOnlyPublicKey::from_slice(&[0x02; 32]).unwrap(),
        ),
    );
    db.execute("UPDATE provider_swaps SET address = ?1", [other.as_bytes()])
        .unwrap();
    eco.mine_to(timeout(&eco));
    for _ in 0..2 {
        let pending = eco.provider().follow_payouts(&eco.pool).await.unwrap();
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert!(pending[0].1.contains("other terms"), "{pending:?}");
        assert_eq!(eco.stage(), Stage::Locked);
        assert!(eco.pool.waiting().is_empty());
        eco.net.mine(A, 1, None);
    }
    db.execute("UPDATE provider_swaps SET address = ?1", [address])
        .unwrap();
    drop(db);
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1, "its refund");
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
}

/// A coin made unsized before the provider was upgraded, its funding not
/// recorded, never claimed: the provider finds it among its own spends and
/// takes it back once timed out, by the unsized coin's refund leaf.
#[tokio::test]
async fn a_coin_made_unsized_before_an_upgrade_is_taken_back_once_timed_out() {
    use bitcoin::{secp256k1::Secp256k1, taproot::ControlBlock, XOnlyPublicKey};

    let eco = Eco::new(STOCK, TERMS).await;
    eco.pay_out(1_000).await;
    let (legacy, coin) = made_unsized(&eco, false).await;
    eco.follow().await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    eco.mine_to(timeout(&eco));
    eco.follow().await;
    let refund = eco.pool.waiting();
    assert_eq!(refund.len(), 1);
    let input = &refund[0].input[0];
    assert_eq!(input.previous_output.txid, coin.compute_txid());
    let leaf = input.witness.taproot_leaf_script().unwrap();
    assert_eq!(leaf.script, legacy.refund_script().as_script());
    let witness: Vec<&[u8]> = input.witness.iter().collect();
    let control = ControlBlock::decode(witness[witness.len() - 1]).unwrap();
    let output = legacy.script_pubkey();
    let key = XOnlyPublicKey::from_slice(&output.as_bytes()[2..]).unwrap();
    let secp = Secp256k1::verification_only();
    assert!(control.verify_taproot_commitment(&secp, key, leaf.script));
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
}

/// The operator's alerts of refunds that left the chain.
fn refunds_undone(eco: &Eco) -> usize {
    let events = eco.provider().events(0, 50).unwrap();
    events
        .iter()
        .filter(|e| matches!(e.notice(), Some(licash_swaps::Notice::Alert { message }) if message.contains("left the chain")))
        .count()
}

/// A payout's coin, never claimed but by `claim` if given, refunded once
/// timed out: its refund, mined at the tip.
async fn refunded(eco: &Eco, claim: bool) -> Vec<Transaction> {
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    let mut held = Vec::new();
    if claim {
        eco.client_follows(&payout).await;
        held = eco.pool.waiting();
        assert!(held.iter().any(is_claim));
        eco.pool.mine_if(|_| false);
    }
    eco.mine_to(timeout(eco));
    eco.follow().await;
    let refund = eco.pool.waiting();
    assert_eq!(refund.len(), 1);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
    if claim {
        held
    } else {
        refund
    }
}

#[tokio::test]
async fn a_refund_replaced_out_of_the_chain_is_made_again() {
    let eco = Eco::new(STOCK, TERMS).await;
    let refund = refunded(&eco, false).await;
    let at = eco.pool.view.height();
    // Mined again in the block replacing its own: refunded still.
    eco.net.reorg(A, at - 1);
    for tx in &refund {
        eco.pool.broadcast(tx).await.unwrap();
    }
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
    assert_eq!(refunds_undone(&eco), 0);
    // Left out of those replacing its own: taken on again, and refunded.
    eco.net.reorg(A, at - 1);
    eco.mine_to(at + 1);
    eco.follow().await;
    assert_eq!(refunds_undone(&eco), 1);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    assert_eq!(eco.pool.waiting().len(), 1);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
    // Buried, never looked at again.
    eco.mine_to(eco.pool.view.height() + 6);
    eco.follow().await;
    eco.net.reorg(A, at);
    eco.mine_to(at + 10);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
    assert_eq!(refunds_undone(&eco), 1);
}

/// A claim by the script, its provider not cosigning, mined in place of
/// the refund a reorganization undid: the provider reads the preimage off
/// it and is paid.
#[tokio::test]
async fn a_claim_mined_in_place_of_a_refund_still_pays_the_provider() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.cosigning(Cosigning::Off);
    let claim = refunded(&eco, true).await;
    let at = eco.pool.view.height();
    eco.net.reorg(A, at - 1);
    for tx in &claim {
        eco.pool.broadcast(tx).await.unwrap();
    }
    assert!(eco.pool.mine().iter().any(is_claim));
    eco.follow().await;
    assert_eq!(refunds_undone(&eco), 1);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert!(eco.provider_held() > Msat::sats(1_000));
}

/// How many alerts say `what`.
fn alerts(eco: &Eco, what: &str) -> usize {
    let events = eco.provider().events(0, 50).unwrap();
    let said = |e: &&licash_swaps::Event| matches!(e.notice(), Some(licash_swaps::Notice::Alert { message }) if message.contains(what));
    events.iter().filter(said).count()
}

/// A payout whose client's claim by the script waits for a block, alone.
async fn claim_waiting(eco: &Eco) -> Vec<Transaction> {
    eco.cosigning(Cosigning::Off);
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    eco.client_follows(&payout).await;
    let claim = eco.pool.waiting();
    assert!(claim.iter().any(is_claim));
    claim
}

/// A claim kept out of the blocks until the client's lock expires, by a
/// child whose fee no refund outbids, has told the preimage already: the
/// provider is paid the lock at once, and takes nothing back.
#[tokio::test]
async fn a_claim_in_no_block_yet_pays_the_provider() {
    let eco = Eco::new(STOCK, TERMS).await;
    let claim = claim_waiting(&eco).await;
    eco.pool.pinned.store(true, Ordering::Relaxed);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert!(eco.provider_held() > Msat::sats(1_000));
    eco.mine_to(timeout(&eco));
    eco.follow().await;
    assert_eq!(eco.pool.waiting(), claim);
}

/// The same found only when the refund is refused, its source not telling
/// what waits before: the operator is told once, and the provider paid as
/// soon as it tells.
#[tokio::test]
async fn a_refund_refused_is_told_and_its_coins_claim_looked_for() {
    let eco = Eco::new(STOCK, TERMS).await;
    claim_waiting(&eco).await;
    eco.pool.pinned.store(true, Ordering::Relaxed);
    eco.pool.blind.store(true, Ordering::Relaxed);
    eco.mine_to(timeout(&eco));
    for _ in 0..2 {
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Locked);
        assert_eq!(alerts(&eco, "is refused: insufficient fee"), 1);
    }
    eco.pool.blind.store(false, Ordering::Relaxed);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
}

/// A claim seen once a refund was out: the provider is paid the lock, and
/// if the refund is mined all the same, the operator is told, once, that it
/// owes the client.
#[tokio::test]
async fn a_refund_mined_once_paid_is_told_to_the_operator() {
    for refund_wins in [true, false] {
        let eco = Eco::new(STOCK, TERMS).await;
        let claim = claim_waiting(&eco).await;
        eco.pool.mine_if(|_| false);
        eco.mine_to(timeout(&eco));
        eco.follow().await;
        let refund = eco.pool.waiting();
        assert_eq!(refund.len(), 1);
        assert_ne!(refund, claim);
        eco.pool.broadcast(&claim[0]).await.unwrap();
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert_eq!(eco.pool.waiting(), claim, "no refund broadcast again");
        eco.restart();
        eco.net.confirm(A, if refund_wins { refund } else { claim });
        eco.follow().await;
        assert_eq!(alerts(&eco, "it owes the client"), 0, "not buried yet");
        eco.mine_to(eco.pool.view.height() + 6);
        for _ in 0..2 {
            eco.follow().await;
            assert_eq!(alerts(&eco, "it owes the client"), usize::from(refund_wins));
        }
    }
}

#[tokio::test]
async fn a_provider_stopped_mid_payout_takes_it_on() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    eco.restart();
    eco.pool.txs.lock().unwrap().clear();
    // Broadcast again until mined.
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1);
    eco.pool.mine();
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    eco.client_follows(&payout).await;
    eco.pool.mine();
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
}

#[tokio::test]
async fn a_payout_is_declined_beyond_the_providers_terms() {
    let eco = Eco::new(STOCK, TERMS).await;
    let declined = |result: Result<swaps::ChainSwap, Problem>, why: &str| match result {
        Err(problem) => {
            assert_eq!(problem.code, Code::Declined, "{problem:?}");
            assert!(problem.message.contains(why), "{problem:?}");
        }
        Ok(swap) => panic!("{swap:?}"),
    };
    let from = eco.net.hub(A).info().address;
    let provider = eco.provider().wallet().address();
    // A lock expiring too soon for a coin to time out 36 blocks earlier,
    // with room to claim.
    let tip = eco.pool.view.height();
    let preimage = [7; 32];
    let soon = eco
        .client
        .lock(
            A,
            &provider,
            Msat::sats(1_300),
            lock_hash(&preimage),
            Some(tip + 36 + 18),
        )
        .await
        .unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&soon.id).unwrap().try_into().unwrap());
    let request = ChainRequest::new(&from, &id, [2; 32], 1_000);
    let request = ChainRequest {
        claim: licash_api::Hex(
            bitcoin::secp256k1::SecretKey::from_slice(&[3; 32])
                .unwrap()
                .x_only_public_key(&bitcoin::secp256k1::Secp256k1::new())
                .0
                .serialize()
                .to_vec(),
        ),
        ..request
    };
    declined(
        eco.provider().take_payout(&request, &eco.pool).await,
        "too soon",
    );
    let more = ChainRequest {
        value: 1_100,
        ..request.clone()
    };
    declined(
        eco.provider().take_payout(&more, &eco.pool).await,
        "the lock pays 1300",
    );
    let big = ChainRequest {
        value: 60_000,
        ..request.clone()
    };
    declined(
        eco.provider().take_payout(&big, &eco.pool).await,
        "coins of 500 to",
    );
    assert!(eco.pool.waiting().is_empty());
    assert!(eco.provider().records(10).unwrap().is_empty());
    // A notes swap of a payout's lock is another swap. The client's note
    // went to the lock above, its change pending: another note pays it.
    let more = eco.net.pay(A, &eco.client.address(), HELD);
    eco.client.receive(&more).unwrap();
    let payout = eco.pay_out(1_000).await;
    let lock = payout.lock.unwrap();
    let id = licash::spend::ProposalId::from_bytes(hex::decode(&lock).unwrap().try_into().unwrap());
    let notes = swaps::Request::new(&from, &id, &from, &provider, Msat::sats(1_000));
    match eco.provider().take(&notes).await {
        Err(problem) => assert!(problem.message.contains("another swap"), "{problem:?}"),
        Ok(swap) => panic!("{swap:?}"),
    }
}

#[tokio::test]
async fn a_payout_is_declined_for_a_point_lock_before_its_coin_is_funded() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.net.open_point_locks(A);
    let from = eco.net.hub(A).info().address;
    let provider = eco.provider().wallet().address();
    let (_, _, point) = point_under_a_hash();
    let lock = eco
        .client
        .lock_point(A, &provider, Msat::sats(1_300), &point, None)
        .await
        .unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap());
    let request = ChainRequest::new(&from, &id, [2; 32], 1_000);
    let request = ChainRequest {
        claim: licash_api::Hex(
            bitcoin::secp256k1::SecretKey::from_slice(&[3; 32])
                .unwrap()
                .x_only_public_key(&bitcoin::secp256k1::Secp256k1::new())
                .0
                .serialize()
                .to_vec(),
        ),
        ..request
    };
    let problem = eco
        .provider()
        .take_payout(&request, &eco.pool)
        .await
        .unwrap_err();
    assert_eq!(problem.code, Code::Declined, "{problem:?}");
    assert!(problem.message.contains("point lock"), "{problem:?}");
    assert!(eco.pool.waiting().is_empty());
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.provider().payout(&id).unwrap().is_none());
    assert_eq!(eco.provider_coins(), STOCK);
}

#[tokio::test]
async fn a_payout_takes_notes_at_a_hub_only_within_the_providers_limit_there() {
    let eco = Eco::new(STOCK, TERMS).await;
    let provider = eco.provider();
    let payout = eco.pay_out(1_000).await;
    let paid = provider.records(1).unwrap()[0].paid;
    assert!(paid > Msat::sats(payout.amount + payout.budget), "{paid}");
    // What its client's lock pays it counts as held at A, before and after
    // it is claimed.
    assert_eq!(provider.exposure(A).unwrap(), paid);
    eco.pool.mine();
    eco.follow().await;
    eco.client_follows(&payout).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.provider_held(), paid);
    assert_eq!(provider.exposure(A).unwrap(), paid);

    // Limited to that much of A's notes: no payout taken from there.
    provider.limit_intake(Some(HashMap::from([(A.to_owned(), paid.sat_floor() + 1)])));
    let more = eco.net.pay(A, &eco.client.address(), HELD);
    eco.client.receive(&more).unwrap();
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 1_000, Msat::sats(MAX_FEE), ONE_SAT)
        .await
        .unwrap();
    let declined = eco.client.payout(&quote).await.unwrap();
    match &declined.state {
        PayoutState::Failed(why) => assert!(
            why.contains("the provider takes no more of hub http://a.test's notes now"),
            "{why}"
        ),
        state => panic!("{state:?}"),
    }
    assert_eq!(provider.records(10).unwrap().len(), 1);
    assert!(eco.pool.waiting().is_empty());
}

/// Bounds as wide as the terms: each test narrows one.
const UNBOUNDED: PayoutLimits = PayoutLimits {
    no_shows: u32::MAX,
    open: u64::MAX,
    max_blocks: u32::MAX,
    fee_share: 0,
};

/// A payout whose client never claims costs the provider its coin's fees
/// and the refund's, at no cost to the client: the provider bounds how
/// many are under way, and declines a hub's once too many of its clients
/// never claimed lately.
#[tokio::test]
async fn payouts_never_claimed_are_bounded_at_once_and_by_their_hub() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.limit(PayoutLimits {
        no_shows: 1,
        open: 1,
        ..UNBOUNDED
    });
    eco.pay_out(1_000).await;
    // One under way: no more paid out, said before a lock is made.
    assert!(eco.provider().info().unwrap().chain.is_none());
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 500, Msat::sats(MAX_FEE), ONE_SAT)
        .await;
    assert!(
        matches!(&quote, Err(Error::Invalid(why)) if why.contains("pays nothing out")),
        "{quote:?}"
    );
    // Never claimed: taken back once timed out.
    eco.pool.mine();
    eco.follow().await;
    eco.mine_to(timeout(&eco));
    eco.follow().await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);
    let lock = eco.client.locks().unwrap().remove(0);
    eco.mine_to(lock.expiry + 1);
    eco.client.resume().await.unwrap();
    // Its hub's clients never claimed once lately: no more from there.
    assert!(eco.provider().info().unwrap().chain.is_some());
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 800, Msat::sats(MAX_FEE), ONE_SAT)
        .await
        .unwrap();
    let declined = eco.client.payout(&quote).await;
    let why = format!("{declined:?}");
    assert!(why.contains("went unclaimed lately"), "{why}");
    assert!(eco.pool.waiting().is_empty());
}

/// A payout's coin is held no longer than the provider bounds, and worth
/// some times what it and its refund pay in fees at least, as the rate
/// it is paid at rises.
#[tokio::test]
async fn a_payout_is_declined_held_too_long_or_worth_too_little_for_its_fees() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.limit(PayoutLimits {
        max_blocks: 30,
        ..UNBOUNDED
    });
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 1_000, Msat::sats(MAX_FEE), ONE_SAT)
        .await
        .unwrap();
    let declined = format!("{:?}", eco.client.payout(&quote).await);
    assert!(declined.contains("more than 30 blocks"), "{declined}");

    let eco = Eco::new(STOCK, TERMS).await;
    eco.limit(PayoutLimits {
        fee_share: 5,
        ..UNBOUNDED
    });
    // At 1 sat/vB: 320 sat of fees, 1,600 at least.
    let least = |eco: &Eco| eco.provider().info().unwrap().chain.unwrap().min;
    assert_eq!(least(&eco), 5 * NO_SHOW_VSIZE);
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 1_000, Msat::sats(MAX_FEE), ONE_SAT)
        .await;
    assert!(
        matches!(&quote, Err(Error::OutsideRange { asked: 1_000, least, .. }) if *least > 1_000),
        "{quote:?}"
    );
    // The rate risen since its quote: declined once its lock is made, and
    // told of to the next.
    eco.pool.estimate(Some(rate(2)));
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 2_000, Msat::sats(MAX_FEE), ONE_SAT)
        .await
        .unwrap();
    let declined = format!("{:?}", eco.client.payout(&quote).await);
    assert!(declined.contains("coins of 3200"), "{declined}");
    assert_eq!(least(&eco), 10 * NO_SHOW_VSIZE);
}

/// A client's lock expiring as soon as a payout allows asks the rate of a
/// coin near its deadline, several times the chain's: that one payout's
/// alone, not the least told to all.
#[tokio::test]
async fn a_short_lock_raises_no_ones_least_but_its_own() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.limit(PayoutLimits {
        fee_share: 5,
        ..UNBOUNDED
    });
    let least = |eco: &Eco| eco.provider().info().unwrap().chain.unwrap().min;
    assert_eq!(least(&eco), 5 * NO_SHOW_VSIZE);
    let from = eco.net.hub(A).info().address;
    let provider = eco.provider().wallet().address();
    // Timed out 36 blocks earlier, with as little room as there may be.
    let tip = eco.pool.view.height();
    let preimage = [7; 32];
    let soon = eco
        .client
        .lock(
            A,
            &provider,
            Msat::sats(2_500),
            lock_hash(&preimage),
            Some(tip + 36 + 1 + 18),
        )
        .await
        .unwrap();
    let id =
        licash::spend::ProposalId::from_bytes(hex::decode(&soon.id).unwrap().try_into().unwrap());
    let request = ChainRequest::new(&from, &id, [2; 32], 2_000);
    let request = ChainRequest {
        claim: licash_api::Hex(
            bitcoin::secp256k1::SecretKey::from_slice(&[3; 32])
                .unwrap()
                .x_only_public_key(&bitcoin::secp256k1::Secp256k1::new())
                .0
                .serialize()
                .to_vec(),
        ),
        ..request
    };
    match eco.provider().take_payout(&request, &eco.pool).await {
        Err(problem) => assert!(problem.message.contains("coins of"), "{problem:?}"),
        Ok(swap) => panic!("{swap:?}"),
    }
    assert_eq!(least(&eco), 5 * NO_SHOW_VSIZE);
}

#[tokio::test]
async fn a_provider_without_coins_on_chain_pays_nothing_out() {
    let eco = Eco::new(0, TERMS).await;
    assert_eq!(eco.provider().info().unwrap().chain.unwrap().max, 0);
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, PAYEE, 1_000, Msat::sats(MAX_FEE), ONE_SAT)
        .await;
    assert!(matches!(quote, Err(Error::Invalid(_))), "{quote:?}");
    // Nor once its coins are all spent.
    let eco = Eco::new(2_500, TERMS).await;
    let max = eco.provider().info().unwrap().chain.unwrap().max;
    assert!(max < 2_500 && max > 2_300, "{max}");
    eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    let left = eco.provider().info().unwrap().chain.unwrap().max;
    assert!(left < 1_000, "{left}");
}

#[tokio::test]
async fn the_operator_is_alerted_once_when_its_coins_pay_out_too_little() {
    let alerts = |eco: &Eco| alerts(eco, "Bitcoin");
    let eco = Eco::new(STOCK, TERMS).await;
    assert!(!eco.provider().check_payouts().unwrap());
    let eco = Eco::new(0, TERMS).await;
    assert!(eco.provider().check_payouts().unwrap());
    assert!(!eco.provider().check_payouts().unwrap());
    assert_eq!(alerts(&eco), 1);
    // Funded, it pays out again; spent down, it is told again.
    let to = eco
        .provider()
        .wallet()
        .fallback_address()
        .unwrap()
        .script_pubkey();
    let coin = TxOut {
        value: Amount::from_sat(2_500),
        script_pubkey: to,
    };
    eco.net.confirm(A, vec![made_up(coin)]);
    eco.follow().await;
    assert!(!eco.provider().check_payouts().unwrap());
    eco.pay_out(1_800).await;
    eco.pool.mine();
    eco.follow().await;
    assert!(eco.provider().check_payouts().unwrap());
    assert_eq!(alerts(&eco), 2);
}

/// A payout to a silent payment address through the provider: asked its
/// share of the payee's scan key blinded, it answers one proven of its
/// refund key, the same each time asked; the client's claim pays the
/// output its payee finds, and the provider claims its lock as any.
#[tokio::test]
async fn a_payout_to_a_silent_payment_address_pays_what_its_payee_finds() {
    use bitcoin::{secp256k1::SecretKey, NetworkKind};
    use licash_onchain::silent::{self, Keys};
    let eco = Eco::new(STOCK, TERMS).await;
    let secret = |b: u8| SecretKey::from_slice(&[b; 32]).unwrap();
    let payee = Keys::new(secret(0x71), secret(0x72), NetworkKind::Test);
    let to = payee.address().to_string();
    let quote = eco
        .client
        .payout_quote(PROVIDER, A, &to, 1_000, Msat::sats(MAX_FEE), ONE_SAT)
        .await
        .unwrap();
    let payout = eco.client.payout(&quote).await.unwrap();
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Open);
    let coin_tx = eco.pool.waiting().remove(0);
    eco.pool.mine();
    eco.follow().await;
    let claimed = eco.client_follows(&payout).await;
    assert_eq!(claimed.state, PayoutState::Claimed);
    let mined = eco.pool.mine();
    let claim = mined
        .iter()
        .find(|tx| is_claim(tx))
        .expect("the claim mined");
    assert_eq!(claim.output.len(), 1);
    assert_eq!(claim.output[0].value.to_sat(), 1_000);
    let coin = claimed.funding.unwrap();
    assert_eq!(coin.txid, coin_tx.compute_txid());
    let funding = coin_tx.output[coin.vout as usize].script_pubkey.clone();
    let tweak = silent::tweak(claim, &[funding.as_script()]).expect("a claim counted");
    assert_eq!(
        payee
            .scanner([])
            .scan(&tweak, &silent::taproot_outputs(claim))
            .len(),
        1
    );
    eco.follow().await;
    assert_eq!(eco.provider().records(1).unwrap()[0].stage, Stage::Done);
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Done);
}

impl Eco {
    /// The provider serves its clients' claims to cosign as `how`.
    fn cosigning(&self, how: Cosigning) {
        *self.desk.cosign.lock().unwrap() = how;
    }

    /// The last claim the client asked the provider to cosign.
    fn asked(&self) -> swaps::PayoutCosign {
        self.desk.asked.lock().unwrap().clone().expect("asked")
    }
}

/// The id of the client's lock paying for `payout`.
fn lock_of(payout: &Payout) -> licash::spend::ProposalId {
    let bytes = hex::decode(payout.lock.as_ref().unwrap()).unwrap();
    licash::spend::ProposalId::from_bytes(bytes.try_into().unwrap())
}

/// A provider that cosigns: told the preimage, it signs its client's
/// claim by the coin's key path, the client broadcasts that in place of
/// its claim by the script (the same txid), and on Bitcoin the claim is a
/// signature alone. The provider is paid once told, before the claim is
/// mined, and claims its client's lock.
#[tokio::test]
async fn a_payout_claimed_by_its_coins_key_path_shows_nothing_of_its_terms() {
    let eco = Eco::new(STOCK, TERMS).await;
    let features = eco.provider().info().unwrap().features;
    assert!(
        features.iter().any(|f| f == swaps::FEATURE_COSIGN),
        "{features:?}"
    );
    let payout = eco.pay_out(1_000).await;
    let value = payout.amount + payout.budget;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    let claimed = eco.client_follows(&payout).await;
    assert_eq!(claimed.state, PayoutState::Claimed);
    // Told, before anything is mined: paid.
    assert_eq!(eco.stage(), Stage::Paid);
    let claim = eco.pool.waiting();
    assert_eq!(claim.len(), 1);
    assert_eq!(Some(claim[0].compute_txid()), claimed.claim);
    let witness: Vec<&[u8]> = claim[0].input[0].witness.iter().collect();
    assert_eq!(witness.len(), 1, "a signature alone");
    assert_eq!(witness[0].len(), 64);
    let hash = hex::decode(&payout.hash).unwrap();
    let shown: Vec<u8> = bitcoin::consensus::serialize(&claim[0]);
    assert!(!shown.windows(32).any(|w| w == hash.as_slice()));
    // Broadcast again as followed: the same.
    assert_eq!(eco.client.payout_claims().unwrap(), claim);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    let mined = eco.pool.mine();
    assert!(mined.iter().any(is_claim), "{mined:?}");
    for _ in 0..3 {
        eco.pool.mine();
    }
    eco.follow().await;
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.stage, Stage::Done);
    assert_eq!(record.amount, Msat::sats(value));
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Done);
}

/// A provider busy with the payout in its own round when first asked,
/// answering to ask again: asked again, it cosigns, the claim by the key
/// path.
#[tokio::test]
async fn a_provider_busy_when_asked_to_cosign_is_asked_again() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.cosigning(Cosigning::Busy);
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(
        eco.client_follows(&payout).await.state,
        PayoutState::Claimed
    );
    assert_eq!(eco.stage(), Stage::Paid);
    let claim = eco.pool.waiting();
    assert_eq!(claim.len(), 1);
    assert_eq!(claim[0].input[0].witness.len(), 1, "by the key path");
}

/// A provider signs a claim by its coin's key path only told the
/// preimage of the payout's hash, of a claim spending the coin alone:
/// refused, nothing is recorded. Told, it is paid, and told again, signs
/// again.
#[tokio::test]
async fn a_provider_cosigns_only_told_the_preimage_a_claim_of_its_coin_alone() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    // The client's claim asked of a provider that refuses for now: claimed
    // by the script, left out of the blocks.
    eco.cosigning(Cosigning::Kept);
    assert_eq!(
        eco.client_follows(&payout).await.state,
        PayoutState::Claimed
    );
    eco.pool.mine_if(|_| false);
    let ask = eco.asked();
    let id = lock_of(&payout);
    let provider = eco.provider();
    let mut wrong = ask.clone();
    wrong.preimage = licash_api::Hex(vec![9; 32]);
    let refused = provider.cosign_payout(&id, &wrong, &eco.pool).await;
    assert!(matches!(refused, Err(p) if p.code == Code::Preimage));
    let tx: Transaction = bitcoin::consensus::deserialize(&ask.tx.0).unwrap();
    let mut more = tx.clone();
    more.input.push(TxIn {
        previous_output: OutPoint::new(Txid::from_byte_array([1; 32]), 0),
        ..Default::default()
    });
    let mut wider = ask.clone();
    wider.tx = licash_api::Hex(bitcoin::consensus::serialize(&more));
    let refused = provider.cosign_payout(&id, &wider, &eco.pool).await;
    assert!(matches!(refused, Err(p) if p.code == Code::Invalid));
    assert_eq!(eco.stage(), Stage::Locked);
    let part = provider.cosign_payout(&id, &ask, &eco.pool).await.unwrap();
    assert_eq!(eco.stage(), Stage::Paid);
    let again = provider.cosign_payout(&id, &ask, &eco.pool).await.unwrap();
    assert_eq!(again, part);
    // Paid: its client's lock claimed, the coin never taken back.
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    let unknown = licash::spend::ProposalId::from_bytes([3; 32]);
    let refused = provider.cosign_payout(&unknown, &ask, &eco.pool).await;
    assert!(matches!(refused, Err(p) if p.code == Code::UnknownLock));
}

/// A provider whose coin timed out takes it back: it signs no claim by the
/// key path then, its preimage told or not, and the payout stays locked.
#[tokio::test]
async fn a_provider_cosigns_no_claim_of_a_coin_timed_out() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    eco.cosigning(Cosigning::Kept);
    assert_eq!(
        eco.client_follows(&payout).await.state,
        PayoutState::Claimed
    );
    eco.pool.mine_if(|_| false);
    eco.mine_to(timeout(&eco));
    let declined = eco
        .provider()
        .cosign_payout(&lock_of(&payout), &eco.asked(), &eco.pool)
        .await;
    assert!(matches!(declined, Err(p) if p.code == Code::Declined));
    assert_eq!(eco.stage(), Stage::Locked);
    eco.follow().await;
    assert_eq!(eco.pool.waiting().len(), 1, "its refund");
    assert!(!eco.pool.waiting().iter().any(is_claim));
}

/// A claim by the key path left out of the blocks near the coin's timeout
/// is made again by the script at a higher fee and a higher fee rate: it
/// takes the lighter claim's place.
#[tokio::test]
async fn a_claim_by_the_key_path_left_out_is_made_again_by_the_script_at_a_higher_rate() {
    let eco = Eco::new(STOCK, TERMS).await;
    let payout = eco.pay_out(1_000).await;
    eco.pool.mine();
    eco.follow().await;
    eco.client_follows(&payout).await;
    let by_key = eco.pool.waiting().remove(0);
    assert_eq!(by_key.input[0].witness.len(), 1);
    eco.pool.mine_if(|_| false);
    let claim_by = timeout(&eco) - licash_wallet::CLAIM_ROOM;
    eco.mine_to(claim_by + 1);
    eco.client_follows(&payout).await;
    let again = eco.client.payout_claims().unwrap().remove(0);
    assert_ne!(again.compute_txid(), by_key.compute_txid());
    assert!(again.input[0].witness.len() > 1, "by the script");
    let fee = |tx: &Transaction| payout.amount + payout.budget - pays(tx);
    assert!(fee(&again) > fee(&by_key));
    assert!(
        fee(&again) * by_key.weight().to_wu() > fee(&by_key) * again.weight().to_wu(),
        "at a higher rate"
    );
    eco.pool.mine();
    for _ in 0..3 {
        eco.pool.mine();
    }
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Done);
}

/// Payouts paid by locks at two hubs.
struct Split {
    request: ChainRequest,
    preimage: [u8; 32],
    secret: bitcoin::secp256k1::SecretKey,
    a: licash_wallet::Lock,
    b: licash_wallet::Lock,
}

impl Eco {
    /// Hub B, timed as A is, known to the provider and to the client, which
    /// holds as much there as at A.
    async fn second_hub(&self) {
        self.net.start_timed(B, FEE, TIMED);
        self.provider().wallet().add_hub(B).await.unwrap();
        self.client.add_hub(B).await.unwrap();
        let note = self.net.pay(B, &self.client.address(), HELD);
        self.client.receive(&note).unwrap();
    }

    fn address(&self, url: &str) -> licash::address::Address {
        self.net.hub(url).info().address
    }

    /// The client's lock of `msat` to the provider at `url`, under `hash`,
    /// expiring `blocks` after the chain's tip.
    async fn part(
        &self,
        url: &str,
        msat: Msat,
        hash: [u8; 32],
        blocks: u32,
    ) -> licash_wallet::Lock {
        let to = self.provider().wallet().address();
        let expiry = self.pool.view.height() + blocks;
        let lock = self.client.lock(url, &to, msat, hash, Some(expiry));
        lock.await.unwrap()
    }

    /// A payout of 1,000, paid 600 at A, expiring `blocks_a` after the tip,
    /// and the rest at B, expiring `blocks_b` after it.
    async fn split(&self, blocks_a: u32, blocks_b: u32) -> Split {
        let preimage = [7; 32];
        let hash = lock_hash(&preimage);
        let due = TERMS.pays(1_000);
        let a = self.part(A, Msat::sats(600), hash, blocks_a).await;
        let b = self.part(B, due - Msat::sats(600), hash, blocks_b).await;
        let secret = bitcoin::secp256k1::SecretKey::from_slice(&[3; 32]).unwrap();
        let claim = secret
            .x_only_public_key(&bitcoin::secp256k1::Secp256k1::new())
            .0;
        let request = ChainRequest::new(&self.address(A), &lock_id(&a), claim.serialize(), 1_000)
            .with_part(Part::new(&self.address(B), &lock_id(&b)));
        Split {
            request,
            preimage,
            secret,
            a,
            b,
        }
    }

    /// What the provider holds at `url`.
    fn held_at(&self, url: &str) -> Msat {
        let balance = self.provider().wallet().balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == url)
            .map_or(Msat::ZERO, |b| b.available)
    }

    /// The states of the parts beside the first lock, by position.
    fn part_states(&self) -> Vec<String> {
        let db = rusqlite::Connection::open(self.dir.path().join("wallet.sqlite")).unwrap();
        let mut stmt = db
            .prepare("SELECT state FROM provider_parts ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The client's claim by the script of `coin`, which `swap` is the
    /// payout of, with the preimage of `split`.
    fn claim_of(&self, split: &Split, swap: &swaps::ChainSwap, coin: &Transaction) -> Transaction {
        use bitcoin::secp256k1::XOnlyPublicKey;
        let htlc = Htlc {
            hash: lock_hash(&split.preimage),
            claim: XOnlyPublicKey::from_slice(&split.request.claim().unwrap()).unwrap(),
            refund: XOnlyPublicKey::from_slice(&swap.refund().unwrap()).unwrap(),
            timeout: swap.timeout,
            sized: true,
        };
        let script = htlc.script_pubkey();
        let at = coin.output.iter().position(|o| o.script_pubkey == script);
        let at = at.expect("the coin pays the htlc");
        let payee = {
            use std::str::FromStr;
            bitcoin::Address::from_str(PAYEE)
                .unwrap()
                .assume_checked()
                .script_pubkey()
        };
        htlc.claim_tx(
            OutPoint::new(coin.compute_txid(), at as u32),
            coin.output[at].value,
            payee,
            ONE_SAT,
            &split.secret,
            &split.preimage,
        )
        .unwrap()
    }
}

fn lock_id(lock: &licash_wallet::Lock) -> licash::spend::ProposalId {
    licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap())
}

#[tokio::test]
async fn a_payout_paid_by_locks_at_two_hubs_is_claimed_at_both_once_its_coin_is() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let features = eco.provider().info().unwrap().features;
    assert!(features.iter().any(|f| f == swaps::FEATURE_PARTS));
    // The second part expires sooner: the coin times out before it.
    let split = eco.split(100, 80).await;
    let tip = eco.pool.view.height();
    let json = serde_json::to_string(&split.request).unwrap();
    assert_eq!(
        serde_json::from_str::<ChainRequest>(&json).unwrap(),
        split.request
    );

    let swap = eco
        .provider()
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    assert_eq!(swap.state, swaps::State::Accepted);
    assert_eq!(swap.timeout, tip + 80 - TERMS.margin);
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.paid, TERMS.pays(1_000));
    assert_eq!(eco.part_states(), ["open"]);
    assert_eq!(eco.provider().exposure(A).unwrap(), Msat::sats(600));
    assert_eq!(
        eco.provider().exposure(B).unwrap(),
        TERMS.pays(1_000) - Msat::sats(600)
    );
    // Asked again, the same payout; with the lock alone, another.
    let again = eco
        .provider()
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    assert_eq!(again.timeout, swap.timeout);
    let bare = ChainRequest {
        parts: Vec::new(),
        ..split.request.clone()
    };
    let declined = eco.provider().take_payout(&bare, &eco.pool).await;
    assert!(declined.unwrap_err().message.contains("another swap"));
    assert_eq!(eco.pool.waiting().len(), 1);

    // Nothing is claimed before the client claims the coin, which shows
    // the preimage both parts are claimed with.
    let coin = eco.pool.waiting().remove(0);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    assert_eq!(eco.held_at(A) + eco.held_at(B), Msat::ZERO);
    let claim = eco.claim_of(&split, &swap, &coin);
    eco.pool.broadcast(&claim).await.unwrap();
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.held_at(A), Msat::sats(600));
    assert_eq!(eco.held_at(B), TERMS.pays(1_000) - Msat::sats(600));
    let answer = eco.provider().payout(&lock_id(&split.a)).unwrap().unwrap();
    assert_eq!(answer.state, swaps::State::Done);
    for lock in [&split.a, &split.b] {
        let lock = eco.client.follow_lock(&lock.id).await.unwrap();
        assert_eq!(lock.state, licash_wallet::LockState::Paid(split.preimage));
    }
    let stats = eco.provider().stats().unwrap();
    assert_eq!(stats.earned, TERMS.pays(1_000) - Msat::sats(1_000));
}

#[tokio::test]
async fn the_provider_declines_a_payout_whose_parts_do_not_pay_it() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let split = eco.split(100, 100).await;
    let hash = lock_hash(&split.preimage);
    let rest = TERMS.pays(1_000) - Msat::sats(600);
    let provider = eco.provider();
    let declined = |problem: Problem, what: &str| {
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains(what), "{problem:?}");
    };
    let with = |part: &licash_wallet::Lock| ChainRequest {
        parts: vec![Part::new(&eco.address(B), &lock_id(part))],
        ..split.request.clone()
    };

    // Parts paying less than the coin and its fees together.
    let short = eco.part(B, rest - Msat::sats(1), hash, 100).await;
    let result = provider.take_payout(&with(&short), &eco.pool).await;
    declined(result.unwrap_err(), "the locks pay");

    // A part under another hash.
    let other = eco.part(B, rest, lock_hash(&[8; 32]), 100).await;
    let result = provider.take_payout(&with(&other), &eco.pool).await;
    declined(result.unwrap_err(), "one hash");

    // A hash lock's part names no tweak.
    let mut request = split.request.clone();
    request.parts[0] = request.parts[0]
        .clone()
        .tweaked(&licash::crypto::ScalarBytes([5; 32]));
    let result = provider.take_payout(&request, &eco.pool).await;
    declined(result.unwrap_err(), "no tweak");

    // One lock twice, one hub twice, the first's hub again.
    let mut request = split.request.clone();
    request.parts[0].lock = request.lock.clone();
    let result = provider.take_payout(&request, &eco.pool).await;
    declined(result.unwrap_err(), "once");
    let mut request = split.request.clone();
    request.parts[0].from = eco.address(A);
    let result = provider.take_payout(&request, &eco.pool).await;
    declined(result.unwrap_err(), "hub of its own");

    // Too many parts.
    let mut request = split.request.clone();
    request.parts = vec![request.parts[0].clone(); swaps::MAX_PARTS];
    let problem = provider.take_payout(&request, &eco.pool).await.unwrap_err();
    assert_eq!(problem.code, Code::Invalid);

    // A part expiring too soon for the coin to time out before it.
    let soon = eco.part(B, rest, hash, 36 + 18).await;
    let result = provider.take_payout(&with(&soon), &eco.pool).await;
    declined(result.unwrap_err(), "too soon");

    assert!(provider.records(10).unwrap().is_empty());
    assert!(eco.pool.waiting().is_empty());
    // And the right parts are taken.
    let swap = provider.take_payout(&split.request, &eco.pool).await;
    assert_eq!(swap.unwrap().state, swaps::State::Accepted);
}

#[tokio::test]
async fn a_lock_in_another_swap_is_no_part_of_a_payout() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let split = eco.split(100, 100).await;
    let provider = eco.provider();
    provider
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    // Its change, once mined, pays the others.
    eco.pool.mine();
    eco.follow().await;
    let hash = lock_hash(&[9; 32]);
    let rest = TERMS.pays(1_000) - Msat::sats(600);
    let claim = split.request.claim().unwrap();

    // The part as the first lock of a payout, or as a part of another;
    // the first lock as a part of another.
    let request = ChainRequest::new(&eco.address(B), &lock_id(&split.b), claim, 1_000);
    let problem = provider.take_payout(&request, &eco.pool).await.unwrap_err();
    assert_eq!(problem.code, Code::Declined);
    assert!(
        problem.message.contains("part of another swap"),
        "{problem:?}"
    );
    let fresh = eco.part(A, Msat::sats(600), hash, 100).await;
    let request = ChainRequest::new(&eco.address(A), &lock_id(&fresh), claim, 1_000)
        .with_part(Part::new(&eco.address(B), &lock_id(&split.b)));
    let problem = provider.take_payout(&request, &eco.pool).await.unwrap_err();
    assert!(problem.message.contains("in another swap"), "{problem:?}");
    let other = eco.part(B, rest, hash, 100).await;
    let request = ChainRequest::new(&eco.address(B), &lock_id(&other), claim, 1_000)
        .with_part(Part::new(&eco.address(A), &lock_id(&split.a)));
    let problem = provider.take_payout(&request, &eco.pool).await.unwrap_err();
    assert!(problem.message.contains("in another swap"), "{problem:?}");
    assert_eq!(provider.records(10).unwrap().len(), 1);
    assert!(eco.pool.waiting().is_empty());
}

#[tokio::test]
async fn a_payout_stopped_before_its_coin_was_paid_has_every_part_released_but_a_funded_one_has_none(
) {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let split = eco.split(100, 100).await;
    let swap = eco
        .provider()
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    assert_eq!(swap.state, swaps::State::Accepted);
    // Funded: no part is given up.
    for (url, lock) in [(A, &split.a), (B, &split.b)] {
        let release = swaps::ReleaseRequest::new(&eco.address(url), &lock_id(lock));
        let declined = eco.provider().release(&release).await.unwrap_err();
        assert_eq!(declined.code, Code::Declined);
        assert!(!eco.provider().wallet().gave_up(&lock.id).unwrap());
    }

    // As if stopped before the wallet paid the coin: the coin's record and
    // the wallet's spend are gone.
    let coin = eco.pool.waiting().remove(0);
    let txid = coin.compute_txid().to_byte_array();
    {
        let db = rusqlite::Connection::open(eco.dir.path().join("wallet.sqlite")).unwrap();
        db.execute("DELETE FROM provider_payout_fundings", [])
            .unwrap();
        db.execute(
            "UPDATE silent_coins SET spent_by = NULL WHERE spent_by = ?1",
            [txid],
        )
        .unwrap();
        db.execute("DELETE FROM silent_spends WHERE txid = ?1", [txid])
            .unwrap();
    }
    eco.pool.txs.lock().unwrap().clear();
    eco.restart();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Failed);
    for (url, lock) in [(A, &split.a), (B, &split.b)] {
        let release = swaps::ReleaseRequest::new(&eco.address(url), &lock_id(lock));
        let released = eco.provider().release(&release).await.unwrap();
        let refunded = eco
            .client
            .refund_released(&lock.id, vec![released.decode().unwrap()])
            .await
            .unwrap();
        assert_eq!(refunded.state, licash_wallet::LockState::Refunded);
    }
    assert_eq!(eco.held_at(A) + eco.held_at(B), Msat::ZERO);
    // A released part is taken by no payout afterward.
    let again = eco.provider().take_payout(&split.request, &eco.pool).await;
    assert_eq!(again.unwrap().state, swaps::State::Failed);
    assert!(eco.pool.waiting().is_empty());
}

#[tokio::test]
async fn a_provider_restarted_after_claiming_one_part_of_a_payout_claims_the_other() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    // The first part expires before the second, so is claimed first.
    let split = eco.split(90, 100).await;
    let swap = eco
        .provider()
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    let coin = eco.pool.waiting().remove(0);
    eco.pool.mine();
    eco.follow().await;
    let claim = eco.claim_of(&split, &swap, &coin);
    eco.pool.broadcast(&claim).await.unwrap();
    eco.pool.mine();

    // Its claim of the first is lost on the way: the other is claimed, and
    // the payout is not done.
    eco.net.fail(licash_api::SETTLE, Fault::Lost);
    let pending = eco.provider().follow_payouts(&eco.pool).await.unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(eco.stage(), Stage::Paid);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.held_at(A), Msat::ZERO);
    assert_eq!(eco.held_at(B), TERMS.pays(1_000) - Msat::sats(600));

    eco.restart();
    assert_eq!(eco.stage(), Stage::Paid);
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.held_at(A), Msat::sats(600));
    assert_eq!(eco.part_states(), ["claimed"]);
}

impl Eco {
    /// The client's locks paying the provider, by the URL of their hubs.
    fn paying_locks(&self) -> Vec<licash_wallet::Lock> {
        let to = self.provider().wallet().address();
        let mut locks: Vec<_> = (self.client.locks().unwrap().into_iter())
            .filter(|l| l.payee == to)
            .collect();
        locks.sort_by(|a, b| a.hub.cmp(&b.hub));
        locks
    }

    fn recorded_parts(&self) -> i64 {
        let db = rusqlite::Connection::open(self.dir.path().join("client.sqlite")).unwrap();
        db.query_row("SELECT COUNT(*) FROM lock_parts", [], |r| r.get(0))
            .unwrap()
    }

    /// A quote of a payout of 4,000, more than the client holds at A or at
    /// B, from any hub.
    async fn quote_any(&self, amount: u64) -> Result<licash_wallet::PayoutQuote, Error> {
        let fee = Msat::sats(MAX_FEE);
        (self.client)
            .payout_quote_from_any(PROVIDER, PAYEE, amount, fee, ONE_SAT)
            .await
    }
}

#[tokio::test]
async fn a_payout_no_single_hub_covers_is_paid_from_two_hubs_and_claimed_at_both() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let quote = eco.quote_any(4_000).await.unwrap();
    assert_eq!(quote.parts.len(), 1);
    assert_eq!((quote.from.as_str(), quote.parts[0].from.as_str()), (A, B));
    let paid = quote.parts[0].amount;
    let payout = eco.client.payout(&quote).await.unwrap();
    assert!(payout.lock.is_some(), "{payout:?}");
    assert_eq!(payout.state, PayoutState::Open);

    let locks = eco.paying_locks();
    assert_eq!(
        locks.iter().map(|l| l.hub.as_str()).collect::<Vec<_>>(),
        [A, B]
    );
    let total = locks.iter().fold(Msat::ZERO, |sum, l| sum + l.amount);
    assert_eq!(total, TERMS.pays(payout.amount + payout.budget));
    assert_eq!(locks[1].amount, paid);
    assert_eq!(eco.recorded_parts(), 1);
    assert_eq!(eco.stage(), Stage::Accepted);
    assert_eq!(eco.part_states(), ["open"]);
    assert_eq!(eco.pool.waiting().len(), 1);

    // The claim of the coin shows the preimage both locks are claimed with.
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(
        eco.client_follows(&payout).await.state,
        PayoutState::Claimed
    );
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.held_at(A) + eco.held_at(B), total);
    eco.client.follow_payouts(&eco.pool.view).await.unwrap();
    for lock in eco.paying_locks() {
        assert!(
            matches!(lock.state, licash_wallet::LockState::Paid(_)),
            "{lock:?}"
        );
    }
    assert_eq!(eco.client_follows(&payout).await.state, PayoutState::Done);
}

#[tokio::test]
async fn a_payout_one_hub_covers_is_one_lock_and_a_provider_naming_no_parts_is_short() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let quote = eco.quote_any(1_000).await.unwrap();
    assert!(quote.parts.is_empty());
    eco.client.payout(&quote).await.unwrap();
    assert_eq!(eco.paying_locks().len(), 1);
    assert_eq!(eco.recorded_parts(), 0);
    assert!(eco.part_states().is_empty());

    // The provider's change is a coin it pays out of again once mined.
    eco.pool.mine();
    eco.follow().await;
    eco.desk.without.lock().unwrap().push(swaps::FEATURE_PARTS);
    let quote = eco.quote_any(4_000).await.unwrap();
    assert!(quote.parts.is_empty());
    let e = eco.client.payout(&quote).await.unwrap_err();
    assert!(matches!(e, Error::Insufficient { .. }), "{e}");
    assert_eq!(eco.paying_locks().len(), 1);
}

#[tokio::test]
async fn a_split_payout_the_provider_declines_has_both_locks_refunded_at_once() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    eco.desk.releases.store(true, Ordering::Relaxed);
    let quote = eco.quote_any(4_000).await.unwrap();
    // It takes no more of B's notes by the time it is asked.
    eco.provider()
        .limit_intake(Some(HashMap::from([(B.to_owned(), 1)])));
    let payout = eco.client.payout(&quote).await.unwrap();
    match &payout.state {
        PayoutState::Failed(why) => assert!(why.contains("the provider declined"), "{why}"),
        state => panic!("{state:?}"),
    }
    let locks = eco.paying_locks();
    assert_eq!(locks.len(), 2);
    for lock in locks {
        assert_eq!(lock.state, licash_wallet::LockState::Refunded, "{lock:?}");
    }
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.pool.waiting().is_empty());
}

#[tokio::test]
async fn a_split_payout_with_one_lock_made_resumes_and_is_asked_once_both_are() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let quote = eco.quote_any(4_000).await.unwrap();
    *eco.desk.cut.lock().unwrap() = Some(format!("{B}{}", licash_api::LOCK));
    let payout = eco.client.payout(&quote).await.unwrap();
    assert_eq!(payout.state, PayoutState::Open);
    let states: Vec<_> = eco.paying_locks().into_iter().map(|l| l.state).collect();
    assert_eq!(
        states,
        [
            licash_wallet::LockState::Locked,
            licash_wallet::LockState::Requested
        ]
    );
    assert!(eco.provider().records(10).unwrap().is_empty());

    *eco.desk.cut.lock().unwrap() = None;
    let link = Client(eco.net.clone(), eco.desk.clone());
    let reopened = Wallet::open(&eco.dir.path().join("client.sqlite"), link).unwrap();
    reopened.resume().await.unwrap();
    // Asked now, the provider takes the payout and funds its coin.
    let followed = reopened.follow_payout(&payout.hash, &eco.pool.view).await;
    assert!(
        matches!(followed, Err(Error::Pending { .. })),
        "{followed:?}"
    );
    assert_eq!(reopened.payouts().unwrap()[0].state, PayoutState::Open);
    assert_eq!(eco.stage(), Stage::Accepted);
    assert_eq!(eco.part_states(), ["open"]);
    assert_eq!(eco.pool.waiting().len(), 1);
}

#[tokio::test]
async fn a_split_payout_whose_second_lock_its_hub_refuses_has_the_first_released() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    eco.desk.releases.store(true, Ordering::Relaxed);
    let quote = eco.quote_any(4_000).await.unwrap();
    eco.net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let payout = eco.client.payout(&quote).await.unwrap();
    match &payout.state {
        PayoutState::Failed(why) => assert!(why.contains("a part's"), "{why}"),
        state => panic!("{state:?}"),
    }
    let states: Vec<_> = eco
        .paying_locks()
        .into_iter()
        .map(|l| (l.hub, l.state))
        .collect();
    assert!(
        matches!(
            states.as_slice(),
            [
                (_, licash_wallet::LockState::Refunded),
                (_, licash_wallet::LockState::Voided(_))
            ]
        ),
        "{states:?}"
    );
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.pool.waiting().is_empty());
}

/// A payout paid from two hubs that its client never claims counts against
/// each of them: a payout from the second hub alone is declined after it.
#[tokio::test]
async fn a_split_payout_never_claimed_counts_against_every_hub_that_paid_it() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    eco.limit(PayoutLimits {
        no_shows: 1,
        ..UNBOUNDED
    });
    let split = eco.split(100, 100).await;
    let swap = eco
        .provider()
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    eco.pool.mine();
    eco.follow().await;
    eco.mine_to(swap.timeout);
    eco.follow().await;
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Refunded);

    let lock = eco
        .part(B, TERMS.pays(1_000), lock_hash(&[8; 32]), 70)
        .await;
    let request = ChainRequest::new(
        &eco.address(B),
        &lock_id(&lock),
        split.request.claim.0.clone().try_into().unwrap(),
        1_000,
    );
    let declined = eco.provider().take_payout(&request, &eco.pool).await;
    let why = declined.unwrap_err().message;
    assert!(
        why.contains(&format!("hub {B} went unclaimed lately")),
        "{why}"
    );
}

/// Blocks the client's locks last from the chain's tip when made.
const PRELOCK: u32 = 100;

/// `blocks` pass, the last one mined, with locks made to a provider that is
/// not asked: it sees nothing, owes nothing, and holds nothing.
async fn silent_for(eco: &Eco, blocks: u32) {
    let height = eco.pool.view.height();
    eco.mine_to(height + blocks - 1);
    eco.pool.mine();
    eco.follow().await;
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.pool.waiting().is_empty());
    assert_eq!(eco.held_at(A) + eco.held_at(B), Msat::ZERO);
    assert_eq!(eco.provider_coins(), STOCK);
}

/// A client locks funds to a provider at two hubs, many notes each, and the
/// provider is not asked for a few blocks: it does nothing, then the
/// unchanged payout request with the locks' ids is taken, its coin timing
/// out the margin before the first expiry as made, and claimed as ever.
#[tokio::test]
async fn locks_made_ahead_to_a_provider_unasked_are_paid_out_when_asked_later() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let made = eco.pool.view.height();
    let split = eco.split(PRELOCK, PRELOCK).await;
    assert!(split.a.amount > Msat::sats(64) && split.b.amount > Msat::sats(64));
    assert_eq!(eco.provider().wallet().address(), split.a.payee);

    silent_for(&eco, 6).await;
    assert_eq!(eco.part_states(), Vec::<String>::new());

    let swap = eco
        .provider()
        .take_payout(&split.request, &eco.pool)
        .await
        .unwrap();
    assert_eq!(swap.state, swaps::State::Accepted);
    assert_eq!(swap.timeout, made + PRELOCK - TERMS.margin);
    assert_eq!(eco.part_states(), ["open"]);
    let record = eco.provider().records(1).unwrap().remove(0);
    assert_eq!(record.paid, TERMS.pays(1_000));
    let coin = eco.pool.waiting().remove(0);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
    assert_eq!(eco.held_at(A) + eco.held_at(B), Msat::ZERO);

    let claim = eco.claim_of(&split, &swap, &coin);
    eco.pool.broadcast(&claim).await.unwrap();
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Done);
    assert_eq!(eco.part_states(), ["claimed"]);
    assert_eq!(eco.held_at(A), Msat::sats(600));
    assert_eq!(eco.held_at(B), TERMS.pays(1_000) - Msat::sats(600));
    for lock in [&split.a, &split.b] {
        let lock = eco.client.follow_lock(&lock.id).await.unwrap();
        assert_eq!(lock.state, licash_wallet::LockState::Paid(split.preimage));
    }
}

#[tokio::test]
async fn an_ingress_lock_made_ahead_can_be_requested_by_the_bitcoin_client() {
    let eco = Eco::new(STOCK, TERMS).await;
    let made = eco.pool.view.height();
    let due = TERMS.pays(1_000);
    let ingress = Wallet::create(
        &eco.dir.path().join("ingress.sqlite"),
        &[0x31; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(eco.net.clone()),
    )
    .unwrap();
    ingress.add_hub(A).await.unwrap();
    ingress
        .receive(&eco.net.pay(A, &ingress.address(), HELD))
        .unwrap();
    let lock = ingress
        .lock(
            A,
            &eco.provider().wallet().address(),
            due,
            lock_hash(&[7; 32]),
            Some(made + PRELOCK),
        )
        .await
        .unwrap();
    let id = lock_id(&lock);
    drop(ingress);

    silent_for(&eco, 6).await;

    let key = bitcoin::secp256k1::SecretKey::from_slice(&[3; 32]).unwrap();
    let claim = key
        .x_only_public_key(&bitcoin::secp256k1::Secp256k1::new())
        .0;
    let request = ChainRequest::new(&eco.address(A), &id, claim.serialize(), 1_000);
    let swap = eco
        .provider()
        .take_payout(&request, &eco.pool)
        .await
        .unwrap();
    assert_eq!(swap.state, swaps::State::Accepted);
    assert_eq!(swap.timeout, made + PRELOCK - TERMS.margin);
    assert_eq!(eco.pool.waiting().len(), 1);
    eco.pool.mine();
    eco.follow().await;
    assert_eq!(eco.stage(), Stage::Locked);
}

/// Asked too late, with too little of the locks' time left for the coin to
/// time out before it, the provider declines and spends nothing.
#[tokio::test]
async fn locks_made_ahead_are_declined_once_too_close_to_their_expiry() {
    let eco = Eco::new(STOCK, TERMS).await;
    eco.second_hub().await;
    let made = eco.pool.view.height();
    let split = eco.split(PRELOCK, PRELOCK).await;

    silent_for(&eco, PRELOCK - 50).await;
    assert_eq!(eco.pool.view.height(), made + PRELOCK - 50);
    let declined = eco.provider().take_payout(&split.request, &eco.pool).await;
    let problem = declined.unwrap_err();
    assert_eq!(problem.code, Code::Declined, "{problem:?}");
    assert!(problem.message.contains("too soon"), "{problem:?}");
    assert!(eco.provider().records(10).unwrap().is_empty());
    assert!(eco.pool.waiting().is_empty());
    assert_eq!(eco.part_states(), Vec::<String>::new());
    let lock = eco.client.follow_lock(&split.a.id).await.unwrap();
    assert_eq!(lock.state, licash_wallet::LockState::Locked);
}

/// Payouts of point locks, by the coin's key path: the client signs with
/// the provider (MuSig2, adaptor signature of the lock's point) and claims
/// on Bitcoin, which gives the provider the scalar that claims the lock.
mod ptlc_payouts {
    mod confidential;
    mod sweeps;

    use super::*;
    use bitcoin::{
        consensus::serialize,
        secp256k1::{Secp256k1, SecretKey, XOnlyPublicKey},
        ScriptBuf,
    };
    use licash::crypto::{generator_mul, Point, ScalarBytes};
    use licash_api::{
        swaps::{PtlcReply, PtlcSign},
        Hex,
    };
    use licash_onchain::ptlc::{start, Spend};
    use licash_wallet::Protection;

    const SCALAR: [u8; 32] = [7; 32];

    struct Funded {
        id: licash::spend::ProposalId,
        point: [u8; 33],
        key: SecretKey,
        terms: Htlc,
        funding: OutPoint,
        value: Amount,
        tx: Transaction,
    }

    impl Funded {
        fn spend<'a>(&'a self, tx: &'a Transaction) -> Spend<'a> {
            Spend {
                terms: &self.terms,
                tx,
                funding: self.funding,
                value: self.value,
                point: self.point,
            }
        }
    }

    fn point() -> Point {
        let scalar = ScalarBytes(SCALAR).to_scalar().unwrap();
        Point::from_projective(&generator_mul(&scalar))
    }

    fn request(eco: &Eco, id: &licash::spend::ProposalId, key: &SecretKey) -> ChainRequest {
        let from = eco.net.hub(A).info().address;
        let claim = key.x_only_public_key(&Secp256k1::new()).0.serialize();
        ChainRequest::new(&from, id, claim, 1_000)
    }

    /// The provider claims the client's point lock at A where its
    /// contracts would.
    fn protect(eco: &Eco) {
        let provider = eco.provider();
        let wallet = provider.wallet();
        wallet.guard_point_locks(Arc::new(|_| Ok(Protection::Claimable)));
        let view = eco.net.view(A);
        wallet.saw_tip(view.height());
        wallet.see_checkpoints(Arc::new(move |height| {
            let checkpoint = view.checkpoint(height);
            Box::pin(async move { Ok(checkpoint) })
        }));
    }

    async fn lock(eco: &Eco) -> licash::spend::ProposalId {
        let to = eco.provider().wallet().address();
        let expiry = eco.pool.view.height() + 100;
        let lock = eco
            .client
            .lock_point(A, &to, Msat::sats(1_300), &point(), Some(expiry))
            .await
            .unwrap();
        licash::spend::ProposalId::from_bytes(hex::decode(&lock.id).unwrap().try_into().unwrap())
    }

    /// A point lock paid to the provider, its payout requested with a claim
    /// key of the client's, the coin mined, and the client's unsigned claim.
    async fn funded(eco: &Eco) -> Funded {
        eco.net.open_point_locks(A);
        protect(eco);
        let id = lock(eco).await;
        let key = SecretKey::from_slice(&[3; 32]).unwrap();
        let swap = eco
            .provider()
            .take_ptlc_payout(&request(eco, &id, &key), &eco.pool)
            .await
            .unwrap();
        assert_eq!(swap.funding, None);
        assert_eq!(eco.pool.waiting().len(), 1);
        eco.pool.mine();
        eco.follow().await;
        funded_after(eco, id, key).await
    }

    fn ask(tx: &Transaction) -> PtlcSign {
        PtlcSign::Start {
            tx: Some(Hex(serialize(tx))),
        }
    }

    /// The client's whole signing: the provider's offer, the client's part,
    /// the provider's signature. The adaptor signature the client holds.
    async fn sign(eco: &Eco, coin: &Funded, tx: &Transaction) -> [u8; 65] {
        sign_with(eco, coin, tx, None).await
    }

    async fn sign_with(
        eco: &Eco,
        coin: &Funded,
        tx: &Transaction,
        client: Option<&swaps::private::Client>,
    ) -> [u8; 65] {
        let provider = eco.provider();
        let step = async |ask: PtlcSign| {
            if let Some(client) = client {
                let authorized = client
                    .authorize(&provider.wallet().address(), &coin.id, ask)
                    .unwrap();
                provider
                    .sign_private_payout(&coin.id, &authorized, &eco.pool)
                    .await
                    .unwrap()
            } else {
                provider
                    .sign_ptlc_payout(&coin.id, &ask, &eco.pool)
                    .await
                    .unwrap()
            }
        };
        let offer = step(ask(tx)).await;
        let PtlcReply::Offer {
            session,
            tx: offered,
            nonce,
        } = offer
        else {
            panic!("{offer:?}")
        };
        assert_eq!(offered.0, serialize(tx), "signs what the client asked");
        let (started, mine) = start(&coin.key);
        let partial = started
            .partial(
                &coin.spend(tx),
                &coin.key,
                nonce.0.as_slice().try_into().unwrap(),
            )
            .unwrap();
        let finish = PtlcSign::Finish {
            session,
            nonce: Hex(mine.to_vec()),
            partial: Hex(partial.to_vec()),
        };
        let signed = step(finish).await;
        let PtlcReply::Signed {
            tx: signed,
            adaptor: Some(adaptor),
        } = signed
        else {
            panic!("{signed:?}")
        };
        assert_eq!(signed.0, serialize(tx));
        adaptor.0.try_into().unwrap()
    }

    /// The client claims on Bitcoin with the scalar, which the provider
    /// reads off the chain.
    async fn claim_on_chain(eco: &Eco, coin: &Funded, adaptor: &[u8; 65]) -> Transaction {
        let claim = coin.spend(&coin.tx).complete(adaptor, &SCALAR).unwrap();
        assert_eq!(claim.compute_txid(), coin.tx.compute_txid());
        eco.pool.broadcast(&claim).await.unwrap();
        let mined = eco.pool.mine();
        assert_eq!(mined, std::slice::from_ref(&claim));
        claim
    }

    fn revealed_at_hub(eco: &Eco, id: &licash::spend::ProposalId) -> Option<[u8; 32]> {
        eco.net.hub(A).locked(id).unwrap().preimage
    }

    #[tokio::test]
    async fn a_split_ticket_funds_a_delayed_payout_and_the_claim_sweeps_the_deposit() {
        use licash_api::swaps::{SplitDeposit, SplitPayment};
        use licash_swaps::{DepositState, DepositTerms};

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
            .receive(&eco.net.pay(A, &wallet.address(), 5000))
            .unwrap();
        let ingress = Provider::create(wallet, CONFIG)
            .unwrap()
            .take_deposits(DepositTerms::default())
            .unwrap();
        let refund = SecretKey::from_slice(&[42; 32]).unwrap();
        let plan = SplitDeposit {
            hub: eco.address(A),
            point: Hex(point().0.to_vec()),
            refund: Hex(refund
                .x_only_public_key(&Secp256k1::new())
                .0
                .serialize()
                .to_vec()),
            blocks: 100,
            payments: vec![
                SplitPayment {
                    address: eco.provider().wallet().address(),
                    amount: TERMS.pays(1000).sat_floor(),
                },
                SplitPayment {
                    address: eco.client.address(),
                    amount: 1100,
                },
            ],
        };
        let id = plan.id().unwrap();
        let quote = ingress.split_deposit(&plan, None, &eco.pool).await.unwrap();
        let sweep = fund_deposit(&eco, &ingress, id, quote, refund).await;
        finish_ticket(&eco, &ingress, id, sweep).await;
        assert_eq!(
            ingress.deposit_record(&id).unwrap().unwrap().state,
            DepositState::Swept
        );
    }

    async fn fund_deposit(
        eco: &Eco,
        ingress: &Provider<Link>,
        id: [u8; 32],
        quote: licash_api::Depositing,
        refund: SecretKey,
    ) -> Transaction {
        use licash_api::Funding;
        let deposit = ingress
            .deposit_record(&id)
            .unwrap()
            .unwrap()
            .htlc()
            .unwrap();
        let value = Amount::from_sat(quote.amount);
        let tx = made_up(TxOut {
            value,
            script_pubkey: deposit.script_pubkey(),
        });
        let funding = OutPoint::new(tx.compute_txid(), 0);
        eco.net.confirm(A, vec![tx]);
        let proof = Funding {
            txid: funding.txid.to_string(),
            vout: 0,
            height: eco.pool.view.height(),
        };
        eco.net.mine(A, 2, None);
        ingress.wallet().add_hub(A).await.unwrap();
        ingress
            .deposit_funded(&id, &proof, &eco.pool)
            .await
            .unwrap();
        let PtlcReply::Offer { tx, session, nonce } = ingress
            .sign_ptlc_deposit(&id, &PtlcSign::Start { tx: None }, &eco.pool)
            .await
            .unwrap()
        else {
            panic!()
        };
        let sweep = bitcoin::consensus::deserialize(&tx.0).unwrap();
        let offer = Spend {
            terms: &deposit,
            tx: &sweep,
            funding,
            value,
            point: point().0,
        };
        let (client, public) = start(&refund);
        let partial = client
            .partial(&offer, &refund, nonce.0.as_slice().try_into().unwrap())
            .unwrap();
        let finish = PtlcSign::Finish {
            session,
            nonce: Hex(public.to_vec()),
            partial: Hex(partial.to_vec()),
        };
        ingress
            .sign_ptlc_deposit(&id, &finish, &eco.pool)
            .await
            .unwrap();
        sweep
    }

    async fn finish_ticket(eco: &Eco, ingress: &Provider<Link>, id: [u8; 32], sweep: Transaction) {
        let tickets = ingress.deposit_tickets(&id).unwrap();
        let ticket = &tickets.tickets[0];
        let offset = ScalarBytes(ticket.offset.0.as_slice().try_into().unwrap())
            .to_scalar()
            .unwrap();
        let secret = ScalarBytes(SCALAR).to_scalar().unwrap() + offset;
        let lock = licash_api::lock_id(&hex::encode(&ticket.lock.0)).unwrap();
        silent_for(eco, 6).await;
        let claim_key = SecretKey::from_slice(&[3; 32]).unwrap();
        let swap = eco
            .provider()
            .take_ptlc_payout(&request(eco, &lock, &claim_key), &eco.pool)
            .await
            .unwrap();
        assert_eq!(swap.timeout + TERMS.margin, tickets.expiry);
        eco.pool.mine();
        eco.follow().await;
        let mut payout = funded_after(eco, lock, claim_key).await;
        payout.point = Point::from_projective(&generator_mul(&secret)).0;
        let adaptor = sign(eco, &payout, &payout.tx).await;
        let claim = payout
            .spend(&payout.tx)
            .complete(&adaptor, &ScalarBytes::from_scalar(&secret).0)
            .unwrap();
        eco.pool.broadcast(&claim).await.unwrap();
        eco.pool.mine();
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert!(ingress.follow_deposits(&eco.pool).await.unwrap().is_empty());
        let mined = eco.pool.mine();
        assert_eq!(mined[0].compute_txid(), sweep.compute_txid());
        assert_eq!(mined[0].input[0].witness.len(), 1);
        eco.net.mine(A, 2, None);
        ingress.follow_deposits(&eco.pool).await.unwrap();
    }

    #[tokio::test]
    async fn the_provider_names_ptlc_payouts_and_funds_a_point_lock_with_a_coin_of_two_keys() {
        let eco = Eco::new(STOCK, TERMS).await;
        let features = eco.provider().info().unwrap().features;
        assert!(
            features.iter().any(|f| f == swaps::FEATURE_PTLC),
            "{features:?}"
        );
        let coin = funded(&eco).await;
        assert_eq!(eco.stage(), Stage::Locked);
        assert_eq!(coin.terms.hash, [0; 32]);
        let record = eco.provider().records(1).unwrap().remove(0);
        assert_eq!(record.amount, Msat::sats(1_000));
        assert_eq!(record.paid, Msat::sats(1_300));
        assert_eq!(revealed_at_hub(&eco, &coin.id), None);
        // Asked again, the same coin.
        let again = eco
            .provider()
            .take_ptlc_payout(&request(&eco, &coin.id, &coin.key), &eco.pool)
            .await
            .unwrap();
        assert_eq!(again.funding.unwrap().txid, coin.funding.txid.to_string());
        assert_eq!(eco.provider().records(10).unwrap().len(), 1);
        assert!(eco.pool.waiting().is_empty());
    }

    #[tokio::test]
    async fn a_ptlc_payout_signed_with_the_client_and_claimed_on_bitcoin_pays_the_provider() {
        let eco = Eco::new(STOCK, TERMS).await;
        let coin = funded(&eco).await;
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        // The signature alone is no claim: the lock is not claimed, the
        // provider not paid, until the scalar decrypts it on chain.
        assert_eq!(eco.stage(), Stage::Locked);
        assert_eq!(revealed_at_hub(&eco, &coin.id), None);
        let before = eco.provider_held();
        // Only the point's scalar decrypts it.
        assert!(coin.spend(&coin.tx).complete(&adaptor, &[9; 32]).is_err());
        let claim = claim_on_chain(&eco, &coin, &adaptor).await;
        let witness: Vec<&[u8]> = claim.input[0].witness.iter().collect();
        assert_eq!(witness.len(), 1, "a signature alone");
        assert_eq!(witness[0].len(), 64);
        assert_eq!(
            coin.spend(&coin.tx).reveal(&adaptor, &claim),
            Some(SCALAR),
            "the scalar is what the chain shows of the signature"
        );
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert_eq!(revealed_at_hub(&eco, &coin.id), Some(SCALAR));
        let record = eco.provider().records(1).unwrap().remove(0);
        assert_eq!(eco.provider_held(), before + record.paid);
        let answer = eco.provider().payout(&coin.id).unwrap().unwrap();
        assert_eq!(answer.state, swaps::State::Done);
        let stats = eco.provider().stats().unwrap();
        assert_eq!(stats.done, 1);
    }

    #[tokio::test]
    async fn a_provider_restarted_after_signing_gives_the_same_signature_and_is_paid_on_the_claim()
    {
        let eco = Eco::new(STOCK, TERMS).await;
        let coin = funded(&eco).await;
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        eco.restart();
        protect(&eco);
        let provider = eco.provider();
        // Asked again for the same claim: the one signature, with no new
        // nonce of the provider's.
        let again = provider
            .sign_ptlc_payout(&coin.id, &ask(&coin.tx), &eco.pool)
            .await
            .unwrap();
        let PtlcReply::Signed {
            adaptor: Some(saved),
            ..
        } = again
        else {
            panic!("{again:?}")
        };
        assert_eq!(saved.0, adaptor);
        // Never another claim of the coin.
        let mut other = coin.tx.clone();
        other.output[0].value -= Amount::from_sat(1);
        let problem = provider
            .sign_ptlc_payout(&coin.id, &ask(&other), &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains("already signed"), "{problem:?}");
        // Claimed with what was saved before the restart.
        claim_on_chain(&eco, &coin, &adaptor).await;
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert_eq!(revealed_at_hub(&eco, &coin.id), Some(SCALAR));
    }

    #[tokio::test]
    async fn a_provider_restarted_after_claiming_on_bitcoin_but_before_following_it_is_paid() {
        let eco = Eco::new(STOCK, TERMS).await;
        let coin = funded(&eco).await;
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        claim_on_chain(&eco, &coin, &adaptor).await;
        eco.restart();
        protect(&eco);
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert_eq!(revealed_at_hub(&eco, &coin.id), Some(SCALAR));
    }

    #[tokio::test]
    async fn a_ptlc_claim_in_no_block_yet_pays_the_provider() {
        let eco = Eco::new(STOCK, TERMS).await;
        let coin = funded(&eco).await;
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        let claim = coin.spend(&coin.tx).complete(&adaptor, &SCALAR).unwrap();
        eco.pool.broadcast(&claim).await.unwrap();
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert_eq!(revealed_at_hub(&eco, &coin.id), Some(SCALAR));
        assert_eq!(eco.pool.waiting(), std::slice::from_ref(&claim));
    }

    /// The client's claim by the key path, held past the coin's timeout and
    /// mined in place of the refund a reorganization undid: the provider
    /// reads the scalar off it and is paid.
    #[tokio::test]
    async fn a_ptlc_claim_mined_in_place_of_a_refund_still_pays_the_provider() {
        let eco = Eco::new(STOCK, TERMS).await;
        let coin = funded(&eco).await;
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        let claim = coin.spend(&coin.tx).complete(&adaptor, &SCALAR).unwrap();
        eco.mine_to(coin.terms.timeout);
        eco.follow().await;
        assert_eq!(eco.pool.waiting().len(), 1, "its refund");
        eco.pool.mine();
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Refunded);
        let before = eco.provider_held();
        let at = eco.pool.view.height();
        eco.net.reorg(A, at - 1);
        eco.pool.broadcast(&claim).await.unwrap();
        assert_eq!(eco.pool.mine(), std::slice::from_ref(&claim));
        eco.follow().await;
        assert_eq!(refunds_undone(&eco), 1);
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
        assert_eq!(revealed_at_hub(&eco, &coin.id), Some(SCALAR));
        let record = eco.provider().records(1).unwrap().remove(0);
        assert_eq!(eco.provider_held(), before + record.paid);
    }

    #[tokio::test]
    async fn a_signing_begun_before_a_restart_is_begun_again() {
        let eco = Eco::new(STOCK, TERMS).await;
        let coin = funded(&eco).await;
        let offer = eco
            .provider()
            .sign_ptlc_payout(&coin.id, &ask(&coin.tx), &eco.pool)
            .await
            .unwrap();
        let PtlcReply::Offer { session, nonce, .. } = offer else {
            panic!("{offer:?}")
        };
        let (started, mine) = start(&coin.key);
        let partial = started
            .partial(
                &coin.spend(&coin.tx),
                &coin.key,
                nonce.0.as_slice().try_into().unwrap(),
            )
            .unwrap();
        eco.restart();
        protect(&eco);
        let finish = PtlcSign::Finish {
            session,
            nonce: Hex(mine.to_vec()),
            partial: Hex(partial.to_vec()),
        };
        let problem = eco
            .provider()
            .sign_ptlc_payout(&coin.id, &finish, &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(
            problem.message.contains("new signing session"),
            "{problem:?}"
        );
        // Nothing was signed by it: a new exchange signs, and is claimed.
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        claim_on_chain(&eco, &coin, &adaptor).await;
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
    }

    #[tokio::test]
    async fn a_ptlc_payout_is_signed_only_once_its_coin_confirms_and_only_for_a_claim_of_it_alone()
    {
        let eco = Eco::new(STOCK, TERMS).await;
        eco.net.open_point_locks(A);
        protect(&eco);
        let id = lock(&eco).await;
        let key = SecretKey::from_slice(&[3; 32]).unwrap();
        let unknown = eco
            .provider()
            .sign_ptlc_payout(&id, &PtlcSign::Start { tx: None }, &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(unknown.code, Code::Declined, "{unknown:?}");
        eco.provider()
            .take_ptlc_payout(&request(&eco, &id, &key), &eco.pool)
            .await
            .unwrap();
        let unconfirmed = made_up(TxOut {
            value: Amount::from_sat(900),
            script_pubkey: ScriptBuf::new(),
        });
        let problem = eco
            .provider()
            .sign_ptlc_payout(&id, &ask(&unconfirmed), &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains("confirmed"), "{problem:?}");
        eco.pool.mine();
        eco.follow().await;
        let coin = funded_after(&eco, id, key).await;
        // A claim paying all of the coin, or of another coin, is refused,
        // and nothing was begun by it.
        let mut greedy = coin.tx.clone();
        greedy.output[0].value = coin.value;
        let mut elsewhere = coin.tx.clone();
        elsewhere.input[0].previous_output.vout += 1;
        for bad in [&greedy, &elsewhere] {
            let problem = eco
                .provider()
                .sign_ptlc_payout(&coin.id, &ask(bad), &eco.pool)
                .await
                .unwrap_err();
            assert_eq!(problem.code, Code::Invalid, "{problem:?}");
        }
        let adaptor = sign(&eco, &coin, &coin.tx).await;
        claim_on_chain(&eco, &coin, &adaptor).await;
        eco.follow().await;
        assert_eq!(eco.stage(), Stage::Done);
    }

    async fn funded_after(eco: &Eco, id: licash::spend::ProposalId, key: SecretKey) -> Funded {
        let swap = eco.provider().payout(&id).unwrap().unwrap();
        funded_from(swap, id, key)
    }

    fn funded_from(
        swap: swaps::ChainSwap,
        id: licash::spend::ProposalId,
        key: SecretKey,
    ) -> Funded {
        let funding = swap.funding.clone().expect("confirmed");
        let funding = OutPoint::new(funding.txid.parse().unwrap(), funding.vout);
        let terms = Htlc {
            hash: [0; 32],
            claim: key.x_only_public_key(&Secp256k1::new()).0,
            refund: XOnlyPublicKey::from_slice(&swap.refund().unwrap()).unwrap(),
            timeout: swap.timeout,
            sized: true,
        };
        let value = Amount::from_sat(swap.value);
        let to = ScriptBuf::new_p2tr(&Secp256k1::new(), terms.claim, None);
        let tx = terms.key_claim_capped(funding, value, to, ONE_SAT).unwrap();
        Funded {
            id,
            point: point().0,
            key,
            terms,
            funding,
            value,
            tx,
        }
    }

    #[tokio::test]
    async fn the_legacy_payout_route_declines_a_point_lock_and_the_ptlc_route_takes_it_on_retry() {
        let eco = Eco::new(STOCK, TERMS).await;
        eco.net.open_point_locks(A);
        protect(&eco);
        let id = lock(&eco).await;
        let key = SecretKey::from_slice(&[3; 32]).unwrap();
        let ask = request(&eco, &id, &key);
        let problem = eco
            .provider()
            .take_payout(&ask, &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains("point lock"), "{problem:?}");
        assert!(eco.pool.waiting().is_empty());
        assert!(eco.provider().records(10).unwrap().is_empty());
        assert_eq!(eco.provider_coins(), STOCK);
        let swap = eco
            .provider()
            .take_ptlc_payout(&ask, &eco.pool)
            .await
            .unwrap();
        assert_eq!(swap.value, 1_000);
        assert_eq!(eco.pool.waiting().len(), 1);
        // Taken as a PTLC payout, never again as the other kind.
        let problem = eco
            .provider()
            .take_payout(&ask, &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(
            problem.message.contains("another payout type"),
            "{problem:?}"
        );
        assert_eq!(eco.provider().records(10).unwrap().len(), 1);
        assert_eq!(eco.pool.waiting().len(), 1);
    }

    #[tokio::test]
    async fn the_ptlc_payout_route_declines_a_hash_lock_and_the_legacy_route_takes_it_on_retry() {
        let eco = Eco::new(STOCK, TERMS).await;
        let to = eco.provider().wallet().address();
        let expiry = eco.pool.view.height() + 100;
        let lock = eco
            .client
            .lock(A, &to, Msat::sats(1_300), lock_hash(&[5; 32]), Some(expiry))
            .await
            .unwrap();
        let id = licash::spend::ProposalId::from_bytes(
            hex::decode(&lock.id).unwrap().try_into().unwrap(),
        );
        let key = SecretKey::from_slice(&[3; 32]).unwrap();
        let ask = request(&eco, &id, &key);
        let problem = eco
            .provider()
            .take_ptlc_payout(&ask, &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
        assert!(problem.message.contains("point lock"), "{problem:?}");
        assert!(eco.pool.waiting().is_empty());
        assert!(eco.provider().records(10).unwrap().is_empty());
        let swap = eco.provider().take_payout(&ask, &eco.pool).await.unwrap();
        assert_eq!(swap.value, 1_000);
        assert_eq!(eco.pool.waiting().len(), 1);
        let problem = eco
            .provider()
            .take_ptlc_payout(&ask, &eco.pool)
            .await
            .unwrap_err();
        assert!(
            problem.message.contains("another payout type"),
            "{problem:?}"
        );
        // Nor with parts or a scan key: a single lock and its claim key.
        let split = ask.clone().with_scan([2; 33]);
        let problem = eco
            .provider()
            .take_ptlc_payout(&split, &eco.pool)
            .await
            .unwrap_err();
        assert_eq!(problem.code, Code::Declined, "{problem:?}");
    }
}
