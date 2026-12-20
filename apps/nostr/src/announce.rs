//! The announcement protocol, without relays: what a service signs, the
//! filters that ask relays for it, and how what they answer is read. It
//! needs no network, clock or runtime of its own (the time is always
//! given), so a browser reuses it as it is, over a WebSocket of its own.

use std::{collections::HashMap, time::Duration};

use anyhow::{ensure, Context};
use nostr::prelude::{
    Event, EventBuilder, Filter, FinalizeEvent, Keys, Kind, PublicKey, SecretKey, Tag, Timestamp,
};
use serde::{Deserialize, Serialize};

/// The kind of announcements: addressable.
pub const KIND: u16 = 38338;

/// How often a service renews its announcement.
pub const EVERY: Duration = Duration::from_secs(30 * 60);

/// How long an announcement lasts unless renewed.
pub const LIFETIME: Duration = Duration::from_secs(2 * 60 * 60);

/// The largest content read: an announcement is far smaller.
const MAX_CONTENT: usize = 8 * 1024;

/// The most URLs read from one announcement, and the longest.
const MAX_URLS: usize = 4;
const MAX_URL: usize = 256;

/// The most characters of an announced name read: a longer one is cut
/// there, a name to show, not a page.
pub const MAX_NAME: usize = 64;

/// The most announcements asked of each relay.
pub const MAX_EVENTS: usize = 500;

/// How far ahead of the clock an announcement may say it was signed: a
/// service's clock off by a little.
pub const MAX_AHEAD: Duration = Duration::from_secs(15 * 60);

/// The most keys asked for by name ([`named_filter`]), the first named.
pub const MAX_KNOWN: usize = 500;

/// What announces itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Hub,
    Swaps,
    /// An NWC bridge keeping accounts for anyone ([`Announcement::urls`]
    /// answering its info, naming the key that announced it).
    Bridge,
}

impl Role {
    /// Its `d` tag.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Role::Hub => "hub",
            Role::Swaps => "swaps",
            Role::Bridge => "bridge",
        }
    }

    /// Its `t` tag.
    fn topic(self) -> &'static str {
        match self {
            Role::Hub => "licash-hub",
            Role::Swaps => "licash-swaps",
            Role::Bridge => "licash-bridge",
        }
    }
}

/// The content of an announcement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announcement {
    /// Where the service answers: `https://` URLs, or `http://` ones of
    /// onion services.
    pub urls: Vec<String>,
    /// The Bitcoin network of its locks: `bitcoin`, `mutinynet`, `signet` or
    /// `regtest`.
    pub network: String,
    /// A name to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Announcement {
    /// Fails unless it names 1 to 4 URLs, each at most 256 bytes long and
    /// `https://`, or `http://` of an onion service, but on regtest
    /// (`private`): clients skip the others, and those of a host not
    /// public but on regtest (`reachable_by_anyone`).
    pub fn check(&self) -> anyhow::Result<()> {
        check_urls(&self.urls, Some(&self.network))
    }
}

/// Fails unless `urls` may be announced on some network, as a service
/// starting checks them before it knows its own: as
/// [`Announcement::check`], but an `http://` URL in clear is refused only
/// of a public host, on regtest a local one being the service's.
pub fn check_announced(urls: &[String]) -> anyhow::Result<()> {
    check_urls(urls, None)
}

/// [`Announcement::check`] on `network`, if known.
fn check_urls(urls: &[String], network: Option<&str>) -> anyhow::Result<()> {
    ensure!(
        (1..=MAX_URLS).contains(&urls.len()),
        "an announcement names 1 to {MAX_URLS} URLs"
    );
    for url in urls {
        ensure!(
            usable(url),
            "{url}: not an http:// or https:// URL of at most {MAX_URL} bytes"
        );
        ensure!(
            private(url, network),
            "{url}: not https://, nor http:// of an onion service: in clear, \
             anyone on the way reads what wallets send"
        );
    }
    Ok(())
}

/// An announcement found on the relays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The key that announced it: x-only, in hex.
    pub key: String,
    pub announcement: Announcement,
    /// When it was signed, in seconds since the epoch.
    pub at: u64,
}

impl Found {
    /// Whether a service that names `nostr` as its key, in hex, made this
    /// announcement: only then may its URL be used.
    pub fn named_by(&self, nostr: Option<&str>) -> bool {
        nostr.is_some_and(|key| key.eq_ignore_ascii_case(&self.key))
    }
}

/// The x-only public key of `secret`, in hex, as services name it.
pub fn public_key(secret: &[u8; 32]) -> anyhow::Result<String> {
    Ok(keys(secret)?.public_key().to_hex())
}

