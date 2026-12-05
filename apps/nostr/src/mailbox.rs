//! Mailboxes: a wallet's key on Nostr, to which payers send the payments
//! they make it, as private messages are (NIP-17): a rumor of kind
//! [`PAYMENT`] holding the payment, sealed by a key of the payer's own for
//! that message and gift wrapped to the mailbox (NIP-59). Relays see only
//! that something is addressed to the mailbox, at a time up to two days
//! off; its payee alone opens it.
//!
//! Nothing says a payment arrived: a payer sends it again until its payee
//! has it, or hands it over otherwise, and the payee takes each once.
//!
//! The protocol, on the `nostr` crate alone, is in its `envelope` module,
//! exported here; the relays' side, with the `relays` feature.

mod envelope;
#[cfg(feature = "relays")]
mod relays;

pub use envelope::{
    filter, keep_newest, open, size, too_large, upcoming, wrap, Mail, Paging, COMMON_MAX_EVENT,
    KEEP, LOOKED_BACK, MAX_HELD, MAX_MAIL, MAX_PAGES, MAX_WRAP, PAYMENT, POW,
};
#[cfg(feature = "relays")]
pub use relays::{fetch, send, Mailbox};
