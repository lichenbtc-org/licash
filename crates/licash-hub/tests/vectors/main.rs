//! The test vectors of `docs/spec/vectors/` for this crate: one module per
//! file, each one test that builds the whole file and ends with
//! `File::check`. See the README there.

mod discovery;
#[path = "../../../licash/tests/vectors/harness.rs"]
mod harness;
mod hub_api;
