//! Payment codes: written and read back, as text and for QR codes, with
//! the `licash:` and BIP321 URIs and bare addresses payers scan, and the
//! wallet's.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use bitcoin::{
    bech32::{
        primitives::iter::{ByteIterExt, Fe32IterExt},
        Bech32m, Fe32, Hrp,
    },
    secp256k1::{Secp256k1, SecretKey},
    NetworkKind,
};
use licash::{address::OwnerKeys, spend::ChainProfile};
use licash_api::SpendFee;
use licash_onchain::silent::Keys;
use licash_wallet::{
    payment_memo, payment_reference, Error, HubId, LicashCode, PaymentCode, PaymentNote, Wallet,
    CODE_HUBS, MAX_HUBS, MAX_REFERENCE,
};
use net::{Link, Net, HUB};

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

fn licash(network: ChainProfile, hubs: usize) -> LicashCode {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    LicashCode {
        network,
        address: owner.address(),
        mailbox: Some([7; 32]),
        hubs: (0..hubs as u8).map(|n| HubId([n; 16])).collect(),
        locations: Vec::new(),
    }
}

fn silent(network: NetworkKind) -> licash_onchain::silent::SpAddress {
    Keys::from_seed(&[2; 32], network).unwrap().address()
}

/// A `licash` value of `version` writing `bytes`, under `hrp`.
fn encoded(hrp: &str, version: Fe32, bytes: &[u8]) -> String {
    let hrp = Hrp::parse(hrp).unwrap();
    let chars = bytes
        .iter()
        .copied()
        .bytes_to_fes()
        .with_checksum::<Bech32m>(&hrp);
    chars.with_witness_version(version).chars().collect()
}

/// The bytes of `code` as version 0 writes them, records after.
fn bytes(network: u8, records: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = vec![network];
    bytes.extend(licash(REGTEST, 0).address.to_bytes());
    for (kind, value) in records {
        bytes.extend([*kind, value.len() as u8]);
        bytes.extend(value);
    }
    bytes
}

fn refused(text: &str, says: &str) {
    match text.parse::<PaymentCode>() {
        Err(Error::Invalid(why)) => assert!(why.contains(says), "{why:?} lacks {says:?}"),
        other => panic!("{text}: {other:?}"),
    }
}

#[test]
fn codes_read_back_as_written_in_text_and_for_qr_codes() {
    for network in ChainProfile::ALL {
        let kind = match network {
            ChainProfile::Core30Mainnet => NetworkKind::Main,
            _ => NetworkKind::Test,
        };
        let code = PaymentCode {
            address: None,
            amount: Some(Msat::sats(500)),
            silent: None,
            licash: Some(licash(network, 2)),
            reference: None,
            memo: None,
        };
        let text = code.to_string();
        let prefix = match kind {
            NetworkKind::Main => "licash:licash1q",
            NetworkKind::Test => "licash:tlicash1q",
        };
        assert!(text.starts_with(prefix), "{text}");
        // Its amount in satoshis.
        assert!(text.ends_with("?amount=500"), "{text}");
        assert_eq!(text.parse::<PaymentCode>().unwrap(), code);
        let qr = code.qr();
        assert_eq!(qr, text.to_uppercase());
        assert_eq!(qr.parse::<PaymentCode>().unwrap(), code);
        code.check(network).unwrap();
        // Small enough for a QR code of version 13 at level M.
        assert!(qr.len() < 440, "{} characters", qr.len());
        // On Bitcoin: its silent payment address, no Licash code.
        let onchain = PaymentCode {
            silent: Some(silent(kind)),
            licash: None,
            ..code.clone()
        };
        let text = onchain.to_string();
        let prefix = match kind {
            NetworkKind::Main => "bitcoin:?amount=0.000005&sp=sp1q",
            NetworkKind::Test => "bitcoin:?amount=0.000005&sp=tsp1q",
        };
        assert!(text.starts_with(prefix), "{text}");
        assert!(!text.contains("licash"), "{text}");
        assert_eq!(text.parse::<PaymentCode>().unwrap(), onchain);
        assert_eq!(onchain.qr().parse::<PaymentCode>().unwrap(), onchain);
        // Bare, the parts read alone.
        let bare = code.licash.as_ref().unwrap().to_string();
        assert_eq!(bare.parse::<LicashCode>().unwrap(), licash(network, 2));
        let bare: PaymentCode = bare.to_uppercase().parse().unwrap();
        assert_eq!((bare.licash, bare.silent), (Some(licash(network, 2)), None));
        let sp: PaymentCode = silent(kind).to_string().parse().unwrap();
        assert_eq!((sp.silent, sp.licash), (Some(silent(kind)), None));
    }
    // Without a mailbox or hubs: just the wallet.
    let plain = LicashCode {
        mailbox: None,
        ..licash(REGTEST, 0)
    };
    assert_eq!(plain.to_string().parse::<LicashCode>().unwrap(), plain);
    // At most MAX_HUBS hubs are written.
    let many = licash(REGTEST, MAX_HUBS + 3);
    let read: LicashCode = many.to_string().parse().unwrap();
    assert_eq!(read.hubs, many.hubs[..MAX_HUBS]);
}

