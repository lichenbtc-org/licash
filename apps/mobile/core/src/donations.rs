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
//! (`Wallet::buy_donation_address`): never paid for unasked.
//!
//! Over the SDK's wallet on any transport, for the native wallet
//! (`crate::Wallet`) and the browser's to share: how the providers are
//! found, and where the provider kept is kept ([`Keeping`]), are the app's.

use std::{
    collections::HashSet,
    future::Future,
    sync::{Mutex, PoisonError},
};

use licash_api::swaps::Donations;
use licash_wallet::{LicashCode, Msat, Transport};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{DonationAddress, LicashError};

/// A swap provider announced taking donations to the wallet's code, and
/// the wallet's static address of donations through it.
#[derive(Clone, Debug)]
pub struct DonationProvider {
    /// The URL that answered as the provider.
    pub url: String,
    /// The key that announced it, x-only in hex.
    pub key: String,
    pub name: Option<String>,
    pub address: licash_wallet::DonationAddress,
}

/// How long a provider kept fails to take donations, unheard or holding
/// too little, before another able to now takes its place: a phone asking
/// now and then is not to move its address over one bad hour.
pub const PATIENCE: u64 = 7 * 24 * 3600;

/// The provider of the donation address shown, as the app keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pinned {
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
    /// never another made (`Wallet::buy_donation_address`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_send: Option<String>,
}

