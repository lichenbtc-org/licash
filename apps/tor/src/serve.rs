//! An axum router served as an onion service.

use std::{collections::HashMap, future::Future, sync::Arc, time::Duration};

use anyhow::Context;
use futures_util::{future::Either, FutureExt, StreamExt};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use licash_serve::Circuit;
use safelog::DisplayRedacted;
use tor_cell::relaycell::msg::{Connected, End, EndReason};
use tor_hsservice::{
    config::{OnionServiceConfig, OnionServiceConfigBuilder},
    HsNickname, RendRequest, RunningOnionService, StreamRequest,
};
use tor_proto::stream::IncomingStreamRequest;

use crate::Tor;

/// The port the service answers on.
const PORT: u16 = 80;

/// How soon to try connecting to the Tor network again.
const RETRY: Duration = Duration::from_secs(60);

/// Bound accepted streams, including clients that never send HTTP headers.
const MAX_STREAMS: usize = 128;
/// One circuit's share of them, so one client cannot take every place.
const MAX_CIRCUIT_STREAMS: usize = 16;
/// Past this many open streams Arti closes the circuit itself.
const BACKSTOP_CIRCUIT_STREAMS: u32 = 64;
const HEADERS: Duration = Duration::from_secs(120);

/// A new, random [`Circuit`]: never the same as one before a restart.
fn new_circuit() -> Circuit {
    let mut id = [0; 16];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut id);
    Circuit(id)
}

/// An onion service, served until dropped.
pub struct Onion {
    url: String,
    _service: Arc<RunningOnionService>,
    serving: tokio::task::JoinHandle<()>,
}

impl Onion {
    /// Where it answers: `http://<address>.onion`.
    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for Onion {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

impl Tor {
    /// Serve `router` on port 80 of the onion service `nickname`, at the
    /// same address on every start: the client keeps its key in its state.
    /// With `pow`, clients must solve a proof of work to reach it while it
    /// is under load. Each request carries its [`Circuit`]. Within a Tokio
    /// runtime.
    pub fn serve(&self, nickname: &str, router: axum::Router, pow: bool) -> anyhow::Result<Onion> {
        let config = config(nickname, pow)?;
        let (service, requests) = self
            .client
            .launch_onion_service(config)?
            .context("the onion service is disabled")?;
        let address = service
            .onion_address()
            .context("the onion service has no address")?;
        let url = format!("http://{}", address.display_unredacted());
        let mut streams = Box::pin(requests.flat_map_unordered(None, by_circuit));
        let client = self.client.clone();
        let serving = tokio::spawn(async move {
            // The service publishes itself once the client holds the
            // network's directory, which only a bootstrap fetches.
            while let Err(e) = client.bootstrap().await {
                tracing::warn!("Tor, for the onion service: {e}");
                tokio::time::sleep(RETRY).await;
            }
            let mut tasks = Streams::default();
            while let Some(request) = streams.next().await {
                if !tasks.has_room(request.0) {
                    // No task is spawned for an excess stream. Bound even
                    // rejection so the accept loop cannot hang on a peer.
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        request
                            .1
                            .reject(End::new_with_reason(EndReason::RESOURCELIMIT)),
                    )
                    .await;
                    continue;
                }
                let (circuit, request) = request;
                tasks.spawn(
                    circuit,
                    answer(request, router.clone().layer(axum::Extension(circuit))),
                );
            }
        });
        Ok(Onion {
            url,
            _service: service,
            serving,
        })
    }
}

/// The onion service `nickname`'s configuration, with a proof of work
/// asked under load if `pow`.
fn config(nickname: &str, pow: bool) -> anyhow::Result<OnionServiceConfig> {
    let nickname: HsNickname = nickname.parse().context("an onion service's nickname")?;
    Ok(OnionServiceConfigBuilder::default()
        .nickname(nickname)
        .enable_pow(pow)
        // A backstop: Arti tears down a circuit past this many open
        // streams, well above what `MAX_CIRCUIT_STREAMS` admits.
        .max_concurrent_streams_per_circuit(BACKSTOP_CIRCUIT_STREAMS)
        .build()?)
}

/// The live streams of the service, in all and per [`Circuit`].
#[derive(Default)]
struct Streams {
    tasks: tokio::task::JoinSet<()>,
    /// The circuit of each live task, kept after a panic or abort too.
    circuits: HashMap<tokio::task::Id, Circuit>,
}

impl Streams {
    /// Whether a stream of `circuit` may be admitted: the service and the
    /// circuit both have a place left. Frees the places of finished streams.
    fn has_room(&mut self, circuit: Circuit) -> bool {
        while let Some(done) = self.tasks.try_join_next_with_id() {
            let id = match done {
                Ok((id, ())) => id,
                Err(e) => e.id(),
            };
            self.circuits.remove(&id);
        }
        self.circuits.len() < MAX_STREAMS
            && self.circuits.values().filter(|&&c| c == circuit).count() < MAX_CIRCUIT_STREAMS
    }

