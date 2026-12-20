//! Bearer notes: money as text, for a payee who has no wallet at a hub to
//! pay or none online, and a QR code that is one frame or an animated
//! sequence of them.
//!
//! A sender pays her notes to a throwaway address whose 32-byte seed she
//! draws, and opens that payment with the throwaway keys.
//! A [`BearerNote`] is that seed and the opened notes: whoever holds it
//! sweeps the notes into a wallet of their own, and until someone does the
//! sender can sweep them back. It does not expire and has no amount limit.
//! It is money: whoever reads it may spend it, so it is never logged.
//!
//! # Binary form, version 2
//!
//! All integers are big-endian.
//!
//! - the version byte `2`, and the network's byte as payment codes write
//!   it;
//! - the seed (32 bytes) and the hub's [`HubId`] (16);
//! - where to reach the hub, as a payment code's location record does: the
//!   URL's scheme byte (0 `https://`, 1 `http://`, of an onion service but
//!   on regtest), the length of the rest of the URL (1 to 64 bytes) and the
//!   rest of the URL, a host and a path;
//! - the keyset's id (32);
//! - the number of groups (1 to 255), each group a payment's: its proposal
//!   id (32), its ephemeral key (33), the number of its notes (1 to 255)
//!   and each note: its derivation index (u32, [`licash::address::index`]:
//!   the refund branch in the high bit), its amount in millisatoshis
//!   (u64, not zero) and its tail (u16 length and bytes): the issuance of
//!   the note ([`licash::note::Note::to_compact_bytes`]).
//!
//! The whole is at most [`MAX_BYTES`]: some 22 notes of a plain issuance.
//!
//! # Text form
//!
//! `licash:` and the bech32 of the binary form, under `licashbearer` on
//! mainnet and `tlicashbearer` on the other networks. It is longer than
//! bech32m allows (1023 characters), so the checksum is bech32m's (its
//! generator and its target residue) with a longer code: [`MAX_CHARS`].
//! The BCH code of bech32 detects every error of up to 4 characters only
//! in a text within 1023 characters, and random damage to a longer one is
//! missed one time in 2^30; that is no risk to the money, as a damaged
//! seed pays none of the notes and each note is verified when swept
//! ([`BearerNote::notes`]).
//!
//! # QR
//!
//! A small note is one static QR code of its text in upper case; a larger
//! one is an animated sequence of `ur:licash-bearer` parts of its binary
//! form ([`crate::frames`]), which [`BearerReader`] reads back.

use std::{fmt, str::FromStr};

use bitcoin::bech32::{
    primitives::{
        checksum::Checksum,
        decode::CheckedHrpstring,
        iter::{ByteIterExt, Fe32IterExt},
    },
    Hrp,
};
use licash::{
    address::{OwnerKeys, REFUND_INDEX},
    amount::Msat,
    claim::Branch,
    crypto::{tagged_hash, Point},
    note::{Keyset, Note},
    spend::{ChainProfile, ProposalId},
};

use crate::{
    code::{location, network_kind, network_of},
    frames::{self, FrameReader, Read},
    Error, HubId,
};

/// The UR type of a bearer note's frames; their payload is its binary form.
pub const UR_TYPE: &str = "licash-bearer";

/// The most characters of a text [`BearerNote`] reads or writes (past its
/// `licash:`): the code length of its checksum.
pub const MAX_CHARS: usize = 8192;

/// The most bytes of a bearer note's binary form: the text of as many fits
/// within [`MAX_CHARS`], and a frame sequence within a few hundred parts.
pub const MAX_BYTES: usize = 5000;

/// The most characters of the text of a note that [`BearerNote::qr_frames`]
/// gives as one static QR code: a larger one is easier scanned as parts.
pub const STATIC_QR_MAX: usize = 600;

const VERSION: u8 = 2;

/// A note's payment's notes of one bearer note, and what it takes to find
/// them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BearerGroup {
    pub proposal: ProposalId,
    /// The ephemeral key of the proposal.
    pub ephemeral: Point,
    pub entries: Vec<BearerEntry>,
}

