mod support;

use std::{path::Path, process::Output};

use licash::address::Address;
use licash_api::{Fee, SpendFee};
use licash_wallet::Msat;
use serde_json::Value;
use support::{bridge::Bridged, swaps::Swaps, wallet, Server};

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

/// A new wallet trusting `hub`, and its address.
fn party(dir: &Path, name: &str, hub: Option<&Server>) -> (std::path::PathBuf, String) {
    let file = dir.join(name).join("wallet.sqlite");
    let created = json(&file, &["init"]);
    let address = created["address"].as_str().unwrap().to_owned();
    if let Some(hub) = hub {
        let added = json(&file, &["hub", "add", &hub.url()]);
        assert_eq!(added["fees"]["spend"]["base_msat"], 1_000);
    }
    (file, address)
}

fn address(hex: &str) -> Address {
    Address::from_bytes(&hex::decode(hex).unwrap()).unwrap()
}

/// What `file` holds and has pending, in whole sat.
fn available(file: &Path) -> (u64, u64) {
    let (available, pending) = available_msat(file);
    assert!(
        available % 1_000 == 0 && pending % 1_000 == 0,
        "{available} {pending}"
    );
    (available / 1_000, pending / 1_000)
}

/// What `file` holds and has pending, in msat: the JSON says sat, with
/// decimals once fees leave a fraction of one.
fn available_msat(file: &Path) -> (u64, u64) {
    let balance = json(file, &["balance"]);
    let rows = balance.as_array().unwrap();
    let msat = |v: &Value| (v.as_f64().unwrap() * 1_000.0).round() as u64;
    rows.iter().fold((0, 0), |(a, p), row| {
        (a + msat(&row["available"]), p + msat(&row["pending"]))
    })
}

/// A contract at `hub` in the wallet `file`, its F buried, as
/// `open-contract` leaves one: its hub held to `fees`.
fn contract_at(file: &Path, hub: &str, fees: &Value) {
    let fees: licash_api::Fees = serde_json::from_value(fees.clone()).unwrap();
    licash_contracts::holder::seed_contract(file, hub, &fees).unwrap();
}

/// Whether the wallet `file` holds the holder's contracts: made with the
/// first contract, and by no reading of them.
fn holds_contracts(file: &Path) -> bool {
    let db = rusqlite::Connection::open(file).unwrap();
    let n: i64 = db
        .query_row(
            "SELECT count(*) FROM schema_versions WHERE component = 'contracts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    n > 0
}

#[test]
fn a_hub_charging_more_than_its_contracts_opened_under_is_paid_once_its_fees_are_approved() {
    let hub = Server::start(FEE);
    let url = hub.url();
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let (bob, bob_at) = party(dir.path(), "bob", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at(&alice)), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let charged = json(&alice, &["hub", "list"])[0]["fees"].clone();

    // No contract: no hub is held to anything, and nothing is made.
    let asked = json(&alice, &["hub", "fees", &url, "--yes"]);
    assert_eq!(asked["agreed"], Value::Null);
    assert_eq!(
        (&asked["raised"], &asked["approved"]),
        (&false.into(), &false.into())
    );
    assert_eq!(asked["charged"], charged);
    assert!(!holds_contracts(&alice));
    failed(
        wallet(&alice, &["hub", "fees", "http://127.0.0.1:1"], None),
        1,
        "unknown hub",
    );

    // Her contract there opened while a payment was free.
    let mut agreed = charged.clone();
    agreed["spend"]["base_msat"] = 0.into();
    let text = ok(wallet(&alice, &["balance"], None));
    assert!(!text.contains("in reserve"), "{text}");
    contract_at(&alice, &url, &agreed);
    // Its terms not kept (no opening behind it): no reserve guessed, and
    // the balance said all the same.
    let text = ok(wallet(&alice, &["balance"], None));
    assert!(
        text.starts_with("balance  100 sat\n") && !text.contains("in reserve"),
        "{text}"
    );
    let refused = "charges more than agreed";
    failed(wallet(&alice, &["pay", &bob_at, "10"], None), 1, refused);
    assert_eq!(available(&alice), (100, 0));
    let text = ok(wallet(&alice, &["hub", "list"], None));
    assert!(text.contains("more than agreed: hub fees"), "{text}");
    // Shown, asked again: nothing agreed to yet.
    let shown = json(&alice, &["hub", "fees", &url]);
    assert_eq!(
        (&shown["raised"], &shown["approved"]),
        (&true.into(), &false.into())
    );
    assert_eq!((&shown["charged"], &shown["agreed"]), (&charged, &agreed));
    let text = ok(wallet(&alice, &["hub", "fees", &url], None));
    assert!(
        text.contains("--yes") && text.contains("charges  1 sat a payment"),
        "{text}"
    );
    failed(wallet(&alice, &["pay", &bob_at, "10"], None), 1, refused);

    // Agreed to: paid, and kept beside the wallet.
    let approved = json(&alice, &["hub", "fees", &url, "--yes"]);
    assert_eq!(approved["approved"], true);
    assert_eq!(
        (&approved["agreed_before"], &approved["agreed"]),
        (&agreed, &charged)
    );
    let payment = ok(wallet(&alice, &["pay", &bob_at, "10"], None));
    assert_eq!(
        ok(wallet(&bob, &["receive", "-"], Some(&payment))).trim(),
        "received 10 sat"
    );
    let again = json(&alice, &["hub", "fees", &url, "--yes"]);
    assert_eq!(
        (&again["raised"], &again["approved"]),
        (&false.into(), &false.into())
    );
    let text = ok(wallet(&alice, &["hub", "list"], None));
    assert!(!text.contains("more than agreed"), "{text}");
}

/// The address of the wallet `file`.
fn alice_at(file: &Path) -> String {
    ok(wallet(file, &["receive", "--address"], None))
        .trim()
        .to_owned()
}

#[test]
fn a_payment_to_an_address_costing_more_than_max_fee_is_refused_unless_agreed_on_a_terminal() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let (bob, bob_at) = party(dir.path(), "bob", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));

    // Off a terminal, a fee over the cap (0 too): refused naming the cap
    // that pays it, with --ask and --json as well, nothing paid.
    let over = "more than --max-fee 0: pay again with --max-fee 1";
    failed(
        wallet(&alice, &["pay", &bob_at, "10", "--max-fee", "0"], None),
        1,
        over,
    );
    failed(
        wallet(
            &alice,
            &["pay", &bob_at, "10", "--max-fee", "0", "--ask"],
            None,
        ),
        1,
        over,
    );
    failed(
        wallet(
            &alice,
            &["--json", "pay", &bob_at, "10", "--max-fee", "0"],
            None,
        ),
        1,
        over,
    );
    failed(
        wallet(&alice, &["pay", &bob_at, "10", "--ask"], None),
        1,
        "--ask: no terminal to ask on",
    );
    assert_eq!(available(&alice), (100, 0));

    // On a terminal, asked: paid only if agreed to, never in JSON unasked.
    #[cfg(unix)]
    {
        let args = ["pay", &bob_at, "10", "--max-fee", "0"];
        let (refused, shown) = support::answered(&alice, &args, "n\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        assert!(
            shown.contains("costs 1 sat (10%) in fees, more than --max-fee 0. Go ahead? [y/N]")
                && shown.contains("not done, as answered"),
            "{shown}"
        );
        let args = ["--json", "pay", &bob_at, "10", "--max-fee", "0"];
        let (refused, shown) = support::answered(&alice, &args, "y\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        assert!(shown.contains(over), "{shown}");
        assert_eq!(available(&alice), (100, 0));
        let args = ["pay", &bob_at, "10", "--max-fee", "0"];
        let (agreed, shown) = support::answered(&alice, &args, "y\n");
        assert!(agreed.status.success(), "{shown}");
        let paid = String::from_utf8(agreed.stdout).unwrap();
        assert_eq!(
            ok(wallet(&bob, &["receive", "-"], Some(&paid))).trim(),
            "received 10 sat"
        );
        assert_eq!(available(&alice), (89, 0));
    }
    let spent = if cfg!(unix) { 11 } else { 0 };

    // A fee exactly at the cap, and the usual cap by default, are paid.
    for args in [
        &["pay", &bob_at, "10", "--max-fee", "1"][..],
        &["pay", &bob_at, "10"][..],
    ] {
        let paid = ok(wallet(&alice, args, None));
        assert_eq!(
            ok(wallet(&bob, &["receive", "-"], Some(&paid))).trim(),
            "received 10 sat"
        );
    }
    assert_eq!(available(&alice), (100 - spent - 22, 0));
    assert_eq!(available(&bob).0, 10 * (2 + u64::from(cfg!(unix))));
}

#[test]
fn notes_refresh_leaves_known_notes_alone_when_the_hub_fee_is_over_max_fee() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let db = rusqlite::Connection::open(&alice).unwrap();
    db.execute("UPDATE notes SET known_to_hub = 1", []).unwrap();
    drop(db);

    // The hub's fee is 1 sat: over a cap of 0, nothing is spent.
    let held = json(&alice, &["notes", "refresh", "--max-fee", "0"]);
    assert_eq!(held["refreshed"], 0);
    assert_eq!(available(&alice), (100, 0));
    // Within the cap (and the default), refreshed at that fee.
    let paid = json(&alice, &["notes", "refresh", "--max-fee", "1"]);
    assert_eq!(paid["refreshed"], 1);
    assert_eq!(available(&alice), (99, 0));

    let history = json(&alice, &["history"]);
    assert_eq!(history[0]["refresh"], true, "{history}");
    assert_eq!(history[0]["hub_price"], false, "{history}");
    let text = ok(wallet(&alice, &["history"], None));
    assert!(text.contains("refreshed notes, fee 1 sat"), "{text}");
    assert!(!text.contains("hub's price"), "{text}");
}

#[test]
fn removing_the_last_hub_stops_receiving_until_it_is_added_again() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    json(&alice, &["hub", "remove", &hub.url()]);
    assert_eq!(json(&alice, &["hub", "list"]), serde_json::json!([]));
    failed(wallet(&alice, &["receive"], None), 1, "no hub");
    json(&alice, &["hub", "add", &hub.url()]);
    assert!(json(&alice, &["receive"])["code"].is_string());
}

#[test]
fn owners_pay_and_get_paid_on_the_command_line() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let (bob, bob_at) = party(dir.path(), "bob", Some(&hub));
    assert_eq!(
        ok(wallet(&alice, &["receive", "--address"], None)).trim(),
        alice_at
    );

    // Funded from outside, through a file; its note is known to nobody but
    // the hub's ledger, so there is nothing to refresh.
    let funds = dir.path().join("funds.json");
    let payment = hub.pay(&address(&alice_at), 100);
    std::fs::write(&funds, serde_json::to_string(&payment).unwrap()).unwrap();
    let received = json(&alice, &["receive", funds.to_str().unwrap()]);
    assert_eq!(
        (received["amount"].as_u64(), received["refreshed"].as_u64()),
        (Some(100), Some(0))
    );
    assert_eq!(available(&alice), (100, 0));

    // Alice pays Bob; the payment goes from her stdout to his stdin.
    let sent = wallet(&alice, &["pay", &bob_at, "30"], None);
    let id = String::from_utf8_lossy(&sent.stderr).trim().to_owned();
    let paid = ok(sent);
    let received = ok(wallet(&bob, &["receive", "-"], Some(&paid)));
    assert_eq!(received.trim(), "received 30 sat");
    let receipts = json(&bob, &["history", "--kind", "received"]);
    assert_eq!(
        format!("payment {}", receipts[0]["id"].as_str().unwrap()),
        id
    );
    assert_eq!(receipts[0]["amount"], 30);
    assert_eq!(available(&alice), (69, 0));
    assert_eq!(available(&bob), (30, 0));
    let text = ok(wallet(&alice, &["balance"], None));
    assert_eq!(text, "balance  69 sat\n");
    let text = ok(wallet(&alice, &["balance", "--details"], None));
    assert!(
        text.starts_with("balance  69 sat\n") && text.contains(&format!("{}  69 sat", hub.url())),
        "{text}"
    );

    let history = json(&alice, &["history"]);
    let sent = &history[0];
    assert_eq!(
        (sent["amount"].as_u64(), sent["fee"].as_u64()),
        (Some(30), Some(1))
    );
    assert_eq!(
        (sent["state"].as_str(), sent["payee"].as_str()),
        (Some("done"), Some(bob_at.as_str()))
    );
    let again = ok(wallet(
        &alice,
        &["payment", "show", sent["id"].as_str().unwrap()],
        None,
    ));
    assert_eq!(again, paid);

    failed(
        wallet(&bob, &["receive", "-"], Some(&paid)),
        1,
        "received already",
    );
    failed(
        wallet(&bob, &["receive", "-"], Some("{}")),
        1,
        "not a payment",
    );
    failed(
        wallet(&alice, &["pay", &bob_at, "69"], None),
        1,
        "70 sat needed, 69 sat available",
    );
    failed(
        wallet(&alice, &["pay", "00ff", "1"], None),
        1,
        "not an address",
    );
    failed(wallet(&alice, &["init"], None), 1, "");
    // A wallet trusts hubs of its network only.
    let signet = dir.path().join("signet").join("wallet.sqlite");
    let created = json(&signet, &["init", "--network", "signet"]);
    assert_eq!(created["network"], "signet");
    failed(
        wallet(&signet, &["hub", "add", &hub.url()], None),
        1,
        "follows regtest",
    );
    assert_eq!(json(&signet, &["hub", "list"]), serde_json::json!([]));
    failed(
        wallet(&signet, &["init", "--network", "testnet3"], None),
        2,
        "",
    );
    failed(
        wallet(&dir.path().join("nobody"), &["balance"], None),
        1,
        "licash-wallet init",
    );

    // A hub not trusted yet, unless asked to.
    let (carol, carol_at) = party(dir.path(), "carol", None);
    let paid = serde_json::to_string(&hub.pay(&address(&carol_at), 8)).unwrap();
    failed(wallet(&carol, &["receive", "-"], Some(&paid)), 1, "--trust");
    let received = ok(wallet(
        &carol,
        &["--json", "receive", "-", "--trust"],
        Some(&paid),
    ));
    assert_eq!(
        serde_json::from_str::<Value>(&received).unwrap()["amount"],
        8
    );
    let hubs = json(&carol, &["hub", "list"]);
    assert_eq!(hubs[0]["url"].as_str(), Some(hub.url().as_str()));
}

#[test]
fn a_payment_while_its_hub_is_down_finishes_once_it_is_back() {
    let mut hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let (bob, bob_at) = party(dir.path(), "bob", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 64)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));

    hub.down();
    failed(wallet(&alice, &["pay", &bob_at, "10"], None), 75, "pending");
    assert_eq!(available(&alice), (0, 64));
    failed(wallet(&alice, &["resume"], None), 75, "pending");
    assert_eq!(json(&alice, &["history"])[0]["state"], "offered");

    hub.up();
    let resumed = json(&alice, &["resume"]);
    let payment = serde_json::to_string(&resumed["paid"][0]["payment"]).unwrap();
    assert_eq!(
        ok(wallet(&bob, &["receive", "-"], Some(&payment))).trim(),
        "received 10 sat"
    );
    assert_eq!(available(&alice), (53, 0));
    assert_eq!(json(&alice, &["history"])[0]["state"], "done");

    // Given up while its hub is down, the payment frees its notes.
    hub.down();
    failed(wallet(&alice, &["pay", &bob_at, "10"], None), 75, "pending");
    let id = json(&alice, &["history"])[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(wallet(&alice, &["payment", "abandon", &id], None));
    assert_eq!(available(&alice), (53, 0));
    failed(
        wallet(&alice, &["payment", "abandon", &id], None),
        1,
        "unsigned",
    );
    hub.up();
    assert_eq!(json(&alice, &["resume"])["paid"], Value::Array(vec![]));
}

#[test]
fn a_restored_backup_drops_the_notes_spent_since() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let (_, bob_at) = party(dir.path(), "bob", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let backup = dir.path().join("backup.sqlite");
    std::fs::copy(&alice, &backup).unwrap();

    ok(wallet(&alice, &["pay", &bob_at, "60"], None));
    assert_eq!(available(&backup), (100, 0));
    // The payment spent the original note. The hub proves it, and
    // the change it paid Alice comes back with it: the backup is what
    // Alice is, and does not count those old notes twice.
    let checked = json(&backup, &["notes", "check"]);
    assert_eq!(
        (&checked["dropped"], &checked["recovered"]),
        (&100.into(), &39.into())
    );
    assert_eq!(available(&backup), (39, 0));
    let checked = json(&backup, &["notes", "check"]);
    assert_eq!(
        (&checked["dropped"], &checked["recovered"]),
        (&0.into(), &0.into())
    );
    assert_eq!(available(&alice), (39, 0));

    // A fresh copy sees the change. The notes spent from it are dropped
    // by the first file too, and the change the copy made comes back.
    std::fs::copy(&alice, &backup).unwrap();
    ok(wallet(&backup, &["pay", &bob_at, "30"], None));
    let db = rusqlite::Connection::open(&backup).unwrap();
    let spent = db
        .query_row(
            "SELECT SUM(n.amount) FROM notes n JOIN sends s ON s.id = n.spent_by
             WHERE s.amount = 30000",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap() as u64
        // The wallet keeps notes in msat.
        / 1_000;
    assert_eq!(spent, 39);
    // And the change the copy was paid comes back to the first file.
    let checked = json(&alice, &["notes", "check"]);
    assert_eq!(checked["dropped"], spent, "{checked}");
    assert_eq!(checked["recovered"], spent - 31, "{checked}");
    assert_eq!(available(&alice), (8, 0), "{checked}");
    assert_eq!(available(&backup), (8, 0));
}

/// A transaction of no use but its id and an input to conflict with.
fn coinjoin(n: u8) -> (String, String) {
    use bitcoin::{
        absolute::LockTime, hashes::Hash, transaction, Amount, OutPoint, ScriptBuf, Sequence,
        Transaction, TxIn, TxOut, Txid, Witness,
    };
    let tx = Transaction {
        version: transaction::Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: Txid::from_byte_array([n; 32]),
                vout: 0,
            },
            script_sig: ScriptBuf::new(),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(1000),
            script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
        }],
    };
    (
        hex::encode(bitcoin::consensus::serialize(&tx)),
        hex::encode(tx.compute_txid().to_byte_array()),
    )
}

