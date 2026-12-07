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
    Bitcoin,
    Hub,
    Relays,
}

/// How far Bitcoin is caught up, if a chain source is read at all.
pub struct Bitcoin {
    /// The last look in blocks: the next block to look in, and the tip.
    pub scan: Option<(u32, u32)>,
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
    /// Why Bitcoin cannot be read, if it cannot.
    pub chain: Option<String>,
    /// Why the last follow of a payout under way failed, if it did: tried
    /// again by the next round, so said on Bitcoin's row, never a problem.
    pub follow: Option<String>,
    /// Why what carries the vaults on stopped last, if it did: tried again
    /// by the next round, so said on Bitcoin's row, which it reads, never a
    /// problem (what a vault needs of the person is said by the vault
    /// itself: its failed opening, its exit's `needs_consent`).
    pub vaults: Option<String>,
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

    /// The connections of a wallet trusting `hubs`, in that order, after
    /// Bitcoin's (`bitcoin` is `None` if no chain source is read), in the
    /// desktop host's words.
    pub fn connections(&self, hubs: &[String], bitcoin: Option<Bitcoin>) -> Vec<Connection> {
        let mut out: Vec<Connection> = Vec::new();
        if let Some(bitcoin) = bitcoin {
            let (state, detail) = match (&self.chain, bitcoin.scan) {
                (Some(why), _) => (Reach::Down, format!("Not reached: {why}")),
                // Looking from a block the chain has not reached: its source
                // is behind, or serves another chain than the one the wallet
                // started on.
                (None, Some((next, height))) if next > height.saturating_add(1) => (
                    Reach::Down,
                    format!(
                        "Not reached: the source is at block {}, behind block {}",
                        thousands(height),
                        thousands(next)
                    ),
                ),
                // Not red: the next round follows again. Said after what
                // the scan says is down, so scan and follow do not take
                // turns on the row.
                (None, _) if self.follow.is_some() => (
                    Reach::Trying,
                    format!(
                        "Following a payout: {}",
                        self.follow.as_deref().unwrap_or_default()
                    ),
                ),
                (None, _) if self.vaults.is_some() => (
                    Reach::Trying,
                    format!(
                        "Carrying on contracts: {}",
                        self.vaults.as_deref().unwrap_or_default()
                    ),
                ),
                (None, Some((next, height))) if height > 0 && next < height => (
                    Reach::Trying,
                    format!(
                        "Catching up: block {} of {}",
                        thousands(next),
                        thousands(height)
                    ),
                ),
                _ => (Reach::Ok, "Up to date".to_owned()),
            };
            out.push(Connection {
                kind: Kind::Bitcoin,
                name: "Bitcoin".into(),
                state,
                detail,
                ms: None,
                url: None,
            });
        }
        out.extend(hubs.iter().map(|url| {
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
        }));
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

/// A block number with thousands separated by commas.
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
    fn a_vault_not_carried_on_is_said_on_bitcoins_row_and_below_what_the_scan_says_is_down() {
        let mut health = Health {
            vaults: Some("contracts not carried on: a hub not answering".into()),
            ..Health::default()
        };
        let row = |health: &Health, scan| health.connections(&[], Some(Bitcoin { scan })).remove(0);
        let shown = row(&health, Some((100, 100)));
        assert_eq!(shown.state, Reach::Trying);
        assert_eq!(
            shown.detail,
            "Carrying on contracts: contracts not carried on: a hub not answering"
        );
        // Below a payout's follow, and what the scan says is down.
        health.follow = Some("a block not served".into());
        assert!(row(&health, Some((100, 100)))
            .detail
            .starts_with("Following a payout"));
        health.chain = Some("no answer".into());
        assert_eq!(row(&health, Some((100, 100))).state, Reach::Down);
        // Not a problem, and gone once the driver goes on.
        health.chain = None;
        health.follow = None;
        health.vaults = None;
        assert_eq!(row(&health, Some((100, 100))).state, Reach::Ok);
    }

    #[test]
    fn one_relay_answering_is_enough() {
        let relays = Relays::of([None, Some(false), None], 120);
        let mut health = Health::default();
        health.apply(Looked {
            hubs: vec![(HUB.into(), Some(40))],
            relays: Some(relays),
        });
        let rows = health.connections(&[HUB.into()], None);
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
        let rows = health.connections(&[], None);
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
            health.connections(&[], None)
        };
        assert_eq!(rows[0].state, Reach::Down);
        assert!(rows[0].detail.starts_with("Full of mail"));
    }

