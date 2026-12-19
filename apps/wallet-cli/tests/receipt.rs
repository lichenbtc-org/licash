#[allow(dead_code)]
mod support;

use std::{path::Path, process::Output};

use licash::address::Address;
use licash_api::SpendFee;
use licash_wallet::Msat;
use serde_json::Value;
use support::{wallet, Server};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn json(wallet_file: &Path, args: &[&str]) -> Value {
    let mut all = vec!["--json"];
    all.extend(args);
    serde_json::from_str(&ok(wallet(wallet_file, &all, None))).unwrap()
}

fn failed(output: Output, code: i32, says: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert!(stderr.contains(says), "{stderr:?} lacks {says:?}");
}

fn party(dir: &Path, name: &str, hub: &Server) -> (std::path::PathBuf, String) {
    let file = dir.join(name).join("wallet.sqlite");
    let created = json(&file, &["init"]);
    let address = created["address"].as_str().unwrap().to_owned();
    json(&file, &["hub", "add", &hub.url()]);
    (file, address)
}

fn funded(dir: &Path, name: &str, hub: &Server, sat: u64) -> (std::path::PathBuf, String) {
    let (file, at) = party(dir, name, hub);
    let to = Address::from_bytes(&hex::decode(&at).unwrap()).unwrap();
    let funds = serde_json::to_string(&hub.pay(&to, sat)).unwrap();
    ok(wallet(&file, &["receive", "-"], Some(&funds)));
    (file, at)
}

fn locked(wallet_file: &Path, id: &str) -> Value {
    let locks = json(wallet_file, &["history", "--kind", "locks"]);
    let lock = locks.as_array().unwrap().iter().find(|l| l["id"] == id);
    lock.expect("the lock is in the history").clone()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap()
}

#[test]
fn receipt_of_an_invoice_the_payee_issued_is_exported_once_accepted_and_verified_offline() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, _) = party(dir.path(), "bob", &hub);

    let description = "ab".repeat(32);
    let issued = json(
        &bob,
        &["receipt", "invoice", "10", "--description", &description],
    );
    let invoice = text(&issued, "invoice");
    assert_eq!(
        (issued["amount"].as_u64(), text(&issued, "description")),
        (Some(10), description.as_str())
    );

    let paid = json(&alice, &["receipt", "pay", invoice]);
    let id = text(&paid, "id");
    assert_eq!(
        (paid["state"].as_str(), paid["amount"].as_u64()),
        (Some("locked"), Some(10))
    );
    failed(
        wallet(&alice, &["receipt", "pay", invoice], None),
        1,
        "already attempted",
    );
    failed(
        wallet(&alice, &["receipt", "export", id], None),
        1,
        "no receipt yet",
    );

    failed(
        wallet(&bob, &["receipt", "accept", id], None),
        2,
        "--invoice",
    );
    let wrong = json(&bob, &["receipt", "invoice", "10"]);
    failed(
        wallet(
            &bob,
            &[
                "receipt",
                "accept",
                id,
                "--invoice",
                text(&wrong, "invoice"),
            ],
            None,
        ),
        1,
        "",
    );
    let accepted = json(&bob, &["receipt", "accept", id, "--invoice", invoice]);
    assert_eq!(
        (text(&accepted, "id"), accepted["amount"].as_u64()),
        (id, Some(10))
    );

    json(&alice, &["resume"]);
    let exported = json(&alice, &["receipt", "export", id]);
    let signature = text(&exported, "signature");
    let lock = locked(&alice, id);
    assert_eq!(
        (lock["state"].as_str(), lock["preimage"].as_str()),
        (Some("paid"), Some(&signature[64..]))
    );
    let plain = ok(wallet(&alice, &["receipt", "export", id], None));
    assert_eq!(plain.trim(), signature);

    let verified = json(
        &dir.path().join("nobody.sqlite"),
        &["receipt", "verify", signature, "--invoice", invoice],
    );
    assert_eq!(verified["valid"], true);
    let other = text(&wrong, "invoice");
    failed(
        wallet(
            dir.path(),
            &["receipt", "verify", signature, "--invoice", other],
            None,
        ),
        1,
        "not the invoice's signature",
    );
    failed(
        wallet(
            dir.path(),
            &["receipt", "verify", signature, "--invoice", "abcd"],
            None,
        ),
        1,
        "not an invoice",
    );
}

#[test]
fn receipt_of_an_order_sent_to_an_address_names_its_lock() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, bob_at) = party(dir.path(), "bob", &hub);

    let sent = json(
        &alice,
        &[
            "receipt",
            "send",
            &bob_at,
            "10",
            "--description",
            &"01".repeat(32),
        ],
    );
    let (id, order) = (text(&sent, "id"), text(&sent, "order"));
    assert_eq!(sent["state"], "locked");

    failed(
        wallet(
            &bob,
            &["receipt", "accept", id, "--order", &"00".repeat(5)],
            None,
        ),
        1,
        "not an order",
    );
    failed(
        wallet(
            &bob,
            &[
                "receipt",
                "accept",
                id,
                "--order",
                order,
                "--invoice",
                order,
            ],
            None,
        ),
        2,
        "cannot be used with",
    );
    let accepted = json(&bob, &["receipt", "accept", id, "--order", order]);
    assert_eq!(
        (text(&accepted, "id"), accepted["amount"].as_u64()),
        (id, Some(10))
    );

    json(&alice, &["resume"]);
    let signature = text(&json(&alice, &["receipt", "export", id]), "signature").to_owned();
    let lock = locked(&alice, id);
    assert_eq!(lock["state"], "paid");
    assert_eq!(lock["preimage"], Value::Null);

    let verified = json(
        dir.path(),
        &[
            "receipt", "verify", &signature, "--order", order, "--lock", id,
        ],
    );
    assert_eq!(
        (verified["valid"].as_bool(), text(&verified, "lock")),
        (Some(true), id)
    );
    failed(
        wallet(
            dir.path(),
            &[
                "receipt",
                "verify",
                &signature,
                "--order",
                order,
                "--lock",
                &"11".repeat(32),
            ],
            None,
        ),
        1,
        "not the order's signature for this lock",
    );
    failed(
        wallet(
            dir.path(),
            &["receipt", "verify", &signature, "--order", order],
            None,
        ),
        2,
        "--lock",
    );
}
