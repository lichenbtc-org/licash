//! Mailboxes: a wallet's key on Nostr, to which payers send the payments
//! they make it, as private messages are (NIP-17): a rumor of kind
//! [`PAYMENT`] holding the payment, sealed by a key of the payer's own for
//! that message and gift wrapped to the mailbox (NIP-59). Relays see only
//! that something is addressed to the mailbox, at a time up to two days
//! off; its payee alone opens it.
//!
//! Nothing says a payment arrived: a payer sends it again until its payee
//! has it, or hands it over otherwise, and the payee takes each once.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context;
use std::num::NonZeroU8;

use nostr::nips::nip13::SingleThreadPow;
use nostr::nips::nip44;
use nostr::nips::nip59::{GiftWrapSealBuilder, UnwrappedGift};
use nostr_sdk::prelude::{
    Client, ClientNotification, Event, EventBuilder, EventId, Filter, FinalizeEvent,
    FinalizeUnsignedEvent, Keys, Kind, PublicKey, Relay, RelayStatus, RelayUrl, StreamExt, Tag,
    Timestamp,
};

use crate::{ask_each, client, keys, Route, GRACE, MIN_GRACE};

/// The kind of the rumors: a payment, in JSON.
pub const PAYMENT: u16 = 8338;

/// How long relays keep a payment sent: past this, two days less at most,
/// it expires (NIP-40).
pub const KEEP: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// The most gift wraps asked of each relay at once: a page of its mail.
const MAX_MAIL: usize = 500;

/// The most pages of its mail asked of each relay in a look, each older
/// than the one before, while it answers full ones: past them, or past
/// half the time a relay is given to answer, it is said full.
const MAX_PAGES: usize = 64;

/// How far back a look pages through a relay's mail: as long as relays
/// keep a payment ([`KEEP`]), and the two days a gift wrap's time may be
/// early.
const LOOKED_BACK: Duration = Duration::from_secs(KEEP.as_secs() + 2 * 24 * 60 * 60);

/// The most gift wraps pushed kept between looks: past them, the next
/// look asks the relays for all the mail instead, as they keep it. Anyone
/// may gift wrap to a mailbox.
const MAX_PUSHED: usize = MAX_MAIL;

/// The most gift wraps dealt with remembered at once, in two halves: the
/// older half forgotten as the newer fills. One forgotten is opened again
/// if a relay still holds it, then dealt with as before.
const MAX_DONE: usize = 8 * 1024;

/// The largest gift wrap opened, in bytes of its content, and taken from a
/// relay at all, of its JSON: a payment is far smaller.
pub(crate) const MAX_WRAP: usize = 512 * 1024;

/// The most bytes of gift wraps (of their JSON) a look takes from all its
/// relays together, and kept of those pushed between looks, and of those
/// returned again: [`MAX_MAIL`] each as large as [`MAX_WRAP`] is 256 MB a
/// relay. Past them, the relays answering are said [`Mailbox::full`].
const MAX_HELD: usize = 64 * 1024 * 1024;

/// The largest event relays commonly take, in bytes of its JSON (the
/// default of strfry and of nostr-sdk's relay). A payment wrapped larger
/// is sent all the same, for relays that take more, but said too large
/// to mail when none takes it: its payer hands it over instead.
const COMMON_MAX_EVENT: usize = 64 * 1024;

/// Why a payment wrapped in `bytes` is not mailed.
fn too_large(bytes: usize) -> String {
    format!(
        "too large to mail, {} KB where relays commonly take {} KB at most",
        bytes.div_ceil(1024),
        COMMON_MAX_EVENT / 1024
    )
}

/// The proof of work of a payment's gift wrap, in leading zero bits of its
/// id ([`wrap`]): what relays may ask of mail to price junk, cheap to a
/// payer on a phone.
pub const POW: NonZeroU8 = NonZeroU8::new(12).unwrap();

/// How long a mailbox kept takes what its relays push alone, before
/// asking them for all the mail again: a relay that dropped and
/// reconnected pushes none sent in between.
const ASK_EVERY: Duration = Duration::from_secs(30);

