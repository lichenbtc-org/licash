//! The observatory against a fake hub and provider on loopback: probed,
//! their terms kept, and shown on the page and in the JSON API.

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{body::Body, http::Request, routing::get, Json, Router};
use http_body_util::BodyExt;
use licash_nostr::Route;
use licash_observatory::{
    budget::{self, Budget, Kind},
    market::{Pool, Way},
    mover::{Mover, Moving, Skipped},
    observer::{self, Watching},
    probe::Dialer,
    store::{self, Action, Outcome, Role, Service, Store},
    view::{self, Range, Records},
    web::{self, App},
};
use licash_wallet::Msat;
use serde_json::{json, Value};
use tower::ServiceExt;

/// A valid point: the generator, compressed.
const G: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
const HUB_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const PROVIDER_KEY: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn address() -> String {
    format!("{G}{G}{G}")
}

fn hub_info() -> Value {
    json!({
        "keysets": [],
        "address": address(),
        "fees": {
            "spend": {"base_msat": 1000, "ppm": 100},
            "lock": {"base_msat": 1000, "ppm": 100},
            "refund": {"base_msat": 1000, "ppm": 0},
            "output_msat": 100
        },
        "locks": null,
        "lightning": {
            "node": "02aa", "pay": {"base_msat": 2000, "ppm": 1000},
            "receive": {"base_msat": 1000, "ppm": 100}, "pay_slack": 40,
            "max_pay_msat": 1000000000, "min_receive_msat": 100000, "max_receive_msat": 500000000
        },
        "deposits": {
            "fee": {"base_msat": 300000, "ppm": 0}, "min": 10000, "max": 1000000,
            "depth": 1, "window": 144, "timeout": 1008
        },
        "nostr": HUB_KEY
    })
}

fn provider_info() -> Value {
    json!({
        "address": address(),
        "fee": {"base_msat": 10000, "ppm": 1000},
        "min_msat": 1000000,
        "max_msat": 1000000000,
        "margin": 200,
        "hubs": [{"address": address(), "max_msat": 250000000}],
        "nostr": PROVIDER_KEY,
        "chain": {"fee": {"base_msat": 100000, "ppm": 1000}, "miner": 400, "rate": 2000,
                  "min": 10000, "max": 500000, "margin": 72}
    })
}

/// A service on loopback answering `/health` and its info at `path`.
async fn serve(path: &'static str, info: Value) -> String {
    let router = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route(path, get(move || async move { Json(info) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{at}")
}

/// An address nothing answers at.
async fn closed() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{at}")
}

fn announced(id: &str, role: Role, urls: Vec<String>) -> Service {
    let now = store::now();
    Service {
        id: id.into(),
        role,
        key: Some(id.into()),
        name: None,
        urls,
        first_seen: now,
        last_seen: now,
    }
}

struct World {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    hub: String,
    provider: String,
}

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("observatory.sqlite")).unwrap());
    let hub = serve(licash_api::INFO, hub_info()).await;
    let provider = serve(licash_api::swaps::SWAPS_INFO, provider_info()).await;
    let down = closed().await;
    store
        .seen(&announced(HUB_KEY, Role::Hub, vec![hub.clone(), down]))
        .unwrap();
    store
        .seen(&announced(
            PROVIDER_KEY,
            Role::Provider,
            vec![provider.clone()],
        ))
        .unwrap();
    World {
        _dir: dir,
        store,
        hub,
        provider,
    }
}

fn watching() -> Watching {
    Watching {
        network: "regtest".into(),
        relays: Vec::new(),
        route: Route::Direct,
        dialer: Dialer::direct_reaching(true),
        hubs: Vec::new(),
        providers: Vec::new(),
        probe_every: Duration::from_millis(20),
        discover_every: Duration::from_secs(600),
        timeout: Duration::from_secs(5),
        max_probes: 5_000_000,
    }
}

fn view(store: &Store, budget: Option<Budget>) -> view::View {
    let now = store::now();
    let records = Records::read(store, now, Range::Week).unwrap();
    view::compute(
        records,
        view::Context {
            network: "regtest".into(),
            tor: false,
            now,
            range: Range::Week,
            fresh: 60_000,
            budget,
        },
    )
}

#[tokio::test]
async fn a_round_probes_every_url_and_keeps_the_terms() {
    let w = world().await;
    for _ in 0..3 {
        observer::round(w.store.clone(), watching()).await;
    }
    let probes = w.store.probes_since(0).unwrap();
    assert_eq!(
        probes.len(),
        9,
        "two URLs of the hub and one of the provider, 3 times"
    );
    let answered = probes.iter().filter(|p| p.ok).count();
    assert_eq!(answered, 6);
    let failed = probes.iter().find(|p| !p.ok).unwrap();
    assert!(failed.open_ms.is_none() && failed.error.is_some());
    let ok = probes.iter().find(|p| p.ok).unwrap();
    assert!(ok.open_ms.is_some() && ok.rtt_ms.is_some() && ok.info_ms.is_some());
    // Terms are kept once while unchanged.
    assert_eq!(w.store.latest_terms().unwrap().len(), 2);

    let view = view(&w.store, None);
    let hub = &view.hubs[0];
    assert_eq!(hub.health.up, Some(true), "one URL answers");
    assert_eq!(hub.health.uptime, Some(0.5));
    assert_eq!(hub.health.probes, 6);
    assert_eq!(hub.health.urls.len(), 2);
    assert_eq!(
        hub.inbound,
        Msat::sats(250_000),
        "the provider moves into it"
    );
    let provider = &view.providers[0];
    assert_eq!(provider.health.uptime, Some(1.0));
    assert_eq!(
        provider.hubs,
        vec![(HUB_KEY.to_owned(), Msat::sats(250_000))]
    );

    // Ranked: the provider first by uptime.
    assert_eq!(view.boards.uptime[0].id, PROVIDER_KEY);
    assert_eq!(view.boards.uptime.len(), 2);
    assert_eq!(view.boards.latency.len(), 2);

    let fee = |what: &str| view.fees.iter().find(|f| f.what == what).unwrap().clone();
    // 1 sat + 100 ppm of 10,000 sat, and 100 msat for each of the two
    // notes made for others: the payee's and the change.
    assert_eq!(fee("Pay in Licash").median, Some(Msat::from_msat(2_200)));
    // 100 sat + 1,000 ppm of 10,000, and 400 for miners.
    assert_eq!(fee("Pay onchain").median, Some(Msat::sats(510)));
    assert_eq!(fee("Protect your notes").offered, 0);

    // Each service's terms sampled once, for their history.
    assert_eq!(w.store.samples_since(0, 1).unwrap().len(), 2);
    observer::round(w.store.clone(), watching()).await;
    assert_eq!(w.store.samples_since(0, 1).unwrap().len(), 2, "one a slot");
    let market = view.market(Msat::sats(10_000));
    let pay = market.way(Way::Pay).unwrap();
    assert_eq!(pay.series.len(), 48);
    assert_eq!(
        pay.series.last().unwrap().fee,
        Some(Msat::from_msat(2_200)),
        "the slot under way is what is said now"
    );
    // At one hub, taking nothing into it: its notes there move nobody's
    // value in. What it pays out onchain is liquidity out.
    assert_eq!(market.pool(Pool::Notes).unwrap().now, Msat::ZERO);
    assert_eq!(market.pool(Pool::Coins).unwrap().now, Msat::sats(500_000));
    assert_eq!(
        market.pool(Pool::Channels).unwrap().now,
        Msat::sats(1_000_000)
    );
    let _ = (&w.hub, &w.provider);
}

