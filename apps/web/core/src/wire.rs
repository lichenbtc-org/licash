//! What a Nostr relay and a wallet say to each other (NIP-01), apart from the
//! WebSocket that carries it (relay.rs): messages read and written, and the
//! bounds of what one request takes in.

use std::collections::HashSet;

use nostr::prelude::{Event, EventId, Filter, MatchEventOptions};
use serde_json::{json, Value};

/// The largest message taken from a relay, in bytes: a gift wrap is at most
/// [`licash_nostr::mailbox::MAX_WRAP`] and its JSON a little more.
pub const MAX_MESSAGE: usize = licash_nostr::mailbox::MAX_WRAP + 4 * 1024;

/// The most events one request takes, whatever its limit says.
pub const MAX_EVENTS: usize = 2 * licash_nostr::mailbox::MAX_MAIL;

/// A message of a relay.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Event {
        sub: String,
        event: Box<Event>,
    },
    Eose {
        sub: String,
    },
    Ok {
        id: String,
        accepted: bool,
        message: String,
    },
    Closed {
        sub: String,
        message: String,
    },
    Auth {
        challenge: String,
    },
    /// A notice, or what a wallet does not use.
    Other,
}

/// `text`, a message of a relay of at most `max` bytes, read; an error says
/// why it is not.
pub fn parse(text: &str, max: usize) -> Result<Incoming, String> {
    if text.len() > max {
        return Err(format!("a message of {} bytes, over {max}", text.len()));
    }
    let Value::Array(parts) = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?
    else {
        return Err("not an array".into());
    };
    let string = |n: usize| parts.get(n).and_then(Value::as_str).map(str::to_owned);
    let kind = string(0).ok_or("no message type")?;
    let need = |n: usize| string(n).ok_or_else(|| format!("{kind}: missing field {n}"));
    Ok(match kind.as_str() {
        "EVENT" => {
            let event = parts.get(2).ok_or("EVENT: no event")?;
            let event = Event::from_json(event.to_string()).map_err(|e| format!("EVENT: {e}"))?;
            Incoming::Event {
                sub: need(1)?,
                event: Box::new(event),
            }
        }
        "EOSE" => Incoming::Eose { sub: need(1)? },
        "OK" => Incoming::Ok {
            id: need(1)?,
            accepted: parts
                .get(2)
                .and_then(Value::as_bool)
                .ok_or("OK: no verdict")?,
            message: string(3).unwrap_or_default(),
        },
        "CLOSED" => Incoming::Closed {
            sub: need(1)?,
            message: string(2).unwrap_or_default(),
        },
        "AUTH" => Incoming::Auth {
            challenge: need(1)?,
        },
        _ => Incoming::Other,
    })
}

pub fn req(sub: &str, filter: &Filter) -> String {
    json!(["REQ", sub, filter]).to_string()
}

pub fn close(sub: &str) -> String {
    json!(["CLOSE", sub]).to_string()
}

pub fn publish(event: &Event) -> String {
    format!("[\"EVENT\",{}]", event.as_json())
}

pub fn auth(event: &Event) -> String {
    format!("[\"AUTH\",{}]", event.as_json())
}

/// Whether a relay's `message` for a refusal asks the client to authenticate
/// first (NIP-42).
pub fn needs_auth(message: &str) -> bool {
    message.starts_with("auth-required")
}

/// How a request goes on after a message.
#[derive(Debug, PartialEq, Eq)]
pub enum Flow {
    More,
    /// The relay has sent all it holds, or all that is taken from it.
    Done,
    /// The relay closed the request, saying why.
    Closed(String),
}

/// The events one request takes: those of its own subscription that its
/// filter asks for, signed, each once, of so many bytes and events at most.
pub struct Gather {
    sub: String,
    filter: Filter,
    held: usize,
    events: Vec<Event>,
    seen: HashSet<EventId>,
    /// Whether it stopped taking: past its bounds, so the relay may hold more.
    pub full: bool,
}

impl Gather {
    /// A request `sub` of `filter`, taking `held` bytes at most.
    pub fn new(sub: &str, filter: &Filter, held: usize) -> Self {
        Self {
            sub: sub.to_owned(),
            filter: filter.clone(),
            held,
            events: Vec::new(),
            seen: HashSet::new(),
            full: false,
        }
    }

