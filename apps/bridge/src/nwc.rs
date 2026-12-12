//! The bridge's Nostr Wallet Connect service (NIP-47): requests of kind
//! 23194 from its connections' keys, answered in kind 23195, encrypted as
//! they came, NIP-44 v2 or NIP-04. Its kind 13194 info event names the
//! methods it serves and both ciphers.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use licash_api::bridge::{Direction, State};
use licash_wallet::Transport;
use nostr::nips::nip47::{
    ErrorCode, GetBalanceResponse, GetInfoResponse, ListTransactionsRequest, LookupInvoiceRequest,
    LookupInvoiceResponse, MakeInvoiceRequest, MakeInvoiceResponse, Method, NIP47Error,
    Nip47Ciphers, PayInvoiceRequest, PayInvoiceResponse, Request, RequestParams, Response,
    ResponseResult, TransactionState, TransactionType,
};
use nostr::prelude::{Event, EventBuilder, EventId, Filter, FinalizeEvent, Kind, Tag, Timestamp};
use nostr_sdk::prelude::{Client, ClientNotification, StreamExt};
use tokio::sync::Semaphore;

use crate::{store::Link, Bridge, Error};

/// The methods served, as the info event names them.
pub const METHODS: [Method; 6] = [
    Method::PayInvoice,
    Method::MakeInvoice,
    Method::LookupInvoice,
    Method::ListTransactions,
    Method::GetBalance,
    Method::GetInfo,
];

/// The most requests remembered as answered, against one sent twice: past
/// it, those of live connections are not answered until older ones are
/// past [`MAX_AGE`], rather than forgotten while they could be replayed.
const REMEMBERED: usize = 65_536;

/// The most requests of one account's connections remembered at once,
/// about 3 a second for [`MAX_AGE`]: past it, that account's are not
/// answered until older ones are past their age, so that one account's
/// flood does not fill [`REMEMBERED`] for every other's.
const SHARE: usize = 1_024;

/// The most requests answered at once: those of live connections, and,
/// apart, those of keys no connection is of, which are answered only that
/// they are not, so that strangers never hold up a connection's answers.
/// Past them, a request is not answered.
const ANSWERING: usize = 64;
const ANSWERING_STRANGERS: usize = 8;

/// The most requests of one account's connections answered at once, of
/// [`ANSWERING`]: past them, its request is not answered, so that one
/// account's slow requests (payments waiting on their route) do not hold
/// every place.
const ANSWERING_ONE: usize = 8;

/// How many requests of each account are being answered now.
#[derive(Default)]
struct Busy(Mutex<HashMap<i64, usize>>);

/// The places a request holds while it is answered: one of [`ANSWERING`]
/// and one of [`ANSWERING_ONE`] of its account, given back once dropped
/// or [`Places::release`]d. A request answered by [`answer`] holds none.
#[derive(Default)]
struct Places(Option<(tokio::sync::OwnedSemaphorePermit, Option<Taken>)>);

impl Places {
    /// Give the places back, for a request that goes on waiting on
    /// something that holds up no other: a payment under way.
    fn release(&mut self) {
        self.0 = None;
    }
}

/// A place taken by a request of `account` ([`Busy::take`]), given back
/// once dropped.
struct Taken {
    busy: Arc<Busy>,
    account: i64,
}