#[tokio::test]
async fn a_url_answering_for_another_key_is_not_the_service() {
    let w = world().await;
    let impostor = announced(
        "3333333333333333333333333333333333333333333333333333333333333333",
        Role::Hub,
        vec![w.hub.clone()],
    );
    let (probe, info) = observer::check(
        &Dialer::direct_reaching(true),
        &impostor,
        &w.hub,
        Duration::from_secs(5),
    )
    .await;
    assert!(!probe.ok);
    assert!(info.is_none());
    assert_eq!(
        probe.error.as_deref(),
        Some("info: not the service that announced it")
    );
}

/// An info larger than any service's is not taken as one, nor stored.
#[tokio::test]
async fn an_info_too_large_is_not_the_services() {
    let mut info = hub_info();
    info["padding"] = json!("x".repeat(observer::MAX_INFO));
    let url = serve(licash_api::INFO, info).await;
    let service = announced(HUB_KEY, Role::Hub, vec![url.clone()]);
    let dialer = Dialer::direct_reaching(true);
    let (probe, info) = observer::check(&dialer, &service, &url, Duration::from_secs(5)).await;
    assert!(!probe.ok && info.is_none());
    let error = probe.error.unwrap_or_default();
    assert!(error.contains("more than"), "{error}");
    // Its info as served, under the bound: the service's.
    let url = serve(licash_api::INFO, hub_info()).await;
    let (probe, _) = observer::check(&dialer, &service, &url, Duration::from_secs(5)).await;
    assert!(probe.ok, "{:?}", probe.error);
}

#[tokio::test]
async fn a_configured_service_is_watched_by_its_url() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let mut watching = watching();
    watching.hubs = vec!["http://hub.example/".into()];
    observer::discover(&store, &watching).await.unwrap();
    let services = store.services().unwrap();
    assert_eq!(services.len(), 1);
    assert_eq!(services[0].id, "http://hub.example");
    assert_eq!(services[0].key, None);
}

async fn get_page(app: Router, path: &str) -> (u16, String) {
    let response = app
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn action(kind: Kind, source: &str, outcome: Outcome, cost: u64) -> Action {
    Action {
        id: 0,
        kind: kind.key().into(),
        started: store::now() - 5_000,
        ended: None,
        source: Some(source.into()),
        target: Some(source.into()),
        via: None,
        amount: Msat::sats(1_000),
        quoted: Some(Msat::sats(cost)),
        cost: None,
        outcome,
        detail: None,
        swapped: None,
    }
}

#[tokio::test]
async fn the_pages_show_what_was_seen() {
    let w = world().await;
    observer::round(w.store.clone(), watching()).await;
    let started = action(Kind::Hub, HUB_KEY, Outcome::Running, 2);
    let id = w.store.action_started(&started).unwrap();
    w.store
        .action_ended(
            id,
            store::now(),
            Outcome::Done,
            Some(Msat::sats(2)),
            None,
            None,
        )
        .unwrap();
    let id = w.store.action_started(&started).unwrap();
    w.store
        .action_ended(
            id,
            store::now(),
            Outcome::Failed,
            Some(Msat::sats(1)),
            Some("the hub refused"),
            None,
        )
        .unwrap();
    let month = w.store.actions_since(0).unwrap();
    let budget = Budget::new(
        Msat::sats(10_000),
        &month,
        Some(Msat::sats(5_000)),
        &[(Kind::Hub, true, Some(store::now() + 600_000))],
    );
    assert_eq!(budget.spent, Msat::sats(3));
    assert_eq!(budget::spent(&month, Some(Kind::Hub)), Msat::sats(3));
    let app = Arc::new(App::new(
        w.store.clone(),
        "signet".into(),
        true,
        Duration::from_secs(60),
        Arc::new(Mutex::new(Some(budget))),
    ));
    let router = web::router(vec![app]);

    // One page: what can be done, liquidity, services, moves, reliability.
    let (status, page) = get_page(router.clone(), "/signet").await;
    assert_eq!(status, 200);
    assert!(page.contains("Test network"), "a test network is said");
    let sections = [
        "ways",
        "liquidity",
        "hubs",
        "providers",
        "measured",
        "reliability",
    ];
    let at: Vec<usize> = (sections.iter())
        .map(|s| page.find(&format!("<section id=\"{s}\"")).expect(s))
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "reliability last");
    assert!(page.contains("What you can do with 10,000 sat"));
    // Pay in Licash: 1 sat + 0.01% of 10,000, and 0.1 sat for each note made.
    assert!(page.contains("2.2 sat"), "the hub's fee at the amount");
    // Pay onchain: 100 sat + 0.10% of 10,000, and 400 for miners.
    assert!(page.contains("510 sat"));
    assert!(page.contains("Nobody offers it now"), "a way nobody offers");
    assert!(page.contains("1 of 1"), "the provider is up");
    assert!(page.contains("127.0.0.1"));
    assert!(page.contains("50%"), "half the moves succeeded");
    assert!(
        page.contains("5,000 sat held"),
        "the balance, in the budget"
    );
    assert!(page.contains("src=\"/assets/app.js\""), "its own script");
    assert!(!page.contains("https://"), "nothing loaded from elsewhere");

    // Another amount, chosen by its chip: fees for it.
    let (status, page) = get_page(router.clone(), "/signet?amount=100000&range=24h").await;
    assert_eq!(status, 200);
    assert!(page.contains("What you can do with 100,000 sat"));
    // Pay onchain: 100 sat + 0.10% of 100,000, and 400 for miners.
    assert!(page.contains("600 sat"), "Pay onchain at 100,000 sat");
    assert!(page.contains("href=\"/signet?range=24h&amp;amount=100000#hubs\""));
    let (_, page) = get_page(router.clone(), "/signet?amount=12345").await;
    assert!(
        page.contains("with 10,000 sat"),
        "an amount not offered is not taken"
    );

    // The pages of before lead to their sections.
    for (old, anchor) in [
        ("hubs", "hubs"),
        ("providers", "providers"),
        ("moves", "measured"),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::get(format!("/signet/{old}?range=24h"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 308);
        assert_eq!(
            response.headers()["location"],
            format!("/signet?range=24h&amount=10000#{anchor}")
        );
    }

    let (status, script) = get_page(router.clone(), "/assets/app.js").await;
    assert_eq!(status, 200);
    assert!(script.contains("rect.hit"));

    let (status, page) = get_page(router.clone(), &format!("/signet/service?id={HUB_KEY}")).await;
    assert_eq!(status, 200);
    assert!(page.contains("What it offers, for 10,000 sat"));
    assert!(page.contains("Reserve deposits onchain"));
    assert!(page.contains("the hub refused"));
    assert!(page.contains("<svg"));
    let (status, page) = get_page(
        router.clone(),
        &format!("/signet/service?id={PROVIDER_KEY}"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(page.contains("10 sat + 0.10%"), "its terms");
    // What it advertises, never said as what it holds.
    assert!(page.contains("Max liquidity offered into hubs"));
    assert!(!page.contains("holds at"));

    let (status, _) = get_page(router.clone(), "/signet/service?id=nobody").await;
    assert_eq!(status, 404);

    let (status, body) = get_page(router.clone(), "/signet/api/v1/view?range=30d").await;
    assert_eq!(status, 200);
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["range"], "30d");
    assert_eq!(json["hubs"][0]["id"], HUB_KEY);
    assert_eq!(json["budget"]["spent"], 3);
    assert_eq!(json["market"]["amount"], 10_000);
    let ways = json["market"]["ways"].as_array().unwrap();
    let pay = ways.iter().find(|w| w["way"] == "pay").unwrap();
    assert_eq!(pay["quotes"][0]["fee"], 2.2);
    assert_eq!(pay["series"].as_array().unwrap().len(), 48);
    let (_, body) = get_page(router.clone(), "/signet/api/v1/view?amount=1000000").await;
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["market"]["amount"], 1_000_000);

    let (status, body) = get_page(router, "/health").await;
    assert_eq!((status, body.as_str()), (200, "ok"));
}

#[test]
fn a_later_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    drop(Store::open(&path).unwrap());
    assert!(Store::open(&path).is_ok(), "its own version opens again");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 3).unwrap();
    drop(db);
    let refused = Store::open(&path).err().unwrap().to_string();
    assert!(refused.contains("later version"), "{refused}");
}

