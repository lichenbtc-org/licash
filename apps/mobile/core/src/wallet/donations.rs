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

use std::{
    sync::PoisonError,
    time::{SystemTime, UNIX_EPOCH},
};

use licash_api::swaps::Donations;
use licash_nostr::wallet::{donation_providers_with, hub_relays, DonationProvider};
use licash_wallet::{LicashCode, Msat};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Deserializer, Serialize};

use super::Wallet;
use crate::{DonationAddress, LicashError};

/// How long a provider kept fails to take donations, unheard or holding
/// too little, before another able to now takes its place: a phone asking
/// now and then is not to move its address over one bad hour.
pub(crate) const PATIENCE: u64 = 7 * 24 * 3600;

/// The provider of the donation address shown, as the app keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pinned {
    /// Where the wallet asks it, and the key that announced it.
    pub url: String,
    pub key: String,
    pub name: Option<String>,
    /// What it last said it takes donations on: its public URL is in the
    /// address.
    pub donations: Donations,
    /// Since when it has failed to take donations, unheard or holding too
    /// little, if it does now (unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing_since: Option<u64>,
    /// The code in the address, as text: none, the one the wallet shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Its Lightning Address, once registered and resolved: shown only
    /// while it is still the one of this code at this domain ([`Pinned::marked`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The key the payment for its Lightning Address is made under, in
    /// hex, kept before it is made: the same payment handed over again,
    /// never another made ([`Wallet::buy_donation_address`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_send: Option<String>,
}

impl Pinned {
    fn of(found: &DonationProvider, code: &LicashCode) -> Self {
        Self {
            url: found.url.clone(),
            key: found.key.clone(),
            name: found.name.clone(),
            donations: found.address.donations.clone(),
            failing_since: None,
            code: Some(code.to_string()),
            address: None,
            name_send: None,
        }
    }

    /// Its Lightning Address, as made of its code at the domain it last
    /// said it serves them under: none if it serves none.
    fn expected(&self) -> Option<String> {
        let domain = self.donations.names.as_deref()?;
        let code: LicashCode = self.code.as_deref()?.parse().ok()?;
        let name = licash_wallet::donation_name(&code);
        Some(format!("{name}@{}", domain.to_ascii_lowercase()))
    }

    /// Its Lightning Address registered, while still the one expected.
    pub(crate) fn marked(&self) -> Option<String> {
        self.address
            .clone()
            .filter(|a| Some(a) == self.expected().as_ref())
    }

    fn tired(&self, now: u64) -> bool {
        self.failing_since
            .is_some_and(|since| now.saturating_sub(since) >= PATIENCE)
    }
}

/// A [`Pinned`] that no longer reads as one is none, rather than costing
/// the rest of what the app keeps.
pub(crate) fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Pinned>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

/// What the provider kept answered, asked at its URL.
pub(crate) enum Asked {
    /// A donation address, holding enough to take one or not.
    Took(Box<licash_wallet::DonationAddress>),
    /// That it takes no donations, or none at the hubs of the code.
    Refused,
    /// Nothing that says: unreachable, or failing.
    Unheard,
}

/// What to show.
#[derive(Debug)]
pub(crate) enum Shown {
    /// An address a provider gave now.
    Live(Box<DonationProvider>),
    /// The kept provider's, as kept: it was not heard.
    Kept(Box<Pinned>),
}

/// What to show, and the provider to keep from now on.
#[derive(Debug)]
pub(crate) struct Choice {
    pub shown: Option<Shown>,
    pub pin: Option<Pinned>,
}