#[test]
fn a_transaction_lock_hands_each_payee_a_handover_a_wallet_without_contracts_refuses() {
    let hub = Server::start(FEE);
    hub.hub
        .read_with(std::sync::Arc::new(|| licash_hub::Reads::wide(100_000)));
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let (bob, bob_at) = party(dir.path(), "bob", Some(&hub));
    let (_, carol_at) = party(dir.path(), "carol", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 64)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let (tx, txid) = coinjoin(1);

    let made = json(
        &alice,
        &[
            "tx-lock",
            "new",
            &tx,
            &format!("{bob_at}=10"),
            &format!("{carol_at}=7"),
            "--depth",
            "1",
        ],
    );
    assert_eq!(made["lock"]["state"], "locked");
    let handovers = made["handovers"].as_array().unwrap();
    assert_eq!(handovers.len(), 2);
    let id = made["lock"]["id"].as_str().unwrap();
    let shown = json(&alice, &["tx-lock", "show"]);
    assert_eq!(shown["made"][0]["id"], id);

    // Bob has no contract of graph 20 or later to protect it: refused.
    let blob = handovers[0].as_str().unwrap();
    let refused = wallet(
        &bob,
        &[
            "tx-lock", "accept", blob, "--txid", &txid, "--amount", "10", "--depth", "1",
            "--expiry", "1000",
        ],
        None,
    );
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("unprotected"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(json(&bob, &["tx-lock", "show"])["owed"]
        .as_array()
        .unwrap()
        .is_empty());

    // Undecided until the transaction or a conflict of it is buried.
    let decided = json(&alice, &["tx-lock", "decide", id]);
    assert_eq!(decided["state"], "locked");

    // Written to files instead of printed.
    let more = serde_json::to_string(&hub.pay(&address(&alice_at), 16)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&more)));
    let (other, _) = coinjoin(2);
    let out = dir.path().join("handovers");
    let again = json(
        &alice,
        &[
            "tx-lock",
            "new",
            &other,
            &format!("{bob_at}=1"),
            "--depth",
            "1",
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert!(again["handovers"].is_null());
    assert!(!std::fs::read_to_string(out.join("handover-0.hex"))
        .unwrap()
        .is_empty());
}

#[cfg(unix)]
#[test]
fn an_import_over_128_mib_is_refused_by_what_reads_it_not_cut_short() {
    let dir = tempfile::tempdir().unwrap();
    let (file, _) = party(dir.path(), "reader", None);
    let over = "more than 134217728 bytes";

    // An endless file, read to the limit and no further.
    for args in [
        vec!["receive", "/dev/zero"],
        vec!["bridge", "import", "/dev/zero"],
        vec!["device", "import", "/dev/zero"],
        vec![
            "tx-lock",
            "accept",
            "@/dev/zero",
            "--txid",
            &"00".repeat(32),
            "--amount",
            "1",
            "--depth",
            "1",
            "--expiry",
            "1",
        ],
    ] {
        failed(wallet(&file, &args, None), 1, over);
    }
    failed(
        support::wallet_reading_zeros(&file, &["receive", "-"]),
        1,
        over,
    );

    // A file holding less is read: refused for what it holds, not its size.
    let small = dir.path().join("small.hex");
    std::fs::write(&small, "zz\n").unwrap();
    let small = small.to_str().unwrap();
    for args in [
        vec!["bridge", "import", small],
        vec!["device", "import", small],
    ] {
        failed(wallet(&file, &args, None), 1, "not an export of notes");
    }
}

#[test]
fn a_lock_pays_on_its_preimage_or_returns_once_expired() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let (bob, bob_at) = party(dir.path(), "bob", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 64)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));

    // Bob keeps a secret and hands Alice its hash.
    let secret = json(&bob, &["lock", "secret"]);
    let preimage = secret["preimage"].as_str().unwrap();
    let hash = secret["hash"].as_str().unwrap();
    let lock = json(&alice, &["lock", "new", &bob_at, "10", hash]);
    let id = lock["id"].as_str().unwrap();
    assert_eq!(
        (lock["state"].as_str(), lock["amount"].as_u64()),
        (Some("locked"), Some(10))
    );
    // The latest expiry the hub admits at height 3: its window of 20, less
    // the depth of 1 and its reaction of 2.
    assert_eq!(
        (lock["fee"].as_u64(), lock["expiry"].as_u64()),
        (Some(1), Some(20))
    );
    // Split first, for 10 and its fee of 1 are one note and the change of 52
    // (64 less 11 and the split's fee of 1) is hers at once.
    assert_eq!(available(&alice), (52, 11));
    failed(
        wallet(&bob, &["lock", "claim", id, &"00".repeat(32)], None),
        1,
        "not the preimage",
    );
    let claimed = json(&bob, &["lock", "claim", id, preimage]);
    assert_eq!(
        (claimed["id"].as_str(), claimed["amount"].as_u64()),
        (Some(id), Some(10))
    );
    assert_eq!(available(&bob), (10, 0));
    let resumed = json(&alice, &["resume"]);
    let paid = &resumed["locks"][0];
    assert_eq!(
        (paid["state"].as_str(), paid["preimage"].as_str()),
        (Some("paid"), Some(preimage))
    );
    assert_eq!(available(&alice), (52, 0));

    // Unclaimed, a lock returns to its payer once expired, less the hub's
    // refund fee.
    let lock = json(
        &alice,
        &["lock", "new", &bob_at, "10", hash, "--expiry", "8"],
    );
    let id = lock["id"].as_str().unwrap();
    hub.mine(6, None);
    failed(
        wallet(&bob, &["lock", "claim", id, preimage], None),
        1,
        "too late",
    );
    let resumed = json(&alice, &["resume"]);
    assert_eq!(resumed["locks"][0]["state"], "refunded");
    // The split's fee of 1 and the refund's of 1 are 2 of the 52.
    assert_eq!(available(&alice), (50, 0));
    let text = ok(wallet(&alice, &["history", "--kind", "locks"], None));
    assert!(
        text.contains("lock refunded  10 + 1 sat (10%)  until block 8")
            && text.contains("lock paid"),
        "{text}"
    );
    failed(
        wallet(&alice, &["lock", "new", &bob_at, "1", "abc"], None),
        1,
        "not 32 bytes in hex",
    );
}

#[test]
fn hubs_announced_on_nostr_are_discovered_where_they_answer_as_the_announcer() {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let hub = Server::start(FEE);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = [relay];
    let announce = |secret: [u8; 32], urls: &[&str], network: &str| {
        let announcement = Announcement {
            urls: urls.iter().map(|u| u.to_string()).collect(),
            network: network.into(),
            name: Some(format!("hub {}", secret[0])),
        };
        runtime.block_on(async {
            let announcer = Announcer::new(&secret, Role::Hub, &relays, &Route::Direct)
                .await
                .unwrap();
            announcer.announce(&announcement).await.unwrap();
        });
    };
    announce(
        hub.hub.nostr_secret().unwrap(),
        &["http://127.0.0.1:1", &hub.url()],
        "regtest",
    );
    // Another key announcing the hub's URL, a hub down, and one of
    // another network.
    announce([3; 32], &[&hub.url()], "regtest");
    announce([4; 32], &["http://127.0.0.1:1"], "regtest");
    announce([5; 32], &["https://hub.example"], "bitcoin");

    let dir = tempfile::tempdir().unwrap();
    let nowhere = dir.path().join("none.sqlite");
    let args = ["discover", "--relay", &relays[0], "--network", "regtest"];
    let found = json(&nowhere, &args);
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    let named = hub.hub.advertise().unwrap().nostr.unwrap();
    assert_eq!(found[0]["key"], named);
    assert_eq!(found[0]["urls"], serde_json::json!([hub.url()]));
    assert_eq!(
        found[0]["name"],
        format!("hub {}", hub.hub.nostr_secret().unwrap()[0])
    );
    assert_eq!(found[0]["fees"]["spend"]["base_msat"], 1_000);
    assert!(!nowhere.exists());
    let text = ok(wallet(&nowhere, &args, None));
    assert!(
        text.starts_with(&format!("{}  1 sat  hub ", hub.url())),
        "{text}"
    );

    // Then trusted like any other.
    let (alice, _) = party(dir.path(), "alice", None);
    ok(wallet(
        &alice,
        &["hub", "add", found[0]["urls"][0].as_str().unwrap()],
        None,
    ));
    assert_eq!(json(&alice, &["hub", "list"])[0]["url"], hub.url());
    // Without --network, of the wallet's.
    let found = json(&alice, &["discover", "--relay", &relays[0]]);
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["key"], named);

    failed(
        wallet(&nowhere, &["discover", "--relay", "ws://127.0.0.1:1"], None),
        1,
        "no Nostr relay answered",
    );
    failed(
        wallet(
            &nowhere,
            &[
                "--proxy",
                "http://127.0.0.1:1",
                "discover",
                "--relay",
                &relays[0],
            ],
            None,
        ),
        1,
        "socks5h://",
    );
}

#[test]
fn pay_reads_what_it_is_given_and_pays_an_invoice_through_a_provider_found() {
    use licash_lightning::fake::{Fake, Outcome};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = vec![relay];
    // Its locks outlasting the provider's routes.
    let hub = Server::swapping_from(FEE, relays.clone());
    let node = std::sync::Arc::new(Fake::new());
    node.tip(hub.height(), [0; 32]);
    // A fee of 2 and 1%: 3 on 100, and the hub's 1 on the lock and 1 on the
    // split of the change before it.
    let terms = licash_api::swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 10_000,
        },
        max: Msat::sats(2_000),
        slack: licash_swaps::MIN_SLACK,
        notes: Vec::new(),
    };
    let swaps = Swaps::paying(&[&hub], 1_000, node.clone(), terms);
    let secret = swaps.provider.nostr_secret().unwrap();
    announce_provider(&runtime, &relays, secret, swaps.url());
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 500)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let preimage = [7; 32];
    let request = node.invoice(
        100_000,
        licash::spend::lock_hash(&preimage),
        6,
        Outcome::Pay(preimage),
    );
    let pay = |args: &[&str]| {
        let mut all = vec!["pay"];
        all.extend(args);
        wallet(&alice, &all, None)
    };

    // What it is not, or not with these: refused, nothing paid.
    failed(pay(&[&request, "5"]), 1, "the invoice asks for 100 sat");
    failed(pay(&[&request, "--note", "hi"]), 1, "for payment codes");
    failed(
        pay(&["bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080", "1000"]),
        1,
        "needs --chain",
    );
    failed(pay(&[&funds]), 1, "a payment to take, not to pay");
    failed(pay(&["nothing"]), 1, "neither");
    // Beyond --max-fee, off a terminal: refused, naming what pays it.
    failed(
        pay(&[&request, "--max-fee", "1"]),
        1,
        "costs 5 sat (5%) in fees, more than --max-fee 1: pay again with --max-fee 5",
    );
    failed(pay(&[&request, "--ask"]), 1, "--ask: no terminal to ask on");
    assert_eq!(available(&alice), (500, 0));
    assert!(node.sent().is_empty());

    // On a terminal, asked instead: paid only if agreed to.
    #[cfg(unix)]
    {
        let over = ["pay", &request, "--max-fee", "1"];
        let (refused, shown) = support::answered(&alice, &over, "n\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        assert!(
            shown.contains("more than --max-fee 1. Go ahead? [y/N]")
                && shown.contains("not done, as answered"),
            "{shown}"
        );
        assert!(node.sent().is_empty());
        let (agreed, shown) = support::answered(&alice, &over, "y\n");
        // The invoice and the provider's fee locked, the hub's on top.
        assert!(ok(agreed).starts_with("paid 103 + 1 sat"), "{shown}");
        assert_eq!(node.sent().len(), 1);
    }

    // Within the usual limit: through the provider announced, unasked,
    // unless --ask.
    let preimage = [8; 32];
    let request = node.invoice(
        100_000,
        licash::spend::lock_hash(&preimage),
        6,
        Outcome::Pay(preimage),
    );
    #[cfg(unix)]
    {
        let asking = ["pay", &request, "--ask"];
        let (refused, shown) = support::answered(&alice, &asking, "\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        let asked = format!("Paying 100 sat through {} from {}", swaps.url(), hub.url());
        assert!(shown.contains(&asked), "{shown}");
    }
    let paid = ok(pay(&[&request]));
    assert!(paid.starts_with("paid 103 + 1 sat"), "{paid}");
    let sent = if cfg!(unix) { 2 } else { 1 };
    assert_eq!(node.sent().len(), sent);
    // Each payment: 100, the provider's 3, the hub's 1 on the lock and 1 on
    // the split of the change before it.
    assert_eq!(available(&alice), (500 - 105 * sent as u64, 0));
}

/// A wallet holding `each` sat at both of the hubs `a` and `b`.
fn funded_at_two(dir: &Path, a: &Server, b: &Server, each: u64) -> std::path::PathBuf {
    let (alice, alice_at) = party(dir, "alice", Some(a));
    ok(wallet(&alice, &["hub", "add", &b.url()], None));
    for hub in [a, b] {
        let funds = serde_json::to_string(&hub.pay(&address(&alice_at), each)).unwrap();
        ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    }
    alice
}

#[test]
fn an_invoice_no_hub_covers_is_paid_through_a_provider_from_both_and_each_is_shown() {
    use licash_lightning::fake::{Fake, Outcome};
    let (a, b) = (
        Server::swapping_from(FEE, Vec::new()),
        Server::swapping_from(FEE, Vec::new()),
    );
    let node = std::sync::Arc::new(Fake::new());
    node.tip(a.height(), [0; 32]);
    let terms = licash_api::swaps::Lightning {
        node: node.pubkey(),
        fee: Fee {
            base: Msat::sats(2),
            ppm: 10_000,
        },
        max: Msat::sats(2_000),
        slack: licash_swaps::MIN_SLACK,
        notes: Vec::new(),
    };
    let swaps = Swaps::paying(&[&a, &b], 1_000, node.clone(), terms);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded_at_two(dir.path(), &a, &b, 60);
    assert_eq!(available(&alice), (120, 0));
    let preimage = [7; 32];
    let request = node.invoice(
        100_000,
        licash::spend::lock_hash(&preimage),
        6,
        Outcome::Pay(preimage),
    );
    let provider = swaps.url();
    let pay = |args: &[&str]| {
        let mut all = vec!["pay", &request, "--via", &provider];
        all.extend(args);
        wallet(&alice, &all, None)
    };

    // Named hub: no other is used, and the payment fails as it did.
    failed(pay(&["--from", &a.url()]), 1, "");
    assert!(node.sent().is_empty());
    assert_eq!(available(&alice), (120, 0));

    // No hub named: both pay, 103 in all, the provider asked once.
    let paid: Value = serde_json::from_str(&ok(pay(&["--json"]))).unwrap();
    assert_eq!(paid["state"], "paid", "{paid}");
    let parts = paid["parts"].as_array().expect("its parts");
    let hubs: Vec<&str> = parts.iter().map(|p| p["hub"].as_str().unwrap()).collect();
    assert_eq!(hubs.len(), 2);
    assert!(hubs.contains(&a.url().as_str()) && hubs.contains(&b.url().as_str()));
    let sum: f64 = parts.iter().map(|p| p["amount"].as_f64().unwrap()).sum();
    assert_eq!(sum, 103.0, "{paid}");
    assert_eq!(node.sent().len(), 1);
    let (left, _) = available_msat(&alice);
    assert!(left < (120 - 103) * 1_000, "{left}");
}

