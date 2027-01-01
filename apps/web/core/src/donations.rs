//! The wallet's static address of donations, as the Android core tells it
//! (`licash_mobile::donations`: choosing the provider, keeping it, and
//! registering a Lightning Address at it), here asking the swap providers
//! the wallet is given rather than finding them on relays, and keeping the
//! provider shown as the value of the key `donations` of the settings
//! file's table (a wallet kept in memory, in the worker): no key, none kept
//! yet; a value that cannot be read is none, as on Android, and costs
//! nothing else.

use std::cell::RefCell;

use licash_mobile::donations::{Donate, DonationProvider, Keeping, Named, Offered, Pinned};
use licash_mobile::DonationAddress;
use licash_wallet::{LicashCode, Msat, Transport, Wallet};
use rand_core::{OsRng, RngCore};

use crate::{metadata, views::*};

/// The key of the settings table holding the provider kept.
pub const KEY: &str = "donations";

/// What the worker remembers of donations while a wallet is open: the
/// address offered last, the Lightning Addresses registered since opened,
/// and, with no settings file, the provider kept.
#[derive(Default)]
pub struct Session {
    offered: Offered,
    named: Named,
    memory: RefCell<Option<String>>,
}

/// Where the provider is kept: the settings file at `file` if there is one,
/// else in the `session`; `now` the time in seconds since 1970.
pub struct Store<'a> {
    pub file: Option<&'a str>,
    pub session: &'a Session,
    pub now: u64,
}

impl Store<'_> {
    /// The provider kept, as the text it is kept as.
    pub fn text(&self) -> Option<String> {
        match self.file {
            Some(path) => metadata::setting(path, KEY).ok().flatten(),
            None => self.session.memory.borrow().clone(),
        }
    }
}

impl Store<'_> {
    /// Keep `text`, a provider as JSON, as the one shown.
    pub fn put(&self, text: &str) -> Result<(), Failure> {
        match self.file {
            Some(path) => metadata::set_setting(path, KEY, Some(text)),
            None => {
                *self.session.memory.borrow_mut() = Some(text.to_owned());
                Ok(())
            }
        }
    }
}

impl Keeping for Store<'_> {
    fn pinned(&self) -> Option<Pinned> {
        serde_json::from_str(&self.text()?).ok()
    }

    fn change(
        &self,
        change: &mut dyn FnMut(&mut Option<Pinned>),
    ) -> Result<(), licash_mobile::LicashError> {
        let mut pin = self.pinned();
        change(&mut pin);
        let text = pin
            .map(|pin| serde_json::to_string(&pin))
            .transpose()
            .map_err(failed)?;
        match self.file {
            Some(path) => metadata::set_setting(path, KEY, text.as_deref()).map_err(failed)?,
            None => *self.session.memory.borrow_mut() = text,
        }
        Ok(())
    }

    fn now(&self) -> u64 {
        self.now
    }

    fn random(&self) -> [u8; 32] {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        key
    }
}

fn donate<'a, T: Transport>(
    wallet: &'a Wallet<T>,
    store: &'a Store<'a>,
) -> Donate<'a, T, Store<'a>> {
    Donate {
        wallet,
        keeping: store,
        offered: &store.session.offered,
        named: &store.session.named,
    }
}

/// The providers that take donations to `code`, as each of `providers`
/// answers now, those holding enough to take one first, then the cheapest on
/// a donation of 10,000 sat, then by public URL: the same one while nothing
/// changes, as an address handed out stays.
async fn found<T: Transport>(
    wallet: &Wallet<T>,
    providers: &[String],
    code: LicashCode,
) -> Vec<DonationProvider> {
    let mut found = Vec::new();
    for url in providers {
        if let Ok(address) = wallet.donation_address(url, &code).await {
            found.push(DonationProvider {
                url: url.clone(),
                // The key it says it announces under, else its URL.
                key: address.info.nostr.clone().unwrap_or_else(|| url.clone()),
                name: None,
                address,
            });
        }
    }
    found.sort_by_key(|p| {
        let (stocked, donations) = (p.address.stocked, &p.address.donations);
        (
            !stocked,
            donations.fee.due(Msat::sats(10_000)),
            donations.url.clone(),
        )
    });
    found
}

/// The wallet's static address of donations: none if no provider takes
/// donations at a hub the wallet trusts, and none is kept.
pub async fn address<T: Transport>(
    wallet: &Wallet<T>,
    store: &Store<'_>,
    providers: &[String],
) -> Result<Option<DonationAddress>, Failure> {
    let hubs: Vec<String> = wallet.hubs()?.into_iter().map(|(url, _)| url).collect();
    let find = |code: LicashCode| found(wallet, providers, code);
    Ok(donate(wallet, store).address(&hubs, find).await?)
}

