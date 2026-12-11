//! Swaps of notes between two hubs through a provider played here, which
//! follows the point protocol of `licash_api::swaps::Request::tweak`: the
//! wallet swaps point locks where the provider and both hubs name them, and
//! refuses the swap else.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use licash::{
    crypto::{generator_mul, Point, ScalarBytes},
    spend::ChainProfile,
};
use licash_api::{
    swaps::{self, ReleaseRequest, Released, Request, State},
    Code, Fee, Hex, Problem, SpendFee,
};
use licash_hub::Timing;
use licash_wallet::{
    LockState, Protection, Response, SwapLimits, SwapState, Transport, Wallet, PROTECTED_MARGIN,
};
use net::{Fault, Link, Net, TIMING};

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
const MARGIN: u32 = 6;

/// How the provider and the hubs are, and the wallet.
#[derive(Clone, Copy)]
struct Setup {
    provider_points: bool,
    a_points: bool,
    b_points: bool,
    guard: bool,
    decline: bool,
    /// Blocks before the provider's lock's expiry it claims it leaves, at
    /// most: none leaves what its margin says.
    lock_left: Option<u32>,
}

const POINTS: Setup = Setup {
    provider_points: true,
    a_points: true,
    b_points: true,
    guard: true,
    decline: false,
    lock_left: None,
};

