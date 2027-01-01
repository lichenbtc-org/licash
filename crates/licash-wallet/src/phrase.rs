//! The 12 recovery words of a wallet (docs/spec/16-codes.md, The words),
//! and what its keys come from: those words, or a seed alone.
//!
//! The wallet's file keeps its seed and the entropy of its words, which the
//! seed cannot give back. One without them has no words: a service's, or
//! one made before the words were 12.

use bip39::{Language, Mnemonic};
use licash::crypto::tagged_hash;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection};
use zeroize::Zeroizing;

use crate::Error;

/// Said when asked for the words of a wallet with none.
pub const NO_WORDS: &str = "this wallet has no recovery words: send what it holds to a new \
                            wallet, and until then keep a backup file";

/// The 12 recovery words of a wallet, and so its seed: never shown, logged
/// or kept but where its owner asked.
#[derive(Clone, PartialEq, Eq)]
pub struct Phrase(Zeroizing<[u8; 16]>);

impl Phrase {
    /// Of a new wallet, drawn at random.
    pub fn generate() -> Self {
        let mut entropy = Zeroizing::new([0; 16]);
        OsRng.fill_bytes(entropy.as_mut());
        Self(entropy)
    }

    /// The words that encode `entropy`.
    pub fn of_entropy(entropy: [u8; 16]) -> Self {
        Self(Zeroizing::new(entropy))
    }

    /// The words typed or pasted, separated by any whitespace.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let words = Zeroizing::new(text.split_whitespace().collect::<Vec<_>>().join(" "));
        match text.split_whitespace().count() {
            12 => {}
            24 => {
                return Err(Error::Invalid(
                    "not recovery words: they are 12. A wallet of 24 is from an older version, \
                     and only its backup file restores it"
                        .into(),
                ))
            }
            count => {
                return Err(Error::Invalid(format!(
                    "not recovery words: they are 12, not {count}"
                )))
            }
        }
        let words = Mnemonic::parse_in_normalized(Language::English, &words)
            .map_err(|e| Error::Invalid(format!("not recovery words: {e}")))?;
        let (entropy, _) = words.to_entropy_array();
        let entropy = Zeroizing::new(entropy);
        let twelve = entropy[..16].try_into().expect("12 words encode 16 bytes");
        Ok(Self::of_entropy(twelve))
    }

    /// The words, lowercase, a space between.
    pub fn words(&self) -> Zeroizing<String> {
        let words = Mnemonic::from_entropy_in(Language::English, self.0.as_slice())
            .expect("16 bytes are an entropy of BIP39");
        Zeroizing::new(words.to_string())
    }

    /// The seed every key of the wallet derives from.
    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(tagged_hash("licash/words/seed", &[self.0.as_slice()]))
    }
}

impl std::fmt::Debug for Phrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phrase")
    }
}

/// What a wallet's keys come from, for an application that keeps it itself
/// ([`crate::Wallet::create_without_seed`]) or moves it between files.
#[derive(Clone, PartialEq, Eq)]
pub enum Secret {
    /// The recovery words.
    Words(Phrase),
    /// A seed alone, of a wallet with no recovery words.
    Seed(Zeroizing<[u8; 32]>),
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

impl From<Phrase> for Secret {
    fn from(words: Phrase) -> Self {
        Self::Words(words)
    }
}

impl Secret {
    /// Of a wallet with no recovery words.
    pub fn of_seed(seed: &[u8; 32]) -> Self {
        Self::Seed(Zeroizing::new(*seed))
    }

    /// The seed every key of the wallet derives from.
    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        match self {
            Self::Words(words) => words.seed(),
            Self::Seed(seed) => seed.clone(),
        }
    }

    /// The recovery words: none of a seed alone.
    pub fn words(&self) -> Option<&Phrase> {
        match self {
            Self::Words(words) => Some(words),
            Self::Seed(_) => None,
        }
    }