    pub fn take(&mut self, message: Incoming) -> Flow {
        match message {
            Incoming::Eose { sub } if sub == self.sub => Flow::Done,
            Incoming::Closed { sub, message } if sub == self.sub => Flow::Closed(message),
            Incoming::Event { sub, event } if sub == self.sub => self.add(*event),
            _ => Flow::More,
        }
    }

    fn add(&mut self, event: Event) -> Flow {
        // A relay may send what was not asked for, or what is not signed.
        let asked = self
            .filter
            .match_event(&event, MatchEventOptions::default());
        if !asked || self.seen.contains(&event.id) || event.verify().is_err() {
            return Flow::More;
        }
        let size = licash_nostr::mailbox::size(&event);
        if self.events.len() >= MAX_EVENTS || size > self.held {
            self.full = true;
            return Flow::Done;
        }
        self.held -= size;
        self.seen.insert(event.id);
        self.events.push(event);
        Flow::More
    }

    /// What was taken, and whether the relay may hold more.
    pub fn into_events(self) -> (Vec<Event>, bool) {
        (self.events, self.full)
    }
}

/// The most messages a relay may have sent that are not yet read.
pub const MAX_PENDING_MESSAGES: usize = 256;

/// The most bytes of messages a relay may have sent that are not yet read.
pub const MAX_PENDING_BYTES: usize = 4 << 20;

/// Why a relay's message is not taken: the relay is closed on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not text, as NIP-01 says all of it is.
    NotText,
    /// A message over [`MAX_MESSAGE`].
    TooLarge,
    /// Messages arriving faster than they are read.
    Backlog,
    /// Refused already: the socket is closing, and what it still delivers
    /// is let fall.
    Closing,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotText => "sent what is not text",
            Self::TooLarge => "sent a message over its bound",
            Self::Backlog => "sent more than was read",
            Self::Closing => "closing",
        })
    }
}

/// What a relay has sent that is not yet read, kept within
/// [`MAX_PENDING_MESSAGES`] and [`MAX_PENDING_BYTES`]: the socket's
/// messages are queued as they come, whatever the pace of their reader.
#[derive(Debug, Default)]
pub struct Backlog {
    messages: usize,
    bytes: usize,
    closing: bool,
}

impl Backlog {
    /// Whether a message of `units` UTF-16 units (a JavaScript string's
    /// length) may be turned into text at all: its UTF-8 is never shorter,
    /// so one over the bound is refused unread, and the backlog closed.
    pub fn check_length(&mut self, units: usize) -> Result<(), Refusal> {
        if self.closing {
            Err(Refusal::Closing)
        } else if units > MAX_MESSAGE {
            Err(self.refuse(Refusal::TooLarge))
        } else {
            Ok(())
        }
    }

    /// Queue a message of `bytes`, or refuse it: the first refusal closes
    /// the backlog, and every message after it is refused as [`Refusal::Closing`].
    pub fn admit(&mut self, bytes: usize) -> Result<(), Refusal> {
        if self.closing {
            return Err(Refusal::Closing);
        }
        let refusal = if bytes > MAX_MESSAGE {
            Some(Refusal::TooLarge)
        } else if self.messages >= MAX_PENDING_MESSAGES || bytes > MAX_PENDING_BYTES - self.bytes {
            Some(Refusal::Backlog)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.closing = true;
            return Err(refusal);
        }
        self.messages += 1;
        self.bytes += bytes;
        Ok(())
    }

    /// Close the backlog for a refusal of its own (a frame not text):
    /// returns the refusal, or [`Refusal::Closing`] if the backlog was
    /// closed already.
    pub fn refuse(&mut self, refusal: Refusal) -> Refusal {
        if std::mem::replace(&mut self.closing, true) {
            Refusal::Closing
        } else {
            refusal
        }
    }

    /// A message of `bytes` taken by its reader.
    pub fn release(&mut self, bytes: usize) {
        self.messages = self.messages.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(bytes);
    }
}

