//! `15-delivery.json`: chapter 15, `docs/spec/15-delivery.md`, the mailbox on
//! Nostr. The inbox and the payment note are `15-delivery-wallet.json`.

use crate::harness::File;
use hex::encode as h;
use licash_api::{host::remote_relay, Hex, Payment};
use licash_nostr::mailbox::{
    drop_filter, drop_keys, filter, open, open_drop, upcoming, wrap, Paging, COMMON_MAX_EVENT,
    DROP, DROP_KEPT, KEEP, LOOKED_BACK, MAX_DROPS, MAX_MAIL, MAX_PAGES, MAX_WRAP, PAYMENT, POW,
};
use nostr::{
    nips::{
        nip13::SingleThreadPow,
        nip44::{
            self,
            v2::{encrypt_to_bytes_with_nonce, ConversationKey},
        },
    },
    prelude::{Event, EventId, Keys, Kind, PublicKey, SecretKey, Tag, Timestamp, UnsignedEvent},
};
use serde_json::{json, Value};
use std::time::Duration;

const NOW: u64 = 1_800_000_000;
const SEAL_NONCE: [u8; 32] = [0x11; 32];
const WRAP_NONCE: [u8; 32] = [0x22; 32];

fn keys(n: u8) -> Keys {
    Keys::new(SecretKey::from_slice(&[n; 32]).unwrap())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
        out.extend(std::iter::repeat_n('=', 3 - chunk.len()));
    }
    out
}

fn payload(secret: &SecretKey, to: &PublicKey, plaintext: &str, nonce: [u8; 32]) -> String {
    let conversation = ConversationKey::derive(secret, to).unwrap();
    base64(&encrypt_to_bytes_with_nonce(&conversation, plaintext.as_bytes(), nonce).unwrap())
}

fn assemble(unsigned: &UnsignedEvent, sig: Value) -> Event {
    let mut json = serde_json::to_value(unsigned).unwrap();
    json["sig"] = sig;
    serde_json::from_value(json).unwrap()
}

/// `unsigned` signed by `keys`: with `pinned` as it is, else with the
/// signature the committed file holds at `name.field` while it verifies.
fn signed(
    f: &File,
    name: &str,
    field: &str,
    keys: &Keys,
    unsigned: &mut UnsignedEvent,
    pinned: Option<Vec<u8>>,
) -> Event {
    let id = unsigned.id();
    if let Some(sig) = pinned {
        return assemble(unsigned, json!(h(sig)));
    }
    if let Some(sig) = f.kept(name, field) {
        let kept = assemble(unsigned, json!(h(sig)));
        if kept.verify().is_ok() {
            return kept;
        }
    }
    let sig = serde_json::to_value(keys.sign_schnorr(id.as_bytes())).unwrap();
    assemble(unsigned, sig)
}

fn flip(text: &str) -> String {
    let last = if text.ends_with('0') { '1' } else { '0' };
    format!("{}{last}", &text[..text.len() - 1])
}

#[derive(Clone)]
enum RumorId {
    Own,
    Wrong,
    Absent,
}

#[derive(Clone)]
struct Build {
    kind: u16,
    content: String,
    rumor_at: u64,
    seal_at: u64,
    wrap_at: u64,
    seal_kind: Kind,
    seal_tags: Vec<Tag>,
    rumor_by: Keys,
    rumor_id: RumorId,
    seal_sig: Option<Vec<u8>>,
}

impl Build {
    fn new(kind: u16, content: &str) -> Self {
        Build {
            kind,
            content: content.into(),
            rumor_at: NOW,
            seal_at: NOW - 100_000,
            wrap_at: NOW - 150_000,
            seal_kind: Kind::Seal,
            seal_tags: vec![],
            rumor_by: keys(1),
            rumor_id: RumorId::Own,
            seal_sig: None,
        }
    }
}

#[derive(Clone)]
struct Built {
    wrap: Event,
    seal: Event,
    rumor: UnsignedEvent,
}

