//! The wire form of lock notices and what their payer signs.

use licash::crypto::{Point, Signature};
use licash_api::{
    notices::{self, Entry, Notice, Page, Posted, SEALED},
    Hex,
};

fn notice() -> Notice {
    Notice {
        id: Hex(vec![1; 32]),
        ephemeral: Point([2; 33]),
        sealed: Hex(vec![3; SEALED]),
        signature: Signature([4; 64]),
    }
}

#[test]
fn the_digest_covers_every_field_but_the_signature() {
    let base = notice();
    let digest = base.digest();
    assert_eq!(
        Notice {
            signature: Signature([9; 64]),
            ..notice()
        }
        .digest(),
        digest
    );
    for changed in [
        Notice {
            id: Hex(vec![5; 32]),
            ..notice()
        },
        Notice {
            ephemeral: Point([5; 33]),
            ..notice()
        },
        Notice {
            sealed: Hex(vec![5; SEALED]),
            ..notice()
        },
        Notice {
            sealed: Hex(vec![3; SEALED - 1]),
            ..notice()
        },
    ] {
        assert_ne!(changed.digest(), digest);
    }
}

#[test]
fn the_digest_is_domain_separated_and_does_not_slide_between_fields() {
    let digest = notice().digest();
    let untagged = licash::crypto::tagged_hash(
        "licash/other",
        &[&[1; 32][..], &[2; 33][..], &[3; SEALED][..]],
    );
    assert_ne!(digest, untagged);
    let a = Notice {
        id: Hex(vec![1; 31]),
        sealed: Hex([vec![1], vec![3; SEALED]].concat()),
        ..notice()
    };
    let b = Notice {
        id: Hex(vec![1; 32]),
        sealed: Hex(vec![3; SEALED]),
        ..notice()
    };
    assert_ne!(a.digest(), b.digest());
}

#[test]
fn a_notice_is_its_lock_and_exactly_its_sealed_bytes() {
    let n = notice();
    assert_eq!(n.lock().unwrap().as_bytes(), &[1; 32]);
    assert_eq!(n.sealed().unwrap().len(), SEALED);
    for sealed in [vec![], vec![0; SEALED - 1], vec![0; SEALED + 1]] {
        let bad = Notice {
            sealed: Hex(sealed),
            ..notice()
        };
        assert!(bad.sealed().is_err());
    }
    let bad = Notice {
        id: Hex(vec![1; 33]),
        ..notice()
    };
    assert!(bad.lock().is_err());
}

#[test]
fn the_feed_and_its_answers_are_as_documented() {
    assert_eq!(notices::PATH, "/v1/lock/notices");
    assert_eq!(notices::feed(7), "/v1/lock/notices?after=7");
    assert_eq!(notices::SEALED, 1536);
    assert_eq!(notices::MAX_ENTRIES, 32);
    assert_eq!(serde_json::to_string(&Posted {}).unwrap(), "{}");
    let page = Page {
        entries: vec![Entry {
            seq: 5,
            notice: notice(),
        }],
    };
    let text = serde_json::to_string(&page).unwrap();
    assert_eq!(serde_json::from_str::<Page>(&text).unwrap(), page);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["entries"][0]["seq"], 5);
    let mut keys: Vec<_> = value["entries"][0]["notice"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(keys, ["ephemeral", "id", "sealed", "signature"]);
}
