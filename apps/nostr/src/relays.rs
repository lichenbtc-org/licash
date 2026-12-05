//! Relays reached from a native application: directly, through a SOCKS5
//! proxy or a Tor client of its own, with the announcement protocol of
//! [`crate::announce`] on them.

use std::{future::Future, net::SocketAddr, time::Duration};

use anyhow::{ensure, Context};
use nostr_sdk::prelude::{
    Client, ClientBuilder, Event, Keys, Kind, Proxy, Relay, RelayLimits, RelayUrl,
    SignerAuthenticator, Timestamp,
};

use crate::announce::{self, keys, read, Announcement, Found, Role};
#[cfg(feature = "tor")]
use crate::tor;
use crate::{mailbox, onion, socket, EVERY};

/// How long to wait for relays to connect, take an event or answer.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The same through Tor, whose circuits take longer, as may its first
/// connection.
const TOR_TIMEOUT: Duration = Duration::from_secs(60);

/// How soon to try again after no relay took an announcement.
const RETRY: Duration = Duration::from_secs(60);

/// Of `found`, those to ask through `route`, at their URLs it reaches:
/// directly, no onion service, so that one reached only through Tor is
/// never asked, nor waited on, and its other URLs are; none of those
/// reached only so.
pub fn reachable(found: Vec<Found>, route: &Route) -> Vec<Found> {
    if !matches!(route, Route::Direct) {
        return found;
    }
    (found.into_iter())
        .filter_map(|mut service| {
            service.announcement.urls.retain(|url| !onion(url));
            (!service.announcement.urls.is_empty()).then_some(service)
        })
        .collect()
}

/// How a client reaches the relays.
#[derive(Clone, Default)]
pub enum Route {
    #[default]
    Direct,
    /// Through a SOCKS5 proxy, such as Tor's.
    Socks(SocketAddr),
    /// Through a Tor client of the application's own.
    #[cfg(feature = "tor")]
    Tor(licash_tor::Tor),
}

impl Route {
    /// A client to build reaching relays this way.
    pub fn builder(&self) -> ClientBuilder {
        match self {
            Self::Direct => Client::builder().websocket_transport(socket::Direct),
            Self::Socks(proxy) => Client::builder().proxy(Proxy::all(*proxy)),
            #[cfg(feature = "tor")]
            Self::Tor(tor) => Client::builder().websocket_transport(tor::OverTor(tor.clone())),
        }
    }

    /// Through the `socks5[h]://host:port` proxy `url`.
    pub fn socks(url: &str) -> anyhow::Result<Self> {
        let at = url
            .strip_prefix("socks5h://")
            .or_else(|| url.strip_prefix("socks5://"))
            .context("Nostr relays are reached through a socks5h:// proxy only")?;
        let address = std::net::ToSocketAddrs::to_socket_addrs(at.trim_end_matches('/'))
            .with_context(|| format!("the proxy {at}"))?
            .next()
            .with_context(|| format!("the proxy {at}: no address"))?;
        Ok(Self::Socks(address))
    }

    /// How long to wait for relays to connect, take an event or answer.
    pub(crate) fn timeout(&self) -> Duration {
        match self {
            Self::Direct => TIMEOUT,
            _ => TOR_TIMEOUT,
        }
    }
}

/// A client of `relays`, through `route`, authenticating as `auth` to
/// relays that ask (NIP-42), not connected yet: those that are onion
/// services left out if reached directly.
pub(crate) async fn client(
    relays: &[String],
    route: &Route,
    auth: Option<Keys>,
) -> anyhow::Result<Client> {
    ensure!(!relays.is_empty(), "no Nostr relay");
    // Directly, an onion service's relay is never reached: not tried.
    let direct = matches!(route, Route::Direct);
    let relays: Vec<_> = (relays.iter())
        .filter(|relay| !direct || !onion(relay))
        .collect();
    ensure!(!relays.is_empty(), "no Nostr relay reachable without Tor");
    // A gift wrap is a mailbox's payment, far smaller: one larger is
    // dropped as it arrives, never held.
    let mut limits = RelayLimits::default();
    let wraps = u32::try_from(mailbox::MAX_WRAP).expect("a gift wrap's size fits");
    limits.events = limits
        .events
        .set_max_size_per_kind(Kind::GiftWrap, Some(wraps));
    let mut builder = route.builder().relay_limits(limits);
    if let Some(keys) = auth {
        builder = builder.authenticator(SignerAuthenticator::new(keys));
    }
    let client = builder.build();
    for relay in relays {
        client
            .add_relay(relay.as_str())
            .await
            .with_context(|| format!("Nostr relay {relay}"))?;
    }
    Ok(client)
}

