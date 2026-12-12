//! What the wallet does on Nostr relays, through the browser's WebSocket
//! (relay.rs): find hubs and swap providers announced, take the payments
//! mailed to its mailbox and mail those it owes. The protocol and the bounds
//! are licash-nostr's; what is decided apart from the sockets is in found.rs
//! and mail.rs, tested natively.
//!
//! Nothing here is kept on disk but by the wallet: a payment taken is
//! recorded as received (so that it is never taken twice, whatever relay or
//! how often it is read), and one to mail as a delivery (`Wallet::due`,
//! `Wallet::mailed`), mailed again later if no relay took it.

use std::cell::{Cell, RefCell};

use futures_util::{future::join_all, stream, StreamExt};
use licash_api::{swaps, Info, Payment};
use licash_nostr::{
    announce::{self, Found, Role},
    mailbox::{self, COMMON_MAX_EVENT},
};
use licash_wallet::{bearer_drop::drop_mailbox_secret, BearerDrop, BearerNote, Error, Received};
use nostr::prelude::{Event, Keys, PublicKey, SecretKey, Timestamp};
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::{
    found::{self, MOST_ASKED},
    health::Relays,
    mail::{self, Budget, Looking, Seen, LOOK},
    operations::WebWallet,
    relay::{within, Relay},
    views::{merge_providers, Failure},
};

/// How long a service announced is given to answer for its URL.
const ANSWER: Duration = Duration::from_secs(15);

/// How long discovered providers are kept before announcements are read
/// again, or after a try that reached no relay.
const PROVIDERS_EVERY: Duration = Duration::from_secs(15 * 60);
const PROVIDERS_RETRY: Duration = Duration::from_secs(60);

/// How long what providers said of themselves is used for ranking hubs
/// before they are asked again, and how many are asked at once.
const INFOS_FRESH: Duration = Duration::from_secs(60);
const INFOS_AT_ONCE: usize = 16;

/// The bytes of announcements a look takes from a relay.
const ANNOUNCEMENTS_HELD: usize = 8 << 20;

fn now() -> Timestamp {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Timestamp::from_secs(secs)
}

/// What the worker keeps of Nostr while a wallet is open.
#[derive(Default)]
pub struct Nostr {
    /// Relays to look for announcements on besides those the hubs name: the
    /// deploy's.
    asked: RefCell<Vec<String>>,
    /// The mail dealt with, not opened again.
    seen: RefCell<Seen>,
    /// The swap providers found announced, those that answered as the key
    /// that announced them: never written to disk.
    providers: RefCell<Vec<String>>,
    providers_next: Cell<Option<Instant>>,
    /// What providers last said of themselves, when they were asked: kept to
    /// count the ways in and out of hubs, never written to disk.
    infos: RefCell<Vec<swaps::Info>>,
    infos_at: Cell<Option<Instant>>,
}

/// What mailing the payments due came to.
#[derive(Default)]
pub struct Delivered {
    pub mailed: Vec<String>,
    pub failed: Vec<(String, String)>,
}

/// The relays the hubs `wallet` trusts name for mailboxes, each once.
fn hub_relays(wallet: &WebWallet) -> Result<Vec<String>, Error> {
    let mut relays = Vec::new();
    for (_, info) in wallet.hubs()? {
        relays.extend(info.mailbox_relays(wallet.network()));
    }
    Ok(mail::usable(relays))
}

/// Refused if the swap providers `providers` say the hub at `url` showed
/// them other keysets than it shows this wallet
/// ([`licash_wallet::Witnessed::refusal`]): asked only of a hub not
/// trusted yet, each for no longer than [`ANSWER`]. None answering refuses
/// nothing.
pub async fn keysets_witnessed(
    wallet: &WebWallet,
    url: &str,
    providers: Vec<String>,
) -> Result<(), Failure> {
    if providers.is_empty() || wallet.hubs()?.iter().any(|(kept, _)| kept == url) {
        return Ok(());
    }
    let hub = wallet.hub_info(url).await?;
    let asks = providers.into_iter().map(|provider| async move {
        let info = within(ANSWER, wallet.provider_info(&provider))
            .await?
            .ok()?;
        Some((provider, info))
    });
    let said = join_all(asks).await.into_iter().flatten();
    match wallet.witnesses(&hub, said)?.refusal(url) {
        Some(refused) => Err(refused.into()),
        None => Ok(()),
    }
}

/// The events `filter` asks of the relay at `url`.
async fn ask(url: &str, filter: nostr::prelude::Filter) -> Result<Vec<Event>, String> {
    let mut relay = Relay::connect(url, LOOK, None).await?;
    Ok(relay.events(&filter, ANNOUNCEMENTS_HELD).await?.0)
}

