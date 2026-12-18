//! `14-discovery-hub.json`: the hub's part of chapter 14,
//! `docs/spec/14-discovery.md`.

use crate::harness::File;
use bitcoin::secp256k1::{Keypair, Secp256k1};
use hex::encode as h;
use licash::{crypto::tagged_hash, note::IssuerKeys};
use licash_hub::{Hub, Policy};
use serde_json::json;

const KEYS: &str = "Keys";

fn seed_at(first: u8, step: u8) -> [u8; 32] {
    let mut seed = [0; 32];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = first.wrapping_add(step.wrapping_mul(i as u8));
    }
    seed
}

fn hub_of(seed: &[u8; 32]) -> (tempfile::TempDir, Hub) {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
    Hub::init(&dir.path().join("random-seed"), &db).unwrap();
    std::fs::write(&file, format!("{}\n", h(seed))).unwrap();
    let id = *IssuerKeys::from_seed(seed, 0).id();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("UPDATE keysets SET id = ?1 WHERE idx = 0", [id])
        .unwrap();
    drop(conn);
    let hub = Hub::open(&file, &db, Policy::default()).unwrap();
    (dir, hub)
}

#[test]
fn discovery_hub() {
    let mut f = File::new("14-discovery-hub", "14-discovery.md");
    let seeds = [
        ("fixed", seed_at(0, 1)),
        ("alice", [1; 32]),
        ("bob", [2; 32]),
        ("ones", [0xff; 32]),
        ("descending", seed_at(0xff, 0xff)),
    ];
    let mut named = Vec::new();
    for (name, seed) in seeds {
        let (_dir, hub) = hub_of(&seed);
        let secret = hub.nostr_secret().unwrap();
        assert_eq!(secret, tagged_hash("licash-hub/nostr", &[&seed]));
        let nostr = hub.advertise().unwrap().nostr.unwrap();
        let pair = Keypair::from_seckey_slice(&Secp256k1::new(), &secret).unwrap();
        assert_eq!(nostr, h(pair.x_only_public_key().0.serialize()));
        assert!(!named.contains(&nostr));
        named.push(nostr.clone());
        f.vector(
            &format!("nostr-key/{name}"),
            KEYS,
            json!({ "seed": h(seed) }),
            json!({ "secret": h(secret), "nostr": nostr }),
        );
    }
    f.check();
}