struct Desk {
    net: Arc<Net>,
    wallet: Wallet<Link>,
    setup: Setup,
    /// Whether it takes swaps: it names its terms either way.
    up: AtomicBool,
    /// The requests taken, in order.
    requests: Mutex<Vec<Request>>,
    /// The provider's lock of each, by the client's lock.
    locked: Mutex<HashMap<Vec<u8>, String>>,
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
        let mut features = vec![swaps::FEATURE_RELEASE.to_owned()];
        if self.setup.provider_points {
            features.push(swaps::FEATURE_POINT_SWAPS.to_owned());
        }
        swaps::Info {
            address: self.wallet.address(),
            fee: FEE,
            min: Msat::sats(1),
            max: Msat::sats(10_000),
            margin: MARGIN,
            hubs: vec![hub(A), hub(B)],
            nostr: None,
            chain: None,
            lightning: None,
            donations: None,
            receive: None,
            deposits: None,
            features,
        }
    }

    /// The swap of `request`: the provider's lock at B of what the client's
    /// lock at A pays, under the point the tweak names.
    async fn swap(&self, request: Request) -> Result<swaps::Swap, Problem> {
        let id = request.lock.0.clone();
        self.requests.lock().unwrap().push(request.clone());
        if self.setup.decline {
            return Err(Problem::new(Code::Declined, "not today"));
        }
        let key = hex::encode(&id);
        let known = self.locked.lock().unwrap().get(&id).cloned();
        let incoming = (self.wallet.incoming(A, &key).await)
            .map_err(|e| Problem::new(Code::Declined, e.to_string()))?;
        let expiry = match self.setup.lock_left {
            Some(left) => self.net.view(B).height() + left,
            None => incoming.expiry - MARGIN,
        };
        let lock = match known {
            Some(lock) => lock,
            None => {
                let made = match (incoming.point, request.tweak()?) {
                    (Some(from), Some(tweak)) => {
                        let shift = generator_mul(&tweak.to_scalar().unwrap());
                        let to = Point(from).to_projective().unwrap() + shift;
                        let to = Point::from_projective(&to);
                        (self.wallet)
                            .lock_point(B, &request.address, request.amount, &to, Some(expiry))
                            .await
                    }
                    _ => return Err(Problem::new(Code::Declined, "a point lock and its tweak")),
                };
                let made = made.map_err(|e| Problem::new(Code::Declined, e.to_string()))?;
                self.locked
                    .lock()
                    .unwrap()
                    .insert(id.clone(), made.id.clone());
                made.id
            }
        };
        Ok(swaps::Swap {
            id: Hex(id),
            state: State::Locked,
            amount: request.amount,
            lock: Some(Hex(hex::decode(lock).unwrap())),
            expiry,
            reason: None,
        })
    }

    async fn serve(&self, path: &str, body: Option<Vec<u8>>) -> Result<Response, String> {
        if path == swaps::SWAPS && !self.up.load(Ordering::Relaxed) {
            return Err("connection refused".into());
        }
        let answer = match (path, body) {
            (swaps::SWAPS_INFO, None) => Ok(serde_json::to_vec(&self.info()).unwrap()),
            (swaps::SWAPS, Some(body)) => {
                let request: Request = serde_json::from_slice(&body).unwrap();
                (self.swap(request).await).map(|swap| serde_json::to_vec(&swap).unwrap())
            }
            (swaps::RELEASE, Some(body)) => {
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

    /// The provider claims the client's lock at A with what the client's
    /// claim at B shows, less the tweak.
    async fn follow(&self, id: &[u8]) {
        let request = self.requests.lock().unwrap()[0].clone();
        let lock = self.locked.lock().unwrap()[id].clone();
        let shown = revealed(&self.net, B, &lock).expect("claimed at B");
        let tweak = request.tweak().unwrap().expect("a point swap is tweaked");
        let paid = ScalarBytes(shown).to_scalar().unwrap() - tweak.to_scalar().unwrap();
        let secret = ScalarBytes::from_scalar(&paid).0;
        self.wallet
            .claim_revealed(A, &hex::encode(id), &secret)
            .await
            .unwrap();
    }
}

fn revealed(net: &Net, url: &str, id: &str) -> Option<[u8; 32]> {
    let id = licash_api::lock_id(id).unwrap();
    net.hub(url).locked(&id).unwrap().preimage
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
    setup: Setup,
    path: std::path::PathBuf,
    _dirs: Vec<tempfile::TempDir>,
}

impl Eco {
    /// Hubs A and B, a provider holding 5000 at B, and a client holding
    /// 3000 at A.
    async fn new(setup: Setup) -> Self {
        let net = Net::new();
        for (url, points) in [(A, setup.a_points), (B, setup.b_points)] {
            net.start_timed(url, SpendFee { base: FEE.base }, TIMED);
            if points {
                net.open_point_locks(url);
            }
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
        wallet.add_hub(B).await.unwrap();
        wallet
            .receive(&net.pay(B, &wallet.address(), 5000))
            .unwrap();
        let desk = Arc::new(Desk {
            net: net.clone(),
            wallet,
            setup,
            up: AtomicBool::new(true),
            requests: Mutex::default(),
            locked: Mutex::default(),
        });
        let path = client_dir.path().join("client.sqlite");
        let client = Wallet::create(
            &path,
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
        drop(client);
        Self {
            net,
            desk,
            setup,
            path,
            _dirs: vec![provider_dir, client_dir],
        }
    }

    /// The client's wallet, as an application opens it: what it knows of
    /// the chain at B and whether it guards point locks set again.
    fn open(&self) -> Wallet<Client> {
        let wallet = Wallet::open(&self.path, Client(self.net.clone(), self.desk.clone())).unwrap();
        let view = self.net.view(B);
        wallet.saw_tip(view.height());
        wallet.see_checkpoints(Arc::new(move |height| {
            let checkpoint = view.checkpoint(height);
            Box::pin(async move { Ok(checkpoint) })
        }));
        if self.setup.guard {
            wallet.guard_point_locks(Arc::new(|_| Ok(Protection::Claimable)));
        }
        wallet
    }

    fn held(&self, wallet: &Wallet<Client>, hub: &str) -> Msat {
        let balance = wallet.balance().unwrap();
        balance
            .iter()
            .find(|b| b.hub == hub)
            .map_or(Msat::ZERO, |b| b.available)
    }

    async fn swap(
        &self,
        wallet: &Wallet<Client>,
    ) -> Result<licash_wallet::Swap, licash_wallet::Error> {
        let amount = Msat::sats(1000);
        wallet
            .swap(PROVIDER, A, B, amount, SwapLimits::usual(amount))
            .await
    }
}

fn lock_at(wallet: &Wallet<Link>, hub: &str) -> licash_wallet::Lock {
    let mut locks = wallet.locks().unwrap();
    locks.retain(|l| l.hub == hub);
    assert_eq!(locks.len(), 1);
    locks.remove(0)
}

#[tokio::test]
async fn a_point_swap_locks_unrelated_points_at_the_two_hubs() {
    let eco = Eco::new(POINTS).await;
    let client = eco.open();
    let swap = eco.swap(&client).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(eco.held(&client, B), Msat::sats(1000));

    let ours = client
        .locks()
        .unwrap()
        .into_iter()
        .find(|l| l.hub == A)
        .unwrap();
    let theirs = lock_at(&eco.desk.wallet, B);
    let (from, to) = (ours.point.unwrap(), theirs.point.unwrap());
    assert_ne!(from, to);
    assert_ne!(ours.hash, theirs.hash);
    assert_eq!(swap.hash, hex::encode(ours.hash));

    let requests = eco.desk.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let tweak = requests[0]
        .tweak()
        .unwrap()
        .expect("a point swap is tweaked");
    let shifted = Point(from).to_projective().unwrap() + generator_mul(&tweak.to_scalar().unwrap());
    assert_eq!(Point::from_projective(&shifted).0, to);

    // The hub of the provider's lock shows t + d, which pays the provider
    // the client's lock once it takes the tweak off.
    let shown = revealed(&eco.net, B, &theirs.id).unwrap();
    assert_eq!(
        Point::from_projective(&generator_mul(&ScalarBytes(shown).to_scalar().unwrap())).0,
        to
    );
    let id = hex::decode(&ours.id).unwrap();
    eco.desk.follow(&id).await;
    let t = revealed(&eco.net, A, &ours.id).unwrap();
    assert_ne!(t, shown);
    assert_eq!(
        Point::from_projective(&generator_mul(&ScalarBytes(t).to_scalar().unwrap())).0,
        from
    );
    assert_eq!(
        client.follow_lock(&ours.id).await.unwrap().state,
        LockState::Paid(t)
    );
}

#[tokio::test]
async fn a_swap_is_refused_before_locking_where_the_provider_or_a_hub_names_no_point_locks() {
    let cases = [
        (
            "provider",
            Setup {
                provider_points: false,
                ..POINTS
            },
        ),
        (
            "hub A",
            Setup {
                a_points: false,
                ..POINTS
            },
        ),
        (
            "hub B",
            Setup {
                b_points: false,
                ..POINTS
            },
        ),
    ];
    for (missing, setup) in cases {
        let eco = Eco::new(setup).await;
        let client = eco.open();
        let refused = eco.swap(&client).await;
        assert!(
            matches!(&refused, Err(licash_wallet::Error::Invalid(why))
                if why.contains("point-locks") && why.contains("point locks only")),
            "{missing}: {refused:?}"
        );
        assert!(client.locks().unwrap().is_empty(), "{missing}");
        assert!(client.swaps().unwrap().is_empty(), "{missing}");
        assert!(eco.desk.requests.lock().unwrap().is_empty(), "{missing}");
        assert_eq!(eco.held(&client, A), Msat::sats(3000), "{missing}");
        let quote = client
            .swap_quote(
                PROVIDER,
                A,
                B,
                Msat::sats(1000),
                SwapLimits::usual(Msat::sats(1000)),
            )
            .await;
        assert!(
            matches!(&quote, Err(licash_wallet::Error::Invalid(why)) if why.contains("point-locks")),
            "{missing}: {quote:?}"
        );
    }
}

#[tokio::test]
async fn a_wallet_without_a_guard_swaps_points_and_claims_on_trust() {
    let eco = Eco::new(Setup {
        guard: false,
        ..POINTS
    })
    .await;
    let client = eco.open();
    let swap = eco.swap(&client).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(eco.held(&client, B), Msat::sats(1000));
    let ours = client
        .locks()
        .unwrap()
        .into_iter()
        .find(|l| l.hub == A)
        .unwrap();
    assert!(ours.point.is_some());
    let requests = eco.desk.requests.lock().unwrap().clone();
    assert!(requests[0].tweak.is_some());
}

/// A wallet with a contract at the hub it swaps from and none at the hub
/// it swaps to (an app paying at a hub it never added): its guard answers
/// no contract there, and the provider's lock is claimed on trust.
#[tokio::test]
async fn a_wallet_with_contracts_at_the_origin_hub_only_claims_the_destination_on_trust() {
    let eco = Eco::new(POINTS).await;
    let client = eco.open();
    client.guard_point_locks(Arc::new(|lock| {
        Ok(match lock.urls.iter().any(|url| url == B) {
            true => Protection::NoContract,
            false => Protection::Claimable,
        })
    }));
    let swap = eco.swap(&client).await.unwrap();
    assert_eq!(swap.state, SwapState::Done);
    assert_eq!(eco.held(&client, B), Msat::sats(1000));
}

#[tokio::test]
async fn a_swap_recorded_but_not_locked_is_locked_by_the_same_secrets_after_a_restart() {
    let eco = Eco::new(POINTS).await;
    let client = eco.open();
    // The lock to the provider never reaches hub A, twice: the swap
    // follows its first try with a second.
    eco.net.fail(licash_api::LOCK, Fault::Lost);
    eco.net.fail(licash_api::LOCK, Fault::Lost);
    let asked = eco.swap(&client).await.unwrap_err();
    assert!(
        matches!(asked, licash_wallet::Error::Pending { .. }),
        "{asked}"
    );
    assert!(eco.desk.requests.lock().unwrap().is_empty());
    let recorded = client.swaps().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].state, SwapState::Open);
    drop(client);

    let db = rusqlite::Connection::open(&eco.path).unwrap();
    let (hash, t, d): (Vec<u8>, Vec<u8>, Option<Vec<u8>>) = db
        .query_row("SELECT hash, preimage, tweak FROM swaps", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    let d = d.expect("the tweak is recorded with the swap");
    let point = Point::from_projective(&generator_mul(
        &ScalarBytes(t.clone().try_into().unwrap())
            .to_scalar()
            .unwrap(),
    ));
    assert_eq!(hash, point.x_only());
    let locked: Option<Vec<u8>> = db
        .query_row("SELECT point FROM locks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(locked, Some(point.0.to_vec()));
    drop(db);

    let client = eco.open();
    let resumed = client.resume().await.unwrap();
    assert_eq!(resumed.swaps.len(), 1);
    assert_eq!(resumed.swaps[0].state, SwapState::Done);
    assert_eq!(resumed.swaps[0].hash, hex::encode(&hash));
    assert_eq!(eco.held(&client, B), Msat::sats(1000));
    let requests = eco.desk.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].tweak.as_ref().map(|h| h.0.clone()), Some(d));
    assert_eq!(
        client
            .locks()
            .unwrap()
            .iter()
            .filter(|l| l.hub == A)
            .count(),
        1
    );
}

#[tokio::test]
async fn a_swap_locked_but_not_asked_is_asked_with_the_same_tweak_and_claimed_after_a_restart() {
    let eco = Eco::new(POINTS).await;
    let client = eco.open();
    eco.desk.up.store(false, Ordering::Relaxed);
    let asked = eco.swap(&client).await.unwrap_err();
    assert!(
        matches!(asked, licash_wallet::Error::Pending { .. }),
        "{asked}"
    );
    let swap = client.swaps().unwrap().remove(0);
    assert_eq!(
        (swap.state.clone(), swap.lock.is_some()),
        (SwapState::Open, true)
    );
    drop(client);

    eco.desk.up.store(true, Ordering::Relaxed);
    let client = eco.open();
    let first = client.follow_swap(&swap.hash).await.unwrap();
    assert_eq!(first.state, SwapState::Done);
    assert_eq!(eco.held(&client, B), Msat::sats(1000));
    assert_eq!(
        client
            .locks()
            .unwrap()
            .iter()
            .filter(|l| l.hub == A)
            .count(),
        1
    );
    drop(client);

    // Asked again after the claim, nothing more is claimed or asked.
    let client = eco.open();
    assert_eq!(client.resume().await.unwrap().swaps.len(), 0);
    assert_eq!(eco.held(&client, B), Msat::sats(1000));
    assert_eq!(eco.desk.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_declined_point_swaps_lock_is_refunded_at_once_by_a_provider_releasing_it() {
    let eco = Eco::new(Setup {
        decline: true,
        ..POINTS
    })
    .await;
    let client = eco.open();
    let swap = eco.swap(&client).await.unwrap();
    match &swap.state {
        SwapState::Failed(reason) => assert!(reason.contains("the provider declined")),
        other => panic!("{other:?}"),
    }
    let requests = eco.desk.requests.lock().unwrap().clone();
    assert!(requests[0].tweak.is_some());
    let lock = client.locks().unwrap().remove(0);
    assert!(lock.point.is_some());
    assert_eq!(lock.state, LockState::Refunded);
    let height = eco.net.hub(A).advertise().unwrap().locks.unwrap().height;
    assert!(height < lock.expiry);
    // The split before the lock and the lock's refund, a fee of 1 each.
    assert_eq!(eco.held(&client, A), Msat::sats(3000 - 1 - 1));
}

#[tokio::test]
async fn a_provider_lock_too_close_to_expiry_to_claim_fails_the_swap_nothing_revealed() {
    let eco = Eco::new(Setup {
        lock_left: Some(PROTECTED_MARGIN - 2),
        ..POINTS
    })
    .await;
    let client = eco.open();
    let swap = eco.swap(&client).await.unwrap();
    match &swap.state {
        SwapState::Failed(reason) => assert!(reason.contains("too soon to claim"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(eco.held(&client, B), Msat::ZERO);
    let theirs = lock_at(&eco.desk.wallet, B);
    assert_eq!(revealed(&eco.net, B, &theirs.id), None);
    let ours = client
        .locks()
        .unwrap()
        .into_iter()
        .find(|l| l.hub == A)
        .unwrap();
    assert_eq!(revealed(&eco.net, A, &ours.id), None);
}
