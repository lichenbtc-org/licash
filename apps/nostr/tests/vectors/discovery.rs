//! `14-discovery.json`: chapter 14, `docs/spec/14-discovery.md`.

use crate::harness::File;
use hex::encode as h;
use licash_api::host::public_host;
use licash_nostr::{
    announce::{
        event, filter, named_filter, newest, public_key, read, Announcement, Found, Role, EVERY,
        KIND, LIFETIME, MAX_AHEAD, MAX_EVENTS, MAX_KNOWN, MAX_NAME,
    },
    check_announced, default_relays, onion,
};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent, Keys, Kind, SecretKey, Tag, Timestamp};
use serde_json::{json, Value};

const AT: u64 = 1_800_000_000;
const NOW: u64 = AT + 600;
const HUB: &str = "https://hub.example";

fn keys(n: u8) -> Keys {
    Keys::new(SecretKey::from_slice(&[n; 32]).unwrap())
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Hub => "hub",
        Role::Swaps => "swaps",
        Role::Bridge => "bridge",
    }
}

fn announcement(urls: &[&str], network: &str, name: Option<&str>) -> Announcement {
    Announcement {
        urls: urls.iter().map(|u| u.to_string()).collect(),
        network: network.into(),
        name: name.map(str::to_owned),
    }
}

/// `fresh`, with the signature the committed file holds at `name` while it
/// still verifies: signatures are random, so a rewrite keeps them.
fn kept_sig(f: &File, name: &str, fresh: Event) -> Event {
    let Some(sig) = f.kept(name, "sig") else {
        return fresh;
    };
    let mut json = serde_json::to_value(&fresh).unwrap();
    json["sig"] = json!(h(sig));
    match serde_json::from_value::<Event>(json) {
        Ok(kept) if kept.verify().is_ok() => kept,
        _ => fresh,
    }
}

fn custom(f: &File, name: &str, kind: u16, tags: &[&[&str]], content: &str, at: u64) -> Event {
    let tags = tags.iter().map(|t| Tag::parse(t.iter().copied()).unwrap());
    let fresh = EventBuilder::new(Kind::Custom(kind), content)
        .tags(tags)
        .custom_created_at(Timestamp::from_secs(at))
        .finalize(&keys(3))
        .unwrap();
    kept_sig(f, name, fresh)
}

fn flip(text: &str) -> String {
    let last = if text.ends_with('0') { '1' } else { '0' };
    format!("{}{last}", &text[..text.len() - 1])
}

fn found_json(found: &Found) -> Value {
    let mut out = json!({
        "key": found.key,
        "urls": found.announcement.urls,
        "network": found.announcement.network,
        "at": found.at,
    });
    if let Some(name) = &found.announcement.name {
        out["name"] = json!(name);
    }
    out
}

fn reading(f: &mut File, name: &str, section: &str, event: &Event, role: Role, network: &str) {
    reading_at(f, name, section, event, role, network, NOW);
}

fn reading_at(
    f: &mut File,
    name: &str,
    section: &str,
    event: &Event,
    role: Role,
    network: &str,
    now: u64,
) {
    let mut input = serde_json::to_value(event).unwrap();
    input["role"] = json!(role_name(role));
    input["network"] = json!(network);
    input["now"] = json!(now);
    let found = read(event, role, network, Timestamp::from_secs(now));
    let output = match &found {
        Some(found) => {
            let mut out = found_json(found);
            out["valid"] = json!(true);
            out
        }
        None => json!({"valid": false}),
    };
    f.vector(name, section, input, output);
}

fn accepts(f: &mut File, name: &str, section: &str, event: &Event, role: Role, network: &str) {
    assert!(
        read(event, role, network, Timestamp::from_secs(NOW)).is_some(),
        "{name}"
    );
    reading(f, name, section, event, role, network);
}

fn refuses(f: &mut File, name: &str, section: &str, event: &Event, role: Role, network: &str) {
    assert!(
        read(event, role, network, Timestamp::from_secs(NOW)).is_none(),
        "{name}"
    );
    reading(f, name, section, event, role, network);
}

fn content_of(urls: &[&str], network: &str) -> String {
    serde_json::to_string(&announcement(urls, network, None)).unwrap()
}

const TAGS: &[&[&str]] = &[
    &["d", "hub"],
    &["t", "licash-hub"],
    &["expiration", "1800007200"],
];