#[test]
fn bip21_uris_and_bare_addresses_are_read() {
    let deposit =
        "bitcoin:bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080?amount=0.00021&label=Licash";
    let code: PaymentCode = deposit.parse().unwrap();
    assert_eq!(code.amount, Some(Msat::sats(21_000)));
    let address = code.address.clone().unwrap();
    assert!(address.is_valid_for_network(bitcoin::Network::Regtest));
    assert_eq!((code.silent, code.licash.clone()), (None, None));
    assert_eq!(code.qr(), deposit.split('&').next().unwrap().to_uppercase());
    code.check(REGTEST).unwrap();
    let bare: PaymentCode = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080"
        .parse()
        .unwrap();
    assert!(bare.address.is_some() && bare.amount.is_none());
    // Base58 stays as it is: upper case would be another address.
    let legacy: PaymentCode = "bitcoin:1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2"
        .parse()
        .unwrap();
    assert!(legacy
        .qr()
        .starts_with("bitcoin:1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2"));
    refused("bitcoin:?sp=tsp1qnope", "");
    refused("bitcoin:?amount=1", "nothing to pay");
    refused("bitcoin:?req-pop=x&sp=tsp1q", "requires req-pop");
    let sp = silent(NetworkKind::Test);
    refused(&format!("bitcoin:?sp={sp}&SP={sp}"), "sp twice");
    refused("hello", "");
    // A Licash code is no Bitcoin URI's: one there is not read.
    let licash = licash(REGTEST, 1);
    let code: PaymentCode = format!("bitcoin:?sp={sp}&licash={licash}").parse().unwrap();
    assert_eq!((code.licash, code.silent), (None, Some(sp)));
    refused(&format!("bitcoin:?licash={licash}"), "nothing to pay");
    // Its own URI's amount in satoshis, any parameter not required skipped.
    let code: PaymentCode = format!("LICASH:{licash}?Amount=21&label=x")
        .parse()
        .unwrap();
    assert_eq!(
        (code.licash, code.amount),
        (Some(licash.clone()), Some(Msat::sats(21)))
    );
    // To the millisatoshi: three decimals, and no more.
    let tenth: PaymentCode = format!("licash:{licash}?amount=0.1").parse().unwrap();
    assert_eq!(tenth.amount, Some(Msat::from_msat(100)));
    assert_eq!(tenth.to_string(), format!("licash:{licash}?amount=0.1"));
    let least: PaymentCode = format!("licash:{licash}?amount=0.001").parse().unwrap();
    assert_eq!(least.amount, Some(Msat::from_msat(1)));
    refused(&format!("licash:{licash}?amount=0.0001"), "");
    refused(&format!("licash:{licash}?amount=-1"), "");
    // Up to all the bitcoin there is, and no more.
    let all: PaymentCode = format!("licash:{licash}?amount=2100000000000000")
        .parse()
        .unwrap();
    assert_eq!(all.amount, Some(Msat::sats(2_100_000_000_000_000)));
    refused(
        &format!("licash:{licash}?amount=2100000000000001"),
        "all the bitcoin",
    );
    refused(
        &format!("licash:{licash}?amount=18446744073709551615"),
        "all the bitcoin",
    );
    refused(
        &format!("bitcoin:?amount=21000001&sp={sp}"),
        "all the bitcoin",
    );
    refused(
        &format!("licash:{licash}?amount=1&amount=2"),
        "amount twice",
    );
    refused(&format!("licash:{licash}?req-x=1"), "requires req-x");
    refused("licash:", "");
}

#[test]
fn later_versions_and_records_are_skipped_and_malformed_codes_refused() {
    let mailbox = (1, vec![7; 32]);
    let hub = |n: u8| (2, vec![n; 16]);
    // A record of a type this does not know, skipped.
    let text = encoded(
        "tlicash",
        Fe32::Q,
        &bytes(1, &[mailbox.clone(), hub(0), (9, vec![1, 2])]),
    );
    let read: LicashCode = text.parse().unwrap();
    assert_eq!(
        (read.mailbox, read.hubs),
        (Some([7; 32]), vec![HubId([0; 16])])
    );
    // A later version: refused.
    let later = encoded("tlicash", Fe32::P, &bytes(1, &[]));
    assert!(later.parse::<LicashCode>().is_err());
    refused(&format!("licash:{later}"), "a later version");
    // Malformed.
    let bad = |hrp: &str, bytes: Vec<u8>, says: &str| {
        refused(&format!("licash:{}", encoded(hrp, Fe32::Q, &bytes)), says)
    };
    bad(
        "tlicash",
        bytes(1, &[hub(0), mailbox.clone()]),
        "out of order",
    );
    bad(
        "tlicash",
        bytes(1, &[mailbox.clone(), mailbox.clone()]),
        "mailbox",
    );
    bad("tlicash", bytes(1, &[(1, vec![7; 31])]), "mailbox");
    bad("tlicash", bytes(1, &[(2, vec![0; 15])]), "hubs");
    let many: Vec<_> = (0..=MAX_HUBS as u8).map(hub).collect();
    bad("tlicash", bytes(1, &many), "hubs");
    let mut cut = bytes(1, std::slice::from_ref(&mailbox));
    cut.truncate(cut.len() - 1);
    bad("tlicash", cut, "cut short");
    bad("tlicash", bytes(1, &[])[..60].to_vec(), "too short");
    bad("licash", bytes(1, &[]), "under licash");
    bad("tlicash", bytes(0, &[]), "under tlicash");
    bad("tlicash", bytes(2, &[]), "network 2");
    bad("other", bytes(1, &[]), "prefix other");
    let mut text = encoded("tlicash", Fe32::Q, &bytes(1, &[]));
    text.pop();
    text.push('q');
    refused(&text, "");
}

