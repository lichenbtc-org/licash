//! How the wallet's connections stand, as the view's Connections sheet and
//! dot say them, after the Android app's (`Sync.kt`, `links`): Tor if on,
//! Bitcoin, one row per hub trusted, and one for the mailbox's relays, up
//! while any of them answers. A connection that does not answer is said
//! here, not as a problem: only what the person must act on is the problem.

use std::collections::BTreeMap;

use licash_mobile::TorStatus;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reach {
    Ok,
    Trying,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bitcoin,
    Hub,
    Relays,
    Tor,
}

/// A connection as the view reads it (`Connection` in `types.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Connection {
    pub kind: Kind,
    pub name: String,
    pub state: Reach,
    pub detail: String,
    pub ms: Option<u64>,
    pub url: Option<String>,
}

impl Connection {
    fn new(kind: Kind, name: impl Into<String>, state: Reach, detail: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            state,
            detail: detail.into(),
            ms: None,
            url: None,
        }
    }
}

/// What the last look at a hub found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// It answered, in this many milliseconds if known.
    Up(Option<u64>),
    Down,
}

/// What a look in the mailbox found at the relays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relays {
    pub answered: bool,
    /// Some relay holds more mail than a look reads.
    pub full: bool,
    pub ms: Option<u64>,
}

/// What the rounds found, kept between them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub hubs: BTreeMap<String, Look>,
    pub relays: Option<Relays>,
    /// Why Bitcoin cannot be read, if it cannot.
    pub chain: Option<String>,
}

/// How far Bitcoin is caught up, if it is read at all.
pub struct Bitcoin {
    /// The last look in blocks: the next block to look in, and the tip.
    pub scan: Option<(u32, u32)>,
}

/// The connections, in the order the Android app lists them. `hubs` are the
/// URLs of the hubs trusted, `bitcoin` is `None` if no chain source is read.
pub fn connections(
    health: &Health,
    hubs: &[String],
    bitcoin: Option<Bitcoin>,
    tor: Option<&TorStatus>,
) -> Vec<Connection> {
    let mut out = Vec::new();
    if let Some(status) = tor {
        out.push(match (status.ready, &status.blocked) {
            (true, _) => Connection::new(Kind::Tor, "Tor", Reach::Ok, "Connected"),
            (false, Some(blocked)) => {
                Connection::new(Kind::Tor, "Tor", Reach::Down, format!("Stuck: {blocked}"))
            }
            (false, None) => Connection::new(
                Kind::Tor,
                "Tor",
                Reach::Trying,
                format!("Connecting ({}%)", status.percent),
            ),
        });
    }
    if let Some(bitcoin) = bitcoin {
        out.push(match (&health.chain, bitcoin.scan) {
            (Some(why), _) => Connection::new(
                Kind::Bitcoin,
                "Bitcoin",
                Reach::Down,
                format!("Not reached: {why}"),
            ),
            (None, Some((next, height))) if height > 0 && next < height => Connection::new(
                Kind::Bitcoin,
                "Bitcoin",
                Reach::Trying,
                format!(
                    "Catching up: block {} of {}",
                    thousands(next),
                    thousands(height)
                ),
            ),
            _ => Connection::new(Kind::Bitcoin, "Bitcoin", Reach::Ok, "Up to date"),
        });
    }
    for url in hubs {
        let mut row = match health.hubs.get(url) {
            Some(Look::Up(ms)) => {
                let mut row = Connection::new(Kind::Hub, name(url), Reach::Ok, "Reached");
                row.ms = *ms;
                row
            }
            Some(Look::Down) => Connection::new(Kind::Hub, name(url), Reach::Down, "Not answering"),
            None => Connection::new(Kind::Hub, name(url), Reach::Trying, "Not asked yet"),
        };
        row.url = Some(url.clone());
        out.push(row);
    }
    if let Some(relays) = &health.relays {
        let (state, detail) = match (relays.answered, relays.full) {
            (true, false) => (Reach::Ok, "Reached"),
            (true, true) => (
                Reach::Down,
                "Full of mail: newer mail may hide a payment to you",
            ),
            (false, _) => (
                Reach::Down,
                "None reached: payments to you wait there until one is",
            ),
        };
        let mut row = Connection::new(Kind::Relays, "Mailbox relays", state, detail);
        row.ms = relays.ms;
        out.push(row);
    }
    out
}

/// A hub's connection is named for its host and port.
fn name(url: &str) -> String {
    url.split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or(url)
        .to_owned()
}

fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = "https://hub.example:8443/";

    #[test]
    fn each_connection_is_said_as_the_rounds_found_it() {
        let mut health = Health::default();
        health.hubs.insert(HUB.into(), Look::Up(Some(41)));
        health.relays = Some(Relays {
            answered: true,
            full: false,
            ms: Some(100),
        });
        let rows = connections(
            &health,
            &[HUB.into(), "https://down.example".into()],
            Some(Bitcoin {
                scan: Some((2_450_000, 2_500_000)),
            }),
            None,
        );
        let said: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.state, r.detail.as_str(), r.ms))
            .collect();
        assert_eq!(
            said,
            [
                (
                    "Bitcoin",
                    Reach::Trying,
                    "Catching up: block 2,450,000 of 2,500,000",
                    None
                ),
                ("hub.example:8443", Reach::Ok, "Reached", Some(41)),
                ("down.example", Reach::Trying, "Not asked yet", None),
                ("Mailbox relays", Reach::Ok, "Reached", Some(100)),
            ]
        );
    }

    #[test]
    fn bitcoin_not_read_is_down_and_tor_is_listed_first() {
        let health = Health {
            chain: Some("timed out".into()),
            ..Health::default()
        };
        let tor = TorStatus {
            percent: 40,
            ready: false,
            summary: String::new(),
            blocked: None,
        };
        let rows = connections(&health, &[], Some(Bitcoin { scan: None }), Some(&tor));
        assert_eq!(
            (rows[0].kind, rows[0].state, rows[0].detail.as_str()),
            (Kind::Tor, Reach::Trying, "Connecting (40%)")
        );
        assert_eq!(
            (rows[1].state, rows[1].detail.as_str()),
            (Reach::Down, "Not reached: timed out")
        );
    }

    #[test]
    fn relays_none_answering_is_down_and_a_hub_not_answering_too() {
        let mut health = Health::default();
        health.hubs.insert(HUB.into(), Look::Down);
        health.relays = Some(Relays {
            answered: false,
            full: false,
            ms: None,
        });
        let rows = connections(&health, &[HUB.into()], None, None);
        assert_eq!(rows[0].state, Reach::Down);
        assert_eq!(rows[1].state, Reach::Down);
        assert!(rows[1].detail.starts_with("None reached"));
    }
}
