//! Hubs and swap providers found announced on Nostr: which announcements are
//! read, and which of their URLs may be used. Anyone may announce any URL: one
//! is used only once the service there names the key that announced it.

use std::future::Future;

use futures_util::{stream, StreamExt};
use licash_nostr::announce::{self, Found, Role};
use nostr::prelude::{Event, Timestamp};

/// The most services asked about their URLs at once.
const ASKED_AT_ONCE: usize = 16;

/// The most announced services asked about, the newest first.
pub const MOST_ASKED: usize = 64;

/// The announcements of `role` for `network` among `events`, the newest of
/// each key, newest first, at most [`MOST_ASKED`].
pub fn announced(events: &[Event], role: Role, network: &str, now: Timestamp) -> Vec<Found> {
    let mut found = announce::newest(
        events
            .iter()
            .filter_map(|event| announce::read(event, role, network, now)),
    );
    found.truncate(MOST_ASKED);
    found
}

/// Each service of `found` at the first URL it announced (those of the clearnet
/// first on a page that is not an onion service's, and no onion service this
/// page found unreachable: [`crate::onion`]) whose answer to
/// `ask` names the key that announced it (as `nostr` reads it), with that
/// answer. Services whose URLs all fail, or answer as another key, are left
/// out. In the order found.
pub async fn answering<Q, Fut>(
    found: Vec<Found>,
    ask: impl Fn(String) -> Fut,
    nostr: fn(&Q) -> Option<&str>,
) -> Vec<(Found, String, Q)>
where
    Fut: Future<Output = Option<Q>>,
{
    let ask = &ask;
    let asked = found
        .into_iter()
        .enumerate()
        .map(|(i, service)| async move {
            let urls =
                crate::onion::askable(&service.announcement.urls, crate::onion::on_onion_page());
            for url in urls {
                if let Some(answer) = ask(url.clone()).await {
                    if service.named_by(nostr(&answer)) {
                        return Some((i, service, url, answer));
                    }
                }
            }
            None
        });
    let mut answering: Vec<_> = stream::iter(asked)
        .buffer_unordered(ASKED_AT_ONCE)
        .filter_map(|answer| async move { answer })
        .collect()
        .await;
    answering.sort_by_key(|(i, ..)| *i);
    answering
        .into_iter()
        .map(|(_, service, url, answer)| (service, url, answer))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use licash_nostr::announce::Announcement;
    use nostr::prelude::Keys;

    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn found(key: &str, urls: &[&str], at: u64) -> Found {
        Found {
            key: key.into(),
            announcement: Announcement {
                urls: urls.iter().map(|u| (*u).to_owned()).collect(),
                network: "regtest".into(),
                name: None,
            },
            at,
        }
    }

    /// What a service says of itself: the key it names.
    struct Says(Option<&'static str>);

    fn named(says: &Says) -> Option<&str> {
        says.0
    }

    #[tokio::test]
    async fn a_url_is_used_only_if_its_service_names_the_key_that_announced_it() {
        let services = vec![
            found("aa", &["http://127.0.0.1:1", "http://127.0.0.1:2"], 3),
            found("bb", &["http://127.0.0.1:3"], 2),
            found("cc", &["http://127.0.0.1:4"], 1),
            found("dd", &["http://127.0.0.1:5"], 0),
        ];
        let asked = RefCell::new(Vec::new());
        let ask = |url: String| {
            asked.borrow_mut().push(url.clone());
            async move {
                match url.rsplit(':').next().unwrap() {
                    // Down.
                    "1" => None,
                    // Another service's URL announced by `bb`.
                    "3" => Some(Says(Some("aa"))),
                    // A service naming no key.
                    "4" => Some(Says(None)),
                    _ => Some(Says(Some(if url.ends_with('2') { "aa" } else { "dd" }))),
                }
            }
        };
        let answered = answering(services, ask, named).await;
        let urls: Vec<_> = answered
            .iter()
            .map(|(s, u, _)| (s.key.as_str(), u.as_str()))
            .collect();
        assert_eq!(
            urls,
            [("aa", "http://127.0.0.1:2"), ("dd", "http://127.0.0.1:5")]
        );
        // The first URL that answers as the service is the one used.
        assert!(asked.borrow().contains(&"http://127.0.0.1:1".to_owned()));
    }

    #[tokio::test]
    async fn a_url_after_the_one_that_answered_is_not_asked() {
        let services = vec![found(
            "aa",
            &["http://127.0.0.1:1", "http://127.0.0.1:2"],
            1,
        )];
        let asked = RefCell::new(0);
        let ask = |_: String| {
            *asked.borrow_mut() += 1;
            async { Some(Says(Some("aa"))) }
        };
        assert_eq!(answering(services, ask, named).await.len(), 1);
        assert_eq!(*asked.borrow(), 1);
    }

    fn announcement(keys: &Keys, role: Role, network: &str, url: &str, at: u64) -> Event {
        let announcement = Announcement {
            urls: vec![url.into()],
            network: network.into(),
            name: Some("name".into()),
        };
        announce::event(keys, role, &announcement, Timestamp::from_secs(at)).unwrap()
    }

    #[test]
    fn announcements_read_are_those_of_the_role_and_network_the_newest_of_each_key() {
        let (one, two) = (Keys::generate(), Keys::generate());
        let url = "http://127.0.0.1:38338";
        let events = [
            announcement(&one, Role::Hub, "regtest", url, NOW - 100),
            announcement(&one, Role::Hub, "regtest", "http://127.0.0.1:2", NOW - 10),
            announcement(&two, Role::Hub, "regtest", url, NOW - 50),
            announcement(&two, Role::Swaps, "regtest", url, NOW - 5),
            announcement(&one, Role::Hub, "signet", url, NOW - 1),
        ];
        let now = Timestamp::from_secs(NOW);
        let hubs = announced(&events, Role::Hub, "regtest", now);
        let seen: Vec<_> = hubs.iter().map(|f| (f.key.clone(), f.at)).collect();
        assert_eq!(
            seen,
            [
                (one.public_key().to_hex(), NOW - 10),
                (two.public_key().to_hex(), NOW - 50)
            ]
        );
        let swaps = announced(&events, Role::Swaps, "regtest", now);
        assert_eq!(swaps.len(), 1);
        assert_eq!(swaps[0].key, two.public_key().to_hex());
        assert!(announced(&events, Role::Bridge, "regtest", now).is_empty());
    }

    #[test]
    fn announcements_of_a_forged_key_or_signed_too_late_are_not_read() {
        let keys = Keys::generate();
        let url = "http://127.0.0.1:38338";
        let mut forged = announcement(&keys, Role::Hub, "regtest", url, NOW - 10);
        forged.content = forged.content.replace("38338", "38339");
        let ahead = announcement(&keys, Role::Hub, "regtest", url, NOW + 30 * 24 * 3600);
        let now = Timestamp::from_secs(NOW);
        assert!(announced(&[forged, ahead], Role::Hub, "regtest", now).is_empty());
    }

    #[tokio::test]
    async fn the_clearnet_is_asked_before_an_onion_service_and_an_onion_service_that_failed_is_not_asked(
    ) {
        crate::onion::forget();
        let onion = "http://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion";
        let services = vec![
            // Announced onion first, answering at its clearnet address all the same.
            found("aa", &[onion, "http://127.0.0.1:2"], 2),
            // Of an onion service alone.
            found(
                "bb",
                &["http://zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz.onion"],
                1,
            ),
        ];
        let asked = RefCell::new(Vec::new());
        let ask = |url: String| {
            asked.borrow_mut().push(url.clone());
            async move { url.starts_with("http://127").then_some(Says(Some("aa"))) }
        };
        let answered = answering(services.clone(), ask, named).await;
        assert_eq!(answered.len(), 1);
        assert_eq!(answered[0].1, "http://127.0.0.1:2");
        // The onion service of `aa` was never asked: the clearnet answered first.
        assert_eq!(asked.borrow()[0], "http://127.0.0.1:2");
        assert!(!asked.borrow().contains(&onion.to_owned()));
        // `bb`'s onion service failed in the browser: not asked again.
        crate::onion::failed(services[1].announcement.urls[0].as_str());
        asked.borrow_mut().clear();
        answering(services, ask, named).await;
        assert!(asked.borrow().iter().all(|url| !url.ends_with(".onion")));
        crate::onion::forget();
    }
}
