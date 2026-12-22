use super::*;
use crate::{HubId, PaymentCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Hubs,
    Invoice {
        url: String,
        amount_msat: u64,
        description: String,
        #[serde(default)]
        one_time: bool,
        expiry: Option<u32>,
    },
    Invoices,
    Inspect {
        text: String,
    },
    Preview {
        text: Option<String>,
        url: Option<String>,
        code: Option<String>,
        amount_msat: Option<u64>,
        description: Option<String>,
        expiry: Option<u32>,
    },
    Pay {
        text: String,
        max_fee_msat: Option<u64>,
        max_locked_msat: Option<u64>,
        expiry: Option<u32>,
    },
    Send {
        url: String,
        code: String,
        amount_msat: u64,
        description: String,
        max_fee_msat: Option<u64>,
        max_locked_msat: Option<u64>,
        expiry: Option<u32>,
    },
    Accept {
        text: String,
    },
    List,
    Sync {
        #[serde(default)]
        accept: bool,
    },
    Local,
}

fn plain_reason(why: &Unprotected) -> &'static str {
    match why {
        Unprotected::NoChain => "Waiting for your wallet to check the chain.",
        Unprotected::Unclaimable => "Your contracts can't protect this payment.",
        Unprotected::Unknown => "Couldn't check this payment. Try again.",
    }
}

pub(super) const LEGACY_RECEIPT: &str = "licash-receipt:";
pub(super) const LEGACY_PROOF: &str = "licash-proof:";
/// The most bytes of the legacy text of an offer: a notice's text.
pub(super) const MAX_TEXT: usize = 1518;

/// Whether `text` is a proof, of either form, rather than an offer.
fn is_proof(text: &str) -> bool {
    text.trim().starts_with(LEGACY_PROOF) || code::is_proof(text)
}

/// Verify an exported receipt, in its legacy or its compact text, without
/// opening a wallet or contacting a hub.
pub fn verify_receipt_proof(text: &str) -> Result<Value, Error> {
    let (offer, signature) = Offer::parse_proof(text)?;
    in_order(&offer.description)?;
    offer.verify_proof(&signature)
}

/// `value` with the legacy offer and proof texts of its `text` and
/// `receipt` fields, at any depth, as compact codes. One that does not
/// convert is left as it is.
fn compact_texts(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(compact_texts),
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                match (key.as_str(), &*field) {
                    ("text" | "receipt", Value::String(text)) => {
                        if let Some(compact) = code::compact(text) {
                            *field = Value::String(compact);
                        }
                    }
                    _ => compact_texts(field),
                }
            }
        }
        _ => {}
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    pub url: String,
    pub id: Option<String>,
    pub data: String,
    pub description: String,
}

fn description_hash(text: &str) -> Result<[u8; 32], Error> {
    if text.len() > 160 || text.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "description must fit 160 bytes of plain text".into(),
        ));
    }
    Ok(sha256::Hash::hash(text.as_bytes()).to_byte_array())
}

/// `text`, of a description to sign or signed and given to the wallet,
/// refused if it has a character reordering text, as a payment note is
/// ([`crate::payment_note::reorders`]). One the wallet stored before it
/// refused them is read all the same.
fn in_order(text: &str) -> Result<(), Error> {
    if text.chars().any(crate::payment_note::reorders) {
        return Err(Error::Invalid(
            "description must have no characters reordering text".into(),
        ));
    }
    Ok(())
}

pub(super) fn bad() -> Error {
    Error::Invalid("invalid receipt payment code".into())
}

