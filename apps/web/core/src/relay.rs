//! One Nostr relay over the browser's WebSocket, as a worker reaches it: a
//! look or a publication at a time, connected for no longer than it takes
//! (no subscription outlives it, as rounds poll). What goes over it, and
//! the bounds of what comes back, are wire.rs's.
//!
//! In Tor Browser, `ws://` relays that are onion services answer only a page
//! served from an onion service; from an https page only `wss://` ones do.

use std::{cell::RefCell, future::Future, pin::pin, rc::Rc};

use futures_util::future::{select, Either};
use js_sys::{JsString, Promise};
use nostr::prelude::{Event, EventBuilder, Filter, FinalizeEvent, Keys, Kind, Tag};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{MessageEvent, WebSocket, WorkerGlobalScope};
use web_time::{Duration, Instant};

use crate::wire::{self, Backlog, Flow, Gather, Incoming, Refusal, MAX_MESSAGE};

enum Frame {
    Open,
    Text(String),
    /// Closed by this side, on a message it would not take.
    Refused(Refusal),
    Closed,
    Timeout,
}

fn scope() -> WorkerGlobalScope {
    js_sys::global().unchecked_into()
}

fn said(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|e| String::from(e.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

/// `ms` later.
pub async fn sleep(limit: Duration) {
    let promise = Promise::new(&mut |resolve, _| {
        let ms = i32::try_from(limit.as_millis()).unwrap_or(i32::MAX);
        let _ = scope().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    });
    let _ = JsFuture::from(promise).await;
}

/// What `work` gives, unless it takes longer than `limit`.
pub async fn within<T>(limit: Duration, work: impl Future<Output = T>) -> Option<T> {
    match select(pin!(work), pin!(sleep(limit))).await {
        Either::Left((done, _)) => Some(done),
        Either::Right(_) => None,
    }
}

type Handler = Closure<dyn FnMut()>;

/// The text of a socket's message, or why it is refused: checked before it
/// is copied out of the JavaScript string, and counted until it is read.
fn take(data: &JsValue, backlog: &mut Backlog) -> Result<String, Refusal> {
    let Some(string) = data.dyn_ref::<JsString>() else {
        return Err(backlog.refuse(Refusal::NotText));
    };
    backlog.check_length(string.length() as usize)?;
    let text = String::from(string);
    backlog.admit(text.len())?;
    Ok(text)
}

/// A connected relay: closed when dropped.
pub struct Relay {
    url: String,
    ws: WebSocket,
    frames: UnboundedReceiver<Frame>,
    backlog: Rc<RefCell<Backlog>>,
    keys: Option<Keys>,
    started: Instant,
    timeout: Duration,
    expired: bool,
    authenticated: bool,
    requests: u32,
    timer: i32,
    // Kept alive as long as the socket may call them.
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _handlers: [Handler; 4],
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close();
        scope().clear_timeout_with_handle(self.timer);
    }
}

impl Relay {
    /// Connect to `url`, all that is done through it to take `timeout` at
    /// most. `keys` answer the relay's authentication (NIP-42) if it asks.
    pub async fn connect(url: &str, timeout: Duration, keys: Option<Keys>) -> Result<Self, String> {
        let ws = WebSocket::new(url).map_err(|e| format!("{url}: {}", said(&e)))?;
        let (tx, frames) = unbounded_channel();
        let tell = |tx: &UnboundedSender<Frame>, frame: fn() -> Frame| -> Handler {
            let tx = tx.clone();
            Closure::new(move || {
                let _ = tx.send(frame());
            })
        };
        // The queue is unbounded, its content is not: `take` refuses what
        // would pass the backlog's bounds, and the relay is closed on it.
        let backlog = Rc::new(RefCell::new(Backlog::default()));
        let on_message = {
            let (tx, ws, backlog) = (tx.clone(), ws.clone(), backlog.clone());
            Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
                match take(&event.data(), &mut backlog.borrow_mut()) {
                    Ok(text) => {
                        let _ = tx.send(Frame::Text(text));
                    }
                    // Closed already: what the socket still delivers falls.
                    Err(Refusal::Closing) => {}
                    Err(why) => {
                        let _ = ws.close();
                        let _ = tx.send(Frame::Refused(why));
                    }
                }
            })
        };
        let handlers = [
            tell(&tx, || Frame::Open),
            tell(&tx, || Frame::Closed),
            tell(&tx, || Frame::Closed),
            tell(&tx, || Frame::Timeout),
        ];
        ws.set_onopen(Some(handlers[0].as_ref().unchecked_ref()));
        ws.set_onclose(Some(handlers[1].as_ref().unchecked_ref()));
        ws.set_onerror(Some(handlers[2].as_ref().unchecked_ref()));
        ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        let timer = scope()
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                handlers[3].as_ref().unchecked_ref(),
                ms,
            )
            .map_err(|e| said(&e))?;
        let mut relay = Self {
            url: url.to_owned(),
            ws,
            frames,
            backlog,
            keys,
            started: Instant::now(),
            timeout,
            expired: false,
            authenticated: false,
            requests: 0,
            timer,
            _on_message: on_message,
            _handlers: handlers,
        };
        loop {
            match relay.recv().await {
                Frame::Open => return Ok(relay),
                Frame::Text(_) => {}
                Frame::Refused(why) => return Err(format!("{url}: {why}")),
                Frame::Closed => return Err(format!("{url}: not reached")),
                Frame::Timeout => return Err(format!("{url}: no answer in time")),
            }
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    async fn recv(&mut self) -> Frame {
        if self.expired {
            return Frame::Timeout;
        }
        let frame = self.frames.recv().await.unwrap_or(Frame::Closed);
        if let Frame::Text(text) = &frame {
            self.backlog.borrow_mut().release(text.len());
        }
        self.expired |= matches!(frame, Frame::Timeout);
        frame
    }

    fn send(&self, text: &str) -> Result<(), String> {
        self.ws
            .send_with_str(text)
            .map_err(|e| format!("{}: {}", self.url, said(&e)))
    }

    fn authenticate(&mut self, challenge: &str) -> Result<(), String> {
        let Some(keys) = &self.keys else {
            return Ok(());
        };
        let tag = |name: &str, value: &str| Tag::parse([name, value]).map_err(|e| e.to_string());
        let tags = [tag("relay", &self.url)?, tag("challenge", challenge)?];
        let event = EventBuilder::new(Kind::Authentication, "")
            .tags(tags)
            .finalize(keys)
            .map_err(|e| e.to_string())?;
        self.authenticated = true;
        self.send(&wire::auth(&event))
    }

    /// The events `filter` asks for, up to `held` bytes of them, and whether
    /// the relay may hold more than they are.
    pub async fn events(
        &mut self,
        filter: &Filter,
        held: usize,
    ) -> Result<(Vec<Event>, bool), String> {
        let mut again = true;
        loop {
            self.requests += 1;
            let sub = format!("w{}", self.requests);
            self.send(&wire::req(&sub, filter))?;
            let mut gather = Gather::new(&sub, filter, held);
            let flow = loop {
                match self.recv().await {
                    Frame::Text(text) => match wire::parse(&text, MAX_MESSAGE) {
                        Ok(Incoming::Auth { challenge }) => self.authenticate(&challenge)?,
                        Ok(message) => match gather.take(message) {
                            Flow::More => {}
                            flow => break flow,
                        },
                        // What is not understood is passed over.
                        Err(_) => {}
                    },
                    Frame::Open => {}
                    Frame::Refused(why) => return Err(format!("{}: {why}", self.url)),
                    Frame::Closed => return Err(format!("{}: disconnected", self.url)),
                    Frame::Timeout => return Err(format!("{}: no answer in time", self.url)),
                }
            };
            match flow {
                Flow::Done => {
                    let _ = self.send(&wire::close(&sub));
                    return Ok(gather.into_events());
                }
                // Asked again once authenticated, as relays serving gift
                // wraps to their addressee alone ask.
                Flow::Closed(why) if again && self.authenticated && wire::needs_auth(&why) => {
                    again = false;
                }
                Flow::Closed(why) => return Err(format!("{}: {why}", self.url)),
                Flow::More => unreachable!("a request goes on until it is done"),
            }
        }
    }

    /// Publish `event`: whether the relay took it.
    pub async fn publish(&mut self, event: &Event) -> Result<(), String> {
        self.send(&wire::publish(event))?;
        let id = event.id.to_hex();
        loop {
            match self.recv().await {
                Frame::Text(text) => match wire::parse(&text, MAX_MESSAGE) {
                    Ok(Incoming::Ok {
                        id: of,
                        accepted,
                        message,
                    }) if of == id => {
                        return if accepted {
                            Ok(())
                        } else {
                            Err(format!("{}: {message}", self.url))
                        };
                    }
                    Ok(Incoming::Auth { challenge }) => self.authenticate(&challenge)?,
                    _ => {}
                },
                Frame::Open => {}
                Frame::Refused(why) => return Err(format!("{}: {why}", self.url)),
                Frame::Closed => return Err(format!("{}: disconnected", self.url)),
                Frame::Timeout => return Err(format!("{}: no answer in time", self.url)),
            }
        }
    }
}