impl Busy {
    /// A place for a request of `account`, unless [`ANSWERING_ONE`] of its
    /// are being answered.
    fn take(self: &Arc<Self>, account: i64) -> Option<Taken> {
        let mut busy = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = busy.entry(account).or_default();
        if *count >= ANSWERING_ONE {
            return None;
        }
        *count += 1;
        Some(Taken {
            busy: self.clone(),
            account,
        })
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut busy = (self.busy.0.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = busy.get_mut(&self.account) {
            *count -= 1;
            if *count == 0 {
                busy.remove(&self.account);
            }
        }
    }
}

/// The longest description `make_invoice` takes, in bytes: it is kept with
/// its invoice, and listed with the account's transactions.
pub const MAX_DESCRIPTION: usize = 1_024;

/// How much a request's time may be ahead of the bridge's, in seconds.
const AHEAD: u64 = 300;

/// How much a request's time may be behind the bridge's, in seconds: one
/// older is not answered, so that what it asked is remembered only so long.
const MAX_AGE: u64 = 300;

fn code(e: &Error) -> ErrorCode {
    match e {
        Error::Invalid(_) => ErrorCode::Other,
        Error::Unauthorized(_) => ErrorCode::Unauthorized,
        Error::Restricted(_) | Error::Frozen => ErrorCode::Restricted,
        Error::Insufficient(_) => ErrorCode::InsufficientBalance,
        Error::Quota(_) => ErrorCode::QuotaExceeded,
        Error::NotFound(_) => ErrorCode::NotFound,
        Error::Failed(_) => ErrorCode::PaymentFailed,
        Error::Pending(_) => ErrorCode::Other,
        Error::Unavailable(_) => ErrorCode::Internal,
    }
}

/// What NIP-47 calls a network.
fn network(name: &str) -> &'static str {
    match name {
        "bitcoin" => "mainnet",
        "regtest" => "regtest",
        _ => "signet",
    }
}

/// The cipher a request came in: NIP-44 v2 if it says so, else NIP-04.
fn cipher_of(event: &Event) -> Nip47Ciphers {
    let nip44 = event.tags.iter().any(|tag| {
        let parts = tag.as_slice();
        parts.first().is_some_and(|k| k == "encryption")
            && parts
                .get(1)
                .is_some_and(|v| v.split_whitespace().any(|c| c == "nip44_v2"))
    });
    if nip44 {
        Nip47Ciphers::NIP44V2
    } else {
        Nip47Ciphers::NIP04
    }
}

/// The info event: the methods served and the ciphers taken.
pub fn info_event<T: Transport>(bridge: &Bridge<T>) -> anyhow::Result<Event> {
    let methods: Vec<String> = METHODS.iter().map(|m| m.to_string()).collect();
    Ok(
        EventBuilder::new(Kind::WalletConnectInfo, methods.join(" "))
            .tag(Tag::custom("encryption", ["nip44_v2 nip04"]))
            .finalize(bridge.keys())?,
    )
}

/// Whether `event` is a request to this bridge, signed, of a time within
/// [`MAX_AGE`] behind `now` and [`AHEAD`] of it, and not expired.
fn addressed<T: Transport>(bridge: &Bridge<T>, event: &Event, now: Timestamp) -> bool {
    let me = bridge.keys().public_key();
    event.kind == Kind::WalletConnectRequest
        && event.tags.public_keys().any(|p| p == me)
        && event.created_at <= now + AHEAD
        && event.created_at + MAX_AGE >= now
        && !event.is_expired_at(now)
        && event.verify().is_ok()
}

/// The answer to `event`, a request, if it is one to this bridge
/// (`addressed`): signed by it, encrypted to its client as it came.
pub async fn answer<T: Transport>(bridge: &Bridge<T>, event: &Event) -> Option<Event> {
    if !addressed(bridge, event, Timestamp::now()) {
        return None;
    }
    reply(bridge, event, &mut Places::default()).await
}

/// The answer to `event`, a request [`addressed`] to this bridge, holding
/// `places` while it is made, or not past what releases them.
async fn reply<T: Transport>(
    bridge: &Bridge<T>,
    event: &Event,
    places: &mut Places,
) -> Option<Event> {
    let cipher = cipher_of(event);
    let secret = bridge.keys().secret_key();
    let request = cipher
        .decrypt(secret, &event.pubkey, &event.content)
        .ok()
        .and_then(|plain| Request::from_json(plain).ok());
    let response = match request {
        Some(request) => respond(bridge, &event.pubkey.to_bytes(), request, places).await,
        // Not a request read as one: not answered as one.
        None => return None,
    };
    let content = cipher
        .encrypt(secret, &event.pubkey, &response.as_json())
        .ok()?;
    let mut builder = EventBuilder::new(Kind::WalletConnectResponse, content)
        .tag(Tag::public_key(event.pubkey))
        .tag(Tag::event(event.id));
    if cipher == Nip47Ciphers::NIP44V2 {
        builder = builder.tag(Tag::custom("encryption", ["nip44_v2"]));
    }
    builder.finalize(bridge.keys()).ok()
}

