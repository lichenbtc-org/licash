//! Lightning, through swap providers: hubs pay and make no invoices.
//!
//! A wallet of an older version paid and was paid through a hub's gateway,
//! which no hub serves now: such a lock or receipt, with no provider beside
//! it, is left as it is, and followed no more.
//!
//! Paying ([`Wallet::pay_invoice_via`]): the wallet locks the invoice's
//! amount and the provider's fee to the provider, under the invoice's
//! hash, and asks it to pay the invoice from its own node. The preimage
//! the payment buys claims the lock. The lock expires soon after the
//! provider's routes end, so that its notes return soon if the payment
//! fails. When the invoice is a wallet's, its payee chose its preimage:
//! the provider cannot keep it from the payee.
//!
//! Getting paid ([`Wallet::invoice_through`]): the wallet draws a
//! preimage, records it with the receipt it asks for, and the provider's
//! node makes the invoice under the wallet's hash, asking exactly the
//! amount and its fee. Once it is paid the provider locks notes of its own
//! to the wallet at the hub, which the wallet claims with the preimage.
//! The provider is asked to lock to a one-time address, one for each
//! invoice, derived from the seed and a number stored with the receipt, so
//! that it cannot tell which receipts are one wallet's; a wallet restored
//! from an older backup may take a number again and reuse an address, with
//! no funds at risk. A wallet of a code (a Lightning Address, a donation
//! link) keeps that code's address: it is tied to the code by design.
//! The provider is recorded beside the invoice, in a table made when first
//! used.

use licash::{
    amount::Msat,
    spend::{lock_hash, ProposalId},
};
use licash_api::{
    swaps::{self, LightningRequest, LightningSwap, ReceiveRequest},
    ReceiveState, ReceiveStatus, Receiving,
};
use lightning_invoice::Bolt11Invoice;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension, Row};

use crate::{
    hub_url, invalid,
    locks::Pays,
    market::{self, Outcome, ProviderKind},
    now, sql, unavailable, Address, Error, Lock, LockState, Transport, Wallet,
};

/// Blocks a route's timelock may take beyond an invoice's final delta, at
/// least, as hubs require.
const CLTV_MARGIN: u64 = 3;

/// Blocks a swap provider's routes may take beyond an invoice's final delta,
/// its margin and the provider's slack, as a lock paying through it
/// leaves them: one hop of LND's default CLTV delta.
pub const ROUTE_BLOCKS: u32 = 80;

/// A payment asked for over Lightning, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invoice {
    /// Its payment hash, in hex.
    pub hash: String,
    pub hub: String,
    /// What it pays the wallet; the invoice asks the provider's fee on top.
    pub amount: Msat,
    /// The BOLT11 invoice to hand the payer, once the provider made it.
    pub request: Option<String>,
    pub state: InvoiceState,
    pub created_at: i64,
    /// The lock of the provider's notes paying it, in hex, once it was
    /// paid: the notes are received under it.
    pub lock: Option<String>,
    /// When its notes were taken, if they were.
    pub received_at: Option<i64>,
    /// What it says to its payer, if asked ([`Wallet::invoice_through`]).
    pub memo: Option<String>,
}

/// Where an invoice the wallet is paid with stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvoiceState {
    /// Waiting for its provider's invoice, its payer or the wallet's claim.
    Open,
    /// Paid, and its notes kept.
    Received,
    /// Refused or canceled unpaid, or its lock unclaimed in time, and why.
    Canceled(String),
}

/// A Lightning invoice to pay, as [`Wallet::read_invoice`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payable {
    /// The BOLT11 invoice, to pay with [`Wallet::pay_invoice_via`].
    pub request: String,
    /// What it asks, to the millisatoshi.
    pub amount: Msat,
    /// What it says it pays for, if it says.
    pub description: Option<String>,
    /// When it expires, in seconds since the Unix epoch.
    pub expires_at: i64,
}

/// An invoice as the wallet reads it.
pub(crate) fn decode(request: &str) -> Result<Bolt11Invoice, Error> {
    request
        .trim()
        .parse()
        .map_err(|e| Error::Invalid(format!("not a Lightning invoice: {e}")))
}

impl Payable {
    /// The invoice `text` carries, as [`Wallet::read_invoice`] reads it,
    /// whoever can pay it: of any network, expired or not, if it asks an
    /// amount.
    pub fn read(text: &str) -> Result<Self, Error> {
        let invoice = read(text)?;
        let msat = invoice
            .amount_milli_satoshis()
            .ok_or_else(|| Error::Invalid("an invoice without an amount".into()))?;
        Ok(Self::of(&invoice, msat))
    }

    fn of(invoice: &Bolt11Invoice, msat: u64) -> Self {
        let expires_at = invoice.expires_at().map_or(i64::MAX, |at| {
            i64::try_from(at.as_secs()).unwrap_or(i64::MAX)
        });
        Self {
            request: invoice.to_string(),
            amount: Msat::from_msat(msat),
            description: described(invoice),
            expires_at,
        }
    }
}

/// What `invoice` says it pays for, if it says it in words.
fn described(invoice: &Bolt11Invoice) -> Option<String> {
    match invoice.description() {
        lightning_invoice::Bolt11InvoiceDescriptionRef::Direct(d) => Some(d.to_string()),
        lightning_invoice::Bolt11InvoiceDescriptionRef::Hash(_) => None,
    }
    .filter(|d| !d.is_empty())
}

/// The hash of the description `invoice` commits to, if it says none in
/// words.
fn committed(invoice: &Bolt11Invoice) -> Option<[u8; 32]> {
    use bitcoin::hashes::Hash as _;
    match invoice.description() {
        lightning_invoice::Bolt11InvoiceDescriptionRef::Hash(h) => Some(h.0.to_byte_array()),
        lightning_invoice::Bolt11InvoiceDescriptionRef::Direct(_) => None,
    }
}

/// An invoice's exact total, in millisatoshis, and the description hash it
/// commits to ([`Wallet::invoice_exact_through`]).
#[derive(Clone, Copy)]
struct Exact {
    msat: u64,
    description_hash: Option<[u8; 32]>,
}

/// The invoice `text` carries, decoded.
fn read(text: &str) -> Result<Bolt11Invoice, Error> {
    invoice_in(text)
        .ok_or_else(|| Error::Invalid("no Lightning invoice".into()))
        .and_then(decode)
}

/// The invoice `text` carries: bare, as a `lightning:` URI, or as the
/// `lightning` parameter of a `bitcoin:` URI.
fn invoice_in(text: &str) -> Option<&str> {
    let text = text.trim();
    let scheme = |s: &str| {
        text.get(..s.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(s))
    };
    if scheme("lightning:") {
        return Some(&text["lightning:".len()..]);
    }
    if scheme("bitcoin:") {
        let (_, query) = text.split_once('?')?;
        return query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            key.eq_ignore_ascii_case("lightning").then_some(value)
        });
    }
    Some(text)
}

impl<T: Transport> Wallet<T> {
    /// The invoice `text` asks to pay, if this wallet can: of its network,
    /// with an amount, not expired. `text` is the invoice, bare or as a
    /// `lightning:` URI, or a `bitcoin:` URI naming one.
    pub fn read_invoice(&self, text: &str) -> Result<Payable, Error> {
        let invoice = read(text)?;
        let msat = self.payable(&invoice)?;
        Ok(Payable::of(&invoice, msat))
    }