/// A payment found in a mailbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mail {
    /// The gift wrap's identifier, in hex.
    pub id: String,
    /// The payment, as its payer wrote it.
    pub content: String,
    /// When its payer says it sent it, in seconds since the epoch.
    pub at: u64,
}

/// Send `content`, a payment, to the mailbox of x-only key `to` on
/// `relays`, reached through `route`: how many took it, at least one.
pub async fn send(
    to: &[u8; 32],
    content: &str,
    relays: &[String],
    route: &Route,
) -> anyhow::Result<usize> {
    let to = PublicKey::from_slice(to).context("a mailbox key")?;
    let sealer = Keys::generate();
    let wrap = wrap(to, content, &sealer).await?;
    let size = wrap.as_json().len();
    let client = client(relays, route, Some(sealer)).await?;
    // To each as soon as it connects: one slow would hold the others up.
    let sent = ask_each(client.relays().await, route, GRACE, |relay| {
        let wrap = wrap.clone();
        async move { Ok(relay.send_event(&wrap).await?) }
    })
    .await;
    client.shutdown().await;
    let sent = sent.with_context(|| match size > COMMON_MAX_EVENT {
        true => too_large(size),
        false => "no relay took the payment".to_owned(),
    })?;
    Ok(sent.len())
}

/// `content`, a payment, sealed by `sealer` and gift wrapped to `to`, as
/// [`nostr::nips::nip59::GiftWrapBuilder`] wraps it (NIP-59): by a key of its own, at a time up
/// to two days early, expiring [`KEEP`] after it. Its wrap carries a proof
/// of work of [`POW`] bits (NIP-13), mined by its payer, which relays may
/// ask of what they take to a mailbox: its nonce hashed before the content,
/// each try hashes the whole wrap, 50 ms or so for one of 14 KB.
async fn wrap(to: PublicKey, content: &str, sealer: &Keys) -> anyhow::Result<Event> {
    let rumor =
        EventBuilder::new(Kind::Custom(PAYMENT), content).finalize_unsigned(sealer.public_key());
    let seal = GiftWrapSealBuilder::new(rumor, to)
        .finalize(sealer)
        .context("seal the payment")?;
    let keys = Keys::generate();
    let sealed = nip44::encrypt(
        keys.secret_key(),
        &to,
        seal.as_json(),
        nip44::Version::default(),
    )
    .context("gift wrap the payment")?;
    // Random, of a key of its own: up to two days early, as NIP-59 has it.
    let random = Keys::generate().secret_key().to_secret_bytes();
    let early = u64::from_le_bytes(random[..8].try_into()?) % (2 * 24 * 60 * 60);
    let at = Timestamp::from_secs(Timestamp::now().as_secs().saturating_sub(early));
    let unsigned = EventBuilder::new(Kind::GiftWrap, sealed)
        .tags([Tag::public_key(to), Tag::expiration(at + KEEP)])
        .custom_created_at(at)
        .finalize_unsigned(keys.public_key());
    let mined = tokio::task::spawn_blocking(move || unsigned.mine(&SingleThreadPow, POW));
    let mined = mined.await.context("mine the gift wrap")?;
    let Ok(mined) = mined;
    mined.finalize(&keys).context("sign the gift wrap")
}

/// The payments in the mailbox of `secret` on `relays`, asked through
/// `route`, oldest first: each once, whatever relays hold it. Relays that
/// do not answer in time are skipped; fails only if none answered.
pub async fn fetch(
    secret: &[u8; 32],
    relays: &[String],
    route: &Route,
) -> anyhow::Result<Vec<Mail>> {
    let mailbox = Mailbox::open(secret, relays, route).await?;
    let mail = mailbox.fetch().await;
    mailbox.close().await;
    mail
}