fn build(f: &File, name: &str, sig_field: &str, b: &Build) -> Built {
    let (sealer, wrapper, mailbox) = (keys(1), keys(0x0c), keys(0x07));
    let mut rumor = UnsignedEvent::new(
        b.rumor_by.public_key(),
        Timestamp::from_secs(b.rumor_at),
        Kind::Custom(b.kind),
        [],
        b.content.as_str(),
    );
    match b.rumor_id {
        RumorId::Own => rumor.ensure_id(),
        RumorId::Wrong => rumor.id = Some(EventId::from_byte_array([7; 32])),
        RumorId::Absent => {}
    }
    let content = payload(
        sealer.secret_key(),
        &mailbox.public_key(),
        &rumor.as_json(),
        SEAL_NONCE,
    );
    let mut unsigned_seal = UnsignedEvent::new(
        sealer.public_key(),
        Timestamp::from_secs(b.seal_at),
        b.seal_kind,
        b.seal_tags.clone(),
        content,
    );
    let seal = signed(
        f,
        name,
        "seal_sig",
        &sealer,
        &mut unsigned_seal,
        b.seal_sig.clone(),
    );
    let content = payload(
        wrapper.secret_key(),
        &mailbox.public_key(),
        &seal.as_json(),
        WRAP_NONCE,
    );
    let at = Timestamp::from_secs(b.wrap_at);
    let unsigned = UnsignedEvent::new(
        wrapper.public_key(),
        at,
        Kind::GiftWrap,
        [
            Tag::public_key(mailbox.public_key()),
            Tag::expiration(at + KEEP),
        ],
        content,
    );
    let Ok(mut mined) = unsigned.mine(&SingleThreadPow, POW);
    let wrap = signed(f, name, sig_field, &wrapper, &mut mined, None);
    Built { wrap, seal, rumor }
}

fn mail_json(mail: &licash_nostr::mailbox::Mail) -> Value {
    json!({"id": mail.id, "content": mail.content, "at": mail.at})
}

fn payment_json(note: bool) -> String {
    let payment = Payment {
        hub: "https://hub.example".into(),
        keyset: Hex(vec![0x0a; 32]),
        signed: Hex(vec![0xbb; 24]),
        unlock: Hex(vec![0xcc; 32]),
        note: note.then(|| Hex(vec![0xdd; 528])),
    };
    serde_json::to_string(&payment).unwrap()
}

struct Open {
    mailbox: u8,
    now: u64,
    as_drop: bool,
}

/// A refusal or a reading of `wrap` by the mailbox of `mailbox_secret`.
fn opening(
    f: &mut File,
    name: &str,
    section: &str,
    wrap: &Event,
    seal_sig: &Event,
    Open {
        mailbox,
        now,
        as_drop,
    }: Open,
    accepted: bool,
) {
    let read = |k: &Keys| {
        let now = Timestamp::from_secs(now);
        if as_drop {
            open_drop(k, wrap, now)
        } else {
            open(k, wrap, now)
        }
    };
    let mail = read(&keys(mailbox));
    assert_eq!(mail.is_some(), accepted, "{name}");
    let mut input = serde_json::to_value(wrap).unwrap();
    input["seal_sig"] = json!(seal_sig.sig.to_string());
    input["mailbox_secret"] = json!(h([mailbox; 32]));
    input["now"] = json!(now);
    input["reads"] = json!(if as_drop { "drop" } else { "payment" });
    let output = match &mail {
        Some(mail) => {
            let mut out = mail_json(mail);
            out["valid"] = json!(true);
            out
        }
        None => json!({"valid": false}),
    };
    f.vector(name, section, input, output);
}

