//! Bytes too large for one QR code, shown as an animated one and read back
//! by a camera that may miss some frames.
//!
//! The format is a Blockchain Commons UR (BCR-2020-005) of a type the
//! caller names: `ur:<type>/<bytewords>` when the bytes fit one fragment,
//! else `ur:<type>/<n>-<count>/<bytewords>` parts of a fountain code
//! (BCR-2024-001), the same one Cashu wallets use for large tokens
//! (NUT-16). The payload is the bytes as a CBOR byte string.
//!
//! A plain sequence of numbered chunks needs every chunk, and a scanner
//! that misses one waits for the display to come around to it again. The
//! first `count` parts of a fountain code are the chunks themselves; those
//! after are XORs of pseudo-randomly chosen chunks, so any part replaces
//! any missing one. [`encode`] returns the chunks and as many mixed parts
//! after them, for a display to loop through, and [`FrameReader`] takes the
//! parts in any order, from any point of the loop.
//!
//! Parts are in upper case: a QR code encodes the upper-case alphabet in
//! its denser alphanumeric mode. A reader takes either case.

use std::cmp::min;

use minicbor::{data::Type, Decoder, Encoder};
use ur::{Decoder as Fountain, Encoder as FountainEncoder, Type as UrType};

use crate::Error;

/// The bytes of a fragment the apps cut a message into: the size cashu.me
/// and Minibits use, so a part (about 2.5 times as many characters) stays
/// a QR code of a size a phone camera reads quickly.
pub const FRAGMENT: usize = 150;

/// The milliseconds an app shows each frame: 5 a second, the pace of
/// cashu.me and Numo, slow enough for a camera to focus and read it.
pub const FRAME_MS: u32 = 200;

/// The bytes [`encode`] and [`FrameReader`] accept in a message.
pub const MAX_MESSAGE: usize = 64 * 1024;

/// The characters of a part [`FrameReader`] reads: a longer text is not
/// one of ours.
pub const MAX_PART: usize = 4096;

/// The parts a reader takes for one message before it gives it up as one
/// that never completes, bounding what a hostile stream makes it keep.
const MAX_PARTS: usize = 4096;

/// A byte string's CBOR header is at most 5 bytes.
const MAX_CBOR_MESSAGE: usize = MAX_MESSAGE + 5;

/// The parts of `data` as upper-case UR texts of `ur_type`, each carrying
/// at most `max_fragment` bytes of it (see [`FRAGMENT`]).
///
/// One part when `data` fits one fragment. Else the chunks, then as many
/// fountain-mixed parts, so a display that loops through the list serves a
/// scanner that missed some frames.
pub fn encode(ur_type: &str, data: &[u8], max_fragment: usize) -> Result<Vec<String>, Error> {
    if data.len() > MAX_MESSAGE {
        return Err(Error::Invalid(format!(
            "a message of {} bytes is over the {MAX_MESSAGE} a frame sequence carries",
            data.len()
        )));
    }
    if max_fragment == 0 {
        return Err(Error::Invalid("a fragment of no bytes".into()));
    }
    let cbor = byte_string(data);
    if cbor.len() <= max_fragment {
        let part = ur::try_encode(&cbor, &UrType::Custom(ur_type))
            .map_err(|e| Error::Invalid(format!("UR type {ur_type:?}: {e}")))?;
        return Ok(vec![part.to_ascii_uppercase()]);
    }
    let mut fountain = FountainEncoder::new(&cbor, max_fragment, ur_type)
        .map_err(|e| Error::Invalid(format!("UR type {ur_type:?}: {e}")))?;
    let parts = 2 * fountain.fragment_count();
    (0..parts)
        .map(|_| {
            fountain
                .next_part()
                .map(|part| part.to_ascii_uppercase())
                .map_err(|e| Error::Invalid(format!("a part of UR type {ur_type:?}: {e}")))
        })
        .collect()
}

