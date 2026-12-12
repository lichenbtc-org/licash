//! Bearer drop codes: a short text for a bearer note left, encrypted, on
//! Nostr relays, in place of the note's own text or animated QR code.
//!
//! The sender leaves the note in the mailbox of a one-off Nostr key that
//! only [`BearerDrop::mailbox_secret`] makes, on up to two relays; the code
//! names that key's secret and the relays. Whoever scans it reaches the
//! mailbox and reads the note, which nobody else can: the relays hold it
//! encrypted, and the code is never sent to them. The secret comes from the
//! note's seed ([`drop_mailbox_secret`]), so the same note always has the
//! same code and what a relay returns is checked against it
//! ([`BearerDrop::open`]). The code is no money by itself, but it is the
//! key to a note: it is never logged.
//!
//! The note itself stays what pays: a drop is one more way to hand it over,
//! and its text, QR code and NFC tag still work without any relay.
//!
//! # Binary form, version 1
//!
//! - the version byte `1`, and the network's byte as payment codes write
//!   it;
//! - the secret (16 bytes): `tagged_hash("licash/bearer/drop", seed)`
//!   cut to 16 bytes, of which the mailbox's 32-byte secret is
//!   `tagged_hash("licash/bearer/drop/mailbox", secret)`;
//! - the number of relays (1 or 2) and, for each, the URL's scheme byte (0
//!   `wss://`, 1 `ws://`), the length of the rest of the URL (1 to 64
//!   bytes) and the rest of the URL: a host, optionally a port and a path,
//!   in printable ASCII without `?`, `#`, `@` or `\`, and without a
//!   trailing `/`.
//!
//! A relay is written only if it is one a hub may name ([`remote_relay`]:
//! `wss://` of a public host, or an onion service), or on regtest any
//! `ws://` or `wss://` one, so that a code never leads a wallet to its own
//! machine or network.
//!
//! # Text form
//!
//! `licash:` and the bech32m of the binary form, under `licashdrop` on
//! mainnet and `tlicashdrop` on the other networks.

use std::{fmt, str::FromStr};

use bitcoin::bech32::{
    primitives::{
        decode::CheckedHrpstring,
        iter::{ByteIterExt, Fe32IterExt},
    },
    Bech32m, Hrp,
};
use licash::{crypto::tagged_hash, spend::ChainProfile};
use licash_api::host::remote_relay;

use crate::{
    code::{network_kind, network_of},
    BearerNote, Error,
};

const VERSION: u8 = 1;

/// The most relays a drop names.
const MAX_RELAYS: usize = 2;

/// The most bytes of a relay's URL past its scheme.
const MAX_REST: usize = 64;

/// A bearer note left on Nostr relays, as the text that finds it again.
/// See the [module](self).
#[derive(Clone, PartialEq, Eq)]
pub struct BearerDrop {
    network: ChainProfile,
    secret: [u8; 16],
    relays: Vec<String>,
}

fn invalid(why: impl fmt::Display) -> Error {
    Error::Invalid(format!("not a bearer drop code: {why}"))
}

fn hrp(network: ChainProfile) -> Hrp {
    let hrp = match network_kind(network) {
        bitcoin::NetworkKind::Main => "licashdrop",
        bitcoin::NetworkKind::Test => "tlicashdrop",
    };
    Hrp::parse(hrp).expect("a valid hrp")
}

fn secret_of(seed: &[u8; 32]) -> [u8; 16] {
    let hash = tagged_hash("licash/bearer/drop", &[seed]);
    hash[..16].try_into().expect("16 bytes")
}

fn mailbox_of(secret: &[u8; 16]) -> [u8; 32] {
    tagged_hash("licash/bearer/drop/mailbox", &[secret])
}

/// The mailbox secret of the drop of `note`: what
/// [`BearerDrop::mailbox_secret`] gives once relays are chosen, for a sender
/// who leaves the note before that.
pub fn drop_mailbox_secret(note: &BearerNote) -> [u8; 32] {
    mailbox_of(&secret_of(note.seed()))
}