#[test]
fn receive_lightning_has_a_provider_announced_make_the_invoice() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = vec![relay];
    let hub = Server::with_relays(FEE, relays.clone());
    let node = std::sync::Arc::new(licash_lightning::fake::Fake::new());
    node.tip(hub.height(), [0; 32]);
    let swaps = Swaps::receiving(&[&hub], 1_000, node.clone());
    let secret = swaps.provider.nostr_secret().unwrap();
    announce_provider(&runtime, &relays, secret, swaps.url());
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    // Adding it, the provider announced on the relays it names keeps the
    // keyset it shows this wallet.
    let bob = dir.path().join("bob").join("wallet.sqlite");
    json(&bob, &["init"]);
    let added = ok(wallet(&bob, &["hub", "add", &hub.url()], None));
    assert!(
        added.ends_with("its keyset confirmed by 1 swap provider\n"),
        "{added}"
    );
    let again = json(&bob, &["hub", "add", &hub.url()]);
    assert_eq!(again["keysets_confirmed"], 1, "{again}");

    // Found on the relays its hub names, for an amount it takes.
    let asked = wallet(&alice, &["receive", "100", "--lightning"], None);
    let request = licash_wallet::Payable::read(ok(asked).trim()).unwrap();
    assert_eq!(request.amount, Msat::from_msat(102_500));
    let listed = json(&alice, &["history", "--kind", "invoices"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    // None takes more than it says.
    failed(
        wallet(&alice, &["receive", "100000000", "--lightning"], None),
        1,
        "no provider announced has this wallet paid",
    );
}

#[test]
fn an_invoice_made_by_a_provider_pays_the_wallet_at_a_hub_without_a_gateway() {
    let hub = Server::start(FEE);
    let node = std::sync::Arc::new(licash_lightning::fake::Fake::new());
    node.tip(hub.height(), [0; 32]);
    let swaps = Swaps::receiving(&[&hub], 1_000, node.clone());
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let provider = swaps.url();
    // Made by a provider alone: hubs make none, and these name no relay
    // to find one on.
    failed(
        wallet(&alice, &["receive", "100", "--lightning"], None),
        1,
        "no relay to find a provider on",
    );

    let asked = wallet(
        &alice,
        &["receive", "100", "--lightning", "--via", &provider],
        None,
    );
    let stderr = String::from_utf8_lossy(&asked.stderr).into_owned();
    let hash = stderr.trim().strip_prefix("invoice ").unwrap().to_owned();
    let request = licash_wallet::Payable::read(ok(asked).trim()).unwrap();
    // Its default fee of 2 and 0.5% on top, to the msat.
    assert_eq!(request.amount, Msat::from_msat(102_500));
    let mut held = [0; 32];
    hex::decode_to_slice(&hash, &mut held).unwrap();
    let cltv = node.held_cltv(held).unwrap() as u32;
    node.pay_held(held, hub.height() + cltv);
    // Locked to Alice once the provider sees it paid: claimed on resuming.
    let mut state = String::new();
    for _ in 0..100 {
        let resumed = json(&alice, &["resume"]);
        state = resumed["invoices"][0]["state"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if state == "received" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(state, "received");
    // Issued in public: refreshed for the hub's fee.
    assert_eq!(available(&alice), (99, 0));
}

#[test]
fn notes_swap_between_hubs_through_a_provider() {
    let (a, b) = (Server::swapping_from(FEE, Vec::new()), Server::start(FEE));
    let swaps = Swaps::start(&[&a, &b], 200);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&a));
    let added = ok(wallet(&alice, &["hub", "add", &b.url()], None));
    assert_eq!(added.trim(), "trusted: it charges 1 sat a payment");
    let funds = serde_json::to_string(&a.pay(&address(&alice_at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let provider = swaps.url();
    let swap = |amount: &str| {
        wallet(
            &alice,
            &["swap", amount, "--to", &b.url(), "--provider", &provider],
            None,
        )
    };

    // 20 at B for 20, the provider's fee of 1 + 1% and A's lock fee at A,
    // and A's fee on the split of the change before it. The provider's own
    // split at B before its lock leaves it 1 sat less there.
    let text = ok(swap("20"));
    assert_eq!(
        text.trim(),
        format!(
            "swapped 20 + 1.2 sat (6%) at {} for 20 sat at {}",
            a.url(),
            b.url()
        )
    );
    let listed = json(&alice, &["history", "--kind", "swaps"]);
    assert_eq!(
        (listed[0]["state"].as_str(), listed[0]["fee"].as_f64()),
        (Some("done"), Some(1.2))
    );
    let record = swaps.until(|r| r.stage == licash_swaps::Stage::Done);
    let (fee, paid) = (Msat::from_msat(1_200), Msat::from_msat(21_200));
    let amount = Msat::sats(20);
    assert_eq!(
        (record.amount, record.fee, record.paid),
        (amount, fee, paid)
    );
    assert_eq!((swaps.held(&a), swaps.held(&b)), (21_200, 178_000));
    ok(wallet(&alice, &["resume"], None));
    assert_eq!(
        available_msat(&alice),
        (100_000 - 21_200 - 2_000 + 20_000, 0)
    );

    // Beyond what the provider swaps: nothing is locked.
    failed(swap("151"), 1, "swaps 5 sat to");
    assert_eq!(
        json(&alice, &["history", "--kind", "swaps"])
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // The provider does not answer once Alice locked: pending until it does.
    swaps
        .refuse
        .store(true, std::sync::atomic::Ordering::Relaxed);
    failed(swap("10"), 75, "refused as asked");
    assert_eq!(
        json(&alice, &["history", "--kind", "swaps"])[0]["state"],
        "open"
    );
    failed(wallet(&alice, &["resume"], None), 75, "refused as asked");
    swaps
        .refuse
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let resumed = json(&alice, &["resume"]);
    assert_eq!(resumed["swaps"][0]["state"], "done", "{resumed}");
    assert_eq!(resumed["swaps"][0]["amount"], 10);
    let text = ok(wallet(&alice, &["history", "--kind", "swaps"], None));
    assert!(text.contains("swap done  10 + 1.1 sat (11%)"), "{text}");
    swaps.until(|r| r.amount == Msat::sats(10) && r.stage == licash_swaps::Stage::Done);
}

#[test]
fn a_swap_no_hub_covers_is_paid_from_both_and_each_is_shown() {
    let (a, b) = (
        Server::swapping_from(FEE, Vec::new()),
        Server::swapping_from(FEE, Vec::new()),
    );
    let c = Server::start(FEE);
    let swaps = Swaps::start(&[&a, &b, &c], 200);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded_at_two(dir.path(), &a, &b, 60);
    ok(wallet(&alice, &["hub", "add", &c.url()], None));
    let (provider, to) = (swaps.url(), c.url());
    let swap = |amount: &str, more: &[&str]| {
        let mut all = vec!["swap", amount, "--to", &to, "--provider", &provider];
        all.extend(more);
        wallet(&alice, &all, None)
    };

    // Named, neither covers 100 alone: refused as before, nothing locked.
    failed(swap("100", &["--from", &a.url()]), 1, "");
    assert!(swaps.provider.records(10).unwrap().is_empty());
    assert_eq!(available(&alice), (120, 0));

    // Not named: 100 and the provider's 2, locked at both hubs: 102 in all.
    let text = ok(swap("100", &[]));
    let (first, rest) = text.split_once('\n').expect("a line for each part");
    assert!(
        first.starts_with("swapped 100 + 2 sat")
            && first.ends_with(&format!("for 100 sat at {}", c.url())),
        "{text}"
    );
    let at = |hub: &Server| {
        rest.lines()
            .filter(|l| l.ends_with(&format!(" at {}", hub.url())))
            .count()
    };
    assert_eq!((rest.lines().count(), at(&a), at(&b)), (2, 1, 1), "{text}");
    let record = swaps.until(|r| r.stage == licash_swaps::Stage::Done);
    assert_eq!(record.amount, Msat::sats(100));
    ok(wallet(&alice, &["resume"], None));
    let listed = json(&alice, &["history", "--kind", "swaps"]);
    assert_eq!(listed[0]["state"], "done");
    let balance = json(&alice, &["balance"]);
    let at_c = (balance.as_array().unwrap().iter())
        .find(|row| row["hub"] == c.url().as_str())
        .map(|row| row["available"].as_f64().unwrap());
    assert_eq!(at_c, Some(100.0), "{balance}");
}

#[test]
fn swap_providers_announced_on_nostr_are_discovered_where_they_answer() {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let (a, b) = (Server::start(FEE), Server::start(FEE));
    let swaps = Swaps::start(&[&a, &b], 200);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = [relay];
    let announce = |secret: [u8; 32], role: Role, url: String| {
        let announcement = Announcement {
            urls: vec![url],
            network: "regtest".into(),
            name: Some("swaps".into()),
        };
        runtime.block_on(async {
            let announcer = Announcer::new(&secret, role, &relays, &Route::Direct)
                .await
                .unwrap();
            announcer.announce(&announcement).await.unwrap();
        });
    };
    announce(
        swaps.provider.nostr_secret().unwrap(),
        Role::Swaps,
        swaps.url(),
    );
    // The hub announced as a hub, and another key announcing the provider.
    announce(a.hub.nostr_secret().unwrap(), Role::Hub, a.url());
    announce([3; 32], Role::Swaps, swaps.url());

    let dir = tempfile::tempdir().unwrap();
    let nowhere = dir.path().join("none.sqlite");
    let args = [
        "discover",
        "--swaps",
        "--relay",
        &relays[0],
        "--network",
        "regtest",
    ];
    let found = json(&nowhere, &args);
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["urls"], serde_json::json!([swaps.url()]));
    assert_eq!(
        (found[0]["min"].as_u64(), found[0]["max"].as_u64()),
        (Some(5), Some(150))
    );
    // It locks only at B, where it holds 200 less the lock fee.
    let hubs = found[0]["hubs"].as_array().unwrap();
    let mut max: Vec<u64> = hubs.iter().map(|h| h["max"].as_u64().unwrap()).collect();
    max.sort();
    assert_eq!(max, [0, 150]);
    // Its lock at either hub, of a window of 20, expires 37 blocks before
    // the client's: the hub's depth of 1 and reaction of 2, 4 after them to
    // confirm a refund request, 2 of grace to refund, 20, 1 to read the
    // preimage, its margin of 6 and 1.
    let margins: Vec<u64> = hubs.iter().map(|h| h["margin"].as_u64().unwrap()).collect();
    assert_eq!(
        (margins, found[0]["margin"].as_u64()),
        (vec![37, 37], Some(37))
    );
    let text = ok(wallet(&nowhere, &args, None));
    assert_eq!(
        text.trim(),
        format!("{}  1 sat + 1%  5 to 150 sat  2 hubs  swaps", swaps.url())
    );
}

#[test]
fn hubs_discovered_come_with_the_ways_swap_providers_announced_advertise() {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let (a, b) = (Server::start(FEE), Server::start(FEE));
    let swaps = Swaps::start(&[&a, &b], 200);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = [relay];
    let announce = |secret: [u8; 32], role: Role, url: String| {
        let announcement = Announcement {
            urls: vec![url],
            network: "regtest".into(),
            name: Some("announced".into()),
        };
        runtime.block_on(async {
            let announcer = Announcer::new(&secret, role, &relays, &Route::Direct)
                .await
                .unwrap();
            announcer.announce(&announcement).await.unwrap();
        });
    };
    announce(a.hub.nostr_secret().unwrap(), Role::Hub, a.url());
    announce(b.hub.nostr_secret().unwrap(), Role::Hub, b.url());
    let dir = tempfile::tempdir().unwrap();
    let nowhere = dir.path().join("none.sqlite");
    let args = [
        "discover",
        "--relay",
        &relays[0],
        "--network",
        "regtest",
        "--amount",
        "10",
    ];

    // No provider announced: no way in or out.
    let found = json(&nowhere, &args);
    assert_eq!(found.as_array().unwrap().len(), 2, "{found}");
    for hub in found.as_array().unwrap() {
        assert_eq!(hub["ways"]["into"]["providers"], 0, "{found}");
        assert_eq!(hub["ways"]["out"]["providers"], 0, "{found}");
    }
    let text = ok(wallet(&nowhere, &args, None));
    assert!(text.contains("\n  no way in now  no way out now"), "{text}");

    // The provider announced: it locks at B alone, so moves value into B
    // and out of A.
    announce(
        swaps.provider.nostr_secret().unwrap(),
        Role::Swaps,
        swaps.url(),
    );
    let found = json(&nowhere, &args);
    let at = |url: String| {
        let hubs = found.as_array().unwrap();
        hubs.iter()
            .find(|h| h["urls"][0] == url.as_str())
            .unwrap_or_else(|| panic!("{url} not found in {found}"))
            .clone()
    };
    let (at_a, at_b) = (at(a.url()), at(b.url()));
    assert_eq!(at_b["ways"]["amount_msat"], 10_000);
    assert_eq!(at_b["ways"]["into"]["providers"], 1, "{found}");
    assert_eq!(at_b["ways"]["into"]["most_msat"], 150_000);
    assert_eq!(at_a["ways"]["out"]["providers"], 1, "{found}");
    assert_eq!(at_a["ways"]["into"]["providers"], 0, "{found}");
    let text = ok(wallet(&nowhere, &args, None));
    assert!(
        text.contains("in 1 provider up to 150 sat from") && text.contains("no way in now"),
        "{text}"
    );

    // The amount is for hubs alone.
    failed(
        wallet(
            &nowhere,
            &[
                "discover", "--swaps", "--amount", "10", "--relay", &relays[0],
            ],
            None,
        ),
        2,
        "--amount",
    );
}

#[test]
fn open_bridges_announced_on_nostr_are_found_those_at_trusted_hubs_first() {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let (a, b) = (Server::start(FEE), Server::start(FEE));
    // Each paid over Lightning through a provider at its hub.
    let provider = |hub: &Server| {
        let node = std::sync::Arc::new(licash_lightning::fake::Fake::new());
        node.tip(hub.height(), [0; 32]);
        Swaps::receiving(&[hub], 1_000, node)
    };
    let (via_a, via_b) = (provider(&a), provider(&b));
    let (at_a, at_b) = (
        Bridged::start(&a, true, via_a.url()),
        Bridged::start(&b, true, via_b.url()),
    );
    let owned = Bridged::start(&a, false, via_a.url());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = [relay];
    let announce = |secret: [u8; 32], url: String| {
        let announcement = Announcement {
            urls: vec![url],
            network: "regtest".into(),
            name: Some("bridge".into()),
        };
        runtime.block_on(async {
            let announcer = Announcer::new(&secret, Role::Bridge, &relays, &Route::Direct)
                .await
                .unwrap();
            announcer.announce(&announcement).await.unwrap();
        });
    };
    let secret = |b: &Bridged| b.bridge.keys().secret_key().to_secret_bytes();
    // B's first: found in the order announced, but for the wallet's hubs.
    announce(secret(&at_b), at_b.url());
    announce(secret(&at_a), at_a.url());
    // For its owner alone, and another key announcing A's: left out.
    announce(secret(&owned), owned.url());
    announce([3; 32], at_a.url());

    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&a));
    let args = ["discover", "--bridges", "--relay", &relays[0]];
    let found = json(&alice, &args);
    let urls: Vec<_> = (found.as_array().unwrap().iter())
        .map(|f| f["urls"][0].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(urls, [at_a.url(), at_b.url()], "{found}");
    assert_eq!(
        (found[0]["trusted"].as_bool(), found[1]["trusted"].as_bool()),
        (Some(true), Some(false))
    );
    assert_eq!(found[0]["hub"], a.url());
    let text = ok(wallet(&alice, &args, None));
    assert!(text.lines().next().unwrap().contains("(trusted)"), "{text}");
    failed(
        wallet(
            &alice,
            &["discover", "--bridges", "--swaps", "--relay", &relays[0]],
            None,
        ),
        2,
        "cannot be used",
    );
}

#[test]
fn a_wallet_chooses_its_bridge_finds_its_account_again_and_keeps_it() {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let (a, b) = (Server::start(FEE), Server::start(FEE));
    let provider = |hub: &Server| {
        let node = std::sync::Arc::new(licash_lightning::fake::Fake::new());
        node.tip(hub.height(), [0; 32]);
        Swaps::receiving(&[hub], 1_000, node)
    };
    let (via_a, via_b) = (provider(&a), provider(&b));
    let (at_a, at_b) = (
        Bridged::start(&a, true, via_a.url()),
        Bridged::start(&b, true, via_b.url()),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = [relay];
    for bridged in [&at_b, &at_a] {
        let announcement = Announcement {
            urls: vec![bridged.url()],
            network: "regtest".into(),
            name: Some("bridge".into()),
        };
        let secret = bridged.bridge.keys().secret_key().to_secret_bytes();
        runtime.block_on(async {
            let announcer = Announcer::new(&secret, Role::Bridge, &relays, &Route::Direct)
                .await
                .unwrap();
            announcer.announce(&announcement).await.unwrap();
        });
    }
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&a));
    let adopt = ["bridge", "adopt", "--relay", &relays[0]];

    // An account at the bridge at the other hub, forgotten since: found
    // again before the one at her hub, where none is made by asking.
    ok(wallet(&alice, &["bridge", "add", &at_b.url()], None));
    ok(wallet(&alice, &["bridge", "remove", &at_b.url()], None));
    let restored = json(&alice, &adopt);
    assert_eq!(restored["url"], at_b.url().as_str(), "{restored}");
    assert_eq!(at_b.bridge.status().unwrap().accounts, 1);
    assert_eq!(at_a.bridge.status().unwrap().accounts, 0);
    // Kept, never moved: asking no relay, and nothing at the one at her hub.
    let again = json(&alice, &["bridge", "adopt", "--relay", "ws://127.0.0.1:1"]);
    assert_eq!(again["url"], at_b.url().as_str(), "{again}");
    assert!(again.get("account").is_none(), "{again}");
    assert_eq!(
        json(&alice, &["bridge", "list"]).as_array().unwrap().len(),
        1
    );

    // Another wallet with no account anywhere: the one at its hub.
    let (bob, _) = party(dir.path(), "bob", Some(&a));
    let chosen = json(&bob, &adopt);
    assert_eq!(chosen["url"], at_a.url().as_str(), "{chosen}");
    assert_eq!(at_a.bridge.status().unwrap().accounts, 1);
    assert_eq!(at_b.bridge.status().unwrap().accounts, 1);
}

#[test]
fn bridges_are_discovered_on_the_relays_the_wallets_hubs_name_without_one_given() {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::with_relays(FEE, vec![relay.clone()]);
    let node = std::sync::Arc::new(licash_lightning::fake::Fake::new());
    node.tip(hub.height(), [0; 32]);
    let via = Swaps::receiving(&[&hub], 1_000, node);
    let bridge = Bridged::start(&hub, true, via.url());
    let announcement = Announcement {
        urls: vec![bridge.url()],
        network: "regtest".into(),
        name: Some("bridge".into()),
    };
    let secret = bridge.bridge.keys().secret_key().to_secret_bytes();
    runtime.block_on(async {
        let relays = [relay];
        let announcer = Announcer::new(&secret, Role::Bridge, &relays, &Route::Direct);
        announcer
            .await
            .unwrap()
            .announce(&announcement)
            .await
            .unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let found = json(&alice, &["discover", "--bridges"]);
    assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
    assert_eq!(found[0]["urls"][0], bridge.url());
    assert_eq!(found[0]["trusted"], true);

    // No wallet, on regtest, which has no public relays: told to name one.
    let nowhere = dir.path().join("none.sqlite");
    failed(
        wallet(
            &nowhere,
            &["discover", "--bridges", "--network", "regtest"],
            None,
        ),
        1,
        "--relay",
    );
}

/// Announce the swap provider at `url` on `relays` as the key of `secret`.
fn announce_provider(
    runtime: &tokio::runtime::Runtime,
    relays: &[String],
    secret: [u8; 32],
    url: String,
) {
    use licash_nostr::{Announcement, Announcer, Role, Route};
    let announcement = Announcement {
        urls: vec![url],
        network: "regtest".into(),
        name: None,
    };
    runtime.block_on(async {
        let announcer = Announcer::new(&secret, Role::Swaps, relays, &Route::Direct)
            .await
            .unwrap();
        announcer.announce(&announcement).await.unwrap();
    });
}

#[test]
fn a_swap_goes_through_the_provider_the_market_ranks_first_and_a_declining_one_is_last() {
    use licash_nostr::{wallet::swap_providers, Route};
    use licash_wallet::SwapLimits;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = vec![relay];
    // Hubs naming the relay, where their wallets look for providers.
    let a = Server::swapping_from(FEE, relays.clone());
    let b = Server::with_relays(FEE, relays.clone());
    let terms = |base, margin| licash_swaps::Config {
        fee: Fee {
            base: Msat::sats(base),
            ppm: 0,
        },
        margin,
        ..support::swaps::CONFIG
    };
    // For 20: 1, 2 (1 + 1%, rounded up), too much, too long locked: its
    // margin alone is all the wallet allows beyond what hub b forces.
    let cheap = Swaps::with(&[&a, &b], 200, 0x51, terms(1, 6));
    let usual = Swaps::start(&[&a, &b], 200);
    let greedy = Swaps::with(&[&a, &b], 200, 0x52, terms(500, 6));
    let slow = Swaps::with(&[&a, &b], 200, 0x53, terms(1, licash_wallet::SWAP_SPARE));
    let announce = |secret, url| announce_provider(&runtime, &relays, secret, url);
    for swaps in [&cheap, &usual, &greedy, &slow] {
        announce(swaps.provider.nostr_secret().unwrap(), swaps.url());
    }
    // Another key announcing the cheapest: not where it answers as that key.
    announce([3; 32], cheap.url());

    let dir = tempfile::tempdir().unwrap();
    let funded = |name: &str| {
        let (file, at) = party(dir.path(), name, Some(&a));
        ok(wallet(&file, &["hub", "add", &b.url()], None));
        let funds = serde_json::to_string(&a.pay(&address(&at), 100)).unwrap();
        ok(wallet(&file, &["receive", "-"], Some(&funds)));
        file
    };
    let (alice, bob) = (funded("alice"), funded("bob"));
    let (from, to) = (a.url(), b.url());
    let found = |file: &Path, amount: u64| -> Vec<(String, Msat)> {
        let amount = Msat::sats(amount);
        runtime.block_on(async {
            let transport = licash_transport::Http::new(None).unwrap();
            let wallet = licash_wallet::Wallet::open(file, transport).unwrap();
            let limits = SwapLimits::usual(amount);
            let pair = (from.as_str(), to.as_str());
            let found = swap_providers(&wallet, &relays, &Route::Direct, pair, amount, limits);
            let found = found.await.unwrap().into_iter();
            found.map(|p| (p.url, p.quote.fee)).collect()
        })
    };
    // Neither has served her: strangers, in an order sampled each time.
    let mut both = found(&alice, 20);
    both.sort();
    let mut expected = vec![
        (cheap.url(), Msat::sats(1)),
        (usual.url(), Msat::from_msat(1_200)),
    ];
    expected.sort();
    assert_eq!(both, expected);
    // The cheap one declined her, locking nothing: it is last for a while,
    // however cheap, as it would be in any other process.
    runtime.block_on(async {
        let transport = licash_transport::Http::new(None).unwrap();
        let wallet = licash_wallet::Wallet::open(&alice, transport).unwrap();
        let declined = wallet.provider_declined(licash_wallet::ProviderKind::Swap, &cheap.url());
        declined.unwrap();
    });
    assert_eq!(
        found(&alice, 20),
        [
            (usual.url(), Msat::from_msat(1_200)),
            (cheap.url(), Msat::sats(1))
        ]
    );
    // Beyond what any swaps.
    assert!(found(&alice, 151).is_empty());

    let swap = |file: &Path, amount: &str, more: &[&str]| {
        let mut args = vec!["swap", amount, "--to", &to];
        args.extend(more);
        wallet(file, &args, None)
    };
    let text = ok(swap(&alice, "20", &[]));
    let through = format!("through {}", usual.url());
    assert!(text.trim().ends_with(&through), "{text}");
    failed(
        swap(&alice, "151", &[]),
        1,
        "no provider announced swaps 151",
    );
    // Beyond --max-fee, the first ranked is named off a terminal, nothing
    // swapped.
    failed(
        swap(&alice, "20", &["--max-fee", "0.5"]),
        1,
        &format!("{through} "),
    );
    assert_eq!(
        json(&alice, &["history", "--kind", "swaps"])
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Bob swapped through the dearer one: it served him, so it is proven.
    ok(swap(&bob, "20", &["--provider", &usual.url()]));
    let proven = runtime.block_on(async {
        let transport = licash_transport::Http::new(None).unwrap();
        let wallet = licash_wallet::Wallet::open(&bob, transport).unwrap();
        wallet.proven_providers().unwrap()
    });
    assert_eq!(proven.len(), 1, "{proven:?}");
    assert!(proven
        .iter()
        .any(|p| p.trim_end_matches('/') == usual.url()));
    drop((greedy, slow));
}

#[test]
fn a_provider_is_found_though_a_hub_was_last_asked_many_blocks_before() {
    use licash_nostr::{wallet::swap_providers, Route};
    use licash_wallet::SwapLimits;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = vec![relay];
    let a = Server::swapping_from(FEE, relays.clone());
    let b = Server::with_relays(FEE, relays.clone());
    let swaps = Swaps::start(&[&a, &b], 200);
    announce_provider(
        &runtime,
        &relays,
        swaps.provider.nostr_secret().unwrap(),
        swaps.url(),
    );
    let dir = tempfile::tempdir().unwrap();
    let (alice, at) = party(dir.path(), "alice", Some(&a));
    ok(wallet(&alice, &["hub", "add", &b.url()], None));
    let funds = serde_json::to_string(&a.pay(&address(&at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    // Both chains grow, as quick blocks do while a wallet is not looking,
    // and the wallet asks B again, not A: A's last word is behind B's by
    // more than a swap's room.
    a.mine(20, None);
    b.mine(20, None);
    ok(wallet(&alice, &["hub", "add", &b.url()], None));

    let found = runtime.block_on(async {
        let transport = licash_transport::Http::new(None).unwrap();
        let wallet = licash_wallet::Wallet::open(&alice, transport).unwrap();
        let pair = (a.url(), b.url());
        let pair = (pair.0.as_str(), pair.1.as_str());
        let found = swap_providers(
            &wallet,
            &relays,
            &Route::Direct,
            pair,
            Msat::sats(20),
            SwapLimits::usual(Msat::sats(20)),
        );
        found.await.unwrap()
    });
    // It asked A again, and so found the provider.
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].url, swaps.url());
}

#[test]
fn a_payment_at_a_hub_holding_too_little_swaps_there_first_within_its_fees() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = vec![relay];
    let a = Server::swapping_from(FEE, relays.clone());
    let b = Server::with_relays(FEE, relays.clone());
    let swaps = Swaps::start(&[&a, &b], 200);
    let secret = swaps.provider.nostr_secret().unwrap();
    announce_provider(&runtime, &relays, secret, swaps.url());
    let dir = tempfile::tempdir().unwrap();
    // Alice holds 100 at A and trusts B; Bob's code names B alone.
    let (alice, alice_at) = party(dir.path(), "alice", Some(&a));
    ok(wallet(&alice, &["hub", "add", &b.url()], None));
    let funds = serde_json::to_string(&a.pay(&address(&alice_at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let (bob, _) = party(dir.path(), "bob", Some(&b));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let pay = |amount: &str, more: &[&str]| {
        let mut args = vec!["pay", &code, amount];
        args.extend(more);
        wallet(&alice, &args, None)
    };
    let swapped = |file: &Path| {
        json(file, &["history", "--kind", "swaps"])
            .as_array()
            .unwrap()
            .len()
    };

    // 30 at B swaps 31 there first, B's fee of 1 on top: the provider's
    // fee of 1 and 1% (1.31), A's of 1 on the lock, 1 on the split of the
    // change before it and B's, 4.31 in all.
    // Beyond --max-fee, refused off a terminal, nothing locked; within the
    // usual limit (1% and 100), paid unasked.
    let (from, to, provider) = (a.url(), b.url(), swaps.url());
    let swapping =
        format!("paying 30 sat at {to} swaps 31 sat from {from} through {provider} first");
    failed(
        pay("30", &["--max-fee", "3"]),
        1,
        "A swap is needed to send 30 sat; fee up to 4.31 sat (14%), more than --max-fee 3: \
         pay again with --max-fee 4.31",
    );
    failed(
        pay("30", &["--max-fee", "3", "--json"]),
        1,
        &format!("{swapping}; fee up to 4.31 sat (14%), more than --max-fee 3"),
    );
    failed(pay("30", &["--ask"]), 1, "--ask: no terminal to ask on");
    assert_eq!((swapped(&alice), available(&alice)), (0, (100, 0)));
    let output = pay("30", &["--json"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains(&swapping));
    let paid: Value = serde_json::from_str(&ok(output)).unwrap();
    assert_eq!(
        (paid["amount"].as_u64(), paid["hub"].as_str()),
        (Some(30), Some(to.as_str()))
    );
    let listed = json(&alice, &["history", "--kind", "swaps"]);
    assert_eq!(
        (&listed[0]["state"], &listed[0]["amount"], &listed[0]["fee"]),
        (&"done".into(), &31.into(), &1.31.into())
    );
    // Hers is done once she claimed the provider's lock; her change at A
    // comes back once it claimed hers.
    swaps.until(|r| r.stage == licash_swaps::Stage::Done);
    ok(wallet(&alice, &["resume"], None));
    assert_eq!(available_msat(&alice), (100_000 - 4_310 - 30_000, 0));
    assert_eq!(
        json(&bob, &["notes", "collect"])["received"][0]["amount"],
        30
    );

    // The provider does not answer once Alice locked: nothing paid, and
    // nothing more while the swap is under way.
    let refuse = |on| swaps.refuse.store(on, std::sync::atomic::Ordering::Relaxed);
    refuse(true);
    let under_way = format!("nothing paid: a swap to {to} is under way");
    failed(pay("20", &["--max-fee", "10"]), 1, &under_way);
    assert_eq!(
        json(&alice, &["history", "--kind", "swaps"])[0]["state"],
        "open"
    );
    failed(pay("20", &[]), 1, &under_way);
    failed(pay("20", &["--max-fee", "10"]), 1, &under_way);
    assert_eq!(swapped(&alice), 2);
    // Once it is done, at B with what it brought, swapping nothing.
    refuse(false);
    assert_eq!(json(&alice, &["resume"])["swaps"][0]["state"], "done");
    ok(pay("20", &[]));
    assert_eq!(swapped(&alice), 2);
    assert_eq!(
        json(&bob, &["notes", "collect"])["received"][0]["amount"],
        20
    );

    // Beyond what any provider swaps: refused as before.
    failed(pay("500", &["--max-fee", "100"]), 1, "no hub it names");
    assert_eq!(swapped(&alice), 2);
}

#[test]
fn what_paying_at_a_hub_not_added_leaves_there_is_shown_apart_until_added() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let relays = vec![relay];
    let a = Server::swapping_from(FEE, relays.clone());
    let b = Server::with_relays(FEE, relays.clone());
    let swaps = Swaps::start(&[&a, &b], 200);
    let secret = swaps.provider.nostr_secret().unwrap();
    announce_provider(&runtime, &relays, secret, swaps.url());
    let dir = tempfile::tempdir().unwrap();
    // Alice holds 100 at A alone; Bob's code names B, saying where it is.
    let (alice, alice_at) = party(dir.path(), "alice", Some(&a));
    let funds = serde_json::to_string(&a.pay(&address(&alice_at), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));
    let (bob, _) = party(dir.path(), "bob", Some(&b));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3 at B: the provider swaps no less than its 5 there, 1 left past the
    // payment and B's fee.
    let output = wallet(&alice, &["pay", &code, "3", "--max-fee", "20"], None);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        said.contains(&format!("{} is not a hub you added", b.url())),
        "{said}"
    );
    ok(output);
    // Its lock at A done once the provider takes it.
    swaps.until(|r| r.stage == licash_swaps::Stage::Done);
    ok(wallet(&alice, &["resume"], None));
    assert_eq!(
        json(&bob, &["notes", "collect"])["received"][0]["amount"],
        3
    );
    // What the swap cost may leave a fraction of a sat.
    let held = Msat::from_msat(available_msat(&alice).0);
    assert!(held < Msat::sats(100 - 3), "{held}");
    let text = ok(wallet(&alice, &["balance"], None));
    let apart = format!(
        "not counted  1 sat at {} (hub not added: hub add to count it)",
        b.url()
    );
    assert!(
        text.contains(&apart) && text.starts_with(&format!("balance  {held}\n")),
        "{text}"
    );

    // Added, it counts.
    ok(wallet(&alice, &["hub", "add", &b.url()], None));
    let held = held + Msat::sats(1);
    assert_eq!(available_msat(&alice), (held.msat(), 0));
    let text = ok(wallet(&alice, &["balance"], None));
    assert!(
        !text.contains("not added") && text.starts_with(&format!("balance  {held}\n")),
        "{text}"
    );
}

#[test]
fn a_tor_client_of_its_own_keeps_its_state_next_to_the_wallet() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", None);
    // Commands that reach no hub do not reach Tor either.
    let balance = json(&alice, &["--tor", "balance"]);
    assert_eq!(balance, serde_json::json!([]));
    assert!(alice.parent().unwrap().join("tor").is_dir());
    // Tor through the wallet's own client or through a proxy, not both.
    let args = ["--tor", "--proxy", "socks5h://127.0.0.1:9050", "balance"];
    failed(wallet(&alice, &args, None), 2, "cannot be used with");
}

#[test]
fn owners_deposit_on_bitcoin_through_a_provider() {
    let hub = Server::with_tweaks(FEE);
    let swaps = Swaps::depositing(&[&hub], 3_000, hub.esplora());
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let provider = swaps.url();
    // Asked for 140 in notes, within the most it locks to a client: pay
    // 341 on Bitcoin, the provider's fee and its claim's miners on top.
    let asked = wallet(
        &alice,
        &["receive", "140", "--deposit", "--via", &provider],
        None,
    );
    let stderr = String::from_utf8_lossy(&asked.stderr).into_owned();
    assert!(stderr.contains("pay exactly 341 sat"), "{stderr}");
    let uri = ok(asked).trim().to_owned();
    let (address, _) = uri
        .strip_prefix("bitcoin:")
        .and_then(|rest| rest.split_once("?amount="))
        .unwrap();
    let text = ok(wallet(&alice, &["history", "--kind", "deposits"], None));
    assert!(text.contains(&format!("via {provider}")), "{text}");
    // Paid: found once deep enough on resuming with the chain, told to the
    // provider, which locks its notes, claimed.
    let paid = hub.pay_onchain(address, 341, 1);
    let resume = || json(&alice, &["resume", "--chain", hub.esplora()]);
    assert_eq!(resume()["deposits"][0]["state"], "open");
    hub.mine(1, None);
    let resumed = resume();
    assert_eq!(resumed["deposits"][0]["state"], "received", "{resumed}");
    assert_eq!(
        resumed["deposits"][0]["funding"]["outpoint"],
        paid.to_string()
    );
    // Issued in public: refreshed for the hub's fee.
    assert_eq!(available(&alice), (139, 0));
    // The provider claims the coin, by its key path signed with the wallet.
    let mut sent = Vec::new();
    for _ in 0..100 {
        sent = hub.sent();
        if !sent.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(sent.len(), 1, "{sent:?}");
    let spent = sent[0].input.iter().map(|i| i.previous_output);
    assert!(spent.collect::<Vec<_>>().contains(&paid));
    assert_eq!(sent[0].input[0].witness.len(), 1, "by the key path");
    hub.confirm_sent();

    // A coin paid to her silent payment address, moved whole through it.
    let chain = hub.esplora().to_owned();
    let (_, sp, _) = on_bitcoin(&alice);
    hub.pay_silent(&sp, 450, 2);
    hub.round();
    let scan = ["--json", "onchain", "--chain", &chain, "scan"];
    let scanned: Value = serde_json::from_str(&ok(wallet(&alice, &scan, None))).unwrap();
    assert_eq!(values(&scanned["found"]), [450]);
    let moving = [
        "--json",
        "onchain",
        "--chain",
        &chain,
        "move",
        "--via",
        &provider,
        "--fee-rate",
        "1",
    ];
    // Asked first on a terminal, with what it gets: the coin left free if
    // declined.
    #[cfg(unix)]
    let asked = {
        let asking = [&moving[1..], &["--ask"]].concat();
        let (refused, shown) = support::answered(&alice, &asking, "n\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        shown
    };
    let moved: Value = serde_json::from_str(&ok(wallet(&alice, &moving, None))).unwrap();
    assert_eq!(
        (moved["state"].as_str(), moved["provider"].as_str()),
        (Some("open"), Some(provider.as_str()))
    );
    let amount = moved["amount"].as_u64().unwrap();
    let coin = hub.sent();
    assert_eq!((coin.len(), coin[0].output.len()), (1, 1));
    assert_eq!(coin[0].output[0].value.to_sat(), amount + 201);
    #[cfg(unix)]
    assert!(
        asked.contains(&format!("of 450 sat to {amount} sat in notes at"))
            && asked.contains(&format!("{} sat in fees", 450 - amount)),
        "{asked}"
    );
    hub.confirm_sent();
    hub.mine(1, None);
    let resumed = resume();
    let received = resumed["deposits"].as_array().unwrap();
    assert!(
        received.iter().any(|d| d["state"] == "received"),
        "{resumed}"
    );
    // What the move brought is issued in public too: refreshed for the
    // hub's fee, as the first deposit was.
    assert_eq!(available(&alice), (139 + amount - 1, 0));
}

#[test]
fn owners_pay_payment_codes_through_mailboxes_or_by_hand() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::with_relays(FEE, vec![relay]);
    let plain = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));

    // Bob's code names his hub and his mailbox on its relays; as a QR
    // code, in upper case. His code on Bitcoin, his silent payment address
    // and a fallback address, names no hub.
    let code = json(&bob, &["receive"]);
    assert_eq!(
        (code["mailbox"].as_bool(), code["onchain"].as_bool()),
        (Some(true), Some(false))
    );
    let text = code["code"].as_str().unwrap().to_owned();
    assert!(text.starts_with("licash:tlicash1q"), "{text}");
    let onchain = ok(wallet(&bob, &["receive", "--qr", "--onchain"], None));
    let onchain = onchain.trim();
    assert!(
        onchain.starts_with("BITCOIN:BCRT1P")
            && onchain.contains("?SP=TSP1Q")
            && !onchain.contains("LICASH"),
        "{onchain}"
    );
    let qr = ok(wallet(&bob, &["receive", "--qr"], None))
        .trim()
        .to_owned();
    assert!(qr.starts_with("LICASH:TLICASH1Q"), "{qr}");

    // Alice pays it: sent to his mailbox, nothing to hand over. Of her
    // three notes received, it is well within what the relay takes.
    let output = wallet(&alice, &["--json", "pay", &qr, "30"], None);
    let diagnostic = String::from_utf8_lossy(&output.stderr).into_owned();
    let paid: Value = serde_json::from_str(&ok(output)).unwrap();
    assert_eq!(
        diagnostic,
        format!("payment {}\n", paid["id"].as_str().unwrap())
    );
    assert_eq!(
        (paid["amount"].as_u64(), paid["relays"].as_u64()),
        (Some(30), Some(1))
    );
    assert_eq!(available(&alice), (69, 0));
    let got = json(&bob, &["notes", "collect"]);
    assert_eq!(got["received"][0]["amount"], 30);
    assert_eq!(available(&bob), (30, 0));
    // Each payment is taken once.
    assert_eq!(
        json(&bob, &["notes", "collect"])["received"],
        serde_json::json!([])
    );
    assert_eq!(
        ok(wallet(&bob, &["notes", "collect"], None)).trim(),
        "nothing new"
    );

    // What the code asks for, unless told otherwise; more than she holds
    // and its fee is not paid: the code says nothing of Bitcoin.
    assert!(!text.contains('?'), "{text}");
    let asking = format!("{text}?amount=20");
    assert_eq!(json(&bob, &["receive", "20"])["code"], asking.as_str());
    // A payment piped in is not taken unless asked for with `-`.
    let shown = ok(wallet(&bob, &["receive"], Some("{}")));
    assert_eq!(shown.trim(), text);
    let output = wallet(&alice, &["pay", &asking], None);
    let handed = match too_large_to_mail(&output) {
        None => {
            assert!(
                output.stderr.is_empty(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                ok(output),
                "sent to mailbox  20 sat\nfee              up to 1 sat (5%)\n"
            );
            None
        }
        Some(said) => {
            assert!(
                said.ends_with(
                    "payment ready  20 sat\nfee            up to 1 sat (5%)\n\
                     Hand the payment to the recipient.\n"
                ),
                "{said}"
            );
            Some(ok(output))
        }
    };
    failed(
        wallet(&alice, &["pay", &asking, "21"], None),
        1,
        "asks for 20 sat, not 21 sat",
    );
    failed(
        wallet(&alice, &["pay", &text], None),
        1,
        "the code does not say",
    );
    let unpaid = wallet(&alice, &["pay", &qr, "49"], None);
    failed(unpaid.clone(), 1, "holding 49 sat and the fee");
    assert!(!String::from_utf8_lossy(&unpaid.stderr).contains("on Bitcoin"));
    match handed {
        None => assert_eq!(
            json(&bob, &["notes", "collect"])["received"][0]["amount"],
            20
        ),
        Some(payment) => {
            let received = ok(wallet(&bob, &["--json", "receive", "-"], Some(&payment)));
            let received: Value = serde_json::from_str(&received).unwrap();
            assert_eq!(received["amount"], 20);
        }
    }

    // Technical identity is available when asked, not in the default result.
    let detailed = wallet(&alice, &["pay", &text, "1", "--details"], None);
    let said = String::from_utf8_lossy(&detailed.stderr).into_owned();
    let id = said.lines().next().unwrap();
    assert_eq!(id.strip_prefix("payment ").unwrap().len(), 64);
    match too_large_to_mail(&detailed) {
        None => {
            assert_eq!(said, format!("{id}\n"));
            assert_eq!(
                ok(detailed),
                format!(
                    "sent to mailbox  1 sat\nfee              up to 1 sat (100%)\nhub              {}\n",
                    hub.url()
                )
            );
        }
        Some(said) => {
            assert!(
                said.ends_with(
                    "payment ready  1 sat\nfee            up to 1 sat (100%)\n\
                     Hand the payment to the recipient.\n"
                ),
                "{said}"
            );
            let payment = ok(detailed);
            let received = ok(wallet(&bob, &["--json", "receive", "-"], Some(&payment)));
            let received: Value = serde_json::from_str(&received).unwrap();
            assert_eq!(received["amount"], 1);
        }
    }

    // Carol's hub names no relays: her code has no mailbox, and the
    // payment is handed over. Alice trusts it, and pays there.
    let (carol, _) = party(dir.path(), "carol", Some(&plain));
    let code = json(&carol, &["receive"]);
    assert_eq!(code["mailbox"], false);
    failed(
        wallet(&alice, &["pay", code["code"].as_str().unwrap(), "5"], None),
        1,
        "no hub it names",
    );
    json(&alice, &["hub", "add", &plain.url()]);
    let funding = serde_json::to_string(&plain.pay(&address(&alice_address), 10)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let output = wallet(&alice, &["pay", code["code"].as_str().unwrap(), "5"], None);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        said.contains("payment ready  5 sat\nfee            up to 1 sat (20%)"),
        "{said}"
    );
    assert!(
        said.contains("Hand the payment to the recipient."),
        "{said}"
    );
    let payment = ok(output);
    let received = ok(wallet(&carol, &["--json", "receive", "-"], Some(&payment)));
    let received: Value = serde_json::from_str(&received).unwrap();
    assert_eq!(received["amount"], 5);
    failed(
        wallet(&carol, &["notes", "collect"], None),
        1,
        "no hub trusted names mailbox relays",
    );
}

/// What the payer said of `paid`, a payment to a mailbox, if it was too
/// large to mail and is to be handed over: shaping may make a payment of
/// many notes larger than the relay takes. None if it was not.
fn too_large_to_mail(paid: &Output) -> Option<String> {
    let said = String::from_utf8_lossy(&paid.stderr).into_owned();
    let warned = said
        .split_once("warning: not sent to the payee's mailbox (too large to mail, ")?
        .1;
    let kb: usize = warned.split(' ').next().unwrap().parse().unwrap();
    assert!(kb > 64, "{said}");
    assert!(
        warned.contains("event size (")
            && warned.contains("exceeds maximum allowed size (65536 bytes)"),
        "{said}"
    );
    Some(said)
}

/// Time passes for the payments `file` delivers: `by` seconds.
fn later(file: &Path, by: i64) {
    let db = rusqlite::Connection::open(file).unwrap();
    db.execute_batch(&format!(
        "UPDATE deliveries SET kept_at = kept_at - {by}, mail_at = mail_at - {by};
         UPDATE sends SET created_at = created_at - {by}, done_at = done_at - {by};"
    ))
    .unwrap();
}

/// A payment's steps and requests are timed in its diagnostics, asked for:
/// each step as it ends, each request by its path, bytes and time.
#[test]
fn a_payment_tells_how_long_each_step_and_request_took_when_asked() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();

    let filter = "warn,licash_wallet=debug,licash_transport=debug";
    let output = support::wallet_logged(&alice, &["pay", &code, "30"], filter);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(
        ok(output),
        "kept at hub      30 sat\nfee              up to 1 sat (3.3%)\n"
    );
    let events: Vec<Value> = said
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let closed = |step: &str| {
        events.iter().any(|e| {
            e["fields"]["message"] == "close"
                && e["span"]["name"] == step
                && e["fields"]["time.busy"].is_string()
                && e["fields"]["time.idle"].is_string()
        })
    };
    for step in ["plan", "send"] {
        assert!(closed(step), "{step} in {said}");
    }
    // Its change opened and kept once released: counts and times alone.
    let kept = events
        .iter()
        .find(|e| e["fields"]["message"] == "released change kept")
        .unwrap_or_else(|| panic!("change kept in {said}"));
    for field in ["inputs", "outputs", "change", "opened_ms", "written_ms"] {
        assert!(kept["fields"][field].is_u64(), "{field} in {kept}");
    }
    let asked = |path: &str| {
        events.iter().find(|e| {
            e["fields"]["message"] == "asked"
                && e["fields"]["method"] == "POST"
                && e["fields"]["path"] == path
        })
    };
    for path in ["/v1/offer", "/v1/release"] {
        let asked = asked(path).unwrap_or_else(|| panic!("{path} in {said}"));
        assert_eq!(asked["fields"]["status"], 200, "{asked}");
        assert!(asked["fields"]["sent"].as_u64().unwrap() > 0, "{asked}");
        assert!(asked["fields"]["ms"].is_u64(), "{asked}");
        // In the payment's lane.
        assert!(
            asked["fields"]["lane"]
                .as_str()
                .unwrap()
                .starts_with("Some("),
            "{asked}"
        );
    }
    let lane = |path: &str| asked(path).unwrap()["fields"]["lane"].clone();
    assert_eq!(lane("/v1/offer"), lane("/v1/release"));
}

/// A payment to a code naming no mailbox, kept at its hub, is said kept
/// there: the hub's inbox is the payee's only way to it.
#[test]
fn a_payment_kept_for_a_code_of_no_mailbox_is_said_kept_at_the_hub() {
    let hub = Server::keeping(FEE, Vec::new());
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"]);
    assert_eq!(code["mailbox"], false);

    let output = wallet(&alice, &["pay", code["code"].as_str().unwrap(), "30"], None);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        said.contains("Kept at the hub for the recipient to collect within 1461 days"),
        "{said}"
    );
    assert_eq!(
        ok(output),
        "kept at hub      30 sat\nfee              up to 1 sat (3.3%)\n"
    );
    let got = json(&bob, &["notes", "collect"]);
    assert_eq!(got["received"][0]["amount"], 30);
}

/// A hub asking 2 sat in all to keep a payment has it paid by default, the
/// fee said so; refused within a lower `--max-fee`; and left out with
/// `--no-keep`, the payment then mailed at once.
#[test]
fn what_a_hub_asks_to_keep_a_payment_is_paid_as_its_fee_unless_skipped() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping_for(FEE, vec![relay], Msat::sats(2));
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_eq!(
        ok(wallet(&alice, &["pay", &code, "30"], None)),
        "kept at hub      30 sat\nfee              up to 2 sat (6.7%)\n"
    );
    assert_eq!(available(&alice), (68, 0));
    let refused = wallet(&alice, &["pay", &code, "10", "--max-fee", "1"], None);
    assert!(!refused.status.success());
    assert_eq!(available(&alice), (68, 0));

    let output = wallet(&alice, &["pay", &code, "10", "--no-keep"], None);
    let mut expected = vec![30];
    match too_large_to_mail(&output) {
        None => {
            assert_eq!(
                ok(output),
                "sent to mailbox  10 sat\nfee              up to 1 sat (10%)\n"
            );
            expected.insert(0, 10);
        }
        // Not mailed: written out, Bob not handed it here.
        Some(_) => drop(ok(output)),
    }
    assert_eq!(available(&alice), (57, 0));
    let got = json(&bob, &["notes", "collect"]);
    let mut amounts: Vec<_> = (got["received"].as_array().unwrap().iter())
        .map(|r| r["amount"].as_u64().unwrap())
        .collect();
    amounts.sort();
    assert_eq!(amounts, expected);
}

/// A hub asking more to keep a payment than its payer's wallet learned
/// keeps the next payment not: the wallet then learns what it asks, and
/// pays it for the one after.
#[test]
fn a_wallet_learns_a_hub_asking_more_to_keep_a_payment_once_one_is_not_kept() {
    let mut hub = Server::keeping(FEE, Vec::new());
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(json(&alice, &["pay", &code, "5"])["kept"], true);

    hub.keep_for(Msat::sats(3));
    // Paid as learned before, 1 sat: not kept, written out to hand over.
    let paid = json(&alice, &["pay", &code, "5"]);
    assert!(paid["signed"].is_string(), "{paid}");
    assert_eq!(json(&alice, &["pay", &code, "5"])["kept"], true);
    // 5 and 1, 5 and 1, then 5 and 3.
    assert_eq!(available(&alice), (80, 0));
}

/// `--collect-min` leaves payments paying less at the hub, uncollected.
#[test]
fn payments_under_the_least_collected_are_left_uncollected() {
    let hub = Server::keeping(FEE, Vec::new());
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    for amount in ["2", "5"] {
        ok(wallet(&alice, &["pay", &code, amount], None));
    }

    let got = json(&bob, &["--collect-min", "3", "notes", "collect"]);
    let received = got["received"].as_array().unwrap();
    assert_eq!(received.len(), 1, "{got}");
    assert_eq!(received[0]["amount"], 5);
    assert_eq!(available(&bob), (5, 0));
}

#[test]
fn payments_to_codes_are_kept_at_the_hub_and_mailed_only_if_not_collected_within_the_hour() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();

    // Alice pays: kept at the hub, not yet collected, nothing mailed.
    let output = wallet(&alice, &["pay", &code, "30"], None);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        said.contains("Kept at the hub, not yet collected"),
        "{said}"
    );
    assert_eq!(
        ok(output),
        "kept at hub      30 sat\nfee              up to 1 sat (3.3%)\n"
    );
    assert_eq!(available(&alice), (69, 0));
    let delivered = json(&alice, &["payment", "deliver"]);
    assert_eq!(delivered["mailed"], serde_json::json!([]));
    assert_eq!(delivered["delivering"], 1);

    // Bob collects it there: Alice hears so through the hub, and mails
    // nothing, even once the hour is over.
    let got = json(&bob, &["notes", "collect"]);
    assert_eq!(got["received"][0]["amount"], 30);
    assert_eq!(available(&bob), (30, 0));
    assert_eq!(
        json(&bob, &["notes", "collect"])["received"],
        serde_json::json!([])
    );
    later(&alice, 3_601);
    let delivered = json(&alice, &["payment", "deliver"]);
    assert_eq!(delivered["mailed"], serde_json::json!([]));
    assert_eq!(delivered["delivering"], 0);
    assert_eq!(
        ok(wallet(&alice, &["payment", "deliver"], None)).trim(),
        "nothing to deliver"
    );

    // One he does not collect within the hour is mailed to his mailbox.
    let paid = json(&alice, &["pay", &code, "20"]);
    assert_eq!(
        (paid["amount"].as_u64(), paid["kept"].as_bool()),
        (Some(20), Some(true))
    );
    assert!(json(&alice, &["payment", "deliver"])["mailed"]
        .as_array()
        .unwrap()
        .is_empty());
    later(&alice, 3_601);
    let delivered = json(&alice, &["payment", "deliver"]);
    match delivered["failed"][0]["reason"].as_str() {
        // Shaping may make a payment of many notes larger than the relay
        // takes: not mailed, still kept at the hub for him.
        Some(why) if why.starts_with("too large to mail, ") => {
            assert_eq!(delivered["failed"][0]["id"], paid["id"]);
            assert!(
                why.contains("exceeds maximum allowed size (65536 bytes)"),
                "{why}"
            );
            assert_eq!(delivered["mailed"], serde_json::json!([]));
            assert_eq!(delivered["delivering"], 1);
        }
        _ => {
            assert_eq!(delivered["mailed"][0]["id"], paid["id"]);
            assert_eq!(delivered["mailed"][0]["relays"], 1);
            assert_eq!(delivered["delivering"], 0);
        }
    }
    // Taken once, from his mailbox or the hub.
    let got = json(&bob, &["notes", "collect"]);
    assert_eq!(got["received"].as_array().unwrap().len(), 1, "{got}");
    assert_eq!(got["received"][0]["amount"], 20);
    assert_eq!(
        json(&bob, &["notes", "collect"])["received"],
        serde_json::json!([])
    );
    assert_eq!(available(&bob), (50, 0));
}

#[test]
fn a_payment_to_a_code_tells_its_payee_a_note_and_who_paid() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay.clone()]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let alices = json(&alice, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();

    let args = [
        "pay",
        &code,
        "30",
        "--note",
        " for the  pizza",
        "--share-code",
    ];
    let paid = json(&alice, &args);
    assert_eq!(paid["kept"], true);
    let got = json(&bob, &["notes", "collect"]);
    let received = &got["received"][0];
    assert_eq!(received["note"], "for the pizza");
    let from = received["from"].as_str().unwrap();
    assert!(alices.ends_with(from), "{alices} {from}");
    let listed = ok(wallet(&bob, &["history", "--kind", "received"], None));
    assert!(listed.contains("\"for the pizza\"  from "), "{listed}");
    assert_eq!(json(&alice, &["history"])[0]["note"], "for the pizza");
    // A note says nothing more than words.
    failed(
        wallet(&alice, &["pay", &code, "5", "--note", "a\u{202e}b"], None),
        1,
        "reordering",
    );

    // A hub keeping no payments keeps no note: refused, nothing paid.
    let plain = Server::with_relays(FEE, vec![relay]);
    let (carol, carol_address) = party(dir.path(), "carol", Some(&plain));
    let (dave, _) = party(dir.path(), "dave", Some(&plain));
    let funding = serde_json::to_string(&plain.pay(&address(&carol_address), 100)).unwrap();
    ok(wallet(&carol, &["receive", "-"], Some(&funding)));
    let code = json(&dave, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    failed(
        wallet(&carol, &["pay", &code, "30", "--note", "hi"], None),
        1,
        "keeps no note with a payment",
    );
    assert_eq!(available(&carol), (100, 0));
}

#[test]
fn a_code_with_a_reference_and_a_memo_is_paid_with_the_reference_as_its_note() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));

    let made = json(
        &bob,
        &[
            "receive",
            "30",
            "--ref",
            "Order-7",
            "--memo",
            "Two  pizzas & tea",
        ],
    );
    let code = made["code"].as_str().unwrap().to_owned();
    let parsed: licash_wallet::PaymentCode = code.parse().unwrap();
    assert_eq!(parsed.reference.as_deref(), Some("order-7"));
    assert_eq!(parsed.memo.as_deref(), Some("Two pizzas & tea"));
    assert_eq!(parsed.amount, Some(Msat::sats(30)));
    assert!(
        code.contains("&ref=order-7&memo=Two+pizzas+%26+tea"),
        "{code}"
    );

    // Nothing paid when the payer's note says otherwise, or the payment
    // would not be kept at the hub.
    failed(
        wallet(&alice, &["pay", &code, "--note", "other"], None),
        1,
        "sets the note to its reference",
    );
    failed(
        wallet(&alice, &["pay", &code, "--no-keep"], None),
        1,
        "--no-keep",
    );
    assert_eq!(available(&alice), (100, 0));

    let shown = wallet(&alice, &["pay", &code, "--note", " order-7 "], None);
    assert!(shown.status.success(), "{shown:?}");
    let stderr = String::from_utf8_lossy(&shown.stderr);
    assert!(stderr.contains("memo        Two pizzas & tea"), "{stderr}");
    assert!(stderr.contains("reference   order-7"), "{stderr}");
    assert_eq!(available(&bob), (0, 0));

    let got = json(&bob, &["notes", "collect"]);
    assert_eq!(got["received"][0]["note"], "order-7");
    assert_eq!(json(&alice, &["history"])[0]["note"], "order-7");

    let again = json(&alice, &["pay", &code]);
    assert_eq!(again["kept"], true);
    assert_eq!(again["reference"], "order-7");
    assert_eq!(again["memo"], "Two pizzas & tea");
    let got = json(&bob, &["notes", "collect"]);
    assert_eq!(got["received"][0]["note"], "order-7");
    let listed = ok(wallet(&bob, &["history", "--kind", "received"], None));
    assert!(listed.contains("\"order-7\""), "{listed}");
}

