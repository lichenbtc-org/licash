//! The swap provider service: a [`Provider`] behind the HTTP API of
//! [`licash_api::swaps`], the steps that take its swaps on, the chain its
//! payouts on Bitcoin follow, the node its Lightning payments and receipts
//! follow, the deposits on Bitcoin it takes, the donations it takes over
//! LNURL-pay (`lnurl`), and its announcement on Nostr.

pub mod dashboard;
pub mod keeper;
pub mod notify;

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use bitcoin::{BlockHash, Transaction};
use licash_api::{
    swaps::{
        self, private, ChainRequest, ChainSwap, DepositRequest, LightningRequest, LightningSwap,
        ReceiveRequest, Request, Swap,
    },
    Code, Depositing, Funding, Problem, ReceiveStatus, Receiving,
};
use licash_chain_client::Source;
use licash_nostr::{Announcement, Announcer, Role, Route};
use licash_serve::{Admission, AdmissionSource};
use licash_swaps::{Chain, Provider};
use licash_wallet::Transport;
use serde_json::{json, Value};
use tower_http::trace::TraceLayer;

/// The largest request body: a swap request is far smaller.
pub const BODY_LIMIT: usize = 64 * 1024;

/// The largest body of [`private::PROVE`]: eight range proofs in hex
/// (about 100 KB) and the balance proof, with room to spare. Every other
/// request keeps [`BODY_LIMIT`].
pub const PROVE_BODY_LIMIT: usize = 128 * 1024;

/// How long a deposit paid on waits for its wallet to sign the claim of
/// its coin by the key path before the provider claims by the script: the
/// wallet asks once it received its notes, over Tor maybe.
pub const COSIGN_GRACE: Duration = Duration::from_secs(30);

/// `ok` while the service serves: never shed.
pub const HEALTH: &str = licash_serve::HEALTH;

/// The most requests it serves at once: those past it are answered
/// unavailable at once, rather than queued without bound.
pub const MAX_SERVING: usize = 256;

/// A chain source, as the provider reads Bitcoin and broadcasts through it.
pub struct ChainView(pub Source);

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

impl licash_wallet::Blocks for ChainView {
    async fn height(&self) -> Result<u32, String> {
        Ok(self.0.tip().await.map_err(text)?.height)
    }

    async fn hash(&self, height: u32) -> Result<BlockHash, String> {
        self.0.hash(height).await.map_err(text)
    }

    async fn filter(&self, hash: &BlockHash) -> Result<Option<Vec<u8>>, String> {
        self.0.filter(hash).await.map_err(text)
    }

    async fn block(&self, hash: &BlockHash) -> Result<bitcoin::Block, String> {
        self.0.block(hash).await.map_err(text)
    }
}

impl Chain for ChainView {
    async fn broadcast_package(&self, txs: &[Transaction]) -> Result<(), String> {
        self.0
            .broadcast_package(txs)
            .await
            .map(|_| ())
            .map_err(text)
    }

    async fn broadcast(&self, tx: &Transaction) -> Result<(), String> {
        self.0.broadcast(tx).await.map(|_| ()).map_err(text)
    }

    async fn pending_spend(&self, coin: &bitcoin::OutPoint) -> Result<Option<Transaction>, String> {
        self.0.pending_spend(coin).await.map_err(text)
    }

    async fn fee_rate(&self, blocks: u16) -> Result<Option<bitcoin::FeeRate>, String> {
        self.0.fee_rate(blocks).await.map_err(text)
    }
}

struct Served<T: Transport, C> {
    provider: Arc<Provider<T>>,
    nostr: Option<String>,
    /// The chain payouts are paid on and deposits paid to, if the provider
    /// takes them.
    chain: Option<Arc<C>>,
}

/// How a provider serves its API, beside what it takes.
#[derive(Default)]
pub struct Serving {
    /// The key it announces itself under on Nostr, which its info names.
    pub nostr: Option<String>,
    /// The chain it pays out on Bitcoin on ([`Provider::pay_out`]) and
    /// takes deposits on ([`Provider::take_deposits`]), if it does.
    pub chain: Option<Arc<ChainView>>,
    /// The proxies in front of it whose clients it admits by: the receipts
    /// and donations asked and not paid are bounded by source
    /// ([`licash_swaps::RECEIVES_PER_SOURCE`], [`licash_swaps::PER_SOURCE`]).
    pub ingress: Arc<licash_serve::Ingress>,
}

