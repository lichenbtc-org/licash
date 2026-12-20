use super::*;
mod app;
mod delivery;
pub use app::verify_receipt_proof;
use licash::receipt::{INVOICE_BYTES, ORDER_BYTES};

fn check_unused(c: &rusqlite::Connection, data: &[u8]) -> Result<(), Error> {
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM receipt_orders WHERE data=?1)",
        [data],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Invalid("already attempted this invoice".into()));
    }
    Ok(())
}

pub(super) enum Proof<'a> {
    Secret([u8; 32]),
    Signature(Signature),
    Invoice(&'a Invoice, Signature),
}

impl Proof<'_> {
    pub(super) fn check(&self, proposal: &Proposal, terms: &LockTerms) -> Result<[u8; 32], Error> {
        match self {
            Self::Signature(sig)
                if terms
                    .signature()
                    .is_some_and(|t| t.pays(&proposal.id(), sig)) =>
            {
                Ok(sha256::Hash::hash(&sig.0).to_byte_array())
            }
            Self::Invoice(invoice, sig)
                if terms.point().is_some_and(|p| {
                    p.profile() == invoice.order().profile && p.expiry() == invoice.order().expiry
                }) && proposal.keyset_id() == &invoice.order().keyset =>
            {
                invoice.verify_receipt(sig)?;
                Ok(sig.0[32..].try_into().expect("scalar"))
            }
            Self::Secret(z) if terms.signature().is_none() => Ok(*z),
            _ => Err(Error::Invalid("receipt does not match this lock".into())),
        }
    }

    pub(super) fn exact(&self) -> bool {
        !matches!(self, Self::Secret(_))
    }

    pub(super) fn record(
        &self,
        tx: &rusqlite::Transaction<'_>,
        id: &ProposalId,
    ) -> Result<(), Error> {
        match self {
            Self::Signature(sig) => {
                record_acceptance(tx, id, *sig)?;
            }
            Self::Invoice(invoice, sig) => {
                let selected = tx.execute(
                    "UPDATE receipt_invoices SET selected=?1 WHERE invoice=?2 AND signature=?3
                     AND (selected IS NULL OR selected=?1)",
                    params![
                        id.as_bytes(),
                        invoice.to_bytes().as_slice(),
                        sig.0.as_slice()
                    ],
                )?;
                if selected != 1 {
                    return Err(Error::Invalid(
                        "invoice missing or accepted on a different lock".into(),
                    ));
                }
            }
            Self::Secret(_) => {}
        }
        Ok(())
    }
}

pub(super) fn record_acceptance(
    tx: &rusqlite::Transaction<'_>,
    id: &ProposalId,
    sig: Signature,
) -> Result<[u8; 32], Error> {
    tx.execute(
        "INSERT INTO receipt_acceptances(id,signature) VALUES(?1,?2) ON CONFLICT DO NOTHING",
        params![id.as_bytes(), sig.0.as_slice()],
    )?;
    let stored: [u8; 64] = tx.query_row(
        "SELECT signature FROM receipt_acceptances WHERE id=?1",
        [id.as_bytes()],
        |r| r.get(0),
    )?;
    if stored != sig.0 {
        return Err(Error::Invalid(
            "different acceptance already recorded".into(),
        ));
    }
    Ok(sha256::Hash::hash(&stored).to_byte_array())
}