#[test]
fn receive_refuses_a_reference_or_memo_where_a_code_has_no_use_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Server::with_relays(FEE, vec![]);
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let conflicts: [&[&str]; 5] = [
        &["receive", "5", "--lightning", "--ref", "a"],
        &["receive", "--onchain", "--ref", "a"],
        &["receive", "--onchain", "--memo", "a"],
        &["receive", "5", "--deposit", "--memo", "a"],
        &["receive", "--address", "--ref", "a"],
    ];
    for args in conflicts {
        let output = wallet(&bob, args, None);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
    failed(
        wallet(&bob, &["receive", "--ref", "no spaces"], None),
        1,
        "reference",
    );
    failed(
        wallet(&bob, &["receive", "--memo", "a\u{202e}b"], None),
        1,
        "memo",
    );
    let plain = json(&bob, &["receive", "--memo", "hi"]);
    assert!(plain["code"].as_str().unwrap().ends_with("?memo=hi"));
}

#[test]
fn an_extra_code_is_paid_apart_from_the_wallets_own_and_paid_on_to_it() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    assert!(ok(wallet(&bob, &["code", "list"], None)).contains("no extra codes"));

    let made = json(&bob, &["code", "new", " Bob  online"]);
    assert_eq!(
        (made["index"].as_u64(), made["label"].as_str()),
        (Some(1), Some("Bob online"))
    );
    let extra = made["code"].as_str().unwrap().to_owned();
    let shown = json(&bob, &["receive", "--extra", "1"]);
    assert_eq!(shown["code"], extra.as_str());
    assert_eq!(shown["mailbox"], false);
    let own = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(own, extra);

    // Alice tells it who pays: an extra code of her own, not her wallet's.
    json(&alice, &["code", "new", "Alice online"]);
    let alices = json(&alice, &["receive", "--extra", "1"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let args = ["pay", &extra, "30", "--note", "hi", "--share-extra", "1"];
    // No mailbox named: kept at the hub, its only way to the payee, and
    // not printed (`payment show` writes it out to hand over).
    let kept = json(&alice, &args);
    assert_eq!(kept["kept"], true, "{kept}");
    assert!(kept.get("signed").is_none(), "{kept}");

    let got = json(&bob, &["notes", "collect"]);
    let at = &got["at_codes"][0];
    assert_eq!(
        (at["code"].as_u64(), at["amount"].as_u64()),
        (Some(1), Some(30))
    );
    assert_eq!(at["note"], "hi");
    assert!(alices.ends_with(at["from"].as_str().unwrap()), "{at}");
    // Paid on to Bob's own code, less the hub's fee, and taken.
    let moved = got["received"][0]["amount"].as_u64().unwrap();
    assert!(moved < 30 && moved > 0, "{got}");
    assert_eq!(available(&bob), (moved, 0));
    let listed = json(&bob, &["code", "list"]);
    let first = &listed["codes"][0];
    assert_eq!(
        (first["received"].as_u64(), first["fees"].as_u64()),
        (Some(30), Some(30 - moved))
    );
    assert!(json(&bob, &["notes", "collect"])["at_codes"]
        .as_array()
        .unwrap()
        .is_empty());
    failed(
        wallet(&bob, &["receive", "--extra", "2"], None),
        1,
        "no extra code 2",
    );
}

#[test]
fn paying_a_code_does_not_wait_for_older_payments_to_be_mailed() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let older = json(&alice, &["pay", &code, "30"]);
    later(&alice, 3_601);

    // The next payment stays on the hub path even with overdue mail.
    assert_eq!(json(&alice, &["pay", &code, "20"])["kept"], true);
    let db = rusqlite::Connection::open(&alice).unwrap();
    let mailed: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM deliveries WHERE mailed_at IS NOT NULL OR tries > 0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(mailed, 0, "pay must not contact relays for older receipts");

    // A delivery run still mails the overdue receipt, not the new one.
    let delivered = json(&alice, &["payment", "deliver"]);
    assert_eq!(delivered["mailed"][0]["id"], older["id"]);
    assert_eq!(delivered["delivering"], 1);
}