#[test]
fn a_code_says_where_to_reach_its_hubs_while_it_fits() {
    let at = |code: &LicashCode, n: u8, url: &str| (code.hubs[n as usize], url.to_owned());
    let mut code = licash(REGTEST, 3);
    let onion = format!("http://{}.onion", "a".repeat(56));
    code.locations = vec![
        at(&code, 2, "http://hub.test:3000/licash"),
        at(&code, 0, "https://hub.example"),
        // Another hub's, or this one's again: not written.
        (HubId([9; 16]), "https://other.example".into()),
        at(&code, 0, "https://again.example"),
    ];
    let read: LicashCode = code.to_string().parse().unwrap();
    let written = vec![
        at(&code, 0, "https://hub.example"),
        at(&code, 2, "http://hub.test:3000/licash"),
    ];
    assert_eq!(read.locations, written);
    assert_eq!(read.hubs, code.hubs);

    // Off regtest, plain HTTP only to an onion service.
    let signet = ChainProfile::Core30Signet;
    let mut code = LicashCode {
        mailbox: None,
        ..licash(signet, 3)
    };
    code.locations = vec![
        at(&code, 0, "http://hub.example"),
        at(&code, 1, &onion),
        at(&code, 2, "https://hub.example"),
    ];
    let read: LicashCode = code.to_string().parse().unwrap();
    assert_eq!(read.locations, code.locations[1..]);
    // Too long, not ASCII, nor HTTP: not written.
    code.locations = vec![
        at(&code, 0, &format!("https://{}", "h".repeat(65))),
        at(&code, 1, "https://hüb.example"),
        at(&code, 2, "ftp://hub.example"),
    ];
    let read: LicashCode = code.to_string().parse().unwrap();
    assert_eq!(read.locations, []);

    // Within 260 bytes: the first hubs' while they fit, none past 278.
    let mut code = licash(REGTEST, 2);
    let long = |n: u8| format!("https://{}", char::from(b'a' + n).to_string().repeat(64));
    code.locations = vec![at(&code, 0, &long(0)), at(&code, 1, &long(1))];
    let read: LicashCode = code.to_string().parse().unwrap();
    assert_eq!(read.locations, code.locations[..1]);
    let mut code = licash(REGTEST, MAX_HUBS);
    code.locations = vec![at(&code, 0, "https://h.example")];
    let read: LicashCode = code.to_string().parse().unwrap();
    assert_eq!((read.locations.len(), read.hubs.len()), (0, MAX_HUBS));
}

/// Off regtest, a location is of a public host, its host and path only:
/// one naming this machine or a private network, or carrying credentials,
/// a query or a fragment (which a payer would read past, as
/// `http://127.0.0.1#x.onion`), is neither written nor read.
#[test]
fn locations_lead_payers_to_public_hosts_only() {
    let hub = |n: u8| (2, vec![n; 16]);
    let location = |index: u8, scheme: u8, rest: &[u8]| (3, [&[index, scheme], rest].concat());
    let bad: [(u8, &[u8]); 9] = [
        (1, b"127.0.0.1#x.onion"),
        (1, b"127.0.0.1/#.onion"),
        (1, b"10.0.0.1?.onion"),
        (0, b"127.0.0.1"),
        (0, b"[::1]:3000"),
        (0, b"192.168.1.1/licash"),
        (0, b"169.254.169.254"),
        (0, b"nas.local"),
        (0, b"user@hub.example"),
    ];
    for (scheme, rest) in bad {
        let records = [hub(0), hub(1), location(0, scheme, rest)];
        let text = encoded("tlicash", Fe32::Q, &bytes(3, &records));
        let read: LicashCode = text.parse().unwrap();
        assert_eq!(read.locations, [], "{}", String::from_utf8_lossy(rest));
        let scheme = ["https://", "http://"][scheme as usize];
        let url = format!("{scheme}{}", String::from_utf8_lossy(rest));
        let mut code = licash(ChainProfile::Core30Signet, 2);
        code.locations = vec![(code.hubs[0], url.clone())];
        let read: LicashCode = code.to_string().parse().unwrap();
        assert_eq!(read.locations, [], "{url}");
    }
    // Of a public host, with a port and a path: kept.
    let mut code = licash(ChainProfile::Core30Signet, 1);
    code.locations = vec![(code.hubs[0], "https://hub.example:8443/licash".into())];
    let read: LicashCode = code.to_string().parse().unwrap();
    assert_eq!(read.locations, code.locations);
}

