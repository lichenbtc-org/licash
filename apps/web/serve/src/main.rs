//! Serve a flat web wallet bundle under a single browser origin.

use std::{
    fs::{File, Metadata},
    io,
    net::SocketAddr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{ensure, Context, Result};
use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use clap::{Parser, ValueEnum};
use rustix::fs::{open, openat, Mode, OFlags};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::{io::AsyncReadExt, net::TcpListener};
use tokio_util::io::ReaderStream;
use tower_http::compression::CompressionLayer;
use tracing_subscriber::EnvFilter;
use url::Url;

const CONNECT: &str = "connect-src 'self' https: wss: http://*.onion ws://*.onion";
const CSP_START: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; manifest-src 'self'; ";
const CSP_END: &str = "; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types licash";

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Directory containing the wallet bundle.
    #[arg(long, env = "LICASH_WEB_ROOT", value_name = "DIR")]
    root: PathBuf,
    /// HTTP address to bind.
    #[arg(long, env = "LICASH_WEB_LISTEN", value_name = "ADDR")]
    listen: SocketAddr,
    /// Default Bitcoin test network advertised to the wallet.
    #[arg(long, env = "LICASH_WEB_NETWORK", value_enum)]
    network: Option<Network>,
    /// Default hub URL (repeatable).
    #[arg(long = "hub", value_name = "URL", value_parser = default_endpoint)]
    hubs: Vec<String>,
    /// Default swap provider URL (repeatable).
    #[arg(long = "provider", value_name = "URL", value_parser = default_endpoint)]
    providers: Vec<String>,
    /// Esplora API the wallet reads Bitcoin from, in place of its network's
    /// default (Mutinynet's own; none on other networks). The server it
    /// names is trusted for the chain, and must answer cross-origin
    /// requests (`access-control-allow-origin: *`). Add its origin to
    /// --connect if the policy does not allow it already.
    #[arg(long, env = "LICASH_WEB_CHAIN", value_name = "URL", value_parser = default_endpoint)]
    chain: Option<String>,
    /// block-dn server the wallet reads compact block filters from, to fetch
    /// a block only when its filter matches, in place of its network's
    /// default (`https://<network>.block-dn.org`; none on regtest); empty
    /// for none. The server is trusted for the chain as the Esplora is, and
    /// must answer cross-origin requests (`access-control-allow-origin: *`).
    /// Add its origin to --connect if the policy does not allow it already.
    #[arg(long, env = "LICASH_WEB_CDN", value_name = "URL", value_parser = optional_endpoint)]
    cdn: Option<String>,
    /// Nostr relay (ws:// or wss://) to look for hubs and swap providers
    /// announced on, besides those the hubs name (repeatable). Add its origin
    /// to --connect if the policy does not allow it already.
    #[arg(long = "relay", value_name = "URL", value_parser = relay_url)]
    relays: Vec<String>,
    /// HTTP onion service origin advertised in Onion-Location.
    #[arg(long, env = "LICASH_WEB_ONION", value_name = "ORIGIN", value_parser = onion_origin)]
    onion: Option<String>,
    /// Advertise two years of HSTS when deployed behind HTTPS.
    #[arg(long, env = "LICASH_WEB_HSTS")]
    hsts: bool,
    /// Additional CSP connect-src expression (repeatable).
    #[arg(long, value_name = "SRC", value_parser = connect_source)]
    connect: Vec<String>,
}

#[derive(Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum Network {
    Mutinynet,
    Signet,
    Regtest,
}