#[test]
fn a_wallet_watching_collects_what_it_is_paid_and_mails_what_is_due() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let paid = json(&alice, &["pay", &code, "30"]);
    later(&alice, 3_601);

    let watching = |file: &Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_licash-wallet"))
            .args([
                "--wallet",
                file.to_str().unwrap(),
                "--json",
                "watch",
                "--every",
                "1",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    // Stopped if it says too little: its output ends.
    let watchdog = |child: &std::process::Child| {
        let pid = child.id().to_string();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(60));
            let _ = std::process::Command::new("kill")
                .args(["-9", &pid])
                .status();
        });
    };
    // Each says what it did, a line each: Alice mails it, Bob takes it.
    let lines = |child: &mut std::process::Child, n: usize| {
        use std::io::BufRead;
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let lines: Vec<Value> = out
            .lines()
            .take(n)
            .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
            .collect();
        child.kill().unwrap();
        child.wait().unwrap();
        lines
    };
    let mut alice_watching = watching(&alice);
    watchdog(&alice_watching);
    let said = lines(&mut alice_watching, 1);
    assert_eq!(said[0]["mailed"]["id"], paid["id"]);
    let mut bob_watching = watching(&bob);
    watchdog(&bob_watching);
    let said = lines(&mut bob_watching, 1);
    assert_eq!(said[0]["received"]["amount"], 30);
    assert_eq!(available(&bob), (30, 0));
}

#[test]
fn a_short_command_collects_in_the_background_for_the_next_history() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::keeping(FEE, vec![relay]);
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_address) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let funding = serde_json::to_string(&hub.pay(&address(&alice_address), 100)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funding)));
    let code = json(&bob, &["receive"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(json(&alice, &["pay", &code, "30"])["kept"], true);
    assert_eq!(
        json(&bob, &["history", "--kind", "received"]),
        serde_json::json!([])
    );

    let result = support::wallet_command(&bob, &["--json", "receive", "--address"], None, true);
    assert!(serde_json::from_str::<Value>(&ok(result)).unwrap()["address"].is_string());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let history = ok(wallet(&bob, &["history"], None));
        if history.contains("received  30 sat") {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{history}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn a_background_collection_failure_is_warned_on_the_next_command() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    ok(support::wallet_command(&alice, &["history"], None, true));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // Use the opt-in helper only after the detached worker has written its
    // warning, so a second background run cannot mask the first one's result.
    let status = alice.with_extension("sqlite.collect");
    let saved = || {
        std::fs::File::options()
            .read(true)
            .write(true)
            .open(&status)
            .is_ok_and(|file| file.try_lock().is_ok() && file.metadata().is_ok_and(|m| m.len() > 0))
    };
    while !saved() {
        assert!(std::time::Instant::now() < deadline, "no saved warning");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let result = support::wallet_command(&alice, &["notes", "collect"], None, true);
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("warning: background collection failed"),
        "{:?}",
        result.stderr
    );
}

/// What `history` of a wallet with no hubs (so, a background pass that
/// saves nothing) tells on stderr, `args` before it, when the wallet's
/// saved background warnings hold `saved` (none if None), and what is left
/// of them.
fn told_of_saved_warnings(name: &str, saved: Option<&[u8]>, args: &[&str]) -> (String, u64) {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), name, None);
    let status = alice.with_extension("sqlite.collect");
    if let Some(saved) = saved {
        let mut options = std::fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        std::io::Write::write_all(&mut options.open(&status).unwrap(), saved).unwrap();
    }
    let all: Vec<&str> = args.iter().copied().chain(["history"]).collect();
    let result = support::wallet_command(&alice, &all, None, true);
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert!(result.status.success(), "{stderr}");
    let left = std::fs::metadata(&status).map_or(0, |meta| meta.len());
    (stderr, left)
}

const KEPT: &str =
    "the payments kept at http://example.onion not looked through (hub is unavailable): looked through again next time";

/// A warning a background pass saved is told by a command of the route the
/// pass had, each of its states: none saved, a file of the previous version
/// (no route), one of the current, one unreadable.
#[test]
fn a_saved_background_warning_is_told_only_on_the_route_it_came_from() {
    let proxy = ["--proxy", "socks5h://127.0.0.1:9"];
    let credentials = ["--proxy", "socks5h://user:secret@127.0.0.1:9"];

    // Absent: nothing to tell.
    let (stderr, _) = told_of_saved_warnings("absent", None, &[]);
    assert!(!stderr.contains("warning:"), "{stderr}");

    // Written by the previous version: no route, told as from an earlier check.
    let old = format!("{KEPT}\n");
    for (name, args) in [("old-direct", &[][..]), ("old-proxy", &proxy[..])] {
        let (stderr, left) = told_of_saved_warnings(name, Some(old.as_bytes()), args);
        assert!(
            stderr.contains(&format!("warning: from an earlier check: {KEPT}")),
            "{stderr}"
        );
        assert_eq!(left, 0, "told, so no longer saved");
    }

    // Written by this version: told on its own route, as it is.
    let direct = format!("#route direct\n{KEPT}\n");
    let (stderr, left) = told_of_saved_warnings("same", Some(direct.as_bytes()), &[]);
    assert!(stderr.contains(&format!("warning: {KEPT}")), "{stderr}");
    assert_eq!(left, 0);
    let proxied = format!("#route proxy socks5h://127.0.0.1:9\n{KEPT}\n");
    let (stderr, _) = told_of_saved_warnings("same-proxy", Some(proxied.as_bytes()), &credentials);
    assert!(stderr.contains(&format!("warning: {KEPT}")), "{stderr}");

    // Of another route: dropped without a word, and no longer saved.
    for (name, saved, args) in [
        ("other-proxy", &direct, &proxy[..]),
        ("other-direct", &proxied, &[][..]),
    ] {
        let (stderr, left) = told_of_saved_warnings(name, Some(saved.as_bytes()), args);
        assert!(!stderr.contains("warning:"), "{stderr}");
        assert!(!stderr.contains("onion"), "{stderr}");
        assert_eq!(left, 0);
    }

    // Not text: told as it is read, no worse than before, never failing.
    let (stderr, _) = told_of_saved_warnings("corrupt", Some(&[0xff, 0xfe, 0, 1]), &[]);
    assert!(!stderr.contains("could not read"), "{stderr}");
}

