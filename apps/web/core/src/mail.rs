//! The decisions of looking through a mailbox on relays, apart from the
//! sockets: how far to page, what is read again, where mail is looked for.
//! licash-nostr's `Paging` and `open` do the protocol; this holds what
//! the native wallet's mailbox keeps between its looks, the web wallet's
//! worker keeping it only while the wallet is open (what it takes is
//! recorded by the wallet itself, once).

use std::{
    cell::Cell,
    collections::{BTreeSet, HashSet},
    rc::Rc,
    time::Duration,
};

use licash_nostr::mailbox::{self, Mail, Paging, MAX_HELD};
use nostr::prelude::{Event, EventId, Filter, Keys, PublicKey, Timestamp};

/// How long a look is given at each relay: connecting, and every page.
pub const LOOK: Duration = Duration::from_secs(20);

/// The most relays a wallet looks on, or mails to, at once.
pub const MAX_RELAYS: usize = 8;

/// The most gift wraps dealt with remembered at once, in two halves: the
/// older half forgotten as the newer fills. One forgotten is opened again
/// if a relay still holds it, then dealt with as before.
const MAX_SEEN: usize = 8 * 1024;

/// The bytes a look takes from all its relays together, shared.
#[derive(Clone)]
pub struct Budget(Rc<Cell<usize>>);

impl Budget {
    pub fn new(bytes: usize) -> Self {
        Self(Rc::new(Cell::new(bytes)))
    }

    /// A look's usual: [`MAX_HELD`] bytes.
    pub fn usual() -> Self {
        Self::new(MAX_HELD)
    }

    /// Whether `bytes` more fit, then taken.
    fn take(&self, bytes: usize) -> bool {
        match self.0.get().checked_sub(bytes) {
            Some(left) => {
                self.0.set(left);
                true
            }
            None => false,
        }
    }

    pub fn left(&self) -> usize {
        self.0.get()
    }
}

/// A look through one relay's mail, page by page ([`Paging`]).
pub struct Looking {
    paging: Paging,
    budget: Budget,
    events: BTreeSet<Event>,
}

impl Looking {
    /// A look through the mail of mailbox `to` as of `now`, taking its bytes
    /// from `budget`.
    pub fn new(to: PublicKey, now: Timestamp, budget: Budget) -> Self {
        Self {
            paging: Paging::new(to, now),
            budget,
            events: BTreeSet::new(),
        }
    }

    /// The filter of the page to ask next.
    pub fn page(&self) -> Filter {
        self.paging.page()
    }

    /// Takes in the `page` the relay answered, `elapsed` after the look began
    /// of its `timeout`. Returns `None` if [`Looking::page`] is to be asked
    /// next; else the look is done, and whether the relay's mail was not read
    /// through, as far back as relays keep it.
    pub fn answered(
        &mut self,
        page: Vec<Event>,
        elapsed: Duration,
        timeout: Duration,
    ) -> Option<bool> {
        let answered = page.len();
        let oldest = page.iter().map(|event| event.created_at).min();
        let mut fresh = 0;
        for event in page {
            if self.events.contains(&event) {
                continue;
            }
            if !self.budget.take(mailbox::size(&event)) {
                return Some(true);
            }
            self.events.insert(event);
            fresh += 1;
        }
        self.paging
            .answered(answered, fresh, oldest, elapsed, timeout)
    }

    pub fn into_events(self) -> BTreeSet<Event> {
        self.events
    }
}

/// The gift wraps dealt with, the newest [`MAX_SEEN`] at most: no payment of
/// the mailbox's, or taken for good, not opened again while a worker keeps it.
#[derive(Default)]
pub struct Seen {
    newer: HashSet<EventId>,
    older: HashSet<EventId>,
}

impl Seen {
    pub fn contains(&self, id: &EventId) -> bool {
        self.newer.contains(id) || self.older.contains(id)
    }

    pub fn insert(&mut self, id: EventId) {
        if self.newer.len() >= MAX_SEEN / 2 {
            self.older = std::mem::take(&mut self.newer);
        }
        self.newer.insert(id);
    }
}