impl Nostr {
    pub fn set_relays(&self, relays: Vec<String>) {
        *self.asked.borrow_mut() = mail::usable(relays);
    }

    /// Forget what a wallet that is closed or opened anew left.
    pub fn reset(&self) {
        *self.seen.borrow_mut() = Seen::default();
        self.providers.borrow_mut().clear();
        self.providers_next.set(None);
        self.infos.borrow_mut().clear();
        self.infos_at.set(None);
    }

    /// The swap providers found announced.
    pub fn providers(&self) -> Vec<String> {
        self.providers.borrow().clone()
    }

    /// What the providers asked last said of themselves: none if none was
    /// asked, or none answered.
    pub fn kept_infos(&self) -> Option<Vec<swaps::Info>> {
        let infos = self.infos.borrow();
        (!infos.is_empty()).then(|| infos.clone())
    }

    /// What the providers `known` and those found announced say of
    /// themselves now: as kept if asked within [`INFOS_FRESH`], else asked
    /// again, each for no longer than [`ANSWER`]. With no provider known the
    /// announcements are read first. None if no one could be asked or none
    /// answered: the ways are then unknown, not none.
    pub async fn provider_infos(
        &self,
        wallet: &WebWallet,
        known: &[String],
    ) -> Option<Vec<swaps::Info>> {
        if self
            .infos_at
            .get()
            .is_some_and(|at| at.elapsed() < INFOS_FRESH)
        {
            return Some(self.infos.borrow().clone());
        }
        if known.is_empty() && self.providers.borrow().is_empty() {
            self.refresh_providers(wallet).await;
        }
        let known: Vec<String> = known
            .iter()
            .map(|url| url.trim_end_matches('/').to_owned())
            .collect();
        let mut urls = merge_providers(&known, &self.providers());
        urls.truncate(MOST_ASKED);
        let asks = urls
            .into_iter()
            .map(|url| async move { within(ANSWER, wallet.provider_info(&url)).await?.ok() });
        let infos: Vec<swaps::Info> = stream::iter(asks)
            .buffer_unordered(INFOS_AT_ONCE)
            .filter_map(|info| async move { info })
            .collect()
            .await;
        if infos.is_empty() {
            return None;
        }
        *self.infos.borrow_mut() = infos.clone();
        self.infos_at.set(Some(Instant::now()));
        Some(infos)
    }

    /// The announcements of `role` on the relays asked, and those `more`,
    /// the hubs' and the network's defaults, newest of each key first; none
    /// if no relay answered.
    async fn announcements(
        &self,
        wallet: &WebWallet,
        role: Role,
        more: &[String],
    ) -> Option<Vec<Found>> {
        let network = wallet.network().name();
        let mut asked = self.asked.borrow().clone();
        asked.extend(more.iter().cloned());
        let relays = mail::announcing_relays(network, &asked, &hub_relays(wallet).ok()?);
        if relays.is_empty() {
            return None;
        }
        let looks = relays.iter().map(|url| ask(url, announce::filter(role)));
        let answers: Vec<_> = join_all(looks).await.into_iter().flatten().collect();
        if answers.is_empty() {
            return None;
        }
        let events: Vec<Event> = answers.into_iter().flatten().collect();
        Some(found::announced(&events, role, network, now()))
    }

    /// The hubs announced on Nostr that answer as the key that announced
    /// them, on the relays `more` too: each with its URL and what its
    /// announcement names it.
    pub async fn hubs(
        &self,
        wallet: &WebWallet,
        more: &[String],
    ) -> Vec<(Option<String>, String, Info)> {
        let Some(announced) = self.announcements(wallet, Role::Hub, more).await else {
            return Vec::new();
        };
        let answers = found::answering(
            announced,
            |url| async move { within(ANSWER, wallet.hub_info(&url)).await?.ok() },
            |info: &Info| info.nostr.as_deref(),
        )
        .await;
        answers
            .into_iter()
            .map(|(service, url, info)| (service.announcement.name, url, info))
            .collect()
    }

    /// The bridges announced on Nostr that keep an account for anyone and
    /// answer as the key that announced them, on the relays `more` too: each
    /// with its announcement, the URL that answered and what it says of
    /// itself. Those already added are not found again, nor those of plain
    /// HTTP across a network ([`crate::bridges::askable`]).
    pub async fn bridges(
        &self,
        wallet: &WebWallet,
        more: &[String],
    ) -> Result<Vec<(Found, String, licash_api::bridge::Info)>, Failure> {
        let Some(announced) = self.announcements(wallet, Role::Bridge, more).await else {
            return Ok(Vec::new());
        };
        let asked = crate::bridges::askable(wallet, announced)?;
        Ok(found::answering(
            asked,
            |url| async move { within(ANSWER, wallet.bridge_info(&url)).await?.ok() },
            |info: &licash_api::bridge::Info| Some(info.nostr.as_str()),
        )
        .await)
    }