async fn respond<T: Transport>(
    bridge: &Bridge<T>,
    client: &[u8; 32],
    request: Request,
    places: &mut Places,
) -> Response {
    let method = request.method.clone();
    let answered = match bridge.link(client) {
        Ok(link) => serve(bridge, &link, request.params, places).await,
        Err(e) => Err(e),
    };
    match answered {
        Ok(result) => Response {
            result_type: method,
            error: None,
            result: Some(result),
        },
        Err(e) => {
            tracing::debug!(%method, "refused: {e}");
            Response {
                result_type: method,
                error: Some(NIP47Error {
                    code: code(&e),
                    message: e.to_string(),
                }),
                result: None,
            }
        }
    }
}

fn hash_of(hex: &str) -> Result<[u8; 32], Error> {
    let mut hash = [0; 32];
    hex::decode_to_slice(hex, &mut hash)
        .map_err(|_| Error::Invalid("a payment hash of 32 bytes in hex".into()))?;
    Ok(hash)
}

async fn serve<T: Transport>(
    bridge: &Bridge<T>,
    link: &Link,
    params: RequestParams,
    places: &mut Places,
) -> Result<ResponseResult, Error> {
    match params {
        RequestParams::GetInfo => {
            let mut methods = vec![
                Method::GetInfo,
                Method::LookupInvoice,
                Method::ListTransactions,
            ];
            if link.pay {
                methods.push(Method::GetBalance);
                methods.push(Method::PayInvoice);
            }
            if link.receive {
                methods.push(Method::MakeInvoice);
            }
            Ok(ResponseResult::GetInfo(GetInfoResponse {
                alias: bridge.config().name.clone(),
                color: None,
                pubkey: None,
                network: Some(network(&bridge.wallet().network().to_string()).into()),
                block_height: None,
                block_hash: None,
                methods,
                notifications: Vec::new(),
            }))
        }
        RequestParams::GetBalance => Ok(ResponseResult::GetBalance(GetBalanceResponse {
            balance: bridge.spendable_by(link)?,
        })),
        RequestParams::PayInvoice(PayInvoiceRequest {
            invoice, amount, ..
        }) => {
            let asks = crate::decode(&invoice)?.amount_milli_satoshis();
            if amount.is_some_and(|amount| Some(amount) != asks) {
                return Err(Error::Invalid(
                    "an amount for an invoice that asks another, or none".into(),
                ));
            }
            let mut paid = bridge.pay(crate::Payer::Link(link), &invoice, None).await?;
            if paid.state == State::Pending {
                // Waited for apart from the places, which a payment on its
                // route would hold for minutes, against the account's other
                // requests; its own count bounds the waiting instead, past
                // which the payment is answered as under way at once.
                places.release();
                if let Some(_waiting) = bridge.answering().waiting(link.account) {
                    paid = bridge.wait(paid, crate::NWC_PAY_WAIT).await?;
                }
            }
            match paid.state {
                State::Settled => Ok(ResponseResult::PayInvoice(PayInvoiceResponse {
                    preimage: hex::encode(paid.preimage.unwrap_or_default()),
                    fees_paid: Some(paid.fee()),
                })),
                State::Pending => Err(Error::Pending(
                    "not paid yet: ask with lookup_invoice later".into(),
                )),
                _ => Err(Error::Failed(
                    paid.failure.unwrap_or_else(|| "not paid".into()),
                )),
            }
        }
        RequestParams::MakeInvoice(MakeInvoiceRequest {
            amount,
            description,
            description_hash,
            ..
        }) => {
            let description_hash = description_hash
                .filter(|h| !h.is_empty())
                .map(|h| hash_of(&h))
                .transpose()?;
            let description = description.filter(|d| !d.is_empty());
            if description
                .as_ref()
                .is_some_and(|d| d.len() > MAX_DESCRIPTION)
            {
                return Err(Error::Invalid(format!(
                    "a description of at most {MAX_DESCRIPTION} bytes"
                )));
            }
            let receipt = bridge
                .receive(
                    link.account,
                    Some(link),
                    false,
                    amount,
                    description.as_deref(),
                    description_hash,
                    None,
                )
                .await?;
            Ok(ResponseResult::MakeInvoice(MakeInvoiceResponse {
                invoice: receipt.invoice,
                payment_hash: Some(hex::encode(receipt.hash)),
                description: receipt.description,
                description_hash: receipt.description_hash.map(hex::encode),
                preimage: None,
                amount: Some(receipt.amount),
                created_at: Some(Timestamp::from_secs(receipt.created_at as u64)),
                expires_at: Some(Timestamp::from_secs(receipt.expires_at as u64)),
            }))
        }
        RequestParams::LookupInvoice(LookupInvoiceRequest {
            payment_hash,
            invoice,
        }) => {
            let hash = match (payment_hash, invoice) {
                (Some(hash), _) => hash_of(&hash)?,
                (None, Some(invoice)) => *crate::decode(&invoice)?.payment_hash().as_ref(),
                (None, None) => return Err(Error::Invalid("a payment hash or an invoice".into())),
            };
            let activity = bridge.lookup(link, &hash)?;
            Ok(ResponseResult::LookupInvoice(lookup(activity)))
        }
        RequestParams::ListTransactions(ListTransactionsRequest {
            from,
            until,
            limit,
            offset,
            unpaid,
            transaction_type,
        }) => {
            let all = bridge.activity_by(link)?;
            let listed = all
                .into_iter()
                .filter(|a| from.is_none_or(|from| a.created_at as u64 >= from.as_secs()))
                .filter(|a| until.is_none_or(|until| a.created_at as u64 <= until.as_secs()))
                .filter(|a| unpaid.unwrap_or(false) || a.state == State::Settled)
                .filter(|a| match transaction_type {
                    Some(TransactionType::Incoming) => a.direction == Direction::Incoming,
                    Some(TransactionType::Outgoing) => a.direction == Direction::Outgoing,
                    None => true,
                })
                .skip(offset.unwrap_or(0) as usize)
                .take(limit.unwrap_or(u64::MAX) as usize)
                .map(lookup)
                .collect();
            Ok(ResponseResult::ListTransactions(listed))
        }
        _ => Err(Error::Restricted(
            "a method this bridge does not serve".into(),
        )),
    }
}