impl Offer {
    fn attribution(&self) -> &'static str {
        if self.data.len() == 2 * INVOICE_BYTES {
            "invoice"
        } else {
            "offer"
        }
    }

    /// The signature and the offer of the legacy or compact text of a proof.
    pub(super) fn parse_proof(text: &str) -> Result<(Self, Signature), Error> {
        let text = text.trim();
        let Some(proof) = text.strip_prefix(LEGACY_PROOF) else {
            return match code::read(text, true)? {
                (offer, Some(signature)) => Ok((offer, signature)),
                _ => Err(bad()),
            };
        };
        let (signature, offer) = proof.split_once(':').ok_or_else(bad)?;
        let mut sig = Signature([0; 64]);
        hex::decode_to_slice(signature, &mut sig.0).map_err(invalid)?;
        Ok((Self::parse_legacy(offer)?, sig))
    }

    fn verify_proof(&self, sig: &Signature) -> Result<Value, Error> {
        let (order, invoice) = self.details()?;
        let id = match invoice {
            Some(invoice) => {
                invoice.verify_receipt(sig)?;
                hex::encode(order.reference)
            }
            None => {
                let id = self.id.as_deref().ok_or_else(bad)?;
                order.verify_acceptance(&payment_id(id)?, sig)?;
                id.to_owned()
            }
        };
        Ok(
            json!({"kind":"proof","attribution":self.attribution(),"id":id,
            "recipient":hex::encode(order.recipient.to_bytes()),"amount_msat":order.amount.msat(),
            "description":self.description,"expiry":order.expiry,"url":hex::encode(order.keyset)}),
        )
    }

    pub(super) fn text(&self) -> Result<String, Error> {
        Ok(format!(
            "{LEGACY_RECEIPT}{}",
            serde_json::to_string(self).map_err(invalid)?
        ))
    }

    /// The offer of the legacy or the compact text of one.
    pub(super) fn parse(text: &str) -> Result<Self, Error> {
        match text.trim().starts_with(LEGACY_RECEIPT) {
            true => Self::parse_legacy(text),
            false => Ok(code::read(text, false)?.0),
        }
    }

    /// [`Offer::parse`] of a text given to the wallet, not one it stored.
    pub(super) fn given(text: &str) -> Result<Self, Error> {
        let offer = Self::parse(text)?;
        in_order(&offer.description)?;
        Ok(offer)
    }

    /// The offer of the legacy text of one, its id in lowercase, as the
    /// wallet writes every id, whatever the text says.
    pub(super) fn parse_legacy(text: &str) -> Result<Self, Error> {
        if text.len() > MAX_TEXT {
            return Err(bad());
        }
        let mut offer: Self =
            serde_json::from_str(text.trim().strip_prefix(LEGACY_RECEIPT).ok_or_else(bad)?)
                .map_err(invalid)?;
        offer.check()?;
        if let Some(id) = &mut offer.id {
            id.make_ascii_lowercase();
        }
        Ok(offer)
    }

    /// Refused unless the offer has an id, or is an invoice.
    pub(super) fn check(&self) -> Result<(), Error> {
        if let Some(id) = &self.id {
            payment_id(id)?;
        } else if self.data.len() != 2 * INVOICE_BYTES {
            return Err(bad());
        }
        Ok(())
    }

    /// The order signed, whatever the description says.
    fn order(&self) -> Result<(Order, Option<Invoice>), Error> {
        let data = hex::decode(&self.data).map_err(invalid)?;
        match data.len() {
            INVOICE_BYTES => {
                let invoice = Invoice::from_bytes(&data)?;
                Ok((invoice.order().clone(), Some(invoice)))
            }
            ORDER_BYTES => Ok((Order::from_bytes(&data)?, None)),
            _ => Err(bad()),
        }
    }

    pub(super) fn details(&self) -> Result<(Order, Option<Invoice>), Error> {
        let (order, invoice) = self.order()?;
        if order.description != description_hash(&self.description)? {
            return Err(bad());
        }
        Ok((order, invoice))
    }
}

impl<T: Transport> Wallet<T> {
    /// The highest chain height known: the one `info` reports of its hub,
    /// or the wallet's own tip. None if neither is known.
    fn known_height(&self, info: Option<&Info>) -> Result<Option<u32>, Error> {
        let reported = info.and_then(|i| i.locks.as_ref()).map(|l| l.height);
        Ok(reported.max(self.tip()?))
    }

