//! The test vectors of `docs/spec/vectors/`: one module per file, each one
//! test that builds the whole file and ends with `File::check`. See the
//! README there.

use licash::Error;

mod chain;
mod claim;
/// The framing the chapters share is crate-private: compiled again here so
/// that the vectors come from its own code.
#[allow(dead_code)]
#[path = "../../src/codec.rs"]
mod codec;
mod harness;
mod locks;
mod notes;
mod payments;
mod primitives;
mod proofs;
mod recovery;