fn lookup(a: licash_api::bridge::Activity) -> LookupInvoiceResponse {
    let invoice = crate::decode(&a.invoice).ok();
    LookupInvoiceResponse {
        transaction_type: Some(match a.direction {
            Direction::Incoming => TransactionType::Incoming,
            Direction::Outgoing => TransactionType::Outgoing,
        }),
        state: Some(match a.state {
            State::Pending => TransactionState::Pending,
            State::Settled => TransactionState::Settled,
            State::Failed => TransactionState::Failed,
            State::Expired => TransactionState::Expired,
        }),
        description_hash: invoice.as_ref().and_then(|i| match i.description() {
            lightning_invoice::Bolt11InvoiceDescriptionRef::Hash(h) => Some(h.0.to_string()),
            lightning_invoice::Bolt11InvoiceDescriptionRef::Direct(_) => None,
        }),
        expires_at: invoice.as_ref().map(|i| {
            Timestamp::from_secs(i.duration_since_epoch().as_secs() + i.expiry_time().as_secs())
        }),
        invoice: Some(a.invoice),
        description: a.description,
        preimage: a.preimage,
        payment_hash: a.hash,
        amount: a.amount,
        fees_paid: match a.direction {
            Direction::Outgoing => a.fee,
            Direction::Incoming => 0,
        },
        created_at: Timestamp::from_secs(a.created_at as u64),
        settled_at: a.settled_at.map(|at| Timestamp::from_secs(at as u64)),
        metadata: None,
    }
}

