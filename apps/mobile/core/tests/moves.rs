//! Moving notes between the phone's own hubs through swap providers in
//! this process, announced on a relay its hubs name: what it costs, the
//! move itself, and the next provider tried only when one failed before
//! the phone's notes were locked to it. And paying a Lightning invoice
//! through such a provider, from its own node, when no hub's gateway does.

#[path = "../../../hub/tests/chain/mod.rs"]
mod chain;
mod mint;

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::Duration,
};

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::IntoResponse,
    Json,
};
use licash::{
    address::Address,
    amount::Msat,
    spend::{lock_hash, ChainProfile},
};
use licash_api::{swaps, Code, Fee, Payment, Problem, SpendFee};
use licash_hub::{Hub, Policy, Timing};
use licash_hub_service::Services;
use licash_lightning::fake::{Fake, Outcome};
use licash_mobile::{
    ChainError, ChainSource, Details, Flow, InvoiceQuote, Kind, MoveQuote, Network, State, Wallet,
    Way,
};
use licash_nostr::Route;
use licash_swaps::{Config, Provider};
use licash_transport::Http;
use licash_wallet::PaymentCode;
use nostr_sdk::prelude::MockRelay;

/// Short, as the wallet CLI's tests have it.
const TIMING: Timing = Timing {
    window: 20,
    reaction: 2,
    min_depth: 1,
    tx_min_depth: 1,
    max_headers: 4032,
    bury: 6,
    max_lag: 120,
};

/// The response window of the first hub, moved from: a provider's lock at
/// the second, of [`TIMING`]'s window of 20, expires 35 blocks before the
/// phone's with [`TERMS`], and leaves room to claim a point lock's scalar
/// with protection's margin left.
const SOURCE_WINDOW: u32 = 100;

/// A provider's terms: a fee of 1 and 1%, swapping 5 to 5000, 6 blocks to
/// claim its client's lock and 4 to get a refund request confirmed.
const TERMS: Config = Config {
    fee: Fee {
        base: Msat::sats(1),
        ppm: 10_000,
    },
    min: Msat::sats(5),
    max: Msat::sats(5_000),
    margin: 6,
    confirm: 4,
};

/// Two hubs charging 1 on a payment, a lock and a refund, following the
/// same chain, naming one relay for their wallets to find providers on.
struct Hubs {
    runtime: tokio::runtime::Runtime,
    relay: MockRelay,
    hubs: Vec<Served>,
    dir: tempfile::TempDir,
}

struct Served {
    hub: Arc<Hub>,
    seed: std::path::PathBuf,
    url: String,
}

impl Hubs {
    fn start() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let relay = runtime.block_on(MockRelay::run()).unwrap();
        let relays = vec![runtime.block_on(relay.url()).to_string()];
        let dir = tempfile::tempdir().unwrap();
        let mut chain = chain::Chain::new();
        let mut hubs = Vec::new();
        for (name, window) in [("a", SOURCE_WINDOW), ("b", TIMING.window)] {
            let seed = dir.path().join(format!("{name}.seed"));
            let db = dir.path().join(format!("{name}.sqlite"));
            Hub::init(&seed, &db).unwrap();
            let fee = SpendFee {
                base: Msat::sats(1),
            };
            let policy = Policy {
                spend: fee,
                lock: fee,
                refund: fee,
                output_msat: Msat::ZERO,
                timing: Timing { window, ..TIMING },
            };
            let hub = Arc::new(Hub::open(&seed, &db, policy).unwrap());
            // Swaps of notes are of point locks only.
            hub.read_with(Arc::new(|| {
                licash_hub::Reads::wide(100_000).with_point_locks()
            }));
            hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
            let services = Services {
                tweaks: None,
                inbox: None,
                backups: None,
                relays: relays.clone(),
                contracts: None,
                urls: Default::default(),
                ingress: Default::default(),
                revision: None,
            };
            let app = licash_hub_service::router(hub.clone(), services);
            let listener = runtime
                .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
                .unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            runtime.spawn(async move { axum::serve(listener, app).await.unwrap() });
            hubs.push(Served { hub, seed, url });
        }
        for _ in 0..3 {
            let block = chain.mine(None).clone();
            for served in &hubs {
                served.hub.observe(chain.height(), &block).unwrap();
            }
        }
        for served in &hubs {
            assert!(served.hub.synced(chain.height(), &chain.tip()).unwrap());
        }
        // Kept synced as a hub's service following Bitcoin keeps it: a
        // loaded runner setting providers up can take longer than the
        // hubs' `max_lag`, past which they would admit no lock.
        let (height, tip) = (chain.height(), chain.tip());
        for served in &hubs {
            let hub = served.hub.clone();
            runtime.spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    hub.synced(height, &tip).unwrap();
                }
            });
        }
        Self {
            runtime,
            relay,
            hubs,
            dir,
        }
    }

    fn url(&self, i: usize) -> String {
        self.hubs[i].url.clone()
    }

    fn relays(&self) -> Vec<String> {
        vec![self.runtime.block_on(self.relay.url()).to_string()]
    }

    /// A phone trusting both hubs, holding `amount` at the first.
    fn phone(&self, amount: u64) -> Arc<Wallet> {
        let dir = self.dir.path().join("phone").display().to_string();
        let phone = Wallet::create(dir, Network::Regtest, 0, None).unwrap();
        phone.add_hub(self.url(0)).unwrap();
        phone.add_hub(self.url(1)).unwrap();
        let code: PaymentCode = phone.payment_code(None).unwrap().qr.parse().unwrap();
        let address = code.licash.unwrap().address;
        let payment = self.pay(0, &address, amount);
        phone
            .receive(serde_json::to_string(&payment).unwrap(), false)
            .unwrap();
        phone
    }

    /// Notes of `amount` sat paid to `to` at hub `i`, minted as its
    /// issuer.
    fn pay(&self, i: usize, to: &Address, amount: u64) -> Payment {
        let served = &self.hubs[i];
        mint::paid(
            (&served.hub, &served.seed, &served.url),
            to,
            Msat::sats(amount),
        )
    }
}

/// A swap provider on a local port between both hubs, holding stock at
/// the second, announced on their relay, taking its swaps on as the
/// service does, in the runtime of its own thread.
struct Swaps {
    provider: Arc<Provider<Http>>,
    /// Answers nothing but 503 while set: as if unreachable.
    down: Arc<AtomicBool>,
    /// Refuses swap requests while set, as invalid.
    refuse: Arc<AtomicBool>,
    addr: SocketAddr,
    stop: Option<(tokio::sync::oneshot::Sender<()>, JoinHandle<()>)>,
    _dir: tempfile::TempDir,
}

impl Swaps {
    fn start(hubs: &Hubs, seed: u8, terms: Config) -> Self {
        Self::start_with(hubs, seed, terms, None, None, None)
    }

    /// [`Swaps::start`], taking donations on `donating` through its node
    /// too, payers reaching it at [`DONATIONS`], as the service does with
    /// `--lnurl-url`.
    fn start_donating(
        hubs: &Hubs,
        seed: u8,
        terms: Config,
        donating: (Arc<Fake>, licash_swaps::DonationTerms),
    ) -> Self {
        Self::start_with(hubs, seed, terms, None, Some((donating, false)), None)
    }

    /// [`Swaps::start_donating`], payers reaching it at its own address,
    /// over plain HTTP as on regtest: where its Lightning Addresses are
    /// served and resolved.
    fn start_naming(
        hubs: &Hubs,
        seed: u8,
        terms: Config,
        donating: (Arc<Fake>, licash_swaps::DonationTerms),
    ) -> Self {
        Self::start_with(hubs, seed, terms, None, Some((donating, true)), None)
    }

    /// [`Swaps::start`], paying Lightning invoices from `node` too, on
    /// `lightning`'s terms, as the service does with `--lnd`.
    fn start_paying(
        hubs: &Hubs,
        seed: u8,
        terms: Config,
        (node, lightning): (Arc<Fake>, swaps::Lightning),
    ) -> Self {
        Self::start_with(hubs, seed, terms, Some((node, lightning)), None, None)
    }

