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

fn code_of(wallet_file: &Path) -> String {
    text(&json(wallet_file, &["receive"]), "code").to_owned()
}

fn locks(wallet_file: &Path) -> usize {
    json(wallet_file, &["history", "--kind", "locks"])
        .as_array()
        .unwrap()
        .len()
}

fn item<'a>(items: &'a Value, id: &str) -> &'a Value {
    let found = items.as_array().unwrap().iter().find(|i| i["id"] == id);
    found.expect("the receipt is listed")
}

fn flipped(proof: &str) -> String {
    let (head, tail) = proof.split_at("licash-proof:".len());
    let digit = if tail.starts_with('0') { "1" } else { "0" };
    format!("{head}{digit}{}", &tail[1..])
}

#[test]
fn a_shareable_invoice_is_paid_by_the_ordinary_pay_accepted_by_id_and_proved_offline() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, _) = party(dir.path(), "bob", &hub);

    let issued = json(&bob, &["receipt", "invoice", "10", "--text", "two coffees"]);
    let invoice = text(&issued, "text");
    assert!(invoice.starts_with("licash-receipt:"), "{invoice}");
    assert_eq!(text(&issued, "description"), "two coffees");
    let plain = ok(wallet(
        &bob,
        &["receipt", "invoice", "10", "--memo", "x"],
        None,
    ));
    assert!(plain.starts_with("licash-receipt:"), "{plain}");
    failed(
        wallet(
            &bob,
            &[
                "receipt",
                "invoice",
                "10",
                "--text",
                "x",
                "--description",
                &"00".repeat(32),
            ],
            None,
        ),
        2,
        "cannot be used with",
    );

    failed(
        wallet(&alice, &["pay", invoice, "11"], None),
        1,
        "names its amount",
    );
    failed(
        wallet(&alice, &["pay", invoice, "--max-fee", "0"], None),
        1,
        "--max-fee",
    );
    assert_eq!(locks(&alice), 0);

    let paid = json(&alice, &["pay", invoice]);
    let id = text(&paid, "id").to_owned();
    assert_eq!(paid["delivered"], true);
    assert!(text(&paid, "text").contains(&id));
    assert_eq!(locks(&alice), 1);
    failed(wallet(&alice, &["pay", invoice], None), 1, "");
    failed(wallet(&alice, &["receipt", "pay", invoice], None), 1, "");
    assert_eq!(locks(&alice), 1);

    let mine = json(&alice, &["receipt", "list", "--offline"]);
    let sent = item(&mine, &id);
    assert_eq!(
        (
            sent["incoming"].as_bool(),
            sent["state"].as_str(),
            sent["amount_msat"].as_u64()
        ),
        (Some(false), Some("pending"), Some(10_000))
    );
    assert_eq!(sent["delivered"], true);
    let synced = json(&alice, &["receipt", "list"]);
    assert_eq!(item(&synced, &id)["delivered"], true);
    failed(
        wallet(&alice, &["receipt", "export", &id, "--proof"], None),
        1,
        "no receipt yet",
    );

    let waiting = json(&bob, &["receipt", "list"]);
    let offer = item(&waiting, &id);
    assert_eq!(
        (offer["incoming"].as_bool(), offer["description"].as_str()),
        (Some(true), Some("two coffees"))
    );
    failed(
        wallet(
            &bob,
            &["receipt", "accept", &"ab".repeat(32), "--discovered"],
            None,
        ),
        1,
        "no offer",
    );
    let accepted = json(&bob, &["receipt", "accept", &id, "--discovered"]);
    assert_eq!(
        (text(&accepted, "id"), accepted["amount"].as_u64()),
        (id.as_str(), Some(10))
    );
    let settled = json(&bob, &["receipt", "list", "--offline"]);
    assert_eq!(item(&settled, &id)["state"], "paid");

    json(&alice, &["resume"]);
    let proof = text(
        &json(&alice, &["receipt", "export", &id, "--proof"]),
        "proof",
    )
    .to_owned();
    assert_eq!(
        ok(wallet(&alice, &["receipt", "export", &id, "--proof"], None)).trim(),
        proof
    );
    let signature = text(&json(&alice, &["receipt", "export", &id]), "signature").to_owned();
    assert!(proof.starts_with(&format!("licash-proof:{signature}:licash-receipt:")));
    let listed = json(&alice, &["receipt", "list", "--offline"]);
    assert_eq!(item(&listed, &id)["receipt"], proof.as_str());

    let nowhere = dir.path().join("nobody.sqlite");
    let verified = json(&nowhere, &["receipt", "verify", &proof]);
    assert_eq!(
        (
            verified["valid"].as_bool(),
            verified["amount_msat"].as_u64(),
            text(&verified, "description"),
            text(&verified, "attribution"),
        ),
        (Some(true), Some(10_000), "two coffees", "invoice")
    );
    let file = dir.path().join("proof.txt");
    std::fs::write(&file, format!("{proof}\n")).unwrap();
    let from_file = format!("@{}", file.display());
    assert_eq!(
        json(&nowhere, &["receipt", "verify", &from_file])["valid"],
        true
    );
    failed(
        wallet(dir.path(), &["receipt", "verify", &flipped(&proof)], None),
        1,
        "not a valid proof",
    );
    failed(
        wallet(dir.path(), &["receipt", "verify", &signature], None),
        1,
        "licash-proof:",
    );
}