fn endpoint(raw: &str) -> Result<Url> {
    let (scheme, address) = raw.split_once("://").context("expected an absolute URL")?;
    ensure!(
        (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            && !address.is_empty()
            && !address.starts_with('/')
            && !raw.contains('\\')
            && !raw.chars().any(|ch| ch.is_whitespace() || ch.is_control()),
        "expected an absolute HTTP or HTTPS URL"
    );
    let url = Url::parse(raw)?;
    ensure!(
        url.host().is_some() && url.username().is_empty() && url.password().is_none(),
        "expected a host and no user credentials"
    );
    Ok(url)
}

fn default_endpoint(raw: &str) -> Result<String> {
    endpoint(raw)?;
    Ok(raw.to_owned())
}

/// A URL as [`default_endpoint`] takes it, or none at all (empty).
fn optional_endpoint(raw: &str) -> Result<String> {
    match raw {
        "" => Ok(String::new()),
        raw => default_endpoint(raw),
    }
}

fn relay_url(raw: &str) -> Result<String> {
    let (scheme, address) = raw.split_once("://").context("expected an absolute URL")?;
    ensure!(
        (scheme.eq_ignore_ascii_case("wss") || scheme.eq_ignore_ascii_case("ws"))
            && !address.is_empty()
            && !address.starts_with('/')
            && !raw.contains('\\')
            && !raw.chars().any(|ch| ch.is_whitespace() || ch.is_control()),
        "expected an absolute ws:// or wss:// URL"
    );
    let url = Url::parse(raw)?;
    ensure!(
        url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected a host and no credentials, query or fragment"
    );
    Ok(raw.to_owned())
}

fn onion_origin(raw: &str) -> Result<String> {
    let url = endpoint(raw)?;
    ensure!(
        url.scheme() == "http"
            && url.domain().is_some_and(|host| {
                host.strip_suffix(".onion").is_some_and(|name| {
                    name.split('.').all(|label| {
                        !label.is_empty()
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                })
            })
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected an HTTP .onion origin"
    );
    Ok(url.origin().ascii_serialization())
}

fn connect_source(raw: &str) -> Result<String> {
    ensure!(
        !raw.is_empty()
            && raw
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b';' && b != b','),
        "expected one CSP source expression without whitespace or policy separators"
    );
    Ok(raw.to_owned())
}

#[derive(Serialize)]
struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<Network>,
    hubs: Vec<String>,
    providers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    relays: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain: Option<String>,
    /// Empty: no block server. Absent: the network's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    cdn: Option<String>,
}

struct Site {
    root: File,
    config: Bytes,
    config_etag: String,
    headers: HeaderMap,
    onion: Option<String>,
}

fn router(args: Args) -> Result<Router> {
    let root = open(
        &args.root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .with_context(|| format!("opening web root {}", args.root.display()))?;
    open_asset(&root, "index.html").context("opening bundle index.html")?;
    let config = Bytes::from(serde_json::to_vec(&Config {
        network: args.network,
        hubs: args.hubs,
        providers: args.providers,
        relays: args.relays,
        chain: args.chain,
        cdn: args.cdn,
    })?);
    let config_etag = format!("W/\"{:x}\"", Sha256::digest(&config));
    let mut csp = format!("{CSP_START}{CONNECT}");
    for source in args.connect {
        csp.push(' ');
        csp.push_str(&source);
    }
    csp.push_str(CSP_END);

    let mut headers = HeaderMap::from_iter([
        (header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&csp)?),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        (header::HeaderName::from_static("cross-origin-opener-policy"), HeaderValue::from_static("same-origin")),
        (header::HeaderName::from_static("cross-origin-resource-policy"), HeaderValue::from_static("same-origin")),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
        (header::HeaderName::from_static("permissions-policy"), HeaderValue::from_static(
            "camera=(self), microphone=(), geolocation=(), payment=(), usb=(), serial=(), bluetooth=()",
        )),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
    ]);
    if args.hsts {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=63072000"),
        );
    }
    let site = Arc::new(Site {
        root,
        config,
        config_etag,
        headers,
        onion: args.onion,
    });
    Ok(Router::new()
        .fallback(serve)
        .with_state(site.clone())
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn_with_state(site, finish)))
}