pub(crate) fn keys(secret: &[u8; 32]) -> anyhow::Result<Keys> {
    let secret = SecretKey::from_slice(secret).context("a Nostr secret key")?;
    Ok(Keys::new(secret))
}

/// The event of `keys` announcing `announcement` as `role`, signed at
/// `at`: its `d` tag names the role, its `t` tag the topic clients ask
/// for, and it expires [`LIFETIME`] later (NIP-40).
pub fn event(
    keys: &Keys,
    role: Role,
    announcement: &Announcement,
    at: Timestamp,
) -> anyhow::Result<Event> {
    let tags = [
        Tag::identifier(role.id()),
        Tag::hashtag(role.topic()),
        Tag::expiration(at + LIFETIME),
    ];
    let content = serde_json::to_string(announcement)?;
    Ok(EventBuilder::new(Kind::Custom(KIND), content)
        .tags(tags)
        .custom_created_at(at)
        .finalize(keys)?)
}

/// The filter that asks a relay for the announcements of `role`: up to
/// [`MAX_EVENTS`] of them, the newest of any key.
pub fn filter(role: Role) -> Filter {
    base(role).limit(MAX_EVENTS)
}

/// The filter that asks a relay, besides [`filter`], for the
/// announcements of the `known` keys (x-only, in hex), up to
/// [`MAX_KNOWN`], apart: a flood of newer announcements of other keys,
/// filling all a relay answers, hides none of theirs. Keys not in hex are
/// passed over; none if no key is left.
pub fn named_filter(role: Role, known: &[String]) -> Option<Filter> {
    let known: Vec<PublicKey> = (known.iter())
        .filter_map(|k| PublicKey::from_hex(k).ok())
        .take(MAX_KNOWN)
        .collect();
    (!known.is_empty()).then(|| {
        let limit = known.len();
        base(role).authors(known).limit(limit)
    })
}

/// What [`filter`] and [`named_filter`] have in common.
fn base(role: Role) -> Filter {
    Filter::new()
        .kind(Kind::Custom(KIND))
        .identifier(role.id())
        .hashtag(role.topic())
}

/// Of the `found`, the newest of each key, newest first (by key for those
/// of one time).
pub fn newest(found: impl IntoIterator<Item = Found>) -> Vec<Found> {
    let mut newest: HashMap<String, Found> = HashMap::new();
    for found in found {
        if newest.get(&found.key).is_none_or(|old| old.at < found.at) {
            newest.insert(found.key.clone(), found);
        }
    }
    let mut found: Vec<Found> = newest.into_values().collect();
    found.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    found
}

/// `event`, if a valid announcement of `role` for `network`, unexpired at
/// `now`, signed no later than [`MAX_AHEAD`] from then: one dated later
/// would outlast and stand in for those its key makes in time. Its URLs
/// are those usable, private and reachable by anyone, its name stripped of
/// control and text direction characters and cut to [`MAX_NAME`]
/// characters; none left, it is not read.
pub fn read(event: &Event, role: Role, network: &str, now: Timestamp) -> Option<Found> {
    let valid = event.kind == Kind::Custom(KIND)
        && event.tags.identifier().as_deref() == Some(role.id())
        && !event.is_expired_at(now)
        && event.created_at.as_secs() <= now.as_secs().saturating_add(MAX_AHEAD.as_secs())
        && event.content.len() <= MAX_CONTENT
        && event.verify().is_ok();
    if !valid {
        return None;
    }
    let mut announcement: Announcement = serde_json::from_str(&event.content).ok()?;
    if announcement.network != network {
        return None;
    }
    announcement.urls.retain(|url| {
        usable(url) && private(url, Some(network)) && reachable_by_anyone(url, network)
    });
    announcement.urls.truncate(MAX_URLS);
    if announcement.urls.is_empty() {
        return None;
    }
    if let Some(name) = &mut announcement.name {
        *name = name
            .chars()
            .filter(|c| !hidden(*c))
            .take(MAX_NAME)
            .collect();
    }
    Some(Found {
        key: event.pubkey.to_hex(),
        announcement,
        at: event.created_at.as_secs(),
    })
}