/// The requests of live connections answered lately, by id, with the
/// account they are of: each until it is past [`MAX_AGE`], and so not
/// answered again anyway.
#[derive(Default)]
struct Answered {
    ids: HashMap<EventId, i64>,
    by_time: BTreeSet<(Timestamp, EventId)>,
    /// How many of `ids` each account's are.
    of: HashMap<i64, usize>,
}

/// The requests answered since the bridge was opened, kept across
/// restarts of [`run`] while it is: none made before then is answered, as
/// a process before may have answered it, remembering so alone.
pub(crate) struct Answering {
    since: Timestamp,
    answered: Mutex<Answered>,
    /// The payments each account's requests wait on, apart from the
    /// places of [`ANSWERING`].
    waiting: Arc<Busy>,
}

impl Answering {
    pub(crate) fn new() -> Self {
        Self {
            since: Timestamp::now(),
            answered: Mutex::default(),
            waiting: Arc::default(),
        }
    }

    /// A place to wait on a payment for a request of `account`, unless
    /// [`ANSWERING_ONE`] of its are waiting on one.
    fn waiting(&self, account: i64) -> Option<Taken> {
        self.waiting.take(account)
    }

    /// Note the request `id` of `created_at` answered `now`, of a live
    /// connection of `account` if any: only those are remembered, as
    /// another's is refused anyway.
    fn admit(
        &self,
        id: EventId,
        created_at: Timestamp,
        now: Timestamp,
        account: Option<i64>,
    ) -> Admission {
        if created_at < self.since {
            return Admission::Before;
        }
        let Some(account) = account else {
            return Admission::First;
        };
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        answered.admit(id, account, created_at, now)
    }
}

/// Whether to answer a request.
#[derive(Debug, PartialEq, Eq)]
enum Admission {
    First,
    /// Made before the bridge was opened.
    Before,
    /// Answered already.
    Again,
    /// [`REMEMBERED`] are kept: not answered, rather than one forgotten.
    Full,
    /// [`SHARE`] of its account's are kept: not answered, as above.
    Busy,
}

impl Answered {
    /// Note the request `id` of `account`'s, of `created_at`, answered
    /// `now`.
    fn admit(
        &mut self,
        id: EventId,
        account: i64,
        created_at: Timestamp,
        now: Timestamp,
    ) -> Admission {
        while let Some(&(at, old)) = self.by_time.first() {
            if at + MAX_AGE >= now {
                break;
            }
            self.by_time.pop_first();
            if let Some(of) = self.ids.remove(&old) {
                if let Some(count) = self.of.get_mut(&of) {
                    *count -= 1;
                    if *count == 0 {
                        self.of.remove(&of);
                    }
                }
            }
        }
        if self.ids.contains_key(&id) {
            return Admission::Again;
        }
        if self.ids.len() >= REMEMBERED {
            return Admission::Full;
        }
        let count = self.of.entry(account).or_default();
        if *count >= SHARE {
            return Admission::Busy;
        }
        *count += 1;
        self.ids.insert(id, account);
        self.by_time.insert((created_at, id));
        Admission::First
    }
}