#[tokio::test]
async fn an_unfunded_mover_moves_nothing_and_says_so() {
    let w = world().await;
    observer::round(w.store.clone(), watching()).await;
    let mut seed = [7; 32];
    seed[0] = 1;
    let wallet = licash_wallet::Wallet::create(
        &w._dir.path().join("wallet.sqlite"),
        &seed,
        licash::spend::ChainProfile::Core30DefaultRegtest,
        licash_transport::Http::new(None).unwrap(),
    )
    .unwrap();
    let shown = Arc::new(Mutex::new(None));
    let moving = Moving {
        store: w.store.clone(),
        monthly: Msat::sats(10_000),
        amount: Msat::sats(1_000),
        fresh: 60_000,
        shown: shown.clone(),
        chain: None,
        block_secs: 600,
    };
    let mut mover = Mover::new(wallet, moving).unwrap();
    for kind in [Kind::Hub, Kind::Swap, Kind::Lightning] {
        let skipped = mover.move_now(kind).await.unwrap_err();
        assert!(
            matches!(skipped, Skipped::NoRoute(_)),
            "{kind:?}: {skipped:?}"
        );
    }
    assert!(
        w.store.actions_since(0).unwrap().is_empty(),
        "nothing recorded"
    );
    let budget = shown.lock().unwrap().clone().unwrap();
    assert_eq!(budget.balance, Some(Msat::ZERO));
    assert!(
        budget.notes.iter().any(|n| n.contains("fund it")),
        "{:?}",
        budget.notes
    );
    // The fake hub's info is not a hub the wallet can use.
    assert!(
        budget.notes.iter().any(|n| n.contains("can't use")),
        "{:?}",
        budget.notes
    );
    let hub = budget.kinds.iter().find(|k| k.kind == Kind::Hub).unwrap();
    let why = hub.waiting.as_deref().unwrap();
    assert!(
        why.starts_with("No route:"),
        "a kind waiting says why: {why}"
    );
    let chain = budget.kinds.iter().find(|k| k.kind == Kind::Chain).unwrap();
    assert!(!chain.enabled);
}

