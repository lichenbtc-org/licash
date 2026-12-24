//! How the applications reach hubs and swap providers: HTTP(S), directly,
//! through a proxy such as Tor's SOCKS port, or, with the `tor` feature,
//! through a Tor client of their own.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::Context;
use licash_wallet::{Response, Transport};

/// The `User-Agent` of every request: the major version alone, so that no
/// server learns which release, with which flaws, a wallet runs. The
/// Tor client's own, so that requests over it and not look alike.
#[cfg(feature = "tor")]
pub const USER_AGENT: &str = licash_tor::USER_AGENT;
#[cfg(not(feature = "tor"))]
pub const USER_AGENT: &str = concat!("licash/", env!("CARGO_PKG_VERSION_MAJOR"));

/// How long an onion service standing in for a hub has to open a stream
/// before the hub's own URL is asked instead, still over Tor.
#[cfg(feature = "tor")]
const ONION_OPEN: Duration = Duration::from_secs(30);

tokio::task_local! {
    /// The clients `X-Forwarded-For` names, of requests made for them.
    static FORWARDED_FOR: String;
}

/// `f`, its direct requests (never over Tor) naming `chain` in their
/// `X-Forwarded-For`: those a service makes for its own clients, as a
/// proxy of theirs, for a hub trusting it as one to count each by their
/// own address. `chain` is the addresses, comma separated, the last of
/// them the client's TCP peer.
pub async fn forwarding_for<F: std::future::Future>(chain: String, f: F) -> F::Output {
    FORWARDED_FOR.scope(chain, f).await
}

/// How long an onion service whose stream did not open is passed over.
const ONION_RESTS: Duration = Duration::from_secs(10 * 60);

/// How long a host that did not answer is passed over in the background
/// ([`licash_wallet::in_background`]), by how many times in a row: the
/// last for every time after. Asked by someone waiting, it is asked still.
const RESTS: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];

/// How long the fastest answer of a host stands for how fast it answers:
/// one taking longer replaces it after.
const FASTEST_FOR: Duration = Duration::from_secs(5 * 60);

/// The most hosts whose answers are remembered, past which the one told
/// of longest ago is forgotten: anyone may announce new peers to a swap
/// provider each round.
const MOST_HOSTS: usize = 1024;

/// The most an answer may hold: far above any grant.
const MAX_ANSWER: usize = 4 << 20;

/// How long a [`Transport::download`] may take: its answer is large.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);

/// How long an answer may take, but for sending a large body.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

/// A body larger than this is given time to be sent ([`sending`]).
const LARGE_BODY: usize = 1 << 20;

/// The slowest a large body is sent, in bytes a second: Tor's slowest
/// circuits, from a phone.
const SLOWEST_SEND: usize = 32 << 10;

/// How long POSTing `bytes` and its answer may take, if that is longer
/// than a client's own: an instance of a contract's opening, 25 MB on
/// BN254, has 15 minutes, and one of 66 MB on BLS12-381, 35.
fn sending(bytes: usize) -> Option<Duration> {
    let secs = (bytes / SLOWEST_SEND) as u64;
    (bytes > LARGE_BODY).then(|| ANSWER_TIMEOUT + Duration::from_secs(secs))
}

/// A wallet's [`Transport`] over HTTP(S).
pub struct Http {
    route: Route,
    onions: Onions,
    hosts: Hosts,
}

/// How each host answered, by origin.
#[derive(Default)]
struct Hosts(Mutex<HashMap<String, Host>>);

struct Host {
    /// How many requests in a row got no answer, and when the last.
    unanswered: Option<(usize, Instant)>,
    /// The fastest answer lately, and when.
    fastest: Option<(Duration, Instant)>,
    /// When it was last told of.
    told: Instant,
}

impl Hosts {
    /// How much longer `origin` rests at `now`, if it does: passed over
    /// in the background since it did not answer.
    fn left(&self, origin: &str, now: Instant) -> Option<Duration> {
        let hosts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (times, since) = hosts.get(origin)?.unanswered?;
        let rest = RESTS[(times - 1).min(RESTS.len() - 1)];
        (since + rest)
            .checked_duration_since(now)
            .filter(|left| !left.is_zero())
    }

    /// That `origin` answered at `now` in `took`, or did not (None): then
    /// it rests longer.
    fn answered(&self, origin: &str, took: Option<Duration>, now: Instant) {
        let mut hosts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if hosts.len() >= MOST_HOSTS && !hosts.contains_key(origin) {
            let oldest = hosts
                .iter()
                .min_by_key(|(_, host)| host.told)
                .map(|(origin, _)| origin.clone());
            if let Some(oldest) = oldest {
                hosts.remove(&oldest);
            }
        }
        let host = hosts.entry(origin.to_owned()).or_insert(Host {
            unanswered: None,
            fastest: None,
            told: now,
        });
        host.told = now;
        let Some(took) = took else {
            let times = host.unanswered.map_or(0, |(times, _)| times);
            host.unanswered = Some((times + 1, now));
            return;
        };
        host.unanswered = None;
        let faster = host.fastest.is_none_or(|(fastest, at)| {
            took <= fastest || now.saturating_duration_since(at) >= FASTEST_FOR
        });
        if faster {
            host.fastest = Some((took, now));
        }
    }

    /// The fastest `origin` answered within [`FASTEST_FOR`] of `now`.
    fn fastest(&self, origin: &str, now: Instant) -> Option<Duration> {
        let hosts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (took, at) = hosts.get(origin)?.fastest?;
        (now.saturating_duration_since(at) < FASTEST_FOR).then_some(took)
    }
}

/// The path of `url`, without its query or fragment: what a request asked,
/// as diagnostics tell it, leaving out what a query may carry.
fn path(url: &str) -> &str {
    let rest = &url[origin(url).len()..];
    match &rest[..rest.find(['?', '#']).unwrap_or(rest.len())] {
        "" => "/",
        path => path,
    }
}

