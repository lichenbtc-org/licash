use std::{fs, os::unix::fs::symlink};

use axum::body::to_bytes;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

use super::*;

const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; manifest-src 'self'; connect-src 'self' https: wss: http://*.onion ws://*.onion; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types licash";

fn args(directory: &TempDir, options: &[&str]) -> Result<Args, clap::Error> {
    Args::try_parse_from(
        [
            "licash-web-serve",
            "--root",
            directory.path().to_str().unwrap(),
            "--listen",
            "127.0.0.1:0",
        ]
        .into_iter()
        .chain(options.iter().copied()),
    )
}

fn fixture(options: &[&str]) -> (TempDir, Router) {
    let directory = tempfile::tempdir().unwrap();
    for (name, body) in [
        ("index.html", "<html>Wallet</html>"),
        ("app.js", "export {};"),
        ("worker.js", "export {};"),
        ("style.css", "body {}"),
        ("licash_web_bg.wasm", "wasm"),
        ("icon.svg", "<svg/>"),
        ("manifest.webmanifest", "{}"),
        ("icon-192.png", "png"),
        ("icon-512.png", "png"),
        ("apple-touch-icon.png", "png"),
        (".secret", "private"),
        ("config.json", "not the generated config"),
    ] {
        fs::write(directory.path().join(name), body).unwrap();
    }
    let app = router(args(&directory, options).unwrap()).unwrap();
    (directory, app)
}

async fn request(app: &Router, path: &str) -> Response {
    send(app, Request::get(path)).await
}

async fn send(app: &Router, request: axum::http::request::Builder) -> Response {
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn assert_policy(response: &Response, csp: &str) {
    let headers = response.headers();
    for (name, value) in [
        ("content-security-policy", csp),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("x-frame-options", "DENY"),
        (
            "permissions-policy",
            "camera=(self), microphone=(), geolocation=(), payment=(), usb=(), serial=(), bluetooth=()",
        ),
        ("cache-control", "no-cache"),
    ] {
        assert_eq!(headers[name], value, "{name}");
    }
}

#[tokio::test]
async fn defaults_and_opt_in_headers() {
    let (_directory, app) = fixture(&[]);
    let response = request(&app, "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_policy(&response, CSP);
    assert!(!response
        .headers()
        .contains_key(header::STRICT_TRANSPORT_SECURITY));
    assert!(!response.headers().contains_key("onion-location"));

    let (_directory, app) = fixture(&[
        "--hsts",
        "--onion",
        "http://example.onion/",
        "--connect",
        "wss://node.example",
        "--connect",
        "http://127.0.0.1:8340",
    ]);
    let csp = CSP.replace(
        "ws://*.onion;",
        "ws://*.onion wss://node.example http://127.0.0.1:8340;",
    );
    let response = request(&app, "/worker.js?private=ignored").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_policy(&response, &csp);
    assert_eq!(
        response.headers()[header::STRICT_TRANSPORT_SECURITY],
        "max-age=63072000"
    );
    assert_eq!(
        response.headers()["onion-location"],
        "http://example.onion/worker.js"
    );
    let response = request(&app, "/missing").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_policy(&response, &csp);
    assert_eq!(
        response.headers()["onion-location"],
        "http://example.onion/missing"
    );
}

#[tokio::test]
async fn generated_config_uses_ordered_public_defaults() {
    let (_directory, app) = fixture(&[
        "--network",
        "mutinynet",
        "--hub",
        "https://hub.example",
        "--hub",
        "http://example.onion",
        "--provider",
        "https://swap.example/api",
        "--relay",
        "wss://relay.example",
        "--relay",
        "ws://127.0.0.1:38390",
        "--chain",
        "https://esplora.example/api",
        "--cdn",
        "https://block.example",
    ]);
    for (app, expected) in [
        (
            app,
            json!({
                "network": "mutinynet",
                "hubs": ["https://hub.example", "http://example.onion"],
                "providers": ["https://swap.example/api"],
                "relays": ["wss://relay.example", "ws://127.0.0.1:38390"],
                "chain": "https://esplora.example/api",
                "cdn": "https://block.example",
            }),
        ),
        // Named empty: none, which is not the network's own.
        {
            let (_directory, app) = fixture(&["--cdn", ""]);
            (app, json!({"hubs": [], "providers": [], "cdn": ""}))
        },
        {
            let (_directory, app) = fixture(&[]);
            (app, json!({"hubs": [], "providers": []}))
        },
    ] {
        let response = request(&app, "/config.json").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
        let etag = response.headers()[header::ETAG].clone();
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            expected
        );
        assert_eq!(
            send(
                &app,
                Request::get("/config.json").header(header::IF_NONE_MATCH, etag)
            )
            .await
            .status(),
            StatusCode::NOT_MODIFIED
        );
    }
}

#[tokio::test]
async fn flat_files_have_browser_mime_types() {
    let (_directory, app) = fixture(&[]);
    for (path, mime) in [
        ("/", "text/html"),
        ("/index.html", "text/html"),
        ("/style.css", "text/css"),
        ("/app.js", "text/javascript"),
        ("/worker.js", "text/javascript"),
        ("/licash_web_bg.wasm", "application/wasm"),
        ("/icon.svg", "image/svg+xml"),
        ("/manifest.webmanifest", "application/manifest+json"),
        ("/icon-192.png", "image/png"),
        ("/icon-512.png", "image/png"),
        ("/apple-touch-icon.png", "image/png"),
    ] {
        let response = request(&app, path).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime, "{path}");
    }
}

