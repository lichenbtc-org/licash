//! A hub's backups: sealed objects of one size that wallets keep at it for
//! a time, each written once under an id of its own and paid for by a
//! spend, so that the hub holds what a wallet needs to restore without
//! learning whose it is or what it says.
//!
//! | Path | Body | Answer |
//! |------|------|--------|
//! | `POST /v1/backups/{id}` | [`Put`] | [`Kept`] |
//! | `GET /v1/backups/{id}` | none | [`Stored`] |
//!
//! The id is 32 bytes, in lowercase hex in the path: the wallet makes it
//! up, as it does the object, which it seals under keys the hub does not
//! know. Every object is [`OBJECT`] bytes whatever it holds, so that none
//! tells by its size what it is or whose. Reads are public: anyone with
//! the id may read the object, which only its owner can open.
//!
//! A write is a POST, not a PUT: wallets' transports only get and post
//! JSON. It pays [`Terms::price`] by a spend, beyond the fee the spend
//! itself owes ([`Payment::Spend`]), and keeps the object for
//! [`Terms::kept_for`]. The hub records that a spend paid, not which
//! object it paid for, so that its store links none to the other. Writing
//! the same object again with a fresh spend renews it; the same spend and
//! object again, as when an answer was lost, gets the same answer.
//!
//! Refusals are [`crate::Problem`]s: [`crate::Code::Invalid`] (400) for an
//! object of another size, [`crate::Code::Unpaid`] (402) for a spend that
//! pays less than the price, [`crate::Code::Taken`] (409) for an id that
//! holds another object, or holds none while the spend paid already, and
//! [`crate::Code::Full`] (507) for a hub holding all it keeps. A read of an
//! id holding nothing, or nothing now, is [`crate::Code::UnknownObject`]
//! (404). A hub keeping none answers [`crate::Info::backups`] without
//! terms, and these paths not at all.

use licash::amount::Msat;
use serde::{Deserialize, Serialize};

use crate::{Hex, Problem, Release};

pub const BACKUPS: &str = "/v1/backups";

/// The route of an object, as a hub registers it.
pub const BACKUP: &str = "/v1/backups/{id}";

/// The bytes of every object, fixed for good: a hub refuses another size,
/// and a wallet rewriting an object sends the same bytes again, so another
/// size is another path.
pub const OBJECT: usize = 32 * 1024;

/// What a hub asks for an object by default: 2 sat.
pub const DEFAULT_PRICE: Msat = Msat::sats(2);

/// How long a hub keeps an object by default, in seconds: 90 days.
pub const DEFAULT_KEPT_FOR: i64 = 90 * 24 * 60 * 60;

/// What a hub asks to keep an object, as its [`crate::Info::backups`]
/// tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    /// What a write pays the hub beyond the fee the spend itself owes
    /// (the rule of a contract setup's payment).
    #[serde(rename = "price_msat")]
    pub price: Msat,
    /// How long it keeps an object, in seconds, from its write or renewal.
    #[serde(rename = "kept_for_secs")]
    pub kept_for: i64,
}

impl Default for Terms {
    /// [`DEFAULT_PRICE`], kept for [`DEFAULT_KEPT_FOR`].
    fn default() -> Self {
        Self {
            price: DEFAULT_PRICE,
            kept_for: DEFAULT_KEPT_FOR,
        }
    }
}

/// How a write is paid for. Externally tagged, so that a provider apart
/// from hubs may take another way to pay without changing ids, objects or
/// reads.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Payment {
    /// A spend at the hub that serves the write, released by it.
    Spend(Release),
}

/// Write `object` under the id of the path, paid by `payment`: [`OBJECT`]
/// bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Put {
    pub payment: Payment,
    pub object: Hex,
}

/// The object is kept, until `kept_until` in unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub kept_until: i64,
}

/// An object kept, and until when, in unix seconds.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stored {
    pub object: Hex,
    pub kept_until: i64,
}

/// The path of the object `id`.
pub fn path(id: &[u8; 32]) -> String {
    format!("{BACKUPS}/{}", hex::encode(id))
}

/// The id a path names, as [`path`] writes it.
pub fn id(text: &str) -> Result<[u8; 32], Problem> {
    let bytes = hex::decode(text).map_err(|e| Problem::invalid(format!("id: {e}")))?;
    Hex(bytes).array("id")
}

impl Put {
    /// The object, if it is [`OBJECT`] bytes.
    pub fn object(&self) -> Result<&[u8], Problem> {
        match self.object.0.len() == OBJECT {
            true => Ok(&self.object.0),
            false => Err(Problem::invalid(format!(
                "an object is {OBJECT} bytes, not {}",
                self.object.0.len()
            ))),
        }
    }
}