    /// What `invoice` asks, in msat, if this wallet can pay it.
    pub(crate) fn payable(&self, invoice: &Bolt11Invoice) -> Result<u64, Error> {
        let network = licash_onchain::network(self.network());
        if invoice.currency() != lightning_invoice::Currency::from(network) {
            return Err(Error::Invalid(format!(
                "an invoice of another network than {network}"
            )));
        }
        let msat = invoice
            .amount_milli_satoshis()
            .filter(|msat| *msat > 0)
            .ok_or_else(|| Error::Invalid("an invoice without an amount".into()))?;
        // Its expiry against the store's clock, a browser's too (the
        // invoice's own reads std's, which a browser has not).
        let now = std::time::Duration::from_secs(licash_store::now().max(0) as u64);
        if invoice.expires_at().is_none_or(|at| at < now) {
            return Err(Error::Invalid("the invoice expired".into()));
        }
        if self.invoice_received(invoice.payment_hash().as_ref())? {
            return Err(Error::Invalid(
                "the invoice is paid already: this wallet received it".into(),
            ));
        }
        Ok(msat)
    }

    /// Whether `hash` is of an invoice this wallet asked for and was paid:
    /// paying it again pays no one, any provider declining it.
    fn invoice_received(&self, hash: &[u8; 32]) -> Result<bool, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM invoices WHERE hash = ?1 AND done_at IS NOT NULL)",
                [hash],
                |r| r.get(0),
            )?)
        })
    }
}

fn hash_id(hash: &str) -> Result<[u8; 32], Error> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(hash, &mut bytes)
        .map_err(|_| Error::Invalid(format!("not a payment hash: {hash}")))?;
    Ok(bytes)
}

/// The expiry of a lock at the hub at `url` saying `info`, paying `invoice`
/// through a provider of `terms`: the soonest its routes take, those of
/// [`ROUTE_BLOCKS`] beyond its final delta (twice that for an invoice of
/// the provider's own node), and the provider's slack, at most the latest the hub admits. Refused unless the hub admits the
/// soonest a provider takes. An invoice the provider pays in notes
/// ([`swaps::Lightning::notes`]) takes no route: its lock expires the
/// provider's blocks and [`CLTV_MARGIN`] above the tip.
fn via_expiry(
    url: &str,
    info: &licash_api::Info,
    terms: &swaps::Lightning,
    invoice: &Bolt11Invoice,
) -> Result<u32, Error> {
    let locks = info
        .locks
        .as_ref()
        .ok_or_else(|| Error::Invalid(format!("hub {url} follows no chain: it takes no locks")))?;
    let latest = locks
        .latest_expiry(locks.min_depth.max(1))
        .map_err(|p| unavailable(url, p))?;
    // Paid in notes, no route: the provider's own blocks, and a margin.
    if let Some(notes) = paid_in_notes(terms, invoice) {
        let soonest = locks
            .height
            .saturating_add(notes.blocks)
            .saturating_add(CLTV_MARGIN as u32);
        if soonest > latest {
            return Err(Error::Invalid(format!(
                "the provider pays the invoice in notes for a lock of {} blocks, more than hub \
                 {url} admits",
                notes.blocks
            )));
        }
        return Ok(soonest);
    }
    let delta = invoice
        .min_final_cltv_expiry_delta()
        .saturating_add(CLTV_MARGIN);
    let delta = u32::try_from(delta).unwrap_or(u32::MAX);
    let soonest = locks
        .height
        .saturating_add(terms.slack)
        .saturating_add(delta);
    if soonest >= latest {
        return Err(Error::Invalid(format!(
            "the provider's slack of {} blocks and the invoice's final delta outlast the locks \
             of hub {url}",
            terms.slack
        )));
    }
    // An invoice of the provider's own node is paid over a circular route
    // through a peer, which ends the route a hop later than any other.
    let own = hex::encode(invoice.get_payee_pub_key().serialize()) == terms.node;
    let route = if own { 2 * ROUTE_BLOCKS } else { ROUTE_BLOCKS };
    Ok(soonest.saturating_add(route).min(latest))
}

/// The terms the provider of `terms` pays `invoice` in notes on, if its
/// node is one it names ([`swaps::Lightning::notes`]).
fn paid_in_notes<'a>(
    terms: &'a swaps::Lightning,
    invoice: &Bolt11Invoice,
) -> Option<&'a swaps::Notes> {
    let payee = hex::encode(invoice.get_payee_pub_key().serialize());
    terms.notes.iter().find(|n| n.node == payee)
}

/// What a lock paying `invoice`, of `msat`, through the provider at
/// `provider` saying `offer` of itself, from notes at the hub at `url`
/// saying `info`, pays the provider, the provider's fee in it, and when it
/// expires ([`via_expiry`]). Refused unless the provider pays invoices that
/// big for locks at that hub, for at most `max_fee`.
fn via_terms(
    provider: &str,
    offer: &swaps::Info,
    (url, info): (&str, &licash_api::Info),
    invoice: &Bolt11Invoice,
    msat: u64,
    max_fee: Msat,
) -> Result<(Msat, Msat, u32), Error> {
    let refuse = |why: String| Err(Error::Invalid(format!("provider {provider} {why}")));
    let Some(terms) = offer.lightning.as_ref() else {
        return refuse("pays no Lightning invoices".into());
    };
    if offer.hub(&info.address).is_none() {
        return refuse(format!("takes no lock at {url}"));
    }
    // A lock to a hub's own address is the hub's to settle.
    if offer.address == info.address {
        return refuse("names a hub's address as its own".into());
    }
    // In notes, of any amount its node asked, whatever its channels pay.
    let msat = Msat::from_msat(msat);
    let notes = paid_in_notes(terms, invoice);
    if notes.is_none() && msat > terms.max {
        return refuse(format!("pays invoices of at most {}", terms.max));
    }
    let amount = notes.map_or_else(|| terms.pays(msat), |n| n.pays(msat));
    let fee = amount - msat;
    if fee > max_fee {
        return Err(Error::FeeRose {
            who: provider.into(),
            agreed: max_fee,
            asked: fee,
            reason: format!("provider {provider} asks a fee of {fee}, more than {max_fee}"),
        });
    }
    let expiry = via_expiry(url, info, terms, invoice)?;
    Ok((amount, fee, expiry))
}

/// Blocks from the tip of the hub saying `info`, as it last said, until a
/// lock there expiring at `expiry` returns its notes: once that deep. None
/// if it follows no chain.
pub fn refund_blocks(info: &licash_api::Info, expiry: u32) -> u32 {
    info.locks.as_ref().map_or(0, |l| {
        expiry.saturating_sub(l.height).saturating_add(l.min_depth)
    })
}

/// What paying an invoice through a swap provider costs, from notes at a
/// hub ([`Wallet::invoice_quote_via`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViaQuote {
    /// What the provider said of itself, with what it pays over Lightning.
    pub info: swaps::Info,
    /// What the invoice asks.
    pub amount: Msat,
    /// The provider's fee, routing fees included: the lock pays it on top.
    pub fee: Msat,
    /// The hub's fee on the wallet's lock, as it charges now.
    pub lock_fee: Msat,
    /// The height the lock would expire at: should the payment fail, its
    /// notes return once it is that deep.
    pub expiry: u32,
    /// Blocks from the hub's tip until they do.
    pub refund_blocks: u32,
}

impl ViaQuote {
    /// What paying it costs on top of what the invoice asks.
    pub fn costs(&self) -> Msat {
        self.fee.saturating_add(self.lock_fee)
    }
}