#[tokio::test]
async fn only_get_and_head_of_direct_regular_files() {
    let (directory, app) = fixture(&[]);
    fs::create_dir(directory.path().join("nested")).unwrap();
    fs::write(directory.path().join("nested/file.js"), "nested").unwrap();
    symlink(
        directory.path().join(".secret"),
        directory.path().join("link.js"),
    )
    .unwrap();

    for path in [
        "/.secret",
        "/%2esecret",
        "/../index.html",
        "/%2e%2e%2findex.html",
        "/nested/../index.html",
        "/nested",
        "/nested/file.js",
        "/link.js",
        "/missing",
    ] {
        let response = request(&app, path).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert_policy(&response, CSP);
    }
    let response = send(
        &app,
        Request::post("/").header(header::ACCEPT_ENCODING, "identity;q=0"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(response.headers()[header::ALLOW], "GET, HEAD");
    assert_policy(&response, CSP);

    let response = send(&app, Request::head("/")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "19");
    assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
}

#[tokio::test]
async fn revalidate_with_etag_or_last_modified() {
    let (directory, app) = fixture(&[]);
    let first = request(&app, "/").await;
    let etag = first.headers()[header::ETAG].to_str().unwrap().to_owned();
    let modified = first.headers()[header::LAST_MODIFIED].clone();
    let strong = etag.strip_prefix("W/").unwrap();
    for req in [
        Request::get("/").header(header::IF_NONE_MATCH, format!("\"other\", {strong}")),
        Request::head("/").header(header::IF_NONE_MATCH, "*"),
        Request::get("/").header(header::IF_MODIFIED_SINCE, &modified),
    ] {
        let response = send(&app, req).await;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(response.headers()[header::ETAG], etag);
        assert_eq!(response.headers()[header::LAST_MODIFIED], modified);
        assert_eq!(response.headers()[header::VARY], "accept-encoding");
        assert_policy(&response, CSP);
        assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
    }
    let response = send(
        &app,
        Request::get("/")
            .header(header::IF_MODIFIED_SINCE, modified)
            .header(header::IF_NONE_MATCH, "\"other\""),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "ETag takes precedence");

    fs::write(directory.path().join("new.html"), "<html>Update</html>").unwrap();
    fs::rename(
        directory.path().join("new.html"),
        directory.path().join("index.html"),
    )
    .unwrap();
    let response = send(&app, Request::get("/").header(header::IF_NONE_MATCH, &etag)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_ne!(response.headers()[header::ETAG], etag);
    assert_eq!(
        to_bytes(response.into_body(), 4096).await.unwrap(),
        "<html>Update</html>"
    );
}

#[tokio::test]
async fn negotiates_compression_for_get_and_head() {
    let (directory, app) = fixture(&[]);
    fs::write(directory.path().join("app.js"), "export {};\n".repeat(1024)).unwrap();
    for encoding in ["gzip", "br"] {
        let response = send(
            &app,
            Request::get("/app.js").header(header::ACCEPT_ENCODING, encoding),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_ENCODING], encoding);
        let etag = response.headers()[header::ETAG].clone();
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        assert!(!bytes.is_empty());

        let response = send(
            &app,
            Request::head("/app.js").header(header::ACCEPT_ENCODING, encoding),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_ENCODING], encoding);
        assert_eq!(response.headers()[header::ETAG], etag);
        assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn compressed_head_has_no_content_length_on_the_wire() {
    use tokio::{io::AsyncWriteExt, net::TcpStream};

    let (directory, app) = fixture(&[]);
    fs::write(directory.path().join("app.js"), "export {};\n".repeat(1024)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(licash_serve::listen(listener, app, async {
        let _ = stopped.await;
    }));

    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"HEAD /app.js HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(2), stream.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("HTTP/1.1 200"));
    assert!(headers.contains("\r\ncontent-encoding: gzip"));
    assert!(!headers.contains("\r\ncontent-length:"));
    assert!(body.is_empty());
}

#[test]
fn malformed_cli_values_fail_before_listening() {
    let directory = tempfile::tempdir().unwrap();
    for options in [
        ["--network", "bitcoin"],
        ["--hub", "file:///etc/hosts"],
        ["--hub", "https:///example.com"],
        ["--hub", "http://"],
        ["--provider", "no-url"],
        ["--relay", "https://relay.example"],
        ["--relay", "relay.example"],
        ["--relay", "wss://user:pass@relay.example"],
        ["--relay", "wss://relay.example/?a=b"],
        ["--relay", "wss:///relay.example"],
        ["--provider", "https://user:pass@example.com"],
        ["--onion", "https://example.onion"],
        ["--onion", "http://example.com"],
        ["--onion", "http://example.onion/a"],
        ["--connect", "https:; script-src *"],
        ["--connect", "https: wss:"],
        ["--connect", "https:,"],
    ] {
        assert!(args(&directory, &options).is_err(), "{options:?}");
    }
}

/// A file with precompressed copies beside it, as the build writes them: the
/// copies are only stand-ins (the server sends their bytes as they are).
fn precompressed(directory: &TempDir) {
    let path = |name: &str| directory.path().join(name);
    fs::write(path("app.js"), "export {};\n".repeat(1024)).unwrap();
    // Written after the file: as new.
    fs::write(path("app.js.br"), b"brotli bytes").unwrap();
    fs::write(path("app.js.gz"), b"gzip bytes").unwrap();
}

async fn encoded(app: &Router, path: &str, accept: Option<&str>) -> Response {
    let mut request = Request::get(path);
    if let Some(accept) = accept {
        request = request.header(header::ACCEPT_ENCODING, accept);
    }
    send(app, request).await
}

#[tokio::test]
async fn a_precompressed_copy_is_sent_as_the_client_takes_it() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    let plain = encoded(&app, "/app.js", None).await;
    assert!(plain.headers().get(header::CONTENT_ENCODING).is_none());
    let plain_etag = plain.headers()[header::ETAG].clone();
    assert_eq!(
        to_bytes(plain.into_body(), 1 << 20).await.unwrap().len(),
        11 * 1024
    );

    for (accept, coding, bytes) in [
        ("br", "br", "brotli bytes"),
        ("gzip, deflate, br", "br", "brotli bytes"),
        ("gzip", "gzip", "gzip bytes"),
        ("GZip;q=1.0", "gzip", "gzip bytes"),
        ("*", "br", "brotli bytes"),
        ("br;q=0.4, gzip;q=0.9", "gzip", "gzip bytes"),
        ("gzip;q=0, br;q=0.1", "br", "brotli bytes"),
    ] {
        let response = encoded(&app, "/app.js", Some(accept)).await;
        assert_eq!(response.status(), StatusCode::OK, "{accept}");
        assert_policy(&response, CSP);
        let headers = response.headers();
        assert_eq!(headers[header::CONTENT_ENCODING], coding, "{accept}");
        // The original's type, not the copy's; the answer varies with the coding.
        assert_eq!(headers[header::CONTENT_TYPE], "text/javascript", "{accept}");
        assert_eq!(headers[header::VARY], "accept-encoding", "{accept}");
        assert_eq!(
            headers[header::CONTENT_LENGTH],
            bytes.len().to_string(),
            "{accept}"
        );
        assert_ne!(headers[header::ETAG], plain_etag, "{accept}: its own tag");
        assert_eq!(
            to_bytes(response.into_body(), 4096).await.unwrap(),
            bytes,
            "{accept}"
        );
    }
}

#[tokio::test]
async fn a_client_that_takes_none_gets_the_file() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    for accept in [
        None,
        Some("identity"),
        Some("deflate"),
        Some("br;q=0, gzip;q=0"),
    ] {
        let response = encoded(&app, "/app.js", accept).await;
        assert_eq!(response.status(), StatusCode::OK, "{accept:?}");
        assert!(
            response.headers().get(header::CONTENT_ENCODING).is_none(),
            "{accept:?}"
        );
        assert_eq!(
            to_bytes(response.into_body(), 1 << 20).await.unwrap(),
            "export {};\n".repeat(1024),
            "{accept:?}"
        );
    }
}

#[tokio::test]
async fn a_missing_copy_falls_back_to_the_next_coding_then_to_the_file_compressed_as_it_goes() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    fs::remove_file(directory.path().join("app.js.br")).unwrap();
    // No `.br`: the `.gz`, for a client taking both.
    let response = encoded(&app, "/app.js", Some("br, gzip")).await;
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
    assert_eq!(
        to_bytes(response.into_body(), 4096).await.unwrap(),
        "gzip bytes"
    );
    // No copy at all: the file, compressed by the server as before.
    fs::remove_file(directory.path().join("app.js.gz")).unwrap();
    let response = encoded(&app, "/app.js", Some("br")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "br");
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert!(!bytes.is_empty() && bytes.len() < 11 * 1024 && bytes != "brotli bytes");
    // A file with no copies of its own beside others that have.
    let response = encoded(&app, "/style.css", Some("br, gzip")).await;
    assert_eq!(response.status(), StatusCode::OK);
    // A copy with no file is nothing.
    fs::write(directory.path().join("lonely.js.br"), b"x").unwrap();
    assert_eq!(
        encoded(&app, "/lonely.js", Some("br")).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_copy_older_than_its_file_is_not_sent() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    let old = SystemTime::now() - Duration::from_secs(3600);
    for name in ["app.js.br", "app.js.gz"] {
        fs::File::options()
            .write(true)
            .open(directory.path().join(name))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    // The file was replaced after its copies were made: served as itself.
    let response = encoded(&app, "/app.js", Some("br, gzip")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert_ne!(bytes, "brotli bytes");
    assert_ne!(bytes, "gzip bytes");
}

#[tokio::test]
async fn a_range_is_never_answered_with_a_copy_and_the_copies_are_not_files_to_ask_for() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    let response = send(
        &app,
        Request::get("/app.js")
            .header(header::ACCEPT_ENCODING, "br")
            .header(header::RANGE, "bytes=0-9"),
    )
    .await;
    // Not the copy: the file, whole, as before.
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert_ne!(body, "brotli bytes");
    // Asked for by name: nothing.
    for path in ["/app.js.br", "/app.js.gz"] {
        assert_eq!(
            request(&app, path).await.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn copies_and_names_cannot_leave_the_root() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    // A copy that is a link to a file outside the root is not followed: the
    // file is served as itself.
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "outside the root").unwrap();
    fs::remove_file(directory.path().join("app.js.br")).unwrap();
    symlink(
        outside.path().join("secret"),
        directory.path().join("app.js.br"),
    )
    .unwrap();
    let response = encoded(&app, "/app.js", Some("br")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert_ne!(bytes, "outside the root");
    // A copy that is a directory is not a file.
    fs::remove_file(directory.path().join("app.js.br")).unwrap();
    fs::create_dir(directory.path().join("app.js.br")).unwrap();
    let response = encoded(&app, "/app.js", Some("br")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_ne!(
        to_bytes(response.into_body(), 4096).await.unwrap(),
        "brotli bytes"
    );
    // Names that climb or nest are not found, whatever the coding.
    for path in [
        "/../app.js",
        "/%2e%2e/app.js",
        "/..%2fapp.js",
        "/nested/../app.js",
        "/app.js/../../etc/passwd",
        "/app.js%2f..%2f..%2fetc%2fpasswd",
        "/.%2e/secret",
    ] {
        let response = encoded(&app, path, Some("br, gzip")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert!(
            response.headers().get(header::CONTENT_ENCODING).is_none(),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_copy_revalidates_by_its_own_tag_and_a_head_says_its_length() {
    let (directory, app) = fixture(&[]);
    precompressed(&directory);
    let response = encoded(&app, "/app.js", Some("br")).await;
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let response = send(
        &app,
        Request::get("/app.js")
            .header(header::ACCEPT_ENCODING, "br")
            .header(header::IF_NONE_MATCH, &etag),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_policy(&response, CSP);
    // The tag of the copy is not the file's, nor the other coding's.
    let response = send(
        &app,
        Request::get("/app.js")
            .header(header::ACCEPT_ENCODING, "gzip")
            .header(header::IF_NONE_MATCH, &etag),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    // HEAD: the copy's headers and length, no body.
    let response = send(
        &app,
        Request::head("/app.js").header(header::ACCEPT_ENCODING, "br"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "br");
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "12");
    assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
}

#[test]
fn accept_encoding_is_ranked_by_weight_and_refusals_stand() {
    let ranked = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_str(value).unwrap(),
        );
        accepted_codings(&headers)
    };
    use Coding::{Br, Gzip};
    assert_eq!(ranked("gzip, br"), [Br, Gzip]);
    assert_eq!(ranked("gzip;q=1, br;q=0.5"), [Gzip, Br]);
    assert_eq!(ranked("br;q=0, gzip"), [Gzip]);
    assert_eq!(ranked("*"), [Br, Gzip]);
    assert_eq!(ranked("*;q=0.5, br;q=0"), [Gzip]);
    assert_eq!(ranked("x-gzip"), [Gzip]);
    assert_eq!(ranked("identity, deflate, zstd"), []);
    assert_eq!(ranked("br;q=nonsense"), [Br]);
    assert_eq!(accepted_codings(&HeaderMap::new()), []);
}