/// The API of `provider`, as `serving` says, its donations over LNURL-pay
/// (`lnurl`) if it takes them, and [`HEALTH`]: at most [`MAX_SERVING`]
/// requests at once, each served once its body arrived, one still arriving
/// [`licash_serve::BODY_TIME`] after its head refused, each request's
/// source resolved before any handler; readable by wallets in a web page
/// of any origin ([`licash_serve::for_browsers`]).
pub fn router<T: Transport + 'static>(provider: Arc<Provider<T>>, serving: Serving) -> Router {
    let Serving {
        nostr,
        chain,
        ingress,
    } = serving;
    let mut routes = paths(provider.clone(), nostr, chain).route(HEALTH, get(|| async { "ok" }));
    if provider.donations().is_some() {
        routes = routes.merge(lnurl(provider));
    }
    let routes = licash_serve::shed(
        routes,
        MAX_SERVING,
        PROVE_BODY_LIMIT,
        "the provider is too busy now",
    );
    licash_serve::for_browsers(licash_serve::resolving(routes, ingress))
        .layer(TraceLayer::new_for_http())
}

/// The paths of [`router`] alone, without [`HEALTH`], donations, limits
/// or traces: for a hub serving the swaps into it beside its own API,
/// which has them, and resolves each request's source.
pub fn api<T: Transport + 'static>(provider: Arc<Provider<T>>, nostr: Option<String>) -> Router {
    paths::<T, ChainView>(provider, nostr, None)
}

fn paths<T: Transport + 'static, C: Chain + Send + 'static>(
    provider: Arc<Provider<T>>,
    nostr: Option<String>,
    chain: Option<Arc<C>>,
) -> Router {
    let served = Served {
        provider,
        nostr,
        chain,
    };
    Router::new()
        .route(swaps::SWAPS_INFO, get(info::<T, C>))
        .route(swaps::SWAPS, post(take::<T, C>))
        .route(swaps::SWAP_STATE, get(state::<T, C>))
        .route(swaps::CHAIN_SWAPS, post(take_payout::<T, C>))
        .route(swaps::CHAIN_SWAP_STATE, get(payout_state::<T, C>))
        .route(swaps::CHAIN_SWAP_COSIGN, post(cosign_payout::<T, C>))
        .route(swaps::LIGHTNING_SWAPS, post(take_invoice::<T, C>))
        .route(swaps::LIGHTNING_SWAP_STATE, get(invoice_state::<T, C>))
        .route(swaps::LIGHTNING_QUOTE, post(quote_invoice::<T, C>))
        .route(swaps::RELEASE, post(release::<T, C>))
        .route(swaps::RECEIVES, post(take_receive::<T, C>))
        .route(swaps::RECEIVE_STATE, get(receive_state::<T, C>))
        .route(swaps::DEPOSITS, post(take_deposit::<T, C>))
        .route(
            swaps::DEPOSIT_STATE,
            get(deposit_state::<T, C>).post(deposit_funded::<T, C>),
        )
        .route(swaps::DEPOSIT_COSIGN, post(cosign_deposit::<T, C>))
        .route(swaps::DEPOSIT_SWEEP, post(deposit_swept::<T, C>))
        .route(swaps::PTLC_PAYOUT, post(take_ptlc_payout::<T, C>))
        .route(swaps::PTLC_PAYOUT_SIGN, post(sign_ptlc_payout::<T, C>))
        .route(swaps::PTLC_DEPOSIT, post(split_deposit::<T, C>))
        .route(
            swaps::PTLC_DEPOSIT_SIGN,
            get(deposit_tickets::<T, C>).post(sign_ptlc_deposit::<T, C>),
        )
        .route(private::DEPOSIT, post(private_deposit::<T, C>))
        .route(private::CHALLENGE, post(private_challenge::<T, C>))
        .route(
            private::PROVE,
            post(prove_private_deposit::<T, C>).layer(DefaultBodyLimit::max(PROVE_BODY_LIMIT)),
        )
        .route(private::PAYOUT, post(take_private_payout::<T, C>))
        .route(private::STATUS, post(private_payout::<T, C>))
        .route(private::SIGN, post(sign_private_payout::<T, C>))
        .with_state(Arc::new(served))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

/// Donations to the wallets of Licash codes over LNURL-pay (LUD-06), for
/// `provider` taking them ([`Provider::take_donations`]):
/// [`swaps::DONATE`] answers the pay request of a code, at the provider's
/// public URL, [`swaps::DONATE_CALLBACK`] a donation's invoice. Answered
/// as LNURL asks, `{"status": "ERROR", "reason": ...}` when refused, to
/// any origin. And the Lightning Addresses of codes (LUD-16), if it serves
/// them ([`Provider::names_domain`]): [`swaps::NAMES`] registers a code's
/// name, [`swaps::NAMED`] and [`swaps::NAMED_CALLBACK`] answer as the
/// code's LNURL does, committing to the address too.
fn lnurl<T: Transport + 'static>(provider: Arc<Provider<T>>) -> Router {
    Router::new()
        .route(swaps::DONATE, get(pay_request::<T>))
        .route(swaps::DONATE_CALLBACK, get(donate::<T>))
        .route(swaps::NAMES, post(register_name::<T>))
        .route(swaps::NAMED, get(named_pay_request::<T>))
        .route(swaps::NAMED_CALLBACK, get(donate_named::<T>))
        .with_state(provider)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

/// An answer of LNURL: `body`, or why not.
fn lnurl_answer(body: Result<Value, Problem>) -> Response {
    let body = body.unwrap_or_else(|p| {
        tracing::debug!(code = ?p.code, message = %p.message, "donation declined");
        json!({ "status": "ERROR", "reason": p.message })
    });
    ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")], Json(body)).into_response()
}

async fn pay_request<T: Transport + 'static>(
    State(provider): State<Arc<Provider<T>>>,
    Path(code): Path<String>,
) -> Response {
    let range = provider.donation_range(&code);
    let request = range.and_then(|(min, max)| {
        let declined = || Problem::new(Code::Declined, "the provider takes no donations");
        let url = provider.donations().ok_or_else(declined)?.url;
        Ok(json!({
            "tag": "payRequest",
            "callback": format!("{}/callback", swaps::donation_url(&url, &code)),
            "minSendable": min.msat(),
            "maxSendable": max.msat(),
            "metadata": licash_swaps::METADATA,
        }))
    });
    lnurl_answer(request)
}