#[tokio::test]
async fn several_networks_are_served_each_under_its_name() {
    let w = world().await;
    observer::round(w.store.clone(), watching()).await;
    let other = tempfile::tempdir().unwrap();
    let empty = Arc::new(Store::open(&other.path().join("o.sqlite")).unwrap());
    let app = |store: &Arc<Store>, network: &str| {
        Arc::new(App::new(
            store.clone(),
            network.into(),
            false,
            Duration::from_secs(60),
            Arc::new(Mutex::new(None)),
        ))
    };
    let router = web::router(vec![app(&w.store, "mutinynet"), app(&empty, "bitcoin")]);

    let response = router
        .clone()
        .oneshot(Request::get("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 307);
    assert_eq!(response.headers()["location"], "/mutinynet");

    let (status, page) = get_page(router.clone(), "/mutinynet").await;
    assert_eq!(status, 200);
    assert!(page.contains("127.0.0.1"), "its own records");
    assert!(
        page.contains("href=\"/bitcoin?range=7d&amp;amount=10000\""),
        "a switch to the other"
    );
    assert!(
        page.contains("href=\"/mutinynet/service?id="),
        "links stay in its network"
    );

    let (status, page) = get_page(router.clone(), "/bitcoin/hubs/").await;
    assert_eq!(status, 404, "no such page");
    let (status, page_bitcoin) = get_page(router.clone(), "/bitcoin").await;
    assert_eq!(status, 200);
    assert!(!page_bitcoin.contains("Test network"), "{page}");
    assert!(
        !page_bitcoin.contains("127.0.0.1"),
        "not the other's records"
    );
    let (status, _) = get_page(router.clone(), "/nowhere").await;
    assert_eq!(status, 404);
    let (status, _) = get_page(router, "/bitcoin/").await;
    assert_eq!(status, 200);
}

/// The first layout of `actions`, as the image first deployed wrote it.
const FIRST_LAYOUT: &str = "
CREATE TABLE services (
    id TEXT PRIMARY KEY,
    role TEXT NOT NULL,
    -- The Nostr key that announced it, in hex; none for one configured.
    key TEXT,
    name TEXT,
    -- Its URLs, a JSON array, in the order announced.
    urls TEXT NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL
);
CREATE TABLE probes (
    at INTEGER NOT NULL,
    service TEXT NOT NULL,
    url TEXT NOT NULL,
    ok INTEGER NOT NULL,
    open_ms INTEGER,
    rtt_ms INTEGER,
    info_ms INTEGER,
    error TEXT
);
CREATE INDEX probes_at ON probes (at);
CREATE TABLE terms (
    service TEXT NOT NULL,
    at INTEGER NOT NULL,
    info TEXT NOT NULL,
    PRIMARY KEY (service, at)
);
CREATE TABLE actions (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    started INTEGER NOT NULL,
    ended INTEGER,
    source TEXT,
    target TEXT,
    via TEXT,
    amount INTEGER NOT NULL,
    quoted INTEGER,
    cost INTEGER,
    outcome TEXT NOT NULL,
    detail TEXT
);
CREATE INDEX actions_started ON actions (started);
";

#[test]
fn a_file_of_the_first_layout_gains_its_column_and_keeps_its_moves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(FIRST_LAYOUT).unwrap();
    db.execute(
        "INSERT INTO actions (kind, started, ended, amount, quoted, cost, outcome)
         VALUES ('chain', 1000, 142000, 10000, 1338, 1328, 'done')",
        [],
    )
    .unwrap();
    db.pragma_update(None, "user_version", 1).unwrap();
    drop(db);

    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        let moves = store.actions_since(0).unwrap();
        assert_eq!(moves.len(), 1, "its move is kept");
        // In sat then, in msat now, converted once.
        assert_eq!(moves[0].cost, Some(Msat::sats(1328)));
        assert_eq!(moves[0].quoted, Some(Msat::sats(1338)));
        assert_eq!(moves[0].amount, Msat::sats(10_000));
        assert_eq!(moves[0].swapped, None, "never timed: unknown");
        assert_eq!(
            budget::took(&moves[0]),
            None,
            "not the waits for blocks in its stead"
        );
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    // Counted in msat: an older image refuses it rather than read msat as sat.
    assert_eq!(version, 2);
}

#[test]
fn a_move_on_bitcoin_is_timed_by_its_swap_and_others_by_all_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let mut chain = action(Kind::Chain, HUB_KEY, Outcome::Running, 1_338);
    chain.started = store::now() - 150_000;
    let id = store.action_started(&chain).unwrap();
    store
        .action_ended(
            id,
            store::now(),
            Outcome::Done,
            Some(Msat::sats(1_328)),
            None,
            Some(38_000),
        )
        .unwrap();
    let hub = action(Kind::Hub, HUB_KEY, Outcome::Running, 3);
    let id = store.action_started(&hub).unwrap();
    store
        .action_ended(
            id,
            store::now(),
            Outcome::Done,
            Some(Msat::sats(3)),
            None,
            None,
        )
        .unwrap();
    let moves = store.actions_since(0).unwrap();
    let by = |kind: Kind| moves.iter().find(|a| a.kind == kind.key()).unwrap();
    assert_eq!(
        budget::took(by(Kind::Chain)),
        Some(38_000),
        "the swap, not the 150 s"
    );
    assert!(
        budget::took(by(Kind::Hub)).unwrap() >= 5_000,
        "the whole of it"
    );

    let records = Records::read(&store, store::now(), Range::Week).unwrap();
    let view = view::compute(
        records,
        view::Context {
            network: "regtest".into(),
            tor: false,
            now: store::now(),
            range: Range::Week,
            fresh: 60_000,
            budget: None,
        },
    );
    let kind = view
        .moves
        .iter()
        .find(|k| k.kind == Kind::Chain.key())
        .unwrap();
    assert_eq!(kind.duration, Some(38_000));
}

#[tokio::test]
async fn a_young_services_chart_covers_what_there_is_of_the_range() {
    let w = world().await;
    observer::round(w.store.clone(), watching()).await;
    let view = view(&w.store, None);
    let chart = &view.hubs[0].health.chart;
    assert_eq!(chart.len(), 48);
    let week = Range::Week.millis();
    // From a twelfth of the week at most, not all seven days of empty cells.
    assert!(
        view.at - chart[0].at <= week / 12 + 1_000,
        "{}",
        view.at - chart[0].at
    );
    assert!(chart.iter().any(|b| b.total > 0), "its probes are in it");
    let full = view::compute(
        Records::read(&w.store, store::now(), Range::Day).unwrap(),
        view::Context {
            network: "regtest".into(),
            tor: false,
            now: store::now(),
            range: Range::Day,
            fresh: 60_000,
            budget: None,
        },
    );
    assert!(
        full.hubs[0].health.chart.last().unwrap().total > 0,
        "the newest cell has the probe"
    );
}

/// The services answering as themselves lately are told apart from those
/// that never did, or not since: those a flood of announcements cannot
/// crowd out, asked for by key and probed apart.
#[test]
fn the_services_answering_lately_are_those_with_a_probe_ok_since() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let probe = |at, service: &str, ok| store::Probe {
        at,
        service: service.into(),
        url: format!("https://{service}.example"),
        ok,
        open_ms: None,
        rtt_ms: None,
        info_ms: None,
        error: None,
    };
    for p in [
        probe(10, "honest", true),
        probe(20, "honest", true),
        probe(30, "honest", false),
        probe(20, "sybil", false),
        probe(5, "gone", true),
    ] {
        store.probed(&p).unwrap();
    }
    let answered = store.answered_since(10).unwrap();
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered["honest"], 20);
}

/// What a fake SOCKS5 proxy was asked: each stream's host, port, user and
/// password.
type Asked = Arc<Mutex<Vec<(String, u16, String, String)>>>;