    /// [`Swaps::start`], taking payments over Lightning for wallets through
    /// `node` too, on `receiving`'s terms, as the service does with
    /// `--receive`.
    fn start_receiving(
        hubs: &Hubs,
        seed: u8,
        terms: Config,
        receiving: (Arc<Fake>, licash_swaps::ReceiveTerms),
    ) -> Self {
        Self::start_with(hubs, seed, terms, None, None, Some(receiving))
    }

    fn start_with(
        hubs: &Hubs,
        seed: u8,
        terms: Config,
        lightning: Option<(Arc<Fake>, swaps::Lightning)>,
        donating: Option<((Arc<Fake>, licash_swaps::DonationTerms), bool)>,
        receiving: Option<(Arc<Fake>, licash_swaps::ReceiveTerms)>,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let wallet = licash_wallet::Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            Http::new(None).unwrap(),
        )
        .unwrap();
        let stocked = hubs.pay(1, &wallet.address(), 3_000);
        let urls = vec![hubs.url(0), hubs.url(1)];
        let relays = hubs.relays();
        let (down, refuse) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (downed, refusing) = (down.clone(), refuse.clone());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                for url in &urls {
                    wallet.add_hub(url).await.unwrap();
                }
                wallet.receive(&stocked).unwrap();
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let provider = Provider::create(wallet, terms).unwrap();
                let paying = lightning.is_some();
                let provider = match lightning {
                    Some((node, lightning)) => provider.pay_lightning(node, lightning).unwrap(),
                    None => provider,
                };
                let provider = match donating {
                    Some(((node, terms), own)) => {
                        let url = match own {
                            true => format!("http://{addr}"),
                            false => DONATIONS.to_owned(),
                        };
                        provider.take_donations(node, terms, &url).unwrap()
                    }
                    None => provider,
                };
                let receives = receiving.is_some();
                let provider = match receiving {
                    Some((node, terms)) => provider.take_receives(node, terms).unwrap(),
                    None => provider,
                };
                let provider = Arc::new(provider);
                let nostr = licash_nostr::public_key(&provider.nostr_secret().unwrap()).unwrap();
                ready.send((addr, provider.clone())).unwrap();
                let every = Duration::from_millis(100);
                let stepping = tokio::spawn(licash_swaps_service::step(provider.clone(), every));
                let paying = paying.then(|| {
                    tokio::spawn(licash_swaps_service::pay_invoices(provider.clone(), every))
                });
                let receiving = receives.then(|| {
                    tokio::spawn(licash_swaps_service::take_receives(provider.clone(), every))
                });
                let announcing = tokio::spawn(licash_swaps_service::announce(
                    provider.clone(),
                    relays,
                    Route::Direct,
                    vec![format!("http://{addr}")],
                    Some(format!("provider {seed}")),
                ));
                let failing = move |request: Request, next: Next| {
                    let down = downed.load(Ordering::SeqCst);
                    let refuse =
                        refusing.load(Ordering::SeqCst) && request.method() == Method::POST;
                    async move {
                        if down {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        if refuse {
                            let problem = Problem::new(Code::Invalid, "refused as asked");
                            return (StatusCode::BAD_REQUEST, Json(problem)).into_response();
                        }
                        next.run(request).await
                    }
                };
                let router = licash_swaps_service::router(
                    provider,
                    licash_swaps_service::Serving {
                        nostr: Some(nostr),
                        ..Default::default()
                    },
                )
                .layer(middleware::from_fn(failing));
                axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        stopped.await.ok();
                    })
                    .await
                    .unwrap();
                stepping.abort();
                announcing.abort();
                for task in [paying, receiving].into_iter().flatten() {
                    task.abort();
                }
            });
        });
        let (addr, provider) = started.recv().unwrap();
        Self {
            provider,
            down,
            refuse,
            addr,
            stop: Some((stop, thread)),
            _dir: dir,
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// How many swaps it took.
    fn swaps(&self) -> usize {
        self.provider.records(100).unwrap().len()
    }
}

impl Drop for Swaps {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.stop.take() {
            stop.send(()).ok();
            thread.join().ok();
        }
    }
}