#[cfg(test)]
mod tests {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Timestamp};

    use super::*;

    fn note(keys: &Keys, text: &str) -> Event {
        EventBuilder::new(Kind::TextNote, text)
            .custom_created_at(Timestamp::from_secs(1_800_000_000))
            .finalize(keys)
            .unwrap()
    }

    fn said(sub: &str, event: &Event) -> Incoming {
        parse(
            &format!(r#"["EVENT","{sub}",{}]"#, event.as_json()),
            MAX_MESSAGE,
        )
        .unwrap()
    }

    #[test]
    fn messages_of_a_relay_are_read() {
        let event = note(&Keys::generate(), "hi");
        assert_eq!(
            said("a", &event),
            Incoming::Event {
                sub: "a".into(),
                event: Box::new(event)
            }
        );
        let read = |text| parse(text, MAX_MESSAGE);
        assert_eq!(
            read(r#"["EOSE","a"]"#),
            Ok(Incoming::Eose { sub: "a".into() })
        );
        assert_eq!(
            read(r#"["OK","ab",false,"blocked: no"]"#),
            Ok(Incoming::Ok {
                id: "ab".into(),
                accepted: false,
                message: "blocked: no".into()
            })
        );
        assert_eq!(
            read(r#"["OK","ab",true]"#),
            Ok(Incoming::Ok {
                id: "ab".into(),
                accepted: true,
                message: String::new()
            })
        );
        assert_eq!(
            read(r#"["CLOSED","a","auth-required: x"]"#),
            Ok(Incoming::Closed {
                sub: "a".into(),
                message: "auth-required: x".into()
            })
        );
        assert_eq!(
            read(r#"["AUTH","c"]"#),
            Ok(Incoming::Auth {
                challenge: "c".into()
            })
        );
        assert_eq!(read(r#"["NOTICE","hello"]"#), Ok(Incoming::Other));
        for bad in [
            "",
            "{}",
            "[]",
            "[1]",
            r#"["EVENT","a"]"#,
            r#"["EVENT","a",{}]"#,
            r#"["OK","a"]"#,
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(needs_auth("auth-required: please"));
        assert!(!needs_auth("blocked: no"));
    }

    #[test]
    fn a_message_over_its_bound_is_not_read() {
        let text = format!(r#"["NOTICE","{}"]"#, "a".repeat(100));
        assert!(parse(&text, 50).is_err());
        assert!(parse(&text, 200).is_ok());
    }

    #[test]
    fn requests_and_events_are_written_for_relays() {
        let keys = Keys::generate();
        let event = note(&keys, "hi");
        let filter = Filter::new().kind(Kind::TextNote).limit(3);
        let sent: Value = serde_json::from_str(&req("s", &filter)).unwrap();
        assert_eq!(sent[0], "REQ");
        assert_eq!(sent[1], "s");
        assert_eq!(sent[2]["limit"], 3);
        assert_eq!(sent[2]["kinds"], json!([1]));
        assert_eq!(close("s"), r#"["CLOSE","s"]"#);
        let sent: Value = serde_json::from_str(&publish(&event)).unwrap();
        assert_eq!(sent[0], "EVENT");
        assert_eq!(sent[1]["id"], event.id.to_hex());
        let sent: Value = serde_json::from_str(&auth(&event)).unwrap();
        assert_eq!(sent[0], "AUTH");
    }

    #[test]
    fn a_request_takes_what_its_filter_asks_signed_and_once() {
        let keys = Keys::generate();
        let filter = Filter::new().kind(Kind::TextNote);
        let mut gather = Gather::new("a", &filter, 1 << 20);
        let wanted = note(&keys, "one");
        let other_kind = EventBuilder::new(Kind::Custom(7), "x")
            .finalize(&keys)
            .unwrap();
        let mut forged = note(&keys, "two");
        forged.content = "changed".into();
        for message in [
            said("a", &wanted),
            said("a", &wanted),
            said("a", &other_kind),
            said("a", &forged),
            said("b", &note(&keys, "other request")),
        ] {
            assert_eq!(gather.take(message), Flow::More);
        }
        assert_eq!(gather.take(Incoming::Eose { sub: "b".into() }), Flow::More);
        assert_eq!(gather.take(Incoming::Eose { sub: "a".into() }), Flow::Done);
        let (events, full) = gather.into_events();
        assert_eq!(events, [wanted]);
        assert!(!full);
    }

    #[test]
    fn a_request_stops_taking_past_its_bytes() {
        let keys = Keys::generate();
        let filter = Filter::new().kind(Kind::TextNote);
        let (one, two) = (note(&keys, "one"), note(&keys, "two"));
        let held = licash_nostr::mailbox::size(&one) + 10;
        let mut gather = Gather::new("a", &filter, held);
        assert_eq!(gather.take(said("a", &one)), Flow::More);
        assert_eq!(gather.take(said("a", &two)), Flow::Done);
        let (events, full) = gather.into_events();
        assert_eq!(events, [one]);
        assert!(full);
    }

    #[test]
    fn a_relay_closing_a_request_says_why() {
        let mut gather = Gather::new("a", &Filter::new(), 100);
        let closed = Incoming::Closed {
            sub: "a".into(),
            message: "error: slow down".into(),
        };
        assert_eq!(gather.take(closed), Flow::Closed("error: slow down".into()));
    }

    #[test]
    fn a_length_over_the_bound_is_refused_before_it_is_turned_into_text() {
        let mut backlog = Backlog::default();
        assert_eq!(backlog.check_length(MAX_MESSAGE), Ok(()));
        assert_eq!(
            backlog.check_length(MAX_MESSAGE + 1),
            Err(Refusal::TooLarge)
        );
        assert_eq!(backlog.check_length(1), Err(Refusal::Closing));
    }

    #[test]
    fn messages_are_queued_up_to_the_count_and_then_the_relay_is_refused() {
        let mut backlog = Backlog::default();
        for _ in 0..MAX_PENDING_MESSAGES {
            backlog.admit(1).unwrap();
        }
        assert_eq!(backlog.admit(1), Err(Refusal::Backlog));
        assert_eq!(backlog.admit(1), Err(Refusal::Closing));
    }

    #[test]
    fn reading_a_message_makes_room_for_another() {
        let mut backlog = Backlog::default();
        for _ in 0..MAX_PENDING_MESSAGES {
            backlog.admit(10).unwrap();
        }
        backlog.release(10);
        assert_eq!(backlog.admit(10), Ok(()));
    }

    /// A backlog holding as many messages of [`MAX_MESSAGE`] as the byte
    /// budget takes, and the bytes of the budget left.
    fn nearly_full() -> (Backlog, usize) {
        let mut backlog = Backlog::default();
        let fit = MAX_PENDING_BYTES / MAX_MESSAGE;
        assert!(fit < MAX_PENDING_MESSAGES);
        for _ in 0..fit {
            backlog.admit(MAX_MESSAGE).unwrap();
        }
        (backlog, MAX_PENDING_BYTES - fit * MAX_MESSAGE)
    }

    #[test]
    fn the_last_byte_of_the_budget_is_taken() {
        let (mut backlog, left) = nearly_full();
        assert_eq!(backlog.admit(left), Ok(()));
    }

    #[test]
    fn a_message_passing_the_byte_budget_is_refused_and_the_relay_closed() {
        let (mut backlog, left) = nearly_full();
        assert_eq!(backlog.admit(left + 1), Err(Refusal::Backlog));
        assert_eq!(backlog.admit(0), Err(Refusal::Closing));
    }

    #[test]
    fn an_oversize_message_is_refused_whatever_the_backlog() {
        let mut backlog = Backlog::default();
        assert_eq!(backlog.admit(MAX_MESSAGE + 1), Err(Refusal::TooLarge));
        assert_eq!(backlog.admit(1), Err(Refusal::Closing));
    }

    #[test]
    fn only_the_first_refusal_is_told() {
        let mut backlog = Backlog::default();
        assert_eq!(backlog.refuse(Refusal::NotText), Refusal::NotText);
        assert_eq!(backlog.refuse(Refusal::NotText), Refusal::Closing);
        assert_eq!(backlog.admit(1), Err(Refusal::Closing));
    }
}