/// The scheme byte and the rest of `url` as a drop writes it (its trailing
/// `/` trimmed), if it can write it on `network`.
fn relay_parts(network: ChainProfile, url: &str) -> Option<(u8, &str)> {
    let (scheme, rest) = match url.strip_prefix("wss://") {
        Some(rest) => (0, rest),
        None => (1, url.strip_prefix("ws://")?),
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let plain = rest
        .bytes()
        .all(|b| (0x21..=0x7e).contains(&b) && !b"?#@\\".contains(&b));
    let host_first = !rest.starts_with(['/', ':']);
    if rest.is_empty() || rest.len() > MAX_REST || !plain || !host_first {
        return None;
    }
    let allowed = network == ChainProfile::Core30DefaultRegtest
        || remote_relay(&format!("{}{rest}", scheme_of(scheme)));
    allowed.then_some((scheme, rest))
}

fn scheme_of(byte: u8) -> &'static str {
    match byte {
        0 => "wss://",
        _ => "ws://",
    }
}

fn onion(rest: &str) -> bool {
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    host.trim_end_matches('.').ends_with(".onion")
}

impl BearerDrop {
    /// The drop of `note` on `relays`: the first two that can be written
    /// (see the [module](self)), those of onion services last. Refused if
    /// none can.
    pub fn new(note: &BearerNote, relays: &[String]) -> Result<Self, Error> {
        let network = note.network();
        let mut kept: Vec<(bool, String)> = Vec::new();
        for url in relays {
            let Some((scheme, rest)) = relay_parts(network, url) else {
                continue;
            };
            let url = format!("{}{rest}", scheme_of(scheme));
            if !kept.iter().any(|(_, k)| *k == url) {
                kept.push((onion(rest), url));
            }
        }
        kept.sort_by_key(|(onion, _)| *onion);
        let relays: Vec<String> = (kept.into_iter().take(MAX_RELAYS))
            .map(|(_, url)| url)
            .collect();
        if relays.is_empty() {
            return Err(invalid("no relay it can write"));
        }
        Ok(Self {
            network,
            secret: secret_of(note.seed()),
            relays,
        })
    }

    pub fn network(&self) -> ChainProfile {
        self.network
    }

    /// The relays holding the note, as `wss://` or `ws://` URLs.
    pub fn relays(&self) -> &[String] {
        &self.relays
    }

    /// The secret of the one-off mailbox key the note is left under.
    pub fn mailbox_secret(&self) -> [u8; 32] {
        mailbox_of(&self.secret)
    }

    /// Refused unless it is of `network`: its note is of another chain's.
    pub fn check(&self, network: ChainProfile) -> Result<(), Error> {
        if self.network != network {
            return Err(Error::Invalid(format!(
                "a bearer drop of {} not on {network}",
                self.network
            )));
        }
        Ok(())
    }

    /// The bearer note among `contents`, the texts a relay returned, that
    /// this drop is of: of its network and with the seed it names. The
    /// others, whatever they are, are ignored.
    pub fn open(&self, contents: &[String]) -> Result<BearerNote, Error> {
        contents
            .iter()
            .filter_map(|text| text.parse::<BearerNote>().ok())
            .find(|note| note.network() == self.network && secret_of(note.seed()) == self.secret)
            .ok_or_else(|| invalid("no bearer note of it was found"))
    }

    /// Its binary form.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![VERSION, self.network.tag()];
        bytes.extend(self.secret);
        bytes.push(self.relays.len() as u8);
        for url in &self.relays {
            let (scheme, rest) = relay_parts(self.network, url).expect("a relay checked by new");
            bytes.extend([scheme, rest.len() as u8]);
            bytes.extend(rest.as_bytes());
        }
        bytes
    }

    /// The drop `bytes` write ([`BearerDrop::to_bytes`]): nothing but them,
    /// of version 1. Not checked for a network.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let mut r = Cursor(bytes);
        match r.byte()? {
            VERSION => {}
            _ => return Err(invalid("another version: update the app")),
        }
        let tag = r.byte()?;
        let network = network_of(tag).ok_or_else(|| invalid(format!("network {tag}")))?;
        let secret = r.array()?;
        let count = usize::from(r.byte()?);
        if !(1..=MAX_RELAYS).contains(&count) {
            return Err(invalid("one or two relays"));
        }
        let mut relays: Vec<String> = Vec::new();
        for _ in 0..count {
            let scheme = r.byte()?;
            if scheme > 1 {
                return Err(invalid("a relay scheme"));
            }
            let len = usize::from(r.byte()?);
            let rest = std::str::from_utf8(r.take(len)?).map_err(|_| invalid("a relay"))?;
            let url = format!("{}{rest}", scheme_of(scheme));
            // As `new` writes it: allowed, and without a trailing `/`.
            let written = relay_parts(network, &url).filter(|(_, r)| *r == rest);
            if written.is_none() || relays.contains(&url) {
                return Err(invalid(format!("a relay it cannot write: {url}")));
            }
            relays.push(url);
        }
        if !r.0.is_empty() {
            return Err(invalid("bytes after the relays"));
        }
        Ok(Self {
            network,
            secret,
            relays,
        })
    }

    /// The text without its `licash:`, in lower case.
    fn body(&self) -> String {
        self.to_bytes()
            .into_iter()
            .bytes_to_fes()
            .with_checksum::<Bech32m>(&hrp(self.network))
            .chars()
            .collect()
    }

    fn from_text(s: &str) -> Result<Self, Error> {
        let body = match s.get(..7) {
            Some(scheme) if scheme.eq_ignore_ascii_case("licash:") => &s[7..],
            _ => s,
        };
        let checked = CheckedHrpstring::new::<Bech32m>(body).map_err(invalid)?;
        let test = match checked.hrp().to_lowercase().as_str() {
            "licashdrop" => false,
            "tlicashdrop" => true,
            hrp => return Err(invalid(format!("prefix {hrp}"))),
        };
        let drop = Self::from_bytes(&checked.byte_iter().collect::<Vec<u8>>())?;
        // Nothing else reads as this drop: the prefix is its network's and
        // the bits past its last byte are zero.
        if test != (network_kind(drop.network) == bitcoin::NetworkKind::Test)
            || drop.body() != body.to_ascii_lowercase()
        {
            return Err(invalid("a prefix of another network, or padding"));
        }
        Ok(drop)
    }
}

