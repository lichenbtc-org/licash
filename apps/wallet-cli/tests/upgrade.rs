//! `licash-wallet upgrade` on a wallet file of the build before value notes
//! (schema 7), written once by that build
//! (`crates/licash-wallet/tests/fixtures/wallet-v7.sqlite`).

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::Value;

const FIXTURE: &[u8] =
    include_bytes!("../../../crates/licash-wallet/tests/fixtures/wallet-v7.sqlite");

fn wallet(file: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_licash-wallet"))
        .arg("--wallet")
        .arg(file)
        .args(args)
        .env("LICASH_WALLET_NO_COLLECT", "true")
        .env_remove("LICASH_WALLET_PROXY")
        .env_remove("LICASH_WALLET_TOR")
        .env_remove("LICASH_WALLET_LOG")
        .env_remove("RUST_LOG")
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn old_wallet() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet.sqlite");
    std::fs::write(&file, FIXTURE).unwrap();
    (dir, file)
}

#[test]
fn the_refusal_names_the_command_that_keeps_the_coins() {
    let (_dir, file) = old_wallet();
    let output = wallet(&file, &["balance"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("licash-wallet upgrade"),
        "{}",
        stderr(&output)
    );
    assert_eq!(std::fs::read(&file).unwrap(), FIXTURE);
}

#[test]
fn upgrade_tells_what_is_kept_and_given_up_and_changes_nothing() {
    let (dir, file) = old_wallet();
    let output = wallet(&file, &["upgrade"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let said = stdout(&output);
    assert!(
        said.contains("notes at http://hub.test (9): 348 sat"),
        "{said}"
    );
    assert!(said.contains("coins on Bitcoin (3): 100,000 sat"), "{said}");

    let output = wallet(&file, &["--json", "upgrade"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let json: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(json["summary"]["coins"]["total"], 100_000);
    assert_eq!(json["summary"]["notes"][0]["count"], 9);
    assert_eq!(json["summary"]["cold"]["count"], 1);

    assert_eq!(std::fs::read(&file).unwrap(), FIXTURE);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn giving_up_what_is_pending_asks_for_yes_and_yes_alone_is_refused() {
    let (dir, file) = old_wallet();
    let output = wallet(&file, &["upgrade", "--give-up-notes"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("--yes"), "{}", stderr(&output));
    assert!(stdout(&output).contains("Given up:"), "{}", stdout(&output));
    assert_eq!(std::fs::read(&file).unwrap(), FIXTURE);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    let output = wallet(&file, &["upgrade", "--yes"]);
    assert!(!output.status.success());
    assert_eq!(std::fs::read(&file).unwrap(), FIXTURE);
}

#[test]
fn the_wallet_is_read_again_once_its_notes_are_given_up() {
    let (dir, file) = old_wallet();
    let output = wallet(&file, &["upgrade", "--give-up-notes", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let aside = dir.path().join("wallet.sqlite.before-value-notes");
    let stamps: Vec<_> = std::fs::read_dir(&aside).unwrap().collect();
    assert_eq!(stamps.len(), 1);
    let copy = stamps[0].as_ref().unwrap().path().join("wallet.sqlite");
    assert!(copy.is_file());
    assert!(
        stdout(&output).contains(&copy.display().to_string()),
        "{}",
        stdout(&output)
    );

    let output = wallet(&file, &["upgrade"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("nothing to upgrade"),
        "{}",
        stdout(&output)
    );
    let output = wallet(&file, &["upgrade", "--give-up-notes", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("nothing to upgrade"),
        "{}",
        stdout(&output)
    );

    let output = wallet(&file, &["--json", "balance"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let balance: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(balance, serde_json::json!([]));
    let old = wallet(&copy, &["balance"]);
    assert!(
        stderr(&old).contains("licash-wallet upgrade"),
        "{}",
        stderr(&old)
    );
}