impl<T: Transport> Wallet<T> {
    /// Create a single-use invoice. Keep the signature private until explicit acceptance.
    pub async fn receipt_invoice(
        &self,
        url: &str,
        amount: Msat,
        description: [u8; 32],
        expiry: Option<u32>,
    ) -> Result<Invoice, Error> {
        let order = self
            .receipt_order(
                url,
                self.address(),
                amount,
                description,
                expiry,
                FEATURE_POINT_LOCKS,
            )
            .await?;
        let (invoice, sig) = Invoice::issue(order, &self.owner)?;
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO receipt_invoices(invoice,signature) VALUES(?1,?2)",
                params![invoice.to_bytes().as_slice(), sig.0.as_slice()],
            )?;
            Ok(())
        })?;
        Ok(invoice)
    }

    async fn receipt_order(
        &self,
        url: &str,
        recipient: Address,
        amount: Msat,
        description: [u8; 32],
        expiry: Option<u32>,
        feature: &str,
    ) -> Result<Order, Error> {
        let info = self.hub_info(url).await?;
        let locks = info
            .locks
            .as_ref()
            .filter(|_| info.features.iter().any(|f| f == feature))
            .ok_or_else(|| Error::Invalid(format!("hub does not support {feature}")))?;
        let expiry = self.lock_expiry(url, locks, locks.min_depth.max(1), expiry)?;
        let sets = info.keysets().map_err(|p| unavailable(url, p))?;
        let keyset = sets
            .first()
            .ok_or_else(|| unavailable(url, "no receipt keyset"))?;
        Ok(Order::new(
            recipient,
            *keyset.id(),
            self.network(),
            expiry,
            amount,
            description,
        ))
    }

    /// Lock payment to a signed invoice. Its acceptance identifies the order.
    pub async fn pay_receipt_invoice(&self, url: &str, invoice: &Invoice) -> Result<Lock, Error> {
        self.send_receipt_order(
            url,
            invoice.order(),
            Condition::Point(invoice.point()?),
            &invoice.to_bytes(),
            None,
            Pays::Nothing,
        )
        .await
    }

    /// Require acceptance of this exact proposal by the recipient of a static address.
    pub async fn send_for_receipt(
        &self,
        url: &str,
        payee: Address,
        amount: Msat,
        description: [u8; 32],
        expiry: Option<u32>,
    ) -> Result<(Lock, Order), Error> {
        let order = self
            .receipt_order(
                url,
                payee,
                amount,
                description,
                expiry,
                licash_api::FEATURE_SIGNATURE_LOCKS,
            )
            .await?;
        let lock = self
            .send_receipt_order(
                url,
                &order,
                Condition::Signature(order.signature_key()?, order.commitment()),
                &order.to_bytes(),
                None,
                Pays::Nothing,
            )
            .await?;
        Ok((lock, order))
    }

    async fn send_receipt_order(
        &self,
        url: &str,
        order: &Order,
        condition: Condition,
        data: &[u8],
        description: Option<&str>,
        pays: Pays<'_>,
    ) -> Result<Lock, Error> {
        let url = hub_url(url)?;
        self.store.read(|c| check_unused(c, data))?;
        let (hub, info) = self.refresh_info(&url).await?;
        if order.profile != self.network()
            || !self.keysets(hub)?.iter().any(|k| k.id() == &order.keyset)
        {
            return Err(Error::Invalid("wrong receipt network or keyset".into()));
        }
        let prepared = self
            .prepare_lock(
                (&url, hub, &info),
                &order.recipient,
                order.amount,
                condition,
                Some(order.expiry),
                pays,
                None,
            )
            .await?;
        let request: licash_api::Lock = serde_json::from_str(&prepared.request).map_err(invalid)?;
        if request.keyset.0 != order.keyset {
            return Err(Error::Invalid(
                "selected notes under a different keyset".into(),
            ));
        }
        let offer = if let Some(description) = description {
            let text = app::Offer {
                url: url.clone(),
                id: Some(hex::encode(prepared.id.as_bytes())),
                data: hex::encode(data),
                description: description.to_owned(),
            }
            .text()?;
            let notice = self.seal_receipt(&prepared, &url, &order.recipient, &text)?;
            Some((text, notice))
        } else {
            None
        };
        self.store.write(|tx| {
            check_unused(tx, data)?;
            prepared.record(tx)?;
            tx.execute(
                "INSERT INTO receipt_orders(id,data) VALUES(?1,?2)",
                params![prepared.id.as_bytes(), data],
            )?;
            if let Some((text, notice)) = offer {
                tx.execute(
                    "INSERT INTO receipt_offers(id,text,pending,incoming) VALUES(?1,?2,?3,0)",
                    params![prepared.id.as_bytes(), text, notice],
                )?;
            }
            Ok(())
        })?;
        self.send_lock(&url, &prepared).await
    }

    /// Accept an invoice payment after checking its exact amount, deadline and certificate.
    /// With no protective contract or installed guard, this trusts the hub to issue.
    pub async fn accept_receipt_invoice(
        &self,
        url: &str,
        id: &str,
        invoice: &Invoice,
    ) -> Result<Received, Error> {
        let sig = self.store.read(|c| {
            Ok(Signature(c.query_row(
                "SELECT signature FROM receipt_invoices WHERE invoice=?1",
                [invoice.to_bytes().as_slice()],
                |r| r.get(0),
            )?))
        })?;
        self.claim_proof(
            url,
            id,
            Proof::Invoice(invoice, sig),
            Reveal::Margin,
            Some(invoice.order().amount),
            0,
            None,
        )
        .await
    }

    /// Accept a conditional payment addressed to this wallet.
    /// With no protective contract or installed guard, this trusts the hub to issue.
    pub async fn accept_receipt_order(
        &self,
        url: &str,
        id: &str,
        order: &Order,
    ) -> Result<Received, Error> {
        let source = payment_id(id)?;
        let (_, _, _, view) = self.lock_view(&hub_url(url)?, &source).await?;
        let sig = match self.acceptance(&source)? {
            Some(sig) => {
                order.verify_acceptance(&source, &sig)?;
                sig
            }
            None => order.accept(&self.owner, &view.proposal)?,
        };
        self.claim_proof(
            url,
            id,
            Proof::Signature(sig),
            Reveal::Margin,
            Some(order.amount),
            0,
            None,
        )
        .await
    }

    /// Retry an already disclosed signature. Require a local record of disclosure.
    pub async fn claim_signature_revealed(
        &self,
        url: &str,
        id: &str,
        signature: &Signature,
    ) -> Result<Received, Error> {
        if self.acceptance(&payment_id(id)?)? != Some(*signature) {
            return Err(Error::Invalid("signature was not disclosed".into()));
        }
        self.claim_proof(
            url,
            id,
            Proof::Signature(*signature),
            Reveal::Public,
            None,
            0,
            None,
        )
        .await
    }

    fn acceptance(&self, id: &ProposalId) -> Result<Option<Signature>, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT signature FROM receipt_acceptances WHERE id=?1",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?
            .map(Signature))
        })
    }

    /// Recover a signed acceptance from the public disclosure of a disputed
    /// refund, independently of the hub's private evidence or availability.
    pub fn recover_receipt(&self, id: &ProposalId, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > licash::disclosure::BYTES || !bytes.len().is_multiple_of(32) {
            return Ok(());
        }
        let data: Option<Vec<u8>> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT data FROM receipt_orders WHERE id=?1",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let Some(data) = data else { return Ok(()) };
        let sig = match data.len() {
            INVOICE_BYTES => {
                let inv = Invoice::from_bytes(&data)?;
                bytes
                    .as_chunks::<32>()
                    .0
                    .iter()
                    .find_map(|s| inv.complete(s).ok())
            }
            ORDER_BYTES => {
                let order = Order::from_bytes(&data)?;
                bytes
                    .windows(64)
                    .step_by(32)
                    .map(|s| Signature(s.try_into().expect("64 bytes")))
                    .find(|sig| order.verify_acceptance(id, sig).is_ok())
            }
            _ => return Err(Error::Invalid("unknown receipt order".into())),
        };
        if let Some(sig) = sig {
            self.store.write(|tx| record_acceptance(tx, id, sig))?;
        }
        Ok(())
    }

    /// The signed acceptance from settlement or from Bitcoin.
    pub fn signed_receipt(&self, id: &str) -> Result<Option<Signature>, Error> {
        let id = payment_id(id)?;
        let stored = self.acceptance(&id)?;
        let secret = match self.lock_record(&id)?.state {
            LockState::Paid(secret) => Some(secret),
            _ if stored.is_some() => None,
            _ => return Ok(None),
        };
        let data: Vec<u8> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT data FROM receipt_orders WHERE id=?1",
                [id.as_bytes()],
                |r| r.get(0),
            )?)
        })?;
        match data.len() {
            INVOICE_BYTES => {
                let inv = Invoice::from_bytes(&data)?;
                if let Some(s) = secret {
                    return Ok(Some(inv.complete(&s)?));
                }
                if let Some(sig) = stored {
                    inv.verify_receipt(&sig)?;
                }
                Ok(stored)
            }
            ORDER_BYTES => {
                let sig =
                    stored.ok_or_else(|| Error::Invalid("missing receipt signature".into()))?;
                Order::from_bytes(&data)?.verify_acceptance(&id, &sig)?;
                if secret.is_some_and(|s| sha256::Hash::hash(&sig.0).to_byte_array() != s) {
                    return Err(Error::Invalid("receipt digest mismatch".into()));
                }
                Ok(Some(sig))
            }
            _ => Err(Error::Invalid("unknown receipt order".into())),
        }
    }
}
