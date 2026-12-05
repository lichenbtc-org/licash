//! A service's API to wallets running in a web page ([`for_browsers`]).
//!
//! A browser lets a page read an answer of another origin only if the
//! answer says it may, and asks first (a preflight, `OPTIONS`) before a
//! request it would not have sent from a form, as a JSON POST. A Licash
//! API trusts nothing ambient: no cookie, no `Authorization`, no address;
//! each request carries what authorizes it in its body. So any origin may
//! ask, never with credentials, exactly what a program outside a browser
//! already can.

use std::time::Duration;

use axum::{
    http::{header, Method},
    Router,
};
use tower_http::cors::{Any, CorsLayer};

/// How long a browser may keep a preflight's answer: a day.
pub const PREFLIGHT_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// `router` readable by pages of any origin, as wallets in a browser ask it:
/// GET, and POST of JSON, without credentials. Preflights are answered
/// here, before anything `router` bounds, and every answer `router` gives
/// says so, its refusals too (a page sees a refusal's status and body only
/// if it does). Methods or headers of its own a request asks for are
/// refused there, by the browser: an upload a wallet does not make from a
/// page, as a contract's setup parts, stays out of a page's reach.
pub fn for_browsers(router: Router) -> Router {
    router.layer(
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods([Method::GET, Method::POST])
            .allow_headers([header::CONTENT_TYPE])
            .max_age(PREFLIGHT_KEPT),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use axum::{
        body::Body,
        http::{Request, StatusCode},
        routing::{get, post},
    };
    use tower::ServiceExt as _;

    use super::*;

    const ORIGIN: &str = "https://wallet.example";

    fn preflight(path: &str, method: &str, headers: &str) -> Request<Body> {
        Request::options(path)
            .header(header::ORIGIN, ORIGIN)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, method)
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, headers)
            .body(Body::empty())
            .unwrap()
    }

    fn allowed(response: &axum::response::Response) -> Vec<String> {
        response
            .headers()
            .get_all(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect()
    }

    /// A preflight of a JSON POST is answered without reaching the API (nor
    /// what bounds it), and tells the browser it may send it, for a day.
    #[tokio::test]
    async fn a_preflight_is_answered_before_the_api() {
        let reached = Arc::new(AtomicUsize::new(0));
        let seen = reached.clone();
        let app = Router::new().route(
            "/v1/offer",
            post(move || {
                seen.fetch_add(1, Ordering::SeqCst);
                async { "taken" }
            }),
        );
        let app = for_browsers(crate::shed(app, 1, 1024, "busy now"));
        let answer = app
            .oneshot(preflight("/v1/offer", "POST", "content-type"))
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{}", answer.status());
        assert_eq!(allowed(&answer), ["*"]);
        let headers = answer.headers();
        let methods = headers[header::ACCESS_CONTROL_ALLOW_METHODS]
            .to_str()
            .unwrap();
        assert!(
            methods.contains("POST") && methods.contains("GET"),
            "{methods}"
        );
        let asked = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
            .to_str()
            .unwrap();
        assert_eq!(asked, "content-type");
        assert_eq!(headers[header::ACCESS_CONTROL_MAX_AGE], "86400");
        assert!(headers
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .is_none());
        assert_eq!(reached.load(Ordering::SeqCst), 0);
    }

    /// Answers say any origin may read them, a refusal of what bounds the
    /// API as much as a handler's answer, and an answer that said so
    /// already says it once.
    #[tokio::test]
    async fn every_answer_says_any_origin_may_read_it() {
        let app = Router::new()
            .route("/v1/info", get(|| async { "info" }))
            .route("/v1/big", post(|_: String| async { "read" }))
            .route(
                "/lnurl",
                get(|| async { ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")], "{}") }),
            )
            .layer(axum::extract::DefaultBodyLimit::max(8));
        let app = for_browsers(app);
        let ask = |request: Request<Body>| {
            let app = app.clone();
            async move { app.oneshot(request).await.unwrap() }
        };
        let with_origin = |r: axum::http::request::Builder| r.header(header::ORIGIN, ORIGIN);
        let info = ask(with_origin(Request::get("/v1/info"))
            .body(Body::empty())
            .unwrap())
        .await;
        assert_eq!(info.status(), StatusCode::OK);
        assert_eq!(allowed(&info), ["*"]);
        let refused = ask(with_origin(Request::post("/v1/big"))
            .body(Body::from("far more than eight bytes"))
            .unwrap())
        .await;
        assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(allowed(&refused), ["*"]);
        let missing = ask(with_origin(Request::get("/nowhere"))
            .body(Body::empty())
            .unwrap())
        .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(allowed(&missing), ["*"]);
        let lnurl = ask(with_origin(Request::get("/lnurl"))
            .body(Body::empty())
            .unwrap())
        .await;
        assert_eq!(allowed(&lnurl), ["*"]);
    }

    /// A page asking for a header or a method of its own, as an upload of
    /// a contract's setup parts does, is not told it may.
    #[tokio::test]
    async fn headers_and_methods_of_its_own_are_not_allowed() {
        let app = for_browsers(Router::new().route("/v1/part", post(|| async { "kept" })));
        let answer = app
            .clone()
            .oneshot(preflight(
                "/v1/part",
                "PUT",
                "content-type,licash-setup-sig",
            ))
            .await
            .unwrap();
        let headers = answer.headers();
        let methods = headers[header::ACCESS_CONTROL_ALLOW_METHODS]
            .to_str()
            .unwrap();
        assert!(!methods.contains("PUT"), "{methods}");
        let asked = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
            .to_str()
            .unwrap();
        assert!(!asked.contains("licash-setup-sig"), "{asked}");
    }
}
