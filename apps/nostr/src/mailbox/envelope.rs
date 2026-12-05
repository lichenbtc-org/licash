//! The mailbox protocol, without relays: how a payment is gift wrapped
//! and opened, the filters that ask a relay for a mailbox's mail, and the
//! rules that bound a look. It needs no network, clock or runtime of its
//! own (the time is always given), so a browser reuses it as it is.

use std::collections::BTreeSet;
use std::num::NonZeroU8;
use std::time::Duration;

use anyhow::Context;
use nostr::nips::nip13::SingleThreadPow;
use nostr::nips::nip44;
use nostr::nips::nip59::{GiftWrapSealBuilder, UnwrappedGift};
use nostr::prelude::{
    Event, EventBuilder, Filter, FinalizeEvent, FinalizeUnsignedEvent, Keys, Kind, PublicKey, Tag,
    Timestamp,
};

/// The kind of the rumors: a payment, in JSON.
pub const PAYMENT: u16 = 8338;

/// How long relays keep a payment sent: past this, two days less at most,
/// it expires (NIP-40).
pub const KEEP: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// The most gift wraps asked of each relay at once: a page of its mail.
pub const MAX_MAIL: usize = 500;

/// The most pages of its mail asked of each relay in a look, each older
/// than the one before, while it answers full ones: past them, or past
/// half the time a relay is given to answer, it is said full.
pub const MAX_PAGES: usize = 64;

/// How far back a look pages through a relay's mail: as long as relays
/// keep a payment ([`KEEP`]), and the two days a gift wrap's time may be
/// early.
pub const LOOKED_BACK: Duration = Duration::from_secs(KEEP.as_secs() + 2 * 24 * 60 * 60);

/// The largest gift wrap opened, in bytes of its content, and taken from a
/// relay at all, of its JSON: a payment is far smaller.
pub const MAX_WRAP: usize = 512 * 1024;

/// The most bytes of gift wraps (of their JSON) a look takes from all its
/// relays together, and kept of those pushed between looks, and of those
/// returned again: [`MAX_MAIL`] each as large as [`MAX_WRAP`] is 256 MB a
/// relay. Past them, the relays answering are said full.
pub const MAX_HELD: usize = 64 * 1024 * 1024;

/// The largest event relays commonly take, in bytes of its JSON (the
/// default of strfry and of nostr-sdk's relay). A payment wrapped larger
/// is sent all the same, for relays that take more, but said too large
/// to mail when none takes it: its payer hands it over instead.
pub const COMMON_MAX_EVENT: usize = 64 * 1024;

/// Why a payment wrapped in `bytes` is not mailed.
pub fn too_large(bytes: usize) -> String {
    format!(
        "too large to mail, {} KB where relays commonly take {} KB at most",
        bytes.div_ceil(1024),
        COMMON_MAX_EVENT / 1024
    )
}

/// The proof of work of a payment's gift wrap, in leading zero bits of its
/// id: what relays may ask of mail to price junk, cheap to a
/// payer on a phone.
pub const POW: NonZeroU8 = NonZeroU8::new(12).unwrap();

/// A payment found in a mailbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mail {
    /// The gift wrap's identifier, in hex.
    pub id: String,
    /// The payment, as its payer wrote it.
    pub content: String,
    /// When its payer says it sent it, in seconds since the epoch.
    pub at: u64,
}

/// `content`, a payment, sealed by `sealer` and gift wrapped to `to`, as
/// [`nostr::nips::nip59::GiftWrapBuilder`] wraps it (NIP-59): by a key of its own, at a time up
/// to two days before `now`, expiring [`KEEP`] after it. Its wrap carries a proof
/// of work of [`POW`] bits (NIP-13), mined by its payer, which relays may
/// ask of what they take to a mailbox: its nonce hashed before the content,
/// each try hashes the whole wrap, 50 ms or so for one of 14 KB. Mined
/// here, on the thread that calls: one that must not wait calls it apart.
pub fn wrap(to: PublicKey, content: &str, sealer: &Keys, now: Timestamp) -> anyhow::Result<Event> {
    let rumor = EventBuilder::new(Kind::Custom(PAYMENT), content)
        .custom_created_at(now)
        .finalize_unsigned(sealer.public_key());
    let seal = GiftWrapSealBuilder::new(rumor, to)
        .finalize(sealer)
        .context("seal the payment")?;
    let keys = Keys::generate();
    let sealed = nip44::encrypt(
        keys.secret_key(),
        &to,
        seal.as_json(),
        nip44::Version::default(),
    )
    .context("gift wrap the payment")?;
    // Random, of a key of its own: up to two days early, as NIP-59 has it.
    let random = Keys::generate().secret_key().to_secret_bytes();
    let early = u64::from_le_bytes(random[..8].try_into()?) % (2 * 24 * 60 * 60);
    let at = Timestamp::from_secs(now.as_secs().saturating_sub(early));
    let unsigned = EventBuilder::new(Kind::GiftWrap, sealed)
        .tags([Tag::public_key(to), Tag::expiration(at + KEEP)])
        .custom_created_at(at)
        .finalize_unsigned(keys.public_key());
    let Ok(mined) = unsigned.mine(&SingleThreadPow, POW);
    mined.finalize(&keys).context("sign the gift wrap")
}

