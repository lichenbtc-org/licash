//! The formats a wallet file stores beside the protocol's bytes: JSON
//! bodies of the hub API and a note's bytes. A file written by one
//! version is read by the next, so a change here breaks wallets in the
//! field. The fixtures come from `write_fixtures`; never rewrite them to
//! make a change pass: only at a reset (value notes were one).

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::path::PathBuf;

use licash::{
    crypto::ScalarBytes,
    note::{Message, Note},
    spend::ChainProfile,
};
use licash_api::{Info, Offer, Release, SpendFee};
use licash_wallet::{Error, Wallet};
use net::{Fault, Link, Net, HUB};
use serde::{de::DeserializeOwned, Serialize};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// The fixture `name`, which serializes back to the same text.
fn read<T: Serialize + DeserializeOwned>(name: &str) -> T {
    let text = std::fs::read_to_string(fixture(name)).unwrap();
    let value: T = serde_json::from_str(&text).unwrap();
    assert_eq!(
        serde_json::to_string(&value).unwrap(),
        text.trim_end(),
        "{name}"
    );
    value
}

#[test]
fn stored_formats_still_read() {
    let info: Info = read("info.json");
    let keysets = info.keysets().unwrap();
    let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
    let offer: Offer = read("offer.json");
    let (proposal, witness) = offer.decode(lookup).unwrap();
    let release: Release = read("release.json");
    let (signed, shown) = release.decode(lookup).unwrap();
    assert_eq!(signed.proposal().id(), proposal.id());
    // The witness the offer and the release carry is one: it is the spend's.
    assert_eq!(shown, witness);
    assert_eq!(proposal.fee(), Msat::sats(2));

    let note = std::fs::read_to_string(fixture("note.hex")).unwrap();
    let note = Note::from_bytes(&keysets[0], &hex::decode(note.trim()).unwrap()).unwrap();
    assert_eq!(note.amount(), Msat::sats(12));
}

#[tokio::test]
#[ignore = "writes the fixtures: only for a new format, with a migration or at a reset"]
async fn write_fixtures() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(2),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.sqlite");
    let wallet = Wallet::create(
        &path,
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    wallet
        .receive(&net.pay(HUB, &wallet.address(), 12))
        .unwrap();
    net.fail(licash_api::RELEASE, Fault::Lost);
    let sent = wallet.send(HUB, &wallet.address(), Msat::sats(1)).await;
    assert!(matches!(sent, Err(Error::Pending { .. })), "{sent:?}");

    let db = rusqlite::Connection::open(&path).unwrap();
    let text = |sql: &str| -> String { db.query_row(sql, [], |r| r.get(0)).unwrap() };
    let files = [
        ("info.json", text("SELECT info FROM hubs")),
        ("offer.json", text("SELECT offer FROM sends")),
        ("release.json", text("SELECT release FROM sends")),
    ];
    // The note the wallet holds, as its bytes: its row's columns.
    let (id, amount, blinding, issuance): (Vec<u8>, i64, [u8; 32], Vec<u8>) = db
        .query_row(
            "SELECT id, amount, blinding, issuance FROM notes WHERE amount = 12000",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    let note = Note::from_compact_unverified(
        &Message::from_bytes(&id).unwrap(),
        Msat::from_msat(amount as u64),
        &ScalarBytes(blinding),
        &issuance,
    )
    .unwrap();
    let mut files = files.to_vec();
    files.push(("note.hex", hex::encode(note.to_bytes())));
    std::fs::create_dir_all(fixture("")).unwrap();
    for (name, text) in files {
        std::fs::write(fixture(name), text + "\n").unwrap();
    }
}