/// A mailbox looked in again and again, its relays kept connected in
/// between, for a wallet waiting for payments (an app open): a look asks
/// those connected at once, rather than connecting to each anew, which
/// takes seconds over Tor. Relays see what they would of each look apart:
/// the mailbox asking for its mail, through the same circuits.
pub struct Mailbox {
    client: Client,
    keys: Keys,
    relays: Vec<String>,
    route: Route,
    /// The gift wraps dealt with for good ([`Mailbox::done`]), or that are
    /// no payment of its: not opened again, a look then costing nothing
    /// for each (opening a payment taken already takes milliseconds, and a
    /// mailbox holds two weeks of them). [`MAX_DONE`] at most.
    done: Mutex<Done>,
    /// The payments the last look returned, not [`Mailbox::done`] since:
    /// returned again by the next, whether the relays are asked or not.
    /// The newest [`MAX_MAIL`] at most ([`keep_newest`]).
    returned: Mutex<BTreeSet<Event>>,
    /// What the relays pushed since the last look, and which push.
    pushed: Arc<Mutex<Pushed>>,
    /// Told of each push: [`Mailbox::arrivals`].
    arrived: Arc<tokio::sync::Notify>,
    /// Taking in what the relays push, until closed.
    listening: tokio::task::JoinHandle<()>,
    /// The relays whose answer to the last look asking them filled all it
    /// asks for: [`Mailbox::full`].
    full: Mutex<Vec<String>>,
}

/// The mail a mailbox kept is pushed between its looks.
#[derive(Default)]
struct Pushed {
    /// The gift wraps pushed since the last look.
    events: BTreeSet<Event>,
    /// Their bytes, [`MAX_HELD`] at most.
    bytes: usize,
    /// The relays asked to push new mail: for good, asked again as each
    /// reconnects.
    relays: HashSet<RelayUrl>,
    /// When the relays were last asked for all the mail: never if none.
    asked: Option<Instant>,
}

impl Pushed {
    /// `event`, pushed: [`MAX_PUSHED`] kept at most, of [`MAX_HELD`] bytes,
    /// the relays asked for all the mail next instead.
    fn take(&mut self, event: Event) {
        let bytes = self.bytes + size(&event);
        if self.events.len() < MAX_PUSHED && bytes <= MAX_HELD {
            if self.events.insert(event) {
                self.bytes = bytes;
            }
        } else {
            self.asked = None;
        }
    }

    /// Those pushed since the last look, from then on none.
    fn drain(&mut self) -> BTreeSet<Event> {
        self.bytes = 0;
        std::mem::take(&mut self.events)
    }
}

/// The bytes left of what a look takes from its relays together.
struct Budget(Mutex<usize>);

impl Budget {
    /// Whether `bytes` more fit, then taken.
    fn take(&self, bytes: usize) -> bool {
        let mut left = lock(&self.0);
        match left.checked_sub(bytes) {
            Some(less) => {
                *left = less;
                true
            }
            None => false,
        }
    }
}

/// The gift wraps dealt with, the newest [`MAX_DONE`] at most.
#[derive(Default)]
struct Done {
    newer: HashSet<EventId>,
    older: HashSet<EventId>,
}

impl Done {
    fn contains(&self, id: &EventId) -> bool {
        self.newer.contains(id) || self.older.contains(id)
    }

    fn insert(&mut self, id: EventId) {
        if self.newer.len() >= MAX_DONE / 2 {
            self.older = std::mem::take(&mut self.newer);
        }
        self.newer.insert(id);
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        self.listening.abort();
    }
}

impl Mailbox {
    /// The mailbox of `secret` on `relays`, reached through `route`: not
    /// connected until first looked in.
    pub async fn open(secret: &[u8; 32], relays: &[String], route: &Route) -> anyhow::Result<Self> {
        let keys = keys(secret)?;
        // Relays may serve gift wraps only to their addressee (NIP-42).
        let client = client(relays, route, Some(keys.clone())).await?;
        let pushed = Arc::new(Mutex::new(Pushed::default()));
        let mut notifications = client.notifications();
        let into = pushed.clone();
        let arrived = Arc::new(tokio::sync::Notify::new());
        let telling = arrived.clone();
        let listening = tokio::spawn(async move {
            while let Some(notification) = notifications.next().await {
                // Each the first time seen: what the looks return too.
                if let ClientNotification::Event { event, .. } = notification {
                    if event.kind == Kind::GiftWrap {
                        lock(&into).take(*event);
                        telling.notify_one();
                    }
                }
            }
        });
        Ok(Self {
            client,
            keys,
            relays: relays.to_vec(),
            route: route.clone(),
            done: Mutex::default(),
            returned: Mutex::default(),
            pushed,
            arrived,
            listening,
            full: Mutex::default(),
        })
    }