/// Serve NWC requests on the bridge's relays, for good: its info event
/// published, each request answered as it comes, alongside. Zap receipts
/// are published to the relays their payers name through `zaps`, such as
/// the operator's proxy, so that those relays learn nothing of the
/// bridge's own address.
pub async fn run<T: Transport + 'static>(
    bridge: Arc<Bridge<T>>,
    zaps: licash_nostr::Route,
) -> anyhow::Result<()> {
    let relays = &bridge.config().relays;
    anyhow::ensure!(!relays.is_empty(), "no Nostr relay to serve NWC on");
    let client = Client::builder().build();
    for relay in relays {
        client.add_relay(relay.as_str()).await?;
    }
    client.connect().and_wait(Duration::from_secs(10)).await;
    let info = info_event(&bridge)?;
    if let Err(e) = client.send_event(&info).await {
        tracing::warn!("publishing the NWC info event: {e}");
    }
    let me = bridge.keys().public_key();
    // What comes from now on: a request older than a restart was given
    // up by its client.
    let filter = Filter::new()
        .kind(Kind::WalletConnectRequest)
        .pubkey(me)
        .since(Timestamp::now() - 60);
    let mut notifications = client.notifications();
    client.subscribe(filter).await?;
    tracing::info!(nostr = %me.to_hex(), relays = relays.len(), "serving NWC");
    let publishing = Arc::new(Mutex::new(HashSet::new()));
    let answering = Arc::new(Semaphore::new(ANSWERING));
    let strangers = Arc::new(Semaphore::new(ANSWERING_STRANGERS));
    let busy = Arc::new(Busy::default());
    let mut published = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        let notification = tokio::select! {
            notification = notifications.next() => match notification {
                Some(notification) => notification,
                None => break,
            },
            _ = tick.tick() => {
                publish_zaps(&bridge, &publishing, &zaps);
                // Some relays drop replaceable events in time: published
                // again.
                if published.elapsed() > Duration::from_secs(3600) {
                    published = tokio::time::Instant::now();
                    let client = client.clone();
                    let info = info.clone();
                    tokio::spawn(async move { client.send_event(&info).await });
                }
                continue;
            }
        };
        let ClientNotification::Event { event, .. } = notification else {
            continue;
        };
        let now = Timestamp::now();
        if !addressed(&bridge, &event, now) {
            continue;
        }
        let account = bridge
            .link(&event.pubkey.to_bytes())
            .ok()
            .map(|l| l.account);
        let slots = if account.is_some() {
            &answering
        } else {
            &strangers
        };
        let taken = match account {
            Some(account) => match busy.take(account) {
                Some(taken) => Some(taken),
                None => {
                    tracing::debug!(
                        account,
                        "{ANSWERING_ONE} NWC requests of an account answered at once: one not answered"
                    );
                    continue;
                }
            },
            None => None,
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            tracing::debug!(?account, "NWC requests answered at once: one not answered");
            continue;
        };
        match (bridge.answering()).admit(event.id, event.created_at, now, account) {
            Admission::First => {}
            Admission::Again => continue,
            Admission::Before => {
                tracing::debug!(id = %event.id, "an NWC request made before the bridge was opened");
                continue;
            }
            Admission::Full => {
                tracing::warn!("{REMEMBERED} NWC requests answered lately: one not answered");
                continue;
            }
            Admission::Busy => {
                tracing::debug!(
                    ?account,
                    "{SHARE} NWC requests of an account answered lately: one not answered"
                );
                continue;
            }
        }
        let (bridge, client) = (bridge.clone(), client.clone());
        tokio::spawn(async move {
            let mut places = Places(Some((slot, taken)));
            if let Some(response) = reply(&bridge, &event, &mut places).await {
                if let Err(e) = client.send_event(&response).await {
                    tracing::warn!("answering an NWC request: {e}");
                }
            }
        });
    }
    anyhow::bail!("the Nostr relays' notifications ended")
}

/// Publish the zap receipts due, each once at a time, alongside: given up
/// on a day after its zap was paid.
fn publish_zaps<T: Transport + 'static>(
    bridge: &Arc<Bridge<T>>,
    publishing: &Arc<Mutex<HashSet<[u8; 32]>>>,
    route: &licash_nostr::Route,
) {
    let receipts = match bridge.zap_receipts() {
        Ok(receipts) => receipts,
        Err(e) => {
            tracing::warn!("zap receipts: {e}");
            return;
        }
    };
    for zap in receipts {
        let first = publishing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(zap.hash);
        if !first {
            continue;
        }
        let (bridge, publishing, route) = (bridge.clone(), publishing.clone(), route.clone());
        tokio::spawn(async move {
            let sent = publish(&zap, &route).await;
            let stale = licash_store::now() - zap.settled_at > 86_400;
            if sent || stale {
                if !sent {
                    tracing::warn!(hash = %hex::encode(zap.hash), "a zap receipt given up on");
                }
                if let Err(e) = bridge.zap_published(&zap.hash) {
                    tracing::warn!("a zap receipt published: {e}");
                }
            }
            publishing
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&zap.hash);
        });
    }
}

