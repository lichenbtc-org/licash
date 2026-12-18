//! Mailboxes: a wallet's key on Nostr, to which payers send the payments
//! they make it, as gift wraps (NIP-59) of rumors of Licash's own kind
//! [`PAYMENT`], not NIP-17's private messages: a rumor holding the payment,
//! sealed by a key of the payer's own for that message and gift wrapped to
//! the mailbox. Relays see only that something is addressed to the
//! mailbox, at a time up to two days off; its payee alone opens it.
//!
//! Nothing says a payment arrived: a payer sends it again until its payee
//! has it, or hands it over otherwise, and the payee takes each once.
//!
//! A bearer drop is the same gift wrap around a rumor of kind [`DROP`]
//! holding a bearer note, addressed to a one-off key whose secret travels
//! in a QR code beside where to look: relays see mail to a key.
//!
//! The protocol, on the `nostr` crate alone, is in its `envelope` module,
//! exported here; the relays' side, with the `relays` feature.

mod envelope;
#[cfg(feature = "relays")]
mod relays;

pub use envelope::{
    drop_filter, drop_keys, filter, keep_newest, open, open_drop, size, too_large, upcoming, wrap,
    wrap_drop, Mail, Paging, COMMON_MAX_EVENT, DROP, DROP_KEPT, KEEP, LOOKED_BACK, MAX_DROPS,
    MAX_HELD, MAX_MAIL, MAX_PAGES, MAX_WRAP, PAYMENT, POW,
};
#[cfg(feature = "relays")]
pub use relays::{fetch, fetch_drop, send, send_drop, Mailbox};