/// One note of a payment, as much of it as the seed does not give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BearerEntry {
    /// Its derivation index: [`licash::address::index`].
    pub index: u32,
    pub amount: Msat,
    /// The issuance: [`Note::to_compact_bytes`].
    pub tail: Vec<u8>,
}

/// Money as text: the seed of a throwaway address and the notes paid to it,
/// opened. See the [module](self).
#[derive(Clone, PartialEq, Eq)]
pub struct BearerNote {
    network: ChainProfile,
    seed: [u8; 32],
    hub: HubId,
    url: String,
    keyset: [u8; 32],
    groups: Vec<BearerGroup>,
}

/// The checksum of bech32m with a longer code, [`MAX_CHARS`].
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Long {}

impl Checksum for Long {
    type MidstateRepr = u32;
    const CODE_LENGTH: usize = MAX_CHARS;
    const CHECKSUM_LENGTH: usize = 6;
    // The generator and target residue of bech32m (BIP350).
    const GENERATOR_SH: [u32; 5] = [
        0x3b6a_57b2,
        0x2650_8e6d,
        0x1ea1_19fa,
        0x3d42_33dd,
        0x2a14_62b3,
    ];
    const TARGET_RESIDUE: u32 = 0x2bc8_30a3;
}

/// The id of the bearer note of `seed` ([`BearerNote::id`]).
pub(crate) fn id_of(seed: &[u8; 32]) -> [u8; 32] {
    tagged_hash("licash/bearer/id", &[seed])
}

fn invalid(why: impl fmt::Display) -> Error {
    Error::Invalid(format!("not a bearer note: {why}"))
}

fn hrp(network: ChainProfile) -> Hrp {
    let hrp = match network_kind(network) {
        bitcoin::NetworkKind::Main => "licashbearer",
        bitcoin::NetworkKind::Test => "tlicashbearer",
    };
    Hrp::parse(hrp).expect("a valid hrp")
}

impl BearerNote {
    /// The note of `groups`, found by the throwaway `seed`, paid at the
    /// hub `hub` of keyset `keyset`, reached at `url`. Refused if `url`
    /// is no location a payment code could write (https, or http to an
    /// onion service; a public host but on regtest; at most 64 characters
    /// past its scheme), if there are no groups or notes or more than 255
    /// of either, an amount is zero or overflows, an index
    /// or a proposal repeats, an ephemeral key is not a point, or its
    /// binary form is over [`MAX_BYTES`].
    pub fn new(
        network: ChainProfile,
        seed: [u8; 32],
        url: &str,
        hub: HubId,
        keyset: [u8; 32],
        groups: Vec<BearerGroup>,
    ) -> Result<Self, Error> {
        location(network, url)
            .ok_or_else(|| invalid(format!("a hub URL it cannot write: {url}")))?;
        if groups.is_empty() || groups.len() > 255 {
            return Err(invalid("1 to 255 groups of notes"));
        }
        let mut amount = Msat::ZERO;
        for (n, group) in groups.iter().enumerate() {
            if group.entries.is_empty() || group.entries.len() > 255 {
                return Err(invalid("1 to 255 notes in a group"));
            }
            if groups[..n].iter().any(|g| g.proposal == group.proposal) {
                return Err(invalid("a payment twice"));
            }
            if group.ephemeral.0[0] == 0 || group.ephemeral.to_projective().is_err() {
                return Err(invalid("an ephemeral key that is not a point"));
            }
            for (m, entry) in group.entries.iter().enumerate() {
                if entry.amount.is_zero() {
                    return Err(invalid("a note of nothing"));
                }
                if group.entries[..m].iter().any(|e| e.index == entry.index) {
                    return Err(invalid("a note twice"));
                }
                if u16::try_from(entry.tail.len()).is_err() {
                    return Err(invalid("a note's issuance too long"));
                }
                amount = amount
                    .checked_add(entry.amount)
                    .ok_or_else(|| invalid("an amount past what is counted"))?;
            }
        }
        let note = Self {
            network,
            seed,
            hub,
            url: url.to_owned(),
            keyset,
            groups,
        };
        if note.to_bytes().len() > MAX_BYTES {
            return Err(invalid(format!("more than {MAX_BYTES} bytes")));
        }
        Ok(note)
    }