/// Announces a service on Nostr relays.
pub struct Announcer {
    client: Client,
    keys: Keys,
    role: Role,
}

impl Announcer {
    /// An announcer of `role` on `relays`, reached through `route`,
    /// signing with `secret`. It keeps connecting to the relays down.
    pub async fn new(
        secret: &[u8; 32],
        role: Role,
        relays: &[String],
        route: &Route,
    ) -> anyhow::Result<Self> {
        let keys = keys(secret)?;
        let client = client(relays, route, None).await?;
        client.connect().and_wait(route.timeout()).await;
        Ok(Self { client, keys, role })
    }

    /// Its public key, x-only in hex.
    pub fn key(&self) -> String {
        self.keys.public_key().to_hex()
    }

    /// Sign `announcement` and send it to the relays: how many took it, at
    /// least one.
    pub async fn announce(&self, announcement: &Announcement) -> anyhow::Result<usize> {
        announcement.check()?;
        let event = self.event(announcement, Timestamp::now())?;
        let sent = self.client.send_event(&event).await?;
        if sent.success.is_empty() {
            let failed: Vec<String> = sent
                .failed
                .iter()
                .map(|(relay, e)| format!("{relay}: {e}"))
                .collect();
            anyhow::bail!("no relay took the announcement: {}", failed.join("; "));
        }
        Ok(sent.success.len())
    }

    /// The event announcing `announcement`, signed at `at`
    /// ([`announce::event`]).
    pub fn event(&self, announcement: &Announcement, at: Timestamp) -> anyhow::Result<Event> {
        announce::event(&self.keys, self.role, announcement, at)
    }

    /// Announce `announcement` now and every [`EVERY`], for good.
    pub async fn run(self, announcement: Announcement) {
        let mut announced = false;
        loop {
            let wait = match self.announce(&announcement).await {
                Ok(relays) => {
                    if !announced {
                        tracing::info!(relays, key = %self.key(), "announced on Nostr");
                    }
                    announced = true;
                    EVERY
                }
                Err(e) => {
                    tracing::warn!("announcing on Nostr: {e:#}");
                    announced = false;
                    RETRY
                }
            };
            tokio::time::sleep(wait).await;
        }
    }
}

/// The announcements of `role` for `network` on `relays`, asked through
/// `route`: the newest of each key, newest first, unexpired and
/// well formed. Relays that do not answer in time are skipped; fails only
/// if none answered.
pub async fn discover(
    relays: &[String],
    route: &Route,
    role: Role,
    network: &str,
) -> anyhow::Result<Vec<Found>> {
    discover_known(relays, route, role, network, &[]).await
}

/// [`discover`], the announcements of the `known` keys (x-only, in hex),
/// up to [`announce::MAX_KNOWN`], asked for apart as well: a flood of newer
/// announcements of other keys, filling all a relay answers, hides none of
/// theirs. Keys not in hex are passed over.
pub async fn discover_known(
    relays: &[String],
    route: &Route,
    role: Role,
    network: &str,
    known: &[String],
) -> anyhow::Result<Vec<Found>> {
    let started = std::time::Instant::now();
    let client = client(relays, route, None).await?;
    let filter = announce::filter(role);
    let named = announce::named_filter(role, known);
    let timeout = route.timeout();
    let fetched = ask_each(client.relays().await, route, MIN_GRACE, |relay| {
        let (filter, named) = (filter.clone(), named.clone());
        async move {
            let mut events: Vec<Event> = relay
                .fetch_events(filter)
                .timeout(timeout)
                .await?
                .into_iter()
                .collect();
            if let Some(named) = named {
                events.extend(relay.fetch_events(named).timeout(timeout).await?);
            }
            Ok(events)
        }
    })
    .await;
    client.shutdown().await;
    let now = Timestamp::now();
    let found = announce::newest(
        (fetched?.into_iter().flatten()).filter_map(|event| read(&event, role, network, now)),
    );
    tracing::info!(role = role.id(), found = found.len(), took = ?started.elapsed(), "announcements looked for");
    Ok(found)
}