    /// Run `stream`, one of `circuit`'s, until it ends. Call after
    /// [`Self::has_room`].
    fn spawn(&mut self, circuit: Circuit, stream: impl Future<Output = ()> + Send + 'static) {
        let id = self.tasks.spawn(stream).id();
        self.circuits.insert(id, circuit);
    }
}

/// The streams of the rendezvous `rend` once accepted, each with its
/// [`Circuit`].
fn by_circuit(
    rend: RendRequest,
) -> std::pin::Pin<Box<dyn futures_util::Stream<Item = (Circuit, StreamRequest)> + Send>> {
    let circuit = new_circuit();
    Box::pin(
        rend.accept()
            .map(move |accepted| match accepted {
                Ok(streams) => Either::Left(streams.map(move |s| (circuit, s))),
                Err(e) => {
                    tracing::debug!("a rendezvous not accepted: {e}");
                    Either::Right(futures_util::stream::empty())
                }
            })
            .flatten_stream(),
    )
}

/// Serve `router` on the stream `request` asks for, if it asks for port 80.
async fn answer(request: StreamRequest, router: axum::Router) {
    let port = match request.request() {
        IncomingStreamRequest::Begin(begin) => Some(begin.port().get()),
        _ => None,
    };
    if port != Some(PORT) {
        let _ = tokio::time::timeout(
            Duration::from_secs(5),
            request.reject(End::new_with_reason(EndReason::DONE)),
        )
        .await;
        return;
    }
    let stream = match tokio::time::timeout(HEADERS, request.accept(Connected::new_empty())).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(e)) => {
            tracing::debug!("an onion stream not accepted: {e}");
            return;
        }
        Err(_) => return,
    };
    http(stream, router).await;
}

/// A header deadline releases idle streams without limiting the duration
/// of a legitimate response (contract downloads can take minutes).
async fn http(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    router: axum::Router,
) {
    let service = TowerToHyperService::new(router);
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADERS)
        .serve_connection(TokioIo::new(stream), service)
        .await;
    if let Err(e) = connection {
        tracing::debug!("an onion connection: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Built with Arti's proof of work, which a service asks for only if
    /// it is.
    #[test]
    fn an_onion_service_may_ask_for_a_proof_of_work() {
        config("licash-test", true).unwrap();
        config("licash-test", false).unwrap();
    }

    /// Fill `streams` with `n` never-ending streams of `circuit`.
    fn fill(streams: &mut Streams, circuit: Circuit, n: usize) {
        for _ in 0..n {
            assert!(streams.has_room(circuit));
            streams.spawn(circuit, std::future::pending());
        }
    }

    #[tokio::test]
    async fn one_circuit_at_its_share_is_refused_while_another_is_admitted() {
        let (greedy, other) = (Circuit([1; 16]), Circuit([2; 16]));
        let mut streams = Streams::default();
        fill(&mut streams, greedy, MAX_CIRCUIT_STREAMS);
        assert!(!streams.has_room(greedy));
        assert!(streams.has_room(other));
    }

    #[tokio::test]
    async fn a_finished_stream_frees_its_circuits_place() {
        let a = Circuit([1; 16]);
        let mut streams = Streams::default();
        fill(&mut streams, a, MAX_CIRCUIT_STREAMS - 1);
        streams.spawn(a, async {});
        assert!(!streams.has_room(a));
        tokio::task::yield_now().await;
        assert!(streams.has_room(a));
        assert_eq!(streams.circuits.len(), MAX_CIRCUIT_STREAMS - 1);
    }

    #[tokio::test]
    async fn a_stream_that_panics_frees_its_circuits_place() {
        let a = Circuit([1; 16]);
        let mut streams = Streams::default();
        fill(&mut streams, a, MAX_CIRCUIT_STREAMS - 1);
        streams.spawn(a, async { panic!("a stream failed") });
        tokio::task::yield_now().await;
        assert!(streams.has_room(a));
        assert_eq!(streams.circuits.len(), MAX_CIRCUIT_STREAMS - 1);
    }

    #[tokio::test]
    async fn the_service_cap_holds_across_circuits() {
        let mut streams = Streams::default();
        for i in 0..MAX_STREAMS / MAX_CIRCUIT_STREAMS {
            fill(&mut streams, Circuit([i as u8; 16]), MAX_CIRCUIT_STREAMS);
        }
        assert!(!streams.has_room(Circuit([0xff; 16])));
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_http_stream_times_out_and_a_normal_request_still_works() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let router = axum::Router::new().route("/health", axum::routing::get(|| async { "ok" }));
        let (_client, server) = tokio::io::duplex(4096);
        let idle = tokio::spawn(http(server, router.clone()));
        tokio::task::yield_now().await;
        tokio::time::advance(HEADERS + Duration::from_secs(1)).await;
        idle.await.unwrap();

        let (mut client, server) = tokio::io::duplex(4096);
        let served = tokio::spawn(http(server, router));
        client
            .write_all(b"GET /health HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        served.await.unwrap();
    }

    /// One Tor client serves a router, another reaches it once its service
    /// is published.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "reaches the Tor network"]
    async fn a_router_answers_as_an_onion_service() {
        let (served, asking) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let router = axum::Router::new().route("/health", axum::routing::get(|| async { "ok" }));
        let onion = Tor::new(served.path())
            .unwrap()
            .serve("licash-test", router, true)
            .unwrap();
        assert!(onion.url().ends_with(".onion"), "{}", onion.url());
        let client = Tor::new(asking.path()).unwrap();
        let url = format!("{}/health", onion.url());
        let mut last = String::new();
        for _ in 0..20 {
            match client.request(&url, None, 1024).await {
                Ok((200, body)) => return assert_eq!(body, b"ok"),
                answer => last = format!("{answer:?}"),
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        panic!("{url}: {last}");
    }
}