/// `event`, if a payment gift wrapped to `keys` and sealed by its sender,
/// not expired at `now`.
pub fn open(keys: &Keys, event: &Event, now: Timestamp) -> Option<Mail> {
    if event.kind != Kind::GiftWrap || event.content.len() > MAX_WRAP || event.is_expired_at(now) {
        return None;
    }
    let gift = UnwrappedGift::from_gift_wrap(keys, event).ok()?;
    if gift.rumor.kind != Kind::Custom(PAYMENT) {
        return None;
    }
    Some(Mail {
        id: event.id.to_hex(),
        content: gift.rumor.content,
        at: gift.rumor.created_at.as_secs(),
    })
}

/// The filter that asks a relay for the mail of mailbox `to`: up to
/// [`MAX_MAIL`] gift wraps, the newest first.
pub fn filter(to: PublicKey) -> Filter {
    Filter::new()
        .kind(Kind::GiftWrap)
        .pubkey(to)
        .limit(MAX_MAIL)
}

/// The filter that asks a relay to push the mail of mailbox `to` from now
/// on, none held already.
pub fn upcoming(to: PublicKey) -> Filter {
    filter(to).limit(0)
}

/// How far a look has paged through one relay's mail: a relay answering a
/// full page is asked the page before it, until a page is short, or
/// reaches [`LOOKED_BACK`].
pub struct Paging {
    mail: Filter,
    horizon: Timestamp,
    until: Option<Timestamp>,
    pages: usize,
    skipped: bool,
}

impl Paging {
    /// The paging through the mail of mailbox `to`, as of `now`.
    pub fn new(to: PublicKey, now: Timestamp) -> Self {
        Self {
            mail: filter(to),
            horizon: now - LOOKED_BACK,
            until: None,
            pages: 0,
            skipped: false,
        }
    }

    /// The filter of the page to ask next: `until` the oldest of the page
    /// before it, its second included, as many gift wraps may share one.
    pub fn page(&self) -> Filter {
        match self.until {
            Some(until) => self.mail.clone().until(until),
            None => self.mail.clone(),
        }
    }

    /// Takes note of the page asked, of which the relay `answered` gift
    /// wraps, `fresh` of them not read before, the oldest made at `oldest`,
    /// `elapsed` after the look began of the `timeout` it is given. Returns
    /// `None` if [`Paging::page`] is to be asked next; else the look is
    /// done, and whether the relay's mail was not read through: past
    /// [`MAX_PAGES`] or half its time, or stepping past a second holding
    /// more than a page.
    pub fn answered(
        &mut self,
        answered: usize,
        fresh: usize,
        oldest: Option<Timestamp>,
        elapsed: Duration,
        timeout: Duration,
    ) -> Option<bool> {
        self.pages += 1;
        let Some(oldest) = oldest.filter(|_| answered >= MAX_MAIL) else {
            return Some(self.skipped);
        };
        if oldest <= self.horizon {
            return Some(self.skipped);
        }
        if elapsed > timeout / 2 {
            return Some(true);
        }
        // A page of one second alone, all of it read before: the second
        // before it next, the rest of this one unread.
        self.until = Some(match fresh {
            0 => {
                self.skipped = true;
                Timestamp::from_secs(oldest.as_secs().saturating_sub(1))
            }
            _ => oldest,
        });
        (self.pages >= MAX_PAGES).then_some(true)
    }
}