#[test]
fn a_foreground_command_skips_a_busy_collector() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", None);
    let status = alice.with_extension("sqlite.collect");
    let mut options = std::fs::File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options.open(status).unwrap();
    lock.try_lock().unwrap();

    let (sent, received) = std::sync::mpsc::channel();
    let command = std::thread::spawn(move || {
        let output =
            support::wallet_command(&alice, &["--json", "receive", "--address"], None, true);
        sent.send(output).ok();
    });
    let output = received.recv_timeout(std::time::Duration::from_secs(5));
    drop(lock);
    command.join().unwrap();
    let result = output.expect("the foreground command waited for the collector");
    assert!(result.stderr.is_empty(), "{:?}", result.stderr);
    assert!(serde_json::from_str::<Value>(&ok(result)).unwrap()["address"].is_string());
}

/// The fallback and silent payment addresses of `file`'s code.
fn on_bitcoin(file: &Path) -> (String, String, String) {
    let text = json(file, &["receive", "--onchain"])["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let code: licash_wallet::PaymentCode = text.parse().unwrap();
    let address = code.address.unwrap().assume_checked().to_string();
    (address, code.silent.unwrap().to_string(), text)
}

fn values(coins: &Value) -> Vec<u64> {
    let mut values: Vec<u64> = coins
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].as_u64().unwrap())
        .collect();
    values.sort();
    values
}

/// A wallet of a new seed made with a chain to read looks for its coins
/// from the chain's tip: no earlier block holds any. On Mutinynet a first
/// scan from the first block its hubs served tweaks of took 40 minutes.
/// Made without one, or the chain not answering, it looks from there as
/// before.
#[test]
fn a_new_wallet_made_with_a_chain_looks_for_its_coins_from_its_tip() {
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let chain = hub.esplora().to_owned();
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let (fallback, sp, _) = on_bitcoin(&bob);
    hub.pay_onchain(&fallback, 3_000, 1);
    hub.pay_silent(&sp, 2_500, 2);
    hub.round();
    let scan = |file: &Path| -> Value {
        let all = ["--json", "onchain", "--chain", &chain, "scan"];
        serde_json::from_str(&ok(wallet(file, &all, None))).unwrap()
    };
    let carol = dir.path().join("carol").join("wallet.sqlite");
    let created = json(&carol, &["init", "--chain", &chain]);
    assert_eq!(created["from"], hub.height());
    ok(wallet(&carol, &["hub", "add", &hub.url()], None));
    let dave = dir.path().join("dave").join("wallet.sqlite");
    let unknown = wallet(
        &dave,
        &["--json", "init", "--chain", "http://127.0.0.1:9"],
        None,
    );
    let stderr = String::from_utf8_lossy(&unknown.stderr).into_owned();
    let created: Value = serde_json::from_str(&ok(unknown)).unwrap();
    assert_eq!(created["from"], Value::Null);
    assert!(stderr.contains("no chain tip"), "{stderr}");
    ok(wallet(&dave, &["hub", "add", &hub.url()], None));
    for file in [&carol, &dave] {
        let (_, sp, _) = on_bitcoin(file);
        hub.pay_silent(&sp, 1_500, 3);
    }
    hub.round();
    let (carols, daves) = (scan(&carol), scan(&dave));
    assert_eq!(values(&carols["found"]), [1_500]);
    assert_eq!(values(&daves["found"]), [1_500]);
    let fetched = |scanned: &Value| scanned["fetched"].as_u64().unwrap();
    assert!(fetched(&carols) < fetched(&daves), "{carols} {daves}");
}

/// A chain of another network than the wallet's, as `LICASH_WALLET_CHAIN`
/// may name: its tip kept would hide every block of the wallet's own. None
/// kept, warned; a chain not a URL refused, no wallet made.
#[test]
fn a_new_wallet_keeps_no_tip_of_another_networks_chain() {
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let chain = hub.esplora().to_owned();
    let erin = dir.path().join("erin").join("wallet.sqlite");
    let args = ["--json", "init", "--network", "signet", "--chain", &chain];
    let made = wallet(&erin, &args, None);
    let stderr = String::from_utf8_lossy(&made.stderr).into_owned();
    let created: Value = serde_json::from_str(&ok(made)).unwrap();
    assert_eq!(created["from"], Value::Null);
    assert!(
        stderr.contains("a chain of regtest, not signet"),
        "{stderr}"
    );
    // No hub serving tweaks, nothing kept: the block to look from asked.
    failed(
        wallet(&erin, &["onchain", "--chain", &chain, "scan"], None),
        1,
        "--from",
    );
    let frank = dir.path().join("frank").join("wallet.sqlite");
    failed(
        wallet(&frank, &["init", "--chain", "nowhere"], None),
        1,
        "--chain",
    );
    assert!(!frank.exists());
}

/// A wallet made with a chain, paid at its fallback address before it
/// trusts a hub: found from its tip, without tweaks.
#[test]
fn a_new_wallet_made_with_a_chain_finds_its_fallback_coin_before_any_hub() {
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let chain = hub.esplora().to_owned();
    hub.mine(3, None);
    let gina = dir.path().join("gina").join("wallet.sqlite");
    let created = json(&gina, &["init", "--chain", &chain]);
    assert_eq!(created["from"], hub.height());
    let (fallback, _, _) = on_bitcoin(&gina);
    hub.pay_onchain(&fallback, 3_000, 1);
    let all = ["--json", "onchain", "--chain", &chain, "scan"];
    let scanned: Value = serde_json::from_str(&ok(wallet(&gina, &all, None))).unwrap();
    assert_eq!(values(&scanned["found"]), [3_000]);
}