/// A request's end told as a diagnostic, to time a command's requests one
/// by one (`RUST_LOG=licash_transport=debug`): which it was, by its path
/// alone, the bytes each way, and how long its answer took, its stream or
/// connection opened included. `sent` is a POST's body, none a GET.
fn tell(url: &str, sent: Option<usize>, answer: &Result<Response, String>, took: Duration) {
    let (method, sent) = match sent {
        Some(bytes) => ("POST", bytes),
        None => ("GET", 0),
    };
    let (origin, path) = (origin(url), path(url));
    let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    // Read as it is asked, in the lane it is asked in.
    let lane = licash_wallet::current_lane();
    match answer {
        Ok(answer) => tracing::debug!(
            method,
            origin,
            path,
            sent,
            status = answer.status,
            received = answer.body.len(),
            ms,
            ?lane,
            "asked"
        ),
        Err(error) => {
            tracing::debug!(method, origin, path, sent, ms, ?lane, %error, "asked, no answer")
        }
    }
}

/// The scheme, host and port of `url`, as hosts rest by.
fn origin(url: &str) -> &str {
    let after = url.find("://").map_or(0, |i| i + 3);
    let end = url[after..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| after + i);
    &url[..end]
}

/// Onion services standing in for hubs' own URLs, over Tor only: by the
/// hub's URL, the onion service's and when a stream to it last did not
/// open.
#[derive(Default)]
struct Onions(Mutex<HashMap<String, (String, Option<Instant>)>>);

impl Onions {
    /// `onion` for the hub at `base`, if both are as [`Http::set_onion`]
    /// takes them, the one known kept otherwise; none if None: whether
    /// taken. The same again keeps resting if it rests.
    fn set(&self, base: &str, onion: Option<&str>) -> bool {
        let base = base.trim_end_matches('/');
        let mut onions = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(onion) = onion else {
            onions.remove(base);
            return false;
        };
        // Not for a hub over plain HTTP: what it says of itself crosses a
        // Tor exit unauthenticated, and its URLs are not in its proof.
        let usable = !base.contains(char::is_whitespace)
            && base.starts_with("https://")
            && !onion_host(base);
        let Some(onion) = onion_url(onion).filter(|_| usable) else {
            return false;
        };
        if onions.get(base).is_none_or(|(known, _)| *known != onion) {
            onions.insert(base.to_owned(), (onion, None));
        }
        true
    }

    /// For `url`, the hub's URL it is under, the longest, and `url` at the
    /// onion service standing in for it, unless that one rests since it
    /// did not open.
    #[cfg_attr(not(feature = "tor"), allow(dead_code))]
    fn route(&self, url: &str, now: Instant) -> Option<(String, String)> {
        let onions = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (base, (onion, unopened), rest) = onions
            .iter()
            .filter_map(|(base, known)| {
                let rest = url.strip_prefix(base.as_str())?;
                rest.starts_with('/').then_some((base, known, rest))
            })
            .max_by_key(|(base, _, _)| base.len())?;
        let resting = unopened.is_some_and(|at| now.saturating_duration_since(at) < ONION_RESTS);
        (!resting).then(|| (base.clone(), format!("{onion}{rest}")))
    }

    /// That a stream to the onion service for `base` did not open at `now`.
    #[cfg_attr(not(feature = "tor"), allow(dead_code))]
    fn unopened(&self, base: &str, now: Instant) {
        let mut onions = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, unopened)) = onions.get_mut(base) {
            *unopened = Some(now);
        }
    }
}

/// `url` if that of an onion service as a hub names its own: `http://`, a
/// v3 address and a port at most, no path; in lower case, without a
/// trailing `/`.
fn onion_url(url: &str) -> Option<String> {
    let url = url.trim().to_ascii_lowercase();
    let rest = url.strip_prefix("http://")?.trim_end_matches('/');
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let address = host.strip_suffix(".onion")?;
    let v3 = address.len() == 56
        && address
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b));
    let port = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p > 0));
    (v3 && port).then(|| format!("http://{rest}"))
}

/// Whether the host of `url` is an onion service.
fn onion_host(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or(url);
    let host = host.split(['/', ':', '?', '#']).next().unwrap_or(host);
    host.to_ascii_lowercase().ends_with(".onion")
}

/// The most redirects followed for one request.
const MAX_REDIRECTS: usize = 5;

/// The redirects followed directly: at most [`MAX_REDIRECTS`], each to
/// where a request may be sent first ([`redirect_to`]). A redirect answered
/// otherwise fails the request.
fn redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(format!("more than {MAX_REDIRECTS} redirects"));
        }
        match redirect_to(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(why) => attempt.error(why),
        }
    })
}

/// Whether a redirect may lead to `url`: over HTTPS, or HTTP to an onion
/// service, and to a host that may be public, so that a server cannot
/// send a wallet over plain HTTP, or to this machine or its network.
fn redirect_to(url: &reqwest::Url) -> Result<(), String> {
    let host = url.host_str().unwrap_or_default();
    let onion = host.to_ascii_lowercase().ends_with(".onion");
    if !(url.scheme() == "https" || (url.scheme() == "http" && onion)) {
        return Err(format!(
            "a redirect to {url}: neither HTTPS nor an onion service"
        ));
    }
    if !licash_api::host::public_host(host) {
        return Err(format!("a redirect to {url}: not a public host"));
    }
    Ok(())
}

/// Resolves a destination here, directly or for SOCKS: to the addresses it may
/// be reached at ([`licash_api::host::vetted`]), once, those connected to.
/// A redirect's host is resolved so too. An IP address is not resolved,
/// connected to as given.
struct Vetted;