    pub fn network(&self) -> ChainProfile {
        self.network
    }

    /// The seed of the throwaway address: the money itself.
    pub fn seed(&self) -> &[u8; 32] {
        &self.seed
    }

    pub fn hub(&self) -> HubId {
        self.hub
    }

    /// Where to reach the hub, as it was written: with its scheme.
    pub fn url(&self) -> String {
        self.url.clone()
    }

    pub fn keyset(&self) -> &[u8; 32] {
        &self.keyset
    }

    pub fn groups(&self) -> &[BearerGroup] {
        &self.groups
    }

    /// What its notes are worth together.
    pub fn amount(&self) -> Msat {
        // Checked when it was made: the sum is within a `u64`.
        let all = self.groups.iter().flat_map(|g| &g.entries);
        Msat::checked_sum(all.map(|e| e.amount)).unwrap_or(Msat::MAX)
    }

    /// Names this bearer note, whoever holds a copy of it: a hash of its
    /// seed, which says nothing of it.
    pub fn id(&self) -> [u8; 32] {
        id_of(&self.seed)
    }

    /// Refused unless it is of `network`: it holds notes of a hub on
    /// another chain's, no use to this wallet.
    pub fn check(&self, network: ChainProfile) -> Result<(), Error> {
        if self.network != network {
            return Err(Error::Invalid(format!(
                "a bearer note of {} not on {network}",
                self.network
            )));
        }
        Ok(())
    }

    /// Its notes, verified: for each the index, its proposal, the
    /// proposal's ephemeral key and the note, rebuilt from the seed and its
    /// issuance, which is checked against `keyset` offline. Refused if
    /// `keyset` is not the note's, or any note fails.
    pub fn notes(&self, keyset: &Keyset) -> Result<Vec<(u32, ProposalId, Point, Note)>, Error> {
        if keyset.id() != &self.keyset {
            return Err(Error::Invalid("a bearer note of another keyset".into()));
        }
        let keys = OwnerKeys::from_seed(&self.seed)?;
        let mut notes = Vec::new();
        for group in &self.groups {
            for entry in &group.entries {
                let branch = match entry.index & REFUND_INDEX {
                    0 => Branch::Pay,
                    _ => Branch::Refund,
                };
                let position = (entry.index & !REFUND_INDEX) as usize;
                let derivation =
                    keys.scan_key()
                        .derive(&group.ephemeral, entry.amount, branch, position)?;
                let note = Note::from_compact_bytes(
                    keyset,
                    derivation.message(),
                    entry.amount,
                    &derivation.blinding(),
                    &entry.tail,
                )?;
                notes.push((entry.index, group.proposal, group.ephemeral, note));
            }
        }
        Ok(notes)
    }