#[test]
fn locations_not_understood_are_skipped_and_the_rest_read() {
    let hub = |n: u8| (2, vec![n; 16]);
    let location = |index: u8, scheme: u8, rest: &[u8]| (3, [&[index, scheme], rest].concat());
    let records = [
        hub(0),
        hub(1),
        location(0, 0, b"hub.example"),
        // Out of range, of an unknown scheme, empty, not printable.
        location(2, 0, b"two.example"),
        location(1, 2, b"hub.example"),
        location(1, 0, b""),
        location(1, 0, b"hub example"),
        location(1, 0, &[0xc3, 0xbc]),
        // The first hub's again: skipped.
        location(0, 0, b"again.example"),
        (3, vec![1]),
        location(1, 0, &[b'h'; 65]),
        location(1, 1, b"hub.example"),
    ];
    for (network, plain) in [(1, true), (3, false)] {
        let hrp = "tlicash";
        let text = encoded(hrp, Fe32::Q, &bytes(network, &records));
        let read: LicashCode = text.parse().unwrap();
        let mut wanted = vec![(HubId([0; 16]), "https://hub.example".to_owned())];
        if plain {
            wanted.push((HubId([1; 16]), "http://hub.example".to_owned()));
        }
        assert_eq!(read.locations, wanted, "network {network}");
        assert_eq!(read.hubs, [HubId([0; 16]), HubId([1; 16])]);
    }
    // Before the hubs, as any record out of order: refused.
    let early = bytes(1, &[location(0, 0, b"hub.example"), hub(0)]);
    refused(
        &format!("licash:{}", encoded("tlicash", Fe32::Q, &early)),
        "out of order",
    );
}

fn with_reference_and_memo(reference: Option<&str>, memo: Option<&str>) -> PaymentCode {
    PaymentCode {
        address: None,
        amount: Some(Msat::sats(500)),
        silent: None,
        licash: Some(licash(REGTEST, 2)),
        reference: reference.map(Into::into),
        memo: memo.map(Into::into),
    }
}

#[test]
fn a_reference_and_a_memo_read_back_as_written_in_text_and_for_qr_codes() {
    for memo in [
        "two pizzas",
        "a & b = c + d % e # f",
        "caf\u{e9} au lait",
        "Mixed CASE",
    ] {
        let code = with_reference_and_memo(Some("order-8f3a"), Some(memo));
        let text = code.to_string();
        assert!(text.contains("?amount=500&ref=order-8f3a&memo="), "{text}");
        assert!(!text.contains(' '), "{text}");
        assert_eq!(text.parse::<PaymentCode>().unwrap(), code, "{text}");
        let qr = code.qr();
        assert!(qr.starts_with("LICASH:"), "{qr}");
        assert!(qr.contains("&REF=ORDER-8F3A&MEMO="), "{qr}");
        assert_eq!(qr.parse::<PaymentCode>().unwrap(), code, "{qr}");
    }
    let only = with_reference_and_memo(None, Some("Mixed Case"));
    assert!(only.to_string().contains("?amount=500&memo=Mixed+Case"));
    assert_eq!(only.qr().parse::<PaymentCode>().unwrap(), only);
    let mut bare = with_reference_and_memo(Some("a"), Some("b"));
    bare.amount = None;
    assert!(bare.to_string().contains("?ref=a&memo=b"));
    assert!(bare.qr().contains("?REF=A&MEMO=b"));
    assert_eq!(bare.qr().parse::<PaymentCode>().unwrap(), bare);
    let plain = with_reference_and_memo(None, None);
    assert_eq!(plain.qr(), plain.to_string().to_uppercase());
}

#[test]
fn parameters_are_read_in_any_order_and_case_and_a_reference_in_lower_case() {
    let code = licash(REGTEST, 2);
    let text = format!("licash:{code}?MEMO=Two%20Pizzas&Ref=ORDER-8F3A.x_y&Amount=500");
    let read: PaymentCode = text.parse().unwrap();
    assert_eq!(read.reference.as_deref(), Some("order-8f3a.x_y"));
    assert_eq!(read.memo.as_deref(), Some("Two Pizzas"));
    assert_eq!(read.amount, Some(Msat::sats(500)));
    let text = format!("licash:{code}?foo=bar&ref=a&other");
    let read: PaymentCode = text.parse().unwrap();
    assert_eq!(read.reference.as_deref(), Some("a"));
    assert_eq!(read.memo, None);
}

#[test]
fn a_reference_or_a_memo_that_is_not_one_refuses_the_code() {
    let code = licash(REGTEST, 1);
    let longest = "a".repeat(MAX_REFERENCE);
    format!("licash:{code}?ref={longest}")
        .parse::<PaymentCode>()
        .unwrap();
    let too_long = "a".repeat(MAX_REFERENCE + 1);
    let long_memo = "x".repeat(101);
    let longest_memo = "x".repeat(100);
    format!("licash:{code}?memo={longest_memo}")
        .parse::<PaymentCode>()
        .unwrap();
    for query in [
        "ref=a&ref=b".to_string(),
        "memo=a&memo=b".to_string(),
        "ref=".to_string(),
        "ref".to_string(),
        format!("ref={too_long}"),
        "ref=order%208".to_string(),
        "ref=order+8".to_string(),
        "ref=a%2Fb".to_string(),
        "ref=a/b".to_string(),
        "ref=caf%C3%A9".to_string(),
        format!("memo={long_memo}"),
        "memo=".to_string(),
        "memo=%20%20".to_string(),
        "memo=a%07b".to_string(),
        "memo=a%E2%80%AEb".to_string(),
    ] {
        match format!("licash:{code}?{query}").parse::<PaymentCode>() {
            Err(Error::Invalid(_)) => {}
            other => panic!("{query}: {other:?}"),
        }
    }
    refused(&format!("licash:{code}?ref=a&REF=b"), "twice");
    refused(&format!("licash:{code}?memo=a&Memo=b"), "twice");
    refused(&format!("licash:{code}?req-ref=a"), "requires");
}