/// A field of a SOCKS5 message: its length, then its bytes.
async fn field(stream: &mut tokio::net::TcpStream) -> std::io::Result<String> {
    use tokio::io::AsyncReadExt;
    let len = stream.read_u8().await?;
    let mut bytes = vec![0; usize::from(len)];
    stream.read_exact(&mut bytes).await?;
    Ok(String::from_utf8(bytes).unwrap())
}

/// A SOCKS5 proxy asking for credentials and taking names, as a Tor
/// daemon's port does, carrying every stream to `to` whatever it names:
/// its address, and what it was asked.
async fn socks_proxy(to: SocketAddr) -> (SocketAddr, Asked) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let asked = Asked::default();
    let log = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut head = [0; 2];
                client.read_exact(&mut head).await?;
                let mut methods = vec![0; usize::from(head[1])];
                client.read_exact(&mut methods).await?;
                assert!(methods.contains(&2), "credentials offered");
                client.write_all(&[5, 2]).await?;
                assert_eq!(client.read_u8().await?, 1);
                let (user, password) = (field(&mut client).await?, field(&mut client).await?);
                client.write_all(&[1, 0]).await?;
                let mut request = [0; 4];
                client.read_exact(&mut request).await?;
                assert_eq!(request[..3], [5, 1, 0], "a CONNECT");
                assert_eq!(request[3], 3, "to a name, resolved by the proxy");
                let host = field(&mut client).await?;
                let port = client.read_u16().await?;
                log.lock().unwrap().push((host, port, user, password));
                let mut server = tokio::net::TcpStream::connect(to).await?;
                client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                tokio::io::copy_bidirectional(&mut client, &mut server).await?;
                Ok::<_, std::io::Error>(())
            });
        }
    });
    (at, asked)
}

/// Through a Tor daemon's SOCKS port, an onion service is reached by its
/// name, resolved by the proxy, each probe with credentials of its own so
/// that Tor takes a circuit of its own for it; a URL anyone may announce
/// naming a private address reaches nothing, and without the proxy nothing
/// answers.
#[tokio::test]
async fn probes_go_through_a_socks_proxy_by_name_each_on_a_lane_of_its_own() {
    let hub = serve(licash_api::INFO, hub_info()).await;
    let (proxy, asked) = socks_proxy(hub.trim_start_matches("http://").parse().unwrap()).await;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("o.sqlite")).unwrap());
    let name = format!("{}.onion", "a".repeat(56));
    let onion = format!("http://{name}");
    let private = "http://10.0.0.1".to_owned();
    store
        .seen(&announced(
            HUB_KEY,
            Role::Hub,
            vec![onion.clone(), private.clone()],
        ))
        .unwrap();
    let through = Watching {
        dialer: Dialer::socks(&format!("socks5h://{proxy}")).unwrap(),
        ..watching()
    };
    for _ in 0..2 {
        observer::round(store.clone(), through.clone()).await;
    }
    let probes = store.probes_since(0).unwrap();
    let at_onion: Vec<_> = probes.iter().filter(|p| p.url == onion).collect();
    assert_eq!(at_onion.len(), 2);
    assert!(at_onion.iter().all(|p| p.ok), "{at_onion:?}");
    let refused = probes.iter().find(|p| p.url == private).unwrap();
    assert!(
        !refused.ok
            && refused
                .error
                .as_deref()
                .unwrap()
                .contains("not a public address"),
        "{refused:?}"
    );
    let asked = asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        2,
        "the private address never reaches the proxy"
    );
    assert!(asked
        .iter()
        .all(|(host, port, ..)| *host == name && *port == 80));
    assert_ne!(
        (&asked[0].2, &asked[0].3),
        (&asked[1].2, &asked[1].3),
        "a lane of each probe's own"
    );

    let gone = closed().await.replace("http://", "socks5h://");
    let watching = Watching {
        dialer: Dialer::socks(&gone).unwrap(),
        ..watching()
    };
    let (probe, info) = observer::check(
        &watching.dialer,
        &store.services().unwrap()[0],
        &onion,
        watching.timeout,
    )
    .await;
    assert!(!probe.ok && info.is_none());
    assert!(probe.error.unwrap().contains("through the proxy"));
}

/// A probe lost on the way (over Tor, a circuit that failed) takes no
/// service down: it is up, and its offers count now, while a probe of it
/// answered lately at a URL it still has, whether its last did or not.
#[test]
fn a_service_is_up_while_a_probe_answered_lately_not_only_its_last() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let now = store::now();
    let probe = |ago: i64, service: &str, url: &str, ok| store::Probe {
        at: now - ago,
        service: service.into(),
        url: url.into(),
        ok,
        open_ms: None,
        rtt_ms: None,
        info_ms: None,
        error: None,
    };
    // `view` takes a minute for lately.
    let hubs = [
        (
            "lost",
            "https://lost.example",
            "https://lost.example",
            50_000,
        ),
        ("old", "https://old.example", "https://old.example", 120_000),
        (
            "moved",
            "https://was.example",
            "https://now.example",
            50_000,
        ),
    ];
    for (id, answered, url, ago) in hubs {
        store
            .seen(&announced(id, Role::Hub, vec![url.into()]))
            .unwrap();
        store
            .terms_seen(id, now - ago, &hub_info().to_string())
            .unwrap();
        store.probed(&probe(ago, id, answered, true)).unwrap();
        store.probed(&probe(10_000, id, url, false)).unwrap();
    }
    let view = view(&store, None);
    let up = |id: &str| view.hubs.iter().find(|h| h.id == id).unwrap().health.up;
    assert_eq!(
        up("lost"),
        Some(true),
        "its last probe failed, one before answered"
    );
    assert_eq!(up("old"), Some(false), "none answered lately");
    assert_eq!(up("moved"), Some(false), "only at a URL it no longer has");
    let pay = view
        .fees
        .iter()
        .find(|f| f.what == "Pay in Licash")
        .unwrap();
    assert_eq!(pay.offered, 1, "the offers of the one up count now");
}