async fn donate<T: Transport + 'static>(
    State(provider): State<Arc<Provider<T>>>,
    Path(code): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    admission: Result<Admission, licash_serve::Malformed>,
) -> Response {
    let source = match admission {
        Ok(Admission(source)) => source,
        Err(licash_serve::Malformed(problem)) => return lnurl_answer(Err(problem)),
    };
    let Some(amount) = (query.get("amount").and_then(|a| a.parse::<u64>().ok()))
        .map(licash::amount::Msat::from_msat)
    else {
        return lnurl_answer(Err(Problem::invalid(
            "the callback needs an amount in millisatoshis",
        )));
    };
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let invoice = provider.donate(&code, amount, source).await;
    lnurl_answer(invoice.map(|pr| json!({ "pr": pr, "routes": [] })))
}

async fn register_name<T: Transport + 'static>(
    State(provider): State<Arc<Provider<T>>>,
    Admission(source): Admission,
    body: Result<Json<swaps::NameRequest>, JsonRejection>,
) -> Answer<swaps::Named> {
    let Json(request) = body?;
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let name = provider
        .register_name(&request.code, request.payment.as_ref(), source)
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "name declined");
        })?;
    Ok(Json(swaps::Named { name }))
}

async fn named_pay_request<T: Transport + 'static>(
    State(provider): State<Arc<Provider<T>>>,
    Path(name): Path<String>,
) -> Response {
    let request = provider.named(&name).and_then(|(code, metadata)| {
        let (min, max) = provider.donation_range(&code)?;
        let declined = || Problem::new(Code::Declined, "the provider takes no donations");
        let url = provider.donations().ok_or_else(declined)?.url;
        let name = name.to_ascii_lowercase();
        Ok(json!({
            "tag": "payRequest",
            "callback": format!("{}/.well-known/lnurlp/{name}/callback", url.trim_end_matches('/')),
            "minSendable": min.msat(),
            "maxSendable": max.msat(),
            "metadata": metadata,
        }))
    });
    lnurl_answer(request)
}

async fn donate_named<T: Transport + 'static>(
    State(provider): State<Arc<Provider<T>>>,
    Path(name): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    admission: Result<Admission, licash_serve::Malformed>,
) -> Response {
    let source = match admission {
        Ok(Admission(source)) => source,
        Err(licash_serve::Malformed(problem)) => return lnurl_answer(Err(problem)),
    };
    let Some(amount) = (query.get("amount").and_then(|a| a.parse::<u64>().ok()))
        .map(licash::amount::Msat::from_msat)
    else {
        return lnurl_answer(Err(Problem::invalid(
            "the callback needs an amount in millisatoshis",
        )));
    };
    let (code, metadata) = match provider.named(&name) {
        Ok(named) => named,
        Err(problem) => return lnurl_answer(Err(problem)),
    };
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let invoice = provider
        .donate_committing(&code, amount, &metadata, source)
        .await;
    lnurl_answer(invoice.map(|pr| json!({ "pr": pr, "routes": [] })))
}