#[test]
fn a_reference_and_a_memo_are_read_as_the_rules_say() {
    assert_eq!(payment_reference("Order-8F3a._").unwrap(), "order-8f3a._");
    assert!(payment_reference(" a").is_err());
    assert!(payment_reference("").is_err());
    assert!(payment_reference(&"a".repeat(MAX_REFERENCE + 1)).is_err());
    assert_eq!(payment_memo("  two   pizzas ").unwrap(), "two pizzas");
    assert_eq!(payment_memo("caf\u{e9}").unwrap(), "caf\u{e9}");
    assert!(payment_memo("a\u{202e}b").is_err());
    assert!(payment_memo("a\u{7}b").is_err());
    assert!(payment_memo(" ").is_err());
}

#[test]
fn a_bitcoin_uri_ignores_a_reference_and_a_memo() {
    let address = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080";
    let text = format!("bitcoin:{address}?amount=0.000005&ref=order-8f3a&memo=pizza");
    let read: PaymentCode = text.parse().unwrap();
    assert!(read.address.is_some());
    assert_eq!((read.reference, read.memo), (None, None));
    let bare: PaymentCode = licash(REGTEST, 1).to_string().parse().unwrap();
    assert_eq!((bare.reference, bare.memo), (None, None));
    let written = PaymentCode {
        address: read.address,
        amount: read.amount,
        silent: None,
        licash: None,
        reference: Some("a".into()),
        memo: Some("b".into()),
    }
    .to_string();
    assert!(
        !written.contains("ref") && !written.contains("memo"),
        "{written}"
    );
}

#[test]
fn a_reference_is_the_notes_text_and_the_memo_is_never_in_it() {
    let from = licash(REGTEST, 1);
    let typed = |text: Option<&str>| PaymentNote {
        text: text.map(Into::into),
        from: Some(from.clone()),
    };
    let code = with_reference_and_memo(Some("order-8f3a"), Some("two pizzas"));
    let note = code.note(&typed(None)).unwrap();
    assert_eq!(note, typed(Some("order-8f3a")));
    assert_eq!(code.note(&typed(Some("  "))).unwrap(), note);
    assert_eq!(code.note(&typed(Some("order-8f3a"))).unwrap(), note);
    match code.note(&typed(Some("for the pizza"))) {
        Err(Error::Invalid(why)) => assert!(why.contains("reference"), "{why}"),
        other => panic!("{other:?}"),
    }
    let memo_only = with_reference_and_memo(None, Some("two pizzas"));
    let said = typed(Some("thanks"));
    assert_eq!(memo_only.note(&said).unwrap(), said);
    assert_eq!(
        memo_only.note(&PaymentNote::default()).unwrap(),
        PaymentNote::default()
    );
}

#[test]
fn codes_of_another_network_are_refused_whole() {
    let test = silent(NetworkKind::Test);
    let signet = PaymentCode {
        address: None,
        amount: None,
        silent: Some(test),
        licash: Some(licash(ChainProfile::Core30Signet, 1)),
        reference: None,
        memo: None,
    };
    signet.check(ChainProfile::Core30Signet).unwrap();
    // Mutinynet shares signet's prefixes: only the code tells them apart,
    // and a payment on the other chain is lost.
    for other in [
        ChainProfile::Mutinynet,
        REGTEST,
        ChainProfile::Core30Mainnet,
    ] {
        assert!(signet.check(other).is_err(), "{other}");
    }
    let main = PaymentCode {
        silent: Some(silent(NetworkKind::Main)),
        licash: None,
        ..signet.clone()
    };
    assert!(main.check(REGTEST).is_err());
    main.check(ChainProfile::Core30Mainnet).unwrap();
    let address: PaymentCode = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"
        .parse()
        .unwrap();
    assert!(address.check(REGTEST).is_err());
    address.check(ChainProfile::Core30Mainnet).unwrap();
}

const HUB2: &str = "http://hub2.test";

fn wallet(net: &std::sync::Arc<Net>, dir: &tempfile::TempDir, seed: u8) -> Wallet<Link> {
    let path = dir.path().join(format!("{seed}.sqlite"));
    Wallet::create(&path, &[seed; 32], REGTEST, Link(net.clone())).unwrap()
}

#[test]
fn no_licash_address_without_a_hub() {
    let dir = tempfile::tempdir().unwrap();
    let alice = wallet(&Net::new(), &dir, 1);
    assert!(matches!(alice.payment_code(&[]), Err(Error::Invalid(_))));
    assert!(alice.onchain_code(false).unwrap().licash.is_none());
}