#[test]
fn a_static_code_is_paid_for_a_shareable_order_accepted_when_pasted_and_proved_offline() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, _) = party(dir.path(), "bob", &hub);
    let code = code_of(&bob);

    failed(
        wallet(
            &alice,
            &[
                "receipt",
                "send",
                &code,
                "10",
                "--text",
                "tea",
                "--max-fee",
                "0",
            ],
            None,
        ),
        1,
        "--max-fee",
    );
    failed(
        wallet(&alice, &["pay", &code, "10", "--text", "tea"], None),
        2,
        "--require-receipt",
    );
    assert_eq!(locks(&alice), 0);

    let sent = json(&alice, &["receipt", "send", &code, "10", "--text", "tea"]);
    let id = text(&sent, "id").to_owned();
    let offer = text(&sent, "text").to_owned();
    assert_eq!(sent["delivered"], true);
    assert_eq!(locks(&alice), 1);

    failed(
        wallet(&bob, &["receipt", "accept", &id, "--offer", &offer], None),
        2,
        "cannot be used with",
    );
    failed(
        wallet(
            &bob,
            &["receipt", "accept", "--offer", "licash-receipt:{}"],
            None,
        ),
        1,
        "",
    );
    let accepted = json(&bob, &["receipt", "accept", "--offer", &offer]);
    assert_eq!(
        (text(&accepted, "id"), accepted["amount"].as_u64()),
        (id.as_str(), Some(10))
    );

    json(&alice, &["resume"]);
    let proof = text(
        &json(&alice, &["receipt", "export", &id, "--proof"]),
        "proof",
    )
    .to_owned();
    let verified = json(dir.path(), &["receipt", "verify", &proof]);
    assert_eq!(
        (
            verified["valid"].as_bool(),
            text(&verified, "attribution"),
            text(&verified, "id"),
            text(&verified, "description"),
        ),
        (Some(true), "offer", id.as_str(), "tea")
    );
    let other = proof.replace(&id, &"ab".repeat(32));
    failed(
        wallet(dir.path(), &["receipt", "verify", &other], None),
        1,
        "",
    );
}

#[test]
fn require_receipt_pays_a_licash_code_for_a_receipt_and_nothing_else() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, _) = party(dir.path(), "bob", &hub);
    let code = code_of(&bob);

    failed(
        wallet(&alice, &["pay", &code, "--require-receipt"], None),
        1,
        "AMOUNT",
    );
    failed(
        wallet(
            &alice,
            &["pay", &code, "10", "--require-receipt", "--max-fee", "0"],
            None,
        ),
        1,
        "--max-fee",
    );
    failed(
        wallet(
            &alice,
            &[
                "pay",
                "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq",
                "10",
                "--require-receipt",
            ],
            None,
        ),
        1,
        "",
    );
    assert_eq!(locks(&alice), 0);

    let sent = json(
        &alice,
        &["pay", &code, "10", "--require-receipt", "--text", "tea"],
    );
    let id = text(&sent, "id");
    let accepted = json(&bob, &["receipt", "accept", id, "--discovered"]);
    assert_eq!(text(&accepted, "id"), id);
    assert_eq!(locks(&alice), 1);
}

#[test]
fn legacy_receipts_take_no_fee_options() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (_, bob_at) = party(dir.path(), "bob", &hub);

    failed(
        wallet(
            &alice,
            &["receipt", "send", &bob_at, "10", "--max-fee", "5"],
            None,
        ),
        1,
        "--max-fee",
    );
    assert_eq!(locks(&alice), 0);
    failed(
        wallet(
            &alice,
            &["receipt", "list", "--offline", "--hub", "x"],
            None,
        ),
        2,
        "unexpected argument",
    );
}