/// The offers of moving `amount` msat from the first hub to the second,
/// once `count` providers are found, within 10 seconds.
fn offers(hubs: &Hubs, phone: &Wallet, amount: Option<u64>, count: usize) -> Vec<MoveQuote> {
    let mut last = None;
    for _ in 0..50 {
        match phone.move_offers(hubs.url(0), hubs.url(1), amount) {
            Ok(offers) if offers.len() >= count => return offers,
            other => last = Some(other),
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("{last:?}");
}

/// What the phone holds available at hub `i`, in msat.
fn held(hubs: &Hubs, phone: &Wallet, i: usize) -> u64 {
    let url = hubs.url(i);
    let holdings = phone.holdings().unwrap();
    holdings
        .iter()
        .find(|h| h.hub == url)
        .map_or(0, |h| h.available_msat)
}

/// What the phone holds at hub `i` once nothing is pending there: its
/// change of a lock comes back once the lock settles, within 10 seconds.
fn settled(hubs: &Hubs, phone: &Wallet, i: usize) -> u64 {
    let url = hubs.url(i);
    for _ in 0..50 {
        let holdings = phone.holdings().unwrap();
        let holding = holdings.iter().find(|h| h.hub == url);
        if holding.is_none_or(|h| h.pending_msat == 0) {
            return holding.map_or(0, |h| h.available_msat);
        }
        phone.resume().unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("{:?}", phone.holdings().unwrap());
}

/// The phone's move of `id` once done, its history followed meanwhile,
/// within a minute: a loaded runner, running several of these at once,
/// took more than 10 seconds.
fn until_moved(phone: &Wallet, id: &str) {
    let by = std::time::Instant::now() + Duration::from_secs(60);
    while std::time::Instant::now() < by {
        let history = phone.history().unwrap();
        let line = history.iter().find(|a| a.id == id && a.kind == Kind::Swap);
        match line.map(|a| a.state) {
            Some(State::Done) => return,
            Some(State::Failed) => panic!("{line:?}"),
            _ => {}
        }
        phone.resume().unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("{:?}", phone.history().unwrap());
}

#[test]
fn a_phone_moves_its_notes_to_another_of_its_hubs_through_a_provider() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    let swaps = Swaps::start(&hubs, 0x51, TERMS);
    let quoted = offers(&hubs, &phone, Some(300_000), 1);
    // The provider's 1 and 1%, and the first hub's 1 on the lock and 1 on
    // the split of the change before it.
    let offer = &quoted[0];
    assert_eq!(
        (offer.amount_msat, offer.lock_fee_msat, offer.fee_msat),
        (300_000, 2_000, 6_000),
        "{offer:?}"
    );
    assert_eq!((&offer.from, &offer.to), (&hubs.url(0), &hubs.url(1)));
    // Its lock at the second hub expires 37 blocks before the phone's: the
    // hub's depth of 1 and reaction of 2, 4 to confirm a refund request
    // after them, 20, 1 to read the preimage, 6 and 1, and the 2 the hub
    // is given to refund before the provider is alerted.
    assert_eq!(offer.margin, 37, "{offer:?}");
    assert_eq!(offer.provider, swaps.url());
    assert_eq!(offer.provider_name.as_deref(), Some("provider 81"));

    let moved = phone.move_notes(quoted.clone()).unwrap();
    assert_eq!(
        (moved.kind, moved.amount_msat, moved.fee_msat),
        (Kind::Swap, 300_000, 5_000)
    );
    until_moved(&phone, &moved.id);
    assert_eq!(held(&hubs, &phone, 1), 300_000);
    // The split of the change before the lock is a payment of its own.
    assert_eq!(settled(&hubs, &phone, 0), 1_000_000 - 306_000);
    match phone.details(Kind::Swap, moved.id.clone()).unwrap() {
        Details::Swap {
            from,
            to,
            provider,
            lock,
            theirs,
            failure,
            provider_fee_msat,
            lock_fee_msat,
            expiry,
        } => {
            assert_eq!(
                (from, to, provider),
                (hubs.url(0), hubs.url(1), swaps.url())
            );
            assert!(lock.is_some() && theirs.is_some() && failure.is_none());
            // Its lock's expiry, when its notes would come back.
            assert!(expiry.is_some_and(|e| e > 0), "{expiry:?}");
            // Its fee's parts as recorded: the provider's 4, the hub's 1.
            assert_eq!((provider_fee_msat, lock_fee_msat), (4_000, 1_000));
        }
        other => panic!("{other:?}"),
    }
    // Its lock spent notes at the first hub, its claim made them at the
    // second.
    let notes = phone.notes_of(Kind::Swap, moved.id.clone()).unwrap();
    let at = |notes: &[licash_mobile::NoteLine], i: usize| -> u64 {
        let url = hubs.url(i);
        notes
            .iter()
            .filter(|n| n.hub == url)
            .map(|n| n.amount_msat)
            .sum()
    };
    assert_eq!(at(&notes.spent, 1), 0, "{notes:?}");
    assert_eq!(at(&notes.made, 1), 300_000, "{notes:?}");
    assert_eq!(
        at(&notes.spent, 0),
        305_000 + at(&notes.made, 0),
        "{notes:?}"
    );

    // All that is left at the first hub, fitted to the fees.
    let left = held(&hubs, &phone, 0);
    let all = offers(&hubs, &phone, None, 1);
    let spends = all[0].amount_msat + all[0].fee_msat;
    assert!(
        spends <= left && spends + 5_000 >= left,
        "{all:?} of {left}"
    );
    let moved = phone.move_notes(all.clone()).unwrap();
    until_moved(&phone, &moved.id);
    assert_eq!(settled(&hubs, &phone, 0), left - spends);
    assert_eq!(held(&hubs, &phone, 1), 300_000 + all[0].amount_msat);
    let history = phone.history().unwrap();
    assert_eq!(history.iter().filter(|a| a.kind == Kind::Swap).count(), 2);

    // Stats count each move once, with its fee's parts, and what the other
    // hub's lock brought is no payment received.
    // The history shows the notes it brought as received besides.
    let got: Vec<_> = history
        .iter()
        .filter(|a| a.kind == Kind::Received)
        .collect();
    assert_eq!(got.len(), 3, "{got:?}");
    let stats = phone.stats(Arc::new(NoBlocks)).unwrap();
    let moves: Vec<_> = stats
        .events
        .iter()
        .filter(|e| (e.flow, e.way) == (Flow::Moved, Way::Licash))
        .collect();
    assert_eq!(moves.len(), 2, "{:?}", stats.events);
    let first = moves.iter().find(|e| e.amount_msat == 300_000).unwrap();
    assert_eq!(
        (
            first.fee_msat,
            first.hub_fee_msat,
            first.provider_fee_msat,
            first.state
        ),
        (5_000, Some(1_000), Some(4_000), State::Done)
    );
    assert!(first.took.is_some());
    let received: Vec<_> = stats
        .events
        .iter()
        .filter(|e| e.flow == Flow::Received)
        .collect();
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(received[0].amount_msat, 1_000_000);

    // Between two hubs only.
    assert!(phone.move_offers(hubs.url(0), hubs.url(0), None).is_err());
}

#[test]
fn a_code_at_a_hub_holding_nothing_is_paid_through_a_swap_whatever_its_fee() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    // A fee of 200 and 1%: far above the usual 1% and 100 sat on 50.
    let dear = Config {
        fee: Fee {
            base: Msat::sats(200),
            ppm: 10_000,
        },
        ..TERMS
    };
    let _swaps = Swaps::start(&hubs, 0x51, dear);
    // Bob at the second hub only, where the phone holds nothing.
    let dir = hubs.dir.path().join("bob").display().to_string();
    let bob = Wallet::create(dir, Network::Regtest, 0, None).unwrap();
    bob.add_hub(hubs.url(1)).unwrap();
    let asked = bob.payment_code(Some(50_000)).unwrap().qr;

    // Quoted with the swap bringing it there first, its fee said.
    // Its announcement may take a moment to come.
    let mut quote = phone.pay_quote(asked.clone(), None);
    for _ in 0..50 {
        if quote.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        quote = phone.pay_quote(asked.clone(), None);
    }
    let quote = quote.unwrap();
    assert_eq!(quote.swap_from.as_deref(), Some(hubs.url(0).as_str()));
    assert_eq!(quote.hub, hubs.url(1));
    assert!(
        quote.swap_fee_msat > licash_mobile::usual_fee_msat(quote.swapped_msat),
        "{quote:?}"
    );
    // Paid once the swap is done, the owner agreeing.
    let mut paid = phone.pay(asked.clone(), None, None, None);
    for _ in 0..100 {
        if paid.is_ok() {
            break;
        }
        phone.resume().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        paid = phone.pay(asked.clone(), None, None, None);
    }
    let paid = paid.unwrap();
    assert_eq!((paid.amount_msat, &paid.hub), (50_000, &hubs.url(1)));
}

#[test]
fn a_move_tries_the_next_provider_costing_no_more_if_one_fails_before_locking() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    let first = Swaps::start(&hubs, 0x51, TERMS);
    let dearer = Config {
        fee: Fee {
            base: Msat::sats(50),
            ppm: 10_000,
        },
        ..TERMS
    };
    let pricier = Swaps::start(&hubs, 0x52, dearer);
    let same = Swaps::start(&hubs, 0x53, TERMS);
    let found = offers(&hubs, &phone, Some(300_000), 3);
    let by = |swaps: &Swaps| {
        found
            .iter()
            .find(|o| o.provider == swaps.url())
            .unwrap()
            .clone()
    };
    let chosen = vec![by(&first), by(&pricier), by(&same)];
    assert!(chosen[1].fee_msat > chosen[0].fee_msat && chosen[2].fee_msat == chosen[0].fee_msat);

    // The first unreachable: nothing locked to it, so the next costing
    // no more is tried; the dearer one never.
    first.down.store(true, Ordering::SeqCst);
    let moved = phone.move_notes(chosen.clone()).unwrap();
    until_moved(&phone, &moved.id);
    match phone.details(Kind::Swap, moved.id.clone()).unwrap() {
        Details::Swap { provider, .. } => assert_eq!(provider, same.url()),
        other => panic!("{other:?}"),
    }
    assert_eq!((first.swaps(), pricier.swaps(), same.swaps()), (0, 0, 1));
    assert_eq!(held(&hubs, &phone, 1), 300_000);

    // None costing no more reachable: refused, nothing moved or locked.
    same.down.store(true, Ordering::SeqCst);
    let before = held(&hubs, &phone, 0);
    assert!(phone.move_notes(chosen).is_err());
    assert_eq!(held(&hubs, &phone, 0), before);
    assert_eq!(pricier.swaps(), 0);
    let history = phone.history().unwrap();
    assert_eq!(history.iter().filter(|a| a.kind == Kind::Swap).count(), 1);
}

#[test]
fn a_move_is_never_tried_again_once_its_notes_were_locked() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    let first = Swaps::start(&hubs, 0x51, TERMS);
    let next = Swaps::start(&hubs, 0x53, TERMS);
    let found = offers(&hubs, &phone, Some(300_000), 2);
    let by = |swaps: &Swaps| {
        found
            .iter()
            .find(|o| o.provider == swaps.url())
            .unwrap()
            .clone()
    };

    // The phone locks its notes first, then asks: refused once locked.
    first.refuse.store(true, Ordering::SeqCst);
    let moving = phone.move_notes(vec![by(&first), by(&next)]);
    assert_eq!(next.swaps(), 0, "{moving:?}");
    let history = phone.history().unwrap();
    let swaps: Vec<_> = history.iter().filter(|a| a.kind == Kind::Swap).collect();
    assert_eq!(swaps.len(), 1, "{history:?}");
    match phone.details(Kind::Swap, swaps[0].id.clone()).unwrap() {
        Details::Swap { provider, lock, .. } => {
            assert_eq!(provider, first.url());
            assert!(lock.is_some());
        }
        other => panic!("{other:?}"),
    }
    // Its notes stay locked until the lock expires: none at the other hub.
    assert_eq!(held(&hubs, &phone, 1), 0);
    assert!(held(&hubs, &phone, 0) < 1_000_000 - 300_000);
}