impl Pinned {
    pub fn of(found: &DonationProvider, code: &LicashCode) -> Self {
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
    pub fn expected(&self) -> Option<String> {
        let domain = self.donations.names.as_deref()?;
        let code: LicashCode = self.code.as_deref()?.parse().ok()?;
        let name = licash_wallet::donation_name(&code);
        Some(format!("{name}@{}", domain.to_ascii_lowercase()))
    }

    /// Its Lightning Address registered, while still the one expected.
    pub fn marked(&self) -> Option<String> {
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
pub fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Pinned>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

/// What the provider kept answered, asked at its URL.
pub enum Asked {
    /// A donation address, holding enough to take one or not.
    Took(Box<licash_wallet::DonationAddress>),
    /// That it takes no donations, or none at the hubs of the code.
    Refused,
    /// Nothing that says: unreachable, or failing.
    Unheard,
}

/// What to show.
#[derive(Debug)]
pub enum Shown {
    /// An address a provider gave now.
    Live(Box<DonationProvider>),
    /// The kept provider's, as kept: it was not heard.
    Kept(Box<Pinned>),
}

/// What to show, and the provider to keep from now on.
#[derive(Debug)]
pub struct Choice {
    pub shown: Option<Shown>,
    pub pin: Option<Pinned>,
}

/// The donation address to show, given the provider kept and what it
/// answered, if one is, the providers `found` (asked for only if needed,
/// the best first) and the time `now`.
pub fn choose(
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

/// What the provider `pin` answered at its URL: its answer only if it
/// answers as the key that announced it, else unheard there, as one that
/// moved (another there now, its URL taken over, or on the way to it):
/// found again only where that key announces it.
pub fn asked_of(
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

/// Whether the providers found are asked for to choose what to show: they
/// are only if they could be taken (none kept, the one kept refused or not
/// heard, or tired of failing and another may take its place).
fn needs_found(kept: Option<&(Pinned, Asked)>, now: u64) -> bool {
    match kept {
        Some((pin, Asked::Took(address))) => {
            let failing_since = match address.stocked {
                true => None,
                false => pin.failing_since.or(Some(now)),
            };
            failing_since.is_some_and(|since| now.saturating_sub(since) >= PATIENCE)
        }
        _ => true,
    }
}

/// The address to show of what was `shown`, the provider kept being `pin`
/// after it, `code` the wallet's: and the provider as it is to be offered
/// for keeping once shown. The Lightning Address registered with the
/// provider kept is shown too.
pub fn present(
    shown: Option<Shown>,
    pin: Option<&Pinned>,
    code: &LicashCode,
) -> Result<Option<(DonationAddress, Pinned)>, LicashError> {
    let marker = pin.map(|p| (p.key.clone(), p.address.clone()));
    shown
        .map(|shown| match shown {
            Shown::Live(p) => {
                let mut pin = Pinned::of(&p, code);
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
                Ok((address, pin))
            }
            Shown::Kept(pin) => {
                let address = DonationAddress {
                    lnurl: code.lnurl(&pin.donations.url)?,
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
                Ok((address, *pin))
            }
        })
        .transpose()
}

/// Where the provider kept is kept, and what only the app can tell: the
/// app's file, a browser's settings.
pub trait Keeping {
    /// The provider kept, as last written: none if none, or unreadable.
    fn pinned(&self) -> Option<Pinned>;
    /// Change it, written whole or not at all.
    fn change(&self, change: &mut dyn FnMut(&mut Option<Pinned>)) -> Result<(), LicashError>;
    /// The time, in seconds since 1970.
    fn now(&self) -> u64;
    /// Bytes no one can guess.
    fn random(&self) -> [u8; 32];
}

/// The donation address last offered, for the app to keep once shown, by
/// its LNURL.
pub type Offered = Mutex<Option<(String, Pinned)>>;

/// The Lightning Addresses of donations registered since opened: each once.
pub type Named = Mutex<HashSet<String>>;

/// The wallet's donations: what is kept of them, what was offered, and
/// what was registered since opened.
pub struct Donate<'a, T: Transport, K: Keeping> {
    pub wallet: &'a licash_wallet::Wallet<T>,
    pub keeping: &'a K,
    pub offered: &'a Offered,
    pub named: &'a Named,
}

impl<T: Transport, K: Keeping> Donate<'_, T, K> {
    /// The wallet's static address of donations: through the provider
    /// kept since it was first shown, while it takes donations, else the
    /// one that suits best (`find` the providers that take donations to a
    /// code, the best first). None if none does at a hub of `hubs`, and
    /// none is kept. Kept until shown ([`Donate::keep`]).
    pub async fn address<F, Fut>(
        &self,
        hubs: &[String],
        find: F,
    ) -> Result<Option<DonationAddress>, LicashError>
    where
        F: Fn(LicashCode) -> Fut,
        Fut: Future<Output = Vec<DonationProvider>>,
    {
        let pinned = self.keeping.pinned();
        let kept_code = pinned.as_ref().and_then(|p| p.code.clone());
        let code = match self.wallet.donation_code(kept_code.as_deref(), hubs) {
            Ok(code) => code,
            // No hub, no donations.
            Err(licash_wallet::Error::Invalid(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let had = pinned.clone();
        let mut choice = self.offer(pinned, &code, &find).await;
        // None at the hubs of the code kept: the one the wallet shows now.
        let mut code = code;
        if choice.shown.is_none() && kept_code.is_some() {
            let now = self.wallet.donation_code(None, hubs)?;
            if now != code {
                choice = self.offer(None, &now, &find).await;
                code = now;
            }
        }
        if choice.pin != had {
            let pin = choice.pin.clone();
            self.keeping.change(&mut |kept| *kept = pin.clone())?;
        }
        let shown = present(choice.shown, choice.pin.as_ref(), &code)?;
        let mut offered = self.offered.lock().unwrap_or_else(PoisonError::into_inner);
        *offered = shown
            .as_ref()
            .map(|(address, pin)| (address.lnurl.clone(), pin.clone()));
        Ok(shown.map(|(address, _)| address))
    }

    /// What to show of donations to `code`, given the provider `pinned`,
    /// asked first at its URL.
    async fn offer<F, Fut>(&self, pinned: Option<Pinned>, code: &LicashCode, find: &F) -> Choice
    where
        F: Fn(LicashCode) -> Fut,
        Fut: Future<Output = Vec<DonationProvider>>,
    {
        let kept = match pinned {
            Some(mut pin) => {
                pin.code = Some(code.to_string());
                let asked = self.wallet.donation_address(&pin.url, code).await;
                let asked = asked_of(&pin, asked);
                Some((pin, asked))
            }
            None => None,
        };
        let now = self.keeping.now();
        let found = match needs_found(kept.as_ref(), now) {
            true => find(code.clone()).await,
            false => Vec::new(),
        };
        choose(kept, || found, now)
    }

    /// Keep the provider of the donation address `lnurl`, last offered
    /// ([`Donate::address`]), once the app shows it: it is shown again from
    /// then on, while it takes donations. And its Lightning Address, if the
    /// provider serves them: registered there, once since opened, resolved
    /// where payers ask it the first time, then kept. The address to show,
    /// if any: the one kept, should registering fail.
    pub async fn keep(&self, lnurl: &str) -> Result<Option<String>, LicashError> {
        let pin = self.offered_as(lnurl)?;
        let mut kept_pin = None;
        self.keeping.change(&mut |kept| {
            if kept.as_ref().map(|k| &k.key) != Some(&pin.key) {
                *kept = Some(pin.clone());
            }
            kept_pin = kept.clone();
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
        let registered = match self.register(&pin, &expected, marked.is_some(), None).await {
            Ok(()) => Ok(()),
            Err(unpaid) => match self.paid_before(&pin) {
                // Paid for already, its answer lost: handed over again.
                Ok(Some(key)) => {
                    let again = Some((key, Msat::MAX));
                    self.register(&pin, &expected, false, again).await
                }
                Ok(None) => Err(unpaid),
                Err(e) => Err(e),
            },
        };
        if let Err(e) = registered {
            tracing::info!(provider = %pin.url, "the Lightning Address is not registered: {e}");
            return Ok(marked);
        }
        self.registered(&pin, &expected, marked.is_some())?;
        Ok(Some(expected))
    }

    /// Buy the Lightning Address of the donation address `lnurl`, last
    /// offered ([`Donate::address`]), where a new one costs something
    /// ([`DonationAddress::name_fee_msat`]): paying its provider at most
    /// `max_fee_msat`, the hub's fee on top, once, however often asked. The
    /// address, registered and resolved.
    pub async fn buy(&self, lnurl: &str, max_fee_msat: u64) -> Result<String, LicashError> {
        let pin = self.offered_as(lnurl)?;
        let expected = pin
            .expected()
            .ok_or_else(|| LicashError::invalid("the provider serves no Lightning Addresses"))?;
        // Its key kept before anything is paid: asked again, the same
        // payment handed over, never another made.
        let mut key = None;
        let fresh = hex::encode(self.keeping.random());
        self.keeping.change(&mut |kept| {
            if kept.as_ref().map(|k| &k.key) != Some(&pin.key) {
                *kept = Some(pin.clone());
            }
            if let Some(kept) = kept.as_mut() {
                let made = kept.name_send.get_or_insert_with(|| fresh.clone());
                key = Some(made.clone());
            }
        })?;
        let key = key
            .and_then(|k| hex::decode(k).ok()?.try_into().ok())
            .ok_or_else(|| LicashError::invalid("no key kept to pay under"))?;
        let most = Msat::from_msat(max_fee_msat);
        self.register(&pin, &expected, false, Some((key, most)))
            .await?;
        self.registered(&pin, &expected, false)?;
        Ok(expected)
    }

    /// The provider of the donation address `lnurl`, if it is the one
    /// offered last.
    fn offered_as(&self, lnurl: &str) -> Result<Pinned, LicashError> {
        let offered = self
            .offered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match offered.filter(|(offered, _)| offered == lnurl) {
            Some((_, pin)) => Ok(pin),
            None => Err(LicashError::invalid("not the donation address offered")),
        }
    }

    /// The key a payment for the Lightning Address of `pin` was made
    /// under, if one was and is done: none made (stopped before it was),
    /// its key forgotten, so that nothing is paid unasked.
    fn paid_before(&self, pin: &Pinned) -> Result<Option<[u8; 32]>, LicashError> {
        let mut kept_key = None;
        self.keeping.change(&mut |kept| {
            if let Some(kept) = kept.as_ref().filter(|k| k.key == pin.key) {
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
                self.keeping.change(&mut |kept| {
                    if let Some(kept) = kept.as_mut().filter(|k| k.key == pin.key) {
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
        self.keeping.change(&mut |kept| {
            if let Some(kept) = kept.as_mut().filter(|k| k.key == pin.key) {
                if !marked {
                    kept.address = Some(expected.to_owned());
                }
                kept.name_send = None;
            }
        })
    }

    /// Register `expected`, the Lightning Address of `pin`, at its
    /// provider, paying under the key `buying`, at most so much, if given
    /// ([`licash_wallet::Wallet::buy_donation_name`]); unless `known` to
    /// resolve, resolved where payers ask, so that none is shown that
    /// payers cannot reach.
    async fn register(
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
            None => {
                let registered = self.wallet.register_donation_name(&pin.url, &code, domain);
                registered.await?
            }
            Some((key, most)) => {
                let bought = self
                    .wallet
                    .buy_donation_name(&pin.url, &code, domain, key, most);
                bought.await?
            }
        };
        if address != expected {
            return Err(LicashError::invalid(format!(
                "registered {address}, not {expected}"
            )));
        }
        if !known {
            let resolved = self.wallet.lnurl_pay_request(expected).await?;
            tracing::debug!(min = resolved.min_msat, "the Lightning Address resolves");
        }
        Ok(())
    }
}
