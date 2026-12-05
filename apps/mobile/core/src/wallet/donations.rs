//! The wallet's static address of donations: its code as an LNURL of a
//! swap provider announced on Nostr that takes donations at a hub of it.
//! Any Lightning wallet pays it, again and again, while the phone is
//! offline: the provider pays each donation in notes at the code's hub,
//! kept there for the wallet or mailed to it.
//!
//! Once shown, its provider and code are kept ([`Pinned`], in the app's
//! file) and shown again while it takes donations, as an address handed
//! out stays: the code while it pays the wallet at hubs it trusts, hubs
//! added since or not ([`licash_wallet::Wallet::donation_code`]); the provider
//! another, cheaper or holding more, takes its place only when it says it
//! takes no more ([`Asked::Refused`]), or once it failed to take any for
//! [`PATIENCE`] while another can now. Unheard, it is shown all the same,
//! as kept: the phone may be offline.
//!
//! Where the provider serves them, the address is a Lightning Address
//! too, `name@domain` ([`licash_wallet::donation_name`]): registered once
//! shown and resolved where payers ask, it is kept as such
//! ([`Pinned::address`]) and shown from then on with its provider. Only
//! that marker shows it: a provider able to serve it proves nothing of a
//! name registered. Where a new name costs something, it is registered
//! unpaid only if registered already (another install of the wallet, or
//! before a restore), and bought only when asked
//! ([`Wallet::buy_donation_address`]): never paid for unasked.

use std::time::{SystemTime, UNIX_EPOCH};

use licash_nostr::wallet::{donation_providers_with, hub_relays};
use licash_wallet::LicashCode;
use rand_core::{OsRng, RngCore};

use super::Wallet;
use crate::{
    donations::{Donate, DonationProvider, Keeping},
    DonationAddress, LicashError,
};

// What the browser's wallet shares: the rules of choosing, keeping and
// registering ([`crate::donations`]).
pub(crate) use crate::donations::{lenient, Pinned};
#[cfg(test)]
use {
    crate::donations::{asked_of, choose, Asked, Choice, Shown},
    licash_api::swaps::Donations,
};

impl Keeping for Wallet {
    fn pinned(&self) -> Option<Pinned> {
        self.kept().donations
    }

    fn change(&self, change: &mut dyn FnMut(&mut Option<Pinned>)) -> Result<(), LicashError> {
        self.update_kept(|kept| change(&mut kept.donations))
    }

    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn random(&self) -> [u8; 32] {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        key
    }
}

#[uniffi::export]
impl Wallet {
    /// The wallet's static address of donations: through the provider
    /// kept since it was first shown, while it takes donations, else the
    /// one that suits best ([`donation_providers_with`]). None if no
    /// provider announced on the relays the hubs name takes donations at
    /// a hub the wallet trusts, and none is kept. Kept until shown
    /// ([`Wallet::keep_donation_address`]).
    pub fn donation_address(&self) -> Result<Option<DonationAddress>, LicashError> {
        let _timed = crate::log::timed("donation_address");
        let hubs = self.code_hubs()?;
        let found = |code: LicashCode| async move { self.donation_providers(&code).await };
        self.operation(self.donate().address(&hubs, found))
    }

    /// Keep the provider of the donation address `lnurl`, last offered
    /// ([`Wallet::donation_address`]), once the app shows it: it is shown
    /// again from then on, while it takes donations. And its Lightning
    /// Address, if the provider serves them: registered there, once since
    /// opened, resolved where payers ask it the first time, then kept. The
    /// address to show, if any: the one kept, should registering fail.
    pub fn keep_donation_address(&self, lnurl: String) -> Result<Option<String>, LicashError> {
        let _timed = crate::log::timed("keep_donation_address");
        self.operation(self.donate().keep(&lnurl))
    }

    /// Buy the Lightning Address of the donation address `lnurl`, last
    /// offered ([`Wallet::donation_address`]), where a new one costs
    /// something ([`DonationAddress::name_fee_msat`]): paying its provider
    /// at most `max_fee_msat`, the hub's fee on top, once, however often
    /// asked. The address, registered and resolved.
    pub fn buy_donation_address(
        &self,
        lnurl: String,
        max_fee_msat: u64,
    ) -> Result<String, LicashError> {
        let _timed = crate::log::timed("buy_donation_address");
        self.operation(self.donate().buy(&lnurl, max_fee_msat))
    }
}