/// How long the other relays have to answer once one did, at most: those
/// slower are left out, rather than hold up whoever waits (a payment being
/// sent, providers being looked for, or the wallet, as it looks in its
/// mailbox). One that never answers would take the route's whole timeout,
/// and over Tor some often do not (an onion service gone, a relay blocking
/// Tor).
pub(crate) const GRACE: Duration = Duration::from_secs(4);

/// How long the other relays have to answer once one did, at least, when
/// asked for events: as long again as the first took otherwise, as relays
/// reached the same way answer in comparable times, one connected already
/// within a second. Asked again soon, those left out are not missed for
/// long; an event sent is given every relay [`GRACE`] can reach.
pub(crate) const MIN_GRACE: Duration = Duration::from_secs(1);

/// Each of `relays` asked through `ask` as soon as it connects, not
/// once the others did or gave up: the answers of those that answered in
/// time, the first within the route's timeout to connect and as long again
/// to answer, the others within as long again as the first took, `least`
/// to [`GRACE`]. Fails if none answered, saying why each did not. Those
/// still connecting carry on, for a client kept to ask again
/// ([`mailbox::Mailbox`]).
pub(crate) async fn ask_each<T, F, A>(
    relays: impl IntoIterator<Item = (RelayUrl, Relay)>,
    route: &Route,
    least: Duration,
    ask: F,
) -> anyhow::Result<Vec<T>>
where
    F: Fn(Relay) -> A,
    A: Future<Output = anyhow::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let timeout = route.timeout();
    let started = tokio::time::Instant::now();
    let mut trying = tokio::task::JoinSet::new();
    for (url, relay) in relays {
        let asked = ask(relay.clone());
        trying.spawn(async move {
            let answer = async {
                relay.try_connect().timeout(timeout).await?;
                let connected = started.elapsed();
                match tokio::time::timeout(timeout, asked).await {
                    Ok(answer) => answer.map(|answer| (answer, connected)),
                    Err(_) => anyhow::bail!("no answer in {} s", timeout.as_secs()),
                }
            };
            (url, answer.await)
        });
    }
    let mut until = None;
    let (mut answers, mut failed) = (Vec::new(), Vec::new());
    loop {
        let tried = match until {
            None => trying.join_next().await,
            Some(until) => match tokio::time::timeout_at(until, trying.join_next()).await {
                Ok(tried) => tried,
                Err(_) => break,
            },
        };
        match tried {
            None => break,
            Some(Ok((url, Ok((answer, connected))))) => {
                tracing::debug!(%url, ?connected, took = ?started.elapsed(), "a relay answered");
                until.get_or_insert_with(|| {
                    let now = tokio::time::Instant::now();
                    now + (now - started).clamp(least, GRACE)
                });
                answers.push(answer);
            }
            Some(Ok((url, Err(e)))) => {
                tracing::debug!(%url, took = ?started.elapsed(), "a relay failed: {e:#}");
                failed.push(format!("{url}: {e:#}"));
            }
            Some(Err(e)) => failed.push(format!("a relay: {e}")),
        }
    }
    // Left to finish: a connection cut short would stay connecting for
    // good, never tried again.
    tracing::debug!(
        answered = answers.len(),
        left_out = trying.len(),
        took = ?started.elapsed(),
        failed = ?failed,
        "relays asked"
    );
    trying.detach_all();
    if answers.is_empty() {
        if failed.is_empty() {
            failed.push(format!("none in {} s", timeout.as_secs()));
        }
        anyhow::bail!("no Nostr relay answered: {}", failed.join("; "));
    }
    Ok(answers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_reached_only_through_tor_are_not_asked_directly() {
        let found = |urls: &[&str]| Found {
            key: "a".repeat(64),
            announcement: Announcement {
                urls: urls.iter().map(|u| u.to_string()).collect(),
                network: "regtest".into(),
                name: None,
            },
            at: 0,
        };
        let both = found(&["http://a.onion", "https://a.example"]);
        let only = found(&["http://b.onion"]);
        let all = vec![both.clone(), only.clone()];
        // Directly: the onion service left out, its clear URL asked.
        let direct = reachable(all.clone(), &Route::Direct);
        assert_eq!(direct, vec![found(&["https://a.example"])]);
        // Through a proxy, such as Tor's: each as announced.
        let socks = Route::Socks("127.0.0.1:9050".parse().unwrap());
        assert_eq!(reachable(all.clone(), &socks), all);
    }
}