/// Keep the security policy on errors and conditional responses too. Discard
/// HEAD's body after compression has negotiated the same headers as for GET.
async fn finish(State(site): State<Arc<Site>>, request: Request, next: Next) -> Response {
    let onion = site.onion.as_ref().and_then(|origin| {
        let path = request.uri().path();
        let path = if path.starts_with('/') { path } else { "/" };
        HeaderValue::from_str(&format!("{origin}{path}")).ok()
    });
    let head = request.method() == Method::HEAD;
    let mut response = match *request.method() {
        Method::GET | Method::HEAD => next.run(request).await,
        _ => (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
        )
            .into_response(),
    };
    response.headers_mut().extend(site.headers.clone());
    if let Some(onion) = onion {
        response.headers_mut().insert("onion-location", onion);
    }
    if head {
        *response.body_mut() = if response.status().is_success()
            && !response.headers().contains_key(header::CONTENT_LENGTH)
        {
            // Compressed GETs have no known length. Leave the HEAD length
            // unknown too, so Hyper does not insert Content-Length: 0.
            Body::from_stream(ReaderStream::new(tokio::io::empty()))
        } else {
            Body::empty()
        };
    }
    response
}

async fn serve(State(site): State<Arc<Site>>, request: Request) -> Response {
    let headers = request.headers();
    if request.uri().path() == "/config.json" {
        return representation(
            headers,
            "application/json",
            &site.config_etag,
            None,
            site.config.len() as u64,
            || Body::from(site.config.clone()),
        );
    }

    let name = match request.uri().path() {
        "/" => "index.html",
        path => path.strip_prefix('/').unwrap_or_default(),
    };
    if name.is_empty()
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        // The precompressed copies are served as their original, not as files.
        || Coding::ALL.iter().any(|coding| name.ends_with(coding.suffix()))
    {
        return StatusCode::NOT_FOUND.into_response();
    }

    // A range of the file is not served (the whole of it is, as ever): never
    // a range of a compressed copy, which no client could tell from the file's.
    let codings = if headers.contains_key(header::RANGE) {
        Vec::new()
    } else {
        accepted_codings(headers)
    };
    let filename = name.to_owned();
    let (file, metadata, coding) =
        match tokio::task::spawn_blocking(move || open_negotiated(&site.root, &filename, &codings))
            .await
        {
            Ok(Ok(asset)) => asset,
            Ok(Err(err)) if err.kind() == io::ErrorKind::NotFound => {
                return StatusCode::NOT_FOUND.into_response()
            }
            failure => {
                tracing::warn!(?failure, "opening web asset");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        };
    let len = metadata.len();
    let mime = match Path::new(name).extension().and_then(|ext| ext.to_str()) {
        Some("wasm") => "application/wasm",
        Some("js" | "mjs") => "text/javascript",
        _ => mime_guess::from_path(name)
            .first_raw()
            .unwrap_or("application/octet-stream"),
    };
    // Files can be replaced while running. The descriptor's identity and
    // timestamps distinguish replacements even between changes in one second.
    // A precompressed copy is another representation: its own tag.
    let etag = format!(
        "W/\"{:x}-{:x}-{len:x}-{:x}-{:x}-{:x}-{:x}{}\"",
        metadata.dev(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
        coding.map_or("", |coding| coding.token()),
    );
    let mut response = representation(headers, mime, &etag, metadata.modified().ok(), len, || {
        let reader = tokio::fs::File::from_std(file).take(len);
        Body::from_stream(ReaderStream::new(reader))
    });
    if let Some(coding) = coding.filter(|_| response.status() != StatusCode::NOT_MODIFIED) {
        response.headers_mut().insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static(coding.token()),
        );
    }
    response
}

/// A coding a build may have written a copy of a file in, beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    Br,
    Gzip,
}

impl Coding {
    /// In the order served when the client ranks them alike.
    const ALL: [Self; 2] = [Self::Br, Self::Gzip];

    /// How `Accept-Encoding` and `Content-Encoding` name it.
    fn token(self) -> &'static str {
        match self {
            Self::Br => "br",
            Self::Gzip => "gzip",
        }
    }

    /// What the copy's name ends with.
    fn suffix(self) -> &'static str {
        match self {
            Self::Br => ".br",
            Self::Gzip => ".gz",
        }
    }
}

