//! The lock notices' paths over the router, in process.

use std::sync::Arc;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use licash::crypto::{Point, Signature};
use licash_api::{
    notices::{self, Notice, Page, SEALED},
    Code, Hex, Problem,
};
use licash_hub::{Hub, Policy};
use tower::ServiceExt;

fn app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
    Hub::init(&seed, &db).unwrap();
    let hub = Arc::new(Hub::open(&seed, &db, Policy::default()).unwrap());
    (dir, licash_hub_service::router(hub, Default::default()))
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    body: Option<String>,
) -> (StatusCode, Vec<u8>) {
    let mut request = Request::builder().method(method).uri(path);
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let request = request
        .body(body.map_or_else(Body::empty, Body::from))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, body.to_vec())
}

fn notice(id: Vec<u8>, sealed: usize) -> Notice {
    let mut ephemeral = [7; 33];
    ephemeral[0] = 2;
    Notice {
        id: Hex(id),
        ephemeral: Point(ephemeral),
        sealed: Hex(vec![1; sealed]),
        signature: Signature([2; 64]),
    }
}

#[tokio::test]
async fn the_feed_is_public_at_its_own_path_beside_a_lock_s_state() {
    let (_dir, app) = app();
    let (status, body) = call(&app, Method::GET, &notices::feed(0), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Page>(&body).unwrap().entries, []);
    let (status, body) = call(&app, Method::GET, &notices::feed(u64::MAX), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(serde_json::from_slice::<Page>(&body)
        .unwrap()
        .entries
        .is_empty());

    for path in [
        notices::PATH,
        "/v1/lock/notices?after=-1",
        "/v1/lock/notices?after=x",
    ] {
        let (status, body) = call(&app, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        let problem: Problem = serde_json::from_slice(&body).unwrap();
        assert_eq!(problem.code, Code::Invalid);
    }
}

#[tokio::test]
async fn a_notice_of_no_lock_the_hub_admitted_or_of_another_size_is_refused() {
    let (_dir, app) = app();
    let post = |notice: Notice| {
        let app = app.clone();
        async move {
            let (status, body) = call(
                &app,
                Method::POST,
                notices::PATH,
                Some(serde_json::to_string(&notice).unwrap()),
            )
            .await;
            let problem: Problem = serde_json::from_slice(&body).unwrap();
            assert_eq!(status.as_u16(), problem.code.status(), "{problem:?}");
            problem.code
        }
    };
    assert_eq!(post(notice(vec![9; 32], SEALED)).await, Code::UnknownLock);
    assert_eq!(post(notice(vec![9; 32], SEALED - 1)).await, Code::Invalid);
    assert_eq!(post(notice(vec![9; 31], SEALED)).await, Code::Invalid);

    let (status, _) = call(&app, Method::POST, notices::PATH, Some("{}".into())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
