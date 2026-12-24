//! `chain-verify`, run as the hub runs it, on receipts of one batch made with
//! each SP1 SDK, so that either build takes the other's. Nothing is proven.
//!
//! The files in `fixtures/`, by SHA-256. A receipt is what `<host>
//! chain-prove chain_batch_1.bin <work-dir> <program>` keeps as
//! `<work-dir>/receipt`, `<program>` the chain program [`CHAIN_PROGRAM`].
//!
//! - `chain_batch_1.bin`
//!   `5ccc78dc595ec6059d19230668e41379d955e44c98a4d856a015148f1b98efaf`
//! - `chain_batch_2.bin`, the batch after it
//!   `16790fbe0f6ba8018eda45c87f7ef835244b465d8f8c268835ce80b161798daf`
//! - `chain_batch_1_receipt_sp1_6_10_0.bin`, `<host>` being `licash-sp1`
//!   with SP1 6.10.0
//!   `736fd29384a12e9edbd1b37964a01f590f6c8c5c167bb1c7135d5c560015cb21`
//! - `chain_batch_1_receipt_sp1_pr_3086.bin`, `<host>` being a BLS12-381
//!   build with SP1's pull request succinctlabs/sp1#3086 at 3549a273, of
//!   this host with its refusal of `chain-prove` (since lifted) removed
//!   `d777adb2bced452f7be68f12163c4dcbbc0dbfd7ef425a1690dee90c666f3f81`

use std::path::Path;
use std::process::Command;

#[cfg(feature = "prove-bn254")]
const HOST: &str = env!("CARGO_BIN_EXE_licash-sp1");
#[cfg(feature = "prove-bls12-381")]
const HOST: &str = env!("CARGO_BIN_EXE_licash-sp1-bls12-381");

const CHAIN_PROGRAM: &str = "51c887113f7e70209542e502ab5a780e93517422e65d7a46ebde4f4476e0b51d";

/// `chain-verify` of `batch` in `fixtures/` with `receipt`: its error, if any.
fn chain_verify(batch: &str, receipt: &Path) -> Result<(), String> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let share = tempfile::tempdir().unwrap();
    let out = Command::new(HOST)
        .env("LICASH_SP1_SHARE", share.path())
        .arg("chain-verify")
        .args([&fixtures.join(batch), &fixtures.join(receipt)])
        .arg(CHAIN_PROGRAM)
        .output()
        .unwrap();
    match out.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
    }
}

/// `receipt` of the first batch: taken for it, not for the next, and not with
/// a byte changed.
fn taken_for_its_own_batch_unchanged(receipt: &str) {
    chain_verify("chain_batch_1.bin", receipt.as_ref()).unwrap();

    let e = chain_verify("chain_batch_2.bin", receipt.as_ref()).unwrap_err();
    assert!(e.contains("journal is not the library's"), "{e}");

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut bytes = std::fs::read(fixtures.join(receipt)).unwrap();
    // Inside the proof, past what names the batch.
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    let dir = tempfile::tempdir().unwrap();
    let changed = dir.path().join(receipt);
    std::fs::write(&changed, bytes).unwrap();
    let e = chain_verify("chain_batch_1.bin", &changed).unwrap_err();
    assert!(e.contains("does not verify"), "{e}");
}

#[test]
fn a_receipt_made_with_sp1_6_10_0_is_taken_for_its_own_batch_unchanged() {
    taken_for_its_own_batch_unchanged("chain_batch_1_receipt_sp1_6_10_0.bin");
}

#[test]
fn a_receipt_made_with_sp1_pr_3086_is_taken_for_its_own_batch_unchanged() {
    taken_for_its_own_batch_unchanged("chain_batch_1_receipt_sp1_pr_3086.bin");
}