/// The codings `Accept-Encoding` takes that files may be precompressed in,
/// the one it ranks highest first (`br` before `gzip` if alike), none it
/// refuses with `q=0`; `*` stands for those it does not name.
fn accepted_codings(request: &HeaderMap) -> Vec<Coding> {
    let (mut br, mut gzip, mut any) = (None, None, None);
    let listed = request
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|list| list.split(','));
    for item in listed {
        let mut parts = item.split(';');
        let name = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let weight = parts
            .find_map(|param| {
                let param = param.trim().to_ascii_lowercase();
                param.strip_prefix("q=").map(str::to_owned)
            })
            .and_then(|q| q.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        match name.as_str() {
            "br" => br = Some(weight),
            "gzip" | "x-gzip" => gzip = Some(weight),
            "*" => any = Some(weight),
            _ => {}
        }
    }
    let mut ranked: Vec<_> = [(Coding::Br, br.or(any)), (Coding::Gzip, gzip.or(any))]
        .into_iter()
        .filter_map(|(coding, weight)| Some((coding, weight.filter(|w| *w > 0.0)?)))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked.into_iter().map(|(coding, _)| coding).collect()
}

/// The file `name`, or, of the `codings` the client takes, the first one's
/// copy beside it (`name.br`) that is a regular file at least as new as the
/// file: a file replaced without its copies made again is served as itself
/// (compressed as it goes), never as its old copy. Which coding it is, if
/// a copy.
fn open_negotiated(
    root: &File,
    name: &str,
    codings: &[Coding],
) -> io::Result<(File, Metadata, Option<Coding>)> {
    let (file, metadata) = open_asset(root, name)?;
    for coding in codings {
        let Ok((copy, copied)) = open_asset(root, &format!("{name}{}", coding.suffix())) else {
            continue;
        };
        let fresh = match (copied.modified(), metadata.modified()) {
            (Ok(copied), Ok(original)) => copied >= original,
            _ => false,
        };
        if fresh {
            return Ok((copy, copied, Some(*coding)));
        }
    }
    Ok((file, metadata, None))
}

/// Open only a regular file in the pinned root. Never follow a symlink or
/// wait on a FIFO in the bundle directory.
fn open_asset(root: &File, name: &str) -> io::Result<(File, Metadata)> {
    let file = match openat(
        root,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::LOOP) => return Err(io::ErrorKind::NotFound.into()),
        Err(err) => return Err(err.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok((file, metadata))
}

fn representation(
    request: &HeaderMap,
    mime: &str,
    etag: &str,
    modified: Option<SystemTime>,
    len: u64,
    body: impl FnOnce() -> Body,
) -> Response {
    // HTTP dates have whole-second resolution and cannot be later than Date.
    let modified = modified
        .map(|time| time.min(SystemTime::now()))
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|elapsed| SystemTime::UNIX_EPOCH + Duration::from_secs(elapsed.as_secs()));
    let not_modified = if request.contains_key(header::IF_NONE_MATCH) {
        request
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|list| list.split(','))
            .map(str::trim)
            .any(|tag| tag == "*" || tag == etag || Some(tag) == etag.strip_prefix("W/"))
    } else {
        modified.is_some_and(|modified| {
            request
                .get(header::IF_MODIFIED_SINCE)
                .and_then(|value| httpdate::parse_http_date(value.to_str().ok()?).ok())
                .is_some_and(|since| modified <= since)
        })
    };

    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, mime)], body()).into_response()
    };
    let headers = response.headers_mut();
    if !not_modified {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    }
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(etag).expect("ASCII entity tag"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    if let Some(modified) = modified {
        headers.insert(
            header::LAST_MODIFIED,
            HeaderValue::from_str(&httpdate::fmt_http_date(modified)).expect("ASCII date"),
        );
    }
    response
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let listen = args.listen;
    let router = router(args)?;
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("binding {listen}"))?;
    tracing::info!(address = %listener.local_addr()?, "serving the Licash web wallet");
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    licash_serve::listen(listener, router, async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    })
    .await;
    Ok(())
}

#[cfg(test)]
mod tests;
