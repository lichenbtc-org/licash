use super::*;
mod app;
mod code;
mod delivery;
mod invoices;
pub use app::verify_receipt_proof;
use licash::receipt::{INVOICE_BYTES, ORDER_BYTES};

pub(super) const SIGNATURE_ONLY: &[u8] = b"licash/signature-only/v1";

pub(super) fn record_condition(
    tx: &rusqlite::Transaction<'_>,
    id: &ProposalId,
    data: &[u8],
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO receipt_orders(id,data) VALUES(?1,?2)",
        params![id.as_bytes(), data],
    )?;
    Ok(())
}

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
        self.issue_invoice(url, amount, description, expiry, false, None)
            .await
    }

    async fn receipt_order(
        &self,
        url: &str,
        recipient: Address,
        amount: Msat,
        description: [u8; 32],
        expiry: Option<u32>,
        feature: &str,
    ) -> Result<(Order, Info), Error> {
        let info = self.hub_info(url).await?;
        let locks = info
            .locks
            .as_ref()
            .filter(|_| info.features.iter().any(|f| f == feature))
            .ok_or_else(|| Error::Invalid(format!("hub does not support {feature}")))?;
        let depth = locks.min_depth.max(1);
        let expiry = match expiry {
            Some(_) => self.lock_expiry(url, locks, depth, expiry)?,
            None => {
                let day = locks.height.saturating_add(self.network().blocks_a_day());
                self.lock_expiry(url, locks, depth, None)?.min(day)
            }
        };
        let sets = info.keysets().map_err(|p| unavailable(url, p))?;
        let keyset = sets
            .first()
            .ok_or_else(|| unavailable(url, "no receipt keyset"))?;
        let order = Order::new(
            recipient,
            *keyset.id(),
            self.network(),
            expiry,
            amount,
            description,
        );
        Ok((order, info))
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
        let (order, _) = self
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
            record_condition(tx, &prepared.id, data)?;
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
            self.order_owner(invoice.order())?,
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
        self.claim_signature(url, id, order.amount, &sig).await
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

    fn order_data(&self, id: &ProposalId) -> Result<Option<Vec<u8>>, Error> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT data FROM receipt_orders WHERE id=?1",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    fn saved_signature_terms(&self, id: &ProposalId) -> Result<SignatureTerms, Error> {
        let (hub, request): (i64, String) = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT hub, request FROM locks WHERE id=?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        let request: licash_api::Lock = serde_json::from_str(&request).map_err(invalid)?;
        let keys = self.keysets(hub)?;
        let (signed, _) = request
            .decode(|k| keys.iter().find(|s| s.id() == k))
            .map_err(invalid)?;
        if signed.proposal().id() != *id {
            return Err(Error::Invalid("wrong stored lock".into()));
        }
        secret_terms(signed.proposal())?
            .signature()
            .cloned()
            .ok_or_else(|| Error::Invalid("expected a signature lock".into()))
    }

    /// Recover a receipt or a third party's approval from a disputed
    /// refund's public disclosure, independently of the hub.
    pub fn recover_receipt(&self, id: &ProposalId, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > licash::disclosure::BYTES || !bytes.len().is_multiple_of(32) {
            return Ok(());
        }
        let Some(data) = self.order_data(id)? else {
            return Ok(());
        };
        let mut signatures = bytes
            .windows(64)
            .step_by(32)
            .map(|s| Signature(s.try_into().expect("64 bytes")));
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
                signatures.find(|sig| order.verify_acceptance(id, sig).is_ok())
            }
            _ if data == SIGNATURE_ONLY => {
                let terms = self.saved_signature_terms(id)?;
                signatures.find(|sig| terms.pays(id, sig))
            }
            _ => return Err(Error::Invalid("unknown receipt order".into())),
        };
        if let Some(sig) = sig {
            self.store.write(|tx| record_acceptance(tx, id, sig))?;
        }
        Ok(())
    }

    /// Approval of an outgoing signature lock from settlement or Bitcoin.
    /// The signer need not be the recipient. Use [`Wallet::signed_receipt`]
    /// to verify a receipt against a recipient's order.
    pub fn signature_for_lock(&self, id: &str) -> Result<Option<Signature>, Error> {
        let id = payment_id(id)?;
        let Some(sig) = self.acceptance(&id)? else {
            return Ok(None);
        };
        if !self.saved_signature_terms(&id)?.pays(&id, &sig) {
            return Err(Error::Invalid("invalid lock signature".into()));
        }
        if let LockState::Paid(digest) = self.lock_record(&id)?.state {
            if sha256::Hash::hash(&sig.0).to_byte_array() != digest {
                return Err(Error::Invalid("lock signature digest mismatch".into()));
            }
        }
        Ok(Some(sig))
    }

    /// The recipient's signed acceptance of an order from settlement or Bitcoin.
    /// A generic signature lock carries no receipt.
    pub fn signed_receipt(&self, id: &str) -> Result<Option<Signature>, Error> {
        let id = payment_id(id)?;
        let stored = self.acceptance(&id)?;
        let secret = match self.lock_record(&id)?.state {
            LockState::Paid(secret) => Some(secret),
            _ if stored.is_some() => None,
            _ => return Ok(None),
        };
        let Some(data) = self.order_data(&id)? else {
            return Ok(None);
        };
        if data == SIGNATURE_ONLY {
            return Ok(None);
        }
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