/// What [`FrameReader::read`] made of a text.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// Not a part of a message of the reader's type (another QR code, or
    /// another UR type): the reader is as it was.
    NotAFrame,
    /// A message is under way, `percent` of it (0 to 99) recovered. Also
    /// the answer to a part of the type that is damaged or inconsistent,
    /// which the reader ignores, and to a message that fails its checksum,
    /// which it drops.
    Progress { percent: u8 },
    /// The message, whole. The reader starts afresh with its next text.
    Complete(Vec<u8>),
}

/// Reassembles the message of one UR type from its parts, read in any
/// order, any number of times.
///
/// A part of another message (other part count, length or checksum) than
/// the one under way restarts the reader on it, so a camera turned from
/// one code to another does not wait on the first for ever.
pub struct FrameReader {
    ur_type: String,
    inflight: Option<Inflight>,
}

/// A multipart message under way: what its parts must agree on, and what
/// they gave so far.
struct Inflight {
    identity: (usize, usize, u32),
    fountain: Fountain,
    taken: usize,
}

impl FrameReader {
    /// A reader of messages of `ur_type`, whatever the case it is written in.
    pub fn new(ur_type: &str) -> Self {
        FrameReader {
            ur_type: ur_type.to_ascii_lowercase(),
            inflight: None,
        }
    }

    /// Takes the text a scanner read.
    pub fn read(&mut self, text: &str) -> Read {
        let text = text.trim();
        if text.len() > MAX_PART || !self.is_of_type(text) {
            return Read::NotAFrame;
        }
        let Ok((kind, cbor)) = ur::decode(text) else {
            return self.progress();
        };
        match kind {
            ur::ur::Kind::SinglePart => {
                self.inflight = None;
                match unwrap_byte_string(&cbor) {
                    Some(data) => Read::Complete(data),
                    None => self.progress(),
                }
            }
            ur::ur::Kind::MultiPart => self.read_part(text, &cbor),
        }
    }

    fn is_of_type(&self, text: &str) -> bool {
        let Some(head) = text.get(..3) else {
            return false;
        };
        let rest = &text[3..];
        let Some((ur_type, _)) = rest.split_once('/') else {
            return false;
        };
        head.eq_ignore_ascii_case("ur:") && ur_type.eq_ignore_ascii_case(&self.ur_type)
    }

    fn read_part(&mut self, text: &str, cbor: &[u8]) -> Read {
        let Some(identity) = part_identity(cbor) else {
            return self.progress();
        };
        match &mut self.inflight {
            Some(inflight) if inflight.identity == identity && inflight.taken < MAX_PARTS => {
                if inflight.fountain.receive(text).is_ok() {
                    inflight.taken += 1;
                }
            }
            _ => {
                // A part of another message, or the one under way given up:
                // the message under way is kept unless this one is taken.
                let mut fountain = Fountain::default();
                if fountain.receive(text).is_err() {
                    return self.progress();
                }
                self.inflight = Some(Inflight {
                    identity,
                    fountain,
                    taken: 1,
                });
            }
        }
        self.finish()
    }

    /// The reader's answer after a part: the message if it is whole.
    fn finish(&mut self) -> Read {
        let Some(inflight) = &self.inflight else {
            return Read::Progress { percent: 0 };
        };
        if !inflight.fountain.complete() {
            return self.progress();
        }
        let message = inflight.fountain.message();
        self.inflight = None;
        match message {
            Ok(Some(cbor)) => match unwrap_byte_string(&cbor) {
                Some(data) => Read::Complete(data),
                None => Read::Progress { percent: 0 },
            },
            _ => Read::Progress { percent: 0 },
        }
    }

    fn progress(&self) -> Read {
        let percent = self.inflight.as_ref().map_or(0, |inflight| {
            let count = inflight.fountain.fragment_count().max(1);
            let resolved = inflight.fountain.resolved_fragment_count().unwrap_or(0);
            min(99, resolved * 100 / count)
        });
        Read::Progress {
            percent: percent as u8,
        }
    }
}