/// Whether `c` shows nothing or reorders what is around it: a control
/// character, or one of the Unicode marks and overrides of text direction.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Whether `url` is an `http[s]://` URL of reasonable length.
fn usable(url: &str) -> bool {
    url.len() <= MAX_URL
        && (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(char::is_whitespace)
}

/// Whether the announced `url`, of `network`, keeps what passes between a
/// client and its service between them, and is theirs: `https://`, or
/// `http://` of an onion service, whose address is its key. But on
/// regtest, whose services run on the machine itself. In clear, anyone on
/// the way would read the notes and payments a client sends, and could
/// answer for the service.
/// Of an unknown network, one in clear is refused only of a public host.
fn private(url: &str, network: Option<&str>) -> bool {
    let Ok(parsed) = nostr::types::url::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or_default();
    let onion = host
        .trim_end_matches('.')
        .to_ascii_lowercase()
        .ends_with(".onion");
    let secure = parsed.scheme() == "https" || (parsed.scheme() == "http" && onion);
    secure
        || match network {
            Some(network) => network == "regtest",
            None => !licash_api::host::public_host(host),
        }
}

/// Whether the announced `url`, of `network`, is of a host that may be
/// public ([`licash_api::host::public_host`]), but on regtest, where
/// services run on the machine itself: anyone announces, and no
/// announcement may lead a wallet or an observatory to this machine or
/// its network.
fn reachable_by_anyone(url: &str, network: &str) -> bool {
    let Ok(parsed) = nostr::types::url::Url::parse(url) else {
        return false;
    };
    network == "regtest" || licash_api::host::public_host(parsed.host_str().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `announcement` of the key made of `secret`, as `Role::Hub`, read
    /// on `network` at `at`.
    fn read_at(
        secret: u8,
        announcement: &Announcement,
        network: &str,
        at: Timestamp,
    ) -> Option<Found> {
        let keys = keys(&[secret; 32]).unwrap();
        let event = event(&keys, Role::Hub, announcement, at).unwrap();
        read(&event, Role::Hub, network, Timestamp::now())
    }

    #[test]
    fn an_announcement_signed_well_ahead_of_the_clock_is_not_read() {
        let announcement = Announcement {
            urls: vec!["https://hub.example".into()],
            network: "regtest".into(),
            name: None,
        };
        let at = |ahead: u64| {
            let at = Timestamp::now() + Duration::from_secs(ahead);
            read_at(3, &announcement, "regtest", at)
        };
        assert!(at(0).is_some());
        assert!(at(60).is_some(), "a clock a little off");
        // A name of more than MAX_NAME characters is cut there.
        let named = |name: String| {
            let announcement = Announcement {
                name: Some(name),
                ..announcement.clone()
            };
            read_at(3, &announcement, "regtest", Timestamp::now())
                .unwrap()
                .announcement
                .name
        };
        assert_eq!(named("é".repeat(MAX_NAME)), Some("é".repeat(MAX_NAME)));
        assert_eq!(named("é".repeat(4_000)), Some("é".repeat(MAX_NAME)));
        // Control characters and those of text direction are dropped first.
        assert_eq!(
            named("Official\u{202E}bu\u{200B}H\u{0007}ub".into()),
            Some("Officialbu\u{200B}Hub".into())
        );
        for c in [
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}',
            '\u{0000}', '\u{009B}', '\n',
        ] {
            assert_eq!(named(format!("a{c}b")), Some("ab".into()), "{c:?}");
        }
        assert_eq!(
            named(format!("a\u{202E}\u{0007}{}", "x".repeat(200))),
            Some(format!("a{}", "x".repeat(MAX_NAME - 1)))
        );
        assert!(at(MAX_AHEAD.as_secs() + 60).is_none());
        assert!(at(365 * 24 * 3600).is_none());
    }

    /// What is read depends on the time given, not on the clock: an
    /// announcement is expired [`LIFETIME`] after it was signed.
    #[test]
    fn an_announcement_is_read_at_the_time_given() {
        let announcement = Announcement {
            urls: vec!["https://hub.example".into()],
            network: "signet".into(),
            name: None,
        };
        let keys = keys(&[3; 32]).unwrap();
        let at = Timestamp::from_secs(1_800_000_000);
        let event = event(&keys, Role::Hub, &announcement, at).unwrap();
        let read_at = |now: Timestamp| read(&event, Role::Hub, "signet", now);
        assert!(read_at(at).is_some());
        assert!(read_at(at + LIFETIME).is_some());
        assert!(read_at(at + LIFETIME + Duration::from_secs(1)).is_none());
        assert!(read_at(at - MAX_AHEAD).is_some());
        assert!(read_at(at - MAX_AHEAD - Duration::from_secs(1)).is_none());
        // Another role or network is not read.
        assert!(read(&event, Role::Swaps, "signet", at).is_none());
        assert!(read(&event, Role::Hub, "bitcoin", at).is_none());
    }

    /// The filters ask for the role's announcements, and apart for those
    /// of the keys known.
    #[test]
    fn the_filters_ask_for_a_role_and_for_the_keys_known() {
        let key = keys(&[7; 32]).unwrap().public_key();
        let all = filter(Role::Swaps);
        assert_eq!(all.limit, Some(MAX_EVENTS));
        assert!(all.authors.is_none());
        assert!(named_filter(Role::Swaps, &[]).is_none());
        assert!(named_filter(Role::Swaps, &["not hex".into()]).is_none());
        let known = [key.to_hex(), "not hex".into()];
        let named = named_filter(Role::Swaps, &known).unwrap();
        assert_eq!(named.limit, Some(1));
        assert_eq!(named.authors.as_ref().map(|a| a.len()), Some(1));
        assert_eq!(named.kinds, all.kinds);
        assert_eq!(named.generic_tags, all.generic_tags);
        let many: Vec<String> = (0..MAX_KNOWN + 5).map(|_| key.to_hex()).collect();
        let named = named_filter(Role::Swaps, &many).unwrap();
        assert!(named.limit.is_some_and(|l| l <= MAX_KNOWN));
    }

    /// Of the announcements read, the newest of each key stays, newest
    /// first.
    #[test]
    fn the_newest_announcement_of_each_key_is_kept_newest_first() {
        let found = |key: &str, at: u64| Found {
            key: key.into(),
            announcement: Announcement {
                urls: vec!["https://hub.example".into()],
                network: "signet".into(),
                name: None,
            },
            at,
        };
        let kept = newest([found("b", 5), found("a", 5), found("a", 3), found("c", 9)]);
        let order: Vec<_> = kept.iter().map(|f| (f.key.as_str(), f.at)).collect();
        assert_eq!(order, [("c", 9), ("a", 5), ("b", 5)]);
    }

    /// An announcement's URLs of this machine or its network are left out,
    /// and one naming no other is not read, but on regtest, where services
    /// run on the machine itself.
    #[test]
    fn announced_urls_of_local_hosts_are_left_out_but_on_regtest() {
        let local = [
            "http://127.0.0.1:8338",
            "http://0x7f.1/",
            "https://[::1]/",
            "http://169.254.169.254/latest",
            "http://localhost:3000",
            "http://hub.internal",
            "http://192.168.1.10",
        ];
        let urls = |extra: &[&str]| -> Vec<String> {
            local[..3]
                .iter()
                .chain(extra)
                .map(|u| u.to_string())
                .collect()
        };
        let read_on = |urls: Vec<String>, network: &str| {
            let announcement = Announcement {
                urls,
                network: network.into(),
                name: None,
            };
            read_at(4, &announcement, network, Timestamp::now()).map(|f| f.announcement.urls)
        };
        let public = "https://hub.example";
        assert_eq!(
            read_on(urls(&[public]), "signet"),
            Some(vec![public.to_owned()])
        );
        assert_eq!(read_on(urls(&[]), "signet"), None);
        assert_eq!(read_on(urls(&[]), "regtest"), Some(urls(&[])));
        for url in local {
            assert!(!reachable_by_anyone(url, "bitcoin"), "{url}");
            assert!(reachable_by_anyone(url, "regtest"), "{url}");
        }
    }

    /// An announcement's URLs in clear are left out, and refused to be
    /// announced, but those of onion services and on regtest.
    #[test]
    fn announced_urls_in_clear_are_left_out_but_of_onion_services_or_on_regtest() {
        let onion = "http://gnostr2jnapk72mnagq3cuykfon73temzp77hcbncn4silgt77boruid.onion:8338";
        let urls = [
            "https://hub.example",
            "http://hub.example",
            onion,
            "http://a.onion:pass@hub.example/",
            "ftp://hub.example",
        ];
        let announcement = |network: &str, urls: &[&str]| Announcement {
            urls: urls.iter().map(|u| u.to_string()).collect(),
            network: network.into(),
            name: None,
        };
        let read_on = |network: &str| {
            read_at(
                5,
                &announcement(network, &urls[..4]),
                network,
                Timestamp::now(),
            )
            .map(|f| f.announcement.urls)
        };
        for network in ["bitcoin", "signet"] {
            assert_eq!(read_on(network), Some(vec![urls[0].into(), onion.into()]));
            assert!(announcement(network, &[urls[0], onion]).check().is_ok());
            for url in &urls[1..] {
                if *url != onion {
                    let refused = announcement(network, &[url]).check().unwrap_err();
                    assert!(format!("{refused}").starts_with(url), "{refused}");
                }
            }
        }
        assert_eq!(read_on("regtest").map(|u| u.len()), Some(4));
        assert!(announcement("regtest", &urls[..4]).check().is_ok());
        assert!(announcement("regtest", &["http://127.0.0.1:8338"])
            .check()
            .is_ok());
        // Its network not known yet: in clear, of a local host only.
        let starting = |url: &str| check_announced(&[url.to_owned()]).is_ok();
        assert!(starting(urls[0]) && starting(onion));
        assert!(starting("http://127.0.0.1:8338") && starting("http://hub:8338"));
        assert!(!starting(urls[1]) && !starting(urls[3]));
    }
}