    /// Its binary form.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (scheme, rest) = location(self.network, &self.url).expect("a URL checked by new");
        let mut bytes = vec![VERSION, self.network.tag()];
        bytes.extend(self.seed);
        bytes.extend(self.hub.0);
        bytes.extend([scheme, rest.len() as u8]);
        bytes.extend(rest.as_bytes());
        bytes.extend(self.keyset);
        bytes.push(self.groups.len() as u8);
        for group in &self.groups {
            bytes.extend(group.proposal.as_bytes());
            bytes.extend(group.ephemeral.0);
            bytes.push(group.entries.len() as u8);
            for entry in &group.entries {
                bytes.extend(entry.index.to_be_bytes());
                bytes.extend(entry.amount.msat().to_be_bytes());
                bytes.extend((entry.tail.len() as u16).to_be_bytes());
                bytes.extend(&entry.tail);
            }
        }
        bytes
    }

    /// The note `bytes` write ([`BearerNote::to_bytes`]): nothing but them,
    /// of version 2. Not checked for a network.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_BYTES {
            return Err(invalid(format!("more than {MAX_BYTES} bytes")));
        }
        let mut r = Cursor(bytes);
        match r.byte()? {
            VERSION => {}
            0 | 1 => {
                return Err(Error::Invalid(
                    "a bearer note of a build before value notes: take it with that build".into(),
                ))
            }
            _ => {
                return Err(Error::Invalid(
                    "a bearer note of a later version: update the app".into(),
                ))
            }
        }
        let tag = r.byte()?;
        let network = network_of(tag).ok_or_else(|| invalid(format!("network {tag}")))?;
        let seed = r.array()?;
        let hub = HubId(r.array()?);
        let scheme = match r.byte()? {
            0 => "https://",
            1 => "http://",
            _ => return Err(invalid("a URL scheme")),
        };
        let len = usize::from(r.byte()?);
        let rest = std::str::from_utf8(r.take(len)?).map_err(|_| invalid("a URL"))?;
        let url = format!("{scheme}{rest}");
        let keyset = r.array()?;
        let mut groups = Vec::new();
        for _ in 0..r.byte()? {
            let proposal = ProposalId::from_bytes(r.array()?);
            let ephemeral = Point(r.array()?);
            let mut entries = Vec::new();
            for _ in 0..r.byte()? {
                let index = u32::from_be_bytes(r.array()?);
                let amount = Msat::from_msat(u64::from_be_bytes(r.array()?));
                let len = usize::from(u16::from_be_bytes(r.array()?));
                let tail = r.take(len)?.to_vec();
                entries.push(BearerEntry {
                    index,
                    amount,
                    tail,
                });
            }
            groups.push(BearerGroup {
                proposal,
                ephemeral,
                entries,
            });
        }
        if !r.0.is_empty() {
            return Err(invalid("bytes after the notes"));
        }
        Self::new(network, seed, &url, hub, keyset, groups)
    }

    /// The text without its `licash:`, in lower case.
    fn body(&self) -> String {
        self.to_bytes()
            .into_iter()
            .bytes_to_fes()
            .with_checksum::<Long>(&hrp(self.network))
            .chars()
            .collect()
    }

    /// What a scanner shows of it: one static QR code, its text in upper
    /// case, if that is at most [`STATIC_QR_MAX`] characters, else the
    /// parts of an animated one ([`frames::encode`]), to loop through.
    pub fn qr_frames(&self) -> Result<Vec<String>, Error> {
        let text = self.to_string().to_ascii_uppercase();
        if text.len() <= STATIC_QR_MAX {
            return Ok(vec![text]);
        }
        frames::encode(UR_TYPE, &self.to_bytes(), frames::FRAGMENT)
    }

    fn from_text(s: &str) -> Result<Self, Error> {
        let body = match s.get(..7) {
            Some(scheme) if scheme.eq_ignore_ascii_case("licash:") => &s[7..],
            _ => s,
        };
        let checked = CheckedHrpstring::new::<Long>(body).map_err(invalid)?;
        let test = match checked.hrp().to_lowercase().as_str() {
            "licashbearer" => false,
            "tlicashbearer" => true,
            hrp => return Err(invalid(format!("prefix {hrp}"))),
        };
        let note = Self::from_bytes(&checked.byte_iter().collect::<Vec<u8>>())?;
        // Nothing else reads as this note: the prefix is its network's and
        // the bits past its last byte are zero.
        if test != (network_kind(note.network) == bitcoin::NetworkKind::Test)
            || note.body() != body.to_ascii_lowercase()
        {
            return Err(invalid("a prefix of another network, or padding"));
        }
        Ok(note)
    }
}

impl fmt::Debug for BearerNote {
    /// Never the seed: it is the money.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BearerNote")
            .field("network", &self.network)
            .field("seed", &"..")
            .field("hub", &self.hub)
            .field("url", &self.url)
            .field("groups", &self.groups.len())
            .field("amount", &self.amount())
            .finish()
    }
}