#[test]
fn coins_paid_on_bitcoin_are_found_spent_and_moved_to_notes() {
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let chain = hub.esplora().to_owned();
    let onchain = |file: &Path, args: &[&str]| {
        let mut all = vec!["onchain", "--chain", &chain];
        all.extend(args);
        wallet(file, &all, None)
    };
    let scan = |file: &Path| -> Value {
        let all = ["--json", "onchain", "--chain", &chain, "scan"];
        serde_json::from_str(&ok(wallet(file, &all, None))).unwrap()
    };
    failed(wallet(&alice, &["onchain", "scan"], None), 1, "--chain");
    assert_eq!(json(&alice, &["onchain", "coins"]), serde_json::json!([]));

    // Paid at her fallback address and at her silent payment address.
    let (fallback, sp, _) = on_bitcoin(&alice);
    assert!(fallback.starts_with("bcrt1p"), "{fallback}");
    hub.pay_onchain(&fallback, 3_000, 1);
    hub.pay_silent(&sp, 2_500, 2);
    hub.round();
    let scanned = scan(&alice);
    assert_eq!(values(&scanned["found"]), [2_500, 3_000]);
    assert_eq!(scanned["next"], hub.height() + 1);
    assert_eq!(scan(&alice)["found"], serde_json::json!([]));
    // Found before, held still: a scan finding nothing says so.
    let again = ok(onchain(&alice, &["scan"]));
    assert!(
        again.starts_with("found 0 coins of 0 sat, 0 spent;")
            && again.ends_with("; holding 2 coins of 5,500 sat\n"),
        "{again}"
    );
    let coins = ok(wallet(&alice, &["onchain", "coins"], None));
    assert!(coins.ends_with("total  5,500 sat\n"), "{coins}");
    // The balance shows them apart from its total and its JSON rows,
    // without reading the chain.
    let notes = json(&alice, &["balance"]);
    let text = ok(wallet(&alice, &["balance"], None));
    assert!(
        text.contains("\non Bitcoin  5,500 sat in 2 coins (onchain move to count it)\n"),
        "{text}"
    );
    assert!(!text.starts_with("balance  5,500 sat"), "{text}");
    assert_eq!(json(&alice, &["balance"]), notes);
    // The address paid gives way to the next.
    assert_ne!(on_bitcoin(&alice).0, fallback);

    // She pays Bob's code on Bitcoin, at his silent payment address: he
    // finds it, she her change.
    let (_, _, code) = on_bitcoin(&bob);
    failed(onchain(&alice, &["send", &code]), 1, "an AMOUNT or --all");
    let mainnet = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
    failed(
        onchain(&alice, &["send", mainnet, "1000"]),
        1,
        "not an address on regtest",
    );
    // Asked first on a terminal, with the miners' fee: nothing spent if
    // declined.
    #[cfg(unix)]
    let asked = {
        let sending = ["onchain", "--chain", &chain, "send", &code, "1500"];
        let asking = [&sending[..], &["--fee-rate", "2", "--ask"]].concat();
        let (refused, shown) = support::answered(&alice, &asking, "n\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        shown
    };
    let sent = ok(onchain(&alice, &["send", &code, "1500", "--fee-rate", "2"]));
    let txid = sent.trim();
    let spend = hub
        .sent()
        .into_iter()
        .find(|t| t.compute_txid().to_string() == txid);
    let spend = spend.unwrap_or_else(|| panic!("{txid} not sent"));
    // The larger coin pays it.
    assert_eq!(spend.input.len(), 1);
    assert!(spend.output.iter().all(|o| o.script_pubkey.is_p2tr()));
    let fee = 3_000 - spend.output.iter().map(|o| o.value.to_sat()).sum::<u64>();
    let rate = bitcoin::FeeRate::from_sat_per_vb_u32(2);
    assert_eq!(fee, rate.fee_wu(spend.weight()).unwrap().to_sat());
    // The coin its spend takes, in no block yet, is no longer free.
    let text = ok(wallet(&alice, &["balance"], None));
    assert!(
        text.contains("\non Bitcoin  2,500 sat in 1 coin (onchain move to count it)\n"),
        "{text}"
    );
    #[cfg(unix)]
    assert!(
        asked.contains(&format!(
            "Sending 1500 sat to {code} from coin {}, {fee} sat on top for the miners. Go ahead? [y/N]",
            spend.input[0].previous_output
        )),
        "{asked}"
    );
    hub.confirm_sent();
    hub.round();
    assert_eq!(values(&scan(&bob)["found"]), [1_500]);
    let scanned = scan(&alice);
    assert_eq!(scanned["spent"].as_array().unwrap().len(), 1);
    let change = 3_000 - 1_500 - fee;
    assert_eq!(values(&scanned["found"]), [change]);
    assert_eq!(scanned["found"][0]["change"], true);

    // Coins are never joined: a send no one coin pays is refused.
    failed(
        onchain(&alice, &["send", &code, "3000"]),
        1,
        "coins are never joined",
    );

    // Coins move to notes only through a swap provider taking deposits
    // (owners_deposit_on_bitcoin_through_a_provider): hubs take none.
    failed(onchain(&alice, &["move"]), 2, "--via <URL>");
    failed(
        wallet(&alice, &["receive", "1000", "--deposit"], None),
        1,
        "no relay to find a provider on",
    );
}

/// A send of the wallet's in no block yet is sped up at the fee shown: a
/// whole coin's pays its payee less, one with change takes it from the
/// change; a spend in a block, or not the wallet's, is refused.
#[test]
fn a_pending_send_is_sped_up_at_the_fee_shown_and_one_in_a_block_is_refused() {
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let chain = hub.esplora().to_owned();
    let onchain = |args: &[&str]| {
        let mut all = vec!["--json", "onchain", "--chain", &chain];
        all.extend(args);
        serde_json::from_str::<Value>(&ok(wallet(&alice, &all, None))).unwrap()
    };
    let (_, sp, _) = on_bitcoin(&alice);
    let (_, _, code) = on_bitcoin(&bob);
    let (confirmed, whole, with_change) = (
        hub.pay_silent(&sp, 2_000, 1),
        hub.pay_silent(&sp, 3_000, 2),
        hub.pay_silent(&sp, 4_000, 3),
    );
    hub.round();
    onchain(&["scan"]);
    let rate = |sat| bitcoin::FeeRate::from_sat_per_vb_u32(sat);
    let spent = |tx: &bitcoin::Transaction| -> Vec<bitcoin::OutPoint> {
        tx.input.iter().map(|i| i.previous_output).collect()
    };
    let sent = |txid: &Value| {
        let txid = txid.as_str().unwrap();
        let found = hub
            .sent()
            .into_iter()
            .find(|t| t.compute_txid().to_string() == txid);
        found.unwrap_or_else(|| panic!("{txid} not sent"))
    };

    // Unknown, then in a block: nothing to speed up.
    let unknown = "11".repeat(32);
    let by = |txid: &str, extra: &[&str]| {
        let mut all = vec!["onchain", "--chain", &chain, "bump", txid];
        all.extend(extra);
        wallet(&alice, &all, None)
    };
    failed(by(&unknown, &[]), 1, "is not a spend of the wallet's");
    let first = onchain(&["send", &code, "--coin", &confirmed.to_string(), "--all"]);
    let first = first["txid"].as_str().unwrap().to_owned();
    hub.confirm_sent();
    hub.round();
    onchain(&["scan"]);
    failed(by(&first, &[]), 1, "nothing to speed up");

    // A whole coin's send: the payee gets what the higher fee leaves.
    let args = ["send", &code, "--coin", &whole.to_string(), "--all"];
    let slow = onchain(&[&args[..], &["--fee-rate", "1"]].concat());
    let old = sent(&slow["txid"]);
    let old_fee = 3_000 - old.output[0].value.to_sat();
    assert_eq!(old.output.len(), 1);
    #[cfg(unix)]
    {
        let asking = [
            "onchain",
            "--chain",
            &chain,
            "bump",
            slow["txid"].as_str().unwrap(),
        ];
        let asking = [&asking[..], &["--fee-rate", "4", "--ask"]].concat();
        let (refused, shown) = support::answered(&alice, &asking, "n\n");
        assert_eq!(refused.status.code(), Some(1), "{shown}");
        let fee = rate(4).fee_wu(old.weight()).unwrap().to_sat();
        assert!(
            shown.contains(&format!(
                "its fee from {old_fee} sat to {fee} sat, the payee getting {} sat instead of {} sat",
                3_000 - fee,
                3_000 - old_fee
            )),
            "{shown}"
        );
    }
    let before = hub.sent().len();
    let bumped = onchain(&["bump", slow["txid"].as_str().unwrap(), "--fee-rate", "4"]);
    assert_eq!(hub.sent().len(), before + 1);
    let new = sent(&bumped["txid"]);
    let fee = rate(4).fee_wu(new.weight()).unwrap().to_sat();
    assert_eq!(bumped["replaced"], slow["txid"]);
    assert_eq!(bumped["fee"], fee);
    assert_eq!(spent(&new), spent(&old));
    assert_eq!(new.output[0].value.to_sat(), 3_000 - fee);
    assert_eq!(new.output[0].script_pubkey, old.output[0].script_pubkey);

    // A send with change: the change pays the rise, the payee's is kept.
    let paying = ["send", &code, "1000", "--coin", &with_change.to_string()];
    let slow = onchain(&[&paying[..], &["--fee-rate", "1"]].concat());
    let old = sent(&slow["txid"]);
    assert_eq!(old.output.len(), 2);
    let held: u64 = old.output.iter().map(|o| o.value.to_sat()).sum();
    let old_fee = 4_000 - held;
    #[cfg(unix)]
    let fee = rate(3).fee_wu(old.weight()).unwrap().to_sat();
    #[cfg(unix)]
    {
        let asking = [
            "onchain",
            "--chain",
            &chain,
            "bump",
            slow["txid"].as_str().unwrap(),
        ];
        let asking = [&asking[..], &["--fee-rate", "3", "--ask"]].concat();
        let (done, shown) = support::answered(&alice, &asking, "y\n");
        assert_eq!(done.status.code(), Some(0), "{shown}");
        assert!(
            shown.contains(&format!(
                "its fee from {old_fee} sat to {fee} sat, taken from its change"
            )),
            "{shown}"
        );
    }
    #[cfg(not(unix))]
    onchain(&["bump", slow["txid"].as_str().unwrap(), "--fee-rate", "3"]);
    let new = hub.sent().pop().unwrap();
    assert_eq!(spent(&new), spent(&old));
    assert_ne!(new.compute_txid(), old.compute_txid());
    let kept = old.output.iter().zip(&new.output);
    let moved: Vec<u64> = kept
        .filter(|(was, now)| was.value != now.value)
        .map(|(was, now)| was.value.to_sat() - now.value.to_sat())
        .collect();
    let new_fee = 4_000 - new.output.iter().map(|o| o.value.to_sat()).sum::<u64>();
    assert_eq!(moved, [new_fee - old_fee]);
    assert_eq!(new_fee, rate(3).fee_wu(new.weight()).unwrap().to_sat());
}

/// A deposit refunded again while its refund is in no block is a
/// replacement of the same coin to the same address at a higher rate, not
/// a new refund to the address named.
#[test]
fn a_deposit_refunded_again_replaces_its_refund_where_it_paid() {
    let hub = Server::with_tweaks(FEE);
    let swaps = Swaps::depositing(&[&hub], 3_000, hub.esplora());
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let provider = swaps.url();
    let asked = wallet(
        &alice,
        &["receive", "140", "--deposit", "--via", &provider],
        None,
    );
    let pay = 3_000;
    let uri = ok(asked).trim().to_owned();
    let (address, _) = uri
        .strip_prefix("bitcoin:")
        .and_then(|rest| rest.split_once("?amount="))
        .unwrap();
    let deposits = json(&alice, &["history", "--kind", "deposits"]);
    let hash = deposits[0]["hash"].as_str().unwrap().to_owned();
    let paid = hub.pay_onchain(address, pay, 1);
    hub.mine(80, None);
    let (first, elsewhere) = (
        on_bitcoin(&alice).0,
        "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080",
    );
    let chain = hub.esplora().to_owned();
    let refund = |to: &str, rate: &str| {
        let all = ["onchain", "--chain", &chain, "refund", &hash, "--to", to];
        wallet(&alice, &[&all[..], &["--fee-rate", rate]].concat(), None)
    };
    let slow = ok(refund(&first, "1")).trim().to_owned();
    let sent = hub.sent();
    let old = sent.iter().find(|t| t.compute_txid().to_string() == slow);
    let old = old.expect("the refund sent");
    assert_eq!(old.input[0].previous_output, paid);

    let again = refund(elsewhere, "5");
    let said = String::from_utf8_lossy(&again.stderr).into_owned();
    let fast = ok(again).trim().to_owned();
    assert!(said.contains("--to is not used"), "{said}");
    let sent = hub.sent();
    let new = sent.iter().find(|t| t.compute_txid().to_string() == fast);
    let new = new.expect("the replacement sent");
    assert_ne!(fast, slow);
    assert_eq!(new.input[0].previous_output, paid);
    assert_eq!(new.output[0].script_pubkey, old.output[0].script_pubkey);
    let fee = pay - new.output[0].value.to_sat();
    let rate = bitcoin::FeeRate::from_sat_per_vb_u32(5);
    assert!(fee >= rate.fee_wu(new.weight()).unwrap().to_sat(), "{fee}");
    assert!(new.output[0].value < old.output[0].value);
}

/// Cold storage set by a tpub of segwit addresses: shown with its next
/// address, looked for in the chain's blocks from its birthday, cleared.
#[test]
fn cold_storage_is_set_shown_looked_for_and_cleared() {
    use bitcoin::bip32::{Xpriv, Xpub};
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let chain = hub.esplora().to_owned();
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let master = Xpriv::new_master(bitcoin::NetworkKind::Test, &[0xc0; 32]).unwrap();
    let tpub = Xpub::from_priv(&secp, &master).to_string();
    failed(wallet(&alice, &["cold", "show"], None), 1, "cold set");
    let set = [
        "cold",
        "set",
        &tpub,
        "--threshold",
        "100000",
        "--keep",
        "5000",
    ];
    failed(wallet(&alice, &set, None), 1, "--birthday or --chain");
    let mut chosen = set.to_vec();
    chosen.extend(["--birthday", "0"]);
    failed(wallet(&alice, &chosen, None), 1, "wpkh or tr");
    chosen.extend(["--script", "tr"]);
    let shown = json(&alice, &chosen);
    assert_eq!(shown["script"], "tr");
    assert_eq!(shown["next_index"], 0);
    assert!(
        shown["next"].as_str().unwrap().starts_with("bcrt1p"),
        "{shown}"
    );
    assert_eq!(shown["scanned"], serde_json::Value::Null);
    assert_eq!(shown["privacy"], serde_json::Value::Null);
    assert_eq!(shown["plan"], serde_json::Value::Null);
    let looked = json(&alice, &["cold", "--chain", &chain, "show"]);
    assert_eq!(looked["scanned"], hub.height());
    assert_eq!(
        (looked["balance"].as_u64(), looked["coins"].as_u64()),
        (Some(0), Some(0))
    );
    // Nothing due under the threshold: nothing withdrawn.
    let ran = json(&alice, &["cold", "--chain", &chain, "run"]);
    assert_eq!(ran["withdrawn"], serde_json::Value::Null);
    ok(wallet(&alice, &["cold", "clear"], None));
    failed(wallet(&alice, &["cold", "show"], None), 1, "cold set");
}

/// Cold storage with privacy: suggested values, or those given; a range
/// that is not one is refused.
#[test]
fn cold_storage_privacy_is_suggested_or_given() {
    use bitcoin::bip32::{Xpriv, Xpub};
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let master = Xpriv::new_master(bitcoin::NetworkKind::Test, &[0xc0; 32]).unwrap();
    let tpub = Xpub::from_priv(&secp, &master).to_string();
    let set = |extra: &[&str]| {
        let mut args = vec![
            "cold",
            "set",
            &tpub,
            "--threshold",
            "100000",
            "--keep",
            "10000",
            "--max-fee-percent",
            "2",
            "--birthday",
            "0",
            "--script",
            "tr",
        ];
        args.extend(extra);
        args.into_iter().map(String::from).collect::<Vec<_>>()
    };
    let run = |extra: &[&str]| {
        let args = set(extra);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        json(&alice, &args)
    };
    let suggested = run(&["--privacy"]);
    assert_eq!(
        suggested["privacy"],
        serde_json::json!({
            "min_delay_secs": 3_600, "max_delay_secs": 86_400,
            "min_amount": 67_500, "max_amount": 87_750, "ceiling": 200_000,
        })
    );
    assert_eq!(suggested["plan"], serde_json::Value::Null);
    let given = run(&["--privacy", "--delay", "2-6", "--amount", "all"]);
    assert_eq!(
        given["privacy"],
        serde_json::json!({
            "min_delay_secs": 7_200, "max_delay_secs": 21_600,
            "min_amount": null, "max_amount": null, "ceiling": 200_000,
        })
    );
    let amount = run(&["--amount", "50000-80000", "--ceiling", "300000"]);
    assert_eq!(amount["privacy"]["min_amount"], 50_000);
    assert_eq!(amount["privacy"]["max_delay_secs"], 86_400);
    assert_eq!(amount["privacy"]["ceiling"], 300_000);
    let none = run(&["--delay", "0"]);
    assert_eq!(none["privacy"]["min_delay_secs"], serde_json::Value::Null);
    assert_eq!(run(&[])["privacy"], serde_json::Value::Null);
    let text = |extra: &[&str]| {
        let args = set(extra);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        wallet(&alice, &args, None)
    };
    for (extra, why) in [
        (&["--amount", "5"][..], "--amount"),
        (&["--amount", "9-3"], "its low end at most its high"),
        (&["--delay", "6-2"], "shortest wait"),
        (&["--delay", "0", "--amount", "all"], "a wait or an amount"),
        (&["--amount", "50000-95000"], "fit under the threshold"),
    ] {
        failed(text(extra), 1, why);
    }
}

/// The coins listed with a chain to read are looked for first: no scan
/// asked for, as the app looks while idle.
#[test]
fn coins_listed_with_a_chain_are_looked_for_first() {
    let hub = Server::with_tweaks(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let chain = hub.esplora().to_owned();
    let (_, sp, _) = on_bitcoin(&alice);
    hub.pay_silent(&sp, 2_500, 1);
    hub.round();
    // Without a chain, only what was found before.
    assert_eq!(json(&alice, &["onchain", "coins"]), serde_json::json!([]));
    let coins = json(&alice, &["onchain", "--chain", &chain, "coins"]);
    assert_eq!(values(&coins), [2_500]);
    assert_eq!(json(&alice, &["onchain", "coins"]), coins);
}

#[test]
fn coins_paid_at_a_fallback_address_are_found_with_no_hub_serving_tweaks() {
    let hub = Server::with_esplora(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = party(dir.path(), "alice", Some(&hub));
    let chain = hub.esplora().to_owned();
    let scan = |args: &[&str]| {
        let mut all = vec!["--json", "onchain", "--chain", &chain, "scan"];
        all.extend(args);
        wallet(&alice, &all, None)
    };
    // No hub's tweaks to start from: she names the block.
    failed(scan(&[]), 1, "--from");
    let from = (hub.height() + 1).to_string();

    // Paid at her fallback address and at her silent payment address: the
    // first found only.
    let (fallback, sp, _) = on_bitcoin(&alice);
    hub.pay_onchain(&fallback, 3_000, 1);
    hub.pay_silent(&sp, 2_500, 2);
    hub.round();
    let scanned: Value = serde_json::from_str(&ok(scan(&["--from", &from]))).unwrap();
    assert_eq!(values(&scanned["found"]), [3_000]);
    assert_eq!(scanned["tweaks"], false);
    assert_eq!(scanned["next"], hub.height() + 1);
    let again: Value = serde_json::from_str(&ok(scan(&[]))).unwrap();
    assert_eq!(again["found"], serde_json::json!([]));
    let coins = ok(wallet(&alice, &["onchain", "coins"], None));
    assert!(coins.ends_with("total  3,000 sat\n"), "{coins}");
}

#[test]
fn owners_top_up_a_bridge_and_connect_apps_on_the_command_line() {
    let hub = Server::start(FEE);
    // Paid over Lightning through a provider: for apps, not its owner.
    let node = std::sync::Arc::new(licash_lightning::fake::Fake::new());
    node.tip(hub.height(), [0; 32]);
    let swaps = Swaps::receiving(&[&hub], 1_000, node);
    let bridged = Bridged::start(&hub, false, swaps.url());
    let url = bridged.url();
    let dir = tempfile::tempdir().unwrap();
    let (alice, alice_at) = party(dir.path(), "alice", Some(&hub));
    let funds = serde_json::to_string(&hub.pay(&address(&alice_at), 80)).unwrap();
    ok(wallet(&alice, &["receive", "-"], Some(&funds)));

    // Its owner's alone: only with the code its operator was given.
    failed(
        wallet(&alice, &["bridge", "add", &url], None),
        1,
        "pairing code",
    );
    let added = json(
        &alice,
        &["bridge", "add", &url, "--pairing", &bridged.pairing],
    );
    assert_eq!(added["account"]["balance"], 0);
    assert_eq!(json(&alice, &["bridge", "list"])[0]["url"], url.as_str());

    // 30 paid in notes, credited whole, the hub's fee on top.
    let topped = json(&alice, &["bridge", "top-up", "30"]);
    assert_eq!(topped["credited"], 30_000);
    assert_eq!(json(&alice, &["bridge", "show"])["balance"], 30_000);
    assert_eq!(bridged.bridge.status().unwrap().owed, 30_000);

    let connected = json(&alice, &["bridge", "connect", "Stacker News", "--receive"]);
    let uri = connected["uri"].as_str().unwrap();
    assert!(uri.starts_with("nostr+walletconnect://"), "{uri}");
    assert_eq!(
        connected["connection"]["permissions"],
        serde_json::json!(["receive"])
    );
    assert!(connected["connection"].get("budget").is_none());
    // A connection that may pay is held to 10,000 sat a week unless told
    // otherwise.
    let paying = json(&alice, &["bridge", "connect", "Wallet app", "--pay"]);
    assert_eq!(
        paying["connection"]["budget"],
        serde_json::json!({"amount": 10_000_000, "period": "weekly"})
    );
    let own = json(
        &alice,
        &[
            "bridge", "connect", "Own", "--pay", "--budget", "2.5", "--period", "month",
        ],
    );
    assert_eq!(
        own["connection"]["budget"],
        serde_json::json!({"amount": 2_500, "period": "monthly"})
    );
    let help = ok(wallet(&alice, &["bridge", "connect", "--help"], None));
    assert!(help.contains("[default: 10000]"), "{help}");
    assert!(help.contains("[default: week]"), "{help}");
    failed(
        wallet(&alice, &["bridge", "connect", "Nothing"], None),
        1,
        "--pay, --receive",
    );
    let text = ok(wallet(&alice, &["bridge", "show"], None));
    assert!(text.contains("Stacker News (receives)"), "{text}");
    assert!(text.contains("Balance  30 sat"), "{text}");

    // Below 40, up to 50, but 45 a day, 30 of it topped up already.
    let ruled = json(
        &alice,
        &[
            "bridge", "rules", "--below", "40", "--up-to", "50", "--daily", "45",
        ],
    );
    assert_eq!(ruled["rules"]["below"], 40);
    let run = json(&alice, &["bridge", "run"]);
    assert_eq!(
        (&run["amount"], &run["credited"]),
        (&15.into(), &15_000.into())
    );
    // Back to the wallet in notes, the hub's fee out of the account too.
    let paid = json(&alice, &["bridge", "withdraw", "5"]);
    assert_eq!(
        (&paid["state"], &paid["amount"]),
        (&"settled".into(), &5_000.into())
    );
    let fee = paid["fee"].as_u64().unwrap();
    assert_eq!(json(&alice, &["bridge", "show"])["balance"], 40_000 - fee);
    let host = url.strip_prefix("http://").unwrap();
    let named = json(&alice, &["bridge", "address", "Alice"]);
    assert_eq!(named["lightning_address"], format!("alice@{host}"));
    failed(
        wallet(&alice, &["bridge", "address", "no way"], None),
        1,
        "a-z",
    );
    {
        use nostr_sdk::prelude::{Keys, ToBech32};
        let zapper = Keys::generate().public_key();
        let hex = zapper.to_hex();
        let by_hex = json(&alice, &["bridge", "zap-key", &hex]);
        assert_eq!(by_hex["zap_key"], hex);
        assert_eq!(json(&alice, &["bridge", "show"])["zap_key"], hex);
        let other = Keys::generate().public_key();
        let by_npub = json(&alice, &["bridge", "zap-key", &other.to_bech32().unwrap()]);
        assert_eq!(by_npub["zap_key"], other.to_hex());
        failed(
            wallet(&alice, &["bridge", "zap-key", "npub1nothing"], None),
            1,
            "a Nostr public key",
        );
        let cleared = json(&alice, &["bridge", "zap-key", "--clear"]);
        assert_eq!(cleared["zap_key"], serde_json::Value::Null);
    }
    let key = connected["connection"]["key"].as_str().unwrap();
    let revoked = json(&alice, &["bridge", "revoke", key]);
    assert_eq!(revoked["revoked"], true);

    // Frozen for good, its notes hers to claim should the hub stop.
    failed(wallet(&alice, &["bridge", "export"], None), 1, "--yes");
    let out = dir.path().join("export.hex");
    let out = out.to_str().unwrap();
    let exported = json(&alice, &["bridge", "export", "--yes", "--out", out]);
    // What it held then: the 45 credited, less what it paid out.
    assert!(exported["amount"].as_u64().unwrap() >= 39, "{exported}");
    assert!(bridged.bridge.status().unwrap().frozen);
    assert_eq!(
        json(&alice, &["bridge", "import", out])["known"],
        exported["added"]
    );
    let imported = json(&alice, &["bridge", "imported"]);
    assert_eq!(imported[0]["amount"], exported["amount"]);
    let source = imported[0]["source"].as_str().unwrap().to_owned();
    failed(
        wallet(&alice, &["bridge", "withdraw", "5"], None),
        1,
        "exported",
    );
    assert_eq!(
        json(&alice, &["bridge", "discard", &source])["discarded"],
        exported["added"]
    );
    assert_eq!(json(&alice, &["bridge", "imported"]), serde_json::json!([]));
}

#[test]
fn a_phone_s_notes_go_to_a_laptop_s_wallet_and_stay_frozen_on_the_phone_until_unfrozen() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (phone, phone_at) = party(dir.path(), "phone", Some(&hub));
    let (laptop, laptop_at) = party(dir.path(), "laptop", Some(&hub));
    let funds = dir.path().join("funds.json");
    let payment = hub.pay(&address(&phone_at), 100);
    std::fs::write(&funds, serde_json::to_string(&payment).unwrap()).unwrap();
    json(&phone, &["receive", funds.to_str().unwrap()]);

    let code = json(&laptop, &["device", "pair"])["pairing"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = dir.path().join("export.hex");
    let out = out.to_str().unwrap();
    let url = hub.url();
    // Freezing is said out loud first.
    failed(
        wallet(
            &phone,
            &["device", "export", &url, "--to", &code, "--out", out],
            None,
        ),
        1,
        "--yes",
    );
    let exported = json(
        &phone,
        &[
            "device", "export", &url, "--to", &code, "--out", out, "--yes",
        ],
    );
    assert_eq!(exported["amount"], 100);
    let imported = json(&laptop, &["device", "import", out]);
    assert_eq!(
        (imported["amount"].as_u64(), imported["unknown"].as_u64()),
        (Some(100), Some(0))
    );
    // Not the laptop's to spend; the phone's frozen.
    assert_eq!(available(&laptop), (0, 0));
    let listed = json(&phone, &["device", "exported"]);
    assert_eq!(listed[0]["pairing"], code.as_str());
    failed(
        wallet(&phone, &["pay", &laptop_at, "10"], None),
        1,
        "exported",
    );

    let source = imported["source"].as_str().unwrap().to_owned();
    assert_eq!(json(&laptop, &["device", "imported"])[0]["amount"], 100);
    let said = ok(wallet(&laptop, &["device", "imported"], None));
    assert!(
        said.contains("notes, 100 sat, 0 locks' refunds, 0 sat, 0 claimed"),
        "{said}"
    );
    failed(
        wallet(&phone, &["device", "unfreeze", &url], None),
        1,
        "--yes",
    );
    json(&laptop, &["device", "discard", &source]);
    let unfrozen = json(&phone, &["device", "unfreeze", &url, "--yes"]);
    assert_eq!(unfrozen["unfrozen"], true);
    assert!(json(&phone, &["device", "exported"])
        .as_array()
        .unwrap()
        .is_empty());
    ok(wallet(&phone, &["pay", &laptop_at, "10"], None));
}

/// A wallet holding `sat` at `hub`, paid from outside.
fn funded(dir: &Path, name: &str, hub: &Server, sat: u64) -> std::path::PathBuf {
    let (file, at) = party(dir, name, Some(hub));
    let funds = serde_json::to_string(&hub.pay(&address(&at), sat)).unwrap();
    ok(wallet(&file, &["receive", "-"], Some(&funds)));
    file
}

#[test]
fn a_bearer_note_is_text_on_stdout_taken_by_argument_or_stdin_and_recovered_until_taken() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 200);
    let (bob, _) = party(dir.path(), "bob", Some(&hub));
    let nothing = ok(wallet(&alice, &["bearer", "list"], None));
    assert!(nothing.starts_with("no bearer notes"), "{nothing}");

    // The text alone on stdout, what it is on stderr.
    let made = wallet(&alice, &["bearer", "make", "20"], None);
    let said = String::from_utf8_lossy(&made.stderr).into_owned();
    let text = ok(made);
    let text = text.strip_suffix('\n').unwrap();
    assert!(
        text.starts_with("licash:") && !text.contains('\n'),
        "{text}"
    );
    assert!(
        said.contains("20 sat, fee 1 sat") && said.contains("anyone holding its text"),
        "{said}"
    );
    assert_eq!(available(&alice), (179, 0));
    let listed = json(&alice, &["bearer", "list"]);
    let id = listed["bearers"][0]["id"].as_str().unwrap().to_owned();
    assert!(said.contains(&format!("bearer recover {id}")), "{said}");
    let row = &listed["bearers"][0];
    assert_eq!(
        (&row["made"], &row["state"], &row["amount"]),
        (&true.into(), &"pending".into(), &20.into())
    );
    assert!(row.get("text").is_none(), "{row}");
    let line = ok(wallet(&alice, &["bearer", "list"], None));
    assert!(
        line.contains("20 sat  made  waiting") && line.trim_end().ends_with(&id),
        "{line}"
    );
    // Shown again, by the start of its ID.
    assert_eq!(
        ok(wallet(&alice, &["bearer", "show", &id[..8]], None)),
        format!("{text}\n")
    );
    let shown = json(&alice, &["bearer", "show", &id]);
    assert_eq!(shown["text"], text);
    assert_eq!(shown["id"], id.as_str());

    // A hub not trusted is not taken from, unless asked to; pay says where
    // to go.
    let (carol, _) = party(dir.path(), "carol", None);
    failed(wallet(&carol, &["receive", text], None), 1, "--trust");
    failed(
        wallet(&alice, &["pay", text], None),
        1,
        "`licash-wallet receive`",
    );
    failed(
        wallet(&bob, &["receive", "licash:nonsense"], None),
        1,
        "not a bearer note",
    );

    // Bob takes it by argument, once.
    let taken = json(&bob, &["receive", text]);
    assert_eq!(
        (&taken["amount"], &taken["fee"], &taken["recovered"]),
        (&20.into(), &1.into(), &false.into())
    );
    assert_eq!(taken["net"], 19);
    assert_eq!(taken["id"], id.as_str());
    assert_eq!(available(&bob), (19, 0));
    failed(wallet(&bob, &["receive", text], None), 1, "taken already");
    let seen = ok(wallet(&bob, &["bearer", "list"], None));
    assert!(seen.contains("20 sat  taken  received"), "{seen}");

    // Alice's list says waiting until a hub is asked, then claimed; it
    // cannot be recovered.
    let before = ok(wallet(&alice, &["bearer", "list"], None));
    assert!(before.contains("waiting"), "{before}");
    let after = ok(wallet(&alice, &["bearer", "list", "--check"], None));
    assert!(after.contains("claimed by someone"), "{after}");
    failed(
        wallet(&alice, &["bearer", "recover", &id], None),
        1,
        "taken already",
    );
    failed(
        wallet(&alice, &["bearer", "show", &id], None),
        1,
        "not waiting",
    );
    assert_eq!(available(&alice), (179, 0));

    // By stdin, with the line ending a pipe brings.
    let made = ok(wallet(&alice, &["bearer", "make", "20"], None));
    let received = ok(wallet(&bob, &["receive", "-"], Some(&made)));
    assert_eq!(
        received.trim(),
        "received a bearer note of 20 sat (1 sat in fees)"
    );
    assert_eq!(available(&bob), (38, 0));
    // Or by a file.
    let file = dir.path().join("note.txt");
    let made = ok(wallet(&alice, &["bearer", "make", "20"], None));
    std::fs::write(&file, &made).unwrap();
    ok(wallet(&bob, &["receive", file.to_str().unwrap()], None));
    assert_eq!(available(&bob), (57, 0));
    // Another wallet trusting the hub when asked.
    let made = ok(wallet(&alice, &["bearer", "make", "20"], None));
    let trusted = json(&carol, &["receive", made.trim(), "--trust"]);
    // The note's amount, what taking it cost, and what reached the wallet.
    assert_eq!(
        (&trusted["amount"], &trusted["fee"], &trusted["net"]),
        (&20.into(), &1.into(), &19.into())
    );
    assert_eq!(available(&carol), (19, 0));

    // One still waiting is recovered, less the hub's fees, until taken.
    let before = available(&alice);
    let made = json(&alice, &["bearer", "make", "30"]);
    assert_eq!(
        (&made["amount"], &made["fee"], &made["state"]),
        (&30.into(), &1.into(), &"pending".into())
    );
    let id = made["id"].as_str().unwrap();
    assert_eq!(available(&alice).0, before.0 - 31);
    let back = json(&alice, &["bearer", "recover", id]);
    assert_eq!(
        (&back["amount"], &back["fee"], &back["recovered"]),
        (&30.into(), &1.into(), &true.into())
    );
    assert_eq!(back["net"], 29);
    assert_eq!(available(&alice).0, before.0 - 31 + 29);
    let list = ok(wallet(&alice, &["bearer", "list"], None));
    assert!(list.contains("30 sat  made  taken back"), "{list}");
    failed(
        wallet(&alice, &["bearer", "recover", id], None),
        1,
        "taken already",
    );
    // Resume has no bearer note left to finish.
    let resumed = json(&alice, &["resume"]);
    assert_eq!(resumed["bearers"], serde_json::json!([]));
    failed(wallet(&alice, &["bearer", "recover", "zz"], None), 1, "");
    failed(wallet(&alice, &["bearer", "make", "0"], None), 1, "");
}

#[test]
fn the_parts_of_a_big_bearer_note_are_lines_that_receive_reads_back() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 4_000);
    let (bob, _) = party(dir.path(), "bob", Some(&hub));

    // Upper case, which reads back too: a note carries its notes' issuance
    // proofs, so even a small one is more than a static code holds.
    let small = ok(wallet(&alice, &["bearer", "make", "4", "--frames"], None));
    assert_eq!(small, small.to_ascii_uppercase());
    ok(wallet(&bob, &["receive", "-"], Some(&small)));
    assert_eq!(available(&bob), (3, 0));

    // Many notes: the parts of an animated code, read in order from stdin.
    let big = json(&alice, &["bearer", "make", "2047", "--frames"]);
    let frames: Vec<&str> = big["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert!(frames.len() > 1, "{frames:?}");
    assert!(frames
        .iter()
        .all(|f| f.to_ascii_lowercase().starts_with("ur:licash-bearer/")));
    let printed = ok(wallet(
        &alice,
        &["bearer", "show", big["id"].as_str().unwrap(), "--frames"],
        None,
    ));
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines, frames);
    // A part alone, or some of them, is not the note.
    failed(
        wallet(&bob, &["receive", "-"], Some(frames[0])),
        1,
        "not a payment",
    );
    failed(
        wallet(
            &bob,
            &["receive", "-"],
            Some(&format!("{}\n{}\n", frames[0], frames[1])),
        ),
        1,
        "not all here",
    );
    let taken = json_in(&bob, &["receive", "-"], &printed);
    assert_eq!(taken["id"], big["id"]);
    assert_eq!(taken["amount"], 2047);
    assert_eq!(taken["net"], 2047 - taken["fee"].as_u64().unwrap());
    assert_eq!(taken["recovered"], false);
    // The text itself is the same note: now claimed.
    failed(
        wallet(&bob, &["receive", big["text"].as_str().unwrap()], None),
        1,
        "taken already",
    );
}

