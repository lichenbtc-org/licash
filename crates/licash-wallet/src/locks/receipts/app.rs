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
    },
    Inspect {
        text: String,
    },
    Pay {
        text: String,
    },
    Send {
        url: String,
        code: String,
        amount_msat: u64,
        description: String,
    },
    Accept {
        text: String,
    },
    List,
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

fn bad() -> Error {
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

    fn verify_proof(proof: &str) -> Result<Value, Error> {
        let (signature, text) = proof.split_once(':').ok_or_else(bad)?;
        let mut sig = Signature([0; 64]);
        hex::decode_to_slice(signature, &mut sig.0).map_err(invalid)?;
        let offer = Self::parse(text)?;
        let (order, invoice) = offer.details()?;
        let id = match invoice {
            Some(invoice) => {
                invoice.verify_receipt(&sig)?;
                hex::encode(order.reference)
            }
            None => {
                let id = offer.id.as_deref().ok_or_else(bad)?;
                order.verify_acceptance(&payment_id(id)?, &sig)?;
                id.to_owned()
            }
        };
        Ok(
            json!({"kind":"proof","attribution":offer.attribution(),"id":id,
            "recipient":hex::encode(order.recipient.to_bytes()),"amount_msat":order.amount.msat(),
            "description":offer.description,"expiry":order.expiry,"url":hex::encode(order.keyset)}),
        )
    }

    pub(super) fn text(&self) -> Result<String, Error> {
        Ok(format!(
            "licash-receipt:{}",
            serde_json::to_string(self).map_err(invalid)?
        ))
    }

    pub(super) fn parse(text: &str) -> Result<Self, Error> {
        if text.len() > 1518 {
            return Err(bad());
        }
        let offer: Self = serde_json::from_str(
            text.trim()
                .strip_prefix("licash-receipt:")
                .ok_or_else(bad)?,
        )
        .map_err(invalid)?;
        if let Some(id) = &offer.id {
            payment_id(id)?;
        } else if offer.data.len() != 2 * INVOICE_BYTES {
            return Err(bad());
        }
        Ok(offer)
    }

    pub(super) fn details(&self) -> Result<(Order, Option<Invoice>), Error> {
        let data = hex::decode(&self.data).map_err(invalid)?;
        let (order, invoice) = match data.len() {
            INVOICE_BYTES => {
                let invoice = Invoice::from_bytes(&data)?;
                (invoice.order().clone(), Some(invoice))
            }
            ORDER_BYTES => (Order::from_bytes(&data)?, None),
            _ => return Err(bad()),
        };
        if order.description != description_hash(&self.description)? {
            return Err(bad());
        }
        Ok((order, invoice))
    }
}

impl<T: Transport> Wallet<T> {
    fn receipt_hub(&self, url: &str) -> Result<Info, Error> {
        self.hubs()?
            .into_iter()
            .find(|(u, _)| u == url)
            .map(|(_, i)| i)
            .ok_or_else(|| Error::Invalid("choose a trusted hub for this receipt".into()))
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
        let mut state = "pending";
        if let Some(id) = &offer.id {
            if order.recipient != self.address() {
                return Err(bad());
            }
            let incoming = self.incoming(&offer.url, id).await?;
            if incoming.amount != order.amount || incoming.expiry != order.expiry {
                return Err(bad());
            }
            match invoice {
                Some(i) if incoming.point != Some(i.point()?.0) => return Err(bad()),
                None if incoming.hash != order.commitment() => return Err(bad()),
                _ => {}
            }
            state = match incoming.settled {
                Some(Settled::Pay) => "paid",
                Some(Settled::Refund) => "refunded",
                None if incoming.height >= incoming.expiry => "expired",
                None => "pending",
            };
        }
        Ok(
            json!({"amount_msat":order.amount.msat(),"expiry":order.expiry,"description":offer.description,
            "id":offer.id,"attribution":offer.attribution(),"kind":if offer.id.is_some(){"offer"}else{"invoice"},"url":offer.url,"state":state}),
        )
    }