#[test]
fn discovery_vectors() {
    let mut f = File::new("14-discovery", "14-discovery.md");

    for (role, tag) in [
        (Role::Hub, "hub"),
        (Role::Swaps, "swaps"),
        (Role::Bridge, "bridge"),
    ] {
        for (suffix, name) in [("", None), ("-named", Some("Example"))] {
            let case = format!("{tag}{suffix}");
            let vector = format!("event/{case}");
            let announced = announcement(&[HUB, "https://b.example"], "signet", name);
            let fresh = event(&keys(3), role, &announced, Timestamp::from_secs(AT)).unwrap();
            let signed = kept_sig(&f, &vector, fresh);
            assert!(signed.verify().is_ok());
            let mut input = json!({
                "secret": h([3u8; 32]),
                "role": tag,
                "urls": announced.urls,
                "network": "signet",
                "created_at": AT,
                "sig": signed.sig.to_string(),
            });
            if let Some(name) = name {
                input["name"] = json!(name);
            }
            let whole = serde_json::to_value(&signed).unwrap();
            let output = json!({
                "valid": true,
                "id": whole["id"],
                "pubkey": whole["pubkey"],
                "kind": whole["kind"],
                "tags": whole["tags"],
                "content": whole["content"],
            });
            f.vector(&vector, "Tags", input, output);
        }
    }
    f.vector(
        "event/constants",
        "The event",
        json!({}),
        json!({"kind": KIND, "lifetime_secs": LIFETIME.as_secs(), "every_secs": EVERY.as_secs()}),
    );

    for (name, ann) in [
        ("content/minimal", announcement(&[HUB], "signet", None)),
        (
            "content/named",
            announcement(&[HUB, "http://a.onion"], "bitcoin", Some("Example hub")),
        ),
        (
            "content/unicode-name",
            announcement(&[HUB], "mutinynet", Some("Café 日本")),
        ),
    ] {
        let mut input = json!({"urls": ann.urls, "network": ann.network});
        if let Some(n) = &ann.name {
            input["name"] = json!(n);
        }
        let text = serde_json::to_string(&ann).unwrap();
        assert_eq!(serde_json::from_str::<Announcement>(&text).unwrap(), ann);
        f.vector(name, "Content", input, json!({"content": text}));
    }
    for (name, text, ok) in [
        (
            "content/read-unknown-field",
            r#"{"urls":["https://hub.example"],"network":"signet","extra":[1]}"#,
            true,
        ),
        (
            "content/read-name-null",
            r#"{"urls":["https://hub.example"],"network":"signet","name":null}"#,
            true,
        ),
        (
            "content/read-whitespace",
            "{ \"urls\" : [\"https://hub.example\"], \"network\" : \"signet\" }",
            true,
        ),
        (
            "content/read-urls-not-array",
            r#"{"urls":"https://hub.example","network":"signet"}"#,
            false,
        ),
        (
            "content/read-url-not-string",
            r#"{"urls":[7],"network":"signet"}"#,
            false,
        ),
        (
            "content/read-no-network",
            r#"{"urls":["https://hub.example"]}"#,
            false,
        ),
        (
            "content/read-network-not-string",
            r#"{"urls":["https://hub.example"],"network":1}"#,
            false,
        ),
        (
            "content/read-name-not-string",
            r#"{"urls":["https://hub.example"],"network":"signet","name":5}"#,
            false,
        ),
        (
            "content/read-not-object",
            r#"["https://hub.example"]"#,
            false,
        ),
    ] {
        let read = serde_json::from_str::<Announcement>(text);
        assert_eq!(read.is_ok(), ok, "{name}");
        let output = match read {
            Ok(a) => {
                let mut out = json!({"valid": true, "urls": a.urls, "network": a.network});
                if let Some(n) = a.name {
                    out["name"] = json!(n);
                }
                out
            }
            Err(_) => json!({"valid": false}),
        };
        f.vector(name, "Content", json!({"content": text}), output);
    }

    let onion_url = "http://gnostr2jnapk72mnagq3cuykfon73temzp77hcbncn4silgt77boruid.onion:8338";
    let long = format!("https://{}.example", "a".repeat(250));
    let just = format!(
        "https://{}.example",
        "a".repeat(256 - "https://.example".len())
    );
    for (name, urls, network, ok) in [
        ("publish/https", vec![HUB.to_string()], "signet", true),
        ("publish/four", vec![HUB.to_string(); 4], "signet", true),
        ("publish/five", vec![HUB.to_string(); 5], "signet", false),
        ("publish/none", vec![], "signet", false),
        (
            "publish/onion-clear",
            vec![onion_url.to_string()],
            "bitcoin",
            true,
        ),
        (
            "publish/clear",
            vec!["http://hub.example".to_string()],
            "signet",
            false,
        ),
        (
            "publish/clear-regtest",
            vec!["http://hub.example".to_string()],
            "regtest",
            true,
        ),
        (
            "publish/local-regtest",
            vec!["http://127.0.0.1:8338".to_string()],
            "regtest",
            true,
        ),
        (
            "publish/ftp",
            vec!["ftp://hub.example".to_string()],
            "regtest",
            false,
        ),
        (
            "publish/upper-scheme",
            vec!["HTTPS://hub.example".to_string()],
            "signet",
            false,
        ),
        (
            "publish/white-space",
            vec!["https://hub.example/a b".to_string()],
            "signet",
            false,
        ),
        ("publish/url-256", vec![just.clone()], "signet", true),
        ("publish/url-257", vec![format!("{just}a")], "signet", false),
        ("publish/url-long", vec![long], "signet", false),
        (
            "publish/userinfo-onion-name",
            vec!["http://a.onion:pass@hub.example/".to_string()],
            "signet",
            false,
        ),
        (
            "publish/not-a-url",
            vec!["https://".to_string()],
            "signet",
            false,
        ),
    ] {
        let ann = Announcement {
            urls: urls.clone(),
            network: network.into(),
            name: None,
        };
        assert_eq!(ann.check().is_ok(), ok, "{name}");
        let output = if ok {
            json!({"valid": true})
        } else {
            json!({"valid": false})
        };
        f.vector(
            name,
            "Publishing",
            json!({"urls": urls, "network": network}),
            output,
        );
    }
    for (name, url, ok) in [
        ("publish/unknown-https", HUB, true),
        ("publish/unknown-clear-public", "http://hub.example", false),
        ("publish/unknown-clear-local", "http://127.0.0.1:8338", true),
        ("publish/unknown-clear-name", "http://hub:8338", true),
    ] {
        assert_eq!(check_announced(&[url.to_string()]).is_ok(), ok, "{name}");
        f.vector(
            name,
            "Publishing",
            json!({"urls": [url], "network": null}),
            json!({"valid": ok}),
        );
    }

    let key = h(keys(7).public_key().to_bytes());
    for role in [Role::Hub, Role::Swaps, Role::Bridge] {
        let filter = filter(role);
        assert_eq!(filter.limit, Some(MAX_EVENTS));
        f.vector(
            &format!("filter/{}", role_name(role)),
            "Filters",
            json!({"role": role_name(role)}),
            json!({"filter": serde_json::to_value(&filter).unwrap()}),
        );
    }
    let other = h(keys(8).public_key().to_bytes());
    for (name, known) in [
        ("filter/named-two", vec![key.clone(), other.clone()]),
        (
            "filter/named-skips-bad",
            vec!["not hex".to_string(), key.clone(), "abcd".to_string()],
        ),
        ("filter/named-none", vec!["not hex".to_string()]),
        ("filter/named-empty", vec![]),
    ] {
        let named = named_filter(Role::Swaps, &known);
        let output = match &named {
            Some(filter) => json!({"filter": serde_json::to_value(filter).unwrap()}),
            None => json!({"filter": null}),
        };
        f.vector(
            name,
            "Filters",
            json!({"role": "swaps", "known": known}),
            output,
        );
    }
    f.vector(
        "filter/constants",
        "Limits",
        json!({}),
        json!({
            "max_events": MAX_EVENTS,
            "max_known": MAX_KNOWN,
            "max_name": MAX_NAME,
            "max_ahead_secs": MAX_AHEAD.as_secs(),
        }),
    );

    let base_content = content_of(&[HUB], "signet");
    let valid = custom(&f, "checks/valid", 38338, TAGS, &base_content, AT);
    accepts(
        &mut f,
        "checks/valid",
        "Checks",
        &valid,
        Role::Hub,
        "signet",
    );
    refuses(
        &mut f,
        "checks/other-role",
        "Checks",
        &valid,
        Role::Swaps,
        "signet",
    );
    refuses(
        &mut f,
        "checks/other-network",
        "Checks",
        &valid,
        Role::Hub,
        "bitcoin",
    );
    let wrong_kind = custom(&f, "checks/kind", 38339, TAGS, &base_content, AT);
    refuses(
        &mut f,
        "checks/kind",
        "Checks",
        &wrong_kind,
        Role::Hub,
        "signet",
    );

    let swaps_tags: &[&[&str]] = &[
        &["t", "licash-hub"],
        &["d", "swaps"],
        &["d", "hub"],
        &["expiration", "1800007200"],
    ];
    let first_d = custom(
        &f,
        "checks/first-d-tag",
        38338,
        swaps_tags,
        &base_content,
        AT,
    );
    refuses(
        &mut f,
        "checks/first-d-tag",
        "Checks",
        &first_d,
        Role::Hub,
        "signet",
    );
    let no_t: &[&[&str]] = &[&["d", "hub"], &["expiration", "1800007200"]];
    let no_topic = custom(&f, "checks/no-topic-tag", 38338, no_t, &base_content, AT);
    accepts(
        &mut f,
        "checks/no-topic-tag",
        "Checks",
        &no_topic,
        Role::Hub,
        "signet",
    );

    let at_end = AT + LIFETIME.as_secs();
    for (name, now, ok) in [
        ("checks/expiration-last-second", at_end, true),
        ("checks/expired", at_end + 1, false),
    ] {
        assert_eq!(
            read(&valid, Role::Hub, "signet", Timestamp::from_secs(now)).is_some(),
            ok
        );
        reading_at(&mut f, name, "Checks", &valid, Role::Hub, "signet", now);
    }
    let none: &[&[&str]] = &[&["d", "hub"], &["t", "licash-hub"]];
    let forever = custom(&f, "checks/no-expiration", 38338, none, &base_content, AT);
    assert!(read(
        &forever,
        Role::Hub,
        "signet",
        Timestamp::from_secs(AT + 10_000_000)
    )
    .is_some());
    reading_at(
        &mut f,
        "checks/no-expiration",
        "Checks",
        &forever,
        Role::Hub,
        "signet",
        AT + 10_000_000,
    );
    for (name, value) in [
        ("checks/expiration-text", "soon"),
        ("checks/expiration-negative", "-5"),
    ] {
        let tags: &[&[&str]] = &[
            &["d", "hub"],
            &["t", "licash-hub"],
            &["expiration", value],
            &["expiration", "1"],
        ];
        let event = custom(&f, name, 38338, tags, &base_content, AT);
        assert!(read(
            &event,
            Role::Hub,
            "signet",
            Timestamp::from_secs(AT + 10_000_000)
        )
        .is_some());
        reading_at(
            &mut f,
            name,
            "Checks",
            &event,
            Role::Hub,
            "signet",
            AT + 10_000_000,
        );
    }
    let late: &[&[&str]] = &[
        &["d", "hub"],
        &["t", "licash-hub"],
        &["expiration", "1800007200"],
        &["expiration", "1"],
    ];
    let second = custom(
        &f,
        "checks/second-expiration-ignored",
        38338,
        late,
        &base_content,
        AT,
    );
    accepts(
        &mut f,
        "checks/second-expiration-ignored",
        "Checks",
        &second,
        Role::Hub,
        "signet",
    );

    for (name, ahead, ok) in [
        ("checks/ahead-900", MAX_AHEAD.as_secs(), true),
        ("checks/ahead-901", MAX_AHEAD.as_secs() + 1, false),
    ] {
        let at = NOW + ahead;
        let expiry = (at + 7200).to_string();
        let tags: &[&[&str]] = &[
            &["d", "hub"],
            &["t", "licash-hub"],
            &["expiration", &expiry],
        ];
        let event = custom(&f, name, 38338, tags, &base_content, at);
        let (m, s) = (
            accepts as fn(_, _, _, _, _, _),
            refuses as fn(_, _, _, _, _, _),
        );
        (if ok { m } else { s })(&mut f, name, "Checks", &event, Role::Hub, "signet");
    }

    let big_name = "x".repeat(8200);
    let big = serde_json::to_string(&announcement(&[HUB], "signet", Some(&big_name))).unwrap();
    let oversize = custom(&f, "checks/content-8192", 38338, TAGS, &big, AT);
    assert!(big.len() > 8192);
    refuses(
        &mut f,
        "checks/content-8192",
        "Checks",
        &oversize,
        Role::Hub,
        "signet",
    );

    let mut bad_id = serde_json::to_value(&valid).unwrap();
    bad_id["id"] = json!(flip(valid.id.to_hex().as_str()));
    let bad_id: Event = serde_json::from_value(bad_id).unwrap();
    refuses(
        &mut f,
        "checks/bad-id",
        "Checks",
        &bad_id,
        Role::Hub,
        "signet",
    );
    let mut bad_sig = serde_json::to_value(&valid).unwrap();
    bad_sig["sig"] = json!(flip(&valid.sig.to_string()));
    let bad_sig: Event = serde_json::from_value(bad_sig).unwrap();
    refuses(
        &mut f,
        "checks/bad-sig",
        "Checks",
        &bad_sig,
        Role::Hub,
        "signet",
    );

    for (name, text) in [
        ("checks/content-not-json", "not json".to_string()),
        (
            "checks/content-urls-not-array",
            r#"{"urls":"https://hub.example","network":"signet"}"#.to_string(),
        ),
        (
            "checks/content-no-network",
            r#"{"urls":["https://hub.example"]}"#.to_string(),
        ),
    ] {
        let event = custom(&f, name, 38338, TAGS, &text, AT);
        refuses(&mut f, name, "Checks", &event, Role::Hub, "signet");
    }
    let unknown = custom(
        &f,
        "checks/content-unknown-fields",
        38338,
        TAGS,
        r#"{"urls":["https://hub.example"],"network":"signet","name":null,"x":1}"#,
        AT,
    );
    accepts(
        &mut f,
        "checks/content-unknown-fields",
        "Checks",
        &unknown,
        Role::Hub,
        "signet",
    );
    let cut =
        serde_json::to_string(&announcement(&[HUB], "signet", Some(&"é".repeat(70)))).unwrap();
    let cut = custom(&f, "checks/name-cut", 38338, TAGS, &cut, AT);
    accepts(
        &mut f,
        "checks/name-cut",
        "Checks",
        &cut,
        Role::Hub,
        "signet",
    );

    let mixed = [
        "http://127.0.0.1:8338",
        "https://hub.example",
        "http://hub.example",
        onion_url,
        "https://[::1]/",
        "https://b.example",
        "https://c.example",
        "https://d.example",
    ];
    let mixed_content = content_of(&mixed, "signet");
    let mixed_event = custom(&f, "urls/mixed", 38338, TAGS, &mixed_content, AT);
    accepts(
        &mut f,
        "urls/mixed",
        "URLs",
        &mixed_event,
        Role::Hub,
        "signet",
    );
    let regtest = content_of(&mixed[..4], "regtest");
    let regtest_event = custom(&f, "urls/regtest-unfiltered", 38338, TAGS, &regtest, AT);
    accepts(
        &mut f,
        "urls/regtest-unfiltered",
        "URLs",
        &regtest_event,
        Role::Hub,
        "regtest",
    );
    let local = content_of(
        &["http://127.0.0.1:8338", "http://0x7f.1/", "https://[::1]/"],
        "signet",
    );
    let local_event = custom(&f, "urls/none-left", 38338, TAGS, &local, AT);
    refuses(
        &mut f,
        "urls/none-left",
        "URLs",
        &local_event,
        Role::Hub,
        "signet",
    );

    for (name, host, public) in [
        ("hosts/name", "hub.example", true),
        ("hosts/onion", "abc.onion", true),
        ("hosts/localhost", "localhost", false),
        ("hosts/under-localhost", "a.localhost", false),
        ("hosts/local", "hub.local", false),
        ("hosts/internal", "hub.internal", false),
        ("hosts/lan", "hub.lan", false),
        ("hosts/home-arpa", "hub.home.arpa", false),
        ("hosts/one-label", "hub", false),
        ("hosts/empty", "", false),
        ("hosts/v4-this-network", "0.1.2.3", false),
        ("hosts/v4-10", "10.0.0.1", false),
        ("hosts/v4-100-64", "100.64.0.1", false),
        ("hosts/v4-100-128", "100.128.0.1", true),
        ("hosts/v4-loopback", "127.0.0.1", false),
        ("hosts/v4-link-local", "169.254.169.254", false),
        ("hosts/v4-172-16", "172.16.0.1", false),
        ("hosts/v4-172-32", "172.32.0.1", true),
        ("hosts/v4-192-0-0", "192.0.0.1", false),
        ("hosts/v4-192-0-2", "192.0.2.1", false),
        ("hosts/v4-192-168", "192.168.1.1", false),
        ("hosts/v4-198-18", "198.19.255.1", false),
        ("hosts/v4-198-51-100", "198.51.100.7", false),
        ("hosts/v4-203-0-113", "203.0.113.9", false),
        ("hosts/v4-multicast", "224.0.0.1", false),
        ("hosts/v4-reserved", "240.0.0.1", false),
        ("hosts/v4-broadcast", "255.255.255.255", false),
        ("hosts/v4-public", "8.8.8.8", true),
        ("hosts/v6-unspecified", "[::]", false),
        ("hosts/v6-loopback", "[::1]", false),
        ("hosts/v6-multicast", "[ff02::1]", false),
        ("hosts/v6-unique-local", "[fd00::1]", false),
        ("hosts/v6-link-local", "[fe80::1]", false),
        ("hosts/v6-site-local", "[fec0::1]", false),
        ("hosts/v6-documentation", "[2001:db8::1]", false),
        ("hosts/v6-nat64-local", "[64:ff9b:1::1]", false),
        ("hosts/v6-mapped-private", "[::ffff:10.0.0.1]", false),
        ("hosts/v6-mapped-public", "[::ffff:8.8.8.8]", true),
        ("hosts/v6-nat64-private", "[64:ff9b::7f00:1]", false),
        ("hosts/v6-public", "[2606:4700::1111]", true),
    ] {
        assert_eq!(public_host(host), public, "{name}");
        f.vector(
            name,
            "URLs",
            json!({"host": host}),
            json!({"public": public}),
        );
    }

    let found = |key: &str, at: u64, url: &str| Found {
        key: key.into(),
        announcement: announcement(&[url], "signet", None),
        at,
    };
    let list = |found: &[Found]| -> Value {
        found
            .iter()
            .map(|f| json!({"key": f.key, "at": f.at, "urls": f.announcement.urls}))
            .collect()
    };
    for (name, input) in [
        (
            "newest/order",
            vec![
                found("b", 5, HUB),
                found("a", 5, HUB),
                found("a", 3, HUB),
                found("c", 9, HUB),
            ],
        ),
        (
            "newest/equal-keeps-first",
            vec![
                found("a", 5, "https://first.example"),
                found("a", 5, "https://second.example"),
            ],
        ),
        (
            "newest/later-replaces",
            vec![
                found("a", 3, "https://old.example"),
                found("a", 4, "https://new.example"),
            ],
        ),
    ] {
        let kept = newest(input.clone());
        f.vector(
            name,
            "Several events of one key",
            json!({"found": list(&input)}),
            json!({"found": list(&kept)}),
        );
    }

    let announcing = h(keys(5).public_key().to_bytes());
    let found = Found {
        key: announcing.clone(),
        announcement: announcement(&[HUB], "signet", None),
        at: AT,
    };
    for (name, nostr, bound) in [
        ("binding/same", Some(announcing.clone()), true),
        ("binding/upper-case", Some(announcing.to_uppercase()), true),
        (
            "binding/other-key",
            Some(h(keys(6).public_key().to_bytes())),
            false,
        ),
        ("binding/none", None, false),
        ("binding/empty", Some(String::new()), false),
    ] {
        assert_eq!(found.named_by(nostr.as_deref()), bound, "{name}");
        f.vector(
            name,
            "Binding",
            json!({"key": announcing, "nostr": nostr}),
            json!({"bound": bound}),
        );
    }

    for n in [1u8, 2] {
        let secret = [n; 32];
        f.vector(
            &format!("key/public-{n}"),
            "Keys",
            json!({"secret": h(secret)}),
            json!({"valid": true, "public_key": public_key(&secret).unwrap()}),
        );
    }
    assert!(public_key(&[0; 32]).is_err());
    f.vector(
        "key/zero",
        "Keys",
        json!({"secret": h([0u8; 32])}),
        json!({"valid": false}),
    );
    assert!(public_key(&[0xff; 32]).is_err());
    f.vector(
        "key/above-order",
        "Keys",
        json!({"secret": h([0xffu8; 32])}),
        json!({"valid": false}),
    );

    for (name, network, over_tor) in [
        ("relays/signet-clear", "signet", false),
        ("relays/signet-tor", "signet", true),
        ("relays/regtest", "regtest", true),
    ] {
        f.vector(
            name,
            "Relays",
            json!({"network": network, "over_tor": over_tor}),
            json!({"relays": default_relays(network, over_tor)}),
        );
    }
    for (name, url) in [
        (
            "relays/onion-ws",
            "ws://gnostr2jnapk72mnagq3cuykfon73temzp77hcbncn4silgt77boruid.onion",
        ),
        ("relays/onion-upper", "ws://ABC.ONION:80/x"),
        ("relays/clear", "wss://relay.primal.net"),
        ("relays/onion-in-path", "wss://onion.example/x.onion"),
    ] {
        f.vector(
            name,
            "Relays",
            json!({"url": url}),
            json!({"onion": onion(url)}),
        );
    }

    f.check();
}