impl reqwest::dns::Resolve for Vetted {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let vetted = vetted_lookup(&host, || system_lookup(&host)).await?;
            Ok(Box::new(vetted.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

type Found = Result<Vec<std::net::SocketAddr>, Box<dyn std::error::Error + Send + Sync>>;

/// `host` resolved by the system. The port is the URL's, set as it connects.
async fn system_lookup(host: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
    Ok(tokio::net::lookup_host((host, 0)).await?.collect())
}

/// What `lookup` finds of `host`, unless it is an onion address
/// ([`needs_tor`]): then `lookup` is never called, the one place a name
/// reaches the system's resolver.
async fn lookup_but_onion<F, Fut>(host: &str, lookup: F) -> Found
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<Vec<std::net::SocketAddr>>>,
{
    needs_tor(host)?;
    Ok(lookup().await?)
}

async fn vetted_lookup<F, Fut>(host: &str, lookup: F) -> Found
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<Vec<std::net::SocketAddr>>>,
{
    Ok(licash_api::host::vetted(
        host,
        lookup_but_onion(host, lookup).await?,
    )?)
}

/// Resolves only the operator's proxy when it resolves destinations itself.
struct Local;

impl reqwest::dns::Resolve for Local {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found = lookup_but_onion(&host, || system_lookup(&host)).await?;
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// An onion address asked for where its name would be resolved here, by
/// the system: not looked up, nor connected to.
#[derive(Debug, PartialEq, Eq)]
pub struct NeedsTor(String);

impl std::fmt::Display for NeedsTor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is an onion address, it needs Tor or a socks5h:// proxy, and is never looked up through the system's DNS",
            self.0
        )
    }
}

impl std::error::Error for NeedsTor {}

/// Whether `host` is an onion service's: any subdomain of `onion`, in any
/// case, with or without a trailing dot.
fn is_onion(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "onion" || host.ends_with(".onion")
}

/// An error if `host` is an onion address, which only Tor, or a proxy
/// resolving names itself, can reach.
fn needs_tor(host: &str) -> Result<(), NeedsTor> {
    match is_onion(host) {
        true => Err(NeedsTor(host.to_owned())),
        false => Ok(()),
    }
}

enum Route {
    Direct {
        client: reqwest::Client,
        /// Whether names are resolved here (directly, or through a `socks5://`
        /// proxy) rather than by the proxy.
        local_names: bool,
    },
    #[cfg(feature = "tor")]
    Tor(licash_tor::Tor),
}

/// Whether a request through `proxy` has its host resolved here: SOCKS
/// proxies given by `socks5://` and `socks4://` leave it to the client, and
/// `socks5h://`, `socks4a://` and HTTP proxies to the proxy.
fn resolves_locally(proxy: &str) -> bool {
    let scheme = proxy.split("://").next().unwrap_or_default();
    matches!(scheme.to_ascii_lowercase().as_str(), "socks5" | "socks4")
}

impl Http {
    /// Through `proxy` if given, e.g. `socks5h://127.0.0.1:9050`, else
    /// directly: never through a proxy the environment names unasked.
    pub fn new(proxy: Option<&str>) -> anyhow::Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(90))
            .redirect(redirects())
            .user_agent(USER_AGENT);
        let local_names = proxy.is_none_or(resolves_locally);
        client = match proxy {
            Some(proxy) => {
                let proxy = reqwest::Proxy::all(proxy).context("the proxy URL")?;
                let client = client.proxy(proxy);
                if local_names {
                    client.dns_resolver(Vetted)
                } else {
                    client.dns_resolver(Local)
                }
            }
            None => client.no_proxy().dns_resolver(Vetted),
        };
        // Android's verifier needs the application's Java side: Mozilla's
        // roots instead, as for Tor.
        #[cfg(target_os = "android")]
        {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let tls = rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            client = client.tls_backend_preconfigured(tls);
        }
        Ok(Self {
            route: Route::Direct {
                client: client.build()?,
                local_names,
            },
            onions: Onions::default(),
            hosts: Hosts::default(),
        })
    }

    /// Through `tor`, a Tor client of the application's own, to onion
    /// services and to the clear web alike.
    #[cfg(feature = "tor")]
    pub fn tor(tor: licash_tor::Tor) -> Self {
        Self {
            route: Route::Tor(tor),
            onions: Onions::default(),
            hosts: Hosts::default(),
        }
    }

    /// Reach the hub at `base` at `onion` instead, an onion service it
    /// names as its own, while over Tor: back at `base`, still over Tor,
    /// when a stream to `onion` does not open, and for a while after. None
    /// forgets the one known. Whether taken, the one known kept if not:
    /// never directly, nor for a `base` that is an onion service itself,
    /// nor an `onion` but `http://`, a v3 address and a port at most, nor
    /// a `base` but `https://`. Only for a hub the caller trusts, of what
    /// it said of itself: an onion service named by anyone else could
    /// stand in for the hub. One that opens but is not the hub's stays
    /// until set otherwise, its answers going to the caller.
    pub fn set_onion(&self, base: &str, onion: Option<&str>) -> bool {
        !matches!(self.route, Route::Direct { .. }) && self.onions.set(base, onion)
    }

    /// How much longer the host of `url` is passed over in the background,
    /// since it did not answer, if it is.
    pub fn resting(&self, url: &str) -> Option<Duration> {
        self.hosts.left(origin(url), Instant::now())
    }

    /// How fast the host of `url` answers: its fastest answer of the last
    /// minutes, a round trip on a connection or circuit already open
    /// rather than one opened for it. None if it answered none lately.
    pub fn answers_in(&self, url: &str) -> Option<Duration> {
        self.hosts.fastest(origin(url), Instant::now())
    }
}