/// Keep the provider of the donation address `lnurl` offered last, once
/// shown, and its Lightning Address if it serves them.
pub async fn keep<T: Transport>(
    wallet: &Wallet<T>,
    store: &Store<'_>,
    lnurl: &str,
) -> Result<Option<String>, Failure> {
    Ok(donate(wallet, store).keep(lnurl).await?)
}

/// Buy the Lightning Address of the donation address `lnurl`, paying at most
/// `max_fee_msat`, once however often asked.
pub async fn buy<T: Transport>(
    wallet: &Wallet<T>,
    store: &Store<'_>,
    lnurl: &str,
    max_fee_msat: u64,
) -> Result<String, Failure> {
    Ok(donate(wallet, store).buy(lnurl, max_fee_msat).await?)
}

fn failed(reason: impl ToString) -> licash_mobile::LicashError {
    licash_mobile::LicashError::Failed {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use licash_api::{swaps::Donations, Fee};

    use super::*;
    use crate::{
        esplora::tests::{Chain, Fake},
        metadata::Sealed,
    };

    fn pin(key: &str) -> Pinned {
        Pinned {
            url: format!("https://{key}.test"),
            key: key.into(),
            name: None,
            donations: Donations {
                url: format!("https://{key}.test"),
                fee: Fee {
                    base: Msat::sats(2),
                    ppm: 5_000,
                },
                min: Msat::sats(100),
                max: Msat::sats(1_000_000),
                names: None,
                name_fee: Msat::ZERO,
            },
            failing_since: None,
            code: None,
            address: None,
            name_send: None,
        }
    }

    fn settings(dir: &tempfile::TempDir) -> String {
        let path = dir.path().join("web.sqlite").display().to_string();
        let blob = Sealed::seal(
            &licash_wallet::Phrase::generate().into(),
            Network::Regtest,
            "a password",
            1,
        )
        .unwrap();
        metadata::save(&path, &blob, true).unwrap();
        path
    }

    #[test]
    fn the_provider_kept_is_a_setting_none_until_shown_and_unreadable_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings(&dir);
        let session = Session::default();
        let store = Store {
            file: Some(&path),
            session: &session,
            now: 5,
        };
        // An existing wallet has none, and asking writes nothing.
        assert_eq!(store.pinned(), None);
        assert_eq!(metadata::setting(&path, KEY).unwrap(), None);
        store.change(&mut |kept| *kept = Some(pin("a"))).unwrap();
        assert_eq!(store.pinned(), Some(pin("a")));
        // Written as the Android core's app file writes it: as JSON.
        let text = metadata::setting(&path, KEY).unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Pinned>(&text).unwrap(), pin("a"));
        store
            .change(&mut |kept| kept.as_mut().unwrap().name_send = Some("ab".into()))
            .unwrap();
        assert_eq!(store.pinned().unwrap().name_send.as_deref(), Some("ab"));
        store.change(&mut |kept| *kept = None).unwrap();
        assert_eq!(metadata::setting(&path, KEY).unwrap(), None);
        // Unreadable: none, and the rest of the settings are as they were.
        metadata::set_setting(&path, KEY, Some("{\"url\": 1}")).unwrap();
        metadata::set_setting(&path, "chain", Some("http://x")).unwrap();
        assert_eq!(store.pinned(), None);
        assert_eq!(
            metadata::setting(&path, "chain").unwrap().as_deref(),
            Some("http://x")
        );
        assert_eq!((store.now(), store.random().len()), (5, 32));
    }

    #[test]
    fn a_wallet_in_memory_keeps_it_in_the_session_only() {
        let session = Session::default();
        let store = Store {
            file: None,
            session: &session,
            now: 0,
        };
        assert_eq!(store.pinned(), None);
        store.change(&mut |kept| *kept = Some(pin("b"))).unwrap();
        assert_eq!(store.pinned(), Some(pin("b")));
        assert_eq!(Session::default().memory.borrow().clone(), None);
    }

    #[tokio::test]
    async fn no_hub_trusted_no_donations_and_nothing_written() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        let path = settings(&dir);
        let session = Session::default();
        let store = Store {
            file: Some(&path),
            session: &session,
            now: 0,
        };
        let providers = ["https://provider.test".to_string()];
        assert_eq!(address(&wallet, &store, &providers).await.unwrap(), None);
        assert_eq!(metadata::setting(&path, KEY).unwrap(), None);
        // Nothing offered, nothing to keep or buy.
        for refused in [
            keep(&wallet, &store, "LNURL1X").await.map(|_| ()),
            buy(&wallet, &store, "LNURL1X", 1_000).await.map(|_| ()),
        ] {
            let refused = refused.unwrap_err().json();
            assert_eq!(refused["kind"], "invalid");
            assert_eq!(refused["message"], "not the donation address offered");
        }
    }
}
