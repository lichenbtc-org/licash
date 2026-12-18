//! The test vectors of `docs/spec/vectors/` built from this crate: one module
//! per file, each one test that builds the whole file and ends with
//! `File::check`. See the README there.

mod delivery;
mod discovery;
#[allow(dead_code)]
#[path = "../../../../crates/licash/tests/vectors/harness.rs"]
mod harness;