impl fmt::Display for BearerNote {
    /// `licash:` and its bech32, in lower case.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "licash:{}", self.body())
    }
}

impl FromStr for BearerNote {
    type Err = Error;

    /// Its text, with or without `licash:`, in either case; or a single
    /// part `ur:licash-bearer/..` of its binary form. A part of a
    /// sequence is no note: read those with a [`BearerReader`].
    fn from_str(s: &str) -> Result<Self, Error> {
        let s = s.trim();
        if s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("ur:")) {
            return match FrameReader::new(UR_TYPE).read(s) {
                Read::Complete(bytes) => Self::from_bytes(&bytes),
                Read::NotAFrame => Err(invalid("a frame of another type")),
                Read::Progress { .. } => Err(invalid("one part of several: scan them all")),
            };
        }
        Self::from_text(s)
    }
}

/// What [`BearerReader::read`] made of a text.
#[derive(Debug)]
pub enum BearerRead {
    /// Not a part of a bearer note's frames: any other scan, a static
    /// bearer QR code included, which the caller reads as such
    /// ([`BearerNote`]'s `FromStr`).
    NotAFrame,
    /// A sequence is under way, `percent` of it (0 to 99) recovered.
    Progress { percent: u8 },
    /// The frames read are whole, and are a bearer note.
    Complete(BearerNote),
    /// The frames read are whole but are no valid bearer note; the reader
    /// starts afresh.
    Invalid(Error),
}

/// Reassembles a bearer note from the frames of its animated QR code,
/// read in any order, any number of times ([`FrameReader`]).
pub struct BearerReader(FrameReader);

impl Default for BearerReader {
    fn default() -> Self {
        Self::new()
    }
}

impl BearerReader {
    pub fn new() -> Self {
        Self(FrameReader::new(UR_TYPE))
    }

