//! Requests shed past the most served at once, and bodies that stall.

use std::{sync::Arc, time::Duration};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    middleware::Next,
    response::Response,
    Router,
};
use futures_util::StreamExt as _;
use licash_api::{Code, Problem};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// `ok` while a service serves: never shed.
pub const HEALTH: &str = "/health";

/// How long a request's body may take to arrive in [`shed`]: a hub's
/// largest (1 MiB) at 17 KB/s, a provider's (64 KiB) at 1 KB/s.
pub const BODY_TIME: Duration = Duration::from_secs(60);

/// So many requests a [`shed`] router serves at once may have their
/// bodies arriving besides: a client's upload, slow over Tor, holds no
/// place of those served.
pub const ARRIVING_PER_SERVED: usize = 4;

/// `router`, serving at most `most` requests at once but its [`HEALTH`]:
/// any past them answered `busy`, unavailable (503), at once, rather than
/// queued without bound.
///
/// A request is served once its body has arrived, of `largest` bytes at
/// most (invalid past it), within [`BODY_TIME`] of its head (refused after),
/// so that clients slow to send hold no place of those served. While they
/// arrive, [`ARRIVING_PER_SERVED`] times `most` requests at once, and
/// their bodies as many bytes as `most` of the `largest` would be: those
/// past either answered `busy` too.
pub fn shed(router: Router, most: usize, largest: usize, busy: &'static str) -> Router {
    let shed = Arc::new(Shed {
        serving: Semaphore::new(most),
        arriving: Semaphore::new(most.saturating_mul(ARRIVING_PER_SERVED)),
        bytes: Arc::new(Semaphore::new(
            kib(most.saturating_mul(largest)).min(Semaphore::MAX_PERMITS),
        )),
        largest,
        busy,
    });
    router.layer(axum::middleware::from_fn(
        move |request: Request, next: Next| {
            let shed = shed.clone();
            async move {
                if request.uri().path() == HEALTH {
                    return next.run(request).await;
                }
                shed.serve(request, next).await
            }
        },
    ))
}

/// A [`shed`] router's places and its bodies' bytes, in KiB.
struct Shed {
    serving: Semaphore,
    arriving: Semaphore,
    bytes: Arc<Semaphore>,
    largest: usize,
    busy: &'static str,
}

/// How a body failed to arrive in [`Shed::serve`].
enum Late {
    /// Past the bytes of bodies at once.
    Busy,
    TooLarge,
    /// Still arriving at [`BODY_TIME`], or broken off.
    Failed(String),
}

impl Shed {
    async fn serve(&self, request: Request, next: Next) -> Response {
        let Ok(_arriving) = self.arriving.try_acquire() else {
            return self.refused(&request);
        };
        let (parts, body) = request.into_parts();
        let (body, _bytes) = match self.gather(body).await {
            Ok(gathered) => gathered,
            Err(Late::Busy) => return self.refused(&Request::from_parts(parts, Body::empty())),
            Err(Late::TooLarge) => {
                let large = format!(
                    "the request's body is past its length limit, {} bytes",
                    self.largest
                );
                return crate::problem(Problem::new(Code::Invalid, large));
            }
            Err(Late::Failed(why)) => return crate::problem(Problem::new(Code::Invalid, why)),
        };
        let request = Request::from_parts(parts, Body::from(body));
        let Ok(_serving) = self.serving.try_acquire() else {
            return self.refused(&request);
        };
        next.run(request).await
    }

    fn refused(&self, request: &Request) -> Response {
        tracing::warn!(path = %request.uri().path(), "too busy to serve");
        crate::problem(Problem::new(Code::Unavailable, self.busy))
    }

    /// `body` whole, within [`BODY_TIME`] and [`Self::largest`] bytes, and
    /// its share of the bytes of bodies at once, held until it is served.
    async fn gather(&self, body: Body) -> Result<(Bytes, Option<OwnedSemaphorePermit>), Late> {
        let until = tokio::time::Instant::now() + BODY_TIME;
        let mut data = body.into_data_stream();
        let mut gathered = Vec::new();
        let mut held: Option<OwnedSemaphorePermit> = None;
        loop {
            let chunk = match tokio::time::timeout_at(until, data.next()).await {
                Ok(Some(Ok(chunk))) => chunk,
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    return Err(Late::Failed(format!("the request's body broke off: {e}")))
                }
                Err(_) => return Err(Late::Failed("the request's body came too slowly".into())),
            };
            if gathered.len() + chunk.len() > self.largest {
                return Err(Late::TooLarge);
            }
            let held_kib = held.as_ref().map_or(0, |h| h.num_permits());
            let more = kib(gathered.len() + chunk.len()).saturating_sub(held_kib);
            if more > 0 {
                let Ok(permit) = self.bytes.clone().try_acquire_many_owned(more as u32) else {
                    return Err(Late::Busy);
                };
                match held.as_mut() {
                    Some(held) => held.merge(permit),
                    None => held = Some(permit),
                }
            }
            gathered.extend_from_slice(&chunk);
        }
        Ok((Bytes::from(gathered), held))
    }
}

