//! `15-delivery-wallet.json`: chapter 15, `docs/spec/15-delivery.md`, the
//! hub's inbox and the text of a payment note. The mailbox is
//! `15-delivery.json`, from the `licash-nostr` crate.

use crate::harness::File;
use hex::encode as h;
use licash::{
    address::{Ephemeral, OwnerKeys},
    amount::Msat,
    crypto::ScalarBytes,
    spend::ProposalId,
};
use licash_api::{
    inbox::{
        self, Acknowledge, Acknowledged, Acknowledgment, Acks, AskAcks, Feed, Keep, Kept, Query,
        Receipt, Released, Take, Taken, Terms,
    },
    Hex,
};
use licash_wallet::{note_text, MAX_NOTE};
use serde_json::{json, Value};

const BOB: [u8; 32] = [2; 32];
const EPHEMERAL: [u8; 32] = [0x31; 32];
const SECTION_SECRET: &str = "The receipt secret";

fn hexes(n: u8, len: usize) -> Hex {
    Hex(vec![n; len])
}

fn json_of<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

#[test]
fn delivery_wallet_vectors() {
    let mut f = File::new("15-delivery-wallet", "15-delivery.md");

    let bob = OwnerKeys::from_seed(&BOB).unwrap();
    let ephemeral = Ephemeral::from_scalar(ScalarBytes(EPHEMERAL).to_scalar().unwrap()).unwrap();
    let a = ephemeral.public();
    let shared = ephemeral.shared(&bob.address()).unwrap();
    assert_eq!(bob.scan_key().shared(&a).unwrap(), shared);
    for (name, id_byte) in [("secret/payment-a", 0x51u8), ("secret/payment-b", 0x52)] {
        let id = ProposalId::from_bytes([id_byte; 32]);
        let (keep, ack) = Keep::new(&shared, &id);
        assert_eq!(keep.tag.0, inbox::tag(&shared));
        assert_eq!(keep.key.0, inbox::key(&shared));
        assert_eq!(keep.commitment.0, inbox::commitment(&ack));
        f.vector(
            name,
            SECTION_SECRET,
            json!({
                "ephemeral_secret": h(EPHEMERAL),
                "payee_wallet_seed": h(BOB),
                "id": h([id_byte; 32]),
            }),
            json!({
                "A": h(a.0),
                "shared": h(shared),
                "tag": h(inbox::tag(&shared)),
                "key": h(inbox::key(&shared)),
                "ack": h(ack),
                "commitment": h(inbox::commitment(&ack)),
            }),
        );
    }

    let id = ProposalId::from_bytes([0x51; 32]);
    let (keep, _) = Keep::new(&shared, &id);
    let noted = keep.clone().with_note(Some(vec![0xdd; inbox::NOTE_SEALED]));
    for (name, body) in [("keep/plain", &keep), ("keep/with-note", &noted)] {
        let value = json_of(body);
        assert!(serde_json::from_value::<Keep>(value.clone())
            .unwrap()
            .decode()
            .is_ok());
        f.vector(
            name,
            "Keeping a payment at release",
            json!({"keep": value}),
            json!({"valid": true}),
        );
    }
    let refused = [
        (
            "keep/tag-5-bytes",
            Keep {
                tag: hexes(1, 5),
                ..keep.clone()
            },
        ),
        (
            "keep/tag-3-bytes",
            Keep {
                tag: hexes(1, 3),
                ..keep.clone()
            },
        ),
        (
            "keep/key-31-bytes",
            Keep {
                key: hexes(1, 31),
                ..keep.clone()
            },
        ),
        (
            "keep/commitment-33-bytes",
            Keep {
                commitment: hexes(1, 33),
                ..keep.clone()
            },
        ),
        (
            "keep/note-527-bytes",
            keep.clone().with_note(Some(vec![1; 527])),
        ),
        (
            "keep/note-529-bytes",
            keep.clone().with_note(Some(vec![1; 529])),
        ),
        ("keep/note-empty", keep.clone().with_note(Some(vec![]))),
    ];
    for (name, body) in refused {
        assert!(body.decode().is_err(), "{name}");
        f.vector(
            name,
            "Keeping a payment at release",
            json!({"keep": json_of(&body)}),
            json!({"valid": false}),
        );
    }
    for (name, body) in [
        (
            "keep/not-hex",
            json!({"tag": "zz", "key": h([1u8; 32]), "commitment": h([2u8; 32])}),
        ),
        (
            "keep/no-key",
            json!({"tag": h([1u8; 4]), "commitment": h([2u8; 32])}),
        ),
    ] {
        assert!(
            serde_json::from_value::<Keep>(body.clone()).is_err(),
            "{name}"
        );
        f.vector(
            name,
            "Keeping a payment at release",
            json!({"keep": body}),
            json!({"valid": false}),
        );
    }

    let release = inbox::Release {
        release: licash_api::Release {
            keyset: hexes(0x0a, 32),
            signed: hexes(0xbb, 8),
            witness: hexes(0xcc, 8),
        },
        keep: Some(noted.clone()),
    };
    f.vector(
        "release/with-keep",
        "Keeping a payment at release",
        json!({"keyset": h([0x0au8; 32]), "signed": h([0xbbu8; 8]), "witness": h([0xccu8; 8]), "keep": json_of(&noted)}),
        json!({"body": json_of(&release)}),
    );
    for (name, kept) in [("released/kept", true), ("released/not-kept", false)] {
        let released = Released {
            released: licash_api::Released {
                unlock: hexes(0x0d, 32),
            },
            kept,
        };
        f.vector(
            name,
            "Keeping a payment at release",
            json!({"unlock": h([0x0du8; 32]), "kept": kept}),
            json!({"body": json_of(&released)}),
        );
    }

    for (name, terms) in [
        (
            "terms/full",
            json!({"min_fee_msat": 1000, "kept_for_secs": 3600}),
        ),
        ("terms/default-kept-for", json!({"min_fee_msat": 0})),
    ] {
        let read: Terms = serde_json::from_value(terms.clone()).unwrap();
        f.vector(
            name,
            "Terms",
            json!({"body": terms}),
            json!({"valid": true, "min_fee_msat": read.min_fee.msat().to_string(), "kept_for_secs": read.kept_for}),
        );
    }
    assert!(serde_json::from_value::<Terms>(json!({"kept_for_secs": 5})).is_err());
    f.vector(
        "terms/no-min-fee",
        "Terms",
        json!({"body": {"kept_for_secs": 5}}),
        json!({"valid": false}),
    );
    assert_eq!(Terms::default().kept_for, inbox::DEFAULT_KEPT_FOR);
    assert_eq!(Terms::default().min_fee, Msat::ZERO);
    f.vector(
        "terms/constants",
        "Terms",
        json!({}),
        json!({"default_kept_for_secs": inbox::DEFAULT_KEPT_FOR}),
    );

    for after in [0u64, 1_700_000_000_123_456] {
        f.vector(
            &format!("feed/query-{after}"),
            "The feed",
            json!({"after": after.to_string()}),
            json!({"path": inbox::feed(after), "body": json_of(&Query { after })}),
        );
    }
    let entry = inbox::Entry {
        seq: 7,
        ephemeral: Hex(a.0.to_vec()),
        tag: Hex(inbox::tag(&shared).to_vec()),
    };
    for (name, feed) in [
        (
            "feed/page",
            Feed {
                entries: vec![entry.clone()],
                more: true,
            },
        ),
        (
            "feed/empty",
            Feed {
                entries: vec![],
                more: false,
            },
        ),
    ] {
        f.vector(
            name,
            "The feed",
            json!({"entries": json_of(&feed.entries), "more": feed.more}),
            json!({"body": json_of(&feed)}),
        );
    }
    assert!(entry.decode().is_ok());
    f.vector(
        "feed/entry-decodes",
        "The feed",
        json!({"entry": json_of(&entry)}),
        json!({"valid": true}),
    );
    for (name, bad) in [
        (
            "feed/entry-ephemeral-32",
            inbox::Entry {
                ephemeral: hexes(2, 32),
                ..entry.clone()
            },
        ),
        (
            "feed/entry-tag-8",
            inbox::Entry {
                tag: hexes(2, 8),
                ..entry.clone()
            },
        ),
    ] {
        assert!(bad.decode().is_err(), "{name}");
        f.vector(
            name,
            "The feed",
            json!({"entry": json_of(&bad)}),
            json!({"valid": false}),
        );
    }

    let take = Take {
        payments: vec![Kept {
            seq: 7,
            key: Hex(inbox::key(&shared).to_vec()),
        }],
    };
    f.vector(
        "take/request",
        "Taking a payment",
        json!({"payments": json_of(&take.payments)}),
        json!({"body": json_of(&take)}),
    );
    let receipt = |note: bool| Receipt {
        keyset: hexes(0x0a, 32),
        signed: hexes(0xbb, 8),
        unlock: hexes(0xcc, 32),
        note: note.then(|| hexes(0xdd, inbox::NOTE_SEALED)),
    };
    let taken = Taken {
        payments: vec![Some(receipt(true)), None, Some(receipt(false))],
    };
    f.vector(
        "take/answer",
        "Taking a payment",
        json!({"payments": json_of(&taken.payments)}),
        json!({"body": json_of(&taken)}),
    );
    let payment = receipt(true).at("https://hub.example");
    f.vector(
        "take/payment-from-receipt",
        "Taking a payment",
        json!({"receipt": json_of(&receipt(true)), "hub": "https://hub.example"}),
        json!({"payment": json_of(&payment)}),
    );
    for (name, bytes, count, ok) in [
        ("take/ask-100", 32usize, 100usize, true),
        ("take/ask-101", 32, 101, false),
        ("take/key-31", 31, 1, false),
    ] {
        let keys: Vec<Hex> = (0..count).map(|_| hexes(1, bytes)).collect();
        let result = inbox::arrays::<32>(keys.iter(), "key");
        assert_eq!(result.is_ok(), ok, "{name}");
        f.vector(
            name,
            "Taking a payment",
            json!({"count": count, "key_bytes": bytes}),
            json!({"valid": ok}),
        );
    }

    let ack = Acknowledge {
        acks: vec![Acknowledgment {
            key: hexes(1, 32),
            ack: hexes(2, 32),
        }],
    };
    f.vector(
        "ack/request",
        "Acknowledging",
        json!({"acks": json_of(&ack.acks)}),
        json!({"body": json_of(&ack)}),
    );
    let acked = Acknowledged {
        acked: vec![true, false],
    };
    f.vector(
        "ack/answer",
        "Acknowledging",
        json!({"acked": acked.acked}),
        json!({"body": json_of(&acked)}),
    );
    let ask = AskAcks {
        keys: vec![hexes(1, 32), hexes(3, 32)],
    };
    f.vector(
        "acks/request",
        "Asking for acknowledgements",
        json!({"keys": json_of(&ask.keys)}),
        json!({"body": json_of(&ask)}),
    );
    let acks = Acks {
        acks: vec![Some(hexes(2, 32)), None],
    };
    f.vector(
        "acks/answer",
        "Asking for acknowledgements",
        json!({"acks": json_of(&acks.acks)}),
        json!({"body": json_of(&acks)}),
    );

    for (len, ok) in [(528usize, true), (527, false), (529, false), (0, false)] {
        let note = hexes(1, len);
        assert_eq!(inbox::sealed_note(Some(&note)).is_ok(), ok);
        f.vector(
            &format!("note/sealed-{len}"),
            "Keeping a payment at release",
            json!({"note_bytes": len}),
            json!({"valid": ok}),
        );
    }
    f.vector(
        "limits/constants",
        "The feed",
        json!({}),
        json!({"max_entries": inbox::MAX_ENTRIES, "max_asked": inbox::MAX_ASKED, "tag_bytes": inbox::TAG, "note_sealed": inbox::NOTE_SEALED}),
    );

    let long = "a".repeat(MAX_NOTE);
    let too_long = "a".repeat(MAX_NOTE + 1);
    let two_words = format!("{} {}", "a".repeat(100), "b".repeat(100));
    for (name, text) in [
        ("text/words", "  for the  pizza ".to_string()),
        (
            "text/white-space-kinds",
            "a\tb\nc\u{a0}d\u{2003}e".to_string(),
        ),
        ("text/200-bytes", long),
        ("text/201-bytes", too_long),
        ("text/two-words-200", two_words),
        ("text/multi-byte-200", "\u{e9}".repeat(100)),
        ("text/multi-byte-202", "\u{e9}".repeat(101)),
        ("text/empty", String::new()),
        ("text/only-white-space", " \t\n ".to_string()),
        ("text/control-bell", "a\u{7}b".to_string()),
        ("text/control-c1", "a\u{85}b".to_string()),
        ("text/reorder-rlo", "a\u{202e}b".to_string()),
        ("text/reorder-isolate", "a\u{2066}b\u{2069}".to_string()),
        ("text/reorder-mark", "a\u{200e}b".to_string()),
        ("text/arabic-letter-mark", "a\u{61c}b".to_string()),
        ("text/zero-width-space", "a\u{200b}b".to_string()),
        ("text/emoji", "pizza \u{1f355}".to_string()),
    ] {
        let said = note_text(&text);
        let output = match &said {
            Ok(said) => json!({"valid": true, "text": said}),
            Err(_) => json!({"valid": false}),
        };
        f.vector(name, "The plaintext", json!({"text": text}), output);
    }

    f.check();
}
