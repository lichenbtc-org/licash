//! The Hub's statement program (`licash_hp::check`): "the claim the
//! holder's publication carries is owed at most the response's `b′`". Its
//! input, read raw: `HubInput::to_bytes`. Its journal, committed as its
//! public values (`licash_statement::Contract::journal`), fixed at the
//! contract's opening: `c ‖ H("licash/hp/word" ‖ Base digest) ‖ H(O_D ‖
//! checkpoint ‖ W)`.
#![no_main]
sp1_zkvm::entrypoint!(main);

use licash_hp::{check_with, HubInput, Program};
use sha2::{Digest, Sha256};

/// The id of the chain program whose compressed proofs the statement of a
/// chained contract verifies (its verifying key's eight words, each
/// little-endian): compiled in, and kept in this directory so that a build
/// from the same commit has the same one (`sp1/build-guest.sh chain` fails
/// if the chain it builds is another).
const CHAIN_ID: &str = include_str!("../chain.id");

/// What the program halts with, unprovable both (SP1's Groth16 binds an
/// exit code of 0): an input it can't decode, and an input it read of which
/// the statement doesn't hold. The host tells a program built before a
/// change of format by the first (`licash-sp1 hp-reads`).
const UNREAD: u8 = 2;
const REFUSED: u8 = 4;

fn chain_id() -> [u8; 32] {
    let hex = CHAIN_ID.trim();
    core::array::from_fn(|i| {
        u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("the chain program's id")
    })
}

/// A program's id as `verify_sp1_proof` takes it: its eight words.
fn words(id: &[u8; 32]) -> [u32; 8] {
    core::array::from_fn(|i| u32::from_le_bytes(id[4 * i..4 * i + 4].try_into().unwrap()))
}

pub fn main() {
    let bytes = sp1_zkvm::io::read_vec();
    let Ok(input) = HubInput::from_bytes(&bytes) else {
        sp1_zkvm::syscalls::syscall_halt(UNREAD)
    };
    // A chained contract's statement verifies a compressed proof of the
    // chain program (deferred: SP1 checks it when this is proven); no
    // other contract has one.
    let verify = |id: &[u8; 32], journal: &[u8]| {
        let digest: [u8; 32] = Sha256::digest(journal).into();
        sp1_zkvm::lib::verify::verify_sp1_proof(&words(id), &digest);
    };
    let program = input.chain.as_ref().map(|_| Program {
        id: chain_id(),
        verify: &verify,
    });
    let Ok(journal) = check_with(&input, program.as_ref(), &mut |_| {}) else {
        sp1_zkvm::syscalls::syscall_halt(REFUSED)
    };
    sp1_zkvm::io::commit_slice(&journal);
}