/// The quote of paying `request` through a provider, once one is found,
/// within 10 seconds.
/// Where payers reach a provider taking donations.
const DONATIONS: &str = "https://donate.test";

#[test]
fn a_phone_finds_its_static_donation_address_at_a_provider_taking_them() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    // No provider, then one taking no donations: no address.
    assert_eq!(phone.donation_address().unwrap(), None);
    let swapping = Swaps::start(&hubs, 0x51, TERMS);
    offers(&hubs, &phone, Some(300_000), 1);
    assert_eq!(phone.donation_address().unwrap(), None);

    let terms = licash_swaps::DonationTerms::default();
    let donating = Swaps::start_donating(&hubs, 0x53, TERMS, (Arc::new(Fake::new()), terms));
    let mut found = None;
    for _ in 0..50 {
        found = phone.donation_address().unwrap();
        if found.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let address = found.expect("a donation address");
    assert_eq!(address.provider, donating.url());
    assert_eq!(address.name.as_deref(), Some("provider 83"));
    let terms = licash_swaps::DonationTerms::default();
    assert_eq!(
        (
            address.fee_base_msat,
            address.fee_ppm,
            address.min_msat,
            address.max_msat
        ),
        (
            terms.fee.base.msat(),
            terms.fee.ppm,
            terms.min.msat(),
            terms.max.msat()
        )
    );
    // It holds 3,000 at the second hub.
    assert!(address.stocked, "{address:?}");
    // The code the phone shows, at the provider's public URL.
    let code: PaymentCode = phone.payment_code(None).unwrap().qr.parse().unwrap();
    let code = code.licash.unwrap().to_string();
    let (_, url) = bitcoin::bech32::decode(&address.lnurl).unwrap();
    assert_eq!(
        String::from_utf8(url).unwrap(),
        format!("{DONATIONS}/v1/lnurlp/{code}")
    );
    assert_eq!(address.lnurl, address.lnurl.to_uppercase());
    // Asked again: the same.
    assert_eq!(phone.donation_address().unwrap(), Some(address.clone()));
    assert!(address.reachable);

    // Shown, its provider is kept: a cheaper one found since, or the
    // phone started again, change nothing.
    assert!(phone.keep_donation_address("LNURL1OTHER".into()).is_err());
    phone.keep_donation_address(address.lnurl.clone()).unwrap();
    let free = licash_swaps::DonationTerms {
        fee: Fee {
            base: Msat::ZERO,
            ppm: 0,
        },
        ..terms
    };
    let cheaper = Swaps::start_donating(&hubs, 0x54, TERMS, (Arc::new(Fake::new()), free));
    // Found: each of the three swaps too.
    phone.refresh_providers().unwrap();
    offers(&hubs, &phone, Some(300_000), 3);
    assert_eq!(phone.donation_address().unwrap(), Some(address.clone()));
    drop(phone);
    let dir = hubs.dir.path().join("phone").display().to_string();
    let phone = Wallet::open(dir, None).unwrap();
    assert_eq!(phone.donation_address().unwrap(), Some(address.clone()));

    // Its provider gone: shown as kept, unheard, rather than another's.
    drop(donating);
    let shown = phone.donation_address().unwrap().unwrap();
    assert_eq!(
        (&shown.lnurl, &shown.provider),
        (&address.lnurl, &address.provider)
    );
    assert!(!shown.reachable && !shown.stocked, "{shown:?}");
    drop((swapping, cheaper));
}

#[test]
fn a_phone_shows_its_lightning_address_once_registered_and_resolved() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    // Where names are free: registered unasked.
    let terms = licash_swaps::DonationTerms {
        name_fee: Msat::ZERO,
        ..Default::default()
    };
    let donating = Swaps::start_naming(&hubs, 0x53, TERMS, (Arc::new(Fake::new()), terms));
    let mut found = None;
    for _ in 0..50 {
        found = phone.donation_address().unwrap();
        if found.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // Offered: an LNURL alone until shown, registered and resolved.
    let offered = found.expect("a donation address");
    assert_eq!(offered.address, None);
    let address = phone.keep_donation_address(offered.lnurl.clone()).unwrap();
    let address = address.expect("a Lightning Address");
    let code: PaymentCode = phone.payment_code(None).unwrap().qr.parse().unwrap();
    let name = licash_wallet::donation_name(&code.licash.unwrap());
    let domain = donating.url().trim_start_matches("http://").to_owned();
    assert_eq!(address, format!("{name}@{domain}"));
    // Paid as any Lightning Address: an invoice committing to what it says.
    let pay = phone.lnurl_pay(address.clone()).unwrap();
    assert!(pay.metadata.contains(&address), "{}", pay.metadata);
    let invoice = phone.lnurl_invoice(pay.clone(), pay.min_msat).unwrap();
    assert!(invoice.starts_with("lnbcrt"), "{invoice}");
    // Shown from then on, the QR code's LNURL as before; again once opened.
    let shown = phone.donation_address().unwrap().unwrap();
    assert_eq!(
        (&shown.lnurl, shown.address.as_ref()),
        (&offered.lnurl, Some(&address))
    );
    assert_eq!(
        phone.keep_donation_address(offered.lnurl.clone()).unwrap(),
        Some(address.clone())
    );
    drop(phone);
    let dir = hubs.dir.path().join("phone").display().to_string();
    let phone = Wallet::open(dir, None).unwrap();
    assert_eq!(
        phone.donation_address().unwrap().unwrap().address,
        Some(address.clone())
    );
    // Its provider unreachable: the address kept, registering again or not.
    donating.down.store(true, Ordering::SeqCst);
    let shown = phone.donation_address().unwrap().unwrap();
    assert!(!shown.reachable, "{shown:?}");
    assert_eq!(shown.address, Some(address.clone()));
    assert_eq!(
        phone.keep_donation_address(shown.lnurl).unwrap(),
        Some(address)
    );
}

/// Where a new name costs something, a phone never pays it unasked: its
/// Lightning Address is bought once asked, within what it was told, and
/// kept as one registered.
#[test]
fn a_phone_buys_its_lightning_address_only_when_asked() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    let terms = licash_swaps::DonationTerms {
        name_fee: Msat::sats(50),
        ..Default::default()
    };
    let donating = Swaps::start_naming(&hubs, 0x53, TERMS, (Arc::new(Fake::new()), terms));
    let mut found = None;
    for _ in 0..50 {
        found = phone.donation_address().unwrap();
        if found.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let offered = found.expect("a donation address");
    assert_eq!(offered.name_fee_msat, 50_000);
    let held = |phone: &Wallet| -> u64 {
        let holdings = phone.holdings().unwrap();
        holdings.iter().map(|h| h.available_msat).sum()
    };
    let before = held(&phone);
    // Shown: not registered, nothing paid.
    assert_eq!(
        phone.keep_donation_address(offered.lnurl.clone()).unwrap(),
        None
    );
    assert_eq!(held(&phone), before);
    // Asked, costing more than told: nothing paid.
    assert!(phone
        .buy_donation_address(offered.lnurl.clone(), 49_000)
        .is_err());
    assert_eq!(held(&phone), before);
    // Bought: the fee and the hub's paid once.
    let address = phone
        .buy_donation_address(offered.lnurl.clone(), 50_000)
        .unwrap();
    let code: PaymentCode = phone.payment_code(None).unwrap().qr.parse().unwrap();
    let name = licash_wallet::donation_name(&code.licash.unwrap());
    let domain = donating.url().trim_start_matches("http://").to_owned();
    assert_eq!(address, format!("{name}@{domain}"));
    let spent = before - held(&phone);
    assert!((50_000..55_000).contains(&spent), "{spent}");
    // Kept, and registered again unpaid once opened.
    assert_eq!(
        phone.donation_address().unwrap().unwrap().address,
        Some(address.clone())
    );
    drop(phone);
    let dir = hubs.dir.path().join("phone").display().to_string();
    let phone = Wallet::open(dir, None).unwrap();
    let shown = phone.donation_address().unwrap().unwrap();
    assert_eq!(
        phone.keep_donation_address(shown.lnurl).unwrap(),
        Some(address)
    );
    assert_eq!(before - held(&phone), spent);
}