/// Paying invoices through a swap provider.
impl<T: Transport> Wallet<T> {
    /// What paying `request`, a BOLT11 invoice, through the swap provider
    /// at `provider` costs from the notes held now at the hub at `url`, as
    /// it last said of itself. Refused as [`Error::Invalid`] if the
    /// provider pays no such invoice for a lock there, or asks more than
    /// `max_fee`, and as [`Error::Insufficient`] if the notes there pay
    /// not the lock. Nothing is recorded or locked:
    /// [`Wallet::pay_invoice_via`] checks it again.
    pub async fn invoice_quote_via(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        max_fee: Msat,
    ) -> Result<ViaQuote, Error> {
        self.quoting_via(provider, url, request, max_fee, false)
            .await
    }

    /// [`Wallet::invoice_quote_via`], its lock's fee leaving out the fee of
    /// a split before it if `absorbing` it: a provider's own overhead, not
    /// asked of its client.
    async fn quoting_via(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        max_fee: Msat,
        absorbing: bool,
    ) -> Result<ViaQuote, Error> {
        let provider = hub_url(provider)?;
        let url = hub_url(url)?;
        let invoice = decode(request)?;
        let msat = self.payable(&invoice)?;
        let (hub, info) = self.hub(&url)?;
        let at = (url.as_str(), &info);
        let judge = |offer: &swaps::Info| via_terms(&provider, offer, at, &invoice, msat, max_fee);
        let (offer, (locked, fee, expiry)) = self.quoted_terms(&provider, judge).await?;
        let fees = self.agreed_fees(hub, &url, &info)?;
        let (lock_fee, split) = self.lock_cost(hub, &fees, locked)?;
        let lock_fee = match absorbing {
            true => lock_fee,
            false => lock_fee.saturating_add(split),
        };
        Ok(ViaQuote {
            info: offer,
            amount: Msat::from_msat(msat),
            fee,
            lock_fee,
            expiry,
            refund_blocks: refund_blocks(&info, expiry),
        })
    }

    /// Pay `request`, a BOLT11 invoice, through the swap provider at
    /// `provider`, from notes at the hub at `url`: lock the invoice's amount
    /// and the provider's fee to the provider under the invoice's hash,
    /// unless the fee is above `max_fee`, expiring soon after the routes
    /// the provider takes end ([`ROUTE_BLOCKS`]), then ask it to pay. A
    /// lock made before for the same invoice, live or paid, is asked for
    /// again instead. Where the lock stands, [`Wallet::follow_lock`]
    /// following it: paid on the invoice's preimage once the provider
    /// claimed it, or left to be refunded once expired if the payment
    /// failed, why recorded as its `failure`.
    pub async fn pay_invoice_via(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        max_fee: Msat,
    ) -> Result<Lock, Error> {
        self.pay_invoice_via_within(provider, url, request, max_fee, None)
            .await
    }

    /// [`Wallet::pay_invoice_via`], refused as [`Error::FeeRose`], nothing
    /// locked, if the provider's fee and the hub's on the lock, as it signs
    /// it, come to more than `costs`: what was quoted in all
    /// ([`ViaQuote::costs`]). Within it, the provider's fee alone may be
    /// above `max_fee`, the hub's being less than quoted.
    pub async fn pay_invoice_via_within(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        max_fee: Msat,
        costs: Option<Msat>,
    ) -> Result<Lock, Error> {
        self.pay_invoice_via_address(provider, url, request, max_fee, costs, None)
            .await
    }

    /// [`Wallet::pay_invoice_via_within`] for an invoice fetched for
    /// `lightning_address`, which the lock records in this wallet alone,
    /// when it makes the lock, if it is an address ([`crate::Via::lightning_address`])
    /// and the file keeps them: else the payment is made without it. A lock
    /// made before for the same invoice keeps what it was made with.
    pub async fn pay_invoice_via_address(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        max_fee: Msat,
        costs: Option<Msat>,
        lightning_address: Option<&str>,
    ) -> Result<Lock, Error> {
        let address = lightning_address
            .and_then(|text| crate::locks::lightning_address(text, self.network()));
        // Boxed: a lock's future is deep, and nested in its callers'.
        Box::pin(self.paying_via(
            provider,
            url,
            request,
            max_fee,
            (costs, None),
            address.as_deref(),
            false,
        ))
        .await
    }

    /// [`Wallet::pay_invoice_via`], for the provider's fee and the hub's on
    /// the lock `costs` at most in all, refused, nothing locked, unless the
    /// lock would expire by `latest`: a lock made before for the same
    /// invoice is asked for again whatever its expiry. As a swap provider
    /// paying another to pay an invoice in notes would
    /// ([`swaps::Lightning::notes`]), its own client's lock expiring later.
    pub async fn pay_invoice_via_by(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        costs: Msat,
        latest: u32,
    ) -> Result<Lock, Error> {
        Box::pin(self.paying_via(
            provider,
            url,
            request,
            costs,
            (Some(costs), Some(latest)),
            None,
            true,
        ))
        .await
    }

    /// What [`Wallet::pay_invoice_via_by`] would lock, nothing locked:
    /// refused as it would be, the provider asked as it would ask it
    /// ([`swaps::LIGHTNING_QUOTE`]).
    pub async fn invoice_quote_via_by(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        costs: Msat,
        latest: u32,
    ) -> Result<ViaQuote, Error> {
        let quote = self
            .quoting_via(provider, url, request, costs, true)
            .await?;
        let (provider, url) = (hub_url(provider)?, hub_url(url)?);
        if quote.costs() > costs {
            return Err(Error::FeeRose {
                who: provider.clone(),
                agreed: costs,
                asked: quote.costs(),
                reason: format!(
                    "provider {provider} and hub {url} ask {} to pay the invoice, more than \
                     {costs}",
                    quote.costs()
                ),
            });
        }
        if quote.expiry > latest {
            return Err(Error::Invalid(format!(
                "provider {provider} pays the invoice for a lock at {url} expiring at {}, after {latest}",
                quote.expiry
            )));
        }
        let invoice = decode(request)?;
        let (_, info) = self.hub(&url)?;
        let amount = quote.amount.saturating_add(quote.fee);
        self.quote_provider(
            &provider,
            &quote.info,
            (&info, amount),
            &invoice,
            &invoice.to_string(),
        )
        .await?;
        Ok(quote)
    }

    #[allow(clippy::too_many_arguments)]
    async fn paying_via(
        &self,
        provider: &str,
        url: &str,
        request: &str,
        max_fee: Msat,
        (costs, latest): (Option<Msat>, Option<u32>),
        lightning_address: Option<&str>,
        absorbing: bool,
    ) -> Result<Lock, Error> {
        let provider = hub_url(provider)?;
        let url = hub_url(url)?;
        let invoice = decode(request)?;
        let msat = self.payable(&invoice)?;
        let cached = if absorbing {
            None
        } else {
            self.direct_offer(&provider, &url, &invoice, msat, max_fee)?
        };
        let (at, offer, checked) = if let Some((offer, from, amount)) = cached {
            crate::progress::stage("Checking the invoice and hub");
            let quote = swaps::LightningQuote {
                from,
                request: invoice.to_string(),
            };
            let (said, checked) = crate::both(
                self.refresh_info(&url),
                self.post::<swaps::LightningQuoted>(&provider, swaps::LIGHTNING_QUOTE, &quote),
            )
            .await;
            let at = said?;
            let checked = checked?;
            if at.1.address == from
                && !checked.notes
                && checked.amount <= amount
                && checked.amount == Msat::from_msat(msat).saturating_add(checked.fee)
                && via_terms(&provider, &offer, (&url, &at.1), &invoice, msat, max_fee).is_ok()
            {
                (at, offer, true)
            } else {
                crate::progress::stage("Refreshing changed payment terms");
                (at, self.fresh_terms(&provider).await?, false)
            }
        } else {
            crate::progress::stage("Checking the hub and payment terms");
            let (said, offer) =
                crate::both(self.refresh_info(&url), self.fresh_terms(&provider)).await;
            (said?, offer?, false)
        };
        self.pay_with_terms(
            &provider,
            &url,
            &invoice,
            msat,
            max_fee,
            (costs, latest),
            lightning_address,
            absorbing,
            at,
            offer,
            checked,
        )
        .await
    }