/// A [`Problem`] answered with its status.
#[derive(Debug)]
struct Failure(Problem);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(self.0)).into_response()
    }
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self(problem)
    }
}

impl From<JsonRejection> for Failure {
    fn from(rejection: JsonRejection) -> Self {
        Self(Problem::invalid(rejection.body_text()))
    }
}

impl From<licash_swaps::Error> for Failure {
    fn from(e: licash_swaps::Error) -> Self {
        tracing::error!(error = %e, "request failed");
        Self(Problem::new(
            Code::Unavailable,
            "the provider cannot serve now",
        ))
    }
}

type Answer<T> = Result<Json<T>, Failure>;

type Shared<T, C> = State<Arc<Served<T, C>>>;

async fn info<T: Transport + 'static, C>(State(served): Shared<T, C>) -> Answer<swaps::Info> {
    let provider = Arc::clone(&served.provider);
    let mut info = tokio::task::spawn_blocking(move || provider.info())
        .await
        .map_err(|e| Failure(Problem::new(Code::Unavailable, e.to_string())))??;
    if served.chain.is_none() {
        info.chain = None;
        info.deposits = None;
        info.features
            .retain(|f| f != swaps::FEATURE_PTLC && f != private::FEATURE);
    }
    // Up to what its node's channels pay now.
    info.lightning = served.provider.lightning_now().await;
    info.nostr = served.nostr.clone();
    Ok(Json(info))
}

async fn take<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    body: Result<Json<Request>, JsonRejection>,
) -> Answer<Swap> {
    let Json(request) = body?;
    let swap = served.provider.take(&request).await.inspect_err(|p| {
        tracing::debug!(code = ?p.code, message = %p.message, "swap declined");
    })?;
    Ok(Json(swap))
}

/// Give up a client's lock the provider has no use for
/// ([`Provider::release`]).
async fn release<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    body: Result<Json<swaps::ReleaseRequest>, JsonRejection>,
) -> Answer<swaps::Released> {
    let Json(request) = body?;
    let released = served.provider.release(&request).await.inspect_err(|p| {
        tracing::debug!(code = ?p.code, message = %p.message, "lock not released");
    })?;
    Ok(Json(released))
}

async fn state<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
) -> Answer<Swap> {
    let id = licash_api::lock_id(&id)?;
    match served.provider.swap(&id)? {
        Some(swap) => Ok(Json(swap)),
        None => Err(Problem::new(Code::UnknownLock, "no such swap").into()),
    }
}

async fn take_payout<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    body: Result<Json<ChainRequest>, JsonRejection>,
) -> Answer<ChainSwap> {
    let Json(request) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no payouts on Bitcoin").into());
    };
    let payout = served
        .provider
        .take_payout(&request, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "payout declined");
        })?;
    Ok(Json(payout))
}

async fn payout_state<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
) -> Answer<ChainSwap> {
    let id = licash_api::lock_id(&id)?;
    match served.provider.payout(&id)? {
        Some(payout) => Ok(Json(payout)),
        None => Err(Problem::new(Code::UnknownLock, "no such payout").into()),
    }
}

/// Sign a client's claim of its payout's coin by the coin's key path, told
/// the payout's preimage ([`Provider::cosign_payout`]).
async fn cosign_payout<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
    body: Result<Json<swaps::PayoutCosign>, JsonRejection>,
) -> Answer<licash_api::CosignPart> {
    let id = licash_api::lock_id(&id)?;
    let Json(ask) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no payouts on Bitcoin").into());
    };
    let part = served
        .provider
        .cosign_payout(&id, &ask, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "payout's claim not cosigned");
        })?;
    Ok(Json(part))
}

/// Pay an invoice, declined unless the provider pays them
/// ([`Provider::pay_lightning`]).
async fn take_invoice<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    body: Result<Json<LightningRequest>, JsonRejection>,
) -> Answer<LightningSwap> {
    let Json(request) = body?;
    let payment = served
        .provider
        .take_invoice(&request)
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "invoice declined");
        })?;
    Ok(Json(payment))
}