impl Wallet {
    fn donate(&self) -> Donate<'_, impl licash_wallet::Transport, Self> {
        Donate {
            wallet: &self.wallet,
            keeping: self,
            offered: &self.offered,
            named: &self.named,
        }
    }

    /// The providers announced on the relays the hubs name that take
    /// donations to `code`, the best first: none if they are not reached.
    async fn donation_providers(&self, code: &LicashCode) -> Vec<DonationProvider> {
        let Ok(relays) = hub_relays(&self.wallet) else {
            return Vec::new();
        };
        if relays.is_empty() {
            return Vec::new();
        }
        let on = (&relays[..], &self.route);
        let found = donation_providers_with(&self.wallet, &self.announced, on, code);
        match found.await {
            Ok(found) => found
                .into_iter()
                .map(|p| DonationProvider {
                    url: p.url,
                    key: p.key,
                    name: p.name,
                    address: p.address,
                })
                .collect(),
            Err(e) => {
                tracing::info!("no provider found taking donations: {e:#}");
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use licash::address::OwnerKeys;
    use licash_api::{swaps, Fee};
    use licash_wallet::Msat;

    use super::*;

    const DAY: u64 = 24 * 3600;

    fn donations(url: &str) -> Donations {
        Donations {
            url: url.into(),
            fee: Fee {
                base: Msat::sats(2),
                ppm: 5_000,
            },
            min: Msat::sats(100),
            max: Msat::sats(1_000_000),
            names: None,
            name_fee: Msat::ZERO,
        }
    }

    fn address(url: &str, stocked: bool) -> licash_wallet::DonationAddress {
        let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
        licash_wallet::DonationAddress {
            lnurl: format!("LNURL-{url}"),
            donations: donations(url),
            stocked,
            info: swaps::Info {
                address: owner.address(),
                fee: Fee::default(),
                min: Msat::sats(1),
                max: Msat::sats(2),
                margin: 6,
                hubs: Vec::new(),
                nostr: None,
                chain: None,
                lightning: None,
                donations: Some(donations(url)),
                receive: None,
                deposits: None,
                features: Vec::new(),
            },
        }
    }

    fn provider(key: &str, stocked: bool) -> DonationProvider {
        let url = format!("https://{key}.test");
        DonationProvider {
            url: url.clone(),
            key: key.into(),
            name: Some(key.into()),
            address: address(&url, stocked),
        }
    }

    fn pin(key: &str, failing_since: Option<u64>) -> Pinned {
        let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
        let code = LicashCode {
            network: licash::spend::ChainProfile::Core30DefaultRegtest,
            address: owner.address(),
            mailbox: None,
            hubs: vec![licash_wallet::HubId([1; 16])],
            locations: Vec::new(),
        };
        Pinned {
            failing_since,
            ..Pinned::of(&provider(key, true), &code)
        }
    }

    fn live(choice: &Choice) -> &str {
        match &choice.shown {
            Some(Shown::Live(p)) => &p.key,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn with_none_kept_the_best_found_is_shown_and_kept_only_once_shown() {
        let choice = choose(None, || vec![provider("b", true), provider("c", true)], 0);
        assert_eq!((live(&choice), &choice.pin), ("b", &None));
        let choice = choose(None, Vec::new, 0);
        assert!(choice.shown.is_none() && choice.pin.is_none());
    }

    #[test]
    fn the_provider_kept_is_taken_only_answering_as_the_key_that_announced_it() {
        let pinned = pin("a", None);
        let answering = |nostr: Option<&str>| {
            let mut address = address("https://a.test", true);
            address.info.nostr = nostr.map(Into::into);
            asked_of(&pinned, Ok(address))
        };
        assert!(matches!(answering(Some("a")), Asked::Took(_)));
        assert!(matches!(answering(Some("A")), Asked::Took(_)));
        // Another key at its URL, or none: as if it moved, unheard there.
        assert!(matches!(answering(Some("b")), Asked::Unheard));
        assert!(matches!(answering(None), Asked::Unheard));
        // So the one found where its key announces it is shown instead.
        let choice = choose(
            Some((pin("a", None), answering(Some("b")))),
            || vec![provider("a", true)],
            DAY,
        );
        assert_eq!(live(&choice), "a");
    }

    #[test]
    fn the_provider_kept_stays_while_it_answers_whoever_else_is_found() {
        let asked = Asked::Took(Box::new(address("https://a.test", true)));
        let choice = choose(
            Some((pin("a", None), asked)),
            || panic!("not looked for"),
            DAY,
        );
        assert_eq!(live(&choice), "a");
        assert_eq!(choice.pin, Some(pin("a", None)));
        // Holding too little: kept, from now on failing, until it is tired.
        let asked = Asked::Took(Box::new(address("https://a.test", false)));
        let found = || vec![provider("b", true)];
        let choice = choose(Some((pin("a", None), asked)), found, DAY);
        assert_eq!(live(&choice), "a");
        assert_eq!(choice.pin.unwrap().failing_since, Some(DAY));
        // Its terms and public URL followed, as it now says.
        let mut moved = address("https://a.test", true);
        moved.donations.url = "https://pay.a.test".into();
        let choice = choose(
            Some((pin("a", Some(0)), Asked::Took(Box::new(moved)))),
            Vec::new,
            DAY,
        );
        let pinned = choice.pin.unwrap();
        assert_eq!(
            (pinned.donations.url.as_str(), pinned.failing_since),
            ("https://pay.a.test", None)
        );
    }

    #[test]
    fn the_provider_kept_gives_way_at_once_when_it_takes_no_more() {
        let found = || vec![provider("b", false), provider("c", true)];
        let choice = choose(Some((pin("a", None), Asked::Refused)), found, DAY);
        assert_eq!((live(&choice), &choice.pin), ("b", &None));
        let choice = choose(Some((pin("a", None), Asked::Refused)), Vec::new, DAY);
        assert!(choice.shown.is_none() && choice.pin.is_none());
    }

    #[test]
    fn the_provider_kept_unheard_is_shown_as_kept_until_tired_with_another_able() {
        let found = || vec![provider("b", true)];
        // Unheard for the first time: kept, failing from now.
        let choice = choose(Some((pin("a", None), Asked::Unheard)), found, 10 * DAY);
        let Some(Shown::Kept(shown)) = &choice.shown else {
            panic!("{choice:?}")
        };
        assert_eq!(shown.key, "a");
        assert_eq!(choice.pin.unwrap().failing_since, Some(10 * DAY));
        // Still within its patience: kept.
        let since = Some(10 * DAY);
        let choice = choose(Some((pin("a", since), Asked::Unheard)), found, 16 * DAY);
        assert!(matches!(choice.shown, Some(Shown::Kept(_))), "{choice:?}");
        // Tired, but none other holds enough: kept.
        let unstocked = || vec![provider("b", false)];
        let choice = choose(Some((pin("a", since), Asked::Unheard)), unstocked, 17 * DAY);
        assert!(matches!(choice.shown, Some(Shown::Kept(_))), "{choice:?}");
        // Tired, another able: it takes its place, kept once shown.
        let choice = choose(Some((pin("a", since), Asked::Unheard)), found, 17 * DAY);
        assert_eq!((live(&choice), &choice.pin), ("b", &None));
        // Holding too little that long, answering: the same.
        let asked = Asked::Took(Box::new(address("https://a.test", false)));
        let choice = choose(Some((pin("a", since), asked)), found, 17 * DAY);
        assert_eq!((live(&choice), &choice.pin), ("b", &None));
    }

    #[test]
    fn the_provider_kept_is_followed_to_where_its_key_announces_it() {
        let mut moved = provider("a", true);
        moved.url = "https://new.a.test".into();
        let found = || vec![provider("b", true), moved.clone()];
        let choice = choose(Some((pin("a", Some(0)), Asked::Unheard)), found, 30 * DAY);
        assert_eq!(live(&choice), "a");
        let pinned = choice.pin.unwrap();
        assert_eq!(
            (pinned.url.as_str(), pinned.failing_since),
            ("https://new.a.test", None)
        );
    }

    #[test]
    fn a_lightning_address_shows_only_registered_for_this_code_and_domain() {
        let mut pinned = pin("a", None);
        // Served, never registered: none, whatever the provider can do.
        pinned.donations.names = Some("A.test".into());
        let expected = pinned.expected().unwrap();
        assert!(expected.ends_with("@a.test"), "{expected}");
        assert_eq!(pinned.marked(), None);
        pinned.address = Some(expected.clone());
        assert_eq!(pinned.marked(), Some(expected.clone()));
        // Another domain now, or none served: not this one.
        let mut moved = pinned.clone();
        moved.donations.names = Some("b.test".into());
        assert_eq!(moved.marked(), None);
        moved.donations.names = None;
        assert_eq!(moved.marked(), None);
        // Another code: another name.
        let mut other = pinned.clone();
        let mut code: LicashCode = other.code.as_deref().unwrap().parse().unwrap();
        code.hubs = vec![licash_wallet::HubId([2; 16])];
        other.code = Some(code.to_string());
        assert_eq!(other.marked(), None);
        // Kept as written, read back; an older pin, without, reads as none.
        let text = serde_json::to_string(&pinned).unwrap();
        assert_eq!(serde_json::from_str::<Pinned>(&text).unwrap(), pinned);
        let older = serde_json::to_string(&pin("a", None)).unwrap();
        assert!(!older.contains("address\""), "{older}");
        assert_eq!(
            serde_json::from_str::<Pinned>(&older).unwrap().address,
            None
        );
    }

    #[test]
    fn a_kept_provider_unreadable_is_none_and_costs_nothing_else() {
        use super::super::Kept;
        let kept: Kept =
            serde_json::from_str(r#"{"birthday": 7, "donations": {"url": 1}}"#).unwrap();
        assert_eq!((kept.birthday, kept.donations), (7, None));
        let text = serde_json::to_string(&pin("a", Some(3))).unwrap();
        let kept: Kept =
            serde_json::from_str(&format!(r#"{{"birthday": 7, "donations": {text}}}"#)).unwrap();
        assert_eq!(kept.donations, Some(pin("a", Some(3))));
        // None kept: written as before, read back as none.
        let none = Kept {
            birthday: 7,
            ..Kept::default()
        };
        let text = serde_json::to_string(&none).unwrap();
        assert_eq!(text, r#"{"birthday":7}"#);
        let kept: Kept = serde_json::from_str(&text).unwrap();
        assert_eq!(kept.donations, None);
    }
}
