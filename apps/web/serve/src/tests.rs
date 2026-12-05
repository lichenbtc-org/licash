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
            }),
        ),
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