/// Whether it would pay an invoice for a lock at one of its hubs, locking
/// and recording nothing.
async fn quote_invoice<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Admission(source): Admission,
    body: Result<Json<swaps::LightningQuote>, JsonRejection>,
) -> Answer<swaps::LightningQuoted> {
    let Json(quote) = body?;
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let quoted = served
        .provider
        .quote_invoice(&quote, source)
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "invoice not quoted");
        })?;
    Ok(Json(quoted))
}

async fn invoice_state<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
) -> Answer<LightningSwap> {
    let id = licash_api::lock_id(&id)?;
    match served.provider.invoice(&id)? {
        Some(payment) => Ok(Json(payment)),
        None => Err(Problem::new(Code::UnknownLock, "no such payment").into()),
    }
}

async fn take_receive<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Admission(source): Admission,
    body: Result<Json<ReceiveRequest>, JsonRejection>,
) -> Answer<Receiving> {
    let Json(request) = body?;
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let receiving = served
        .provider
        .receive(&request, source)
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "receipt declined");
        })?;
    Ok(Json(receiving))
}

async fn receive_state<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
) -> Answer<ReceiveStatus> {
    let hash = licash_api::hash_of(&hash)?;
    match served.provider.receive_status(&hash)? {
        Some(status) => Ok(Json(status)),
        None => Err(Problem::new(Code::UnknownLock, "no receipt under this hash").into()),
    }
}

/// Take a deposit on Bitcoin, declined unless the provider takes them
/// ([`Provider::take_deposits`]) on a chain.
async fn take_deposit<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Admission(source): Admission,
    body: Result<Json<DepositRequest>, JsonRejection>,
) -> Answer<Depositing> {
    let Json(request) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let depositing = served
        .provider
        .deposit(&request, source, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "deposit declined");
        })?;
    Ok(Json(depositing))
}

async fn deposit_state<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
) -> Answer<ReceiveStatus> {
    let hash = licash_api::hash_of(&hash)?;
    match served.provider.deposit_status(&hash)? {
        Some(status) => Ok(Json(status)),
        None => Err(Problem::new(Code::UnknownLock, "no deposit under this hash").into()),
    }
}

/// The wallet of a deposit tells of its coin: the provider locks once it
/// checked it.
async fn deposit_funded<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
    body: Result<Json<Funding>, JsonRejection>,
) -> Answer<ReceiveStatus> {
    let hash = licash_api::hash_of(&hash)?;
    let Json(funding) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let status = served
        .provider
        .deposit_funded(&hash, &funding, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "deposit's coin refused");
        })?;
    Ok(Json(status))
}

/// The provider's claim of a deposit's coin by the key path for its wallet
/// to sign ([`Provider::cosign_deposit`]).
async fn cosign_deposit<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
    body: Result<Json<licash_api::CosignStart>, JsonRejection>,
) -> Answer<licash_api::CosignOffer> {
    let hash = licash_api::hash_of(&hash)?;
    let Json(ask) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let offer = served
        .provider
        .cosign_deposit(&hash, &ask, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "deposit's claim not offered");
        })?;
    Ok(Json(offer))
}

/// A deposit's claim by the key path, signed by its wallet
/// ([`Provider::deposit_swept`]).
async fn deposit_swept<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
    body: Result<Json<licash_api::Cosigned>, JsonRejection>,
) -> Answer<Value> {
    let hash = licash_api::hash_of(&hash)?;
    let Json(ask) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    served
        .provider
        .deposit_swept(&hash, &ask, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "deposit's claim refused");
        })?;
    Ok(Json(json!({})))
}

/// Take a payout whose claim is paid for by a point lock
/// ([`Provider::take_ptlc_payout`]).
async fn take_ptlc_payout<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    body: Result<Json<ChainRequest>, JsonRejection>,
) -> Answer<ChainSwap> {
    let Json(request) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no payouts on Bitcoin").into());
    };
    let payout = served
        .provider
        .take_ptlc_payout(&request, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "point payout declined");
        })?;
    Ok(Json(payout))
}

/// A step of the signing of a point payout's claim
/// ([`Provider::sign_ptlc_payout`]).
async fn sign_ptlc_payout<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
    body: Result<Json<swaps::PtlcSign>, JsonRejection>,
) -> Answer<swaps::PtlcReply> {
    let id = licash_api::lock_id(&id)?;
    let Json(step) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no payouts on Bitcoin").into());
    };
    let reply = served
        .provider
        .sign_ptlc_payout(&id, &step, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "point payout's claim not signed");
        })?;
    Ok(Json(reply))
}