    /// Told each time the relays push mail, once looked in: one waiting
    /// on it (`notified().await`) wakes then, or at once if pushed since
    /// the last wake. Held apart from the mailbox, for a wait not to hold
    /// it from the looks.
    pub fn arrivals(&self) -> Arc<tokio::sync::Notify> {
        self.arrived.clone()
    }

    /// Whether it is the mailbox of `secret` on `relays`.
    pub fn is(&self, secret: &[u8; 32], relays: &[String]) -> bool {
        let same = keys(secret).is_ok_and(|keys| keys.public_key() == self.keys.public_key());
        same && self.relays == relays
    }

    /// The payments in it, as [`fetch`], but those [`Mailbox::done`]
    /// (those of the last look not done with returned again). A look asks
    /// the relays connected, if any (the others connecting for the next
    /// meanwhile), else each as soon as it connects, for all the mail,
    /// each asked first to push it the new mail from then on. Until
    /// `ASK_EVERY` later, while one of those is connected, a look takes
    /// what they pushed, at once, asking nothing.
    pub async fn fetch(&self) -> anyhow::Result<Vec<Mail>> {
        let relays: Vec<_> = self.client.relays().await.into_iter().collect();
        let pushing = {
            let pushed = self.pushed();
            let asked = pushed.asked.is_some_and(|at| at.elapsed() < ASK_EVERY);
            asked
                && relays
                    .iter()
                    .any(|(url, r)| pushed.relays.contains(url) && connected(r))
        };
        let mut events = if pushing {
            BTreeSet::new()
        } else {
            self.ask(relays).await?
        };
        // Each once, whatever relays hold it.
        events.append(&mut self.pushed().drain());
        let mut returned = lock(&self.returned);
        events.append(&mut returned);
        let mut done = lock(&self.done);
        let mut mail = Vec::new();
        for event in events {
            if done.contains(&event.id) {
                continue;
            }
            match open(&self.keys, &event) {
                Some(one) => {
                    mail.push(one);
                    returned.insert(event);
                }
                None => {
                    done.insert(event.id);
                }
            }
        }
        keep_newest(&mut returned);
        mail.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        Ok(mail)
    }

    /// All the mail on `relays`, as [`Mailbox::fetch`] asks for it, each
    /// relay asked first to push the new mail from then on: page by page of
    /// [`MAX_MAIL`] gift wraps, newest first, [`MAX_PAGES`] of each at
    /// most, of [`MAX_HELD`] bytes from all.
    async fn ask(&self, relays: Vec<(RelayUrl, Relay)>) -> anyhow::Result<BTreeSet<Event>> {
        self.ask_within(relays, MAX_HELD).await
    }

