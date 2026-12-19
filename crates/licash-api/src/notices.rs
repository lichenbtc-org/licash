//! A hub's public feed of lock notices: for each point or signature lock it
//! admitted, at most one sealed message from its payer, which the payee of
//! the lock finds by trying to open each, so that it learns of a payment
//! made to it without the hub, or anyone, learning whom it pays.
//!
//! | Path | Body | Answer |
//! |------|------|--------|
//! | `POST /v1/lock/notices` | [`Notice`] | [`Posted`] |
//! | `GET /v1/lock/notices?after=` | [`Query`] | [`Page`] |
//!
//! A notice names no recipient: only its lock, a fresh ephemeral key and
//! [`SEALED`] bytes sealed under a secret the payer and the payee share, so
//! that every notice looks alike. The payer signs it with the owner key of
//! its lock's first input ([`Notice::digest`]), so that no one else posts
//! the one notice of a lock. Once kept, a notice is never changed, and
//! posted again as it was, it gets the same answer.
//!
//! The feed is public and read by whoever asks: [`MAX_ENTRIES`] entries
//! after the sequence number `after`, in the order kept, whose numbers only
//! grow.
//!
//! Refusals are [`crate::Problem`]s: [`crate::Code::Invalid`] for a notice
//! that does not verify, [`crate::Code::UnknownLock`] for a lock the hub
//! never admitted, [`crate::Code::Taken`] for a lock that has another
//! notice already.

use licash::{
    crypto::{tagged_hash, Point, Signature},
    spend::ProposalId,
};
use serde::{Deserialize, Serialize};

use crate::{Hex, Problem};

pub const PATH: &str = "/v1/lock/notices";

/// The bytes of every sealed message, fixed for good: a hub refuses another
/// size, so that none tells by its size what it says.
pub const SEALED: usize = 1536;

/// The most entries one [`Page`] holds.
pub const MAX_ENTRIES: usize = 32;

/// A message from the payer of the lock `id` to its payee.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// The lock's identifier, which is its proposal's.
    pub id: Hex,
    /// A fresh key, used for this notice only.
    pub ephemeral: Point,
    /// [`SEALED`] bytes.
    pub sealed: Hex,
    /// The payer's, by the owner key of the lock's first input, over
    /// [`Notice::digest`].
    pub signature: Signature,
}

impl Notice {
    /// What its payer signs: every field but the signature, under a domain
    /// of its own.
    pub fn digest(&self) -> [u8; 32] {
        let lengths = [self.id.0.len() as u64, self.sealed.0.len() as u64];
        tagged_hash(
            "licash/lock-notice/v1",
            &[
                &lengths[0].to_be_bytes(),
                &self.id.0,
                &self.ephemeral.0,
                &lengths[1].to_be_bytes(),
                &self.sealed.0,
            ],
        )
    }

    /// The lock it is of.
    pub fn lock(&self) -> Result<ProposalId, Problem> {
        Ok(ProposalId::from_bytes(self.id.array("id")?))
    }

    /// Its sealed message, if it is [`SEALED`] bytes.
    pub fn sealed(&self) -> Result<&[u8; SEALED], Problem> {
        self.sealed
            .0
            .as_slice()
            .try_into()
            .map_err(|_| Problem::invalid(format!("sealed must be {SEALED} bytes")))
    }
}

/// The notice was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Posted {}

/// The entries of the feed after `after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub after: u64,
}

/// The path of the entries of the feed after `after`.
pub fn feed(after: u64) -> String {
    format!("{PATH}?after={after}")
}

/// A notice kept, and its place in the feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    pub notice: Notice,
}

/// The entries of the feed after those asked, in the order kept: at most
/// [`MAX_ENTRIES`]. A page of fewer holds the last; read the next from the
/// last `seq`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub entries: Vec<Entry>,
}
