//! The chain program: a batch of the hub's header chain. Its input, read
//! raw: `licash_chain::Batch::to_bytes`. Its journal, committed as its
//! public values: `licash_chain::Journal`, which names this program's own
//! id (the batch's, given in its input, which the statements that verify
//! its proofs check is theirs).
//!
//! A batch that resumes a chain verifies the compressed proof of the
//! journal it extends, of this same program (`verify_sp1_proof`, deferred:
//! SP1 checks it when the batch is proven), so no chain is taken on trust.
#![no_main]
sp1_zkvm::entrypoint!(main);

use licash_chain::{extend, Batch};
use sha2::{Digest, Sha256};

/// A program's id as `verify_sp1_proof` takes it: its verifying key's
/// eight words, each little-endian in the id's bytes.
fn words(id: &[u8; 32]) -> [u32; 8] {
    core::array::from_fn(|i| u32::from_le_bytes(id[4 * i..4 * i + 4].try_into().unwrap()))
}

/// What the program halts with, unprovable both: a batch it can't decode,
/// and one that doesn't extend the chain (as `sp1/hp-guest`).
const UNREAD: u8 = 2;
const REFUSED: u8 = 4;

pub fn main() {
    let bytes = sp1_zkvm::io::read_vec();
    let Ok(batch) = Batch::from_bytes(&bytes) else {
        sp1_zkvm::syscalls::syscall_halt(UNREAD)
    };
    let verify = |id: &[u8; 32], journal: &[u8]| {
        let digest: [u8; 32] = Sha256::digest(journal).into();
        sp1_zkvm::lib::verify::verify_sp1_proof(&words(id), &digest);
    };
    let Ok(journal) = extend(&batch, &verify) else {
        sp1_zkvm::syscalls::syscall_halt(REFUSED)
    };
    sp1_zkvm::io::commit_slice(&journal.to_bytes());
}