    /// What the trusted hub known at `url` last said of itself.
    fn receipt_hub(&self, url: &str) -> Result<Info, Error> {
        let urls = self.hub_urls(url)?;
        self.hubs()?
            .into_iter()
            .find(|(u, _)| urls.contains(u))
            .map(|(_, i)| i)
            .ok_or_else(|| Error::Invalid("choose a trusted hub for this receipt".into()))
    }

    /// The URL the wallet reaches the trusted hub of `offer` at: the one it
    /// knows at the offer's URL, or else the one whose keyset the offer is
    /// signed under, as its other party may know the hub by a URL this
    /// wallet does not. None if it is of no hub trusted.
    pub(super) fn offer_hub(&self, offer: &Offer) -> Result<Option<String>, Error> {
        let known = self.hub_urls(&offer.url).unwrap_or_default();
        if let Some((url, _)) = self.hubs()?.into_iter().find(|(u, _)| known.contains(u)) {
            return Ok(Some(url));
        }
        let Ok((order, _)) = offer.order() else {
            return Ok(None);
        };
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT r.url FROM keysets k JOIN hubs h ON h.id = k.hub
                 JOIN reach r ON r.hub = h.id WHERE k.id = ?1 AND h.trusted = 1",
                [order.keyset],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// `offer` with the URL this wallet reaches its hub at
    /// ([`Wallet::offer_hub`]), left as it is if of no hub trusted.
    fn at_hub(&self, mut offer: Offer) -> Result<Offer, Error> {
        if let Some(url) = self.offer_hub(&offer)? {
            offer.url = url;
        }
        Ok(offer)
    }

    pub(super) async fn inspect_offer(&self, offer: &Offer) -> Result<Value, Error> {
        let info = self.receipt_hub(&offer.url)?;
        let (order, invoice) = offer.details()?;
        if order.profile != self.network()
            || !info
                .keysets()
                .map_err(|p| unavailable(&offer.url, p))?
                .iter()
                .any(|k| k.id() == &order.keyset)
        {
            return Err(bad());
        }
        let (state, protection) = if let Some(id) = &offer.id {
            if !self.owns_order(&order)? {
                return Err(bad());
            }
            let owner = self.order_owner(&order)?;
            self.review_incoming(
                &offer.url,
                &payment_id(id)?,
                &order,
                invoice.as_ref(),
                owner,
            )
            .await?
        } else {
            ("pending", String::new())
        };
        Ok(
            json!({"amount_msat":order.amount.msat(),"expiry":order.expiry,"description":offer.description,
            "id":offer.id,"attribution":offer.attribution(),"kind":if offer.id.is_some(){"offer"}else{"invoice"},"url":offer.url,"state":state,"protection":protection,
            "height":self.known_height(Some(&info))?}),
        )
    }

    async fn review_incoming(
        &self,
        url: &str,
        id: &ProposalId,
        order: &Order,
        invoice: Option<&Invoice>,
        owner: Option<u32>,
    ) -> Result<(&'static str, String), Error> {
        let (_, info, keyset, view) = self.lock_view(url, id).await?;
        let terms = secret_terms(&view.proposal)?;
        let (expiry, depth) = horizon(terms);
        let amount = Msat::checked_sum(
            self.received(&keyset, &view.proposal, owner)?
                .iter()
                .filter(|r| r.branch == Branch::Pay)
                .map(|r| r.derivation.amount()),
        );
        if *keyset.id() != order.keyset || amount != Some(order.amount) || expiry != order.expiry {
            return Err(bad());
        }
        let guard = if let Some(inv) = invoice {
            if point_of(terms) != Some(inv.point()?.0) {
                return Err(bad());
            }
            let selected: Option<[u8; 32]> = self.store.read(|c| {
                c.query_row(
                    "SELECT selected FROM receipt_invoices WHERE invoice=?1",
                    [inv.to_bytes().as_slice()],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(bad)
            })?;
            if selected.is_some_and(|other| other != *id.as_bytes()) {
                return Ok((
                    "duplicate",
                    "Another payment was already accepted for this invoice.".into(),
                ));
            }
            self.point_lock_guard()
        } else {
            let signature = terms.signature().ok_or_else(bad)?;
            if *signature != order.signature_terms(*signature.checkpoint(), depth)? {
                return Err(bad());
            }
            self.signature_guard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        };
        if view.settled == Some(Settled::Refund) || self.released(id)?.is_some() {
            return Ok(("expired", String::new()));
        }
        if self.received_at(id)?.is_some() {
            return Ok(("paid", String::new()));
        }
        if self.owes(id)? {
            return Ok((
                "pending",
                "You have already signed. Retry to collect the payment.".into(),
            ));
        }
        let anchor = view.checkpoint.as_ref().ok_or_else(bad)?;
        let own = self.tip()?;
        let tip = info
            .locks
            .ok_or_else(bad)?
            .height
            .max(own.unwrap_or_default());
        if tip.saturating_add(CLAIM_MARGIN) >= expiry {
            return Ok(("expired", String::new()));
        }
        if view.signatures.is_none() {
            return Err(bad());
        }
        match self
            .protection_known(url, &keyset, anchor, (expiry, depth), tip, guard)
            .await
        {
            Err((why, error)) => {
                tracing::warn!(%url, "payment {} not reviewed: {error}", hex::encode(id.as_bytes()));
                Ok(("unknown", plain_reason(&why).into()))
            }
            Ok(true) if own.is_none() => {
                Ok(("unknown", plain_reason(&Unprotected::NoChain).into()))
            }
            Ok(true) if expiry - tip < PROTECTED_MARGIN => Ok(("expired", String::new())),
            Ok(true) => Ok((
                "pending",
                "Any amount beyond your contract capacity depends on the hub.".into(),
            )),
            Ok(false) => Ok((
                "pending",
                "You trust the hub for this entire payment until settlement.".into(),
            )),
        }
    }

    fn received_at(&self, id: &ProposalId) -> Result<Option<i64>, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT received_at FROM receipts WHERE id=?1",
                [id.as_bytes()],
                |row| row.get(0),
            )
            .optional()?)
        })
    }

    async fn static_offer(
        &self,
        url: String,
        code: String,
        amount_msat: u64,
        description: String,
        expiry: Option<u32>,
    ) -> Result<(Offer, Info), Error> {
        in_order(&description)?;
        let hub = self.receipt_hub(&url)?;
        let payment = code.trim().parse::<PaymentCode>()?;
        let code = payment.licash.ok_or_else(bad)?;
        if code.network != self.network()
            || (!code.hubs.is_empty() && !code.hubs.contains(&HubId::of(&hub.address)))
            || payment.amount.is_some_and(|a| a.msat() != amount_msat)
            || payment.reference.is_some()
            || code.address == self.address()
            || self.code_owner(&code.address)?.is_some()
        {
            return Err(bad());
        }
        let (order, info) = self
            .receipt_order(
                &url,
                code.address,
                Msat::from_msat(amount_msat),
                description_hash(&description)?,
                expiry,
                licash_api::FEATURE_SIGNATURE_LOCKS,
            )
            .await?;
        let offer = Offer {
            url,
            id: None,
            data: hex::encode(order.to_bytes()),
            description,
        };
        Ok((offer, info))
    }

    async fn preview(&self, offer: Offer, fetched: Option<Info>) -> Result<Value, Error> {
        if offer.id.is_some() {
            return Err(bad());
        }
        self.receipt_hub(&offer.url)?;
        let (order, invoice) = offer.details()?;
        if order.profile != self.network() || self.owns_order(&order)? {
            return Err(bad());
        }
        if let Some(inv) = &invoice {
            self.store.read(|c| check_unused(c, &inv.to_bytes()))?;
        }
        let info = match fetched {
            Some(info) => info,
            None => self.hub_info(&offer.url).await?,
        };
        let (hub, known) = self.hub(&offer.url)?;
        let feature = if invoice.is_some() {
            FEATURE_POINT_LOCKS
        } else {
            licash_api::FEATURE_SIGNATURE_LOCKS
        };
        if info.address != known.address || !info.features.iter().any(|f| f == feature) {
            return Err(Error::Invalid(
                "This hub cannot take this receipt payment.".into(),
            ));
        }
        let locks = info.locks.as_ref().ok_or_else(bad)?;
        self.lock_expiry(
            &offer.url,
            locks,
            locks.min_depth.max(1),
            Some(order.expiry),
        )?;
        let fees = self.agreed_fees(hub, &offer.url, &info)?;
        let amount = order.amount;
        let (keyset, fee, locked) =
            match self.direct_lock(hub, amount, order.recipient == info.address, &fees, None)? {
                Some((keyset, selected)) => (keyset, selected.fee, selected.total),
                None => {
                    let lock_fee = fees.locking().due(1);
                    let want = amount.saturating_add(lock_fee);
                    let (keyset, split) = self.select(hub, want, 1, &fees.spending())?;
                    (keyset, lock_fee.saturating_add(split.fee), want)
                }
            };
        if *keyset.id() != order.keyset || locked <= fees.refunding().due(1) {
            return Err(bad());
        }
        Ok(
            json!({"url":offer.url, "amount_msat":amount.msat(), "fee_msat":fee.msat(),
            "locked_msat":locked.msat(), "expiry":order.expiry,
            "height":self.known_height(Some(&info))?}),
        )
    }

    async fn hand_over(
        &self,
        offer: Offer,
        fee: Option<u64>,
        locked: Option<u64>,
        expiry: Option<u32>,
    ) -> Result<Value, Error> {
        let (order, invoice) = offer.details()?;
        let pays = match (fee, locked, expiry) {
            (None, None, None) => Pays::Nothing,
            (Some(f), Some(l), Some(e)) if e == order.expiry => Pays::Receipt {
                max_fee: Msat::from_msat(f),
                max_locked: Msat::from_msat(l),
            },
            _ => return Err(review_again()),
        };
        let condition = match invoice {
            Some(invoice) => Condition::Point(invoice.point()?),
            None => Condition::Signature(order.signature_key()?, order.commitment()),
        };
        let lock = self
            .send_receipt_order(
                &offer.url,
                &order,
                condition,
                &hex::decode(offer.data).map_err(invalid)?,
                Some(&offer.description),
                pays,
            )
            .await?;
        let id = payment_id(&lock.id)?;
        let text: String = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT text FROM receipt_offers WHERE id=?1",
                [id.as_bytes()],
                |r| r.get(0),
            )?)
        })?;
        let delivered = self.mail_receipt(&offer.url, &id).await.is_ok();
        Ok(json!({"id":lock.id,"text":text,"expiry":order.expiry,"delivered":delivered}))
    }

    /// [`Wallet::receipt_action`] for an app: the same request, and the
    /// same answer but for the `text` and `receipt` fields (of a list's
    /// rows too, stored or new), which are compact codes
    /// (`licash:licashreceipt1..`, `licash:licashproof1..`) rather than
    /// the legacy JSON text. A request takes either form.
    pub async fn receipt_app_action(&self, request: &str) -> Result<String, Error> {
        let mut answer: Value =
            serde_json::from_str(&self.receipt_action(request).await?).map_err(invalid)?;
        compact_texts(&mut answer);
        Ok(answer.to_string())
    }

    /// Handle a receipt action from the native or browser wallet.
    pub async fn receipt_action(&self, request: &str) -> Result<String, Error> {
        let action: Action = serde_json::from_str(request).map_err(invalid)?;
        let result = match action {
            Action::Hubs => {
                let mut list = Vec::new();
                for (url, info) in self.hubs()? {
                    let supports = |feature| {
                        info.locks.is_some() && info.features.iter().any(|f| f == feature)
                    };
                    list.push(json!({
                        "url": url,
                        "invoices": supports(FEATURE_POINT_LOCKS),
                        "signatures": supports(licash_api::FEATURE_SIGNATURE_LOCKS),
                        "height": self.known_height(Some(&info))?,
                    }));
                }
                Value::Array(list)
            }
            Action::Invoice {
                url,
                amount_msat,
                description,
                one_time,
                expiry,
            } => {
                let hub = self.receipt_hub(&url)?;
                let amount = Msat::from_msat(amount_msat);
                in_order(&description)?;
                let digest = description_hash(&description)?;
                let inv = self
                    .issue_invoice(&url, amount, digest, expiry, one_time, Some(&description))
                    .await?;
                let text = Offer {
                    url,
                    id: None,
                    data: hex::encode(inv.to_bytes()),
                    description,
                }
                .text()?;
                json!({"text":text,"expiry":inv.order().expiry,
                    "height":self.known_height(Some(&hub))?})
            }
            Action::Invoices => self.invoice_list()?,
            Action::Inspect { text } if is_proof(&text) => {
                let (offer, signature) = Offer::parse_proof(&text)?;
                in_order(&offer.description)?;
                let mut proved = offer.verify_proof(&signature)?;
                let hub = self.receipt_hub(&self.at_hub(offer)?.url).ok();
                proved["height"] = json!(self.known_height(hub.as_ref())?);
                proved
            }
            Action::Inspect { text } => {
                self.inspect_offer(&self.at_hub(Offer::given(&text)?)?)
                    .await?
            }
            Action::Preview {
                text,
                url,
                code,
                amount_msat,
                description,
                expiry,
            } => {
                let (offer, info) = match (text, url, code, amount_msat, description) {
                    (Some(text), None, None, None, None) if expiry.is_none() => {
                        (self.at_hub(Offer::given(&text)?)?, None)
                    }
                    (None, Some(url), Some(code), Some(amount), Some(description)) => {
                        let (offer, info) = self
                            .static_offer(url, code, amount, description, expiry)
                            .await?;
                        (offer, Some(info))
                    }
                    _ => return Err(bad()),
                };
                self.preview(offer, info).await?
            }
            Action::Pay {
                text,
                max_fee_msat,
                max_locked_msat,
                expiry,
            } => {
                let offer = self.at_hub(Offer::given(&text)?)?;
                if offer.id.is_some() {
                    return Err(bad());
                }
                self.inspect_offer(&offer).await?;
                self.hand_over(offer, max_fee_msat, max_locked_msat, expiry)
                    .await?
            }
            Action::Send {
                url,
                code,
                amount_msat,
                description,
                max_fee_msat,
                max_locked_msat,
                expiry,
            } => {
                let (offer, _) = self
                    .static_offer(url, code, amount_msat, description, expiry)
                    .await?;
                self.hand_over(offer, max_fee_msat, max_locked_msat, expiry)
                    .await?
            }
            Action::Accept { text } => {
                let offer = Offer::given(&text)?;
                let text = offer.text()?;
                let offer = self.at_hub(offer)?;
                let review = self.inspect_offer(&offer).await?;
                let id = self.accept_reviewed(&offer, &text, &review).await?;
                json!({"id":id})
            }
            Action::List => self.receipt_list(true, false, false).await?,
            Action::Sync { accept } => self.receipt_list(true, true, accept).await?,
            Action::Local => self.receipt_list(false, true, false).await?,
        };
        Ok(result.to_string())
    }

    /// Accept the incoming `offer`, `review`ed, `text` its legacy text to
    /// store: refused unless it is pending.
    async fn accept_reviewed(
        &self,
        offer: &Offer,
        text: &str,
        review: &Value,
    ) -> Result<String, Error> {
        if review["state"] != "pending" {
            return Err(Error::Invalid(format!(
                "Cannot accept this payment. {}",
                review["protection"].as_str().unwrap_or_default()
            )));
        }
        let id = offer.id.as_deref().ok_or_else(bad)?;
        let (order, invoice) = offer.details()?;
        self.store.write(|tx| {
            tx.execute("INSERT INTO receipt_offers(id,text,incoming) VALUES(?1,?2,1) ON CONFLICT DO NOTHING",params![payment_id(id)?.as_bytes(),text])?;
            Ok(())
        })?;
        match invoice {
            Some(inv) => self.accept_receipt_invoice(&offer.url, id, &inv).await?,
            None => self.accept_receipt_order(&offer.url, id, &order).await?,
        };
        Ok(id.to_owned())
    }

    /// With `accept`, the payments of invoices she issued that are pending
    /// are accepted as the list is made: one that cannot be is left for her.
    async fn receipt_list(
        &self,
        sync: bool,
        delivery_status: bool,
        accept: bool,
    ) -> Result<Value, Error> {
        if sync {
            for (url, _) in self.hubs()? {
                let _ = self.collect_receipts(&url).await;
            }
        }
        let offers = self.store.read(|c| {
            let mut query = c.prepare(
                "SELECT text,incoming,pending IS NULL FROM receipt_offers ORDER BY rowid DESC",
            )?;
            let rows = query.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let mut list = Vec::new();
        for (text, incoming, mut delivered) in offers {
            let offer = Offer::parse(&text)?;
            let text = offer.text()?;
            let offer = self.at_hub(offer)?;
            let id = offer.id.as_deref().ok_or_else(bad)?;
            let pid = payment_id(id)?;
            let mut item = if incoming {
                let at = self.received_at(&pid)?;
                let mut checked = if sync && at.is_none() {
                    self.inspect_offer(&offer).await.ok()
                } else {
                    None
                };
                if accept && offer.details()?.1.is_some() {
                    if let Some(review) = checked.as_ref().filter(|r| r["state"] == "pending") {
                        if self.accept_reviewed(&offer, &text, review).await.is_ok() {
                            checked = self.inspect_offer(&offer).await.ok();
                        }
                    }
                }
                let at = self.received_at(&pid)?;
                let mut details = if let Some(mut item) = checked {
                    item["stale"] = json!(false);
                    item
                } else {
                    let (order, _) = offer.details()?;
                    json!({"kind":"offer","amount_msat":order.amount.msat(),"description":offer.description,
                        "expiry":order.expiry,"state":if at.is_some(){"paid"}else{"unknown"},"id":id,"stale":at.is_none()})
                };
                details["fee_msat"] = json!(0);
                details["at"] = json!(at);
                details
            } else {
                let mut lock = self.lock_record(&pid)?;
                let mut stale = matches!(lock.state, LockState::Locked | LockState::Requested);
                if sync && stale {
                    if let Ok(updated) = self.follow_lock(id).await {
                        lock = updated;
                        stale = false;
                    }
                    if !delivered && matches!(lock.state, LockState::Locked) {
                        delivered = self.mail_receipt(&offer.url, &pid).await.is_ok();
                    }
                }
                let state = match lock.state {
                    LockState::Paid(_) => "paid",
                    LockState::Refunded | LockState::Voided(_) => "refunded",
                    LockState::Abandoned(_) => "failed",
                    LockState::Refused(_) | LockState::Requested => "unknown",
                    LockState::Locked
                        if self.tip()?.is_some_and(|height| height >= lock.expiry) =>
                    {
                        "refunding"
                    }
                    LockState::Locked => "pending",
                };
                let receipt = self
                    .signed_receipt(id)?
                    .map(|s| format!("licash-proof:{}:{}", hex::encode(s.0), text));
                let fee = if state == "refunded" {
                    lock.cost.unwrap_or(Msat::ZERO)
                } else {
                    lock.fee
                };
                json!({"amount_msat":lock.amount.msat(),"description":offer.description,"expiry":lock.expiry,"state":state,"id":id,"receipt":receipt,
                    "fee_msat":fee.msat(),"at":lock.created_at,"stale":stale})
            };
            item["url"] = json!(offer.url);
            if delivery_status {
                item["delivered"] = json!(delivered);
            }
            item["text"] = json!(text);
            item["incoming"] = json!(incoming);
            item["attribution"] = json!(offer.attribution());
            list.push(item);
        }
        Ok(Value::Array(list))
    }
}
