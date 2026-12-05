//! Hubs and swap providers announce themselves on Nostr relays, and wallets
//! discover them there.
//!
//! An announcement is an addressable event (NIP-01) of kind [`KIND`]. Its
//! `d` tag names the [`Role`], so that a key keeps one announcement per
//! role; its `t` tag, `licash-hub` or `licash-swaps`, lets clients ask
//! relays for one role; and its NIP-40 `expiration` drops it [`LIFETIME`]
//! after it was signed, unless renewed, as [`Announcer::run`] does every
//! [`EVERY`]. Its content is an [`Announcement`] in JSON.
//!
//! Anyone may announce any URL: a client uses one only once the service
//! there names the key that announced it ([`Found::named_by`]), as a hub
//! does in its `/v1/info`.
//!
//! Wallets are paid at their [`mailbox`] on Nostr too: with the `wallet`
//! feature, [`wallet`] pays payment codes and takes what a mailbox holds.
//!
//! Relays are reached directly, through a SOCKS5 proxy, or, with the `tor`
//! feature, through a Tor client of the application's own ([`Route`]).
//!
//! The protocol itself, in [`announce`] and [`mailbox`], is built on the
//! `nostr` crate alone: without the default `relays` feature, nothing
//! here touches the network, a clock or a runtime, and a browser (wasm32)
//! reuses it over a WebSocket of its own.

pub mod announce;
pub mod mailbox;
#[cfg(feature = "relays")]
mod relays;
#[cfg(feature = "relays")]
mod socket;
#[cfg(feature = "tor")]
mod tor;
#[cfg(feature = "wallet")]
pub mod wallet;
#[cfg(feature = "relays")]
pub mod watch;

#[cfg(feature = "relays")]
use announce::keys;
pub use announce::{
    check_announced, public_key, Announcement, Found, Role, EVERY, KIND, LIFETIME, MAX_KNOWN,
    MAX_NAME,
};
#[cfg(feature = "relays")]
pub use relays::{discover, discover_known, reachable, Announcer, Route};

/// Relays to look for hubs and providers on besides those a wallet's hubs
/// name: the signet hubs and provider announce there. They were chosen for
/// serving readers over Tor without NIP-42 and keeping addressable events,
/// unlike many relays, which refuse Tor's exits or ask for AUTH; one may
/// still be slow at times (on 2026-11-15 the oxtr.dev pair timed out over
/// Tor while the others answered). The last two are onion services,
/// reached only through Tor.
pub const DEFAULT_RELAYS: &[&str] = &[
    "wss://relay.primal.net",
    "wss://relay.snort.social",
    "wss://relay.ditto.pub",
    "wss://nostr.azzamo.net",
    "wss://relay.angor.io",
    "wss://nostr.oxtr.dev",
    "ws://gnostr2jnapk72mnagq3cuykfon73temzp77hcbncn4silgt77boruid.onion",
    "ws://oxtrdevav64z64yb7x6rjg4ntzqjhedm5b5zjqulugknhzr46ny2qbad.onion",
];

/// The relays of [`DEFAULT_RELAYS`] to look on for services of `network`,
/// the onion services among them only if reached `over_tor`. None on
/// regtest, whose services are local.
pub fn default_relays(network: &str, over_tor: bool) -> Vec<String> {
    if network == "regtest" {
        return Vec::new();
    }
    DEFAULT_RELAYS
        .iter()
        .filter(|relay| over_tor || !onion(relay))
        .map(|relay| (*relay).to_owned())
        .collect()
}

/// Whether `url` is that of an onion service.
pub fn onion(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or(url);
    let host = host.split(['/', ':', '?']).next().unwrap_or(host);
    host.to_ascii_lowercase().ends_with(".onion")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_relays_are_onion_services_only_over_tor_and_none_on_regtest() {
        let clear = default_relays("signet", false);
        assert!(!clear.is_empty());
        assert!(clear.iter().all(|r| r.starts_with("wss://") && !onion(r)));
        let all = default_relays("bitcoin", true);
        assert_eq!(all.len(), DEFAULT_RELAYS.len());
        assert_eq!(all.iter().filter(|r| onion(r)).count(), 2);
        assert!(clear.iter().all(|r| all.contains(r)));
        assert!(default_relays("regtest", true).is_empty());
        assert!(default_relays("regtest", false).is_empty());
    }

    #[test]
    fn onion_urls_are_told_by_their_host() {
        let v3 = "gnostr2jnapk72mnagq3cuykfon73temzp77hcbncn4silgt77boruid.onion";
        assert!(onion(&format!("ws://{v3}")));
        assert!(onion(&format!("http://{}:8080/v1", v3.to_uppercase())));
        assert!(onion(v3));
        assert!(!onion("wss://relay.example"));
        assert!(!onion("wss://onion.example/x.onion"));
        assert!(!onion("https://relay.example?h=a.onion"));
    }
}