impl fmt::Debug for BearerDrop {
    /// Never the secret: it opens the mailbox.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BearerDrop")
            .field("network", &self.network)
            .field("secret", &"..")
            .field("relays", &self.relays)
            .finish()
    }
}

impl fmt::Display for BearerDrop {
    /// `licash:` and its bech32m, in lower case.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "licash:{}", self.body())
    }
}

impl FromStr for BearerDrop {
    type Err = Error;

    /// Its text, with or without `licash:`, in either case.
    fn from_str(s: &str) -> Result<Self, Error> {
        Self::from_text(s.trim())
    }
}

/// The bytes left to read.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if self.0.len() < n {
            return Err(invalid("cut short"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.take(N)?.try_into().expect("N bytes"))
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
}

#[cfg(test)]
mod tests {
    use licash::{amount::Msat, crypto::Point, spend::ProposalId};

    use super::*;
    use crate::{
        bearer::{BearerEntry, BearerGroup},
        HubId,
    };

    const MAIN: ChainProfile = ChainProfile::Core30Mainnet;
    const SIGNET: ChainProfile = ChainProfile::Core30Signet;
    const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
    const RELAY: &str = "wss://relay.example.com";

    fn point(n: u8) -> Point {
        let mut bytes = [0; 32];
        bytes[31] = n;
        let secret = bitcoin::secp256k1::SecretKey::from_slice(&bytes).unwrap();
        let public = secret.public_key(&bitcoin::secp256k1::Secp256k1::new());
        Point(public.serialize())
    }

    fn note_of(network: ChainProfile, seed: u8) -> BearerNote {
        let group = BearerGroup {
            proposal: ProposalId::from_bytes([1; 32]),
            ephemeral: point(1),
            entries: vec![BearerEntry {
                index: 0,
                amount: Msat::from_msat(1000),
                tail: vec![2; 98],
            }],
        };
        let url = match network {
            REGTEST => "http://localhost:3000",
            _ => "https://hub.example.com",
        };
        BearerNote::new(
            network,
            [seed; 32],
            url,
            HubId([9; 16]),
            [5; 32],
            vec![group],
        )
        .unwrap()
    }

    fn relays(urls: &[&str]) -> Vec<String> {
        urls.iter().map(|u| u.to_string()).collect()
    }

    #[test]
    fn round_trips_in_text_and_bytes() {
        for network in [MAIN, SIGNET, REGTEST] {
            for urls in [
                vec![RELAY],
                vec![RELAY, "wss://nostr.example.org:444/path"],
                vec!["wss://abcdefghijklmnop.onion"],
            ] {
                let drop = BearerDrop::new(&note_of(network, 7), &relays(&urls)).unwrap();
                assert_eq!(BearerDrop::from_bytes(&drop.to_bytes()).unwrap(), drop);
                let text = drop.to_string();
                let prefix = match network {
                    MAIN => "licash:licashdrop1",
                    _ => "licash:tlicashdrop1",
                };
                assert!(text.starts_with(prefix), "{text}");
                assert_eq!(text.parse::<BearerDrop>().unwrap(), drop);
                assert_eq!(text[7..].parse::<BearerDrop>().unwrap(), drop);
                assert_eq!(text.to_uppercase().parse::<BearerDrop>().unwrap(), drop);
                assert_eq!(
                    text[7..].to_uppercase().parse::<BearerDrop>().unwrap(),
                    drop
                );
                assert_eq!(format!(" {text}\n").parse::<BearerDrop>().unwrap(), drop);
                assert_eq!(drop.network(), network);
                assert_eq!(drop.relays().len(), urls.len());
            }
        }
    }