#[test]
fn a_bearer_note_dropped_on_the_hubs_relay_is_taken_with_its_code() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_relay, relay) = support::relay(&runtime);
    let hub = Server::with_relays(FEE, vec![relay.clone()]);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 200);
    let (bob, _) = party(dir.path(), "bob", Some(&hub));

    let made = json(&alice, &["bearer", "make", "20"]);
    let id = made["id"].as_str().unwrap().to_owned();
    let text = made["text"].as_str().unwrap().to_owned();

    // The code alone on stdout, what it means on stderr; never the note.
    let output = wallet(&alice, &["bearer", "drop", &id[..8]], None);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    let code = ok(output);
    let code = code.strip_suffix('\n').unwrap();
    assert!(
        code.starts_with("licash:") && !code.contains('\n'),
        "{code}"
    );
    assert!(code.len() < text.len() / 2, "{code}");
    assert!(
        said.contains(&relay) && said.contains("kept until") && said.contains("anyone holding"),
        "{said}"
    );
    assert!(!said.contains(code) && !said.contains(&text), "{said}");

    // Uploaded again for the same code, as an object with --json.
    let dropped = json(&alice, &["bearer", "drop", &id]);
    assert_eq!(dropped["code"], code);
    assert_eq!(dropped["id"], id.as_str());
    assert_eq!(dropped["relays"], serde_json::json!([relay]));
    let until = dropped["expires_at"].as_i64().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(
        (now + 10 * 86_400..now + 14 * 86_400).contains(&until),
        "{until}"
    );
    // The note's text still shows, and it is still waiting.
    assert_eq!(
        json(&alice, &["bearer", "show", &id])["text"],
        text.as_str()
    );

    // Bob takes it with the code, as with the text; upper case as a QR
    // code reads back.
    failed(
        wallet(&bob, &["receive", "licash:nonsense"], None),
        1,
        "not a bearer note",
    );
    let taken = json(&bob, &["receive", &code.to_ascii_uppercase()]);
    assert_eq!(
        (
            &taken["id"],
            &taken["amount"],
            &taken["net"],
            &taken["recovered"]
        ),
        (&id.as_str().into(), &20.into(), &19.into(), &false.into())
    );
    assert_eq!(available(&bob), (19, 0));
    failed(wallet(&bob, &["receive", code], None), 1, "taken already");
    let after = ok(wallet(&alice, &["bearer", "list", "--check"], None));
    assert!(after.contains("claimed by someone"), "{after}");
    failed(wallet(&alice, &["bearer", "drop", &id], None), 1, "claimed");

    // A code for a note never left on the relay finds nothing.
    let other = ok(wallet(&alice, &["bearer", "make", "20"], None));
    let note: licash_wallet::BearerNote = other.trim().parse().unwrap();
    let lost = licash_wallet::BearerDrop::new(&note, &[relay]).unwrap();
    failed(
        wallet(&bob, &["receive", &lost.to_string()], None),
        1,
        "hold no bearer note for this code",
    );
    assert_eq!(available(&bob), (19, 0));

    // A note taken from someone else, or from a hub naming no relay, is
    // not left anywhere.
    let bare = Server::start(FEE);
    let carol = funded(dir.path(), "carol", &bare, 200);
    let made = json(&carol, &["bearer", "make", "20"]);
    failed(
        wallet(
            &carol,
            &["bearer", "drop", made["id"].as_str().unwrap()],
            None,
        ),
        1,
        "names no mailbox relay",
    );
}

/// `args` with `--json`, `input` on stdin.
fn json_in(file: &Path, args: &[&str], input: &str) -> Value {
    let mut all = vec!["--json"];
    all.extend(args);
    serde_json::from_str(&ok(wallet(file, &all, Some(input)))).unwrap()
}

/// `licash-wallet --wallet <file> --json init <args>` with
/// `LICASH_RECOMMENDED_HUBS` set to `recommended` if given.
fn init_recommending(file: &Path, recommended: Option<&str>, args: &[&str]) -> Output {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_licash-wallet"));
    command
        .arg("--wallet")
        .arg(file)
        .args(["--json", "init"])
        .args(args)
        .env_remove("LICASH_WALLET_PROXY")
        .env_remove("LICASH_WALLET_TOR")
        .env_remove("LICASH_WALLET_CHAIN")
        .env_remove("LICASH_WALLET_LOG")
        .env_remove("LICASH_WALLET_RELAYS")
        .env_remove("RUST_LOG")
        .env("LICASH_WALLET_NO_COLLECT", "true")
        .env("LICASH_WALLET_NETWORK", "regtest")
        .env_remove("LICASH_RECOMMENDED_HUBS");
    if let Some(recommended) = recommended {
        command.env("LICASH_RECOMMENDED_HUBS", recommended);
    }
    command.output().unwrap()
}

#[test]
fn init_trusts_the_hubs_recommended_for_its_network_and_reports_those_it_cannot() {
    let mut down = Server::start(FEE);
    let up = Server::start(FEE);
    down.down();
    let dir = tempfile::tempdir().unwrap();
    let recommended = serde_json::json!({
        "regtest": [
            { "url": up.url(), "name": "up" },
            { "url": down.url(), "name": "down" },
        ],
        "signet": [{ "url": "https://signet.example", "name": "elsewhere" }],
    })
    .to_string();

    let file = dir.path().join("a").join("wallet.sqlite");
    let created: Value =
        serde_json::from_str(&ok(init_recommending(&file, Some(&recommended), &[]))).unwrap();
    let rows = created["recommended_hubs"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{created}");
    assert_eq!(rows[0]["url"], up.url());
    assert_eq!(rows[0]["added"], true);
    assert_eq!(rows[0]["fees"]["spend"]["base_msat"], 1_000);
    assert_eq!(rows[1]["url"], down.url());
    assert_eq!(rows[1]["added"], false);
    assert!(!rows[1]["error"].as_str().unwrap().is_empty(), "{created}");
    let hubs = json(&file, &["hub", "list"]);
    assert_eq!(hubs.as_array().unwrap().len(), 1, "{hubs}");
    assert_eq!(hubs[0]["url"], up.url());

    let plain = dir.path().join("plain").join("wallet.sqlite");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_licash-wallet"))
        .arg("--wallet")
        .arg(&plain)
        .arg("init")
        .env("LICASH_WALLET_NETWORK", "regtest")
        .env("LICASH_WALLET_NO_COLLECT", "true")
        .env("LICASH_RECOMMENDED_HUBS", &recommended)
        .output()
        .unwrap();
    let said = ok(output);
    assert!(
        said.contains(&format!("added recommended hub up: {}", up.url())),
        "{said}"
    );
    assert!(
        said.contains("recommended hub down not added") && said.contains("the wallet is created"),
        "{said}"
    );
    assert!(said.contains(&format!("hub add {}", down.url())), "{said}");
}

#[test]
fn init_trusts_no_hub_unless_recommended_for_its_network() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = serde_json::json!({
        "signet": [{ "url": hub.url(), "name": "x" }],
    })
    .to_string();
    for (name, recommended) in [
        ("unset", None),
        ("empty", Some("")),
        ("other", Some(&*elsewhere)),
    ] {
        let file = dir.path().join(name).join("wallet.sqlite");
        let created: Value =
            serde_json::from_str(&ok(init_recommending(&file, recommended, &[]))).unwrap();
        assert_eq!(created["recommended_hubs"], serde_json::json!([]), "{name}");
        assert_eq!(
            json(&file, &["hub", "list"]),
            serde_json::json!([]),
            "{name}"
        );
    }
}

#[test]
fn init_refuses_a_malformed_recommendation_before_creating_the_wallet() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad").join("wallet.sqlite");
    for wrong in [
        "nope",
        r#"{"regtest":[{"url":"https://x"}]}"#,
        r#"{"elsewhere":[]}"#,
    ] {
        let output = init_recommending(&file, Some(wrong), &[]);
        failed(output, 1, "LICASH_RECOMMENDED_HUBS");
        assert!(
            !file.exists() && !file.parent().unwrap().exists(),
            "{wrong}"
        );
    }
    ok(init_recommending(&file, None, &[]));
}

#[test]
fn init_does_not_recommend_hubs_to_a_wallet_that_exists() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let (file, _) = party(dir.path(), "old", None);
    let recommended = serde_json::json!({ "regtest": [{ "url": hub.url(), "name": "x" }] });
    failed(
        init_recommending(&file, Some(&recommended.to_string()), &[]),
        1,
        "",
    );
    assert_eq!(json(&file, &["hub", "list"]), serde_json::json!([]));
}

/// A hub keeping backups is written to once the writes are on (by default),
/// paid its price beyond the spend's fee, and `status` tells the write; the
/// same day again, nothing changed, writes nothing.
#[test]
fn backup_hub_now_writes_to_a_hub_keeping_backups_and_status_tells_it() {
    let hub = Server::with_backups(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);

    let status = json(&alice, &["backup", "hub", "status"]);
    assert_eq!(status["enabled"], true);
    assert_eq!(status["hubs"][0]["hub"], hub.url());
    assert_eq!(status["hubs"][0]["terms"]["price"], 2);
    assert!(status["hubs"][0]["last_write"].is_null());

    let now = json(&alice, &["backup", "hub", "now"]);
    assert_eq!(now["hubs"][0]["write"]["status"], "wrote", "{now}");
    assert_eq!(now["hubs"][0]["write"]["parts"], 1);
    assert_eq!(now["hubs"][0]["audit"]["status"], "passed", "{now}");
    // The spend's fee of 1 sat and the price of 2.
    assert_eq!(available(&alice), (4_997, 0));
    let history = json(&alice, &["history"]);
    assert_eq!(history[0]["refresh"], false, "{history}");
    assert_eq!(history[0]["hub_price"], true, "{history}");
    let text = ok(wallet(&alice, &["history"], None));
    assert!(text.contains("hub's price, fee 3 sat"), "{text}");
    assert!(!text.contains("refreshed notes"), "{text}");

    let status = json(&alice, &["backup", "hub", "status"]);
    let hub_status = &status["hubs"][0];
    assert_eq!(hub_status["parts"], 1, "{status}");
    assert!(hub_status["last_write"].is_i64(), "{status}");
    assert!(hub_status["kept_until"].as_i64() > hub_status["last_write"].as_i64());
    let text = ok(wallet(&alice, &["backup", "hub", "status"], None));
    assert!(text.starts_with("hub backups on\n"), "{text}");
    assert!(text.contains("asks 2 sat an object"), "{text}");
    assert!(text.contains("last write"), "{text}");

    let again = json(&alice, &["backup", "hub", "now"]);
    assert_eq!(again["hubs"][0]["write"]["status"], "not_due", "{again}");
    assert_eq!(again["hubs"][0]["audit"]["status"], "not_due", "{again}");
    assert_eq!(available(&alice), (4_997, 0));
    let audited = json(&alice, &["backup", "hub", "status"])["hubs"][0]["last_audit"].clone();
    assert_eq!(audited["ok"], true, "{audited}");
    assert!(!holds_contracts(&alice), "a round made no contracts store");
}

/// A contract with no record to back up (not funded in its snapshot) does
/// not stop the round: the backup is written all the same.
#[test]
fn backup_hub_now_writes_though_a_contract_has_no_record() {
    let hub = Server::with_backups(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);
    let charged = json(&alice, &["hub", "list"])[0]["fees"].clone();
    contract_at(&alice, &hub.url(), &charged);
    let now = json(&alice, &["backup", "hub", "now"]);
    assert_eq!(now["hubs"][0]["write"]["status"], "wrote", "{now}");
}

/// With the writes off, `now` writes and pays nothing and `status` says so;
/// on again, it writes.
#[test]
fn backup_hub_off_writes_nothing_until_on_again() {
    let hub = Server::with_backups(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);

    assert_eq!(json(&alice, &["backup", "hub", "off"])["enabled"], false);
    assert_eq!(json(&alice, &["backup", "hub", "status"])["enabled"], false);
    let text = ok(wallet(&alice, &["backup", "hub", "status"], None));
    assert!(text.starts_with("hub backups off\n"), "{text}");
    let now = json(&alice, &["backup", "hub", "now"]);
    assert_eq!(now["enabled"], false);
    assert_eq!(now["hubs"], serde_json::json!([]));
    assert_eq!(available(&alice), (5_000, 0));
    assert!(json(&alice, &["backup", "hub", "status"])["hubs"][0]["last_write"].is_null());

    assert_eq!(json(&alice, &["backup", "hub", "on"])["enabled"], true);
    let now = json(&alice, &["backup", "hub", "now"]);
    assert_eq!(now["hubs"][0]["write"]["status"], "wrote", "{now}");
    assert_eq!(available(&alice), (4_997, 0));
}

/// A hub keeping no backups is listed so, and nothing is written there.
#[test]
fn backup_hub_status_says_a_hub_keeps_no_backups() {
    let hub = Server::start(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);
    let status = json(&alice, &["backup", "hub", "status"]);
    assert!(status["hubs"][0]["terms"].is_null(), "{status}");
    let text = ok(wallet(&alice, &["backup", "hub", "status"], None));
    assert!(text.contains("keeps no backups"), "{text}");
    let now = json(&alice, &["backup", "hub", "now"]);
    assert_eq!(now["hubs"], serde_json::json!([]));
    assert_eq!(available(&alice), (5_000, 0));
}

/// The words of a wallet restore it, from the backup its hub keeps: the
/// same balance, the hub trusted again, and the same again changes nothing.
#[test]
fn a_wallet_is_restored_from_its_words_and_the_backup_its_hub_keeps() {
    let hub = Server::with_backups(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);
    let words = json(&alice, &["backup", "words"])["words"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(words.split(' ').count(), 12);
    json(&alice, &["backup", "hub", "now"]);
    let (balance, _) = available_msat(&alice);

    let copy = dir.path().join("copy").join("wallet.sqlite");
    let restored = json_in(
        &copy,
        &["init", "--restore", "--hub", &hub.url()],
        &format!("{words}\n"),
    );
    assert_eq!(
        restored["address"],
        json(&alice, &["receive", "--address"])["address"]
    );
    let said = &restored["restored"];
    assert_eq!(said["hubs"], 1, "{restored}");
    assert_eq!(said["from"], hub.url());
    assert!(said["made_at"].is_u64(), "{restored}");
    assert_eq!(said["unreachable"], serde_json::json!([]));
    assert_eq!(said["problems"], serde_json::json!([]));
    assert_eq!(
        (&said["contracts"], &said["recoveries"]),
        (&serde_json::json!(0), &serde_json::json!(0))
    );
    assert_eq!(said["contract_problems"], serde_json::json!([]));
    assert!(!holds_contracts(&copy), "no contract found, no store made");
    assert_eq!(said["balance"].as_f64().unwrap() * 1_000.0, balance as f64);
    assert!(said["notes"].as_u64().unwrap() >= 1);
    assert_eq!(available_msat(&copy), (balance, 0));
    assert_eq!(json(&copy, &["hub", "list"])[0]["url"], hub.url());

    let again = json(&copy, &["backup", "hub", "restore", "--hub", &hub.url()]);
    assert_eq!(again["notes"], 0, "{again}");
    assert_eq!(again["hubs"], 1);
    assert_eq!(again["problems"], serde_json::json!([]));
    assert_eq!(again["contracts"], 0, "{again}");
    assert_eq!(again["contract_problems"], serde_json::json!([]));
    assert_eq!(available_msat(&copy), (balance, 0));
    assert_eq!(json(&copy, &["hub", "list"]).as_array().unwrap().len(), 1);
    let text = ok(wallet(
        &copy,
        &["backup", "hub", "restore", "--hub", &hub.url()],
        None,
    ));
    assert!(text.contains("restored from the backup of"), "{text}");
}

/// Words that are no recovery words, or a hub keeping nothing of the wallet,
/// restore nothing and say so; the words are never an argument.
#[test]
fn a_restore_refuses_bad_words_and_says_when_no_hub_keeps_a_backup() {
    let hub = Server::with_backups(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);
    let words = json(&alice, &["backup", "words"])["words"]
        .as_str()
        .unwrap()
        .to_owned();

    let bad = dir.path().join("bad").join("wallet.sqlite");
    let args = ["--json", "init", "--restore", "--hub", &hub.url()];
    failed(
        wallet(&bad, &args, Some("not recovery words\n")),
        1,
        "not recovery words",
    );
    assert!(!bad.exists());
    failed(
        wallet(&bad, &["init", "--restore"], Some(&words)),
        1,
        "no hub to ask",
    );
    assert!(!bad.exists());

    // Written nowhere yet: nothing to take, the wallet made all the same.
    let empty = dir.path().join("empty").join("wallet.sqlite");
    let said = json_in(&empty, &["init", "--restore", "--hub", &hub.url()], &words);
    assert!(said["restored"]["made_at"].is_null(), "{said}");
    let text = ok(wallet(
        &empty,
        &["backup", "hub", "restore", "--hub", &hub.url()],
        None,
    ));
    assert!(text.contains("nothing restored"), "{text}");
    failed(
        wallet(
            &empty,
            &["init", "--restore", "--hub", &hub.url()],
            Some(&words),
        ),
        1,
        "",
    );
}

/// A terminal is asked for the words, which are not an argument.
#[cfg(unix)]
#[test]
fn a_restore_asks_a_terminal_for_its_words() {
    let hub = Server::with_backups(FEE);
    let dir = tempfile::tempdir().unwrap();
    let alice = funded(dir.path(), "alice", &hub, 5_000);
    let words = json(&alice, &["backup", "words"])["words"]
        .as_str()
        .unwrap()
        .to_owned();
    json(&alice, &["backup", "hub", "now"]);
    let (balance, _) = available_msat(&alice);

    let copy = dir.path().join("copy").join("wallet.sqlite");
    let args = ["init", "--restore", "--hub", &hub.url()];
    let (output, shown) = support::answered(&copy, &args, &format!("{words}\n"));
    assert!(output.status.success(), "{shown}");
    assert!(shown.contains("Recovery words"), "{shown}");
    assert_eq!(available_msat(&copy), (balance, 0));
}