#[test]
fn a_lightning_address_payers_cannot_reach_is_never_shown() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    let terms = licash_swaps::DonationTerms::default();
    // Served at `donate.test`, which payers do not reach.
    let _donating = Swaps::start_donating(&hubs, 0x53, TERMS, (Arc::new(Fake::new()), terms));
    let mut found = None;
    for _ in 0..50 {
        found = phone.donation_address().unwrap();
        if found.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let offered = found.expect("a donation address");
    assert_eq!(
        phone.keep_donation_address(offered.lnurl.clone()).unwrap(),
        None
    );
    assert_eq!(phone.donation_address().unwrap().unwrap().address, None);
}

#[test]
fn a_phone_asks_the_providers_kept_ahead_of_a_quote() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    // None kept: none asked.
    assert_eq!(phone.warm_providers().unwrap(), 0);
    let url = phone.hubs().unwrap()[0].url.clone();
    // Nobody asked: no ways known, none made up.
    assert_eq!(phone.hub_ways(url.clone()).unwrap(), None);
    assert!(matches!(
        phone.hub_ways("https://unknown.test".into()),
        Err(licash_mobile::LicashError::UnknownHub { .. })
    ));
    let swapping = Swaps::start(&hubs, 0x51, TERMS);
    // Once kept, each asked: its announcement may take a moment to come.
    let mut asked = 0;
    for _ in 0..50 {
        phone.refresh_providers().unwrap();
        asked = phone.warm_providers().unwrap();
        if asked > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(asked, 1);
    // What it said, read back asking nothing.
    let ways = phone
        .hub_ways(url)
        .unwrap()
        .expect("ways of a hub it lists");
    assert_eq!(ways.amount_msat, 100_000_000);
    // Gone, still announced: asked, not answering.
    drop(swapping);
    assert_eq!(phone.warm_providers().unwrap(), 0);
}

fn via_quote(phone: &Wallet, request: &str) -> InvoiceQuote {
    let mut last = None;
    for _ in 0..50 {
        match phone.invoice_quote(request.to_owned()) {
            Ok(quote) => return quote,
            other => last = Some(other),
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("{last:?}");
}

#[test]
fn a_phone_pays_an_invoice_through_a_provider_when_no_hub_pays_it() {
    let hubs = Hubs::start();
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    // A fee of 2 and 1%, its routes ending 18 blocks before the lock does.
    let lightning = swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 10_000,
        },
        max: Msat::sats(2_000),
        slack: licash_swaps::MIN_SLACK,
        notes: Vec::new(),
    };
    let swaps = Swaps::start_paying(&hubs, 0x52, TERMS, (node.clone(), lightning));
    let phone = hubs.phone(1_000);
    let preimage = [7; 32];
    let request = node.invoice(100_000, lock_hash(&preimage), 6, Outcome::Pay(preimage));

    // No hub of the phone's has a gateway: the provider pays it, for its
    // fee of 3 and the hub's 1 on the lock and 1 on the split of the change
    // before it, from notes at the first hub.
    let quote = via_quote(&phone, &request);
    let provider = quote.provider.clone();
    assert_eq!(
        (quote.hub.clone(), quote.amount_msat),
        (hubs.url(0), 100_000)
    );
    assert_eq!(provider.url, swaps.url());
    assert_eq!(provider.name.as_deref(), Some("provider 82"));
    assert_eq!((provider.fee_msat, provider.lock_fee_msat), (3_000, 2_000));
    assert_eq!(quote.fee_msat, provider.fee_msat + provider.lock_fee_msat);
    assert!(provider.refund_blocks > 6 + 18, "{provider:?}");
    let offers = phone.invoice_offers(request.clone()).unwrap();
    assert_eq!(offers, vec![quote.clone()]);

    let paying = phone
        .pay_invoice_via(
            request.clone(),
            quote.hub.clone(),
            provider.url.clone(),
            provider.fee_msat,
            provider.lock_fee_msat,
        )
        .unwrap();
    assert_eq!(
        (paying.kind, paying.state, paying.amount_msat),
        (Kind::Lightning, State::Pending, 100_000)
    );
    // Paid by the provider's node, which claims the lock with the preimage.
    let mut paid = None;
    for _ in 0..50 {
        phone.resume().unwrap();
        let history = phone.history().unwrap();
        paid = history.into_iter().find(|a| a.id == paying.id);
        if paid.as_ref().is_some_and(|a| a.state == State::Done) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let paid = paid.unwrap();
    assert_eq!(
        (paid.state, paid.amount_msat),
        (State::Done, 100_000),
        "{paid:?}"
    );
    assert_eq!(node.sent().len(), 1);
    match phone.details(Kind::Lightning, paid.id.clone()).unwrap() {
        Details::Lightning {
            hub,
            invoice,
            preimage: got,
            failure,
            provider: through,
            expiry,
            refund_blocks,
        } => {
            assert_eq!((hub, invoice), (hubs.url(0), request.clone()));
            assert_eq!(got, Some(hex::encode(preimage)));
            assert_eq!((failure, through), (None, swaps.url()));
            assert!(expiry.is_some());
            // Paid: nothing waits to come back.
            assert_eq!(refund_blocks, None);
        }
        other => panic!("{other:?}"),
    }
    // Paid through the provider: not again through it, nor anyone else.
    let (fee, lock_fee) = (provider.fee_msat, provider.lock_fee_msat);
    let again = phone.pay_invoice_via(request, quote.hub, provider.url, fee, lock_fee);
    assert_eq!(again.unwrap().id, paid.id);
}

#[test]
fn an_invoice_under_way_is_out_of_the_balance_from_the_start() {
    let hubs = Hubs::start();
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    let lightning = swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 10_000,
        },
        max: Msat::sats(2_000),
        slack: licash_swaps::MIN_SLACK,
        notes: Vec::new(),
    };
    let _swaps = Swaps::start_paying(&hubs, 0x52, TERMS, (node.clone(), lightning));
    let phone = hubs.phone(1_000);
    let total = |phone: &Wallet| {
        let b = phone.balance().unwrap();
        b.notes_msat + b.notes_pending_msat
    };
    assert_eq!(total(&phone), 1_000_000);
    // In flight at the provider's node until resolved.
    let request = node.invoice(100_000, lock_hash(&[7; 32]), 6, Outcome::Hang);
    let quote = via_quote(&phone, &request);
    let provider = quote.provider.clone();
    let paying = phone
        .pay_invoice_via(
            request,
            quote.hub.clone(),
            provider.url,
            provider.fee_msat,
            provider.lock_fee_msat,
        )
        .unwrap();
    assert_eq!(paying.state, State::Pending);
    // The 100 and its fees of 5 gone at once, the change alone pending.
    assert_eq!(total(&phone), 1_000_000 - 105_000);
}