    #[test]
    fn refuses_a_wrong_prefix_and_damage() {
        let drop = BearerDrop::new(&note_of(MAIN, 7), &relays(&[RELAY])).unwrap();
        let text = drop.to_string();
        let wrong = text.replace("licashdrop1", "tlicashdrop1");
        assert!(wrong.parse::<BearerDrop>().is_err());
        let signet = BearerDrop::new(&note_of(SIGNET, 7), &relays(&[RELAY])).unwrap();
        let wrong = signet.to_string().replace("tlicashdrop1", "licashdrop1");
        assert!(wrong.parse::<BearerDrop>().is_err());
        for at in [12, 30, text.len() - 1] {
            let mut chars: Vec<char> = text.chars().collect();
            chars[at] = if chars[at] == 'q' { 'p' } else { 'q' };
            let damaged: String = chars.into_iter().collect();
            assert!(damaged.parse::<BearerDrop>().is_err(), "{at}");
        }
        for s in ["", "licash:", "hello", "bitcoin:bc1q"] {
            assert!(s.parse::<BearerDrop>().is_err(), "{s}");
        }
        assert!(note_of(MAIN, 7).to_string().parse::<BearerDrop>().is_err());
    }

    #[test]
    fn local_relays_only_on_regtest() {
        for url in [
            "ws://127.0.0.1:7777",
            "wss://localhost",
            "wss://127.0.0.1",
            "wss://192.168.1.2",
            "ws://relay.example.com",
        ] {
            for network in [MAIN, SIGNET] {
                let note = note_of(network, 7);
                assert!(BearerDrop::new(&note, &relays(&[url])).is_err(), "{url}");
            }
            let note = note_of(REGTEST, 7);
            let drop = BearerDrop::new(&note, &relays(&[url])).unwrap();
            assert_eq!(drop.relays(), [url]);
            assert_eq!(drop.to_string().parse::<BearerDrop>().unwrap(), drop);
        }
        // An onion service in clear is no public host's, but its address is
        // its key.
        let onion = relays(&["ws://abcdefghijklmnop.onion"]);
        assert!(BearerDrop::new(&note_of(MAIN, 7), &onion).is_ok());
    }

    #[test]
    fn refuses_relays_it_cannot_write() {
        let note = note_of(REGTEST, 7);
        let long = format!("wss://{}", "a".repeat(65));
        for url in [
            "",
            "https://relay.example.com",
            "wss://",
            "wss:///x",
            "wss://user@relay.example.com",
            "wss://relay.example.com/?x=1",
            "wss://relay.example.com/#x",
            "wss://relay.example.com/a b",
            "wss://relay.example.com/a\\b",
            long.as_str(),
        ] {
            assert!(BearerDrop::new(&note, &relays(&[url])).is_err(), "{url:?}");
        }
        let edge = format!("wss://{}", "a".repeat(64));
        assert!(BearerDrop::new(&note, &relays(&[&edge])).is_ok());
    }

    #[test]
    fn keeps_two_relays_with_onion_ones_last() {
        let note = note_of(MAIN, 7);
        let drop = BearerDrop::new(
            &note,
            &relays(&[
                "wss://abcdefghijklmnop.onion",
                "wss://a.example.com",
                "wss://a.example.com/",
                "wss://localhost",
                "wss://b.example.com",
                "wss://c.example.com",
            ]),
        )
        .unwrap();
        assert_eq!(
            drop.relays(),
            ["wss://a.example.com", "wss://b.example.com"]
        );
        let drop = BearerDrop::new(
            &note,
            &relays(&["wss://abcdefghijklmnop.onion", "wss://a.example.com"]),
        )
        .unwrap();
        assert_eq!(
            drop.relays(),
            ["wss://a.example.com", "wss://abcdefghijklmnop.onion"]
        );
        // A trailing slash alone writes the same.
        let one = BearerDrop::new(&note, &relays(&["wss://relay.example.com/"])).unwrap();
        let other = BearerDrop::new(&note, &relays(&[RELAY])).unwrap();
        assert_eq!(one.to_string(), other.to_string());
        assert_eq!(one.relays(), [RELAY]);
        assert!(BearerDrop::new(&note, &[]).is_err());
    }