    /// Takes the text a scanner read.
    pub fn read(&mut self, text: &str) -> BearerRead {
        match self.0.read(text) {
            Read::NotAFrame => BearerRead::NotAFrame,
            Read::Progress { percent } => BearerRead::Progress { percent },
            Read::Complete(bytes) => match BearerNote::from_bytes(&bytes) {
                Ok(note) => BearerRead::Complete(note),
                Err(e) => BearerRead::Invalid(e),
            },
        }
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
    use super::*;

    const URL: &str = "https://hub.example.com";

    /// The tail of a note, bytes of some shape: not a valid issuance.
    fn tail(seed: u8) -> Vec<u8> {
        let mut tail = vec![2];
        tail.extend((1..33).map(|i| i ^ seed));
        tail.push(0);
        tail.extend((0..64).map(|i| (i as u8).wrapping_mul(seed)));
        assert_eq!(tail.len(), 98);
        tail
    }

    /// The point `n` times the generator.
    fn point(n: u8) -> Point {
        let mut bytes = [0; 32];
        bytes[31] = n;
        let secret = bitcoin::secp256k1::SecretKey::from_slice(&bytes).unwrap();
        let public = secret.public_key(&bitcoin::secp256k1::Secp256k1::new());
        Point(public.serialize())
    }

    fn entries(n: usize) -> Vec<BearerEntry> {
        (0..n)
            .map(|i| BearerEntry {
                index: i as u32,
                amount: Msat::from_msat(1000 << (i % 20)),
                tail: tail(i as u8 + 1),
            })
            .collect()
    }

    fn group(proposal: u8, n: usize) -> BearerGroup {
        BearerGroup {
            proposal: ProposalId::from_bytes([proposal; 32]),
            ephemeral: point(proposal),
            entries: entries(n),
        }
    }

    fn note_of(network: ChainProfile, groups: Vec<BearerGroup>) -> BearerNote {
        BearerNote::new(network, [7; 32], URL, HubId([9; 16]), [5; 32], groups).unwrap()
    }

    fn note(n: usize) -> BearerNote {
        note_of(ChainProfile::Core30Signet, vec![group(1, n)])
    }

    #[test]
    fn round_trips_in_binary_and_text() {
        for n in [1, 4, 12, 40] {
            let note = note(n);
            assert_eq!(BearerNote::from_bytes(&note.to_bytes()).unwrap(), note);
            let text = note.to_string();
            assert!(text.starts_with("licash:tlicashbearer1"), "{text}");
            assert_eq!(text.parse::<BearerNote>().unwrap(), note);
            assert_eq!(text[7..].parse::<BearerNote>().unwrap(), note);
            assert_eq!(text.to_uppercase().parse::<BearerNote>().unwrap(), note);
            assert_eq!(format!("  {text}\n").parse::<BearerNote>().unwrap(), note);
            assert_eq!(
                text[7..].to_uppercase().parse::<BearerNote>().unwrap(),
                note
            );
        }
    }

    #[test]
    fn a_mainnet_note_has_its_own_prefix() {
        let note = note_of(ChainProfile::Core30Mainnet, vec![group(1, 1), group(2, 2)]);
        let text = note.to_string();
        assert!(text.starts_with("licash:licashbearer1"), "{text}");
        assert_eq!(text.parse::<BearerNote>().unwrap(), note);
        // A prefix of another network than its byte's is refused.
        let wrong = text.replace("licashbearer1", "tlicashbearer1");
        assert!(wrong.parse::<BearerNote>().is_err());
        assert_eq!(note.amount(), Msat::from_msat(1000 + 1000 + 2000));
        assert_eq!(note.groups().len(), 2);
    }

    #[test]
    fn long_texts_go_past_bech32m() {
        let text = note(12).to_string();
        assert!(text.len() > 1023, "{}", text.len());
        assert_eq!(text.parse::<BearerNote>().unwrap(), note(12));
        assert!(BearerNote::from_bytes(&note(40).to_bytes()).is_ok());
    }

    #[test]
    fn sizes() {
        for n in [1, 4, 12] {
            let note = note(n);
            eprintln!(
                "{n} notes: {} bytes, {} characters",
                note.to_bytes().len(),
                note.to_string().len()
            );
        }
    }

    #[test]
    fn identifies_and_hides_its_seed() {
        let note = note(2);
        assert_eq!(note.id(), tagged_hash("licash/bearer/id", &[&[7u8; 32]]));
        assert_eq!(note.url(), URL);
        assert_eq!(note.hub(), HubId([9; 16]));
        assert_eq!(note.keyset(), &[5; 32]);
        assert_eq!(note.seed(), &[7; 32]);
        let shown = format!("{note:?}");
        assert!(!shown.contains("0707") && !shown.contains("[7,"), "{shown}");
        assert!(shown.contains("seed: \"..\""), "{shown}");
    }

    #[test]
    fn refuses_what_cannot_be_written() {
        let make = |url: &str, groups| {
            BearerNote::new(
                ChainProfile::Core30Signet,
                [7; 32],
                url,
                HubId([9; 16]),
                [5; 32],
                groups,
            )
        };
        let one = vec![group(1, 1)];
        assert!(make(URL, one.clone()).is_ok());
        for url in [
            "ftp://hub.example.com",
            "http://hub.example.com",
            "https://user@hub.example.com",
            "https://hub.example.com/?x=1",
            "https://localhost",
            "https://127.0.0.1",
            "https://",
            &format!("https://{}.example.com", "a".repeat(60)),
        ] {
            assert!(make(url, one.clone()).is_err(), "{url}");
        }
        assert!(make("http://abcdefghijklmnop.onion", one.clone()).is_ok());
        assert!(BearerNote::new(
            ChainProfile::Core30DefaultRegtest,
            [7; 32],
            "http://localhost:3000",
            HubId([9; 16]),
            [5; 32],
            one.clone()
        )
        .is_ok());
        // Counts.
        assert!(make(URL, vec![]).is_err());
        let mut empty = group(1, 1);
        empty.entries.clear();
        assert!(make(URL, vec![empty]).is_err());
        let many: Vec<BearerGroup> = (1..=255).map(|p| group(p as u8, 1)).collect();
        assert!(make(URL, many).is_err(), "over the bytes");
        // Zero amount, duplicates, invalid points, overflow.
        let mut zero = group(1, 2);
        zero.entries[1].amount = Msat::ZERO;
        assert!(make(URL, vec![zero]).is_err());
        let mut twice = group(1, 2);
        twice.entries[1].index = 0;
        assert!(make(URL, vec![twice]).is_err());
        assert!(make(URL, vec![group(1, 1), group(1, 1)]).is_err());
        let mut bad = group(1, 1);
        bad.ephemeral = Point([5; 33]);
        assert!(make(URL, vec![bad]).is_err());
        let mut identity = group(1, 1);
        identity.ephemeral = Point([0; 33]);
        assert!(make(URL, vec![identity]).is_err());
        let mut big = group(1, 2);
        big.entries[0].amount = Msat::MAX;
        assert!(make(URL, vec![big]).is_err());
    }

    #[test]
    fn same_index_in_two_groups_is_fine() {
        let note = note_of(ChainProfile::Core30Signet, vec![group(1, 2), group(2, 2)]);
        assert_eq!(BearerNote::from_bytes(&note.to_bytes()).unwrap(), note);
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        let good = note(2).to_bytes();
        let err = |bytes: &[u8]| BearerNote::from_bytes(bytes).unwrap_err().to_string();
        let mut later = good.clone();
        later[0] = 3;
        assert!(err(&later).contains("later version: update the app"));
        let mut earlier = good.clone();
        earlier[0] = 1;
        assert!(err(&earlier).contains("before value notes"));
        for cut in [0, 1, 40, 60, good.len() - 1] {
            assert!(BearerNote::from_bytes(&good[..cut]).is_err(), "{cut}");
        }
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(err(&trailing).contains("after the notes"));
        // Another network byte, scheme and a URL cut by the counts.
        let mut network = good.clone();
        network[1] = 2;
        assert!(BearerNote::from_bytes(&network).is_err());
        let mut scheme = good.clone();
        scheme[2 + 32 + 16] = 7;
        assert!(BearerNote::from_bytes(&scheme).is_err());
        // Zero counts, at the groups' and the notes'.
        let at_groups = 2 + 32 + 16 + 2 + URL.len() - 8 + 32;
        let mut no_groups = good[..at_groups].to_vec();
        no_groups.push(0);
        assert!(BearerNote::from_bytes(&no_groups).is_err());
        let mut no_notes = good[..at_groups + 1 + 32 + 33].to_vec();
        no_notes[at_groups] = 1;
        no_notes.push(0);
        assert!(BearerNote::from_bytes(&no_notes).is_err());
        // An amount of zero, a repeated index and a bad point.
        let first = at_groups + 1 + 32 + 33 + 1;
        let mut zero = good.clone();
        zero[first + 4..first + 12].fill(0);
        assert!(err(&zero).contains("nothing"));
        let second = first + 4 + 8 + 2 + 98;
        let mut twice = good.clone();
        twice[second..second + 4].copy_from_slice(&0u32.to_be_bytes());
        assert!(err(&twice).contains("twice"));
        let mut point = good.clone();
        point[at_groups + 1 + 32] = 5;
        assert!(BearerNote::from_bytes(&point).is_err());
        assert!(BearerNote::from_bytes(&[0; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn refuses_damaged_and_foreign_texts() {
        let text = note(2).to_string();
        let flip = |at: usize| {
            let mut chars: Vec<char> = text.chars().collect();
            chars[at] = if chars[at] == 'q' { 'p' } else { 'q' };
            chars.into_iter().collect::<String>()
        };
        for at in [8, 40, 100, text.len() - 1] {
            assert!(flip(at).parse::<BearerNote>().is_err(), "{at}");
        }
        // Mixed case, a payment code's prefix, and not a note at all.
        let mixed = format!("{}{}", &text[..40], text[40..].to_uppercase());
        assert!(mixed.parse::<BearerNote>().is_err());
        for s in ["", "licash:", "hello", "bitcoin:bc1q", "ur:other/aead"] {
            assert!(s.parse::<BearerNote>().is_err(), "{s}");
        }
        let lnurl = "LNURL1DP68GURN8GHJ7UM9WFMXJCM99E3K7MF0V9CXJ0M385EKVCENXC6R2C35XVUKXEFCV5MKVV34X5EKZD3EV56NYD3HXQURZEPEXEJXXEPNXSCRVWFNV9NXZCN9XQ6XYEFHVGCXXCMYXYMNSERXFQ5FNS";
        assert!(lnurl.parse::<BearerNote>().is_err());
        // Over the code length.
        assert!(format!("{}1{}", "licashbearer", "q".repeat(MAX_CHARS))
            .parse::<BearerNote>()
            .is_err());
    }

    #[test]
    fn checks_its_network() {
        let note = note(1);
        assert!(note.check(ChainProfile::Core30Signet).is_ok());
        let err = note.check(ChainProfile::Core30Mainnet).unwrap_err();
        assert!(err.to_string().contains("not on"), "{err}");
    }

    #[test]
    fn one_static_frame_for_a_small_note() {
        let small = note(1);
        let frames = small.qr_frames().unwrap();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].len() <= STATIC_QR_MAX);
        assert_eq!(frames[0], small.to_string().to_uppercase());
        assert_eq!(frames[0].parse::<BearerNote>().unwrap(), small);
        assert!(matches!(
            BearerReader::new().read(&frames[0]),
            BearerRead::NotAFrame
        ));
    }

    #[test]
    fn parts_for_a_large_note_read_back_lossy_and_shuffled() {
        let large = note(12);
        let parts = large.qr_frames().unwrap();
        assert!(parts.len() > 2, "{}", parts.len());
        assert!(parts.iter().all(|p| p.starts_with("UR:LICASH-BEARER/")));
        assert!(parts
            .iter()
            .all(|p| p.len() <= frames::MAX_PART && p.parse::<BearerNote>().is_err()));
        let count = parts.len() / 2;
        let mut kept: Vec<&String> = parts
            .iter()
            .enumerate()
            .filter(|(i, _)| *i >= count || i % 4 != 0)
            .map(|(_, p)| p)
            .collect();
        let len = kept.len();
        for i in 0..len {
            kept.swap(i, (i * 7 + 3) % len);
        }
        let mut reader = BearerReader::new();
        let mut done = None;
        for part in kept {
            match reader.read(part) {
                BearerRead::Complete(note) => {
                    done = Some(note);
                    break;
                }
                BearerRead::Progress { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(done, Some(large));
    }

    #[test]
    fn a_single_ur_part_parses_and_a_foreign_sequence_is_invalid() {
        let note = note(1);
        let single = frames::encode(UR_TYPE, &note.to_bytes(), 10_000).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].parse::<BearerNote>().unwrap(), note);
        assert_eq!(
            single[0].to_lowercase().parse::<BearerNote>().unwrap(),
            note
        );
        // Whole frames of something that is no bearer note.
        let junk = frames::encode(UR_TYPE, &[1, 2, 3], 10_000).unwrap();
        assert!(matches!(
            BearerReader::new().read(&junk[0]),
            BearerRead::Invalid(_)
        ));
        let other = frames::encode("other", &note.to_bytes(), 10_000).unwrap();
        assert!(matches!(
            BearerReader::new().read(&other[0]),
            BearerRead::NotAFrame
        ));
        assert!(other[0].parse::<BearerNote>().is_err());
        // One part of several is no note.
        let parts = note_parts();
        assert!(parts[0].parse::<BearerNote>().is_err());
    }

    fn note_parts() -> Vec<String> {
        note(12).qr_frames().unwrap()
    }

    #[test]
    fn long_checksum_is_sane() {
        Long::sanity_check();
    }
}