#[test]
fn a_provider_asking_more_than_usual_is_offered_and_paid_if_agreed() {
    let hubs = Hubs::start();
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    // A fee of 500 on 100 sat: far above the usual 1% and 100 sat.
    let lightning = swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(500),
            ppm: 0,
        },
        max: Msat::sats(2_000),
        slack: licash_swaps::MIN_SLACK,
        notes: Vec::new(),
    };
    let swaps = Swaps::start_paying(&hubs, 0x52, TERMS, (node.clone(), lightning));
    let phone = hubs.phone(1_000);
    let preimage = [7; 32];
    let request = node.invoice(100_000, lock_hash(&preimage), 6, Outcome::Pay(preimage));

    // Offered all the same, its fee said: the owner's to pay or not.
    let quote = via_quote(&phone, &request);
    let provider = quote.provider.clone();
    assert_eq!(provider.url, swaps.url());
    assert_eq!(provider.fee_msat, 500_000);
    assert!(provider.fee_msat > licash_mobile::usual_fee_msat(quote.amount_msat));
    let paying = phone
        .pay_invoice_via(
            request,
            quote.hub,
            provider.url,
            provider.fee_msat,
            provider.lock_fee_msat,
        )
        .unwrap();
    assert_eq!(
        (paying.kind, paying.amount_msat),
        (Kind::Lightning, 100_000)
    );
}

#[test]
fn an_invoice_is_paid_through_the_next_provider_if_one_fails_before_locking() {
    let hubs = Hubs::start();
    let lightning = |node: &Fake| swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 10_000,
        },
        max: Msat::sats(2_000),
        slack: licash_swaps::MIN_SLACK,
        notes: Vec::new(),
    };
    let (one, two) = (Arc::new(Fake::new()), Arc::new(Fake::new()));
    one.tip(3, [0; 32]);
    two.tip(3, [0; 32]);
    let first = Swaps::start_paying(&hubs, 0x52, TERMS, (one.clone(), lightning(&one)));
    let next = Swaps::start_paying(&hubs, 0x56, TERMS, (two.clone(), lightning(&two)));
    let phone = hubs.phone(1_000);
    let preimage = [7; 32];
    let request = one.invoice(100_000, lock_hash(&preimage), 6, Outcome::Pay(preimage));
    let mut offers = Vec::new();
    for _ in 0..50 {
        offers = phone.invoice_offers(request.clone()).unwrap_or_default();
        if offers.len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(offers.len(), 2, "{offers:?}");
    let chosen = offers
        .iter()
        .find(|o| o.provider.url == first.url())
        .unwrap();

    // Quoted from the terms kept; the chosen one unreachable when paid:
    // nothing locked to it, so the other, costing no more, pays it.
    first.down.store(true, Ordering::SeqCst);
    let (provider, fees) = (
        &chosen.provider,
        (chosen.provider.fee_msat, chosen.provider.lock_fee_msat),
    );
    let paying = phone.pay_invoice_via_address(
        request.clone(),
        chosen.hub.clone(),
        provider.url.clone(),
        fees.0,
        fees.1,
        Some("Alice@Example.com".into()),
    );
    let paying = paying.unwrap();
    match phone.details(Kind::Lightning, paying.id.clone()).unwrap() {
        Details::Lightning { provider, .. } => assert_eq!(provider, next.url()),
        other => panic!("{other:?}"),
    }
    let locks = phone.history().unwrap();
    let paid: Vec<_> = locks.iter().filter(|a| a.kind == Kind::Lightning).collect();
    assert_eq!(paid.len(), 1);
    // The address it was asked of is kept through the next provider.
    assert_eq!(paid[0].to.as_deref(), Some("alice@example.com"));
    // The market was told the first declined before anything was locked,
    // and not the one that paid.
    let declined = |url: &str| -> i64 {
        let files = std::fs::read_dir(hubs.dir.path().join("phone")).unwrap();
        let mut found = None;
        for file in files.map(|f| f.unwrap().path()) {
            let Ok(db) = rusqlite::Connection::open(&file) else {
                continue;
            };
            let asked = db.query_row(
                "SELECT declined_streak FROM market_records WHERE kind = 'invoice' AND provider = ?1",
                [url],
                |r| r.get::<_, i64>(0),
            );
            if let Ok(streak) = asked {
                found = Some(streak);
            }
        }
        found.unwrap_or(0)
    };
    assert_eq!(declined(&first.url()), 1);
    assert_eq!(declined(&next.url()), 0);
}