    fn direct_offer(
        &self,
        provider: &str,
        url: &str,
        invoice: &Bolt11Invoice,
        msat: u64,
        max_fee: Msat,
    ) -> Result<Option<(swaps::Info, Address, Msat)>, Error> {
        let Some(offer) = self.recent_terms(provider) else {
            return Ok(None);
        };
        let hash = *invoice.payment_hash().as_ref();
        if !offer
            .features
            .iter()
            .any(|f| f == swaps::FEATURE_LIGHTNING_QUOTE)
            || offer
                .lightning
                .as_ref()
                .is_none_or(|t| paid_in_notes(t, invoice).is_some())
            || self.routed_hub(&hash, provider)?.is_some()
            || self.lock_via(url, &offer.address, &hash)?.is_some()
        {
            return Ok(None);
        }
        let (_, known) = self.hub(url)?;
        let Ok((amount, _, _)) = via_terms(provider, &offer, (url, &known), invoice, msat, max_fee)
        else {
            return Ok(None);
        };
        Ok(Some((offer, known.address, amount)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn pay_with_terms(
        &self,
        provider: &str,
        url: &str,
        invoice: &Bolt11Invoice,
        msat: u64,
        max_fee: Msat,
        (costs, latest): (Option<Msat>, Option<u32>),
        lightning_address: Option<&str>,
        absorbing: bool,
        (hub, info): (i64, licash_api::Info),
        offer: swaps::Info,
        checked: bool,
    ) -> Result<Lock, Error> {
        let hash: [u8; 32] = *invoice.payment_hash().as_ref();
        let request = invoice.to_string();
        let lock = match self.lock_via(url, &offer.address, &hash)? {
            Some(lock) => self.follow_lock(&lock.id).await?,
            None => {
                let at = (url, &info);
                // Of a total agreed, the provider's part alone may be more
                // than quoted if the hub's is less: the total is checked.
                let most = costs.map_or(max_fee, |costs| costs.max(max_fee));
                let (amount, fee, expiry) = via_terms(provider, &offer, at, invoice, msat, most)?;
                if let Some(latest) = latest.filter(|latest| expiry > *latest) {
                    return Err(Error::Invalid(format!(
                        "provider {provider} pays the invoice for a lock at {url} expiring at \
                         {expiry}, after {latest}"
                    )));
                }
                if !checked {
                    self.quote_provider(provider, &offer, (&info, amount), invoice, &request)
                        .await?;
                }
                tracing::info!(%url, %provider, msat, %amount, expiry, "paying an invoice through a provider");
                let at = (url, hub, &info);
                let pays = Pays::Via {
                    provider,
                    invoice: &request,
                    lightning_address,
                };
                // A provider's split of its own stock is its overhead, not
                // charged against what it agreed with its client.
                let most = costs
                    .filter(|_| !absorbing)
                    .map(|most| most.saturating_sub(fee));
                let prepared = self
                    .prepare_lock(at, &offer.address, amount, hash, Some(expiry), pays, most)
                    .await?;
                // Its fee as the hub's lock signs it, not as quoted.
                let asked = fee.saturating_add(prepared.fee);
                if let Some(agreed) = costs.filter(|most| asked > *most) {
                    return Err(Error::FeeRose {
                        who: provider.to_owned(),
                        agreed,
                        asked,
                        reason: format!(
                            "provider {provider} and hub {url} ask {asked} to pay the invoice, more than {agreed}"
                        ),
                    });
                }
                self.store.write(|tx| prepared.record(tx))?;
                self.send_lock(url, &prepared).await?
            }
        };
        match lock.state {
            LockState::Requested => Err(Error::Pending {
                id: lock.id,
                reason: "its lock is not certified yet".into(),
            }),
            _ => Ok(lock),
        }
    }

    /// [`Wallet::pay_invoice_via`] from the hubs the wallet holds notes at,
    /// as many as it takes: from one hub if one covers the invoice and the
    /// provider's fee, else, if the provider names
    /// [`swaps::FEATURE_PARTS`], from the fewest that do together, one lock
    /// at each, all under the invoice's hash (`crate::parts`): the provider
    /// pays once and claims every lock or none. The first lock's: where
    /// that stands; a provider naming no parts, and hubs that together
    /// cannot pay, leave it as a payment from the hub holding most.
    /// `max_fee` bounds all its fees: the provider's, each hub's on its lock
    /// and on a split made for it. Refused as [`Error::FeeRose`] past it,
    /// nothing locked, a split already made kept as the wallet's note.
    pub async fn pay_invoice_via_any(
        &self,
        provider: &str,
        request: &str,
        max_fee: Msat,
    ) -> Result<Lock, Error> {
        Box::pin(self.paying_via_any(provider, request, max_fee)).await
    }

    async fn paying_via_any(
        &self,
        provider: &str,
        request: &str,
        max_fee: Msat,
    ) -> Result<Lock, Error> {
        let provider = hub_url(provider)?;
        let invoice = decode(request)?;
        let msat = self.payable(&invoice)?;
        let hash: [u8; 32] = *invoice.payment_hash().as_ref();
        // Asked before: followed at the hub of its first lock, as it was.
        if let Some(url) = self.routed_hub(&hash, &provider)? {
            let first = (Some(max_fee), None);
            return self
                .paying_via(&provider, &url, request, max_fee, first, None, false)
                .await;
        }
        let offer = self.fresh_terms(&provider).await?;
        let Some(terms) = offer.lightning.as_ref() else {
            return Err(Error::Invalid(format!(
                "provider {provider} pays no Lightning invoices"
            )));
        };
        let paid = Msat::from_msat(msat);
        let asks = match paid_in_notes(terms, &invoice) {
            Some(notes) => notes.pays(paid),
            None => terms.pays(paid),
        };
        let mut sources = self.plan_sources(&offer, -1, asks).await?;
        if sources.len() == 1 {
            let only = sources.pop().expect("one source");
            return Box::pin(self.pay_with_terms(
                &provider,
                &only.url,
                &invoice,
                msat,
                max_fee,
                (Some(max_fee), None),
                None,
                false,
                (only.hub, only.info),
                offer,
                false,
            ))
            .await;
        }
        let request = invoice.to_string();
        let mut expiries = Vec::new();
        let mut fee = Msat::ZERO;
        for source in &sources {
            let at = (source.url.as_str(), &source.info);
            let (_, fee_at, expiry) = via_terms(&provider, &offer, at, &invoice, msat, max_fee)?;
            fee = fee_at;
            expiries.push(expiry);
        }
        let above = |asked: Msat| Error::FeeRose {
            who: provider.clone(),
            agreed: max_fee,
            asked,
            reason: format!(
                "provider {provider} and the hubs paying it ask {asked} to pay the invoice, \
                 more than {max_fee}"
            ),
        };
        // Each lock costs its hub its fee on one note at least: refused,
        // nothing paid, if those and the provider's come to more than agreed.
        let least: Vec<Msat> = (sources.iter())
            .map(|source| source.info.fees.locking().due(1))
            .collect();
        let mut asked = (least.iter()).fold(fee, |all, least| all.saturating_add(*least));
        if asked > max_fee {
            return Err(above(asked));
        }
        let first = &sources[0];
        self.quote_provider(&provider, &offer, (&first.info, asks), &invoice, &request)
            .await?;
        tracing::info!(%provider, msat, %asks, %fee, locks = sources.len(), "paying an invoice through a provider from several hubs");
        let mut prepared = Vec::new();
        for (i, source) in sources.iter().enumerate() {
            let pays = match i {
                0 => Pays::Via {
                    provider: &provider,
                    invoice: &request,
                    lightning_address: None,
                },
                _ => Pays::Nothing,
            };
            let at = (source.url.as_str(), source.hub, &source.info);
            // What is left for this lock and a split before it, the locks
            // after it at their least.
            let others = asked.saturating_sub(least[i]);
            let most = max_fee.saturating_sub(others);
            let lock = self
                .prepare_lock(
                    at,
                    &offer.address,
                    source.room,
                    hash,
                    Some(expiries[i]),
                    pays,
                    Some(most),
                )
                .await?;
            asked = others.saturating_add(lock.fee).saturating_add(lock.split);
            if asked > max_fee {
                return Err(above(asked));
            }
            prepared.push(lock);
        }
        self.store.write(|tx| {
            for lock in &prepared {
                lock.record(tx)?;
            }
            let beside: Vec<_> = prepared
                .iter()
                .skip(1)
                .map(|lock| (lock.id, None))
                .collect();
            crate::parts::record(tx, &prepared[0].id, &beside)
        })?;
        // The locks beside the first first: it asks the provider once each
        // is certified.
        for (lock, source) in prepared.iter().zip(&sources).skip(1) {
            if let Err(e) = self.send_lock(&source.url, lock).await {
                tracing::debug!(url = %source.url, error = %e, "a part's lock waits");
            }
        }
        let lock = self.send_lock(&first.url, &prepared[0]).await?;
        match lock.state {
            LockState::Requested => Err(Error::Pending {
                id: lock.id,
                reason: "its lock is not certified yet".into(),
            }),
            _ => Ok(lock),
        }
    }

    /// The URL of the hub of the first lock made to pay the invoice of
    /// `hash` through the provider at `provider`, unless refunded or given
    /// up.
    fn routed_hub(&self, hash: &[u8; 32], provider: &str) -> Result<Option<String>, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT r.url FROM lock_routes v
                 JOIN locks l ON l.id = v.id JOIN reach r ON r.hub = l.hub
                 LEFT JOIN lock_settlements s ON s.id = l.id
                 WHERE l.hash = ?1 AND v.provider = ?2 AND l.abandoned IS NULL
                   AND s.branch IS NOT 'refund'
                 ORDER BY l.created_at DESC, l.rowid DESC LIMIT 1",
                params![hash, provider],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// The latest lock at the hub at `url` to `payee` under `hash`, unless
    /// refunded or given up.
    fn lock_via(&self, url: &str, payee: &Address, hash: &[u8; 32]) -> Result<Option<Lock>, Error> {
        let locks = self.locks()?;
        Ok(locks.into_iter().find(|l| {
            l.hub == url
                && l.payee == *payee
                && l.hash == *hash
                && !matches!(
                    l.state,
                    LockState::Refunded
                        | LockState::Abandoned(_)
                        | LockState::Refused(_)
                        | LockState::Voided(_)
                )
        }))
    }

    /// Ask the provider at `provider` to pay `invoice` for lock `id`,
    /// certified at the hub at `url`: asked again each time the lock is
    /// followed, the provider answering where its payment stands. A payment
    /// it gave up or declined is recorded as the lock's failure, which ends
    /// the asking: the lock is refunded once expired. No answer is asked
    /// again.
    /// Ask the provider at `provider` saying `offer` of itself, if it
    /// answers such questions ([`swaps::FEATURE_LIGHTNING_QUOTE`]), whether
    /// it would pay `invoice`, its text `request`, for a lock paying
    /// `amount` at the hub saying `info`: refused, nothing locked, if it
    /// would not, or not as the wallet would lock for, in notes or not.
    async fn quote_provider(
        &self,
        provider: &str,
        offer: &swaps::Info,
        (info, amount): (&licash_api::Info, Msat),
        invoice: &Bolt11Invoice,
        request: &str,
    ) -> Result<(), Error> {
        if !offer
            .features
            .iter()
            .any(|f| f == swaps::FEATURE_LIGHTNING_QUOTE)
        {
            return Ok(());
        }
        crate::progress::stage("Checking the invoice with the provider");
        let quote = swaps::LightningQuote {
            from: info.address,
            request: request.to_owned(),
        };
        let quoted = self
            .post::<swaps::LightningQuoted>(provider, swaps::LIGHTNING_QUOTE, &quote)
            .await?;
        let notes = offer
            .lightning
            .as_ref()
            .and_then(|terms| paid_in_notes(terms, invoice))
            .is_some();
        if quoted.notes != notes || quoted.amount > amount {
            return Err(Error::Invalid(format!(
                "provider {provider} would pay the invoice for {}{}, not as its terms say",
                quoted.amount,
                if quoted.notes { " in notes" } else { "" },
            )));
        }
        Ok(())
    }

    pub(crate) async fn ask_provider(
        &self,
        url: &str,
        provider: &str,
        id: &ProposalId,
        invoice: &str,
    ) -> Result<(), Error> {
        let key = hex::encode(id.as_bytes());
        let (_, info) = self.hub(url)?;
        let mut asked = LightningRequest::new(&info.address, id, invoice);
        // Paid by several locks (`crate::parts`): the provider is asked
        // only once each is certified, and not at all if one failed.
        let failure = match self.advance_parts(id).await {
            Ok(()) => None,
            Err(Error::Refused { problem, .. }) => {
                Some(format!("a part's hub refused its lock: {problem}"))
            }
            Err(Error::Abandoned { reason, .. }) => Some(format!("a part's lock failed: {reason}")),
            Err(e) => {
                tracing::debug!(id = %key, %provider, error = %e, "a part's lock waits");
                return Ok(());
            }
        };
        for part in self.part_requests(id)? {
            asked = asked.with_part(part);
        }
        let failure = match failure {
            Some(failure) => failure,
            None => {
                crate::progress::stage("Paying over Lightning");
                let asked = self
                    .post::<LightningSwap>(provider, swaps::LIGHTNING_SWAPS, &asked)
                    .await;
                match asked {
                    Ok(LightningSwap {
                        state: swaps::State::Failed,
                        reason,
                        ..
                    }) => reason.unwrap_or_else(|| "the payment failed".into()),
                    Ok(answer) => {
                        tracing::debug!(id = %key, %provider, state = ?answer.state, "the provider pays");
                        return Ok(());
                    }
                    Err(Error::Refused { problem, .. }) => {
                        format!("the provider declined: {problem}")
                    }
                    Err(e) => {
                        tracing::warn!(id = %key, %provider, error = %e, "cannot ask the provider to pay");
                        return Ok(());
                    }
                }
            }
        };
        tracing::warn!(id = %key, %provider, failure, "invoice not paid");
        self.store.write(|tx| {
            let failed = tx.execute(
                "UPDATE locks SET failure = ?2 WHERE id = ?1 AND failure IS NULL",
                params![id.as_bytes(), failure],
            )?;
            if failed == 1 && !failure.starts_with("a part's") {
                let now = crate::now();
                market::record(tx, ProviderKind::Invoice, provider, Outcome::Failed, now)?;
            }
            Ok(())
        })
    }
}

/// The component of the providers of invoices ([`Wallet::invoice_through`]),
/// and its version: 2 in millisatoshis, in a wallet of schema 7 only; 1 in
/// satoshis, in one of before, which this version never opens.
const VIA_COMPONENT: &str = "invoice_providers";
const VIA_VERSION: i64 = 2;
const VIA_SCHEMA: &str = "
-- The swap provider asked for an invoice in place of its hub, by the
-- invoice's hash: `asks`, what its invoice asks exactly, in millisatoshis.
CREATE TABLE invoice_providers (
    hash BLOB PRIMARY KEY REFERENCES invoices (hash),
    provider TEXT NOT NULL,
    asks INTEGER NOT NULL CHECK (asks > 0)
) STRICT;
";

/// The provider asked for the invoice of `hash`, and what it asks, if one
/// was: none in a file whose wallet never asked one.
fn via(c: &rusqlite::Connection, hash: &[u8; 32]) -> Result<Option<(String, Msat)>, Error> {
    let kept = licash_store::component_version(c, VIA_COMPONENT)
        .map_err(|e| Error::Setup(e.to_string()))?;
    if kept.is_none() {
        return Ok(None);
    }
    Ok(c.query_row(
        "SELECT provider, asks FROM invoice_providers WHERE hash = ?1",
        [hash],
        |r| Ok((r.get(0)?, crate::store::msat(r.get::<_, i64>(1)?))),
    )
    .optional()?)
}

/// What a swap provider takes to have the wallet paid over Lightning at a
/// hub ([`Wallet::receive_offer`]).
#[derive(Clone, Debug)]
pub struct ReceiveOffer {
    pub info: swaps::Info,
    pub terms: swaps::Receives,
    /// The most it takes there now: its terms, and what it holds there.
    pub max: Msat,
    /// Whether it pays its own invoices to the wallet there in notes
    /// ([`swaps::Notes::hubs`]): a payer through it then locks for hours,
    /// not days, and needs none of its channels.
    pub notes: bool,
}

/// Getting paid over Lightning through a swap provider.
impl<T: Transport> Wallet<T> {
    /// What the provider at `provider` takes to have the wallet paid over
    /// Lightning at the hub at `hub`, trusted: refused if it takes no such
    /// payments, or none there now.
    pub async fn receive_offer(&self, provider: &str, hub: &str) -> Result<ReceiveOffer, Error> {
        let provider = hub_url(provider)?;
        let url = hub_url(hub)?;
        let (_, hub_info) = self.hub(&url)?;
        self.not_disputed(&url, &hub_info)?;
        let judge = |info: &swaps::Info| {
            self.witnessed(&url, &hub_info, info, &provider)?;
            let terms = info.receive.ok_or_else(|| {
                Error::Invalid(format!(
                    "provider {provider} takes no payments over Lightning"
                ))
            })?;
            let max = match info.hub(&hub_info.address) {
                Some(at) => terms.max.min(at.max),
                None => Msat::ZERO,
            };
            if max < terms.min {
                return Err(Error::Invalid(format!(
                    "provider {provider} takes no payments over Lightning at hub {url} now"
                )));
            }
            Ok((terms, max))
        };
        let (info, (terms, max)) = self.quoted_terms(&provider, judge).await?;
        let notes = (info.lightning.iter())
            .flat_map(|l| &l.notes)
            .any(|n| n.hubs.contains(&hub_info.address));
        Ok(ReceiveOffer {
            info,
            terms,
            max,
            notes,
        })
    }

    /// Ask the provider at `provider` for an invoice paying this wallet
    /// `amount` at the hub at `url`, its fee on top, saying `memo` to its
    /// payer, if given: in its description, which the provider and its
    /// node see too, as they see each payment's amount and the wallet's
    /// address. [`Wallet::follow_invoice`] claims the payment once made.
    pub async fn invoice_through(
        &self,
        provider: &str,
        url: &str,
        amount: Msat,
        memo: Option<&str>,
    ) -> Result<Invoice, Error> {
        self.invoice_via(provider, url, Some(amount), memo, None)
            .await
    }

    /// An invoice from the provider at `provider` asking exactly `msat`,
    /// paying this wallet the most the provider's fee leaves of it at the
    /// hub at `url`. Committing to
    /// `description_hash`, if given, as LNURL-pay and Nostr zaps want, or
    /// else saying `memo`, if given ([`Wallet::invoice_through`]). Refused
    /// of a provider not naming [`swaps::FEATURE_RECEIVE_EXACT`], and
    /// checked in the invoice it answers.
    pub async fn invoice_exact_through(
        &self,
        provider: &str,
        url: &str,
        msat: u64,
        memo: Option<&str>,
        description_hash: Option<[u8; 32]>,
    ) -> Result<Invoice, Error> {
        if memo.is_some() && description_hash.is_some() {
            return Err(Error::Invalid(
                "a memo or a description hash, not both".into(),
            ));
        }
        let exact = Exact {
            msat,
            description_hash,
        };
        self.invoice_via(provider, url, None, memo, Some(exact))
            .await
    }

    /// An invoice through `provider` of `amount`, or of what `exact` leaves
    /// of its total.
    async fn invoice_via(
        &self,
        provider: &str,
        url: &str,
        amount: Option<Msat>,
        memo: Option<&str>,
        exact: Option<Exact>,
    ) -> Result<Invoice, Error> {
        let memo = memo
            .map(licash_api::memo)
            .transpose()
            .map_err(|p| Error::Invalid(p.message))?;
        let provider = hub_url(provider)?;
        let url = hub_url(url)?;
        self.not_visited(&url)?;
        let (hub, info) = self.refresh_info(&url).await?;
        let offer = self.receive_offer(&provider, &url).await?;
        let (amount, asks) = match (amount, exact) {
            (Some(amount), _) => (amount, offer.terms.asks(amount)),
            (None, Some(exact)) => {
                let named = (offer.info.features.iter()).any(|f| f == swaps::FEATURE_RECEIVE_EXACT);
                if !named {
                    return Err(Error::Invalid(format!(
                        "provider {provider} makes no invoices of an exact amount"
                    )));
                }
                let asks = Msat::from_msat(exact.msat);
                let amount = (offer.terms.fee.most_within(asks))
                    .filter(|notes| !notes.is_zero())
                    .ok_or_else(|| {
                        Error::Invalid(format!("provider {provider} takes all of {asks} in fees"))
                    })?;
                (amount, asks)
            }
            (None, None) => return Err(Error::Invalid("an invoice of no amount".into())),
        };
        if amount < offer.terms.min || amount > offer.max {
            return Err(Error::Invalid(format!(
                "provider {provider} takes {} to {} over Lightning at hub {url}",
                offer.terms.min, offer.max
            )));
        }
        let mut preimage = [0; 32];
        OsRng.fill_bytes(&mut preimage);
        let hash = lock_hash(&preimage);
        self.store.write(|tx| {
            licash_store::component_in(tx, VIA_COMPONENT, VIA_VERSION, VIA_SCHEMA)
                .map_err(|e| Error::Setup(e.to_string()))?;
            // A one-time address, its number kept with the row the body is
            // stored in: asked again, the provider is sent this one.
            let body = ReceiveRequest {
                hub: info.address,
                address: self.address_for_request(tx, &hash)?,
                amount,
                hash: licash_api::Hex(hash.to_vec()),
                memo,
                asks: exact.map(|_| asks),
                description_hash: (exact.and_then(|e| e.description_hash))
                    .map(|h| licash_api::Hex(h.to_vec())),
            };
            let body = serde_json::to_string(&body).map_err(invalid)?;
            tx.execute(
                "INSERT INTO invoices (hash, hub, preimage, amount, body, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![hash, hub, preimage, sql(amount)?, body, now()],
            )?;
            tx.execute(
                "INSERT INTO invoice_providers (hash, provider, asks) VALUES (?1, ?2, ?3)",
                params![hash, provider, sql(asks)?],
            )?;
            Ok(())
        })?;
        tracing::info!(hash = %hex::encode(hash), %url, %provider, %amount, "asking a provider for an invoice");
        self.advance_invoice(&hash).await
    }
}

/// Getting paid over Lightning.
impl<T: Transport> Wallet<T> {
    /// Take the invoice of `hash` on: have its hub make it, then claim the
    /// notes its hub locks to the wallet once it is paid. Where it stands.
    pub async fn follow_invoice(&self, hash: &str) -> Result<Invoice, Error> {
        self.advance_invoice(&hash_id(hash)?).await
    }

    /// Forget the invoice of `hash` if its provider never answered it, for
    /// a caller that gives it up: the wallet holds no invoice to hand out,
    /// so none is paid, and it is no longer asked for. Whether it was
    /// forgotten: one made, locked, done or canceled is kept.
    pub async fn forget_unmade_invoice(&self, hash: &str) -> Result<bool, Error> {
        let hash = hash_id(hash)?;
        let forget = async {
            self.store.write(|tx| {
                licash_store::component_in(tx, VIA_COMPONENT, VIA_VERSION, VIA_SCHEMA)
                    .map_err(|e| Error::Setup(e.to_string()))?;
                let unmade = "SELECT hash FROM invoices WHERE hash = ?1 AND request IS NULL
                     AND lock IS NULL AND done_at IS NULL AND canceled IS NULL";
                tx.execute(
                    &format!("DELETE FROM invoice_providers WHERE hash IN ({unmade})"),
                    [hash],
                )?;
                let forgotten = tx.execute(
                    &format!("DELETE FROM invoices WHERE hash IN ({unmade})"),
                    [hash],
                )?;
                Ok(forgotten == 1)
            })
        };
        let forgotten = self.invoice_alone(&hash, forget).await?;
        if forgotten {
            tracing::info!(hash = %hex::encode(hash), "invoice never made forgotten");
        }
        Ok(forgotten)
    }

    /// One caller at a time for each invoice: asked, followed and resumed
    /// alongside, two would each send its request and update it.
    pub(crate) async fn advance_invoice(&self, hash: &[u8; 32]) -> Result<Invoice, Error> {
        self.invoice_alone(hash, self.advance_invoice_alone(hash))
            .await
    }

    /// `op` on the invoice of `hash`, alone ([`Wallet::advance_invoice`]).
    async fn invoice_alone<R>(
        &self,
        hash: &[u8; 32],
        op: impl std::future::Future<Output = R>,
    ) -> R {
        let lock = {
            let mut advancing = self.advancing.lock().unwrap_or_else(|e| e.into_inner());
            advancing.entry(*hash).or_default().clone()
        };
        let held = lock.lock().await;
        let advanced = op.await;
        drop(held);
        let mut advancing = self.advancing.lock().unwrap_or_else(|e| e.into_inner());
        // Kept only while another waits for it.
        if std::sync::Arc::strong_count(&lock) == 2 {
            advancing.remove(hash);
        }
        advanced
    }

    async fn advance_invoice_alone(&self, hash: &[u8; 32]) -> Result<Invoice, Error> {
        let pending = |e: Error| match e {
            Error::Pending { .. } | Error::UnknownPayment(_) => e,
            e => Error::Pending {
                id: hex::encode(hash),
                reason: e.to_string(),
            },
        };
        self.advance_invoice_from(hash).await.map_err(pending)?;
        self.invoice_record(hash)
    }

    async fn advance_invoice_from(&self, hash: &[u8; 32]) -> Result<(), Error> {
        type Row = (String, [u8; 32], i64, String, Option<String>, bool);
        let row: Option<Row> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT r.url, i.preimage, i.amount, i.body, i.request,
                    i.done_at IS NULL AND i.canceled IS NULL
                 FROM invoices i JOIN reach r ON r.hub = i.hub WHERE i.hash = ?1",
                [hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?)
        })?;
        let (url, preimage, amount, body, request, open) =
            row.ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))?;
        if !open {
            return Ok(());
        }
        // One of an older wallet's, asked of a hub's gateway: no provider
        // answers for it, and no hub serves it now.
        let Some((provider, asks)) = self.store.read(|c| via(c, hash))? else {
            tracing::debug!(hash = %hex::encode(hash), "an invoice of a hub's gateway is not followed");
            return Ok(());
        };
        self.advance_invoice_via(
            hash,
            (&url, &provider),
            (preimage, crate::store::msat(amount), asks),
            &body,
            request,
        )
        .await
    }

    /// [`Wallet::advance_invoice_from`], of an invoice asked of `provider`
    /// paying at the hub at `url`, its invoice asking `asks` exactly.
    async fn advance_invoice_via(
        &self,
        hash: &[u8; 32],
        (url, provider): (&str, &str),
        (preimage, amount, asks): ([u8; 32], Msat, Msat),
        body: &str,
        request: Option<String>,
    ) -> Result<(), Error> {
        if request.is_none() {
            let body: ReceiveRequest = serde_json::from_str(body).map_err(invalid)?;
            let asked = self
                .post::<Receiving>(provider, swaps::RECEIVES, &body)
                .await;
            let receiving = match asked {
                Ok(receiving) => receiving,
                Err(Error::Refused { problem, .. }) => {
                    return self.cancel_invoice_via(
                        hash,
                        &format!("refused: {problem}"),
                        Some(Outcome::Declined),
                    );
                }
                Err(e) => return Err(e),
            };
            let invoice = decode(&receiving.request).map_err(|e| unavailable(provider, e))?;
            let of: [u8; 32] = *invoice.payment_hash().as_ref();
            // Exactly as offered: the payer pays no more than it was told.
            if of != *hash || invoice.amount_milli_satoshis() != Some(asks.msat()) {
                return self.cancel_invoice_via(
                    hash,
                    "its provider answered an invoice of another payment",
                    Some(Outcome::Declined),
                );
            }
            if let Some(memo) = &body.memo {
                if described(&invoice).as_ref() != Some(memo) {
                    return self.cancel_invoice_via(
                        hash,
                        "its provider left the memo out of the invoice",
                        Some(Outcome::Declined),
                    );
                }
            }
            // Never handed out: its payer, an LNURL service, would refuse it.
            if body
                .description_hash
                .as_ref()
                .is_some_and(|asked| committed(&invoice).map(Vec::from) != Some(asked.0.clone()))
            {
                return self.cancel_invoice_via(
                    hash,
                    "its provider's invoice commits to another description",
                    Some(Outcome::Declined),
                );
            }
            self.store.write(|tx| {
                tx.execute(
                    "UPDATE invoices SET request = ?2 WHERE hash = ?1",
                    params![hash, invoice.to_string()],
                )?;
                Ok(())
            })?;
            tracing::info!(hash = %hex::encode(hash), %provider, "invoice made");
        }
        let status = self.get(provider, &swaps::receive_state(hash)).await;
        let status: ReceiveStatus = match status {
            Err(Error::Refused { problem, .. })
                if problem.code == licash_api::Code::UnknownLock
                    && self.invoice_forgotten(hash)? =>
            {
                return self.cancel_invoice_via(
                    hash,
                    "forgotten by its provider, never paid",
                    None,
                );
            }
            status => status?,
        };
        let lock = status.lock().map_err(|p| unavailable(provider, p))?;
        let lock = match (status.state, lock) {
            (ReceiveState::Open, _) | (ReceiveState::Unknown, None) => return Ok(()),
            // Failed if it was paid: a provider cancels the unpaid as they expire.
            (ReceiveState::Canceled, _) => {
                let paid = self.store.read(|c| {
                    Ok(c.query_row(
                        "SELECT lock IS NOT NULL FROM invoices WHERE hash = ?1",
                        [hash],
                        |r| r.get::<_, bool>(0),
                    )?)
                })?;
                let blame = paid.then_some(Outcome::Failed);
                return self.cancel_invoice_via(hash, "canceled by its provider", blame);
            }
            (_, None) => return Err(unavailable(provider, "a payment locked to no lock")),
            (_, Some(lock)) => lock,
        };
        self.store.write(|tx| {
            tx.execute(
                "UPDATE invoices SET lock = ?2 WHERE hash = ?1",
                params![hash, lock.as_bytes()],
            )?;
            Ok(())
        })?;
        // The provider's lock at the hub, claimed as the hub's own would be.
        let lock = hex::encode(lock.as_bytes());
        let owner = self.owner_of_request(hash)?;
        match self
            .claim_paying(url, &lock, &preimage, amount, owner)
            .await
        {
            Ok(_) | Err(Error::AlreadyReceived) => {}
            // Its lock is no good, paid for: refunded, too late, or paying less.
            Err(Error::Invalid(reason)) => {
                return self.cancel_invoice_via(hash, &reason, Some(Outcome::Failed));
            }
            Err(Error::PaysNothing) => {
                return self.cancel_invoice_via(
                    hash,
                    "its lock pays this wallet nothing",
                    Some(Outcome::Failed),
                );
            }
            Err(e) => return Err(e),
        }
        self.store.write(|tx| {
            let done = tx.execute(
                "UPDATE invoices SET done_at = ?2 WHERE hash = ?1 AND done_at IS NULL",
                params![hash, now()],
            )?;
            if done == 1 {
                market::record(tx, ProviderKind::Receive, provider, Outcome::Done, now())?;
            }
            Ok(())
        })?;
        tracing::info!(hash = %hex::encode(hash), %url, %provider, %amount, "invoice paid");
        Ok(())
    }

    /// Whether the invoice under `hash`, never locked to, was asked before
    /// a provider forgets the receipts canceled unlocked
    /// ([`swaps::FORGOTTEN_AFTER`]): one it knows not is one it forgot.
    fn invoice_forgotten(&self, hash: &[u8; 32]) -> Result<bool, Error> {
        let before = now().saturating_sub(swaps::FORGOTTEN_AFTER);
        self.store.read(|c| {
            Ok(c.prepare(
                "SELECT 1 FROM invoices WHERE hash = ?1 AND lock IS NULL AND created_at < ?2",
            )?
            .exists(params![hash, before])?)
        })
    }

    /// Cancel the invoice of `hash`, recording `outcome` for the provider
    /// it was asked of, as the cancelation is: none for what is not its
    /// doing.
    fn cancel_invoice_via(
        &self,
        hash: &[u8; 32],
        reason: &str,
        outcome: Option<Outcome>,
    ) -> Result<(), Error> {
        tracing::warn!(hash = %hex::encode(hash), reason, "invoice canceled");
        self.store.write(|tx| {
            let canceled = tx.execute(
                "UPDATE invoices SET canceled = ?2
                 WHERE hash = ?1 AND done_at IS NULL AND canceled IS NULL",
                params![hash, reason],
            )?;
            if let (1, Some(outcome), Some((provider, _))) = (canceled, outcome, via(tx, hash)?) {
                market::record(tx, ProviderKind::Receive, &provider, outcome, now())?;
            }
            Ok(())
        })
    }

    /// The invoices asked for, newest first.
    pub fn invoices(&self) -> Result<Vec<Invoice>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(&format!(
                "{INVOICES} ORDER BY i.created_at DESC, i.rowid DESC"
            ))?;
            let rows = stmt.query_map([], invoice_of)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    fn invoice_record(&self, hash: &[u8; 32]) -> Result<Invoice, Error> {
        self.store.read(|c| {
            c.query_row(&format!("{INVOICES} WHERE i.hash = ?1"), [hash], invoice_of)
                .optional()?
                .ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))
        })
    }

    /// When the last invoice the wallet's payer may still pay expires, in
    /// seconds since the Unix epoch: of those made and not paid, received
    /// or canceled, whose request reads as an invoice. None if none is.
    /// Past it no payment of its comes; one paid before is under way.
    pub fn payable_until(&self) -> Result<Option<i64>, Error> {
        let requests: Vec<String> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT request FROM invoices WHERE request IS NOT NULL AND lock IS NULL
                 AND done_at IS NULL AND canceled IS NULL",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        Ok(requests
            .iter()
            .filter_map(|request| Payable::read(request).ok())
            .map(|payable| payable.expires_at)
            .max())
    }

    /// The invoices under way, oldest first.
    pub(crate) fn open_invoices(&self) -> Result<Vec<[u8; 32]>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT hash FROM invoices WHERE done_at IS NULL AND canceled IS NULL
                 ORDER BY created_at, rowid",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

const INVOICES: &str = "SELECT i.hash, r.url, i.amount, i.request, i.done_at IS NOT NULL,
    i.canceled, i.created_at, i.lock, i.done_at, i.body
    FROM invoices i JOIN reach r ON r.hub = i.hub";

fn invoice_of(r: &Row<'_>) -> rusqlite::Result<Invoice> {
    let state = match (r.get::<_, bool>(4)?, r.get::<_, Option<String>>(5)?) {
        (_, Some(reason)) => InvoiceState::Canceled(reason),
        (true, None) => InvoiceState::Received,
        (false, None) => InvoiceState::Open,
    };
    Ok(Invoice {
        hash: hex::encode(r.get::<_, [u8; 32]>(0)?),
        hub: r.get(1)?,
        amount: crate::store::msat(r.get::<_, i64>(2)?),
        request: r.get(3)?,
        state,
        created_at: r.get(6)?,
        lock: r.get::<_, Option<[u8; 32]>>(7)?.map(hex::encode),
        received_at: r.get(8)?,
        memo: serde_json::from_str::<ReceiveRequest>(&r.get::<_, String>(9)?)
            .ok()
            .and_then(|asked| asked.memo),
    })
}