    async fn hand_over(&self, offer: Offer) -> Result<Value, Error> {
        let (order, invoice) = offer.details()?;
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

    /// Handle a receipt action from the native or browser wallet.
    pub async fn receipt_action(&self, request: &str) -> Result<String, Error> {
        let action: Action = serde_json::from_str(request).map_err(invalid)?;
        let result = match action {
            Action::Hubs => {
                let hubs = self.hubs()?.into_iter().map(|(url, info)| {
                    let supports = |feature| {
                        info.locks.is_some() && info.features.iter().any(|f| f == feature)
                    };
                    json!({
                        "url": url,
                        "invoices": supports(FEATURE_POINT_LOCKS),
                        "signatures": supports(licash_api::FEATURE_SIGNATURE_LOCKS),
                    })
                });
                Value::Array(hubs.collect())
            }
            Action::Invoice {
                url,
                amount_msat,
                description,
            } => {
                self.receipt_hub(&url)?;
                let amount = Msat::from_msat(amount_msat);
                let digest = description_hash(&description)?;
                let inv = self.receipt_invoice(&url, amount, digest, None).await?;
                let text = Offer {
                    url,
                    id: None,
                    data: hex::encode(inv.to_bytes()),
                    description,
                }
                .text()?;
                json!({"text":text,"expiry":inv.order().expiry})
            }
            Action::Inspect { text } => match text.trim().strip_prefix("licash-proof:") {
                Some(proof) => Offer::verify_proof(proof)?,
                None => self.inspect_offer(&Offer::parse(&text)?).await?,
            },
            Action::Pay { text } => {
                let offer = Offer::parse(&text)?;
                if offer.id.is_some() {
                    return Err(bad());
                }
                self.inspect_offer(&offer).await?;
                self.hand_over(offer).await?
            }
            Action::Send {
                url,
                code,
                amount_msat,
                description,
            } => {
                let hub = self.receipt_hub(&url)?;
                let payment = code.trim().parse::<PaymentCode>()?;
                let code = payment.licash.ok_or_else(bad)?;
                if code.network != self.network()
                    || (!code.hubs.is_empty() && !code.hubs.contains(&HubId::of(&hub.address)))
                    || payment.amount.is_some_and(|a| a.msat() != amount_msat)
                {
                    return Err(bad());
                }
                let order = self
                    .receipt_order(
                        &url,
                        code.address,
                        Msat::from_msat(amount_msat),
                        description_hash(&description)?,
                        None,
                        licash_api::FEATURE_SIGNATURE_LOCKS,
                    )
                    .await?;
                let offer = Offer {
                    url,
                    id: None,
                    data: hex::encode(order.to_bytes()),
                    description,
                };
                self.hand_over(offer).await?
            }
            Action::Accept { text } => {
                let offer = Offer::parse(&text)?;
                self.inspect_offer(&offer).await?;
                let id = offer.id.as_deref().ok_or_else(bad)?;
                let (order, invoice) = offer.details()?;
                match invoice {
                    Some(inv) => self.accept_receipt_invoice(&offer.url, id, &inv).await?,
                    None => self.accept_receipt_order(&offer.url, id, &order).await?,
                };
                json!({"id":id})
            }
            Action::List => self.receipt_list().await?,
        };
        Ok(result.to_string())
    }

    async fn receipt_list(&self) -> Result<Value, Error> {
        for (url, _) in self.hubs()? {
            let _ = self.collect_receipts(&url).await;
        }
        let offers = self.store.read(|c| {
            let mut query =
                c.prepare("SELECT text,incoming FROM receipt_offers ORDER BY rowid DESC")?;
            let rows =
                query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let mut list = Vec::new();
        for (text, incoming) in offers {
            let offer = Offer::parse(&text)?;
            let id = offer.id.as_deref().ok_or_else(bad)?;
            let mut item = if incoming {
                let Ok(details) = self.inspect_offer(&offer).await else {
                    continue;
                };
                details
            } else {
                let lock = match self.follow_lock(id).await {
                    Ok(lock) => lock,
                    Err(_) => self.lock_record(&payment_id(id)?)?,
                };
                if matches!(lock.state, LockState::Locked) {
                    let _ = self.mail_receipt(&offer.url, &payment_id(id)?).await;
                }
                let state = match lock.state {
                    LockState::Paid(_) => "paid",
                    LockState::Refunded | LockState::Voided(_) => "refunded",
                    _ => "pending",
                };
                let receipt = self
                    .signed_receipt(id)?
                    .map(|s| format!("licash-proof:{}:{}", hex::encode(s.0), text));
                json!({"amount_msat":lock.amount.msat(),"description":offer.description,"expiry":lock.expiry,"state":state,"id":id,"receipt":receipt})
            };
            item["text"] = json!(text);
            item["incoming"] = json!(incoming);
            item["attribution"] = json!(offer.attribution());
            list.push(item);
        }
        Ok(Value::Array(list))
    }
}