#[tokio::test]
async fn payers_pay_at_a_hub_the_code_names_that_they_trust_and_hold_enough_at() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    net.start(
        HUB2,
        SpendFee {
            base: Msat::sats(1),
        },
    );
    *net.relays.lock().unwrap() = vec!["wss://relay.example".into()];
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob, carol) = (
        wallet(&net, &dir, 1),
        wallet(&net, &dir, 2),
        wallet(&net, &dir, 3),
    );
    alice.add_hub(HUB).await.unwrap();
    let info2 = alice.add_hub(HUB2).await.unwrap();
    bob.add_hub(HUB2).await.unwrap();
    bob.receive(&net.pay(HUB2, &bob.address(), 50)).unwrap();

    // Alice's code: her hubs, preferred first, her mailbox on their relays,
    // nothing on Bitcoin.
    let code = alice.payment_code(&[HUB.into(), HUB2.into()]).unwrap();
    let licash = code.licash.clone().unwrap();
    assert_eq!(licash.address, alice.address());
    let ids: Vec<HubId> = alice
        .hubs()
        .unwrap()
        .iter()
        .map(|(_, i)| HubId::of(&i.address))
        .collect();
    assert_eq!(licash.hubs, ids);
    assert_eq!(licash.hubs[1], HubId::of(&info2.address));
    let mailbox = SecretKey::from_slice(&alice.mailbox_secret()).unwrap();
    let key = mailbox.x_only_public_key(&Secp256k1::new()).0.serialize();
    assert_eq!(licash.mailbox, Some(key));
    assert_eq!((&code.silent, &code.address), (&None, &None));
    assert_eq!(code.to_string().parse::<PaymentCode>().unwrap(), code);
    // On Bitcoin: her silent payment address and a fallback address.
    let onchain = alice.onchain_code(true).unwrap();
    assert_eq!(onchain.silent, Some(alice.silent_keys().address()));
    assert!(onchain.address.is_some() && onchain.licash.is_none());
    assert_eq!(onchain.to_string().parse::<PaymentCode>().unwrap(), onchain);
    assert_eq!(alice.onchain_code(false).unwrap().silent, None);
    // Of her seed alone, the same once reopened.
    drop(alice);
    let path = dir.path().join("1.sqlite");
    let alice = Wallet::open(&path, Link(net.clone())).unwrap();
    assert_eq!(
        alice.payment_code(&[HUB.into(), HUB2.into()]).unwrap(),
        code
    );
    // A hub named twice is named once.
    let twice = [HUB.into(), HUB2.into(), HUB2.into()];
    assert_eq!(alice.payment_code(&twice).unwrap(), code);
    let plain = alice.payment_code(&[HUB2.into()]).unwrap();
    assert_eq!(plain.licash.unwrap().hubs, vec![HubId::of(&info2.address)]);
    // Hubs she does not trust are not hers to name.
    let unknown = alice.payment_code(&["http://other.test".into()]);
    assert!(matches!(unknown, Err(Error::UnknownHub(_))), "{unknown:?}");

    // Bob pays at the hub he trusts and holds enough at, its fee on top;
    // Carol, trusting none, pays on Bitcoin.
    assert_eq!(
        bob.hub_to_pay(&licash, Msat::sats(49)).unwrap().as_deref(),
        Some(HUB2)
    );
    assert_eq!(bob.hub_to_pay(&licash, Msat::sats(50)).unwrap(), None);
    assert_eq!(carol.hub_to_pay(&licash, Msat::sats(1)).unwrap(), None);
    let signet = LicashCode {
        network: ChainProfile::Core30Signet,
        ..licash.clone()
    };
    assert!(matches!(
        bob.hub_to_pay(&signet, Msat::sats(1)),
        Err(Error::Invalid(_))
    ));

    // No relays named: no mailbox.
    net.relays.lock().unwrap().clear();
    carol.add_hub(HUB).await.unwrap();
    let code = carol.payment_code(&[HUB.into()]).unwrap();
    assert_eq!(code.licash.unwrap().mailbox, None);
}

#[tokio::test]
async fn a_wallet_names_its_few_preferred_hubs_in_its_code() {
    let net = Net::new();
    let urls: Vec<String> = (0..CODE_HUBS + 2)
        .map(|n| format!("http://hub{n}.test"))
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let alice = wallet(&net, &dir, 1);
    let mut ids = Vec::new();
    for url in &urls {
        net.start(
            url,
            SpendFee {
                base: Msat::sats(0),
            },
        );
        ids.push(HubId::of(&alice.add_hub(url).await.unwrap().address));
    }
    // The first named, preferred first; the last, the others in reverse.
    let code = alice.payment_code(&urls).unwrap().licash.unwrap();
    assert_eq!(code.hubs, ids[..CODE_HUBS]);
    let reversed: Vec<String> = urls.iter().rev().cloned().collect();
    let code = alice.payment_code(&reversed).unwrap().licash.unwrap();
    let wanted: Vec<HubId> = ids.iter().rev().take(CODE_HUBS).copied().collect();
    assert_eq!(code.hubs, wanted);
    // Written as such, the hubs and their locations within reach.
    let read: LicashCode = code.to_string().parse().unwrap();
    assert_eq!(read, code);
}