/// Whether a relay of those `zap` names took it, reached through `route`.
async fn publish(zap: &crate::lnurl::ZapReceipt, route: &licash_nostr::Route) -> bool {
    let client = route.builder().build();
    for relay in &zap.relays {
        if let Err(e) = client.add_relay(relay.as_str()).await {
            tracing::debug!(%relay, "a zap receipt's relay: {e}");
        }
    }
    client.connect().and_wait(Duration::from_secs(5)).await;
    let sent = client.send_event(&zap.event).await;
    client.disconnect().await;
    match sent {
        Ok(output) => !output.success.is_empty(),
        Err(e) => {
            tracing::debug!("publishing a zap receipt: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> EventId {
        EventId::from_byte_array([n; 32])
    }

    /// One account's requests take at most [`ANSWERING_ONE`] places at
    /// once, each given back once answered; another account's are apart.
    #[test]
    fn an_account_answers_so_many_requests_at_once() {
        let busy = Arc::new(Busy::default());
        let mut taken: Vec<Taken> = (0..ANSWERING_ONE)
            .map(|_| busy.take(1).expect("a place"))
            .collect();
        assert!(busy.take(1).is_none());
        let other = busy.take(2).expect("another account's place");
        taken.pop();
        let again = busy.take(1).expect("a place given back");
        assert!(busy.take(1).is_none());
        drop((taken, again, other));
        assert!(busy.0.lock().unwrap().is_empty());
    }

    /// A request that goes on waiting on a payment gives both its places
    /// back, to its account's other requests and everyone's; the waiting
    /// has its own count of [`ANSWERING_ONE`] per account.
    #[test]
    fn a_request_waiting_on_a_payment_gives_its_places_back() {
        let busy = Arc::new(Busy::default());
        let answering = Arc::new(Semaphore::new(1));
        let mut places = Places(Some((
            answering.clone().try_acquire_owned().unwrap(),
            busy.take(1),
        )));
        assert!(answering.clone().try_acquire_owned().is_err());
        places.release();
        assert!(answering.try_acquire_owned().is_ok());
        assert!(busy.0.lock().unwrap().is_empty());

        let answering = Answering::new();
        let waiting: Vec<Taken> = (0..ANSWERING_ONE)
            .map(|_| answering.waiting(1).expect("a place"))
            .collect();
        assert!(answering.waiting(1).is_none());
        assert!(answering.waiting(2).is_some());
        drop(waiting);
        assert!(answering.waiting(1).is_some());
    }

    /// A request is answered once while it may be answered at all, and
    /// past the most remembered none is forgotten: more wait until older
    /// ones are past their age.
    #[test]
    fn a_request_is_answered_once_within_its_age() {
        let mut answered = Answered::default();
        let (at, now) = (Timestamp::from_secs(10_000), Timestamp::from_secs(10_100));
        assert_eq!(answered.admit(id(1), 1, at, now), Admission::First);
        assert_eq!(answered.admit(id(1), 1, at, now), Admission::Again);
        // Kept as long as it is not too old to be answered.
        let last = at + MAX_AGE;
        assert_eq!(answered.admit(id(1), 1, at, last), Admission::Again);
        // Ahead of the bridge's clock: kept until past its own age.
        let ahead = now + AHEAD;
        assert_eq!(answered.admit(id(2), 1, ahead, now), Admission::First);
        // Past its age, let go: it is not answered anyway.
        assert_eq!(answered.admit(id(2), 1, ahead, last + 1), Admission::Again);
        assert!(!answered.ids.contains_key(&id(1)));
        assert_eq!(answered.by_time.len(), 1);
    }

    /// None made before the bridge was opened is answered, and one
    /// answered stays so however often the service starts again, while the
    /// bridge is open: what it remembers lives as long.
    #[test]
    fn a_request_made_before_the_bridge_was_opened_is_not_answered() {
        let answering = Answering::new();
        let since = answering.since;
        let before = Timestamp::from_secs(since.as_secs() - 1);
        assert_eq!(
            answering.admit(id(1), before, since, Some(1)),
            Admission::Before
        );
        assert_eq!(
            answering.admit(id(1), before, since, None),
            Admission::Before
        );
        assert_eq!(
            answering.admit(id(2), since, since, Some(1)),
            Admission::First
        );
        assert_eq!(
            answering.admit(id(2), since, since, Some(1)),
            Admission::Again
        );
        // Another's connection: answered with an error, not remembered.
        assert_eq!(answering.admit(id(3), since, since, None), Admission::First);
        assert_eq!(answering.admit(id(3), since, since, None), Admission::First);
    }

    /// A zap receipt reaches the relays its payer names through the route
    /// it is given, a proxy if any: one that does not answer, none.
    #[tokio::test]
    async fn a_zap_receipt_is_published_through_its_route() {
        use nostr::prelude::Keys;
        use nostr_sdk::prelude::MockRelay;
        let relay = MockRelay::run().await.unwrap();
        let keys = Keys::generate();
        let zap = crate::lnurl::ZapReceipt {
            event: EventBuilder::new(Kind::ZapReceipt, "")
                .finalize(&keys)
                .unwrap(),
            relays: vec![relay.url().await],
            hash: [1; 32],
            settled_at: 0,
        };
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = closed.local_addr().unwrap();
        drop(closed);
        let proxied = licash_nostr::Route::Socks(proxy);
        assert!(!publish(&zap, &proxied).await);
        assert!(publish(&zap, &licash_nostr::Route::Direct).await);
    }

    #[test]
    fn past_the_most_remembered_requests_wait_rather_than_one_is_forgotten() {
        let mut answered = Answered::default();
        let now = Timestamp::from_secs(10_000);
        // Of as many accounts as fill it, each its share.
        for n in 0..REMEMBERED as u64 {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&n.to_be_bytes());
            let at = Timestamp::from_secs(now.as_secs() - n % 100);
            let account = (n / SHARE as u64) as i64;
            let first = answered.admit(EventId::from_byte_array(bytes), account, at, now);
            assert_eq!(first, Admission::First);
        }
        let another = (REMEMBERED / SHARE) as i64;
        assert_eq!(answered.admit(id(1), another, now, now), Admission::Full);
        let zero = EventId::from_byte_array([0; 32]);
        assert_eq!(answered.admit(zero, 0, now, now), Admission::Again);
        // Once the oldest are past their age, room again.
        let later = now + MAX_AGE - 98;
        assert_eq!(
            answered.admit(id(1), another, later, later),
            Admission::First
        );
        assert_eq!(answered.ids.len(), answered.by_time.len());
        assert_eq!(answered.of.values().sum::<usize>(), answered.ids.len());
    }

    /// One account's connections flooding the bridge with requests fill
    /// only its share: another account's are answered all the same, and
    /// one answered is not answered again.
    #[test]
    fn one_accounts_flood_leaves_the_others_answered() {
        let mut answered = Answered::default();
        let now = Timestamp::from_secs(10_000);
        for n in 0..SHARE as u64 {
            let mut bytes = [0xff; 32];
            bytes[..8].copy_from_slice(&n.to_be_bytes());
            let flood = EventId::from_byte_array(bytes);
            assert_eq!(answered.admit(flood, 1, now, now), Admission::First);
        }
        assert_eq!(answered.admit(id(1), 1, now, now), Admission::Busy);
        assert_eq!(answered.admit(id(2), 2, now, now), Admission::First);
        assert_eq!(answered.admit(id(2), 2, now, now), Admission::Again);
        // Once its flood is past its age, the account is answered again.
        let later = now + MAX_AGE + 1;
        assert_eq!(answered.admit(id(1), 1, later, later), Admission::First);
        assert_eq!(answered.of.get(&1), Some(&1));
    }
}
