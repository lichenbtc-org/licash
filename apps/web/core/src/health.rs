//! How the wallet's connections stand, as the view's Connections sheet and
//! dot say them, after the Android app's (`Sync.kt`): one row per hub
//! trusted, and one for the mailbox's relays, up while any of them answers.
//! A connection that does not answer is said here, not as a problem: only
//! what the person must act on is the wallet's problem.

use std::collections::BTreeMap;

use serde::Serialize;

/// What a look at a connection found.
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
    Hub,
    Relays,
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

/// What a look in the mailbox found at the relays asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relays {
    pub answered: bool,
    /// Some relay holds more mail than a look reads.
    pub full: bool,
    pub ms: Option<u64>,
}

impl Relays {
    /// The relays' look, from each one's: `Some(full)` if it answered. One
    /// answering is enough; those that did not are not a problem.
    pub fn of(looks: impl IntoIterator<Item = Option<bool>>, ms: u64) -> Self {
        let answers: Vec<bool> = looks.into_iter().flatten().collect();
        Self {
            answered: !answers.is_empty(),
            full: answers.contains(&true),
            ms: (!answers.is_empty()).then_some(ms),
        }
    }
}

/// What the looks of the last rounds found: those of the hubs, by URL (`Some`
/// milliseconds to answer, or `None` if it did not), and of the relays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    hubs: BTreeMap<String, Option<u64>>,
    relays: Option<Relays>,
}

/// What a round or a collecting looked at.
#[derive(Default)]
pub struct Looked {
    pub hubs: Vec<(String, Option<u64>)>,
    pub relays: Option<Relays>,
}

impl Health {
    pub fn apply(&mut self, looked: Looked) {
        self.hubs.extend(looked.hubs);
        self.relays = looked.relays;
    }

    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// The connections of a wallet trusting `hubs`, in that order.
    pub fn connections(&self, hubs: &[String]) -> Vec<Connection> {
        let mut out: Vec<Connection> = hubs
            .iter()
            .map(|url| {
                let (state, detail, ms) = match self.hubs.get(url) {
                    Some(Some(ms)) => (Reach::Ok, "Reached", Some(*ms)),
                    Some(None) => (Reach::Down, "Not answering", None),
                    None => (Reach::Trying, "Not asked yet", None),
                };
                Connection {
                    kind: Kind::Hub,
                    name: name(url),
                    state,
                    detail: detail.into(),
                    ms,
                    url: Some(url.clone()),
                }
            })
            .collect();
        if let Some(relays) = &self.relays {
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
            out.push(Connection {
                kind: Kind::Relays,
                name: "Mailbox relays".into(),
                state,
                detail: detail.into(),
                ms: relays.ms,
                url: None,
            });
        }
        out
    }
}

/// A hub's connection is named for its host and port.
fn name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            let host = u.host_str()?.to_owned();
            Some(match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = "https://hub.example:8443";

    #[test]
    fn one_relay_answering_is_enough() {
        let relays = Relays::of([None, Some(false), None], 120);
        let mut health = Health::default();
        health.apply(Looked {
            hubs: vec![(HUB.into(), Some(40))],
            relays: Some(relays),
        });
        let rows = health.connections(&[HUB.into()]);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].state, rows[0].ms), (Reach::Ok, Some(40)));
        assert_eq!(rows[0].name, "hub.example:8443");
        assert_eq!((rows[1].state, rows[1].ms), (Reach::Ok, Some(120)));
        assert_eq!(rows[1].detail, "Reached");
    }

    #[test]
    fn no_relay_answering_is_down_with_no_time() {
        let relays = Relays::of([None, None], 5_000);
        assert!(!relays.answered);
        let mut health = Health::default();
        health.apply(Looked {
            hubs: vec![],
            relays: Some(relays),
        });
        let rows = health.connections(&[]);
        assert_eq!((rows[0].state, rows[0].ms), (Reach::Down, None));
        assert!(rows[0].detail.starts_with("None reached"));
    }

    #[test]
    fn a_full_relay_is_said_though_reached() {
        let rows = {
            let mut health = Health::default();
            health.apply(Looked {
                hubs: vec![],
                relays: Some(Relays::of([Some(true), None], 80)),
            });
            health.connections(&[])
        };
        assert_eq!(rows[0].state, Reach::Down);
        assert!(rows[0].detail.starts_with("Full of mail"));
    }

    #[test]
    fn a_hub_not_asked_is_trying_and_one_not_answering_is_down() {
        let mut health = Health::default();
        let hubs = [HUB.to_owned(), "https://other.example".to_owned()];
        assert_eq!(health.connections(&hubs)[0].state, Reach::Trying);
        health.apply(Looked {
            hubs: vec![(HUB.into(), None)],
            relays: None,
        });
        let rows = health.connections(&hubs);
        assert_eq!(rows[0].state, Reach::Down);
        assert_eq!(rows[1].state, Reach::Trying);
        // A relay look never made is no row, and a hub gone is no row.
        assert_eq!(health.connections(&hubs[1..]).len(), 1);
    }
}
