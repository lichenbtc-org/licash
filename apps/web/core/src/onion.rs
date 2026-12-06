//! The onion services this page cannot reach, learned from the first failure.
//!
//! A hub or a provider announced on Nostr may be reached by an onion service
//! alone, and a hub names one beside its address. Tor Browser reaches an
//! `http://….onion` from an `https://` page (it takes an onion service as a
//! secure context: no mixed content), where another browser blocks it, or
//! cannot resolve the name: both ways a `fetch` fails with a `TypeError`. The
//! first such failure of an onion service marks it unreachable until the page
//! is loaded again: nothing asks it more, and a service that has other
//! addresses is asked at those first, on a page that is not an onion
//! service's.

use std::{cell::RefCell, collections::HashSet};

thread_local! {
    static UNREACHABLE: RefCell<HashSet<String>> = RefCell::default();
}

/// The host of `url`, if it is an onion service's.
fn onion_host(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    host.ends_with(".onion").then_some(host)
}

/// Whether `url` is an onion service's.
pub fn is_onion(url: &str) -> bool {
    onion_host(url).is_some()
}

/// Whether `url` is the onion service of a request that failed on this page.
pub fn is_unreachable(url: &str) -> bool {
    onion_host(url).is_some_and(|host| UNREACHABLE.with_borrow(|down| down.contains(&host)))
}

/// Note that a request to `url` failed as a browser's does when it cannot
/// reach it: an onion service is not asked again by this page.
pub fn failed(url: &str) {
    if let Some(host) = onion_host(url) {
        UNREACHABLE.with_borrow_mut(|down| down.insert(host));
    }
}

/// What a request to an onion service already found unreachable answers.
pub fn refusal(url: &str) -> String {
    format!("{url}: an onion service this page could not reach, not asked again until it is loaded again")
}

/// `urls` as a service is asked at them: on a page that is not an onion
/// service's, those that are not onion services first (the order kept
/// otherwise), and no onion service known unreachable.
pub fn askable(urls: &[String], on_onion_page: bool) -> Vec<String> {
    let mut usable: Vec<String> = urls
        .iter()
        .filter(|url| !is_unreachable(url))
        .cloned()
        .collect();
    if !on_onion_page {
        usable.sort_by_key(|url| is_onion(url));
    }
    usable
}

/// Whether the page is an onion service's (the worker's own address says).
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn on_onion_page() -> bool {
    use wasm_bindgen::JsCast;
    let scope: web_sys::WorkerGlobalScope = js_sys::global().unchecked_into();
    scope
        .location()
        .hostname()
        .to_ascii_lowercase()
        .ends_with(".onion")
}

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub fn on_onion_page() -> bool {
    false
}

#[cfg(test)]
pub fn forget() {
    UNREACHABLE.with_borrow_mut(HashSet::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONION: &str = "http://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion";

    #[test]
    fn only_an_onion_service_that_failed_is_unreachable_and_by_its_host() {
        forget();
        assert!(is_onion(ONION) && is_onion(&format!("{ONION}/v1/info")));
        assert!(!is_onion("https://hub.example.com/x.onion"));
        assert!(!is_unreachable(ONION));
        // Another path or case of the same host is the same service; a clearnet URL is never marked.
        failed(&format!("{ONION}/v1/info"));
        failed("https://hub.example.com");
        assert!(is_unreachable(
            &ONION.to_uppercase().replace("HTTP", "http")
        ));
        assert!(is_unreachable(&format!("{ONION}/v1/swaps/info")));
        assert!(!is_unreachable("https://hub.example.com"));
        assert!(!is_unreachable(
            "http://zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz.onion"
        ));
        forget();
        assert!(!is_unreachable(ONION));
    }

    #[test]
    fn a_page_that_is_not_an_onion_services_asks_the_clearnet_first_and_never_a_service_found_unreachable(
    ) {
        forget();
        let urls = vec![ONION.to_owned(), "https://hub.example.com".to_owned()];
        assert_eq!(askable(&urls, false), ["https://hub.example.com", ONION]);
        // An onion page keeps the order announced.
        assert_eq!(askable(&urls, true), [ONION, "https://hub.example.com"]);
        failed(ONION);
        assert_eq!(askable(&urls, false), ["https://hub.example.com"]);
        assert_eq!(askable(&urls, true), ["https://hub.example.com"]);
        // A service of an onion address alone has none to ask.
        assert!(askable(&[ONION.to_owned()], false).is_empty());
        forget();
    }
}