/// Take a deposit on Bitcoin paying up to eight point locks
/// ([`Provider::split_deposit`]): only one already recorded, so a retry
/// answers as before. New ones go to [`private::DEPOSIT`].
async fn split_deposit<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Admission(source): Admission,
    body: Result<Json<swaps::SplitDeposit>, JsonRejection>,
) -> Answer<Depositing> {
    let Json(request) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    if let Ok(id) = request.id() {
        if served.provider.deposit_record(&id)?.is_none() {
            return Err(Problem::new(
                Code::Declined,
                format!(
                    "new point-lock splits are not quoted here: use the {} feature at {}",
                    private::FEATURE,
                    private::DEPOSIT,
                ),
            )
            .into());
        }
    }
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let depositing = served
        .provider
        .split_deposit(&request, source, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "split deposit declined");
        })?;
    Ok(Json(depositing))
}

/// A step of the signing of a split deposit's sweep
/// ([`Provider::sign_ptlc_deposit`]).
async fn sign_ptlc_deposit<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
    body: Result<Json<swaps::PtlcSign>, JsonRejection>,
) -> Answer<swaps::PtlcReply> {
    let hash = licash_api::hash_of(&hash)?;
    let Json(step) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let reply = served
        .provider
        .sign_ptlc_deposit(&hash, &step, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "split deposit's sweep not signed");
        })?;
    Ok(Json(reply))
}

/// The tickets of a split deposit, for its depositor
/// ([`Provider::deposit_tickets`]).
async fn deposit_tickets<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
) -> Answer<swaps::Tickets> {
    let hash = licash_api::hash_of(&hash)?;
    Ok(Json(served.provider.deposit_tickets(&hash)?))
}

/// Take a confidential split deposit ([`Provider::private_deposit`]).
async fn private_deposit<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Admission(source): Admission,
    body: Result<Json<private::Deposit>, JsonRejection>,
) -> Answer<Depositing> {
    let Json(request) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let source = source.as_ref().map(AdmissionSource::as_bytes);
    let depositing = served
        .provider
        .private_deposit(&request, source, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "private deposit declined");
        })?;
    Ok(Json(depositing))
}

/// The challenge of a funded private deposit ([`Provider::private_challenge`]).
async fn private_challenge<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
) -> Answer<private::Challenge> {
    let hash = licash_api::hash_of(&hash)?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let challenge = served
        .provider
        .private_challenge(&hash, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "private challenge declined");
        })?;
    Ok(Json(challenge))
}

/// The client's proof of a private deposit's challenge
/// ([`Provider::prove_private_deposit`]).
async fn prove_private_deposit<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(hash): Path<String>,
    body: Result<Json<private::Proof>, JsonRejection>,
) -> Answer<ReceiveStatus> {
    let hash = licash_api::hash_of(&hash)?;
    let Json(proof) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no deposits on Bitcoin").into());
    };
    let status = served
        .provider
        .prove_private_deposit(&hash, &proof, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "private deposit's proof refused");
        })?;
    Ok(Json(status))
}

/// Take a payout of a private lock, which only the holder of its key may
/// follow and sign ([`Provider::take_private_payout`]).
async fn take_private_payout<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    body: Result<Json<private::Authorized<ChainRequest>>, JsonRejection>,
) -> Answer<ChainSwap> {
    let Json(ask) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no payouts on Bitcoin").into());
    };
    let payout = served
        .provider
        .take_private_payout(&ask, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "private payout declined");
        })?;
    Ok(Json(payout))
}

/// Where a private payout stands, for the holder of its key
/// ([`Provider::private_payout`]).
async fn private_payout<T: Transport + 'static, C>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
    body: Result<Json<private::Authorized<()>>, JsonRejection>,
) -> Answer<ChainSwap> {
    let id = licash_api::lock_id(&id)?;
    let Json(ask) = body?;
    Ok(Json(served.provider.private_payout(&id, &ask)?))
}

/// A step of the signing of a private payout's claim
/// ([`Provider::sign_private_payout`]).
async fn sign_private_payout<T: Transport + 'static, C: Chain>(
    State(served): Shared<T, C>,
    Path(id): Path<String>,
    body: Result<Json<private::Authorized<swaps::PtlcSign>>, JsonRejection>,
) -> Answer<swaps::PtlcReply> {
    let id = licash_api::lock_id(&id)?;
    let Json(ask) = body?;
    let Some(chain) = &served.chain else {
        return Err(Problem::new(Code::Declined, "no payouts on Bitcoin").into());
    };
    let reply = served
        .provider
        .sign_private_payout(&id, &ask, chain.as_ref())
        .await
        .inspect_err(|p| {
            tracing::debug!(code = ?p.code, message = %p.message, "private payout's claim not signed");
        })?;
    Ok(Json(reply))
}