/// `bytes` in KiB, rounded up.
fn kib(bytes: usize) -> usize {
    bytes.div_ceil(1024)
}

/// `router`, each request's body failing if still arriving `time` after
/// its head: for a service bounding its requests by its connections alone.
pub fn bodies_within(router: Router, time: Duration) -> Router {
    router.layer(axum::middleware::from_fn(
        move |request: Request, next: Next| async move { next.run(within(request, time)).await },
    ))
}

/// `request`, its body failing if still arriving `time` from now.
fn within(request: Request, time: Duration) -> Request {
    use futures_util::StreamExt as _;
    let until = tokio::time::Instant::now() + time;
    request.map(|body| {
        let data = body.into_data_stream();
        axum::body::Body::from_stream(futures_util::stream::unfold(
            Some(data),
            move |data| async move {
                let mut data = data?;
                match tokio::time::timeout_at(until, data.next()).await {
                    Ok(Some(chunk)) => Some((chunk, Some(data))),
                    Ok(None) => None,
                    Err(_) => {
                        let late = axum::Error::new("the request's body came too slowly");
                        Some((Err(late), None))
                    }
                }
            },
        ))
    })
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, Bytes},
        http::StatusCode,
        routing::{get, post},
    };
    use tower::ServiceExt as _;

    use super::*;

    async fn body_of(response: axum::response::Response) -> Bytes {
        axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap()
    }

    /// Requests past the most it serves at once are answered at once,
    /// unavailable, rather than queued without bound; its health is still
    /// told, and a request is served again once one ends.
    #[tokio::test]
    async fn requests_past_the_most_at_once_are_unavailable() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let held = gate.clone();
        let app = Router::new()
            .route(
                "/slow",
                get(move || {
                    let held = held.clone();
                    async move {
                        held.notified().await;
                        "done"
                    }
                }),
            )
            .route("/fast", get(|| async { "fast" }))
            .route(HEALTH, get(|| async { "ok" }));
        let app = shed(app, 1, 1024, "busy now");
        let get = |path: &str| Request::get(path).body(Body::empty()).unwrap();
        let slow = tokio::spawn(app.clone().oneshot(get("/slow")));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let busy = app.clone().oneshot(get("/fast")).await.unwrap();
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        let problem: Problem = serde_json::from_slice(&body_of(busy).await).unwrap();
        assert_eq!(problem.code, Code::Unavailable);
        assert_eq!(problem.message, "busy now");
        let health = app.clone().oneshot(get(HEALTH)).await;
        assert_eq!(health.unwrap().status(), StatusCode::OK);
        gate.notify_one();
        assert_eq!(slow.await.unwrap().unwrap().status(), StatusCode::OK);
        let served = app.oneshot(get("/fast")).await.unwrap();
        assert_eq!(served.status(), StatusCode::OK);
    }

    /// A body still arriving [`BODY_TIME`] after its request came is
    /// refused, its place freed; while it arrives, it keeps no place of
    /// those served. One arriving slowly but in time is served.
    #[tokio::test(start_paused = true)]
    async fn a_body_stalled_past_its_time_is_refused_and_keeps_none_out() {
        let app = Router::new().route(
            "/",
            post(|body: Bytes| async move { body.len().to_string() }),
        );
        let app = shed(app, 1, 1024, "busy now");
        let post = |body: Body| Request::post("/").body(body).unwrap();
        let stalled = tokio::spawn(app.clone().oneshot(post(stalled())));
        tokio::time::sleep(BODY_TIME - Duration::from_secs(1)).await;
        let served = app.clone().oneshot(post(Body::from("x"))).await.unwrap();
        assert_eq!(served.status(), StatusCode::OK);
        let refused = tokio::time::timeout(Duration::from_secs(2), stalled).await;
        let refused = refused.expect("still held").unwrap().unwrap();
        assert!(refused.status().is_client_error(), "{}", refused.status());
        // A chunk every tenth of its time: all of it in time.
        let slow = futures_util::stream::unfold(0, |sent| async move {
            if sent == 9 {
                return None;
            }
            tokio::time::sleep(BODY_TIME / 10).await;
            Some((Ok::<_, std::io::Error>(Bytes::from_static(b"ab")), sent + 1))
        });
        let served = app.oneshot(post(Body::from_stream(slow))).await.unwrap();
        assert_eq!(served.status(), StatusCode::OK);
        assert_eq!(&body_of(served).await[..], b"18");
    }

    /// A body that never ends.
    fn stalled() -> Body {
        Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>())
    }

    /// `first`, then nothing more, never ending.
    fn stalled_after(first: Bytes) -> Body {
        let first = futures_util::stream::once(async move { Ok::<_, std::io::Error>(first) });
        Body::from_stream(first.chain(futures_util::stream::pending()))
    }

    /// Bodies arriving are bounded too, in number and in bytes: those past
    /// either are unavailable at once, as those past the most served are.
    #[tokio::test(start_paused = true)]
    async fn bodies_arriving_past_their_number_or_bytes_are_unavailable() {
        let app = Router::new().route(
            "/",
            post(|body: Bytes| async move { body.len().to_string() }),
        );
        let post = |body: Body| Request::post("/").body(body).unwrap();
        let busy = |response: Response| {
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        };

        let counted = shed(app.clone(), 1, 1024, "busy now");
        let arriving: Vec<_> = (0..ARRIVING_PER_SERVED)
            .map(|_| tokio::spawn(counted.clone().oneshot(post(stalled()))))
            .collect();
        tokio::time::sleep(Duration::from_millis(10)).await;
        busy(
            counted
                .clone()
                .oneshot(post(Body::from("x")))
                .await
                .unwrap(),
        );
        arriving.iter().for_each(|a| a.abort());

        // Two of 2 KiB at most: one's 2 KiB arrived, no byte more.
        let weighed = shed(app, 1, 2048, "busy now");
        let held = stalled_after(Bytes::from(vec![0; 2048]));
        let held = tokio::spawn(weighed.clone().oneshot(post(held)));
        tokio::time::sleep(Duration::from_millis(10)).await;
        busy(
            weighed
                .clone()
                .oneshot(post(Body::from("x")))
                .await
                .unwrap(),
        );
        held.abort();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let served = weighed.oneshot(post(Body::from("x"))).await.unwrap();
        assert_eq!(served.status(), StatusCode::OK);
    }

    /// A body larger than the largest is refused, invalid, not served.
    #[tokio::test]
    async fn a_body_too_large_is_refused() {
        let app = Router::new().route("/", post(|| async { "served" }));
        let app = shed(app, 1, 4, "busy now");
        let large = Request::post("/").body(Body::from("12345")).unwrap();
        let refused = app.clone().oneshot(large).await.unwrap();
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        let problem: Problem = serde_json::from_slice(&body_of(refused).await).unwrap();
        assert_eq!(problem.code, Code::Invalid);
        let fits = Request::post("/").body(Body::from("1234")).unwrap();
        assert_eq!(app.oneshot(fits).await.unwrap().status(), StatusCode::OK);
    }

    /// Bounded in time alone: a stalled body is refused once late, however
    /// many are served at once.
    #[tokio::test(start_paused = true)]
    async fn bodies_within_their_time_alone() {
        let app = Router::new().route(
            "/",
            post(|body: Bytes| async move { body.len().to_string() }),
        );
        let app = bodies_within(app, Duration::from_secs(5));
        let stalled = || {
            let body =
                Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
            tokio::spawn(app.clone().oneshot(Request::post("/").body(body).unwrap()))
        };
        let (one, two) = (stalled(), stalled());
        let served = app
            .clone()
            .oneshot(Request::post("/").body(Body::from("x")).unwrap())
            .await
            .unwrap();
        assert_eq!(served.status(), StatusCode::OK);
        tokio::time::sleep(Duration::from_secs(6)).await;
        for stalled in [one, two] {
            let refused = stalled.await.unwrap().unwrap();
            assert!(refused.status().is_client_error(), "{}", refused.status());
        }
    }
}
