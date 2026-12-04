//! WebSocket connections to relays of our own making, as nostr-sdk takes
//! them: directly, to the addresses a relay's name may be reached at, or
//! over Tor.

use std::{
    fmt,
    future::Future,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};

use async_wsocket::Message;
use futures_util::{future, Sink, SinkExt, StreamExt};
use nostr_sdk::prelude::{
    transport::websocket::{WebSocketSink, WebSocketStream, WebSocketTransport},
    Error, Url,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::{self, Message as Native};

/// The largest message, and frame, read of a relay: nostr-sdk's own
/// limit on a message (5 MB), refused as it arrives rather than once
/// tungstenite assembled up to its 64 MiB default.
const MAX_MESSAGE: usize = 5 * 1024 * 1024;

/// The socket's limits: [`MAX_MESSAGE`].
fn limits() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
}

/// A connection under way: the socket's halves, as nostr-sdk takes them.
pub(crate) type Connecting<'a> =
    Pin<Box<dyn Future<Output = Result<(WebSocketSink, WebSocketStream), Error>> + Send + 'a>>;

/// Connects to relays directly: a name resolved once, connected to at the
/// addresses it may be reached at only ([`licash_api::host::vetted`]), so
/// that a relay a hub names cannot lead, resolved, to this machine or its
/// network. An IP address is connected to as given; TLS as nostr-sdk's
/// own, with Mozilla's roots.
#[derive(Debug)]
pub(crate) struct Direct;

impl WebSocketTransport for Direct {
    fn support_ping(&self) -> bool {
        true
    }

    fn connect<'a>(&'a self, url: &'a Url, _proxy: Option<SocketAddr>) -> Connecting<'a> {
        Box::pin(async move {
            let host = url
                .host_str()
                .ok_or_else(|| Error::transport(Refused("no host")))?;
            let port = (url.port_or_known_default())
                .ok_or_else(|| Error::transport(Refused("no port")))?;
            let at = match host.trim_start_matches('[').trim_end_matches(']').parse() {
                Ok(ip) => vec![SocketAddr::new(ip, port)],
                Err(_) => {
                    let found = tokio::net::lookup_host((host, port))
                        .await
                        .map_err(Error::transport)?;
                    licash_api::host::vetted(host, found)
                        .map_err(|why| Error::transport(Refused(why)))?
                }
            };
            let stream = tokio::net::TcpStream::connect(&at[..])
                .await
                .map_err(Error::transport)?;
            let (socket, _) = Box::pin(tokio_tungstenite::client_async_tls_with_config(
                url.as_str(),
                stream,
                Some(limits()),
                None,
            ))
            .await
            .map_err(Error::transport)?;
            Ok(halves(socket))
        })
    }
}

/// Why a relay is not connected to.
#[derive(Debug)]
struct Refused<T>(T);

impl<T: fmt::Display> fmt::Display for Refused<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: fmt::Debug + fmt::Display> std::error::Error for Refused<T> {}

/// The WebSocket handshake with the relay at `url` over `stream`: the
/// socket's halves, as nostr-sdk takes them.
#[cfg_attr(not(feature = "tor"), allow(dead_code))]
pub(crate) async fn handshake<S>(
    url: &Url,
    stream: S,
) -> Result<(WebSocketSink, WebSocketStream), Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (socket, _) =
        tokio_tungstenite::client_async_with_config(url.as_str(), stream, Some(limits()))
            .await
            .map_err(Error::transport)?;
    Ok(halves(socket))
}

/// The halves of `socket`, as nostr-sdk takes them.
fn halves<S>(socket: tokio_tungstenite::WebSocketStream<S>) -> (WebSocketSink, WebSocketStream)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sending, receiving) = socket.split();
    let receiving = receiving.filter_map(|message| {
        future::ready(match message {
            Ok(message) => from_native(message).map(Ok),
            Err(e) => Some(Err(Error::transport(e))),
        })
    });
    (Box::pin(Sending(sending)), Box::pin(receiving))
}

/// `message` as nostr-sdk takes it. Raw frames never come in reading.
fn from_native(message: Native) -> Option<Message> {
    Some(match message {
        Native::Text(text) => Message::Text(text.to_string()),
        Native::Binary(data) => Message::Binary(data.to_vec()),
        Native::Ping(data) => Message::Ping(data.to_vec()),
        Native::Pong(data) => Message::Pong(data.to_vec()),
        Native::Close(frame) => Message::Close(frame.map(Into::into)),
        Native::Frame(_) => return None,
    })
}

/// The socket's sending half, with nostr-sdk's errors. Not through
/// `sink_map_err`, which panics on a second error.
struct Sending<S>(S);

impl<S> Sink<Message> for Sending<S>
where
    S: Sink<Native, Error = tungstenite::Error> + Unpin,
{
    type Error = Error;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
        self.0.poll_ready_unpin(cx).map_err(Error::transport)
    }

    fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), Error> {
        self.0
            .start_send_unpin(message.into())
            .map_err(Error::transport)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
        self.0.poll_flush_unpin(cx).map_err(Error::transport)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
        self.0.poll_close_unpin(cx).map_err(Error::transport)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nostr_sdk::prelude::{Client, EventBuilder, FinalizeEvent, Keys, Kind, MockRelay};

    use super::*;

    /// A relay named by a local name is reached directly where the name
    /// resolves, as given: one at an IP address, at it.
    #[tokio::test]
    async fn a_relay_is_reached_directly_by_a_local_name_or_its_address() {
        let relay = MockRelay::run().await.unwrap();
        let at = relay.url().await.to_string();
        let named = at.replace("127.0.0.1", "localhost");
        assert_ne!(at, named);
        for url in [at, named] {
            let client = Client::builder().websocket_transport(Direct).build();
            client.add_relay(url.as_str()).await.unwrap();
            client.connect().and_wait(Duration::from_secs(5)).await;
            let event = EventBuilder::new(Kind::TextNote, "direct")
                .finalize(&Keys::generate())
                .unwrap();
            let sent = client.send_event(&event).await.unwrap();
            assert_eq!(sent.success.len(), 1, "{url}: {:?}", sent.failed);
            client.shutdown().await;
        }
    }

    /// A relay sending a message longer than any nostr-sdk takes has it
    /// refused as it arrives, directly or over another stream (Tor's),
    /// never assembled whole.
    #[tokio::test]
    async fn a_message_too_long_is_refused_as_it_arrives() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    let long = "x".repeat(MAX_MESSAGE + 1);
                    let _ = socket.send(Native::Text(long.into())).await;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                });
            }
        });
        let url = Url::parse(&format!("ws://{at}")).unwrap();
        let (_sink, mut stream) = Direct.connect(&url, None).await.unwrap();
        assert!(matches!(stream.next().await, Some(Err(_))));
        let tcp = tokio::net::TcpStream::connect(at).await.unwrap();
        let (_sink, mut stream) = handshake(&url, tcp).await.unwrap();
        assert!(matches!(stream.next().await, Some(Err(_))));
    }
}