impl Transport for Http {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        // A large body on circuits of its own, as a download: sent beside
        // others to the same host.
        let timeout = body.as_ref().and_then(|b| sending(b.len()));
        let sent = body.as_ref().map(Vec::len);
        let told = url.to_owned();
        let origin = origin(url).to_owned();
        let exchange = self.exchange(url, body, MAX_ANSWER, timeout, timeout.is_some());
        // A host not answering lately: passed over in the background, not
        // waited on again for minutes, each answer or none told.
        async move {
            if licash_wallet::in_background_now() {
                if let Some(left) = self.hosts.left(&origin, Instant::now()) {
                    return Err(format!(
                        "{origin} did not answer lately, asked again in {} s",
                        left.as_millis().div_ceil(1000)
                    ));
                }
            }
            let asked = Instant::now();
            let answer = exchange.await;
            tell(&told, sent, &answer, asked.elapsed());
            let took = answer.is_ok().then(|| asked.elapsed());
            self.hosts.answered(&origin, took, Instant::now());
            answer
        }
    }

    fn download(
        &self,
        url: &str,
        max: usize,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        // Over Tor on circuits of its own: one carries only so much, and
        // downloads run beside each other.
        let told = url.to_owned();
        let exchange = self.exchange(url, None, max, Some(DOWNLOAD_TIMEOUT), true);
        async move {
            let asked = Instant::now();
            let answer = exchange.await;
            tell(&told, None, &answer, asked.elapsed());
            answer
        }
    }

    /// As if it did not answer: passed over in the background a while.
    fn gave_up(&self, url: &str) {
        self.hosts.answered(origin(url), None, Instant::now());
    }
}

/// What went wrong of a request, with why, which reqwest tells apart: a
/// timeout, a connection refused or reset ("error sending request" alone
/// says none of it). Without its URL, which the caller names.
fn failed(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut said = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(why) = source {
        let told = why.to_string();
        if !said.contains(&told) {
            said = format!("{said}: {told}");
        }
        source = why.source();
    }
    said
}