#[tokio::test]
async fn a_payer_knows_what_a_hub_charges_and_how_much_more_it_needs_there() {
    let net = Net::new();
    // 1 sat a spend, flat.
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(1),
        },
    );
    net.start(
        HUB2,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let bob = wallet(&net, &dir, 2);
    bob.add_hub(HUB).await.unwrap();
    bob.add_hub(HUB2).await.unwrap();
    bob.receive(&net.pay(HUB, &bob.address(), 50)).unwrap();
    // Paying 40 spends the note of 50, its fee 1; a lock of 40 as much, and
    // the split of the 9 of change first, its fee 1 more.
    assert_eq!(bob.lacks(HUB, Msat::sats(40)).unwrap(), Msat::sats(0));
    assert_eq!(bob.send_fee(HUB, Msat::sats(40)).unwrap(), Msat::sats(1));
    assert_eq!(bob.lock_fee(HUB, Msat::sats(40)).unwrap(), Msat::sats(2));
    // Paying 50 needs its fee more: 1.
    assert_eq!(bob.lacks(HUB, Msat::sats(50)).unwrap(), Msat::sats(1));
    let short = bob.send_fee(HUB, Msat::sats(50));
    assert!(
        matches!(short, Err(Error::Insufficient { .. })),
        "{short:?}"
    );
    assert_eq!(
        bob.lacks(&format!("{HUB}/"), Msat::sats(50)).unwrap(),
        Msat::sats(1)
    );
    // Holding none, and free there.
    assert_eq!(bob.lacks(HUB2, Msat::sats(30)).unwrap(), Msat::sats(30));
    let unknown = bob.lacks("http://other.test", Msat::sats(1));
    assert!(matches!(unknown, Err(Error::UnknownHub(_))), "{unknown:?}");
}

#[tokio::test]
async fn a_wallet_code_says_where_it_reaches_its_hubs() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    net.start(
        HUB2,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let alice = wallet(&net, &dir, 1);
    let info = alice.add_hub(HUB).await.unwrap();
    let info2 = alice.add_hub(HUB2).await.unwrap();
    let hubs = [format!("{HUB2}/"), HUB.into(), HUB2.into()];
    let code = alice.payment_code(&hubs).unwrap().licash.unwrap();
    let read: LicashCode = code.to_string().parse().unwrap();
    let wanted = vec![
        (HubId::of(&info2.address), HUB2.to_owned()),
        (HubId::of(&info.address), HUB.to_owned()),
    ];
    assert_eq!((read.locations, code.locations), (wanted.clone(), wanted));
}

#[test]
fn the_static_lnurl_of_a_code_encodes_its_donation_url() {
    let code = licash(REGTEST, MAX_HUBS);
    let text = code.to_string();
    let lnurl = code.lnurl("https://swaps.example/").unwrap();
    assert!(lnurl.starts_with("LNURL1"), "{lnurl}");
    assert_eq!(lnurl, lnurl.to_uppercase());
    // Past bech32's 90 characters of addresses: a code of real length.
    assert!(lnurl.len() > 90, "{lnurl}");
    let (hrp, data) = bitcoin::bech32::decode(&lnurl).unwrap();
    assert_eq!(hrp.to_lowercase(), "lnurl");
    assert_eq!(
        String::from_utf8(data).unwrap(),
        format!("https://swaps.example/v1/lnurlp/{text}")
    );
    assert_eq!(code.lnurl("https://swaps.example").unwrap(), lnurl);
}