/// The newest [`MAX_MAIL`] of `returned`, of [`MAX_HELD`] bytes at most:
/// anyone may gift wrap to a mailbox a payment that is never taken. One
/// forgotten is returned again only as the relays still hold it, not done
/// with.
pub fn keep_newest(returned: &mut BTreeSet<Event>) {
    // Newest first, as nostr orders events.
    let mut bytes = 0;
    let kept = returned.iter().take(MAX_MAIL).take_while(|event| {
        bytes += size(event);
        bytes <= MAX_HELD
    });
    let kept = kept.count();
    while returned.len() > kept {
        returned.pop_last();
    }
}

/// The bytes of `event`, as a relay sends it.
pub fn size(event: &Event) -> usize {
    event.as_json().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payment_wrapped_is_opened_by_its_mailbox_only() {
        let (payee, other, sealer) = (Keys::generate(), Keys::generate(), Keys::generate());
        let now = Timestamp::from_secs(1_800_000_000);
        let content = r#"{"paid":1}"#;
        let wrapped = wrap(payee.public_key(), content, &sealer, now).unwrap();
        assert_eq!(wrapped.kind, Kind::GiftWrap);
        assert!(wrapped.verify().is_ok());
        // Mined, expiring KEEP after a time up to two days early.
        assert!(wrapped.id.check_pow(POW.get()));
        let early = now.as_secs() - wrapped.created_at.as_secs();
        assert!(early < 2 * 24 * 60 * 60);
        assert_eq!(wrapped.tags.expiration(), Some(wrapped.created_at + KEEP),);
        let mail = open(&payee, &wrapped, now).unwrap();
        assert_eq!(mail.content, content);
        assert_eq!(mail.id, wrapped.id.to_hex());
        assert_eq!(mail.at, now.as_secs());
        assert!(open(&other, &wrapped, now).is_none());
        // Expired on the clock given.
        assert!(open(&payee, &wrapped, now + KEEP + KEEP).is_none());
        // Not a gift wrap, or one holding no payment.
        let plain = EventBuilder::new(Kind::TextNote, "hi")
            .finalize(&sealer)
            .unwrap();
        assert!(open(&payee, &plain, now).is_none());
    }

    #[test]
    fn the_filters_ask_for_the_gift_wraps_of_a_mailbox() {
        let to = Keys::generate().public_key();
        let all = filter(to);
        assert_eq!(all.limit, Some(MAX_MAIL));
        assert_eq!(upcoming(to).limit, Some(0));
        assert_eq!(upcoming(to).kinds, all.kinds);
        assert_eq!(upcoming(to).generic_tags, all.generic_tags);
        assert!(all.until.is_none());
    }

    #[test]
    fn a_look_pages_back_until_a_page_is_short_or_old_enough() {
        let to = Keys::generate().public_key();
        let now = Timestamp::from_secs(1_800_000_000);
        let (quick, timeout) = (Duration::ZERO, Duration::from_secs(10));
        let at = |back: u64| Some(Timestamp::from_secs(now.as_secs() - back));
        // A full page: the page before the oldest is next.
        let mut paging = Paging::new(to, now);
        assert!(paging.page().until.is_none());
        assert_eq!(paging.answered(MAX_MAIL, 9, at(100), quick, timeout), None);
        assert_eq!(paging.page().until, at(100));
        // A page of one second alone, read before: the second before it.
        assert_eq!(paging.answered(MAX_MAIL, 0, at(100), quick, timeout), None);
        assert_eq!(paging.page().until, at(101));
        // Short: done, but not read through if a second was stepped past.
        assert_eq!(paging.answered(3, 3, at(500), quick, timeout), Some(true));
        let mut paging = Paging::new(to, now);
        assert_eq!(paging.answered(3, 3, at(500), quick, timeout), Some(false));
        // Old enough: done, past half the time given: full.
        let old = LOOKED_BACK.as_secs();
        let mut paging = Paging::new(to, now);
        assert_eq!(
            paging.answered(MAX_MAIL, 9, at(old), quick, timeout),
            Some(false)
        );
        let slow = timeout / 2 + Duration::from_millis(1);
        assert_eq!(
            paging.answered(MAX_MAIL, 9, at(100), slow, timeout),
            Some(true)
        );
        // Past MAX_PAGES pages: full.
        let mut paging = Paging::new(to, now);
        for _ in 1..MAX_PAGES {
            assert_eq!(paging.answered(MAX_MAIL, 9, at(100), quick, timeout), None);
        }
        assert_eq!(
            paging.answered(MAX_MAIL, 9, at(100), quick, timeout),
            Some(true)
        );
    }
}