impl Http {
    /// `body` POSTed to `url`, or a GET: an answer of at most `max` bytes,
    /// in `timeout` if given rather than the client's own. Over Tor on
    /// circuits of its own if `apart` ([`licash_tor::Tor::apart`]).
    #[cfg_attr(not(feature = "tor"), allow(clippy::infallible_destructuring_match))]
    #[cfg_attr(not(feature = "tor"), allow(unused_variables))]
    fn exchange(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
        max: usize,
        timeout: Option<Duration>,
        apart: bool,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send + '_ {
        let mut refused = None;
        let client = match &self.route {
            Route::Direct {
                client,
                local_names,
            } => {
                // Told before any lookup or connection.
                if *local_names {
                    let host = reqwest::Url::parse(url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_owned));
                    refused = host.and_then(|host| needs_tor(&host).err());
                }
                client
            }
            #[cfg(feature = "tor")]
            Route::Tor(tor) => {
                let tor = if apart { tor.apart() } else { tor.clone() };
                let url = url.to_owned();
                let downloading = apart;
                let timeout = timeout.unwrap_or(licash_tor::TIMEOUT);
                let onion = self.onions.route(&url, Instant::now());
                // Boxed: Arti's futures are too deep a type to nest in the
                // callers'.
                let tor: futures_util::future::BoxFuture<'_, _> = Box::pin(async move {
                    // In the wallet's lane as it is first polled
                    // ([`licash_wallet::in_lane`]): a download on circuits
                    // of its own already.
                    let lane = licash_wallet::current_lane().filter(|_| !downloading);
                    let tor = tor.in_lane(lane);
                    if let Some((base, at)) = onion {
                        let opened =
                            tor.request_opened(&at, body.clone(), max, ONION_OPEN, timeout);
                        match opened.await {
                            Ok((status, body)) => return Ok(Response { status, body }),
                            // Its onion service may have had it: not again.
                            Err(licash_tor::Failed::Sent(why)) => return Err(why),
                            Err(licash_tor::Failed::Unsent(why)) => {
                                licash_wallet::progress::stage("Trying another route over Tor");
                                tracing::info!(%base, %why, "its onion service did not open, asking its own URL");
                                self.onions.unopened(&base, Instant::now());
                            }
                        }
                    }
                    let (status, body) = tor.request_for(&url, body, max, timeout).await?;
                    Ok(Response { status, body })
                });
                return futures_util::future::Either::Left(tor);
            }
        };
        let mut request = match body {
            Some(body) => client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body),
            None => client.get(url),
        };
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let direct = async move {
            if let Some(refused) = refused {
                return Err(refused.to_string());
            }
            // Read as it is sent, in the task it is sent from.
            if let Ok(chain) = FORWARDED_FOR.try_with(String::clone) {
                request = request.header("x-forwarded-for", chain);
            }
            let mut response = request.send().await.map_err(failed)?;
            let status = response.status().as_u16();
            let mut body = Vec::new();
            loop {
                let chunk = match response.chunk().await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    // A refusal is answered by its status alone: one whose
                    // body broke off is still given, with what came of it.
                    // As a server closes a connection whose request body it
                    // refused unread (a hub busy, 503), its reset may lose
                    // the answer's body after its head.
                    Err(e) if !response.status().is_success() => {
                        tracing::debug!(status, "an answer's body broke off: {}", failed(e));
                        break;
                    }
                    Err(e) => return Err(failed(e)),
                };
                if body.len() + chunk.len() > max {
                    return Err(format!("an answer over {max} bytes"));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(Response { status, body })
        };
        #[cfg(feature = "tor")]
        let direct = futures_util::future::Either::Right(direct);
        direct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The headers of the requests to a server answering each empty.
    async fn headers_seen(count: usize) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let seen = tokio::spawn(async move {
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).await.unwrap();
                    head.push(byte[0]);
                }
                seen.push(String::from_utf8(head).unwrap().to_lowercase());
                let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                stream.write_all(answer).await.unwrap();
            }
            seen
        });
        (url, seen)
    }

    #[tokio::test]
    async fn a_request_made_for_a_client_names_it_and_no_other_does() {
        let (url, seen) = headers_seen(2).await;
        let http = Http::new(None).unwrap();
        let chain = "203.0.113.7, 198.51.100.2".to_owned();
        let asked = forwarding_for(chain, http.request(&url, None)).await;
        assert_eq!(asked.unwrap().status, 200);
        assert_eq!(http.request(&url, None).await.unwrap().status, 200);
        let seen = seen.await.unwrap();
        assert!(
            seen[0].contains("x-forwarded-for: 203.0.113.7, 198.51.100.2\r\n"),
            "{}",
            seen[0]
        );
        assert!(!seen[1].contains("x-forwarded-for"), "{}", seen[1]);
    }

    /// Requests name the major version alone: `licash/0`, never
    /// `licash/0.0.1`, which would tell a server the release and its flaws.
    #[tokio::test]
    async fn a_request_names_the_major_version_alone() {
        let (url, seen) = headers_seen(1).await;
        let http = Http::new(None).unwrap();
        assert_eq!(http.request(&url, None).await.unwrap().status, 200);
        let seen = seen.await.unwrap();
        let major = env!("CARGO_PKG_VERSION_MAJOR");
        assert!(
            seen[0].contains(&format!("\r\nuser-agent: licash/{major}\r\n")),
            "{}",
            seen[0]
        );
        #[cfg(feature = "tor")]
        assert_eq!(USER_AGENT, licash_tor::USER_AGENT);
    }

    #[test]
    fn a_request_is_told_by_its_path_alone() {
        assert_eq!(path("https://hub.example:8443/v1/info?x=1"), "/v1/info");
        assert_eq!(path("http://abc.onion/v1/offer#at"), "/v1/offer");
        assert_eq!(path("http://abc.onion"), "/");
        assert_eq!(path("http://abc.onion?key=secret"), "/");
    }

    /// Each request is told, as a diagnostic, by its method, path, bytes
    /// each way and time, in the lane it was asked in: never its query.
    #[tokio::test]
    async fn each_request_is_told_with_its_path_bytes_and_time() {
        use std::sync::{Mutex, OnceLock};
        // Told to the process's subscriber: one of a test alone would miss
        // what other tests' threads, told to none, had taken as never told.
        static SEEN: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();
        struct Seen;
        impl std::io::Write for Seen {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let seen = SEEN.get_or_init(Mutex::default);
                seen.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(|| Seen)
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
        let (url, served) = headers_seen(1).await;
        let http = Http::new(None).unwrap();
        let url = format!("{url}v1/told?key=secret");
        let asked = http.request(&url, Some(b"{}".to_vec()));
        let laned = licash_wallet::in_lane(licash_wallet::Lane::Fresh, asked);
        assert_eq!(laned.await.unwrap().status, 200);
        served.await.unwrap();
        let seen = SEEN.get_or_init(Mutex::default).lock().unwrap().clone();
        let seen = String::from_utf8(seen).unwrap();
        let told = seen
            .lines()
            .find(|line| line.contains("/v1/told"))
            .unwrap_or_default();
        for field in [
            "asked",
            "method=\"POST\"",
            "path=\"/v1/told\"",
            "sent=2",
            "status=200",
            "received=0",
            "ms=",
            "lane=Some(",
        ] {
            assert!(told.contains(field), "{field} in {told}");
        }
        assert!(!told.contains("secret"), "{told}");
    }

    /// A name only a local network resolves is reached where it resolves,
    /// as given, through the resolver vetting the names reached directly.
    #[tokio::test]
    async fn a_local_name_is_reached_where_it_resolves() {
        let (url, seen) = headers_seen(1).await;
        let url = url.replace("127.0.0.1", "localhost");
        let http = Http::new(None).unwrap();
        assert_eq!(http.request(&url, None).await.unwrap().status, 200);
        assert!(seen.await.unwrap()[0].contains("host: localhost:"));
    }

    /// A redirect leads only where a request may be sent first: over
    /// HTTPS, or HTTP to an onion service, and to a public host.
    #[test]
    fn a_redirect_leads_only_to_https_or_onion_services_and_public_hosts() {
        let onion = v3();
        for to in [
            "https://hub.example/v1".to_owned(),
            format!("http://{onion}/lnurlp/alice"),
            "https://1.1.1.1/".into(),
        ] {
            let url = reqwest::Url::parse(&to).unwrap();
            assert_eq!(redirect_to(&url), Ok(()), "{to}");
        }
        for to in [
            "http://hub.example/v1",
            "https://127.0.0.1/",
            "https://0x7f.1/",
            "https://[::1]:8080/",
            "https://169.254.169.254/latest/meta-data",
            "https://localhost/",
            "https://router/",
            "ftp://hub.example/",
        ] {
            let url = reqwest::Url::parse(to).unwrap();
            assert!(redirect_to(&url).is_err(), "{to}");
        }
    }

    /// A server redirecting a request to this machine fails it: the
    /// redirect is not followed.
    #[tokio::test]
    async fn a_redirect_to_this_machine_is_not_followed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let to = url.clone();
        let served = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            let answer = format!(
                "HTTP/1.1 302 Found\r\nlocation: {to}again\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
            // Asked again, the redirect followed: a second request.
            tokio::time::timeout(Duration::from_millis(500), listener.accept())
                .await
                .is_ok()
        });
        let http = Http::new(None).unwrap();
        let asked = http.request(&url, None).await;
        assert!(asked.is_err(), "{:?}", asked.map(|r| r.status));
        assert!(!served.await.unwrap(), "the redirect was followed");
    }

    fn v3() -> String {
        format!("{}.onion", "a2".repeat(28))
    }

    #[test]
    fn only_a_v3_onion_services_http_url_with_a_port_at_most_stands_in() {
        let host = v3();
        assert_eq!(
            onion_url(&format!("http://{host}")),
            Some(format!("http://{host}"))
        );
        assert_eq!(
            onion_url(&format!(" HTTP://{}:8338/ ", host.to_uppercase())),
            Some(format!("http://{host}:8338"))
        );
        for refused in [
            format!("https://{host}"),
            format!("http://{host}/v1"),
            format!("http://{host}:0"),
            format!("http://{host}:99999"),
            format!("http://user@{host}"),
            format!("http://{}.onion", "a".repeat(16)),
            format!("http://{}.onion", "1".repeat(56)),
            "http://hub.example".into(),
            "https://hub.example/x.onion".into(),
        ] {
            assert_eq!(onion_url(&refused), None, "{refused}");
        }
        assert!(onion_host(&format!("http://{host}:80/v1")));
        assert!(!onion_host("https://onion.example/a.onion"));
    }

    #[test]
    fn a_hubs_requests_go_to_its_onion_service_but_while_it_rests() {
        let onions = Onions::default();
        let (base, onion) = ("https://hub.example", format!("http://{}", v3()));
        // An onion service stands in for none of an onion service.
        assert!(!onions.set(
            &onion,
            Some(&format!("http://{}", "b".repeat(56) + ".onion"))
        ));
        assert!(!onions.set(base, Some("https://hub.example")));
        let now = Instant::now();
        assert_eq!(onions.route(&format!("{base}/v1/info"), now), None);

        assert!(onions.set(&format!("{base}/"), Some(&onion)));
        let routed = onions.route(&format!("{base}/v1/info"), now);
        assert_eq!(routed, Some((base.to_owned(), format!("{onion}/v1/info"))));
        // A hub over plain HTTP: none.
        assert!(!onions.set("http://plain.example", Some(&onion)));
        assert_eq!(onions.route("http://plain.example/v1/info", now), None);
        // Only under its URL exactly.
        assert_eq!(onions.route("https://hub.example.evil/v1/info", now), None);
        assert_eq!(onions.route("https://hub.example:8443/v1/info", now), None);
        assert_eq!(onions.route(base, now), None);

        // Not opened: its own URL for a while, though set again.
        onions.unopened(base, now);
        assert_eq!(onions.route(&format!("{base}/v1/info"), now), None);
        assert!(onions.set(base, Some(&onion)));
        let later = now + ONION_RESTS - Duration::from_secs(1);
        assert_eq!(onions.route(&format!("{base}/v1/info"), later), None);
        let rested = now + ONION_RESTS;
        assert!(onions.route(&format!("{base}/v1/info"), rested).is_some());

        // One not taken keeps the one known; none forgets it.
        assert!(!onions.set(base, Some("http://hub.example")));
        assert!(onions.route(&format!("{base}/v1"), rested).is_some());
        assert!(!onions.set(base, None));
        assert_eq!(onions.route(&format!("{base}/v1"), rested), None);
    }

    #[test]
    fn a_hub_under_another_hubs_url_goes_to_its_own_onion_service() {
        let onions = Onions::default();
        let (outer, inner) = (
            format!("http://{}", v3()),
            format!("http://{}", "b".repeat(56)),
        );
        let inner = format!("{inner}.onion");
        assert!(onions.set("https://hub.example", Some(&outer)));
        assert!(onions.set("https://hub.example/b", Some(&inner)));
        let now = Instant::now();
        for _ in 0..8 {
            let routed = onions.route("https://hub.example/b/v1/info", now);
            assert_eq!(
                routed,
                Some(("https://hub.example/b".into(), format!("{inner}/v1/info")))
            );
        }
        // Its own resting, the other's is not taken instead.
        onions.unopened("https://hub.example/b", now);
        assert_eq!(onions.route("https://hub.example/b/v1/info", now), None);
        let routed = onions.route("https://hub.example/v1/info", now);
        assert_eq!(
            routed,
            Some(("https://hub.example".into(), format!("{outer}/v1/info")))
        );
    }

    #[test]
    fn a_large_body_has_the_time_to_be_sent_over_tor() {
        assert_eq!(sending(0), None);
        assert_eq!(sending(LARGE_BODY), None);
        let instance = sending(25_024_328).unwrap();
        assert_eq!(instance, ANSWER_TIMEOUT + Duration::from_secs(763));
        // Of a contract on BLS12-381.
        let instance = sending(65_644_360).unwrap();
        assert_eq!(instance, ANSWER_TIMEOUT + Duration::from_secs(2_003));
        assert!(sending(LARGE_BODY + 1).unwrap() > ANSWER_TIMEOUT);
    }

    /// A server at a local port answering every request with `len` bytes,
    /// as fast as they are read.
    fn answering(len: usize) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let _ = stream.read(&mut [0; 4096]);
                // Each connection closed once answered, as said: else the
                // client may reuse it, pooled, and find it closed.
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&vec![b'0'; len]);
            }
        });
        url
    }

    /// Whatever a hub, or anyone on the path to it, answers, a wallet holds
    /// at most [`MAX_ANSWER`] bytes of it, and a download at most its own.
    #[tokio::test]
    async fn an_answer_too_large_is_refused_before_it_is_held() {
        let http = Http::new(None).unwrap();
        let url = answering(MAX_ANSWER);
        let answer = http.request(&url, None).await.unwrap();
        assert_eq!(answer.body.len(), MAX_ANSWER);
        let url = answering(MAX_ANSWER + 1);
        let refused = http.request(&url, None).await.unwrap_err();
        assert!(refused.contains("an answer over"), "{refused}");
        let refused = http.request(&url, Some(b"{}".to_vec())).await.unwrap_err();
        assert!(refused.contains("an answer over"), "{refused}");
        let url = answering(1001);
        let refused = http.download(&url, 1000).await.unwrap_err();
        assert!(refused.contains("an answer over 1000 bytes"), "{refused}");
    }

    /// A server answering each POST of `{}` `status`, its body broken off:
    /// the connection closed after `partial`, of the 64 bytes its head
    /// tells.
    async fn broken_off(status: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).await.unwrap();
                    head.push(byte[0]);
                }
                // Its body, `{}`, read whole: closed then, it is not reset.
                stream.read_exact(&mut [0; 2]).await.unwrap();
                let answer = format!("HTTP/1.1 {status}\r\ncontent-length: 64\r\n\r\npartial");
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        url
    }

    /// A refusal whose body broke off is still answered, by its status, as
    /// a hub's busy one (503) whose connection it reset: the request was
    /// not taken. A success's is not: its body is the answer.
    #[tokio::test]
    async fn a_refusal_is_answered_though_its_body_broke_off() {
        let http = Http::new(None).unwrap();
        let busy = broken_off("503 Service Unavailable").await;
        let answer = http.request(&busy, Some(b"{}".to_vec())).await.unwrap();
        assert_eq!(answer.status, 503);
        assert_eq!(answer.body, b"partial");
        let ok = broken_off("200 OK").await;
        let failed = http.request(&ok, Some(b"{}".to_vec())).await.unwrap_err();
        assert!(failed.contains("body"), "{failed}");
    }

    #[test]
    fn a_host_not_answering_rests_longer_each_time_until_it_answers() {
        assert_eq!(
            origin("https://hub.example:8443/v1/info?x=1"),
            "https://hub.example:8443"
        );
        assert_eq!(origin("http://abc.onion"), "http://abc.onion");
        let hosts = Hosts::default();
        let (hub, now) = ("https://hub.example", Instant::now());
        assert_eq!(hosts.left(hub, now), None);
        for (times, rest) in RESTS.iter().chain([&RESTS[3]]).enumerate() {
            let at = now + Duration::from_secs(1000 * times as u64);
            hosts.answered(hub, None, at);
            assert_eq!(hosts.left(hub, at), Some(*rest));
            assert_eq!(
                hosts.left(hub, at + *rest - Duration::from_secs(1)),
                Some(Duration::from_secs(1))
            );
            assert_eq!(hosts.left(hub, at + *rest), None);
            assert_eq!(hosts.left("https://other.example", at), None);
        }
        hosts.answered(hub, Some(Duration::from_secs(2)), now);
        assert_eq!(hosts.left(hub, now), None);
        hosts.answered(hub, None, now);
        assert_eq!(hosts.left(hub, now), Some(RESTS[0]));
    }

    #[test]
    fn a_host_answers_as_fast_as_its_fastest_answer_lately() {
        let hosts = Hosts::default();
        let (hub, now) = ("https://hub.example", Instant::now());
        let ms = Duration::from_millis;
        assert_eq!(hosts.fastest(hub, now), None);
        // A circuit opened for the first: the next, on it, is the round trip.
        hosts.answered(hub, Some(ms(30_000)), now);
        hosts.answered(hub, Some(ms(900)), now);
        hosts.answered(hub, Some(ms(4_000)), now + ms(1_000));
        assert_eq!(hosts.fastest(hub, now + ms(1_000)), Some(ms(900)));
        // Not answering keeps it; minutes later, a slower one replaces it.
        hosts.answered(hub, None, now + ms(2_000));
        assert_eq!(hosts.fastest(hub, now + ms(2_000)), Some(ms(900)));
        let later = now + FASTEST_FOR;
        assert_eq!(hosts.fastest(hub, later), None);
        hosts.answered(hub, Some(ms(1_500)), later);
        assert_eq!(hosts.fastest(hub, later), Some(ms(1_500)));
    }

    #[test]
    fn so_many_hosts_are_remembered_at_most_the_one_told_of_longest_ago_forgotten() {
        let hosts = Hosts::default();
        let (hub, now) = ("https://hub.example", Instant::now());
        let peer = |n: usize| format!("https://peer{n}.example");
        let last = now + Duration::from_secs(2 * MOST_HOSTS as u64 - 1);
        for n in 0..2 * MOST_HOSTS {
            let at = now + Duration::from_secs(n as u64);
            hosts.answered(&peer(n), Some(Duration::from_millis(900)), at);
            hosts.answered(hub, None, at);
        }
        let remembered = |origin: &str| hosts.0.lock().unwrap().contains_key(origin);
        assert_eq!(hosts.0.lock().unwrap().len(), MOST_HOSTS);
        assert_eq!(hosts.left(hub, last), Some(RESTS[3]));
        assert!(remembered(&peer(2 * MOST_HOSTS - 1)));
        assert!(remembered(&peer(MOST_HOSTS + 1)));
        assert!(!remembered(&peer(MOST_HOSTS)));
        assert!(!remembered(&peer(0)));
    }

    /// Asked in the background, a host that did not answer is passed over
    /// at once while it rests; asked by someone waiting, it is asked still.
    #[tokio::test]
    async fn a_host_not_answering_is_passed_over_in_the_background_only() {
        let http = Http::new(None).unwrap();
        // A port nothing listens at.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/info", closed.local_addr().unwrap());
        drop(closed);
        let refused = http.request(&url, None).await.unwrap_err();
        assert!(!refused.contains("did not answer lately"), "{refused}");
        let passed = licash_wallet::in_background(http.request(&url, None))
            .await
            .unwrap_err();
        assert!(
            passed.contains("did not answer lately, asked again in 30 s"),
            "{passed}"
        );
        assert!(http.resting(&url).is_some());
        let asked = http.request(&url, None).await.unwrap_err();
        assert!(!asked.contains("did not answer lately"), "{asked}");
        // Answering again: asked in the background at once.
        let host = answering(2);
        http.hosts.answered(&host, None, Instant::now());
        let answer = http
            .request(&format!("{host}/v1/info"), None)
            .await
            .unwrap();
        assert_eq!(answer.status, 200);
        assert!(http.answers_in(&format!("{host}/")).is_some());
        assert_eq!(http.answers_in(&url), None);
        assert!(licash_wallet::in_background(http.request(&host, None))
            .await
            .is_ok());
    }

    /// One the wallet stopped waiting on rests as one that did not answer.
    #[tokio::test]
    async fn a_host_given_up_on_rests_as_one_not_answering() {
        let http = Http::new(None).unwrap();
        let host = answering(1);
        let url = format!("{host}/v1/chain/tweaks?from=1&count=144");
        http.gave_up(&url);
        let resting = http.resting(&format!("{host}/v1/info")).unwrap();
        assert!(resting > RESTS[0] - Duration::from_secs(5), "{resting:?}");
        let passed = licash_wallet::in_background(http.request(&url, None))
            .await
            .unwrap_err();
        assert!(passed.contains("did not answer lately"), "{passed}");
        assert_eq!(http.request(&url, None).await.unwrap().status, 200);
        assert_eq!(http.resting(&url), None);
    }

    #[test]
    fn an_onion_host_is_any_case_subdomain_and_trailing_dot() {
        let host = v3();
        for onion in [
            host.clone(),
            host.to_uppercase(),
            format!("{host}."),
            format!("www.{host}"),
            "onion".into(),
        ] {
            assert!(is_onion(&onion), "{onion}");
            assert!(needs_tor(&onion).is_err(), "{onion}");
        }
        for clear in [
            "hub.example",
            "onion.example",
            "example.org",
            "notonion",
            "",
        ] {
            assert!(!is_onion(clear), "{clear}");
            assert_eq!(needs_tor(clear), Ok(()), "{clear}");
        }
        let said = needs_tor(&host).unwrap_err().to_string();
        assert!(said.contains("needs Tor"), "{said}");
    }

    /// The system's resolver is never asked an onion address's name: the
    /// lookup it stands for is not called, whatever the form of the name.
    #[tokio::test]
    async fn an_onion_name_is_never_looked_up() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let counting = || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async { Ok(vec!["192.0.2.1:0".parse().unwrap()]) }
        };
        for onion in [
            v3(),
            v3().to_uppercase(),
            format!("{}.", v3()),
            format!("www.{}", v3()),
        ] {
            let refused = lookup_but_onion(&onion, counting).await.unwrap_err();
            assert!(refused.to_string().contains("needs Tor"), "{refused}");
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        let found = lookup_but_onion("hub.example", counting).await.unwrap();
        assert_eq!(found, vec!["192.0.2.1:0".parse().unwrap()]);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn destinations_resolved_here_for_socks_or_directly_are_vetted() {
        let public = "1.1.1.1:0".parse().unwrap();
        for address in [
            "127.0.0.1:0",
            "10.0.0.1:0",
            "[fec0::1]:0",
            "[64:ff9b:1::1]:0",
        ] {
            let private = address.parse().unwrap();
            let refused = vetted_lookup("hub.example", || async { Ok(vec![private]) }).await;
            assert!(refused.is_err(), "{address}");
            let mixed = vetted_lookup("hub.example", || async { Ok(vec![private, public]) }).await;
            assert_eq!(mixed.unwrap(), vec![public]);
        }
    }

    /// Both resolvers the client may be given refuse an onion name, as a
    /// redirect's host would reach them; a name to resolve, here, resolves.
    #[tokio::test]
    async fn the_clients_resolvers_refuse_an_onion_name() {
        use reqwest::dns::Resolve;
        let name = |host: &str| host.parse::<reqwest::dns::Name>().unwrap();
        for resolver in [&Vetted as &dyn Resolve, &Local] {
            let refused = resolver.resolve(name(&v3())).await.err().unwrap();
            assert!(refused.to_string().contains("needs Tor"), "{refused}");
            let found = resolver.resolve(name("localhost")).await.unwrap();
            assert!(found.count() > 0);
        }
    }

    /// An onion hub asked for directly, or through a proxy leaving names
    /// to the client, is refused with why, before a connection is made.
    #[tokio::test]
    async fn an_onion_hub_asked_directly_is_refused_before_any_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/v1/info", v3().to_uppercase());
        let routes = [
            Http::new(None).unwrap(),
            Http::new(Some(&format!("socks5://{proxy}"))).unwrap(),
        ];
        for http in routes {
            let refused = http.request(&url, None).await.unwrap_err();
            assert!(refused.contains("onion address"), "{refused}");
            assert!(refused.contains("needs Tor"), "{refused}");
            let refused = http.download(&url, 10).await.unwrap_err();
            assert!(refused.contains("needs Tor"), "{refused}");
        }
        assert!(listener.accept().is_err(), "a connection was made");
    }

    /// Through a `socks5h://` proxy an onion hub is asked for, its name
    /// given to the proxy to resolve.
    #[tokio::test]
    async fn an_onion_hub_asked_through_a_socks5h_proxy_is_named_to_it() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = listener.local_addr().unwrap();
        let named = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greeting = [0; 3];
            stream.read_exact(&mut greeting).await.unwrap();
            stream.write_all(&[5, 0]).await.unwrap();
            let mut head = [0; 5];
            stream.read_exact(&mut head).await.unwrap();
            assert_eq!(head[..4], [5, 1, 0, 3], "a name, not an address");
            let mut name = vec![0; usize::from(head[4])];
            stream.read_exact(&mut name).await.unwrap();
            String::from_utf8(name).unwrap()
        });
        let http = Http::new(Some(&format!("socks5h://{proxy}"))).unwrap();
        let url = format!("http://{}/v1/info", v3());
        let refused = http.request(&url, None).await.unwrap_err();
        assert!(!refused.contains("needs Tor"), "{refused}");
        assert_eq!(named.await.unwrap(), v3());
    }

    #[test]
    fn only_socks_proxies_leaving_names_to_the_client_resolve_them_here() {
        for local in [
            "socks5://127.0.0.1:9050",
            "SOCKS4://h:1",
            "socks5://u:p@h:1",
        ] {
            assert!(resolves_locally(local), "{local}");
        }
        for remote in [
            "socks5h://127.0.0.1:9050",
            "socks4a://h:1",
            "http://h:3128",
            "https://h:3128",
        ] {
            assert!(!resolves_locally(remote), "{remote}");
        }
    }

    #[test]
    fn a_direct_transport_takes_no_onion_service() {
        let http = Http::new(None).unwrap();
        let onion = format!("http://{}", v3());
        assert!(!http.set_onion("https://hub.example", Some(&onion)));
    }
}