/// Answering as the key that announced is as free as announcing: while as
/// many services of a role as are watched answered so, an announcement of
/// a new key is passed over all the same.
#[tokio::test]
async fn announcements_of_new_keys_wait_while_as_many_answering_are_watched() {
    use licash_nostr::{Announcement, Announcer};
    let relay = nostr_sdk::prelude::MockRelay::run().await.unwrap();
    let relays = vec![relay.url().await.to_string()];
    let new = Announcer::new(&[23; 32], licash_nostr::Role::Hub, &relays, &Route::Direct);
    let new = new.await.unwrap();
    let announcement = Announcement {
        urls: vec!["https://new.example".into()],
        network: "regtest".into(),
        name: None,
    };
    new.announce(&announcement).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let at = store::now();
    for i in 0..observer::MAX_ANNOUNCED {
        let id = format!("{i:064x}");
        let url = format!("https://sybil{i}.example");
        store
            .seen(&announced(&id, Role::Hub, vec![url.clone()]))
            .unwrap();
        let answered = store::Probe {
            at,
            service: id,
            url,
            ok: true,
            open_ms: Some(1),
            rtt_ms: Some(1),
            info_ms: Some(1),
            error: None,
        };
        store.probed(&answered).unwrap();
    }
    let watching = Watching {
        relays,
        ..watching()
    };
    observer::discover(&store, &watching).await.unwrap();
    let services = store.services().unwrap();
    assert_eq!(services.len(), observer::MAX_ANNOUNCED);
    assert!(!services.iter().any(|s| s.id == new.key()));
}

/// A key watched in one role, or seen in it too long ago, takes room in
/// the other's cap as a new key does: with as many of that role watched,
/// its announcement is passed over, not switched or brought back.
#[tokio::test]
async fn a_key_switching_roles_or_coming_back_takes_room_as_a_new_one() {
    use licash_nostr::{Announcement, Announcer};
    let relay = nostr_sdk::prelude::MockRelay::run().await.unwrap();
    let relays = vec![relay.url().await.to_string()];
    let hub = licash_nostr::Role::Hub;
    let switching = Announcer::new(&[24; 32], hub, &relays, &Route::Direct);
    let back = Announcer::new(&[25; 32], hub, &relays, &Route::Direct);
    let (switching, back) = (switching.await.unwrap(), back.await.unwrap());
    let announcement = |url: &str| Announcement {
        urls: vec![url.into()],
        network: "regtest".into(),
        name: None,
    };
    (switching.announce(&announcement("https://switching.example")))
        .await
        .unwrap();
    back.announce(&announcement("https://back.example"))
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let at = store::now();
    for i in 0..observer::MAX_ANNOUNCED {
        let id = format!("{i:064x}");
        let url = format!("https://sybil{i}.example");
        store
            .seen(&announced(&id, Role::Hub, vec![url.clone()]))
            .unwrap();
        let answered = store::Probe {
            at,
            service: id,
            url,
            ok: true,
            open_ms: Some(1),
            rtt_ms: Some(1),
            info_ms: Some(1),
            error: None,
        };
        store.probed(&answered).unwrap();
    }
    let provider = announced(
        &switching.key(),
        Role::Provider,
        vec!["https://swaps.example".into()],
    );
    store.seen(&provider).unwrap();
    let long_ago = at - observer::millis(observer::KEPT) - 60_000;
    let gone = Service {
        first_seen: long_ago,
        last_seen: long_ago,
        ..announced(&back.key(), Role::Hub, vec!["https://old.example".into()])
    };
    store.seen(&gone).unwrap();
    // It answered then, with its terms: kept, not forgotten as never
    // answering.
    (store.terms_seen(&back.key(), long_ago, &hub_info().to_string())).unwrap();
    let watching = Watching {
        relays,
        ..watching()
    };
    observer::discover(&store, &watching).await.unwrap();
    let services = store.services().unwrap();
    let of = |key: String| services.iter().find(|s| s.id == key).cloned().unwrap();
    let kept = of(switching.key());
    assert_eq!(
        (kept.role, kept.urls),
        (Role::Provider, vec!["https://swaps.example".to_owned()])
    );
    let kept = of(back.key());
    assert_eq!(
        (kept.last_seen, kept.urls),
        (long_ago, vec!["https://old.example".to_owned()])
    );
}

/// Announcements pile up no longer than the history: a service announced
/// and gone that long is forgotten with its terms, even one that answered
/// as itself, which is free too, unlike one configured or one seen since.
#[test]
fn announced_services_never_answering_are_forgotten_with_the_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let service = |id: &str, key: Option<&str>, last_seen| Service {
        id: id.into(),
        role: Role::Hub,
        key: key.map(Into::into),
        name: None,
        urls: vec![format!("https://{id}.example")],
        first_seen: 1,
        last_seen,
    };
    for s in [
        service("sybil", Some("sybil"), 10),
        service("answered", Some("answered"), 10),
        service("recent", Some("recent"), 200),
        service("https://configured.example", None, 10),
    ] {
        store.seen(&s).unwrap();
    }
    store.terms_seen("answered", 5, "{}").unwrap();
    store.prune(100, 5_000_000).unwrap();
    let mut kept: Vec<String> = store
        .services()
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    kept.sort();
    assert_eq!(kept, ["https://configured.example", "recent"]);
    assert!(store.latest_terms().unwrap().is_empty());
}

/// Each service's terms are kept as they change, the latest few of them:
/// only the latest is read, however often a service changes its own.
#[test]
fn a_service_keeps_its_latest_terms_however_often_they_change() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let now = store::now();
    store
        .seen(&announced(
            HUB_KEY,
            Role::Hub,
            vec!["https://a.example".into()],
        ))
        .unwrap();
    let versions = store::TERMS_KEPT + 10;
    for n in 0..versions {
        store
            .terms_seen(HUB_KEY, now - versions + n, &format!("{{\"n\":{n}}}"))
            .unwrap();
    }
    store
        .prune(now - observer::millis(observer::HISTORY), 5_000_000)
        .unwrap();
    let db = rusqlite::Connection::open(dir.path().join("o.sqlite")).unwrap();
    let kept: i64 = db
        .query_row("SELECT count(*) FROM terms", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, store::TERMS_KEPT);
    let latest = store.latest_terms().unwrap();
    assert_eq!(latest[0].2, format!("{{\"n\":{}}}", versions - 1));
}

/// The service configured at `url`.
fn configured_at(url: &str) -> Service {
    Service {
        key: None,
        ..announced(url, Role::Hub, vec![url.into()])
    }
}