    #[test]
    fn refuses_bytes_it_would_not_write() {
        let drop = BearerDrop::new(&note_of(MAIN, 7), &relays(&[RELAY])).unwrap();
        let good = drop.to_bytes();
        for cut in [0, 1, 18, 19, good.len() - 1] {
            assert!(BearerDrop::from_bytes(&good[..cut]).is_err(), "{cut}");
        }
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(BearerDrop::from_bytes(&trailing).is_err());
        let mut version = good.clone();
        version[0] = 2;
        assert!(BearerDrop::from_bytes(&version).is_err());
        let mut network = good.clone();
        network[1] = 200;
        assert!(BearerDrop::from_bytes(&network).is_err());
        let mut none = good.clone();
        none[18] = 0;
        assert!(BearerDrop::from_bytes(&none).is_err());
        let mut scheme = good.clone();
        scheme[19] = 2;
        assert!(BearerDrop::from_bytes(&scheme).is_err());
        // A trailing slash, which `new` never writes.
        let mut slash = good[..19].to_vec();
        slash.extend([0, 18]);
        slash.extend(b"relay.example.com/");
        assert!(BearerDrop::from_bytes(&slash).is_err());
        let twice = {
            let mut bytes = good.clone();
            bytes[18] = 2;
            bytes.extend(&good[19..]);
            bytes
        };
        assert!(BearerDrop::from_bytes(&twice).is_err());
    }

    #[test]
    fn opens_its_own_note_only() {
        let note = note_of(SIGNET, 7);
        let drop = BearerDrop::new(&note, &relays(&[RELAY])).unwrap();
        assert_eq!(drop, BearerDrop::new(&note, &relays(&[RELAY])).unwrap());
        let other = note_of(SIGNET, 8);
        let main = note_of(MAIN, 7);
        let contents = vec![
            "junk".to_string(),
            String::new(),
            other.to_string(),
            main.to_string(),
            format!("{{\"x\":\"{}\"}}", note),
        ];
        let err = drop.open(&contents).unwrap_err();
        assert!(err.to_string().contains("was found"), "{err}");
        let mut contents = contents;
        contents.push(note.to_string().to_uppercase());
        assert_eq!(drop.open(&contents).unwrap(), note);
        assert!(drop.open(&[]).is_err());
    }

    #[test]
    fn the_mailbox_secret_is_the_notes() {
        let note = note_of(SIGNET, 7);
        let drop = BearerDrop::new(&note, &relays(&[RELAY])).unwrap();
        assert_eq!(drop.mailbox_secret(), drop_mailbox_secret(&note));
        let other = BearerDrop::new(&note_of(SIGNET, 8), &relays(&[RELAY])).unwrap();
        assert_ne!(drop.mailbox_secret(), other.mailbox_secret());
        assert_ne!(drop.mailbox_secret(), *note.seed());
    }

    #[test]
    fn checks_its_network() {
        let drop = BearerDrop::new(&note_of(SIGNET, 7), &relays(&[RELAY])).unwrap();
        assert!(drop.check(SIGNET).is_ok());
        let err = drop.check(MAIN).unwrap_err();
        assert!(err.to_string().contains("not on"), "{err}");
    }

    #[test]
    fn hides_its_secret_in_debug() {
        let note = note_of(SIGNET, 7);
        let drop = BearerDrop::new(&note, &relays(&[RELAY])).unwrap();
        let shown = format!("{drop:?}");
        assert!(shown.contains("secret: \"..\""), "{shown}");
        for secret in [drop.secret.to_vec(), drop.mailbox_secret().to_vec()] {
            assert!(!shown.contains(&hex::encode(&secret)), "{shown}");
            assert!(!shown.contains(&format!("{secret:?}")), "{shown}");
        }
    }

    #[test]
    fn code_lengths() {
        let note = note_of(MAIN, 7);
        let one = BearerDrop::new(&note, &relays(&[RELAY]))
            .unwrap()
            .to_string();
        let two = BearerDrop::new(&note, &relays(&[RELAY, "wss://relay.example.org"]))
            .unwrap()
            .to_string();
        eprintln!("one relay: {} characters, two: {}", one.len(), two.len());
        assert!(one.len() < 100, "{}", one.len());
        assert!(two.len() < 150, "{}", two.len());
    }
}
