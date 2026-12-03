//! A Licash observatory: the hubs and swap providers of one network, found
//! on Nostr, probed over Tor, measured by moving a small balance between
//! them within a monthly budget, and shown on a web page anyone can read.
//!
//! - [`observer`] finds services and probes them, without money.
//! - [`mover`] moves the observatory's balance between them, as often as
//!   [`budget`] allows, and measures each move.
//! - [`view`] computes what is shown from the records in [`store`];
//!   [`market`] prices each way value moves, now and over time, from the
//!   terms the services said; [`page`] writes it as HTML, and [`web`]
//!   serves it, and as JSON.

pub mod budget;
pub mod format;
pub mod market;
pub mod mover;
pub mod observer;
pub mod page;
pub mod probe;
pub mod store;
pub mod terms;
pub mod view;
pub mod viz;
pub mod web;