    /// [`Mailbox::ask`], taking `held` bytes at most, each relay's answer
    /// read as it comes. A relay answering a full page is asked the page
    /// before it (`until` the oldest of it, its second included, as many
    /// gift wraps may share one), until a page is short, or reaches
    /// [`LOOKED_BACK`]: past `held`, [`MAX_PAGES`] or half its time, or
    /// stepping past a second holding more than a page, it is said full.
    async fn ask_within(
        &self,
        mut relays: Vec<(RelayUrl, Relay)>,
        held: usize,
    ) -> anyhow::Result<BTreeSet<Event>> {
        let budget = Arc::new(Budget(Mutex::new(held)));
        let to = self.keys.public_key();
        let all = Filter::new()
            .kind(Kind::GiftWrap)
            .pubkey(to)
            .limit(MAX_MAIL);
        // None held already: what comes from now on.
        let new = Filter::new().kind(Kind::GiftWrap).pubkey(to).limit(0);
        let timeout = self.route.timeout();
        let asked = Instant::now();
        if relays.iter().any(|(_, r)| connected(r)) {
            for (_, relay) in relays.iter().filter(|(_, r)| !connected(r)) {
                let relay = relay.clone();
                // Nothing if connecting already.
                tokio::spawn(async move { relay.try_connect().timeout(timeout).await });
            }
            relays.retain(|(_, r)| connected(r));
        }
        let horizon = Timestamp::now() - LOOKED_BACK;
        let fetched = ask_each(relays, &self.route, MIN_GRACE, |relay| {
            let (all, new, pushed) = (all.clone(), new.clone(), self.pushed.clone());
            let budget = budget.clone();
            async move {
                let started = Instant::now();
                let url = relay.url().clone();
                let pushing = lock(&pushed).relays.contains(&url);
                if !pushing {
                    // Kept by the client, asked again as the relay reconnects.
                    relay.subscribe(new).await?;
                    lock(&pushed).relays.insert(url.clone());
                }
                let mut events = BTreeSet::new();
                let mut until = None;
                // Whether gift wraps of a second were stepped past unread.
                let mut skipped = false;
                for _ in 0..MAX_PAGES {
                    let page = match until {
                        Some(until) => all.clone().until(until),
                        None => all.clone(),
                    };
                    let mut answer = relay.stream_events(page).timeout(timeout).await?;
                    let (mut answered, mut fresh, mut oldest) = (0, 0, None::<Timestamp>);
                    while let Some(event) = answer.next().await {
                        let event = event?;
                        answered += 1;
                        let at = event.created_at;
                        oldest = Some(oldest.map_or(at, |oldest| oldest.min(at)));
                        if events.contains(&event) {
                            continue;
                        }
                        if !budget.take(size(&event)) {
                            return Ok((url, events, true));
                        }
                        events.insert(event);
                        fresh += 1;
                    }
                    let Some(oldest) = oldest.filter(|_| answered >= MAX_MAIL) else {
                        return Ok((url, events, skipped));
                    };
                    if oldest <= horizon {
                        return Ok((url, events, skipped));
                    }
                    if started.elapsed() > timeout / 2 {
                        return Ok((url, events, true));
                    }
                    // A page of one second alone, all of it read before:
                    // the second before it next, the rest of this one unread.
                    until = Some(match fresh {
                        0 => {
                            skipped = true;
                            Timestamp::from_secs(oldest.as_secs().saturating_sub(1))
                        }
                        _ => oldest,
                    });
                }
                Ok((url, events, true))
            }
        })
        .await?;
        self.pushed().asked = Some(asked);
        *lock(&self.full) = (fetched.iter())
            .filter(|(_, _, full)| *full)
            .map(|(url, _, _)| url.to_string())
            .collect();
        Ok(fetched
            .into_iter()
            .flat_map(|(_, events, _)| events)
            .collect())
    }

    /// The relays whose mail the last look asking them could not read
    /// through, as far back as relays keep it: past the bytes or pages a
    /// look takes, or the time it gives them. Anyone may gift wrap to the
    /// mailbox, so newer ones, junk perhaps, may hide an older payment
    /// there.
    pub fn full(&self) -> Vec<String> {
        lock(&self.full).clone()
    }

    fn pushed(&self) -> MutexGuard<'_, Pushed> {
        lock(&self.pushed)
    }

    /// The mail `id` (in hex) dealt with for good: taken, or taken before.
    /// Not opened again.
    pub fn done(&self, id: &str) {
        if let Ok(id) = EventId::from_hex(id) {
            lock(&self.done).insert(id);
        }
    }

    /// Disconnect from its relays.
    pub async fn close(self) {
        self.client.shutdown().await;
    }
}

/// The newest [`MAX_MAIL`] of `returned`, of [`MAX_HELD`] bytes at most:
/// anyone may gift wrap to a mailbox a payment that is never taken. One
/// forgotten is returned again only as the relays still hold it, not done
/// with.
fn keep_newest(returned: &mut BTreeSet<Event>) {
    // Newest first, as nostr orders events.
    let mut bytes = 0;
    let kept = returned.iter().take(MAX_MAIL).take_while(|event| {
        bytes += size(event);
        bytes <= MAX_HELD
    });
    let kept = kept.count();
    while returned.len() > kept {
        returned.pop_last();
    }
}