/// What the parts of one message agree on: the chunk count, the length of
/// the CBOR of the message and its checksum. `None` for a part that is
/// damaged or declares a message the reader refuses to keep.
fn part_identity(cbor: &[u8]) -> Option<(usize, usize, u32)> {
    let mut d = Decoder::new(cbor);
    if d.array().ok()? != Some(5) {
        return None;
    }
    let _sequence = d.u32().ok()?;
    let count = d.u32().ok()? as usize;
    let length = d.u32().ok()? as usize;
    let checksum = d.u32().ok()?;
    let fragment = d.bytes().ok()?.len();
    let whole = d.position() == cbor.len();
    // The chunks must cover the message and not be more than its bytes;
    // the fragment length is what the encoder derives from them.
    let covers =
        fragment > 0 && count > 0 && count <= length && fragment.checked_mul(count)? >= length;
    (whole && covers && length <= MAX_CBOR_MESSAGE).then_some((count, length, checksum))
}

fn byte_string(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 5);
    // Writing to a Vec cannot fail.
    let _ = Encoder::new(&mut out).bytes(data);
    out
}

/// The bytes of a CBOR byte string that is the whole of `cbor`.
fn unwrap_byte_string(cbor: &[u8]) -> Option<Vec<u8>> {
    let mut d = Decoder::new(cbor);
    if d.datatype().ok()? != Type::Bytes {
        return None;
    }
    let data = d.bytes().ok()?;
    (d.position() == cbor.len() && data.len() <= MAX_MESSAGE).then(|| data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 37 + 11) as u8).collect()
    }

    fn read_all(reader: &mut FrameReader, parts: &[String]) -> Option<Vec<u8>> {
        for part in parts {
            if let Read::Complete(data) = reader.read(part) {
                return Some(data);
            }
        }
        None
    }

    #[test]
    fn round_trips_every_size() {
        for len in [0, 1, 149, 150, 151, 1000, 5000, MAX_MESSAGE] {
            let data = sample(len);
            let parts = encode("licash-test", &data, FRAGMENT).unwrap();
            assert!(parts
                .iter()
                .all(|p| p.starts_with("UR:LICASH-TEST/") && *p == p.to_ascii_uppercase()));
            assert_eq!(parts.len() > 1, len + 2 > FRAGMENT, "{len}");
            let mut reader = FrameReader::new("licash-test");
            assert_eq!(read_all(&mut reader, &parts), Some(data), "{len}");
        }
    }

    #[test]
    fn single_part_completes_at_once_in_any_case() {
        let parts = encode("licash-test", b"hello", FRAGMENT).unwrap();
        assert_eq!(parts.len(), 1);
        let mut reader = FrameReader::new("Licash-Test");
        assert_eq!(
            reader.read(&parts[0].to_ascii_lowercase()),
            Read::Complete(b"hello".to_vec())
        );
    }

    #[test]
    fn progress_follows_the_chunks_read() {
        let parts = encode("licash-test", &sample(1000), FRAGMENT).unwrap();
        let mut reader = FrameReader::new("licash-test");
        let Read::Progress { percent } = reader.read(&parts[0]) else {
            panic!("one chunk of seven is not the message");
        };
        assert!(percent > 0 && percent < 99, "{percent}");
        assert_eq!(
            reader.read("ur:licash-test/junk"),
            Read::Progress { percent }
        );
    }

    #[test]
    fn recovers_from_dropped_and_shuffled_parts() {
        let data = sample(1000);
        let parts = encode("licash-test", &data, FRAGMENT).unwrap();
        let count = parts.len() / 2;
        // Every third chunk is missed; the rest arrive in a scrambled order.
        let mut kept: Vec<String> = parts
            .iter()
            .enumerate()
            .filter(|(i, _)| *i >= count || i % 3 != 0)
            .map(|(_, p)| p.clone())
            .collect();
        let len = kept.len();
        for i in 0..len {
            kept.swap(i, (i * 7 + 3) % len);
        }
        let mut reader = FrameReader::new("licash-test");
        assert_eq!(read_all(&mut reader, &kept), Some(data));
    }

    #[test]
    fn a_looping_display_serves_a_late_scanner() {
        let data = sample(700);
        let parts = encode("licash-test", &data, FRAGMENT).unwrap();
        let mut reader = FrameReader::new("licash-test");
        let looped: Vec<String> = parts
            .iter()
            .cycle()
            .skip(4)
            .take(parts.len())
            .cloned()
            .collect();
        assert_eq!(read_all(&mut reader, &looped), Some(data));
    }

    #[test]
    fn reads_again_after_a_message_completes() {
        let mut reader = FrameReader::new("licash-test");
        for len in [400, 90, 400] {
            let data = sample(len);
            let parts = encode("licash-test", &data, FRAGMENT).unwrap();
            assert_eq!(read_all(&mut reader, &parts), Some(data));
        }
    }

    #[test]
    fn a_part_of_another_message_restarts_the_reader() {
        let first = encode("licash-test", &sample(1000), FRAGMENT).unwrap();
        let other = sample(900);
        let second = encode("licash-test", &other, FRAGMENT).unwrap();
        let mut reader = FrameReader::new("licash-test");
        for part in &first[..3] {
            assert!(matches!(reader.read(part), Read::Progress { .. }));
        }
        assert_eq!(read_all(&mut reader, &second), Some(other));
        // The abandoned message can still be read whole afterwards.
        assert_eq!(read_all(&mut reader, &first), Some(sample(1000)));
    }

    #[test]
    fn another_type_is_not_a_frame() {
        let parts = encode("other-type", &sample(1000), FRAGMENT).unwrap();
        let mut reader = FrameReader::new("licash-test");
        for part in &parts {
            assert_eq!(reader.read(part), Read::NotAFrame);
        }
        for text in ["", "hello", "bitcoin:bc1q", "ur:", "ur:licash-test", "ur"] {
            assert_eq!(reader.read(text), Read::NotAFrame, "{text:?}");
        }
    }

    #[test]
    fn garbage_of_our_type_is_ignored() {
        let data = sample(1000);
        let parts = encode("licash-test", &data, FRAGMENT).unwrap();
        let mut reader = FrameReader::new("licash-test");
        reader.read(&parts[0]);
        for text in [
            "ur:licash-test/",
            "ur:licash-test/zzzz",
            "ur:licash-test/1-7/",
            "ur:licash-test/0-0/aeadaolazmjendeoti",
            "ur:licash-test/1-x/aeadaolazmjendeoti",
            "ur:licash-test/1-2/aeadaolazmjendeota",
            "ur:licash-test/1-2/aeadaolazmjendeoti",
            "ur:licash-test/1-2/3-4/aeadaolazmjendeoti",
            "UR:LICASH-TEST/\u{1f600}\u{1f600}",
            "ur:licash-t\u{e9}st/aead",
            "\u{e9}\u{e9}\u{e9}",
        ] {
            assert!(
                matches!(reader.read(text), Read::Progress { .. } | Read::NotAFrame),
                "{text:?}"
            );
        }
        // The message under way survives the garbage.
        assert_eq!(read_all(&mut reader, &parts), Some(data));
    }

    #[test]
    fn an_overlong_part_is_not_a_frame() {
        let text = format!("ur:licash-test/{}", "a".repeat(MAX_PART));
        let mut reader = FrameReader::new("licash-test");
        assert_eq!(reader.read(&text), Read::NotAFrame);
    }

    #[test]
    fn a_message_over_the_limit_is_refused() {
        assert!(encode("licash-test", &vec![0; MAX_MESSAGE + 1], FRAGMENT).is_err());
        // Parts declaring a message of a million bytes, as a hostile
        // display makes them: consistent, but over the limit.
        let mut cbor = Vec::new();
        let mut e = Encoder::new(&mut cbor);
        e.array(5).unwrap();
        e.u32(1)
            .unwrap()
            .u32(1000)
            .unwrap()
            .u32(1_000_000)
            .unwrap()
            .u32(0)
            .unwrap();
        e.bytes(&[0; 1500]).unwrap();
        let text = format!(
            "ur:licash-test/1-1000/{}",
            ur::bytewords::encode(&cbor, ur::bytewords::Style::Minimal)
        );
        assert!(text.len() < MAX_PART);
        let mut reader = FrameReader::new("licash-test");
        assert_eq!(reader.read(&text), Read::Progress { percent: 0 });
        assert!(reader.inflight.is_none());
    }

    #[test]
    fn rejects_a_bad_fragment_or_type() {
        assert!(encode("licash-test", b"x", 0).is_err());
        assert!(encode("not a type", b"x", FRAGMENT).is_err());
        assert!(encode("not a type", &sample(1000), FRAGMENT).is_err());
        assert!(encode("", b"x", FRAGMENT).is_err());
    }

    /// The SeedSigner PSBT of the bitcoin-airgap-qr tests, as its encoder
    /// (BCR-2024-001, 50-byte fragments) wrote its first ten parts: the
    /// seven chunks, then three mixed ones.
    const PSBT_HEX: &str = "70736274ff010052020000000111111111111111111111111111111111111111111111111111111111111111110000000000feffffff013086010000000000160014c0cebcd6c3d3ca8c75dc5ec62ebe55330ef910e200e10b5e0001012ba086010000000000220020bdee9515359fc9df912318523b4cd22f1c0b5410232dc943be73f9f4f07e39ad220202a1b09f93073c63f205086440898141c0c3c6d24f69a18db608224bcf143fa0114730440220478614b955e850ef191e4ff5963d8e3ec977bf1a9c53a1b68348b9d0a015089b022004dba78ce05a93bface01fe19ba99ed18311f6e647fb3b68d83a106c0a7bf914010103040100000001052a0400e10b5eb1752102a1b09f93073c63f205086440898141c0c3c6d24f69a18db608224bcf143fa011ac0000";
    const PSBT_PARTS: [&str; 10] = [
        "ur:crypto-psbt/1-7/lpadatcfaddpcyvsjnbyidhddnhkaddrjojkidjyzmadaegmaoaeaeaeadbybybybybybybybybybybybybybybybybybybybybybybybybybybyfmcnueue",
        "ur:crypto-psbt/2-7/lpaoatcfaddpcyvsjnbyidhddnbybybybybyaeaeaeaeaezezmzmzmaddylnadaeaeaeaeaecmaebbrttorftbsrtesglkkpuohyswdmrngoeobaptntnlze",
        "ur:crypto-psbt/3-7/lpaxatcfaddpcyvsjnbyidhddnytbevoaevybdhyaeadaddnnblnadaeaeaeaeaecpaecxrywymdbzecnesourmecncsgmfrgstddlcebdghbecnemskgupm",
        "ur:crypto-psbt/4-7/lpaaatcfaddpcyvsjnbyidhddndpsofxrnjkytwkwtkbespmcpaoaooypfnemuatfniawzahayiefzldlyfprtsrswtdgwinoylgrpaycpgrtkbbwtbdmnyn",
        "ur:crypto-psbt/5-7/lpahatcfaddpcyvsjnbyidhddnfhnbbyfldyfyaocxfllnbbrhgovsgdwscfckgwykmtfsmnfmsoktrscynsguoyrplsfdrhtinbbzayndaocxaapsnbrhbt",
        "ur:crypto-psbt/6-7/lpamatcfaddpcyvsjnbyidhddnuyoslkvthtmurspsvtctvyndptnnttlsbyynvaflzofristpftbejzbkkgytbbadadaxaaadaeaeaeadahdraajthyehya",
        "ur:crypto-psbt/7-7/lpatatcfaddpcyvsjnbyidhddnaevybdhypakpclaooypfnemuatfniawzahayiefzldlyfprtsrswtdgwinoylgrpaycpgrtkbbfhnbbypsaeaespksensn",
        "ur:crypto-psbt/8-7/lpayatcfaddpcyvsjnbyidhddnfhfpcycflyehcncpvaenludrgmtyeocacecmdnrectrftkzebkpajngoykwzdwaeluimwzctqzdrpdleplcxaabdwejzsf",
        "ur:crypto-psbt/9-7/lpasatcfaddpcyvsjnbyidhddntsfzwlayjsftkicpvdemhykpdndreydpnychdnmsctnsjpamnepfmkaalazokbwthkqzrfmyetsrnyfhpeaxdtmdreolne",
        "ur:crypto-psbt/10-7/lpbkatcfaddpcyvsjnbyidhddnbybybybybyaeaeaeaeaezezmzmzmaddylnadaeaeaeaeaecmaebbrttorftbsrtesglkkpuohyswdmrngoeobaidwnatfh",
    ];
    /// The single-part PSBT of Blockchain Commons' BCR-2020-005 examples.
    const BCR_PSBT_HEX: &str = "70736274ff01009a020000000258e87a21b56daf0c23be8e7070456c336f7cbaa5c8757924f545887bb2abdd750000000000ffffffff838d0427d0ec650a68aa46bb0b098aea4422c071b2ca78352a077959d07cea1d0100000000ffffffff0270aaf00800000000160014d85c2b71d0060b09c9886aeb815e50991dda124d00e1f5050000000016001400aea9a2e5f0f876a588df5546e8742d1d87008f000000000000000000";
    const BCR_PSBT_UR: &str = "ur:psbt/hdosjojkidjyzmadaenyaoaeaeaeaohdvsknclrejnpebncnrnmnjojofejzeojlkerdonspkpkkdkykfelokgprpyutkpaeaeaeaeaezmzmzmzmlslgaaditiwpihbkispkfgrkbdaslewdfycprtjsprsgksecdratkkhktikewdcaadaeaeaeaezmzmzmzmaojopkwtayaeaeaeaecmaebbtphhdnjstiambdassoloimwmlyhygdnlcatnbggtaevyykahaeaeaeaecmaebbaeplptoevwwtyakoonlourgofgvsjydpcaltaemyaeaeaeaeaeaeaeaeaebkgdcarh";

    #[test]
    fn matches_the_other_implementations_parts() {
        let psbt = hex::decode(PSBT_HEX).unwrap();
        let parts = encode("crypto-psbt", &psbt, 50).unwrap();
        assert_eq!(parts.len(), 14);
        for (ours, theirs) in parts.iter().zip(PSBT_PARTS) {
            assert_eq!(ours.to_ascii_lowercase(), theirs);
        }
        let bcr = hex::decode(BCR_PSBT_HEX).unwrap();
        let single = encode("psbt", &bcr, 1000).unwrap();
        assert_eq!(single, [BCR_PSBT_UR.to_ascii_uppercase()]);
    }

    #[test]
    fn reads_the_other_implementations_parts() {
        let psbt = hex::decode(PSBT_HEX).unwrap();
        let mut reader = FrameReader::new("crypto-psbt");
        // All chunks, reversed.
        let reversed: Vec<String> = PSBT_PARTS[..7]
            .iter()
            .rev()
            .map(|p| p.to_string())
            .collect();
        assert_eq!(read_all(&mut reader, &reversed), Some(psbt.clone()));
        // Chunks 2 and 5 lost, replaced by mixed parts.
        let lossy: Vec<String> = [0, 2, 3, 5, 6, 7, 8, 9]
            .iter()
            .map(|i| PSBT_PARTS[*i].to_ascii_uppercase())
            .collect();
        assert_eq!(read_all(&mut reader, &lossy), Some(psbt));
        // A reader of another type takes none of them.
        assert_eq!(
            FrameReader::new("psbt").read(PSBT_PARTS[0]),
            Read::NotAFrame
        );
        let bcr = hex::decode(BCR_PSBT_HEX).unwrap();
        assert_eq!(
            FrameReader::new("psbt").read(&BCR_PSBT_UR.to_ascii_uppercase()),
            Read::Complete(bcr)
        );
    }
}