/// The payments among `events`, a mailbox's gift wraps, not dealt with
/// already ([`Seen`]), opened by its `keys`, oldest first. The others, that
/// are no payment of it, are dealt with.
pub fn payments(
    events: impl IntoIterator<Item = Event>,
    keys: &Keys,
    seen: &mut Seen,
    now: Timestamp,
) -> Vec<Mail> {
    let mut mail = Vec::new();
    for event in events {
        if seen.contains(&event.id) {
            continue;
        }
        match mailbox::open(keys, &event, now) {
            Some(one) => mail.push(one),
            None => seen.insert(event.id),
        }
    }
    mail.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    mail
}

/// What the bearer drops among `events`, the gift wraps relays returned for
/// a drop's mailbox, say, opened by its `keys`: each distinct content once,
/// newest first, at most [`mailbox::MAX_DROPS`]. Payments and what is not
/// for `keys` are left out.
pub fn drops(events: impl IntoIterator<Item = Event>, keys: &Keys, now: Timestamp) -> Vec<String> {
    let mut opened: Vec<Mail> = events
        .into_iter()
        .filter_map(|event| mailbox::open_drop(keys, &event, now))
        .collect();
    opened.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    let mut contents: Vec<String> = Vec::new();
    for mail in opened {
        if !contents.contains(&mail.content) && contents.len() < mailbox::MAX_DROPS {
            contents.push(mail.content);
        }
    }
    contents
}

/// `relays` usable for a WebSocket, each once, at most [`MAX_RELAYS`], in
/// order. A page reaches `wss://` ones; `ws://` ones only on a local host or
/// an onion service, where nothing in the clear passes over a network.
pub fn usable(relays: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for relay in relays {
        let relay = relay.trim().trim_end_matches('/').to_owned();
        let Ok(url) = url::Url::parse(&relay) else {
            continue;
        };
        let secure = url.scheme() == "wss";
        let clear = url.scheme() == "ws";
        let host = url.host_str().unwrap_or_default();
        let private = host == "localhost"
            || host == "127.0.0.1"
            || host == "[::1]"
            || host.ends_with(".onion");
        if (secure || (clear && private))
            && url.username().is_empty()
            && !kept.contains(&relay)
            && kept.len() < MAX_RELAYS
        {
            kept.push(relay);
        }
    }
    kept
}

/// Where to look for what hubs and providers announced: `asked` (the deploy's
/// and the person's), those of the hubs trusted `named`, then the network's
/// defaults.
pub fn announcing_relays(network: &str, asked: &[String], named: &[String]) -> Vec<String> {
    usable(
        asked
            .iter()
            .chain(named)
            .cloned()
            .chain(licash_nostr::default_relays(network, false)),
    )
}

