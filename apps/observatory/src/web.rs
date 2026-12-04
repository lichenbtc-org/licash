//! The observatory's web page and its JSON API, read-only: anyone may look,
//! nobody can make the wallet do anything from here.
//!
//! Pages are written as HTML by [`crate::page`], with their style inline
//! and charts as SVG: a page whole in one answer, readable without script.
//! The one script, the site's own, is served here too: nothing is loaded
//! from elsewhere.

// Handlers answer an error page as their `Err`: served at once, its size
// does not matter.
#![allow(clippy::result_large_err)]

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
    Json, Router,
};
use licash_wallet::Msat;
use serde::{Deserialize, Serialize};

use crate::{
    budget::Budget,
    market::Market,
    page::{self, Here},
    store::Store,
    view::{self, Range, Records, View},
};

/// How long a computed view is shown before it is computed again.
const CACHED: Duration = Duration::from_secs(20);

/// What the pages read.
pub struct App {
    pub store: Arc<Store>,
    pub network: String,
    pub tor: bool,
    /// A service probed less recently is shown as not probed lately, in ms.
    pub fresh: i64,
    /// The budget, as the wallet last told it; none without a wallet.
    pub budget: Arc<Mutex<Option<Budget>>>,
    cache: Mutex<HashMap<&'static str, (Instant, Arc<Computed>)>>,
    /// Held while a range's view is computed, by its key: requests missing
    /// the cache at once wait for the one computing it, rather than each
    /// reading the history again.
    computing: HashMap<&'static str, tokio::sync::Mutex<()>>,
    /// How many views were computed.
    computed: AtomicUsize,
}

impl App {
    pub fn new(
        store: Arc<Store>,
        network: String,
        tor: bool,
        fresh: Duration,
        budget: Arc<Mutex<Option<Budget>>>,
    ) -> Self {
        Self {
            store,
            network,
            tor,
            fresh: crate::observer::millis(fresh),
            budget,
            cache: Mutex::default(),
            computing: (Range::ALL.iter())
                .map(|r| (r.key(), tokio::sync::Mutex::default()))
                .collect(),
            computed: AtomicUsize::new(0),
        }
    }

    /// The view of `range` computed less than [`CACHED`] ago, if any.
    fn cached(&self, range: Range) -> Option<Arc<Computed>> {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let (at, view) = cache.get(range.key())?;
        (at.elapsed() < CACHED).then(|| view.clone())
    }

    async fn view(self: &Arc<Self>, range: Range) -> Result<Arc<Computed>, String> {
        if let Some(view) = self.cached(range) {
            return Ok(view);
        }
        // One computing it at a time: those waiting take what it computed.
        let _computing = match self.computing.get(range.key()) {
            Some(computing) => Some(computing.lock().await),
            None => None,
        };
        if let Some(view) = self.cached(range) {
            return Ok(view);
        }
        self.computed.fetch_add(1, Ordering::Relaxed);
        let app = self.clone();
        let view = tokio::task::spawn_blocking(move || {
            let now = crate::store::now();
            let records = Records::read(&app.store, now, range)?;
            let budget = app.budget.lock().unwrap_or_else(|e| e.into_inner()).clone();
            anyhow::Ok(view::compute(
                records,
                view::Context {
                    network: app.network.clone(),
                    tor: app.tor,
                    now,
                    range,
                    fresh: app.fresh,
                    budget,
                },
            ))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))?;
        let view = Arc::new(Computed {
            view,
            rendered: Mutex::default(),
        });
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(range.key(), (Instant::now(), view.clone()));
        Ok(view)
    }
}

/// A view as computed, and what was answered of it: each answer of the
/// network's page or its JSON, for each amount, made once while the view
/// is shown, then the same bytes served to all who ask.
pub struct Computed {
    view: View,
    rendered: Mutex<HashMap<(Answer, Msat), Bytes>>,
}

/// What [`Computed`] keeps an answer of.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Answer {
    Page,
    Json,
}

impl std::ops::Deref for Computed {
    type Target = View;

    fn deref(&self) -> &View {
        &self.view
    }
}

impl Computed {
    /// The answer `answer` for `amount`, made by `make` unless made before:
    /// one making it at a time, the others waiting to take it.
    fn answer(
        &self,
        answer: Answer,
        amount: Msat,
        make: impl FnOnce(&View) -> Result<Bytes, String>,
    ) -> Result<Bytes, String> {
        let mut rendered = self.rendered.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = rendered.get(&(answer, amount)) {
            return Ok(bytes.clone());
        }
        let bytes = make(&self.view)?;
        rendered.insert((answer, amount), bytes.clone());
        Ok(bytes)
    }
}