    /// The 16 bytes of the words' entropy, or the 32 of the seed.
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Words(words) => words.0.as_slice(),
            Self::Seed(seed) => seed.as_slice(),
        }
    }

    /// What [`Secret::bytes`] wrote: none of any other length.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if let Ok(entropy) = bytes.try_into() {
            return Some(Phrase::of_entropy(entropy).into());
        }
        Some(Self::of_seed(bytes.try_into().ok()?))
    }

    /// What the wallet's file in `c` keeps, be it of this schema or one
    /// before: none if it does not hold its seed.
    pub fn in_file(c: &Connection) -> rusqlite::Result<Option<Self>> {
        let seed: Option<[u8; 32]> = c.query_row("SELECT seed FROM meta", [], |r| r.get(0))?;
        let Some(seed) = seed.map(Zeroizing::new) else {
            return Ok(None);
        };
        let entropy: Option<[u8; 16]> = if keeps_words(c)? {
            c.query_row("SELECT words FROM meta", [], |r| r.get(0))?
        } else {
            None
        };
        if let Some(words) = entropy.map(Phrase::of_entropy) {
            if words.seed() == seed {
                return Ok(Some(words.into()));
            }
            tracing::warn!("the words kept are not of the wallet's keys: none are shown");
        }
        Ok(Some(Self::of_seed(&seed)))
    }

    /// Put it in the wallet's file in `c`, of this schema, which must be of
    /// its keys: for a copy that is to open alone.
    pub fn put_in_file(&self, c: &Connection) -> rusqlite::Result<()> {
        c.execute(
            "UPDATE meta SET seed = ?1, words = ?2",
            params![self.seed().as_slice(), self.entropy()],
        )?;
        Ok(())
    }

    /// Take the seed and the words out of the wallet's file in `c`, be it of
    /// this schema or one before, their bytes overwritten: for an
    /// application that keeps them itself.
    pub fn blank_in_file(c: &Connection) -> rusqlite::Result<()> {
        c.pragma_update(None, "secure_delete", true)?;
        c.execute_batch(if keeps_words(c)? {
            "UPDATE meta SET seed = NULL, words = NULL"
        } else {
            "UPDATE meta SET seed = NULL"
        })
    }

    /// The entropy the wallet's file keeps beside the seed.
    pub(crate) fn entropy(&self) -> Option<&[u8; 16]> {
        self.words().map(|words| &*words.0)
    }
}

/// Whether the file is of a schema that keeps the words.
fn keeps_words(c: &Connection) -> rusqlite::Result<bool> {
    c.column_exists(None, "meta", "words")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_words_are_12_and_never_the_same() {
        let (a, b) = (Phrase::generate(), Phrase::generate());
        assert_eq!(a.words().split(' ').count(), 12);
        assert!(a != b);
        assert_eq!(Phrase::parse(&a.words()).unwrap(), a);
    }

    #[test]
    fn a_secret_comes_back_from_its_bytes_as_what_it_was() {
        for secret in [Phrase::generate().into(), Secret::of_seed(&[7; 32])] {
            assert_eq!(Secret::from_bytes(secret.bytes()).unwrap(), secret);
        }
        assert!(Secret::of_seed(&[7; 32]).words().is_none());
        assert!(Secret::from_bytes(&[7; 24]).is_none());
    }

    #[test]
    fn other_lengths_are_refused_and_24_told_to_be_of_an_older_version() {
        for (bytes, said) in [(20, "not 15"), (24, "not 18"), (32, "older version")] {
            let words = Mnemonic::from_entropy_in(Language::English, &vec![7; bytes])
                .unwrap()
                .to_string();
            let refused = Phrase::parse(&words).unwrap_err().to_string();
            assert!(refused.contains(said), "{refused}");
        }
        assert!(Phrase::parse("").is_err());
    }

    #[test]
    fn what_is_said_of_it_tells_nothing_of_it() {
        assert_eq!(format!("{:?}", Phrase::of_entropy([7; 16])), "Phrase");
        assert_eq!(format!("{:?}", Secret::of_seed(&[7; 32])), "Secret");
    }
}