/// The bytes of terms kept, and their rows, in `dir`'s file: of `service`
/// alone, or of all services.
fn terms_kept(dir: &tempfile::TempDir, service: Option<&str>) -> (i64, i64) {
    let db = rusqlite::Connection::open(dir.path().join("o.sqlite")).unwrap();
    db.query_row(
        "SELECT coalesce(sum(length(CAST(info AS BLOB))), 0), count(*) FROM terms
         WHERE ?1 IS NULL OR service = ?1",
        [service],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

/// A service answering ever new terms of the most an info may be keeps but
/// a few of them, its latest always: announced or configured alike.
#[test]
fn a_service_keeps_so_many_bytes_of_its_terms_its_latest_always() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let now = store::now();
    let configured = "https://configured.example";
    store.seen(&configured_at(configured)).unwrap();
    store
        .seen(&announced(
            HUB_KEY,
            Role::Hub,
            vec!["https://a.example".into()],
        ))
        .unwrap();
    let info = |n: i64| {
        let n = n.to_string();
        "0".repeat(observer::MAX_INFO - n.len()) + &n
    };
    for service in [HUB_KEY, configured] {
        for n in 0..store::TERMS_KEPT {
            store.terms_seen(service, now - 100 + n, &info(n)).unwrap();
        }
    }
    store
        .prune(now - observer::millis(observer::HISTORY), 5_000_000)
        .unwrap();
    let each = i64::try_from(observer::MAX_INFO).unwrap();
    for service in [HUB_KEY, configured] {
        let (bytes, versions) = terms_kept(&dir, Some(service));
        assert_eq!(versions, store::TERMS_BYTES / each, "{service}");
        assert!(bytes <= store::TERMS_BYTES, "{service}");
    }
    let latest = store.latest_terms().unwrap();
    assert_eq!(latest.len(), 2);
    assert!(latest
        .iter()
        .all(|(_, _, i)| *i == info(store::TERMS_KEPT - 1)));

    // One terms larger than all that may be kept is kept, as its latest.
    let large = "x".repeat(usize::try_from(store::TERMS_BYTES).unwrap() + 1);
    store.terms_seen(HUB_KEY, now, &large).unwrap();
    store
        .prune(now - observer::millis(observer::HISTORY), 5_000_000)
        .unwrap();
    assert_eq!(terms_kept(&dir, Some(HUB_KEY)).1, 1);
    assert!(store
        .latest_terms()
        .unwrap()
        .iter()
        .any(|(_, _, i)| *i == large));
}

/// Many services announced, each answering ever new terms, keep so many
/// bytes of their older terms in all, the latest first: each its latest,
/// and those configured all theirs.
#[test]
fn services_announced_keep_so_many_bytes_of_older_terms_in_all() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let now = store::now();
    let configured = "https://configured.example";
    store.seen(&configured_at(configured)).unwrap();
    let older = 120 * 1024;
    let services = store::OLDER_TERMS_BYTES / (2 * older) + 20;
    let keys: Vec<String> = (0..services).map(|n| format!("{n:064x}")).collect();
    let configured_older = "c".repeat(usize::try_from(older).unwrap());
    store
        .terms_seen(configured, now - 20 * services, &configured_older)
        .unwrap();
    store.terms_seen(configured, now, "{}").unwrap();
    for (n, key) in (0..).zip(&keys) {
        store
            .seen(&announced(key, Role::Hub, vec!["https://a.example".into()]))
            .unwrap();
        let at = now - 10 * services + 10 * n;
        for version in 0..2 {
            let mut info = format!("{n}:{version}:");
            info.extend(std::iter::repeat_n(
                'x',
                usize::try_from(older).unwrap() - info.len(),
            ));
            store.terms_seen(key, at + version, &info).unwrap();
        }
        store.terms_seen(key, at + 2, "{}").unwrap();
    }
    let (before, _) = terms_kept(&dir, None);
    assert!(before > store::OLDER_TERMS_BYTES + older);
    store
        .prune(now - observer::millis(observer::HISTORY), 5_000_000)
        .unwrap();
    let (after, _) = terms_kept(&dir, None);
    let configured_kept = terms_kept(&dir, Some(configured));
    assert_eq!(configured_kept.1, 2);
    assert!(after - configured_kept.0 - services * 2 <= store::OLDER_TERMS_BYTES);
    assert!(after - configured_kept.0 > store::OLDER_TERMS_BYTES - 2 * older);
    // The latest of each, and the older of the latest services seen.
    assert_eq!(store.latest_terms().unwrap().len(), keys.len() + 1);
    assert_eq!(terms_kept(&dir, Some(&keys[keys.len() - 1])).1, 3);
    assert_eq!(terms_kept(&dir, Some(&keys[0])).1, 1);
}

/// Past the most probes kept, the oldest of services announced are
/// forgotten first, those configured never; under it, none.
#[test]
fn past_the_most_probes_kept_the_oldest_announced_are_forgotten_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
    let now = store::now();
    let configured = "https://configured.example";
    store.seen(&configured_at(configured)).unwrap();
    for key in ["a".repeat(64), "b".repeat(64)] {
        store
            .seen(&announced(
                &key,
                Role::Hub,
                vec!["https://a.example".into()],
            ))
            .unwrap();
    }
    let probe = |service: &str, at: i64| store::Probe {
        at,
        service: service.into(),
        url: "https://a.example".into(),
        ok: true,
        open_ms: Some(1),
        rtt_ms: Some(1),
        info_ms: Some(1),
        error: None,
    };
    for n in 0..6 {
        store.probed(&probe(configured, now - 300 + n)).unwrap();
        store
            .probed(&probe(&"a".repeat(64), now - 200 + n))
            .unwrap();
        store
            .probed(&probe(&"b".repeat(64), now - 100 + n))
            .unwrap();
    }
    let kept = |store: &Store| {
        let mut by = std::collections::BTreeMap::<String, usize>::new();
        for p in store.probes_since(0).unwrap() {
            *by.entry(p.service[..1].to_owned()).or_default() += 1;
        }
        by
    };
    let before = now - observer::millis(observer::HISTORY);
    store.prune(before, 18).unwrap();
    assert_eq!(kept(&store).values().sum::<usize>(), 18);
    store.prune(before, 10).unwrap();
    let by = kept(&store);
    assert_eq!((by["h"], by.get("a"), by["b"]), (6, None, 4));
    store.prune(before, 1).unwrap();
    assert_eq!(
        kept(&store).into_iter().collect::<Vec<_>>(),
        [("h".to_owned(), 6)]
    );
}

