//! The wallet's bridges (connected apps), as the Android core does them
//! (`licash_mobile::bridges`: the records and each call over `licash_wallet`'s
//! own tables): accounts at NWC bridges, topped up from the notes, and the
//! apps connected to them. A bridge is reached over HTTP; the apps it serves
//! reach it over Nostr themselves, so nothing here listens for anything.
//! Bridges are found announced on Nostr as hubs and providers are, and those
//! of plain HTTP across a network are left out as on Android.

use licash_api::bridge::Info;
use licash_mobile::bridges::{self as shared, FoundBridge};
use licash_nostr::announce::Found;
use licash_wallet::{Transport, Wallet};

use crate::views::*;

/// The announced bridges worth asking: URLs of plain HTTP across a network
/// are left out (anyone on the way could answer in a bridge's stead: such a
/// one is added only when told to), the rest trimmed, and a bridge added
/// already is not found again.
pub fn askable<T: Transport>(
    wallet: &Wallet<T>,
    mut found: Vec<Found>,
) -> Result<Vec<Found>, Failure> {
    for service in &mut found {
        let urls = &mut service.announcement.urls;
        urls.retain(|url| !licash_wallet::plain_http(url));
        for url in urls.iter_mut() {
            *url = url.trim_end_matches('/').to_owned();
        }
    }
    found.retain(|service| !service.announcement.urls.is_empty());
    let added: Vec<String> = wallet
        .bridges()?
        .into_iter()
        .map(|bridge| bridge.info.nostr.to_ascii_lowercase())
        .collect();
    found.retain(|service| !added.contains(&service.key.to_ascii_lowercase()));
    Ok(found)
}

/// The bridges that answered as the key that announced them, each with the
/// URL that did: those open to anyone on the wallet's network, those at a
/// hub it trusts first.
pub fn found<T: Transport>(
    wallet: &Wallet<T>,
    answered: Vec<(Found, String, Info)>,
) -> Result<Vec<FoundBridge>, Failure> {
    let network = wallet.network().name();
    let trusted: Vec<String> = wallet.hubs()?.into_iter().map(|(url, _)| url).collect();
    let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    let mut bridges: Vec<(bool, FoundBridge)> = answered
        .into_iter()
        .filter(|(_, _, info)| info.open && info.network == network)
        .map(|(service, url, info)| {
            let at_trusted_hub = trusted.iter().any(|hub| same(hub, &info.hub));
            let bridge = shared::found(service.announcement.name, info, url, at_trusted_hub);
            (at_trusted_hub, bridge)
        })
        .collect();
    // Stable: newest announced first among equals.
    bridges.sort_by_key(|(trusted, _)| !trusted);
    Ok(bridges.into_iter().map(|(_, bridge)| bridge).collect())
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use licash_nostr::announce::Announcement;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    fn wallet(dir: &tempfile::TempDir) -> Wallet<Fake> {
        Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap()
    }

    fn announced(key: &str, urls: &[&str]) -> Found {
        Found {
            key: key.into(),
            announcement: Announcement {
                urls: urls.iter().map(|u| (*u).to_owned()).collect(),
                network: "regtest".into(),
                name: Some(format!("bridge {key}")),
            },
            at: 1,
        }
    }

    #[test]
    fn a_wallet_has_no_bridges_and_plain_http_across_a_network_is_not_asked() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        assert!(shared::list(&wallet).unwrap().is_empty());
        assert!(shared::imported(&wallet).unwrap().is_empty());
        let asked = askable(
            &wallet,
            vec![
                announced("aa", &["http://203.0.113.5:8080/", "https://bridge.test/"]),
                announced("bb", &["http://203.0.113.6:8080"]),
                announced("cc", &["http://127.0.0.1:38350/"]),
            ],
        )
        .unwrap();
        let urls: Vec<_> = asked
            .iter()
            .map(|s| (s.key.as_str(), s.announcement.urls.clone()))
            .collect();
        assert_eq!(
            urls,
            [
                ("aa", vec!["https://bridge.test".to_owned()]),
                ("cc", vec!["http://127.0.0.1:38350".to_owned()]),
            ]
        );
        // None answered: none found.
        assert!(found(&wallet, Vec::new()).unwrap().is_empty());
        // A name as the page reads it: two words and two digits.
        let mut n = 0u32;
        let name = shared::address_name_by(|| {
            n += 7;
            n
        });
        assert_eq!(name.split('-').count(), 3);
    }

    #[test]
    fn what_is_not_imported_is_refused_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        let refused = shared::import(&wallet, "not hex").unwrap_err();
        assert_eq!(refused.to_string(), "not an export of notes");
        assert_eq!(Failure::from(refused).json()["kind"], "invalid");
    }
}