#[test]
fn a_receipt_payment_takes_only_the_options_that_mean_something_for_it() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, _) = party(dir.path(), "bob", &hub);
    let code = code_of(&bob);
    let invoice = json(&bob, &["receipt", "invoice", "10", "--text", "tea"]);
    let invoice = text(&invoice, "text");
    let url = hub.url();
    let out = dir.path().join("payment.json");
    let out = out.to_str().unwrap();

    let static_with = |extra: &[&str]| {
        let mut args = vec![
            "pay",
            code.as_str(),
            "10",
            "--require-receipt",
            "--text",
            "tea",
        ];
        args.extend(extra);
        wallet(&alice, &args, None)
    };
    for (extra, says) in [
        (&["--via", "http://nowhere.invalid"][..], "--via"),
        (&["--out", out], "--out"),
        (&["--no-keep"], "--no-keep"),
        (&["--note", "hi"], "--note"),
        (&["--share-code"], "--share-code"),
        (
            &["--from", &url, "--via", "http://nowhere.invalid"],
            "--via",
        ),
        (&["--from", &url, "--note", "hi"], "--note"),
        (&["--from", &url, "--no-keep"], "--no-keep"),
    ] {
        failed(static_with(extra), 1, says);
    }

    let invoice_with = |extra: &[&str]| {
        let mut args = vec!["pay", invoice];
        args.extend(extra);
        wallet(&alice, &args, None)
    };
    for (extra, says) in [
        (&["--from", &url][..], "--from"),
        (&["--via", "http://nowhere.invalid"], "--via"),
        (&["--out", out], "--out"),
        (&["--no-keep"], "--no-keep"),
        (&["--note", "hi"], "--note"),
        (&["--require-receipt", "--text", "tea"], "--text"),
    ] {
        failed(invoice_with(extra), 1, says);
    }
    failed(
        wallet(&alice, &["pay", invoice, "--text", "tea"], None),
        2,
        "--require-receipt",
    );
    assert_eq!(locks(&alice), 0);

    let sent = json(
        &alice,
        &[
            "pay",
            &code,
            "10",
            "--require-receipt",
            "--text",
            "tea",
            "--from",
            &url,
        ],
    );
    assert_eq!(sent["delivered"], true);
    assert_eq!(locks(&alice), 1);
}

#[test]
fn a_one_time_invoice_is_listed_open_then_paid_and_accepted_when_discovered() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = funded(dir.path(), "alice", &hub, 64);
    let (bob, bob_at) = party(dir.path(), "bob", &hub);

    assert_eq!(
        ok(wallet(&bob, &["receipt", "invoices"], None)).trim(),
        "no invoices"
    );
    failed(
        wallet(&bob, &["receipt", "invoice", "10", "--one-time"], None),
        2,
        "--text",
    );

    let legacy = json(&bob, &["receipt", "invoice", "10"]);
    assert!(legacy.get("text").is_none() && legacy.get("one_time").is_none());
    let once = json(
        &bob,
        &["receipt", "invoice", "10", "--text", "tea", "--one-time"],
    );
    let invoice = text(&once, "text");
    assert_eq!(once["one_time"], true);
    let body: Value =
        serde_json::from_str(invoice.strip_prefix("licash-receipt:").unwrap()).unwrap();
    assert!(!body["data"].as_str().unwrap().contains(&bob_at));

    let open = json(&bob, &["receipt", "invoices"]);
    let [tea, hex_only] = open.as_array().unwrap().as_slice() else {
        panic!("{open}");
    };
    assert_eq!(
        (
            tea["state"].as_str(),
            tea["text"].as_str(),
            tea["one_time"].as_bool()
        ),
        (Some("open"), Some(invoice), Some(true))
    );
    assert_eq!(
        (
            hex_only["state"].as_str(),
            hex_only["text"].is_null(),
            hex_only["one_time"].as_bool()
        ),
        (Some("open"), true, Some(false))
    );
    let line = ok(wallet(&bob, &["receipt", "invoices"], None));
    assert!(
        line.lines()
            .next()
            .unwrap()
            .starts_with("open  10 sat  tea  ")
            && line.contains("one-time"),
        "{line}"
    );

    let paid = json(&alice, &["pay", invoice]);
    let id = text(&paid, "id").to_owned();
    let waiting = json(&bob, &["receipt", "list"]);
    assert_eq!(item(&waiting, &id)["description"], "tea");
    let accepted = json(&bob, &["receipt", "accept", &id, "--discovered"]);
    assert_eq!(accepted["amount"].as_u64(), Some(10));

    let settled = json(&bob, &["receipt", "invoices"]);
    assert_eq!(
        (settled[0]["state"].as_str(), settled[0]["paid"].as_str()),
        (Some("paid"), Some(id.as_str()))
    );
    assert!(ok(wallet(&bob, &["receipt", "invoices"], None)).starts_with("paid  10 sat  tea"));
    assert_eq!(settled[1]["state"], "open");
}

#[test]
fn compact_receipt_and_proof_texts_are_routed_like_the_legacy_ones() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", &hub);

    for offer in [
        "licashreceipt1qq",
        "TLICASHRECEIPT1QQ",
        "licash:licashreceipt1qq",
        "LICASH:tlicashreceipt1qq",
    ] {
        failed(
            wallet(&alice, &["pay", offer, "5"], None),
            1,
            "the invoice names its amount",
        );
        failed(
            wallet(&alice, &["pay", offer, "--from", &hub.url()], None),
            1,
            "a shareable invoice names the hub",
        );
        failed(
            wallet(
                &alice,
                &["receipt", "pay", offer, "--hub", &hub.url()],
                None,
            ),
            1,
            "a shareable invoice names the hub",
        );
    }

    for proof in [
        "licashproof1qq",
        "LICASHPROOF1QQ",
        "tlicashproof1qq",
        "licash:licashproof1qq",
        "LICASH:TLICASHPROOF1QQ",
    ] {
        failed(
            wallet(dir.path(), &["receipt", "verify", proof], None),
            1,
            "not a valid proof",
        );
    }
}