#[test]
fn delivery_vectors() {
    let mut f = File::new("15-delivery", "15-delivery.md");
    let mailbox = keys(0x07);

    for (name, a, b) in [
        ("nip44/conversation-1-2", 1u8, 2u8),
        ("nip44/conversation-7-12", 7, 12),
    ] {
        let (a, b) = (keys(a), keys(b));
        let one = ConversationKey::derive(a.secret_key(), &b.public_key()).unwrap();
        let two = ConversationKey::derive(b.secret_key(), &a.public_key()).unwrap();
        assert_eq!(one.as_bytes(), two.as_bytes());
        f.vector(
            name,
            "The seal and the gift wrap",
            json!({"secret": h(a.secret_key().secret_bytes()), "public": h(b.public_key().to_bytes())}),
            json!({"conversation_key": h(one.as_bytes())}),
        );
    }
    let (a, b) = (keys(1), keys(2));
    for (name, text) in [
        ("nip44/payload-1", "a".to_string()),
        ("nip44/payload-32", "b".repeat(32)),
        ("nip44/payload-33", "c".repeat(33)),
        (
            "nip44/payload-unicode",
            "licash \u{26a1} caf\u{e9}".to_string(),
        ),
    ] {
        let sealed = payload(a.secret_key(), &b.public_key(), &text, [0x42; 32]);
        assert_eq!(
            nip44::decrypt(b.secret_key(), &a.public_key(), &sealed).unwrap(),
            text
        );
        f.vector(
            name,
            "The seal and the gift wrap",
            json!({
                "secret": h(a.secret_key().secret_bytes()),
                "public": h(b.public_key().to_bytes()),
                "nonce": h([0x42u8; 32]),
                "plaintext": text,
            }),
            json!({"payload": sealed}),
        );
    }
    for (name, len) in [
        ("nip44/long-65535", 65_535usize),
        ("nip44/long-65536", 65_536),
    ] {
        let text = "a".repeat(len);
        let sealed = payload(a.secret_key(), &b.public_key(), &text, [0x42; 32]);
        assert_eq!(
            nip44::decrypt(b.secret_key(), &a.public_key(), &sealed).unwrap(),
            text
        );
        f.vector(
            name,
            "The seal and the gift wrap",
            json!({
                "secret": h(a.secret_key().secret_bytes()),
                "public": h(b.public_key().to_bytes()),
                "nonce": h([0x42u8; 32]),
                "plaintext_byte": "61",
                "plaintext_len": len,
            }),
            json!({"valid": true, "payload_chars": sealed.len(), "payload_head": &sealed[..80]}),
        );
    }

    let note = Build::new(PAYMENT, &payment_json(true));
    let (mut base, mut drop_base) = (None, None);
    for (name, section, build_for) in [
        (
            "rumor/payment",
            "The rumor",
            Build::new(PAYMENT, &payment_json(false)),
        ),
        (
            "rumor/payment-with-note",
            "The seal and the gift wrap",
            note.clone(),
        ),
        (
            "drop/wrap",
            "Drops",
            Build::new(DROP, "licash:tlicashbearer1qqqq"),
        ),
    ] {
        let built = build(&f, name, "sig", &build_for);
        match name {
            "rumor/payment-with-note" => base = Some(built.clone()),
            "drop/wrap" => drop_base = Some(built.clone()),
            _ => {}
        }
        let drop = build_for.kind == DROP;
        let read = if drop {
            open_drop(&mailbox, &built.wrap, Timestamp::from_secs(NOW))
        } else {
            open(&mailbox, &built.wrap, Timestamp::from_secs(NOW))
        };
        let mail = read.expect(name);
        assert_eq!(mail.content, build_for.content);
        assert_eq!(built.wrap.kind, Kind::GiftWrap);
        assert!(built.wrap.id.check_pow(POW.get()));
        let names: Vec<_> = built
            .wrap
            .tags
            .iter()
            .map(|t| t.kind().to_string())
            .collect();
        assert_eq!(names, ["p", "expiration", "nonce"]);
        let mut rumor = serde_json::to_value(&built.rumor).unwrap();
        rumor["id"] = json!(built.rumor.compute_id().to_hex());
        f.vector(
            name,
            section,
            json!({
                "mailbox_secret": h([0x07u8; 32]),
                "sealer_secret": h([1u8; 32]),
                "wrap_secret": h([0x0cu8; 32]),
                "rumor_kind": build_for.kind,
                "rumor_content": build_for.content,
                "rumor_created_at": build_for.rumor_at,
                "seal_created_at": build_for.seal_at,
                "wrap_created_at": build_for.wrap_at,
                "seal_nonce": h(SEAL_NONCE),
                "wrap_nonce": h(WRAP_NONCE),
                "seal_sig": built.seal.sig.to_string(),
                "sig": built.wrap.sig.to_string(),
            }),
            json!({
                "valid": true,
                "rumor": rumor,
                "seal_id": built.seal.id.to_hex(),
                "wrap": serde_json::to_value(&built.wrap).unwrap(),
                "mail": mail_json(&mail),
            }),
        );
    }

    let real = wrap(
        mailbox.public_key(),
        "x",
        &keys(1),
        Timestamp::from_secs(NOW),
    )
    .unwrap();
    let real_names: Vec<_> = real.tags.iter().map(|t| t.kind().to_string()).collect();
    assert_eq!(real_names, ["p", "expiration", "nonce"]);
    assert!(open(&mailbox, &real, Timestamp::from_secs(NOW)).is_some());

    let (base, drop_base) = (base.unwrap(), drop_base.unwrap());
    let expires = base.wrap.created_at.as_secs() + KEEP.as_secs();
    opening(
        &mut f,
        "open/payment",
        "What a payee checks on a wrap",
        &base.wrap,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: false,
        },
        true,
    );
    opening(
        &mut f,
        "open/last-second",
        "What a payee checks on a wrap",
        &base.wrap,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: expires,
            as_drop: false,
        },
        true,
    );
    opening(
        &mut f,
        "open/expired",
        "What a payee checks on a wrap",
        &base.wrap,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: expires + 1,
            as_drop: false,
        },
        false,
    );
    opening(
        &mut f,
        "open/other-mailbox",
        "What a payee checks on a wrap",
        &base.wrap,
        &base.seal,
        Open {
            mailbox: 0x08,
            now: NOW,
            as_drop: false,
        },
        false,
    );
    opening(
        &mut f,
        "open/drop-as-payment",
        "What a payee checks on a wrap",
        &drop_base.wrap,
        &drop_base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: false,
        },
        false,
    );
    opening(
        &mut f,
        "open/payment-as-drop",
        "Drops",
        &base.wrap,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: true,
        },
        false,
    );
    opening(
        &mut f,
        "open/drop",
        "Drops",
        &drop_base.wrap,
        &drop_base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: true,
        },
        true,
    );
    let drop_end = drop_base.wrap.created_at.as_secs() + KEEP.as_secs();
    opening(
        &mut f,
        "open/drop-expired",
        "Drops",
        &drop_base.wrap,
        &drop_base.seal,
        Open {
            mailbox: 0x07,
            now: drop_end + 1,
            as_drop: true,
        },
        false,
    );

    let mut bad_id = serde_json::to_value(&base.wrap).unwrap();
    bad_id["id"] = json!(flip(&base.wrap.id.to_hex()));
    let bad_id: Event = serde_json::from_value(bad_id).unwrap();
    opening(
        &mut f,
        "open/wrap-bad-id",
        "What a payee checks on a wrap",
        &bad_id,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: false,
        },
        false,
    );
    let mut bad_sig = serde_json::to_value(&base.wrap).unwrap();
    bad_sig["sig"] = json!(flip(&base.wrap.sig.to_string()));
    let bad_sig: Event = serde_json::from_value(bad_sig).unwrap();
    opening(
        &mut f,
        "open/wrap-bad-sig",
        "What a payee checks on a wrap",
        &bad_sig,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: false,
        },
        false,
    );

    let mut kind = serde_json::to_value(&base.wrap).unwrap();
    kind["kind"] = json!(1060);
    let kind: Event = serde_json::from_value(kind).unwrap();
    opening(
        &mut f,
        "open/wrap-kind",
        "What a payee checks on a wrap",
        &kind,
        &base.seal,
        Open {
            mailbox: 0x07,
            now: NOW,
            as_drop: false,
        },
        false,
    );

    let oversize = json!({
        "id": base.wrap.id.to_hex(),
        "pubkey": base.wrap.pubkey.to_hex(),
        "created_at": base.wrap.created_at.as_secs(),
        "kind": 1059,
        "tags": serde_json::to_value(&base.wrap.tags).unwrap(),
        "content": "A".repeat(MAX_WRAP + 1),
        "sig": base.wrap.sig.to_string(),
    });
    let oversize: Event = serde_json::from_value(oversize).unwrap();
    assert!(open(&mailbox, &oversize, Timestamp::from_secs(NOW)).is_none());
    f.vector(
        "open/content-over-limit",
        "What a payee checks on a wrap",
        json!({
            "wrap": {"kind": 1059, "content_bytes": MAX_WRAP + 1, "content_char": "A"},
            "mailbox_secret": h([0x07u8; 32]),
            "now": NOW,
        }),
        json!({"valid": false}),
    );

    let defects: [(&str, Build); 6] = [
        (
            "open/seal-tags",
            Build {
                seal_tags: vec![Tag::parse(["x", "y"]).unwrap()],
                ..note.clone()
            },
        ),
        (
            "open/seal-kind",
            Build {
                seal_kind: Kind::TextNote,
                ..note.clone()
            },
        ),
        (
            "open/rumor-sender",
            Build {
                rumor_by: keys(9),
                ..note.clone()
            },
        ),
        (
            "open/rumor-id",
            Build {
                rumor_id: RumorId::Wrong,
                ..note.clone()
            },
        ),
        (
            "open/rumor-no-id",
            Build {
                rumor_id: RumorId::Absent,
                ..note.clone()
            },
        ),
        (
            "open/seal-bad-sig",
            Build {
                seal_sig: Some(hex::decode(flip(&base.seal.sig.to_string())).unwrap()),
                ..note.clone()
            },
        ),
    ];
    for (name, defect) in defects {
        let built = build(&f, name, "sig", &defect);
        let accepted = name == "open/rumor-no-id";
        opening(
            &mut f,
            name,
            "What a payee checks on a wrap",
            &built.wrap,
            &built.seal,
            Open {
                mailbox: 0x07,
                now: NOW,
                as_drop: false,
            },
            accepted,
        );
    }

    let to = mailbox.public_key();
    let hex_to = h(to.to_bytes());
    for (name, section, filter) in [
        ("filter/all-mail", "Relay filters", filter(to)),
        ("filter/pushed", "Relay filters", upcoming(to)),
        ("filter/drop", "Drops", drop_filter(to)),
    ] {
        f.vector(
            name,
            section,
            json!({"mailbox": hex_to}),
            json!({"filter": serde_json::to_value(&filter).unwrap()}),
        );
    }
    let timeout = Duration::from_secs(10);
    let ago = |back: u64| Timestamp::from_secs(NOW - back);
    let paging = Paging::new(to, Timestamp::from_secs(NOW));
    let first = serde_json::to_value(paging.page()).unwrap();
    f.vector(
        "paging/first",
        "Relay filters",
        json!({"mailbox": hex_to}),
        json!({"filter": first}),
    );
    for (name, fresh, until) in [
        ("paging/full-page-fresh", 9usize, 100u64),
        ("paging/full-page-read", 0, 100),
    ] {
        let mut paging = Paging::new(to, Timestamp::from_secs(NOW));
        assert_eq!(
            paging.answered(MAX_MAIL, fresh, Some(ago(until)), Duration::ZERO, timeout),
            None
        );
        f.vector(
            name,
            "Relay filters",
            json!({"mailbox": hex_to, "now": NOW, "answered": MAX_MAIL, "fresh": fresh, "oldest": NOW - until}),
            json!({"filter": serde_json::to_value(paging.page()).unwrap()}),
        );
    }
    for (name, answered, back) in [
        ("paging/short-page", 3usize, 500u64),
        ("paging/looked-back", MAX_MAIL, LOOKED_BACK.as_secs()),
    ] {
        let mut paging = Paging::new(to, Timestamp::from_secs(NOW));
        let done = paging.answered(answered, 3, Some(ago(back)), Duration::ZERO, timeout);
        assert_eq!(done, Some(false));
        f.vector(
            name,
            "Relay filters",
            json!({"mailbox": hex_to, "now": NOW, "answered": answered, "fresh": 3, "oldest": NOW - back}),
            json!({"done": true, "read_through": true}),
        );
    }

    f.vector(
        "limits/constants",
        "Acknowledgements and limits",
        json!({}),
        json!({
            "payment_kind": PAYMENT,
            "drop_kind": DROP,
            "wrap_content_max": MAX_WRAP,
            "page": MAX_MAIL,
            "pow_bits": POW.get(),
            "keep_secs": KEEP.as_secs(),
            "looked_back_secs": LOOKED_BACK.as_secs(),
            "max_pages": MAX_PAGES,
            "drop_kept_secs": DROP_KEPT.as_secs(),
            "drops_asked": MAX_DROPS,
            "common_max_event": COMMON_MAX_EVENT,
        }),
    );
    let drop_one = drop_keys(&[9; 32]).unwrap();
    f.vector(
        "drop/key",
        "Drops",
        json!({"secret": h([9u8; 32])}),
        json!({"public_key": h(drop_one.public_key().to_bytes())}),
    );
    assert!(drop_keys(&[0; 32]).is_err());
    f.vector(
        "drop/key-zero",
        "Drops",
        json!({"secret": h([0u8; 32])}),
        json!({"valid": false}),
    );

    for (name, url, reached) in [
        ("relay/wss-public", "wss://relay.example", true),
        ("relay/wss-onion", "wss://abc.onion", true),
        ("relay/ws-onion", "ws://abc.onion", true),
        ("relay/ws-public", "ws://relay.example", false),
        ("relay/http", "https://relay.example", false),
        ("relay/credentials", "wss://user:pass@relay.example", false),
        ("relay/user-only", "wss://user@relay.example", false),
        ("relay/localhost", "wss://localhost", false),
        ("relay/private-ip", "wss://192.168.1.2", false),
        ("relay/local-name", "wss://relay.local", false),
        ("relay/not-a-url", "relay.example", false),
    ] {
        assert_eq!(remote_relay(url), reached, "{name}");
        f.vector(
            name,
            "The mailbox key and the relays",
            json!({"url": url}),
            json!({"reached": reached}),
        );
    }

    for (name, with_note) in [("payment/plain", false), ("payment/with-note", true)] {
        let text = payment_json(with_note);
        let value: Value = serde_json::from_str(&text).unwrap();
        let read: Payment = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(read.note.is_some(), with_note);
        f.vector(
            name,
            "The rumor",
            {
                let mut input = json!({
                    "hub": "https://hub.example",
                    "keyset": h([0x0au8; 32]),
                    "signed": h([0xbbu8; 24]),
                    "unlock": h([0xccu8; 32]),
                });
                if with_note {
                    input["note"] = json!(h([0xddu8; 528]));
                }
                input
            },
            json!({"content": text, "object": value}),
        );
    }
    for (name, body) in [
        (
            "payment/read-no-note-field",
            json!({"hub": "h", "keyset": "0a", "signed": "bb", "unlock": "cc"}),
        ),
        (
            "payment/read-odd-hex",
            json!({"hub": "h", "keyset": "0a", "signed": "b", "unlock": "cc"}),
        ),
        (
            "payment/read-no-hub",
            json!({"keyset": "0a", "signed": "bb", "unlock": "cc"}),
        ),
        (
            "payment/read-hub-not-text",
            json!({"hub": 1, "keyset": "0a", "signed": "bb", "unlock": "cc"}),
        ),
    ] {
        let read = serde_json::from_value::<Payment>(body.clone());
        let output = match &read {
            Ok(_) => json!({"valid": true}),
            Err(_) => json!({"valid": false}),
        };
        f.vector(
            name,
            "The rumor",
            json!({"content": body.to_string()}),
            output,
        );
    }

    f.check();
}