/// The donation address to show, given the provider kept and what it
/// answered, if one is, the providers `found` (asked for only if needed,
/// the best first) and the time `now`.
pub(crate) fn choose(
    kept: Option<(Pinned, Asked)>,
    found: impl FnOnce() -> Vec<DonationProvider>,
    now: u64,
) -> Choice {
    let best = |found: Vec<DonationProvider>| Choice {
        shown: found.into_iter().next().map(|p| Shown::Live(Box::new(p))),
        pin: None,
    };
    // Another holding enough now, once the kept one has failed too long.
    let instead = |pin: &Pinned, found: Vec<DonationProvider>| {
        let other = found
            .into_iter()
            .find(|p| p.key != pin.key && p.address.stocked);
        other.map(|p| Choice {
            shown: Some(Shown::Live(Box::new(p))),
            pin: None,
        })
    };
    let Some((mut pin, asked)) = kept else {
        return best(found());
    };
    match asked {
        Asked::Took(address) => {
            pin.donations = address.donations.clone();
            pin.failing_since = match address.stocked {
                true => None,
                false => pin.failing_since.or(Some(now)),
            };
            if pin.tired(now) {
                if let Some(choice) = instead(&pin, found()) {
                    return choice;
                }
            }
            let live = DonationProvider {
                url: pin.url.clone(),
                key: pin.key.clone(),
                name: pin.name.clone(),
                address: *address,
            };
            Choice {
                shown: Some(Shown::Live(Box::new(live))),
                pin: Some(pin),
            }
        }
        Asked::Refused => best(found()),
        Asked::Unheard => {
            pin.failing_since = pin.failing_since.or(Some(now));
            let found = found();
            // Moved: announced at another URL by the same key.
            if let Some(moved) = found.iter().find(|p| p.key == pin.key) {
                pin.url = moved.url.clone();
                pin.donations = moved.address.donations.clone();
                if moved.address.stocked {
                    pin.failing_since = None;
                }
                return Choice {
                    shown: Some(Shown::Live(Box::new(moved.clone()))),
                    pin: Some(pin),
                };
            }
            if pin.tired(now) {
                if let Some(choice) = instead(&pin, found) {
                    return choice;
                }
            }
            Choice {
                shown: Some(Shown::Kept(Box::new(pin.clone()))),
                pin: Some(pin),
            }
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
        let pinned = self.kept().donations;
        let kept_code = pinned.as_ref().and_then(|p| p.code.clone());
        let hubs = self.code_hubs()?;
        let code = match self.wallet.donation_code(kept_code.as_deref(), &hubs) {
            Ok(code) => code,
            // No hub, no donations.
            Err(licash_wallet::Error::Invalid(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let had = pinned.clone();
        let mut choice = self.offer(pinned, &code);
        // None at the hubs of the code kept: the one the wallet shows now.
        let mut code = code;
        if choice.shown.is_none() && kept_code.is_some() {
            let now = self.wallet.donation_code(None, &hubs)?;
            if now != code {
                choice = self.offer(None, &now);
                code = now;
            }
        }
        if choice.pin != had {
            let pin = choice.pin.clone();
            self.update_kept(|kept| kept.donations = pin)?;
        }
        // The Lightning Address registered with the provider kept.
        let marker = choice
            .pin
            .as_ref()
            .map(|p| (p.key.clone(), p.address.clone()));
        let shown = choice.shown.map(|shown| match shown {
            Shown::Live(p) => {
                let mut pin = Pinned::of(&p, &code);
                if let Some((key, address)) = &marker {
                    if *key == pin.key {
                        pin.address = address.clone();
                    }
                }
                let address = DonationAddress {
                    lnurl: p.address.lnurl.clone(),
                    address: pin.marked(),
                    provider: p.url.clone(),
                    name: p.name.clone(),
                    fee_base_msat: p.address.donations.fee.base.msat(),
                    fee_ppm: p.address.donations.fee.ppm,
                    min_msat: p.address.donations.min.msat(),
                    max_msat: p.address.donations.max.msat(),
                    stocked: p.address.stocked,
                    reachable: true,
                    name_fee_msat: p.address.donations.name_fee.msat(),
                };
                (address, pin)
            }
            Shown::Kept(pin) => {
                let address = DonationAddress {
                    lnurl: code.lnurl(&pin.donations.url),
                    address: pin.marked(),
                    provider: pin.url.clone(),
                    name: pin.name.clone(),
                    fee_base_msat: pin.donations.fee.base.msat(),
                    fee_ppm: pin.donations.fee.ppm,
                    min_msat: pin.donations.min.msat(),
                    max_msat: pin.donations.max.msat(),
                    stocked: false,
                    reachable: false,
                    name_fee_msat: pin.donations.name_fee.msat(),
                };
                (address, *pin)
            }
        });
        let mut offered = self.offered.lock().unwrap_or_else(PoisonError::into_inner);
        *offered = shown
            .as_ref()
            .map(|(address, pin)| (address.lnurl.clone(), pin.clone()));
        Ok(shown.map(|(address, _)| address))
    }

    /// Keep the provider of the donation address `lnurl`, last offered
    /// ([`Wallet::donation_address`]), once the app shows it: it is shown
    /// again from then on, while it takes donations. And its Lightning
    /// Address, if the provider serves them: registered there, once since
    /// opened, resolved where payers ask it the first time, then kept. The
    /// address to show, if any: the one kept, should registering fail.
    pub fn keep_donation_address(&self, lnurl: String) -> Result<Option<String>, LicashError> {
        let _timed = crate::log::timed("keep_donation_address");
        let offered = self
            .offered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some((_, pin)) = offered.filter(|(offered, _)| *offered == lnurl) else {
            return Err(LicashError::invalid("not the donation address offered"));
        };
        let mut kept_pin = None;
        self.update_kept(|kept| {
            if kept.donations.as_ref().map(|k| &k.key) != Some(&pin.key) {
                kept.donations = Some(pin.clone());
            }
            kept_pin = kept.donations.clone();
        })?;
        let Some(expected) = pin.expected() else {
            return Ok(None);
        };
        // Its marker, if kept with this provider, as the code and domain
        // offered now make it.
        let marked = kept_pin.and_then(|k| k.address).filter(|a| *a == expected);
        if self
            .named
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&expected)
        {
            return Ok(Some(expected));
        }
        let registered = self
            .register(&pin, &expected, marked.is_some(), None)
            .or_else(|unpaid| match self.paid_before(&pin)? {
                // Paid for already, its answer lost: handed over again.
                Some(key) => self.register(&pin, &expected, false, Some((key, Msat::MAX))),
                None => Err(unpaid),
            });
        if let Err(e) = registered {
            tracing::info!(provider = %pin.url, "the Lightning Address is not registered: {e}");
            return Ok(marked);
        }
        self.registered(&pin, &expected, marked.is_some())?;
        Ok(Some(expected))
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
        let offered = self
            .offered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some((_, pin)) = offered.filter(|(offered, _)| *offered == lnurl) else {
            return Err(LicashError::invalid("not the donation address offered"));
        };
        let expected = pin
            .expected()
            .ok_or_else(|| LicashError::invalid("the provider serves no Lightning Addresses"))?;
        // Its key kept before anything is paid: asked again, the same
        // payment handed over, never another made.
        let mut key = None;
        self.update_kept(|kept| {
            if kept.donations.as_ref().map(|k| &k.key) != Some(&pin.key) {
                kept.donations = Some(pin.clone());
            }
            if let Some(kept) = kept.donations.as_mut() {
                let made = kept.name_send.get_or_insert_with(|| {
                    let mut key = [0u8; 32];
                    OsRng.fill_bytes(&mut key);
                    hex::encode(key)
                });
                key = Some(made.clone());
            }
        })?;
        let key = key
            .and_then(|k| hex::decode(k).ok()?.try_into().ok())
            .ok_or_else(|| LicashError::invalid("no key kept to pay under"))?;
        let most = Msat::from_msat(max_fee_msat);
        self.register(&pin, &expected, false, Some((key, most)))?;
        self.registered(&pin, &expected, false)?;
        Ok(expected)
    }
}

impl Wallet {
    /// The key a payment for the Lightning Address of `pin` was made
    /// under, if one was and is done: none made (stopped before it was),
    /// its key forgotten, so that nothing is paid unasked.
    fn paid_before(&self, pin: &Pinned) -> Result<Option<[u8; 32]>, LicashError> {
        let mut kept_key = None;
        self.update_kept(|kept| {
            if let Some(kept) = kept.donations.as_ref().filter(|k| k.key == pin.key) {
                kept_key = kept.name_send.clone();
            }
        })?;
        let Some(key) = kept_key.and_then(|k| <[u8; 32]>::try_from(hex::decode(k).ok()?).ok())
        else {
            return Ok(None);
        };
        match self.wallet.sent_by_key(&key)? {
            Some(sent) if sent.state == licash_wallet::State::Done => Ok(Some(key)),
            Some(_) => Ok(None),
            None => {
                self.update_kept(|kept| {
                    if let Some(kept) = kept.donations.as_mut().filter(|k| k.key == pin.key) {
                        kept.name_send = None;
                    }
                })?;
                Ok(None)
            }
        }
    }

    /// `expected`, the Lightning Address of `pin`, registered: known as
    /// such since opened, and kept unless `marked` already, its payment's
    /// key forgotten.
    fn registered(&self, pin: &Pinned, expected: &str, marked: bool) -> Result<(), LicashError> {
        self.named
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(expected.to_owned());
        self.update_kept(|kept| {
            if let Some(kept) = kept.donations.as_mut().filter(|k| k.key == pin.key) {
                if !marked {
                    kept.address = Some(expected.to_owned());
                }
                kept.name_send = None;
            }
        })
    }
}

/// What the provider `pin` answered at its URL: its answer only if it
/// answers as the key that announced it, else unheard there, as one that
/// moved (another there now, its URL taken over, or on the way to it):
/// found again only where that key announces it.
fn asked_of(
    pin: &Pinned,
    asked: Result<licash_wallet::DonationAddress, licash_wallet::Error>,
) -> Asked {
    match asked {
        Ok(address) => {
            let key = address.info.nostr.as_deref();
            if key.is_some_and(|key| key.eq_ignore_ascii_case(&pin.key)) {
                return Asked::Took(Box::new(address));
            }
            tracing::warn!(
                provider = %pin.url, ?key, pinned = %pin.key,
                "the donation provider kept answers as another key: unheard"
            );
            Asked::Unheard
        }
        Err(licash_wallet::Error::Invalid(why)) => {
            tracing::info!(provider = %pin.url, "the donation address kept gives way: {why}");
            Asked::Refused
        }
        Err(e) => {
            tracing::info!(provider = %pin.url, "the donation address kept is unheard: {e}");
            Asked::Unheard
        }
    }
}

impl Wallet {
    /// Register `expected`, the Lightning Address of `pin`, at its
    /// provider, paying under the key `buying`, at most so much, if given
    /// ([`licash_wallet::Wallet::buy_donation_name`]); unless `known` to
    /// resolve, resolved where payers ask, so that none is shown that
    /// payers cannot reach.
    fn register(
        &self,
        pin: &Pinned,
        expected: &str,
        known: bool,
        buying: Option<([u8; 32], Msat)>,
    ) -> Result<(), LicashError> {
        let code: LicashCode = (pin.code.as_deref())
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| LicashError::invalid("no code kept"))?;
        let domain = pin.donations.names.as_deref().unwrap_or_default();
        let address = match buying {
            None => self.operation(self.wallet.register_donation_name(&pin.url, &code, domain)),
            Some((key, most)) => self.operation(
                self.wallet
                    .buy_donation_name(&pin.url, &code, domain, key, most),
            ),
        }?;
        if address != expected {
            return Err(LicashError::invalid(format!(
                "registered {address}, not {expected}"
            )));
        }
        if !known {
            let resolved = self.operation(self.wallet.lnurl_pay_request(expected))?;
            tracing::debug!(min = resolved.min_msat, "the Lightning Address resolves");
        }
        Ok(())
    }

    /// What to show of donations to `code`, given the provider `pinned`,
    /// asked first at its URL.
    fn offer(&self, pinned: Option<Pinned>, code: &LicashCode) -> Choice {
        let kept = pinned.map(|mut pin| {
            pin.code = Some(code.to_string());
            let asked = self.operation(self.wallet.donation_address(&pin.url, code));
            let asked = asked_of(&pin, asked);
            (pin, asked)
        });
        choose(kept, || self.donation_providers(code), now())
    }

    /// The providers announced on the relays the hubs name that take
    /// donations to `code`, the best first: none if they are not reached.
    fn donation_providers(&self, code: &LicashCode) -> Vec<DonationProvider> {
        let Ok(relays) = hub_relays(&self.wallet) else {
            return Vec::new();
        };
        if relays.is_empty() {
            return Vec::new();
        }
        let on = (&relays[..], &self.route);
        let found = donation_providers_with(&self.wallet, &self.announced, on, code);
        self.operation(found).unwrap_or_else(|e| {
            tracing::info!("no provider found taking donations: {e:#}");
            Vec::new()
        })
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
