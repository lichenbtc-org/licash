//! Swaps of notes between two hubs through a provider played here, which
//! declines each: its client's lock is refunded at once if it and the hub
//! allow, else when it expires.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use licash::spend::ChainProfile;
use licash_api::{
    swaps::{self, ReleaseRequest, Released},
    Code, Fee, Problem, SpendFee,
};
use licash_hub::Timing;
use licash_wallet::{LockState, Response, SwapLimits, SwapState, Transport, Wallet};
use net::{Link, Net, TIMING};

const A: &str = "http://a.test";
const B: &str = "http://b.test";
const PROVIDER: &str = "http://swaps.test";
const FEE: Fee = Fee {
    base: Msat::sats(1),
    ppm: 0,
};
const TIMED: Timing = Timing {
    window: 144,
    ..TIMING
};

struct Desk {
    net: Arc<Net>,
    wallet: Wallet<Link>,
    releases: AtomicBool,
}

impl Desk {
    fn info(&self) -> swaps::Info {
        let hub = |url: &str| swaps::Hub {
            address: self.net.hub(url).info().address,
            max: Msat::sats(10_000),
            margin: None,
            takes: None,
            pinned: None,
        };
        swaps::Info {
            address: self.wallet.address(),
            fee: FEE,
            min: Msat::sats(1),
            max: Msat::sats(10_000),
            margin: 6,
            hubs: vec![hub(A), hub(B)],
            nostr: None,
            chain: None,
            lightning: None,
            donations: None,
            receive: None,
            deposits: None,
            features: match self.releases.load(Ordering::Relaxed) {
                true => vec![
                    swaps::FEATURE_RELEASE.to_owned(),
                    swaps::FEATURE_POINT_SWAPS.to_owned(),
                ],
                false => vec![swaps::FEATURE_POINT_SWAPS.to_owned()],
            },
        }
    }

    async fn serve(&self, path: &str, body: Option<Vec<u8>>) -> Result<Response, String> {
        let answer = match (path, body) {
            (swaps::SWAPS_INFO, None) => Ok(serde_json::to_vec(&self.info()).unwrap()),
            (swaps::SWAPS, Some(_)) => Err(Problem::new(Code::Declined, "not today")),
            (swaps::RELEASE, Some(body)) if self.releases.load(Ordering::Relaxed) => {
                let request: ReleaseRequest = serde_json::from_slice(&body).unwrap();
                let lock = hex::encode(&request.lock.0);
                (self.wallet.release_incoming(A, &lock).await)
                    .map(|release| serde_json::to_vec(&Released::new(&release)).unwrap())
                    .map_err(|e| Problem::new(Code::Declined, e.to_string()))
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
            match url.strip_prefix(PROVIDER) {
                Some(path) => desk.serve(path, body).await,
                None => net.serve(&url, body),
            }
        }
    }
}

struct Eco {
    net: Arc<Net>,
    desk: Arc<Desk>,
    client: Wallet<Client>,
    _dirs: Vec<tempfile::TempDir>,
}

impl Eco {
    /// Hubs A and B, a provider declining every swap, and a client holding
    /// 3000 at A.
    async fn new(releases: bool, early_refunds: bool) -> Self {
        let net = Net::new();
        net.without_early_refund
            .store(!early_refunds, Ordering::SeqCst);
        for url in [A, B] {
            net.start_timed(url, SpendFee { base: FEE.base }, TIMED);
            net.open_point_locks(url);
        }
        let (provider_dir, client_dir) =
            (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let wallet = Wallet::create(
            &provider_dir.path().join("provider.sqlite"),
            &[0x50; 32],
            ChainProfile::Core30DefaultRegtest,
            Link(net.clone()),
        )
        .unwrap();
        wallet.add_hub(A).await.unwrap();
        let desk = Arc::new(Desk {
            net: net.clone(),
            wallet,
            releases: AtomicBool::new(releases),
        });
        let client = Wallet::create(
            &client_dir.path().join("client.sqlite"),
            &[0xc1; 32],
            ChainProfile::Core30DefaultRegtest,
            Client(net.clone(), desk.clone()),
        )
        .unwrap();
        client.add_hub(A).await.unwrap();
        client.add_hub(B).await.unwrap();
        client
            .receive(&net.pay(A, &client.address(), 3000))
            .unwrap();
        Self {
            net,
            desk,
            client,
            _dirs: vec![provider_dir, client_dir],
        }
    }

    fn held(&self) -> Msat {
        let balance = self.client.balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == A)
            .map_or(Msat::ZERO, |b| b.available)
    }

    fn height(&self) -> u32 {
        self.net.hub(A).advertise().unwrap().locks.unwrap().height
    }

    /// A swap of 1000 declined, and its lock.
    async fn declined(&self) -> (licash_wallet::Swap, licash_wallet::Lock) {
        let amount = Msat::sats(1000);
        let swap = self
            .client
            .swap(PROVIDER, A, B, amount, SwapLimits::usual(amount))
            .await
            .unwrap();
        match &swap.state {
            SwapState::Failed(reason) => assert!(reason.contains("the provider declined")),
            other => panic!("{other:?}"),
        }
        (swap, self.client.locks().unwrap().remove(0))
    }
}

#[tokio::test]
async fn a_declined_swaps_lock_is_refunded_at_once_by_a_provider_releasing_it() {
    let eco = Eco::new(true, true).await;
    let (swap, lock) = eco.declined().await;
    assert_eq!(lock.state, LockState::Refunded);
    assert!(eco.height() < lock.expiry);
    // The split before the lock and the lock's refund, a fee of 1 each.
    assert_eq!(eco.held(), Msat::sats(3000 - 1 - 1));
    eco.client.follow_swap(&swap.hash).await.unwrap();
    assert_eq!(eco.held(), Msat::sats(3000 - 1 - 1));
}

#[tokio::test]
async fn a_provider_without_release_leaves_a_declined_swaps_lock_waiting() {
    let eco = Eco::new(false, true).await;
    let (swap, lock) = eco.declined().await;
    assert_eq!(lock.state, LockState::Locked);
    eco.client.follow_swap(&swap.hash).await.unwrap();
    assert_eq!(eco.client.locks().unwrap()[0].state, LockState::Locked);
    eco.net.mine(A, lock.expiry + 1 - eco.height(), None);
    eco.client.resume().await.unwrap();
    assert_eq!(eco.client.locks().unwrap()[0].state, LockState::Refunded);
}

#[tokio::test]
async fn a_hub_without_early_refunds_leaves_a_released_swaps_lock_waiting() {
    let eco = Eco::new(true, false).await;
    let (_, lock) = eco.declined().await;
    assert_eq!(lock.state, LockState::Locked);
    assert!(!eco.desk.wallet.gave_up(&lock.id).unwrap());
    eco.net.mine(A, lock.expiry + 1 - eco.height(), None);
    eco.client.resume().await.unwrap();
    assert_eq!(eco.client.locks().unwrap()[0].state, LockState::Refunded);
}