#[test]
fn the_static_lnurl_of_a_code_is_refused_past_1023_characters() {
    let code = licash(REGTEST, MAX_HUBS);
    let base = |n: usize| format!("https://{}", "a".repeat(n));
    let longest = (0..2_000)
        .take_while(|&n| code.lnurl(&base(n)).is_ok())
        .last()
        .unwrap();
    let lnurl = code.lnurl(&base(longest)).unwrap();
    assert!((1_016..=1_023).contains(&lnurl.len()), "{}", lnurl.len());
    let (_, data) = bitcoin::bech32::decode(&lnurl).unwrap();
    assert_eq!(
        String::from_utf8(data).unwrap(),
        licash_api::swaps::donation_url(&base(longest), &code.to_string())
    );
    assert!(matches!(
        code.lnurl(&base(longest + 1)),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(code.lnurl(&base(700)), Err(Error::Invalid(_))));
}

#[test]
fn the_name_of_a_codes_lightning_address_is_its_own_however_written() {
    let code = licash(REGTEST, MAX_HUBS);
    let name = licash_wallet::donation_name(&code);
    // 16 hex digits: a Lightning Address's name, short.
    assert_eq!(name.len(), 16);
    assert!(name
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    // Read back from its text in upper case, as a QR code holds it: the same.
    let upper: LicashCode = code.to_string().to_uppercase().parse().unwrap();
    assert_eq!(licash_wallet::donation_name(&upper), name);
    // Another code: another name.
    let other = licash(REGTEST, 1);
    assert_ne!(licash_wallet::donation_name(&other), name);
}

#[tokio::test]
async fn a_code_given_out_for_donations_stays_while_it_pays_the_wallet() {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    net.start(
        HUB2,
        SpendFee {
            base: Msat::sats(0),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (wallet(&net, &dir, 1), wallet(&net, &dir, 2));
    let trusted = |w: &Wallet<Link>| -> Vec<String> {
        w.hubs().unwrap().into_iter().map(|(url, _)| url).collect()
    };
    // No hub, no donations.
    let none = alice.donation_code(None, &trusted(&alice));
    assert!(matches!(none, Err(Error::Invalid(_))));
    alice.add_hub(HUB).await.unwrap();
    let given = alice.donation_code(None, &trusted(&alice)).unwrap();
    assert_eq!(given.hubs.len(), 1);
    // A hub added: the code shown names it, the one given out stays.
    alice.add_hub(HUB2).await.unwrap();
    let hubs = trusted(&alice);
    let now = alice.donation_code(None, &hubs).unwrap();
    assert_eq!(now.hubs.len(), 2);
    let text = given.to_string();
    assert_eq!(alice.donation_code(Some(&text), &hubs).unwrap(), given);
    // Not one paying her, at hubs she trusts: the code shown instead.
    let mut unknown = given.clone();
    unknown.hubs.push(HubId([9; 16]));
    let mut mailed = given.clone();
    mailed.mailbox = Some([7; 32]);
    let bobs = {
        bob.add_hub(HUB).await.unwrap();
        bob.donation_code(None, &trusted(&bob)).unwrap()
    };
    for other in [unknown, mailed, bobs] {
        let kept = alice
            .donation_code(Some(&other.to_string()), &hubs)
            .unwrap();
        assert_eq!(kept, now, "{other:?}");
    }
    assert_eq!(alice.donation_code(Some("nonsense"), &hubs).unwrap(), now);
}

/// A signed invoice of `msat` on `currency`.
fn bolt11(currency: lightning_invoice::Currency, msat: u64) -> String {
    use bitcoin::hashes::{sha256, Hash};
    let key = SecretKey::from_slice(&[0x42; 32]).unwrap();
    lightning_invoice::InvoiceBuilder::new(currency)
        .description("coffee".into())
        .payment_hash(sha256::Hash::hash(b"preimage"))
        .payment_secret(lightning_invoice::PaymentSecret([7; 32]))
        .duration_since_epoch(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap(),
        )
        .expiry_time(std::time::Duration::from_secs(600))
        .min_final_cltv_expiry_delta(144)
        .amount_milli_satoshis(msat)
        .build_signed(|hash| Secp256k1::new().sign_ecdsa_recoverable(hash, &key))
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn what_a_payer_scanned_is_told_apart_as_the_app_and_the_cli_read_it() {
    use licash_wallet::Target;
    let net = Net::new();
    let free = SpendFee {
        base: Msat::sats(0),
    };
    net.start(HUB, free);
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (wallet(&net, &dir, 1), wallet(&net, &dir, 2));
    alice.add_hub(HUB).await.unwrap();

    // A code naming a hub its payer trusts is paid in notes there; one
    // naming none is visited where it says, or else paid where it can be.
    let code = alice.payment_code(&[HUB.into()]).unwrap();
    let text = format!(" {code} ");
    assert!(matches!(
        alice.target(&text).unwrap(),
        Target::Code { notes: true, .. }
    ));
    assert!(matches!(bob.target(&text).unwrap(), Target::Visit { .. }));
    let bare = PaymentCode {
        address: None,
        amount: Some(Msat::sats(5)),
        silent: None,
        licash: Some(licash(REGTEST, 1)),
        reference: None,
        memo: None,
    };
    match bob.target(&bare.to_string()).unwrap() {
        Target::Code { code, notes: false } => assert_eq!(code.amount, Some(Msat::sats(5))),
        other => panic!("{other:?}"),
    }

    // On Bitcoin: the silent payment address first, in whole sat.
    let silent = alice.silent_keys().address().to_string();
    let mut onchain = alice.onchain_code(true).unwrap();
    onchain.amount = Some(Msat::from_msat(1500));
    match bob.target(&onchain.to_string()).unwrap() {
        Target::Bitcoin { address, amount } => {
            assert_eq!((address, amount), (silent.clone(), Some(2)))
        }
        other => panic!("{other:?}"),
    }
    match bob.target(&silent).unwrap() {
        Target::Bitcoin { address, amount } => assert_eq!((address, amount), (silent, None)),
        other => panic!("{other:?}"),
    }

    // A Lightning invoice, refused if of another network.
    match bob
        .target(&bolt11(lightning_invoice::Currency::Regtest, 21_000))
        .unwrap()
    {
        Target::Invoice(invoice) => {
            assert_eq!(invoice.amount, Msat::sats(21));
            assert_eq!(invoice.description.as_deref(), Some("coffee"));
        }
        other => panic!("{other:?}"),
    }
    let mainnet = bolt11(lightning_invoice::Currency::Bitcoin, 21_000);
    assert!(matches!(bob.target(&mainnet), Err(Error::Invalid(why)) if why.contains("network")));

    // A payment handed over, a Lightning Address, and nothing known.
    let payment = net.pay(HUB, &bob.address(), 3);
    let payment = serde_json::to_string(&payment).unwrap();
    assert!(matches!(bob.target(&payment).unwrap(), Target::Payment));
    match bob.target("Bob@Pay.Example").unwrap() {
        Target::Lnurl { payee } => assert_eq!(payee, "bob@pay.example"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(bob.target("garbage"), Err(Error::Invalid(why)) if why.contains("neither")));

    // A code of another network is refused, not read as something else.
    let main = PaymentCode {
        licash: Some(licash(ChainProfile::Core30Mainnet, 1)),
        ..bare
    };
    assert!(bob.target(&main.to_string()).is_err());
}