/// The bytes of `event`, as a relay sends it.
fn size(event: &Event) -> usize {
    event.as_json().len()
}

fn connected(relay: &Relay) -> bool {
    relay.status() == RelayStatus::Connected
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `event`, if a payment gift wrapped to `keys` and sealed by its sender.
fn open(keys: &Keys, event: &Event) -> Option<Mail> {
    if event.kind != Kind::GiftWrap || event.content.len() > MAX_WRAP || event.is_expired() {
        return None;
    }
    let gift = UnwrappedGift::from_gift_wrap(keys, event).ok()?;
    if gift.rumor.kind != Kind::Custom(PAYMENT) {
        return None;
    }
    Some(Mail {
        id: event.id.to_hex(),
        content: gift.rumor.content,
        at: gift.rumor.created_at.as_secs(),
    })
}

#[cfg(test)]
mod tests {
    use nostr_sdk::prelude::MockRelay;

    use super::*;

    #[test]
    fn a_flood_pushed_between_looks_is_asked_for_instead_of_kept() {
        let keys = Keys::generate();
        let wrap = |n: usize| {
            EventBuilder::new(Kind::GiftWrap, n.to_string())
                .finalize(&keys)
                .unwrap()
        };
        let mut pushed = Pushed {
            asked: Some(Instant::now()),
            ..Pushed::default()
        };
        for n in 0..MAX_PUSHED {
            pushed.take(wrap(n));
        }
        assert_eq!(pushed.events.len(), MAX_PUSHED);
        assert!(pushed.asked.is_some());
        pushed.take(wrap(MAX_PUSHED));
        assert_eq!(pushed.events.len(), MAX_PUSHED);
        assert!(pushed.asked.is_none(), "the relays asked for all next");
    }

    #[test]
    fn the_payments_returned_again_are_the_newest_only() {
        let keys = Keys::generate();
        let wrap = |n: u64| {
            EventBuilder::new(Kind::GiftWrap, n.to_string())
                .custom_created_at(nostr_sdk::prelude::Timestamp::from(1_000 + n))
                .finalize(&keys)
                .unwrap()
        };
        let mut returned: BTreeSet<Event> = (0..MAX_MAIL as u64 + 3).map(wrap).collect();
        keep_newest(&mut returned);
        assert_eq!(returned.len(), MAX_MAIL);
        let oldest = returned.iter().map(|e| e.created_at.as_secs()).min();
        assert_eq!(oldest, Some(1_003));
    }

    /// Gift wraps of some 400 KB each, more of them than [`MAX_HELD`]
    /// bytes: the oldest first.
    fn large_wraps() -> Vec<Event> {
        let keys = Keys::generate();
        let content = "a".repeat(400 * 1024);
        (0..MAX_HELD / (400 * 1024) + 5)
            .map(|n| {
                EventBuilder::new(Kind::GiftWrap, content.as_str())
                    .custom_created_at(nostr_sdk::prelude::Timestamp::from(1_000 + n as u64))
                    .finalize(&keys)
                    .unwrap()
            })
            .collect()
    }

    /// Fewer than [`MAX_MAIL`] gift wraps, large, are kept so many bytes
    /// at most, whether pushed or returned again: the newest of those
    /// returned.
    #[test]
    fn large_mail_is_held_so_many_bytes_at_most() {
        let wraps = large_wraps();
        let fit = MAX_HELD / size(&wraps[0]);
        assert!(fit < wraps.len() && wraps.len() < MAX_MAIL);
        let mut pushed = Pushed {
            asked: Some(Instant::now()),
            ..Pushed::default()
        };
        for wrap in &wraps {
            pushed.take(wrap.clone());
        }
        assert_eq!(pushed.events.len(), fit);
        assert!(pushed.bytes <= MAX_HELD);
        assert!(pushed.asked.is_none(), "the relays asked for all next");
        assert_eq!(pushed.drain().len(), fit);
        assert_eq!((pushed.events.len(), pushed.bytes), (0, 0));

        let mut returned: BTreeSet<Event> = wraps.iter().cloned().collect();
        keep_newest(&mut returned);
        assert_eq!(returned.len(), fit);
        let oldest = returned.iter().map(|e| e.created_at.as_secs()).min();
        assert_eq!(oldest, Some(1_000 + (wraps.len() - fit) as u64));
    }

    /// A look takes so many bytes from its relays together at most, each
    /// relay's answer read as it comes: the relay answering past them is
    /// said full.
    #[tokio::test]
    async fn a_look_takes_so_many_bytes_from_its_relays_at_most() {
        let relay = MockRelay::run().await.unwrap();
        let relays = [relay.url().await.to_string()];
        let secret = [1; 32];
        let to = keys(&secret).unwrap().public_key().to_bytes();
        for paid in 0..4 {
            let content = format!(r#"{{"paid":{paid}}}"#);
            send(&to, &content, &relays, &Route::Direct).await.unwrap();
        }
        let kept = Mailbox::open(&secret, &relays, &Route::Direct)
            .await
            .unwrap();
        let all = kept.fetch().await.unwrap();
        assert_eq!(all.len(), 4);
        assert!(kept.full().is_empty());
        let one = size(lock(&kept.returned).first().unwrap());
        let connected: Vec<_> = kept.client.relays().await.into_iter().collect();
        let taken = kept.ask_within(connected, one * 5 / 2).await.unwrap();
        assert_eq!(taken.len(), 2);
        assert_eq!(kept.full(), relays);
        kept.close().await;
    }

    #[test]
    fn the_mail_dealt_with_is_remembered_the_newest_first() {
        let id = |n: usize| {
            let mut bytes = [0; 32];
            bytes[24..].copy_from_slice(&(n as u64).to_be_bytes());
            EventId::from_slice(&bytes)
        };
        let mut done = Done::default();
        for n in 0..10 * MAX_DONE {
            done.insert(id(n).unwrap());
        }
        assert!(done.newer.len() + done.older.len() <= MAX_DONE);
        let last = 10 * MAX_DONE - 1;
        assert!(done.contains(&id(last).unwrap()));
        assert!(done.contains(&id(last + 1 - MAX_DONE / 2).unwrap()));
        assert!(!done.contains(&id(0).unwrap()));
    }

    #[tokio::test]
    async fn a_mailbox_kept_is_pushed_the_mail_sent_once_looked_in() {
        let relay = MockRelay::run().await.unwrap();
        let relays = [relay.url().await.to_string()];
        let secret = [1; 32];
        let to = keys(&secret).unwrap().public_key().to_bytes();
        let kept = Mailbox::open(&secret, &relays, &Route::Direct)
            .await
            .unwrap();
        assert!(kept.fetch().await.unwrap().is_empty());
        let asked = kept.pushed().asked;
        assert!(asked.is_some());
        let arrivals = kept.arrivals();
        for paid in 1..=2 {
            let content = format!(r#"{{"paid":{paid}}}"#);
            send(&to, &content, &relays, &Route::Direct).await.unwrap();
            // Told as it is pushed.
            let told = arrivals.notified();
            tokio::time::timeout(Duration::from_secs(5), told)
                .await
                .unwrap();
            assert!(!kept.pushed().events.is_empty());
            // Taken from what was pushed: the relay not asked again.
            let mail = kept.fetch().await.unwrap();
            assert_eq!(mail.len(), 1);
            assert_eq!(mail[0].content, content);
            kept.done(&mail[0].id);
            assert_eq!(kept.pushed().asked, asked);
            assert!(kept.pushed().events.is_empty());
        }
        // Asked for all the mail again once it is time.
        kept.pushed().asked = Some(Instant::now() - ASK_EVERY);
        assert!(kept.fetch().await.unwrap().is_empty());
        assert!(kept.pushed().asked > asked);
        kept.close().await;
    }
}