#[cfg(test)]
mod tests {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Kind};

    use super::*;

    fn wrap(n: u64, secs: u64) -> Event {
        EventBuilder::new(Kind::GiftWrap, n.to_string())
            .custom_created_at(Timestamp::from_secs(secs))
            .finalize(&Keys::generate())
            .unwrap()
    }

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn drops_are_opened_newest_first_each_once() {
        let keys = Keys::generate();
        let to = keys.public_key();
        let at = |secs: u64| Timestamp::from_secs(NOW + secs);
        let sealer = Keys::generate();
        let drop =
            |content: &str, secs: u64| mailbox::wrap_drop(to, content, &sealer, at(secs)).unwrap();
        let events = vec![
            drop("old", 1),
            drop("new", 3),
            drop("new", 2),
            mailbox::wrap(to, "a payment", &sealer, at(4)).unwrap(),
            drop("mid", 2),
        ];
        let others = Keys::generate();
        assert!(drops(events.clone(), &others, at(5)).is_empty());
        assert_eq!(drops(events, &keys, at(5)), ["new", "mid", "old"]);
    }

    #[test]
    fn a_short_page_ends_a_look_and_a_full_one_asks_the_one_before() {
        let to = Keys::generate().public_key();
        let (quick, timeout) = (Duration::ZERO, Duration::from_secs(20));
        let mut look = Looking::new(to, Timestamp::from_secs(NOW), Budget::usual());
        assert!(look.page().until.is_none());
        let page: Vec<Event> = (0..mailbox::MAX_MAIL as u64)
            .map(|n| wrap(n, NOW - 1_000 - n))
            .collect();
        let oldest = page.iter().map(|e| e.created_at).min().unwrap();
        assert_eq!(look.answered(page, quick, timeout), None);
        assert_eq!(look.page().until, Some(oldest));
        // A short page: done, all read.
        assert_eq!(
            look.answered(vec![wrap(9_999, NOW - 5_000)], quick, timeout),
            Some(false)
        );
        assert_eq!(look.into_events().len(), mailbox::MAX_MAIL + 1);
    }

    #[test]
    fn a_look_past_its_bytes_says_the_relay_holds_more() {
        let to = Keys::generate().public_key();
        let (one, two) = (wrap(1, NOW - 10), wrap(2, NOW - 20));
        let budget = Budget::new(mailbox::size(&one) + 5);
        let mut look = Looking::new(to, Timestamp::from_secs(NOW), budget.clone());
        let answered = look.answered(vec![one.clone(), two], Duration::ZERO, LOOK);
        assert_eq!(answered, Some(true));
        assert_eq!(look.into_events().into_iter().collect::<Vec<_>>(), [one]);
        assert_eq!(budget.left(), 5);
    }

    #[test]
    fn a_slow_look_is_said_full() {
        let to = Keys::generate().public_key();
        let mut look = Looking::new(to, Timestamp::from_secs(NOW), Budget::usual());
        let page = || -> Vec<Event> {
            (0..mailbox::MAX_MAIL as u64)
                .map(|n| wrap(n, NOW - 100))
                .collect()
        };
        // More than half the time given, with older mail still to come.
        assert_eq!(
            look.answered(page(), LOOK / 2 + Duration::from_millis(1), LOOK),
            Some(true)
        );
    }

    #[test]
    fn mail_is_opened_once_and_what_is_no_payment_is_dealt_with() {
        let (me, sealer) = (Keys::generate(), Keys::generate());
        let now = Timestamp::from_secs(NOW);
        let first = mailbox::wrap(me.public_key(), "first", &sealer, now).unwrap();
        let later = Timestamp::from_secs(NOW + 60);
        let second = mailbox::wrap(me.public_key(), "second", &sealer, later).unwrap();
        let other = mailbox::wrap(Keys::generate().public_key(), "not mine", &sealer, now).unwrap();
        let mut seen = Seen::default();
        let events = [second.clone(), other.clone(), first.clone()];
        let mail = payments(events.clone(), &me, &mut seen, later);
        let contents: Vec<_> = mail.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents, ["first", "second"]);
        // The one that is not ours is not opened again; those taken, said so.
        assert!(seen.contains(&other.id));
        assert!(!seen.contains(&first.id));
        seen.insert(first.id);
        let mail = payments(events, &me, &mut seen, later);
        assert_eq!(mail.len(), 1);
        assert_eq!(mail[0].content, "second");
    }

    #[test]
    fn what_is_remembered_is_bounded() {
        let mut seen = Seen::default();
        let first = wrap(0, NOW).id;
        seen.insert(first);
        for n in 1..MAX_SEEN as u64 {
            seen.insert(wrap(n, NOW).id);
        }
        // Kept for the turns of two halves, then forgotten.
        assert!(seen.contains(&first));
        seen.insert(wrap(MAX_SEEN as u64, NOW).id);
        assert!(!seen.contains(&first));
    }

    #[test]
    fn relays_are_secure_or_local_each_once_and_a_few() {
        let relays = [
            "wss://relay.example/",
            "wss://relay.example",
            "ws://relay.example",
            "ws://127.0.0.1:38390",
            "ws://abcdefghijklmnop.onion",
            "https://relay.example",
            "wss://user@relay.example",
            "not a url",
        ];
        assert_eq!(
            usable(relays.map(String::from)),
            [
                "wss://relay.example",
                "ws://127.0.0.1:38390",
                "ws://abcdefghijklmnop.onion"
            ]
        );
        let many: Vec<String> = (0..20).map(|n| format!("wss://r{n}.example")).collect();
        assert_eq!(usable(many).len(), MAX_RELAYS);
    }

    #[test]
    fn announcements_are_looked_for_where_asked_then_named_then_by_default() {
        let asked = vec!["ws://127.0.0.1:38390".to_owned()];
        let named = vec![
            "ws://127.0.0.1:38390".to_owned(),
            "wss://hub.example".to_owned(),
        ];
        let regtest = announcing_relays("regtest", &asked, &named);
        assert_eq!(regtest, ["ws://127.0.0.1:38390", "wss://hub.example"]);
        let signet = announcing_relays("signet", &[], &[]);
        assert!(!signet.is_empty() && signet.len() <= MAX_RELAYS);
        assert!(signet.iter().all(|r| r.starts_with("wss://")));
    }
}