/// How often the canceled are forgotten ([`Provider::forget_canceled`]).
const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);

/// Take the swaps of `provider` on every `every`, and alert of the hubs it
/// holds too little at to swap to, for good.
pub async fn step<T: Transport + 'static>(provider: Arc<Provider<T>>, every: Duration) {
    // When the canceled were last forgotten, and whether some were: every
    // hour, and on each step while a backlog drains.
    let mut forgot: Option<(std::time::Instant, bool)> = None;
    loop {
        if forgot.is_none_or(|(at, some)| some || at.elapsed() >= FORGET_EVERY) {
            let now = licash_store::now();
            let forgotten = provider.forget_canceled(now).unwrap_or_else(|e| {
                tracing::warn!("forgetting the canceled: {e}");
                0
            });
            if forgotten > 0 {
                tracing::info!(
                    forgotten,
                    "canceled donations, receipts and deposits forgotten"
                );
            }
            forgot = Some((std::time::Instant::now(), forgotten > 0));
        }
        match provider.step().await {
            Ok(pending) => {
                for (id, reason) in pending {
                    tracing::debug!(%id, reason, "swap pending");
                }
            }
            Err(e) => tracing::warn!("taking the swaps on: {e}"),
        }
        // Shared by standalone and hub-embedded providers. Maintenance
        // never prevents pending swaps from being advanced next round.
        // The notes its hubs know the amounts of (swaps paid in public) are
        // paid to itself, to hide them.
        if let Err(e) = provider.refresh().await {
            tracing::info!("refreshing the notes deferred: {e}");
        }
        match provider.check_stock() {
            Ok(short) => {
                for hub in short {
                    tracing::warn!(%hub, "too little held to swap to it");
                }
            }
            Err(e) => tracing::warn!("checking what it holds: {e}"),
        }
        match provider.check_leads() {
            Ok(long) => {
                for hub in long {
                    tracing::warn!(%hub, "a lead usual wallets refuse: no swaps to it from them");
                }
            }
            Err(e) => tracing::warn!("checking its leads: {e}"),
        }
        match provider.check_payouts() {
            Ok(true) => tracing::warn!("too few coins on Bitcoin to pay out"),
            Ok(false) => {}
            Err(e) => tracing::warn!("checking its coins on Bitcoin: {e}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Follow the payouts of `provider` on `chain` every `every`, for good.
pub async fn follow<T: Transport + 'static, C: Chain>(
    provider: Arc<Provider<T>>,
    chain: Arc<C>,
    every: Duration,
) {
    loop {
        match provider.follow_payouts(chain.as_ref()).await {
            Ok(pending) => {
                for (id, reason) in pending {
                    tracing::debug!(%id, reason, "payout pending");
                }
            }
            Err(e) => tracing::warn!("following the payouts: {e}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Follow the deposits on Bitcoin of `provider` on `chain` every `every`,
/// for good: lock each told of to its wallet, and claim its coin once the
/// wallet claimed.
pub async fn take_deposits<T: Transport + 'static, C: Chain>(
    provider: Arc<Provider<T>>,
    chain: Arc<C>,
    every: Duration,
) {
    loop {
        match provider.follow_deposits(chain.as_ref()).await {
            Ok(pending) => {
                for (hash, reason) in pending {
                    tracing::debug!(%hash, reason, "deposit pending");
                }
            }
            Err(e) => tracing::warn!("following the deposits: {e}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Follow the Lightning payments of `provider` on its node every `every`,
/// for good: a payment's preimage claims its client's lock as soon as it
/// is bought.
pub async fn pay_invoices<T: Transport + 'static>(provider: Arc<Provider<T>>, every: Duration) {
    loop {
        match provider.follow_invoices().await {
            Ok(pending) => {
                for (id, reason) in pending {
                    tracing::debug!(%id, reason, "payment pending");
                }
            }
            Err(e) => tracing::warn!("following the Lightning payments: {e}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Follow the receipts over Lightning of `provider` every `every`, for
/// good: lock each paid on to its wallet, settle or cancel.
pub async fn take_receives<T: Transport + 'static>(provider: Arc<Provider<T>>, every: Duration) {
    loop {
        match provider.follow_receives().await {
            Ok(pending) => {
                for (hash, reason) in pending {
                    tracing::debug!(%hash, reason, "receipt pending");
                }
            }
            Err(e) => tracing::warn!("following the receipts: {e}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Follow the donations of `provider` every `every`, for good: pay each
/// payee once its invoice is paid, settle or cancel, and mail the payments
/// due to their payees' mailboxes on relays reached through `route`.
pub async fn take_donations<T: Transport + 'static>(
    provider: Arc<Provider<T>>,
    route: Route,
    every: Duration,
) {
    loop {
        match provider.follow_donations().await {
            Ok(pending) => {
                for (hash, reason) in pending {
                    tracing::debug!(%hash, reason, "donation pending");
                }
            }
            Err(e) => tracing::warn!("following the donations: {e}"),
        }
        match provider.wallet().delivering() {
            Ok(0) => {}
            Ok(_) => {
                let route = route.clone();
                match licash_nostr::wallet::deliver(provider.wallet(), || Ok(route)).await {
                    Ok(delivered) => {
                        for (id, why) in delivered.failed {
                            tracing::warn!(%id, why, "a payment to mail to its payee, again later");
                        }
                    }
                    Err(e) => tracing::warn!("mailing payments to their payees: {e:#}"),
                }
            }
            Err(e) => tracing::warn!("payments to mail: {e}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// How often the peers a provider pays invoices in notes through are asked
/// what they say of themselves, and looked for on Nostr.
pub const PEERS_EVERY: Duration = Duration::from_secs(300);

/// How soon the peers are asked again first when one did not answer as it
/// should, twice as long each time after until [`PEERS_EVERY`]: one
/// starting as the provider does, say, is paid through soon after it does.
pub const PEERS_RETRY: Duration = Duration::from_secs(30);

/// Ask the peers of `provider` what they say of themselves every
/// [`PEERS_EVERY`] ([`PEERS_RETRY`] after one did not answer), for good,
/// first learning those announced on `announced`'s
/// relays, reached through its route, for its wallet's network, if given
/// ([`Provider::learn_peers`]).
pub async fn follow_peers<T: Transport + 'static>(
    provider: Arc<Provider<T>>,
    announced: Option<(Vec<String>, Route)>,
) {
    let network = provider.wallet().network().name().to_owned();
    let watch = match &announced {
        Some((relays, route)) => {
            match licash_nostr::watch::Watch::open(relays, route, Role::Swaps, &network).await {
                Ok(watch) => Some(watch),
                Err(e) => {
                    tracing::warn!("looking for peers on Nostr: {e:#}");
                    None
                }
            }
        }
        None => None,
    };
    let mut retry = PEERS_RETRY;
    loop {
        if let Some(watch) = &watch {
            match watch.found().await {
                Ok(found) => {
                    let announced: Vec<(String, String)> = (found.iter())
                        .flat_map(|f| {
                            f.announcement
                                .urls
                                .iter()
                                .map(|url| (url.clone(), f.key.clone()))
                        })
                        .collect();
                    provider.learn_peers(&announced);
                }
                Err(e) => tracing::debug!("looking for peers on Nostr: {e:#}"),
            }
        }
        let failed = provider.refresh_peers().await;
        for (url, why) in &failed {
            tracing::info!(%url, why, "a peer not paid through now");
        }
        let wait = match failed.is_empty() {
            true => PEERS_EVERY,
            false => retry,
        };
        retry = match failed.is_empty() {
            true => PEERS_RETRY,
            false => (retry * 2).min(PEERS_EVERY),
        };
        tokio::time::sleep(wait).await;
    }
}

/// Announce `provider` at `urls`, named `name`, on `relays` reached through
/// `route`, for good, for its wallet's network.
pub async fn announce<T: Transport + 'static>(
    provider: Arc<Provider<T>>,
    relays: Vec<String>,
    route: Route,
    urls: Vec<String>,
    name: Option<String>,
) {
    let network = provider.wallet().network().name().to_owned();
    let secret = match provider.nostr_secret() {
        Ok(secret) => secret,
        Err(e) => return tracing::error!("announcing on Nostr: {e}"),
    };
    let announcement = Announcement {
        urls,
        network,
        name,
    };
    match Announcer::new(&secret, Role::Swaps, &relays, &route).await {
        Ok(announcer) => announcer.run(announcement).await,
        Err(e) => tracing::error!("announcing on Nostr: {e:#}"),
    }
}