/// The networks served, each under its own name: `/signet`. The first is
/// the one `/` leads to.
pub struct Site {
    apps: Vec<Arc<App>>,
    names: Vec<String>,
}

impl Site {
    fn app(&self, network: &str) -> Result<&Arc<App>, Response> {
        let found = self.apps.iter().find(|a| a.network == network);
        found.ok_or_else(|| (StatusCode::NOT_FOUND, "No such network here.").into_response())
    }
}

/// The pages of every network in `apps`, `/health`, and the script.
pub fn router(apps: Vec<Arc<App>>) -> Router {
    let names = apps.iter().map(|a| a.network.clone()).collect();
    let site = Arc::new(Site { apps, names });
    let mut router = Router::new()
        .route("/", get(front))
        .route("/health", get(|| async { "ok" }))
        .route("/assets/app.js", get(script));
    for (path, handler) in [
        ("", get(overview)),
        ("/service", get(service)),
        ("/api/v1/view", get(api)),
    ] {
        router = router.route(&format!("/{{network}}{path}"), handler.clone());
        if path.is_empty() {
            router = router.route("/{network}/", handler);
        }
    }
    // The pages of before, now sections of the network's one page.
    for (path, anchor) in [
        ("/hubs", "hubs"),
        ("/providers", "providers"),
        ("/moves", "measured"),
    ] {
        router = router.route(
            &format!("/{{network}}{path}"),
            get(
                move |State(site): State<Arc<Site>>,
                      Path(network): Path<String>,
                      Query(asked): Query<Asked>| async move {
                    site.app(&network)?;
                    let to = asked.here(&network).page(anchor).replace("&amp;", "&");
                    Ok::<_, Response>(Redirect::permanent(&to))
                },
            ),
        );
    }
    router.with_state(site)
}

async fn front(State(site): State<Arc<Site>>) -> Response {
    match site.names.first() {
        Some(first) => Redirect::temporary(&format!("/{first}")).into_response(),
        None => (StatusCode::NOT_FOUND, "No network is watched.").into_response(),
    }
}

async fn script() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        page::SCRIPT,
    )
        .into_response()
}

#[derive(Deserialize)]
struct Asked {
    range: Option<String>,
    id: Option<String>,
    /// The amount fees are shown for, in sat: one of [`view::AMOUNTS`].
    amount: Option<u64>,
}

impl Asked {
    fn range(&self) -> Range {
        self.range
            .as_deref()
            .and_then(Range::parse)
            .unwrap_or(Range::Week)
    }

    fn amount(&self) -> Msat {
        match self.amount.filter(|a| view::AMOUNTS.contains(a)) {
            Some(sat) => Msat::sats(sat),
            None => view::REFERENCE,
        }
    }

    fn here<'a>(&self, network: &'a str) -> Here<'a> {
        Here {
            network,
            range: self.range(),
            amount: self.amount(),
        }
    }
}

/// A page, or the page that says why not.
type Page = Result<Response, Response>;

async fn read(site: &Site, network: &str, asked: &Asked) -> Result<Arc<Computed>, Response> {
    let app = site.app(network)?;
    app.view(asked.range()).await.map_err(|e| {
        tracing::warn!("computing the view: {e}");
        let body = page::shell(
            &site.names,
            asked.here(&app.network),
            "Couldn't read the records",
            None,
            &page::failed(&e),
        );
        (StatusCode::INTERNAL_SERVER_ERROR, Html(body)).into_response()
    })
}

/// The view, and the market for the amount asked, as JSON.
#[derive(Serialize)]
struct Api<'a> {
    #[serde(flatten)]
    view: &'a View,
    market: Market,
}

async fn api(
    State(site): State<Arc<Site>>,
    Path(network): Path<String>,
    Query(asked): Query<Asked>,
) -> Page {
    let failed = |e: String| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response()
    };
    let computed = site.app(&network)?.view(asked.range()).await;
    let computed = computed.map_err(failed)?;
    let amount = asked.amount();
    let body = computed.answer(Answer::Json, amount, |view| {
        let market = view.market(amount);
        let api = Api { view, market };
        let json = serde_json::to_vec(&api).map_err(|e| e.to_string())?;
        Ok(Bytes::from(json))
    });
    let body = body.map_err(failed)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