    /// Read the swap providers announced again if it is time. The providers
    /// found are kept in memory only.
    pub async fn refresh_providers(&self, wallet: &WebWallet) {
        if self
            .providers_next
            .get()
            .is_some_and(|next| Instant::now() < next)
        {
            return;
        }
        let Some(announced) = self.announcements(wallet, Role::Swaps, &[]).await else {
            self.providers_next
                .set(Some(Instant::now() + PROVIDERS_RETRY));
            return;
        };
        self.providers_next
            .set(Some(Instant::now() + PROVIDERS_EVERY));
        let answers = found::answering(
            announced,
            |url| async move { within(ANSWER, wallet.provider_info(&url)).await?.ok() },
            |info: &swaps::Info| info.nostr.as_deref(),
        )
        .await;
        *self.providers.borrow_mut() = answers
            .into_iter()
            .map(|(_, url, _)| url.trim_end_matches('/').to_owned())
            .collect();
    }

    /// The payments in the wallet's mailbox on the relays its hubs name,
    /// taken as `Wallet::collect` takes them, each once, whatever relays hold
    /// them: those taken, what went wrong that the person must know, and how
    /// the relays answered (`None` if the wallet has none to look in). A relay
    /// not answering is not a problem: it is said by the connections.
    pub async fn collect_mail(
        &self,
        wallet: &WebWallet,
    ) -> (Vec<Received>, Vec<String>, Option<Relays>) {
        let relays = match hub_relays(wallet) {
            Ok(relays) => relays,
            Err(error) => return (Vec::new(), vec![error.to_string()], None),
        };
        if relays.is_empty() {
            return (Vec::new(), Vec::new(), None);
        }
        let Ok(secret) = SecretKey::from_slice(&wallet.mailbox_secret()) else {
            return (Vec::new(), vec!["no mailbox key".into()], None);
        };
        let keys = Keys::new(secret);
        let (budget, at) = (Budget::usual(), now());
        let looks = relays
            .iter()
            .map(|url| look(url, &keys, at, budget.clone()));
        let mut events = std::collections::BTreeSet::new();
        let asked = Instant::now();
        let looked = join_all(looks).await;
        let took = u64::try_from(asked.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut answers = Vec::new();
        for looked in looked {
            match looked {
                Ok((found, full)) => {
                    events.extend(found);
                    answers.push(Some(full));
                }
                Err(_) => answers.push(None),
            }
        }
        let standing = Relays::of(answers, took);
        let problems = Vec::new();
        if !standing.answered {
            return (Vec::new(), problems, Some(standing));
        }
        let mail = mail::payments(events, &keys, &mut self.seen.borrow_mut(), at);
        let mut received = Vec::new();
        for mail in mail {
            let Ok(id) = nostr::prelude::EventId::from_hex(&mail.id) else {
                continue;
            };
            let Ok(payment) = serde_json::from_str::<Payment>(&mail.content) else {
                self.seen.borrow_mut().insert(id);
                continue;
            };
            match wallet.collect(&payment) {
                Ok(Some(one)) => {
                    self.seen.borrow_mut().insert(id);
                    received.push(one);
                }
                // Less than the least taken, or taken before.
                Ok(None) | Err(Error::AlreadyReceived) => self.seen.borrow_mut().insert(id),
                // Perhaps once its hub is trusted: looked at again.
                Err(_) => {}
            }
        }
        (received, problems, Some(standing))
    }
}

/// All of the mail of `keys` the relay at `url` holds, as a look reads it, and
/// whether it holds more than that.
async fn look(
    url: &str,
    keys: &Keys,
    at: Timestamp,
    budget: Budget,
) -> Result<(std::collections::BTreeSet<Event>, bool), String> {
    let mut relay = Relay::connect(url, LOOK, Some(keys.clone())).await?;
    let mut looking = Looking::new(keys.public_key(), at, budget.clone());
    loop {
        let (page, _) = relay.events(&looking.page(), budget.left()).await?;
        if let Some(full) = looking.answered(page, relay.elapsed(), relay.timeout()) {
            return Ok((looking.into_events(), full));
        }
    }
}

/// The mailbox relays the hub of `note` names that this page reaches.
pub fn drop_relays(wallet: &WebWallet, note: &BearerNote) -> Result<Vec<String>, Failure> {
    let mut urls = wallet.hub_urls(&note.url())?;
    urls.push(note.url());
    let mut relays = Vec::new();
    for (url, info) in wallet.hubs()? {
        if urls.iter().any(|known| known.trim_end_matches('/') == url) {
            relays.extend(info.mailbox_relays(wallet.network()));
        }
    }
    Ok(mail::usable(relays))
}

/// Leave `note` encrypted for its drop mailbox on `relays`: the relays that
/// took it, and why none did if none did. The relays see a gift wrap to a
/// one-off key, sealed by another, never the note or its code.
pub async fn leave_drop(note: &BearerNote, relays: &[String]) -> Result<Vec<String>, Failure> {
    let to = mailbox::drop_keys(&drop_mailbox_secret(note)).map_err(Failure::failed)?;
    let wrapped = mailbox::wrap_drop(to.public_key(), &note.to_string(), &Keys::generate(), now())
        .map_err(|e| Failure::failed(format!("{e:#}")))?;
    let sends = relays.iter().map(|url| {
        let wrapped = &wrapped;
        async move {
            Relay::connect(url, LOOK, None)
                .await?
                .publish(wrapped)
                .await
        }
    });
    let results = join_all(sends).await;
    let took: Vec<String> = relays
        .iter()
        .zip(&results)
        .filter(|(_, result)| result.is_ok())
        .map(|(url, _)| url.clone())
        .collect();
    if !took.is_empty() {
        return Ok(took);
    }
    let size = mailbox::size(&wrapped);
    Err(Failure::unavailable(if size > COMMON_MAX_EVENT {
        mailbox::too_large(size)
    } else {
        results
            .into_iter()
            .find_map(Result::err)
            .unwrap_or_else(|| "no relay took the bearer note".into())
    }))
}

/// What the bearer drops `drop` names hold on `relays`, newest first, each
/// once: asked as the drop's key, one answer of each relay. Unavailable if no
/// relay answered.
pub async fn read_drop(drop: &BearerDrop, relays: &[String]) -> Result<Vec<String>, Failure> {
    let keys = mailbox::drop_keys(&drop.mailbox_secret()).map_err(Failure::failed)?;
    let filter = mailbox::drop_filter(keys.public_key());
    let looks = relays.iter().map(|url| {
        let (keys, filter) = (keys.clone(), &filter);
        async move {
            let mut relay = Relay::connect(url, LOOK, Some(keys)).await?;
            Ok::<_, String>(
                relay
                    .events(filter, mailbox::MAX_DROPS * COMMON_MAX_EVENT)
                    .await?
                    .0,
            )
        }
    });
    let answers: Vec<Vec<Event>> = join_all(looks).await.into_iter().flatten().collect();
    if answers.is_empty() {
        return Err(Failure::unavailable("no relay of this code answered"));
    }
    Ok(mail::drops(answers.into_iter().flatten(), &keys, now()))
}

/// Mail the payments `wallet` has due to their payees' mailboxes, on the
/// relays their hubs name, and record how it went: a payment that no relay
/// took is mailed again later.
pub async fn deliver(wallet: &WebWallet) -> Result<Delivered, Error> {
    let mut delivered = Delivered::default();
    for due in wallet.due().await? {
        let outcome = mail_one(&due).await;
        wallet.mailed(&due.id, outcome.clone())?;
        match outcome {
            Ok(_) => delivered.mailed.push(due.id),
            Err(why) => delivered.failed.push((due.id, why)),
        }
    }
    Ok(delivered)
}

/// How many relays took the payment of `due`; an error says why none did.
async fn mail_one(due: &licash_wallet::Due) -> Result<usize, String> {
    let to = PublicKey::from_slice(&due.mailbox).map_err(|e| e.to_string())?;
    let content = serde_json::to_string(&due.payment).map_err(|e| e.to_string())?;
    // Mined here, 12 bits: a moment.
    let wrapped =
        mailbox::wrap(to, &content, &Keys::generate(), now()).map_err(|e| format!("{e:#}"))?;
    let relays = mail::usable(due.relays.clone());
    if relays.is_empty() {
        return Err("its hub names no mailbox relay this page reaches".into());
    }
    let sends = relays.iter().map(|url| {
        let wrapped = &wrapped;
        async move {
            Relay::connect(url, LOOK, None)
                .await?
                .publish(wrapped)
                .await
        }
    });
    let results = join_all(sends).await;
    let taken = results.iter().filter(|r| r.is_ok()).count();
    if taken > 0 {
        return Ok(taken);
    }
    let size = mailbox::size(&wrapped);
    Err(if size > COMMON_MAX_EVENT {
        mailbox::too_large(size)
    } else {
        results
            .into_iter()
            .find_map(Result::err)
            .unwrap_or_else(|| "no relay took the payment".into())
    })
}