#[test]
fn a_services_terms_are_sampled_once_a_slot_and_forgotten_as_its_probes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    // A file of the release before: no samples yet.
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE samples").unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();

    let every = store::SAMPLE_EVERY;
    let slot = (store::now() / every - 10) * every;
    let configured = "https://configured.example";
    store.seen(&configured_at(configured)).unwrap();
    let (a, b) = ("a".repeat(64), "b".repeat(64));
    for key in [&a, &b] {
        let urls = vec!["https://a.example".into()];
        store.seen(&announced(key, Role::Hub, urls)).unwrap();
    }
    assert!(store.sampled(&a, slot + 5, "1").unwrap());
    assert!(!store.sampled(&a, slot + 9, "2").unwrap(), "one a slot");
    // One written ahead keeps none of the slots before it from theirs.
    assert!(store.sampled(&b, slot + 3 * every + 1, "ahead").unwrap());
    assert!(store.sampled(&b, slot + every, "1").unwrap());
    for n in 1..6 {
        assert!(store.sampled(&a, slot + n * every, &n.to_string()).unwrap());
        assert!(store.sampled(configured, slot + n * every, "c").unwrap());
    }
    // The latest of each service in each stretch read.
    let read = store.samples_since(slot, 2 * every).unwrap();
    let of_a: Vec<&str> = (read.iter())
        .filter(|(s, ..)| *s == a)
        .map(|(.., info)| info.as_str())
        .collect();
    assert_eq!(of_a, ["1", "3", "5"]);

    let count = |store: &Store| {
        let mut by = std::collections::BTreeMap::<String, usize>::new();
        for (s, ..) in store.samples_since(0, 1).unwrap() {
            *by.entry(s[..1].to_owned()).or_default() += 1;
        }
        by
    };
    assert_eq!(count(&store)["a"], 6);
    // Older than the history: gone.
    store.prune(slot + every, u64::MAX).unwrap();
    assert_eq!(count(&store)["a"], 5);
    // Past the most, the oldest of those announced first, never those
    // configured: 12 left of 5 + 5 + 2, for 240 probes.
    store.prune(0, 12 * store::PROBES_A_SAMPLE).unwrap();
    let by = count(&store);
    assert_eq!((by["h"], by["a"], by["b"]), (5, 5, 2));
    store.prune(0, 8 * store::PROBES_A_SAMPLE).unwrap();
    let by = count(&store);
    assert_eq!((by["h"], by.get("a"), by["b"]), (5, Some(&2), 1));
    store.prune(0, 0).unwrap();
    assert_eq!(
        count(&store).into_iter().collect::<Vec<_>>(),
        [("h".to_owned(), 5)]
    );
    // Those of a service no longer kept go with it.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DELETE FROM services", []).unwrap();
    store.prune(0, u64::MAX).unwrap();
    assert!(count(&store).is_empty());
}

/// Of the services announced that answered as themselves, those first
/// seen are probed apart from the rest, so a flood of new keys answering
/// for themselves does not delay them: at most so many of each role.
#[test]
fn the_services_known_longest_are_probed_apart_from_newer_ones() {
    let mut services = Vec::new();
    let mut answered = std::collections::HashMap::new();
    for i in 0..observer::SENIOR + 10 {
        let id = format!("{i:064x}");
        services.push(Service {
            first_seen: 1_000 + i as i64,
            ..announced(&id, Role::Provider, vec![format!("https://p{i}.example")])
        });
        answered.insert(id, 5_000);
    }
    // One known longer that never answered lately: not among them.
    services.push(Service {
        first_seen: 1,
        ..announced(
            &"ff".repeat(32),
            Role::Provider,
            vec!["https://q.example".into()],
        )
    });
    let senior = observer::senior(&services, &answered);
    assert_eq!(senior.len(), observer::SENIOR);
    assert!(senior.contains(&format!("{:064x}", 0)));
    assert!(!senior.contains(&format!("{:064x}", observer::SENIOR)));
    assert!(!senior.contains(&"ff".repeat(32)));
}

/// While as many services of a role as are kept never answered, an
/// announcement of a new key is passed over, and a known key's still
/// updates it. Those gone a week without ever answering are forgotten
/// with their probes, making room again.
#[tokio::test]
async fn announcements_of_new_keys_wait_while_as_many_never_answering_are_kept() {
    use licash_nostr::{Announcement, Announcer};
    let relay = nostr_sdk::prelude::MockRelay::run().await.unwrap();
    let relays = vec![relay.url().await.to_string()];
    let hub = licash_nostr::Role::Hub;
    let known = Announcer::new(&[21; 32], hub, &relays, &Route::Direct);
    let new = Announcer::new(&[22; 32], hub, &relays, &Route::Direct);
    let (known, new) = (known.await.unwrap(), new.await.unwrap());
    let announcement = |url: &str| Announcement {
        urls: vec![url.into()],
        network: "regtest".into(),
        name: None,
    };
    known
        .announce(&announcement("https://known.example"))
        .await
        .unwrap();
    new.announce(&announcement("https://new.example"))
        .await
        .unwrap();
    let watching = Watching {
        relays,
        ..watching()
    };
    let gone = observer::millis(observer::KEPT) + 60_000;
    for (age, admitted) in [(0, false), (gone, true)] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("o.sqlite")).unwrap();
        let at = store::now() - age;
        for i in 0..observer::MAX_ANNOUNCED {
            let id = format!("{i:064x}");
            let urls = vec![format!("https://sybil{i}.example")];
            let sybil = Service {
                last_seen: at,
                first_seen: at,
                ..announced(&id, Role::Hub, urls)
            };
            store.seen(&sybil).unwrap();
            let failed = store::Probe {
                at,
                service: id,
                url: format!("https://sybil{i}.example"),
                ok: false,
                open_ms: None,
                rtt_ms: None,
                info_ms: None,
                error: Some("refused".into()),
            };
            store.probed(&failed).unwrap();
        }
        let before = announced(&known.key(), Role::Hub, vec!["https://old.example".into()]);
        store.seen(&before).unwrap();
        observer::discover(&store, &watching).await.unwrap();
        let services = store.services().unwrap();
        let of = |key: String| services.iter().find(|s| s.id == key).cloned();
        let kept = of(known.key()).expect("known");
        assert_eq!(kept.urls, ["https://known.example"], "{age}");
        assert_eq!(of(new.key()).is_some(), admitted, "{age}");
        let sybils = match admitted {
            false => observer::MAX_ANNOUNCED,
            true => 0,
        };
        assert_eq!(services.len(), sybils + 1 + usize::from(admitted), "{age}");
        let probes = store.probes_since(0).unwrap();
        assert_eq!(probes.len(), sybils, "forgotten with their probes: {age}");
    }
}