    #[test]
    fn a_hub_not_asked_is_trying_and_one_not_answering_is_down() {
        let mut health = Health::default();
        let hubs = [HUB.to_owned(), "https://other.example".to_owned()];
        assert_eq!(health.connections(&hubs, None)[0].state, Reach::Trying);
        health.apply(Looked {
            hubs: vec![(HUB.into(), None)],
            relays: None,
        });
        let rows = health.connections(&hubs, None);
        assert_eq!(rows[0].state, Reach::Down);
        assert_eq!(rows[1].state, Reach::Trying);
        // A relay look never made is no row, and a hub gone is no row.
        assert_eq!(health.connections(&hubs[1..], None).len(), 1);
    }

    #[test]
    fn bitcoin_is_the_first_row_in_the_desktop_hosts_words() {
        let mut health = Health::default();
        let hubs = [HUB.to_owned()];
        let at = |scan| health.connections(&hubs, Some(Bitcoin { scan }));
        let rows = at(Some((1_234, 3_648_302)));
        assert_eq!(rows[0].kind, Kind::Bitcoin);
        assert_eq!(
            (rows[0].state, rows[0].name.as_str()),
            (Reach::Trying, "Bitcoin")
        );
        assert_eq!(rows[0].detail, "Catching up: block 1,234 of 3,648,302");
        assert_eq!(rows[1].kind, Kind::Hub);
        let rows = at(Some((10, 9)));
        assert_eq!(
            (rows[0].state, rows[0].detail.as_str()),
            (Reach::Ok, "Up to date")
        );
        assert_eq!(at(None)[0].detail, "Up to date");
        let rows = at(Some((105, 100)));
        assert_eq!(rows[0].state, Reach::Down);
        assert_eq!(
            rows[0].detail,
            "Not reached: the source is at block 100, behind block 105"
        );
        // One block past the tip is caught up.
        assert_eq!(at(Some((101, 100)))[0].state, Reach::Ok);
        health.chain = Some("reading Bitcoin: no answer".into());
        let rows = health.connections(&hubs, Some(Bitcoin { scan: None }));
        assert_eq!(rows[0].state, Reach::Down);
        assert_eq!(rows[0].detail, "Not reached: reading Bitcoin: no answer");
        // No chain source, no row.
        assert_eq!(health.connections(&hubs, None).len(), 1);
    }

    #[test]
    fn a_payout_not_followed_is_amber_on_bitcoins_row_and_below_what_the_scan_says_is_down() {
        let mut health = Health {
            follow: Some("a block not served".into()),
            ..Health::default()
        };
        let hubs = [HUB.to_owned()];
        let row =
            |health: &Health, scan| health.connections(&hubs, Some(Bitcoin { scan })).remove(0);
        // Up to date or catching up, the same words: no flicker between them.
        for scan in [None, Some((10, 9)), Some((1_234, 3_648_302))] {
            let shown = row(&health, scan);
            assert_eq!(shown.state, Reach::Trying);
            assert_eq!(shown.detail, "Following a payout: a block not served");
        }
        // What the scan says is down keeps the row.
        let behind = row(&health, Some((105, 100)));
        assert_eq!(behind.state, Reach::Down);
        assert!(behind
            .detail
            .starts_with("Not reached: the source is at block"));
        health.chain = Some("no answer".into());
        assert_eq!(row(&health, None).detail, "Not reached: no answer");
        // Followed well, or nothing under way, or the wallet forgotten: it is gone.
        health.chain = None;
        health.follow = None;
        assert_eq!(row(&health, None).detail, "Up to date");
        health.follow = Some("again".into());
        health.forget();
        assert_eq!(row(&health, None).detail, "Up to date");
    }
}