#[test]
fn a_phone_is_paid_over_lightning_through_a_provider_when_no_hub_takes_it() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    // No hub of the phone's has a gateway, nor a provider: none made.
    assert!(!phone.provider_takes_lightning().unwrap());
    assert!(phone.ask_invoice_for(500_000, None).is_err());
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    let terms = licash_swaps::ReceiveTerms::default();
    let swaps = Swaps::start_receiving(&hubs, 0x55, TERMS, (node.clone(), terms));
    let mut takes = false;
    for _ in 0..50 {
        phone.refresh_providers().unwrap();
        takes = phone.provider_takes_lightning().unwrap();
        if takes {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(takes);
    // At the second hub, where it holds 3,000: the payer asked 500, the
    // provider's 2 and 0.5% of what it pays in it, to the msat.
    let before = held(&hubs, &phone, 1);
    let invoice = phone
        .ask_invoice_for(500_000, Some("Lunch".into()))
        .unwrap();
    assert_eq!(invoice.hub, hubs.url(1));
    assert_eq!(
        (invoice.amount_msat, invoice.asks_msat),
        (495_522, Some(500_000)),
        "{invoice:?}"
    );
    assert_eq!(invoice.state, State::Pending);
    // Payable for the day its invoice lasts: the app kept at work meanwhile.
    let until = phone.payable_until().unwrap().unwrap();
    let now = licash_store::now();
    let day = licash_swaps::RECEIVE_EXPIRY as i64;
    assert!(
        until > now + day - 600 && until <= now + day,
        "{until} at {now}"
    );
    let hash: [u8; 32] = hex::decode(&invoice.hash).unwrap().try_into().unwrap();
    let cltv = node.held_cltv(hash).unwrap() as u32;
    node.pay_held(hash, 3 + cltv);
    // Locked to the phone once paid, claimed, and settled.
    let mut followed = None;
    for _ in 0..50 {
        let now = phone.follow_invoice(invoice.hash.clone()).unwrap();
        let done = now.state == State::Done;
        followed = Some(now);
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let followed = followed.unwrap();
    assert_eq!(followed.state, State::Done, "{followed:?}");
    assert_eq!(held(&hubs, &phone, 1), before + 495_522);
    assert_eq!(phone.payable_until().unwrap(), None);
    for _ in 0..50 {
        if node.held(hash).unwrap().0 == licash_lightning::HeldState::Settled {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(
        node.held(hash),
        Some((licash_lightning::HeldState::Settled, 500_000))
    );
    let history = phone.history().unwrap();
    let line = history.iter().find(|a| a.id == invoice.hash).unwrap();
    assert_eq!(
        (line.kind, line.memo.as_deref()),
        (Kind::Invoice, Some("Lunch"))
    );
    drop(swaps);
}

#[test]
fn a_phone_is_paid_over_lightning_at_an_extra_code_through_a_provider() {
    let hubs = Hubs::start();
    let phone = hubs.phone(1_000);
    let code = phone.add_code("Shop".into()).unwrap();
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    let terms = licash_swaps::ReceiveTerms::default();
    let swaps = Swaps::start_receiving(&hubs, 0x56, TERMS, (node.clone(), terms));
    for _ in 0..50 {
        phone.refresh_providers().unwrap();
        if phone.provider_takes_lightning().unwrap() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(phone.ask_code_invoice_for(9, 500_000, None).is_err());
    let before = held(&hubs, &phone, 1);
    let invoice = phone
        .ask_code_invoice_for(code.index, 500_000, Some("Lunch".into()))
        .unwrap();
    assert_eq!(
        (invoice.amount_msat, invoice.asks_msat),
        (495_522, Some(500_000))
    );
    let hash: [u8; 32] = hex::decode(&invoice.hash).unwrap().try_into().unwrap();
    let cltv = node.held_cltv(hash).unwrap() as u32;
    node.pay_held(hash, 3 + cltv);
    let mut followed = None;
    for _ in 0..50 {
        let now = phone
            .follow_code_invoice(code.index, invoice.hash.clone())
            .unwrap();
        let done = now.state == State::Done;
        followed = Some(now);
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let followed = followed.unwrap();
    assert_eq!(followed.state, State::Done, "{followed:?}");
    // The code's, not the wallet's own, until it is collected.
    assert!(phone.follow_invoice(invoice.hash.clone()).is_err());
    assert_eq!(held(&hubs, &phone, 1), before);
    let at = phone.codes().unwrap().remove(0);
    assert_eq!((at.received_msat, at.payments), (495_522, 1));
    phone.collect().unwrap();
    let after = held(&hubs, &phone, 1);
    assert!(
        after > before && after < before + 495_522,
        "{before} {after}"
    );
    drop(swaps);
}

/// Bitcoin as no light client tells it: the wallets here have no coins.
struct NoBlocks;

impl ChainSource for NoBlocks {
    fn height(&self) -> Result<u32, ChainError> {
        Ok(0)
    }
    fn hash(&self, _: u32) -> Result<Vec<u8>, ChainError> {
        Err(failed())
    }
    fn time(&self, _: u32) -> Result<i64, ChainError> {
        Err(failed())
    }
    fn header(&self, _: u32) -> Result<Vec<u8>, ChainError> {
        Err(failed())
    }
    fn filter(&self, _: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        Err(failed())
    }
    fn block(&self, _: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        Err(failed())
    }
    fn broadcast(&self, _: Vec<u8>) -> Result<(), ChainError> {
        Err(failed())
    }
    fn unconfirmed(&self, _: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        Ok(Vec::new())
    }
}

fn failed() -> ChainError {
    ChainError::Failed {
        reason: "no light client".into(),
    }
}

/// A bridge for its owner alone at hub `i`, paid over Lightning through
/// the provider at `via`, serving Lightning Addresses, its rounds every
/// 100 ms: its URL and pairing code, once it knows its provider's terms.
fn bridged(hubs: &Hubs, i: usize, via: String) -> (String, String) {
    let (url, pairing, _) = bridge_at(hubs, i, Some(via), false, 0x60);
    (url, pairing)
}

/// A bridge at hub `i` of the wallet of `seed`, open to anyone or for its
/// owner alone, paid over Lightning through the provider at `via` if any:
/// its URL, pairing code and Nostr secret, once it answers.
fn bridge_at(
    hubs: &Hubs,
    i: usize,
    via: Option<String>,
    open: bool,
    seed: u8,
) -> (String, String, [u8; 32]) {
    let path = hubs.dir.path().join(format!("bridge-{seed}.sqlite"));
    let hub = hubs.url(i);
    let (url, pairing, bridge) = hubs.runtime.block_on(async move {
        let wallet = licash_wallet::Wallet::create(
            &path,
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            Http::new(None).unwrap(),
        )
        .unwrap();
        wallet.add_hub(&hub).await.unwrap();
        let pairing = licash_bridge::Bridge::init(&wallet).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let config = licash_bridge::Config {
            hub,
            via,
            open,
            relays: vec!["ws://127.0.0.1:1".into()],
            public_urls: vec![url.clone()],
            ..licash_bridge::Config::default()
        };
        let bridge = Arc::new(licash_bridge::Bridge::open(wallet, config).unwrap());
        let every = Duration::from_millis(100);
        tokio::spawn(licash_bridge::rounds(bridge.clone(), every));
        let served = bridge.clone();
        tokio::spawn(async move {
            axum::serve(listener, licash_bridge::router(served))
                .await
                .unwrap()
        });
        (url, pairing, bridge)
    });
    for _ in 0..100 {
        if bridge.info().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let secret = bridge.keys().secret_key().to_secret_bytes();
    (url, pairing, secret)
}

#[test]
fn a_phone_finds_the_open_bridges_announced_those_at_its_hubs_first() {
    use licash_nostr::{Announcement, Announcer, Role};
    let hubs = Hubs::start();
    let relays = hubs.relays();
    let announce = |secret: [u8; 32], url: &str, name: &str| {
        let announcement = Announcement {
            urls: vec![url.into()],
            network: "regtest".into(),
            name: Some(name.into()),
        };
        hubs.runtime.block_on(async {
            let announcer = Announcer::new(&secret, Role::Bridge, &relays, &Route::Direct);
            let sent = announcer.await.unwrap().announce(&announcement).await;
            assert_eq!(sent.unwrap(), 1);
        })
    };
    // A phone at the first hub alone, which names the relay.
    let dir = hubs.dir.path().join("finder").display().to_string();
    let phone = Wallet::create(dir, Network::Regtest, 0, None).unwrap();
    phone.add_hub(hubs.url(0)).unwrap();
    assert_eq!(phone.find_bridges(Vec::new()).unwrap(), []);

    // Bridges answer only once paid over Lightning through a provider.
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    let terms = licash_swaps::ReceiveTerms::default();
    let swaps = Swaps::start_receiving(&hubs, 0x55, TERMS, (node, terms));
    let via = || Some(swaps.url());
    // Open at her hub, then, a second later, open at the other hub: the
    // newest announced comes first, but for those at her hubs.
    let (at_hers, _, secret) = bridge_at(&hubs, 0, via(), true, 0x62);
    announce(secret, &at_hers, "at hers");
    std::thread::sleep(Duration::from_millis(1100));
    let (elsewhere, _, secret) = bridge_at(&hubs, 1, via(), true, 0x61);
    announce(secret, &elsewhere, "elsewhere");
    // For its owner alone, another key announcing one's URL, and one of
    // plain HTTP across a network, never asked: none found.
    let (owned, _, secret) = bridge_at(&hubs, 0, via(), false, 0x63);
    announce(secret, &owned, "owned");
    announce([3; 32], &elsewhere, "not it");
    announce([4; 32], "http://192.0.2.1:9", "plain");

    let started = std::time::Instant::now();
    let found = phone.find_bridges(Vec::new()).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "a plain HTTP one asked"
    );
    let shown: Vec<_> = (found.iter())
        .map(|f| (f.url.as_str(), f.name.as_deref(), f.trusted_hub))
        .collect();
    assert_eq!(
        shown,
        [
            (at_hers.as_str(), Some("at hers"), true),
            (elsewhere.as_str(), Some("elsewhere"), false),
        ],
        "{found:?}"
    );
    assert_eq!(found[0].hub, hubs.url(0));
    assert!(found[0].addresses);
    // Not added by finding it; once added, found no more.
    assert_eq!(phone.bridges().unwrap(), []);
    // Chosen by the wallet: the one at her hub, with no account elsewhere.
    let added = phone.adopt_bridge(Vec::new()).unwrap();
    assert_eq!(added.url, at_hers);
    assert!(added.open);
    // Kept, never moved: the one at the other hub is not taken instead.
    assert_eq!(phone.adopt_bridge(Vec::new()).unwrap(), added);
    assert_eq!(phone.bridges().unwrap(), vec![added.clone()]);
    let found = phone.find_bridges(Vec::new()).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].url, elsewhere);

    // A phone at no hub, given no relay: nowhere to look.
    let dir = hubs.dir.path().join("lost").display().to_string();
    let lost = Wallet::create(dir, Network::Regtest, 0, None).unwrap();
    assert!(invalid(lost.find_bridges(Vec::new())).contains("no relays to find bridges on"));
}

#[test]
fn a_phone_tops_up_a_bridge_connects_apps_and_takes_its_notes_back_to_claim() {
    let hubs = Hubs::start();
    let alice = hubs.phone(100);
    // Notes at the second hub too, the bridge's.
    let code: PaymentCode = alice.payment_code(None).unwrap().qr.parse().unwrap();
    let paid = hubs.pay(1, &code.licash.unwrap().address, 2_000);
    alice
        .receive(serde_json::to_string(&paid).unwrap(), false)
        .unwrap();
    let node = Arc::new(Fake::new());
    node.tip(3, [0; 32]);
    let terms = licash_swaps::ReceiveTerms::default();
    let swaps = Swaps::start_receiving(&hubs, 0x55, TERMS, (node, terms));
    let (url, pairing) = bridged(&hubs, 1, swaps.url());
    // Its owner's alone: not without the pairing code.
    assert!(alice.add_bridge(url.clone(), None, true).is_err());
    let added = alice.add_bridge(url.clone(), Some(pairing), true).unwrap();
    assert_eq!(
        (added.open, added.addresses, added.rules),
        (false, true, None)
    );
    assert_eq!(added.hub, hubs.url(1));
    assert_eq!(alice.bridges().unwrap(), vec![added]);
    // Given a Lightning Address at once, named at random: two words and two
    // digits.
    let host = url.strip_prefix("http://").unwrap();
    let given = alice.bridge_account(url.clone()).unwrap().lightning_address;
    let given = given.expect("a Lightning Address given as the bridge was added");
    let name = given.strip_suffix(&format!("@{host}")).unwrap();
    let parts: Vec<&str> = name.split('-').collect();
    assert!(
        parts.len() == 3 && parts[2].len() == 2 && parts[2].parse::<u8>().is_ok(),
        "{given}"
    );

    // By hand, in notes at its hub: credited whole, the hub's fee on top.
    let before = held(&hubs, &alice, 1);
    let topped = alice.top_up_bridge(url.clone(), 300_000, None).unwrap();
    assert_eq!((topped.credits_msat, topped.error), (Some(300_000), None));
    let balance = |alice: &Wallet| alice.bridge_account(url.clone()).unwrap().balance_msat;
    assert_eq!(balance(&alice), 300_000);
    assert_eq!(held(&hubs, &alice, 1), before - 301_000);

    // By the rules: below 1000, up to 1000, 500 a day, 300 of it spent.
    let wrong = licash_mobile::TopUpRules {
        below_msat: 2_000_000,
        up_to_msat: 1_000_000,
        daily_msat: 500_000,
        max_fee_msat: None,
    };
    assert!(alice.set_bridge_rules(url.clone(), Some(wrong)).is_err());
    let rules = licash_mobile::TopUpRules {
        below_msat: 1_000_000,
        ..wrong
    };
    alice.set_bridge_rules(url.clone(), Some(rules)).unwrap();
    assert_eq!(alice.bridges().unwrap()[0].rules, Some(rules));
    let done = alice.top_up_bridges().unwrap();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(
        (done[0].credits_msat, &done[0].error),
        (Some(200_000), &None)
    );
    assert_eq!(balance(&alice), 500_000);
    assert!(alice.top_up_bridges().unwrap().is_empty());
    alice.set_bridge_rules(url.clone(), None).unwrap();

    // Back in notes, the hub's fee out of the account.
    let before = held(&hubs, &alice, 1);
    assert_eq!(
        alice.withdraw_bridge(url.clone(), 100_000).unwrap(),
        State::Done
    );
    assert_eq!(held(&hubs, &alice, 1), before + 100_000);
    assert_eq!(balance(&alice), 399_000);
    // What a payout of all of it pays exactly: no dust to donate of that.
    let account = alice.bridge_account(url.clone()).unwrap();
    let all = account.withdrawable_msat.expect("a bridge that says it");
    assert!(0 < all && all < 399_000, "{all}");
    assert_eq!(account.dust_msat, None);
    assert!(account.activity.iter().all(|a| !a.dust_donation));

    // An app, paying at most 100 a week; revoked.
    let terms = licash_mobile::AppTerms {
        name: "  Zapper ".into(),
        pay: true,
        receive: false,
        max_payment_msat: None,
        budget_msat: Some(100_000),
        period: licash_mobile::BudgetPeriod::Weekly,
        expires_at: None,
    };
    let refused = licash_mobile::AppTerms {
        pay: false,
        ..terms.clone()
    };
    assert!(invalid(alice.connect_app(url.clone(), refused)).contains("paid"));
    let connected = alice.connect_app(url.clone(), terms).unwrap();
    assert!(
        connected.uri.starts_with("nostr+walletconnect://"),
        "{}",
        connected.uri
    );
    let app = &connected.app;
    assert_eq!(
        (app.name.as_str(), app.pay, app.receive),
        ("Zapper", true, false)
    );
    assert_eq!(
        (app.budget_msat, app.period),
        (Some(100_000), Some(licash_mobile::BudgetPeriod::Weekly))
    );
    assert!(
        alice
            .revoke_app(url.clone(), app.key.clone())
            .unwrap()
            .revoked
    );

    // An app that pays, asking for no budget, gets 10,000 sat a week.
    let plain = licash_mobile::AppTerms {
        name: "Plain".into(),
        pay: true,
        receive: false,
        max_payment_msat: None,
        budget_msat: None,
        period: licash_mobile::BudgetPeriod::Never,
        expires_at: None,
    };
    let plain = alice.connect_app(url.clone(), plain).unwrap().app;
    assert_eq!(
        (plain.budget_msat, plain.period),
        (Some(10_000_000), Some(licash_mobile::BudgetPeriod::Weekly))
    );

    // Its Lightning Address, named and cleared; kept as the bridge is added
    // again.
    let named = alice
        .bridge_address(url.clone(), Some("Alice".into()))
        .unwrap();
    assert_eq!(named.lightning_address, Some(format!("alice@{host}")));
    alice.add_bridge(url.clone(), None, true).unwrap();
    let kept = alice.bridge_account(url.clone()).unwrap().lightning_address;
    assert_eq!(kept, Some(format!("alice@{host}")));
    let cleared = alice.bridge_address(url.clone(), None).unwrap();
    assert_eq!(cleared.lightning_address, None);

    // Its zap key, set as hex or an npub and shown as an npub; a key refused,
    // blank or not, leaves it as it was; then cleared.
    let npub = "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6";
    let hex = "3bf0c63fcb93463407af97a5e5ee64fa883d107ef9e558472c4eb9aaaefa459d";
    assert_eq!(cleared.zap_key, None);
    let by_hex = alice.bridge_zap_key(url.clone(), Some(hex.into())).unwrap();
    assert_eq!(by_hex.zap_key.as_deref(), Some(npub));
    let by_npub = alice
        .bridge_zap_key(url.clone(), Some(format!(" {npub} ")))
        .unwrap();
    assert_eq!(by_npub.zap_key.as_deref(), Some(npub));
    for refused in ["npub1nothing", "", "  "] {
        assert!(
            alice
                .bridge_zap_key(url.clone(), Some(refused.into()))
                .is_err(),
            "{refused:?}"
        );
    }
    let kept = alice.bridge_account(url.clone()).unwrap().zap_key;
    assert_eq!(kept.as_deref(), Some(npub));
    let unzapped = alice.bridge_zap_key(url.clone(), None).unwrap();
    assert_eq!(unzapped.zap_key, None);

    // Frozen for good, its notes the phone's to claim; nothing paid out
    // from then on, until discarded and unfrozen.
    let exported = alice.export_bridge(url.clone()).unwrap();
    assert!(exported.imported.amount_msat >= 399_000, "{exported:?}");
    let imported = alice.imported_notes().unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].amount_msat, exported.imported.amount_msat);
    assert_eq!((imported[0].claimed, imported[0].dropped), (0, 0));
    let again = alice.import_notes(exported.export.clone()).unwrap();
    assert_eq!(again.known, exported.imported.added);
    assert!(invalid(alice.import_notes("zz".into())).contains("export"));
    assert!(alice.top_up_bridge(url.clone(), 10_000, None).is_err());
    let source = exported.imported.source.clone();
    assert_eq!(
        alice.discard_imported(source).unwrap(),
        exported.imported.added
    );
    assert!(alice.imported_notes().unwrap().is_empty());
}

fn invalid(result: Result<impl std::fmt::Debug, licash_mobile::LicashError>) -> String {
    match result {
        Err(licash_mobile::LicashError::Invalid { reason }) => reason,
        other => panic!("not refused as invalid: {other:?}"),
    }
}