async fn overview(
    State(site): State<Arc<Site>>,
    Path(network): Path<String>,
    Query(asked): Query<Asked>,
) -> Page {
    let computed = read(&site, &network, &asked).await?;
    let here = asked.here(&computed.network);
    let page = computed.answer(Answer::Page, here.amount, |view| {
        let market = view.market(here.amount);
        let body = page::network(view, &market, here);
        let title = page::network_name(&view.network);
        Ok(Bytes::from(page::shell(
            &site.names,
            here,
            &title,
            None,
            &body,
        )))
    });
    let page = page.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e).into_response())?;
    Ok(cached_html(page))
}

async fn service(
    State(site): State<Arc<Site>>,
    Path(network): Path<String>,
    Query(asked): Query<Asked>,
) -> Page {
    let view = read(&site, &network, &asked).await?;
    let here = asked.here(&view.network);
    let id = asked.id.as_deref().unwrap_or_default();
    // Its own offers, answering or not, and its own history.
    let own: Vec<_> = view
        .offers
        .iter()
        .filter(|o| o.service == id)
        .cloned()
        .collect();
    let hubs: Vec<String> = view.hubs.iter().map(|h| h.id.clone()).collect();
    let market = Market::price(&own, &view.history_of(id), &hubs, here.amount);
    let body = if let Some(hub) = view.hubs.iter().find(|h| h.id == id) {
        Some((
            title(&hub.name, &hub.host),
            page::hub(&view, &market, here, hub),
        ))
    } else {
        (view.providers.iter()).find(|p| p.id == id).map(|p| {
            (
                title(&p.name, &p.host),
                page::provider(&view, &market, here, p),
            )
        })
    };
    match body {
        Some((title, body)) => Ok(html(&site, here, &title, Some(id), &body)),
        None => {
            let body = page::shell(
                &site.names,
                here,
                "Not found",
                None,
                &page::failed("No hub or provider seen lately has this id."),
            );
            Err((StatusCode::NOT_FOUND, Html(body)).into_response())
        }
    }
}

fn html(site: &Site, here: Here, title: &str, id: Option<&str>, body: &str) -> Response {
    let page = page::shell(&site.names, here, title, id, body);
    cached_html(Bytes::from(page))
}

fn cached_html(page: Bytes) -> Response {
    ([(header::CACHE_CONTROL, "no-cache")], Html(page)).into_response()
}

fn title(name: &Option<String>, host: &str) -> String {
    name.clone().unwrap_or_else(|| host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requests missing the cache at once compute the view once: the others
    /// wait for it, rather than each reading the history again.
    #[tokio::test]
    async fn a_view_missed_at_once_is_computed_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("o.sqlite")).unwrap());
        let app = Arc::new(App::new(
            store,
            "regtest".into(),
            false,
            Duration::from_secs(60),
            Arc::default(),
        ));
        let views: Vec<_> = (0..16)
            .map(|_| {
                let app = app.clone();
                tokio::spawn(async move { app.view(Range::Day).await })
            })
            .collect();
        for view in views {
            view.await.unwrap().unwrap();
        }
        assert_eq!(app.computed.load(Ordering::Relaxed), 1);
        app.view(Range::Week).await.unwrap();
        assert_eq!(app.computed.load(Ordering::Relaxed), 2);
    }

    /// Each answer of a view is made once for each amount, then the same
    /// bytes served to all who ask while the view is shown.
    #[tokio::test]
    async fn an_answer_is_made_once_while_its_view_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("o.sqlite")).unwrap());
        let app = Arc::new(App::new(
            store,
            "regtest".into(),
            false,
            Duration::from_secs(60),
            Arc::default(),
        ));
        let made = AtomicUsize::new(0);
        let make = |_: &View| {
            made.fetch_add(1, Ordering::Relaxed);
            Ok(Bytes::from_static(b"made"))
        };
        let computed = app.view(Range::Day).await.unwrap();
        let first = computed.answer(Answer::Json, Msat::sats(1), make).unwrap();
        let again = (app.view(Range::Day).await.unwrap()).answer(Answer::Json, Msat::sats(1), make);
        assert_eq!(again.unwrap().as_ptr(), first.as_ptr(), "the same bytes");
        assert_eq!(made.load(Ordering::Relaxed), 1);
        computed.answer(Answer::Page, Msat::sats(1), make).unwrap();
        computed.answer(Answer::Json, Msat::sats(2), make).unwrap();
        assert_eq!(made.load(Ordering::Relaxed), 3);
    }
}
