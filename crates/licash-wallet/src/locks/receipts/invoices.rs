//! The invoices this wallet issued: the one-time owner each may be signed
//! under, and the list of them kept to show again.
//!
//! An invoice is made out to the main address, or, if asked, to a one-time
//! owner taken for it alone (`crate::receive_owners`), so that two invoices
//! of one wallet share no key. The owner is found again from the order's
//! random `reference`; a row in `request_owners` is the only record of it,
//! and an invoice without one is the main owner's, as every invoice of a
//! file written before one-time invoices is.
//!
//! The order holds only the hash of its description and not the hub's URL,
//! so what shows an invoice again is kept in the component `receipt_texts`,
//! made when the first invoice with a description is issued: an invoice
//! with no row there (issued before, or by `receipt_invoice`) lists with no
//! text.

use std::borrow::Cow;

use super::{app::Offer, *};
use crate::receive_owners;
use licash::{address::OwnerKeys, crypto::tagged_hash};
use rusqlite::Connection;
use serde_json::{json, Value};

const TEXTS: &str = "receipt_texts";
const TEXTS_VERSION: i64 = 1;
const TEXTS_SCHEMA: &str = "
-- What shows an invoice again: the hub it was issued at, by the URL the
-- wallet used, and the description whose hash its order carries.
CREATE TABLE invoice_texts (
    invoice BLOB PRIMARY KEY,
    url TEXT NOT NULL,
    description TEXT NOT NULL
) STRICT;
";

const MAX_OPEN_ONE_TIME: usize = 8;

fn request_key(reference: &[u8; 32]) -> [u8; 32] {
    tagged_hash("licash/receipt-invoice/owner", &[reference])
}

/// The orders of the invoices issued at a hub of `keysets` to a one-time
/// owner that are not expired at `tip` (none known: not expired), those
/// unpaid only if asked.
fn one_time_orders(
    c: &Connection,
    keysets: &[[u8; 32]],
    tip: Option<u32>,
    main: &Address,
    unpaid_only: bool,
) -> Result<Vec<Order>, Error> {
    let mut query = c.prepare(if unpaid_only {
        "SELECT invoice FROM receipt_invoices WHERE selected IS NULL"
    } else {
        "SELECT invoice FROM receipt_invoices"
    })?;
    let rows = query.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
    let mut orders = Vec::new();
    for row in rows {
        let order = Invoice::from_bytes(&row?)?.order().clone();
        if order.recipient != *main
            && keysets.contains(&order.keyset)
            && tip.is_none_or(|tip| order.expiry > tip)
        {
            orders.push(order);
        }
    }
    Ok(orders)
}

impl<T: Transport> Wallet<T> {
    /// Sign an invoice for `url` and keep it, made out to the main address
    /// or, if `one_time`, to an owner taken for it alone. Kept with its
    /// description to show again, if one is given.
    pub(super) async fn issue_invoice(
        &self,
        url: &str,
        amount: Msat,
        digest: [u8; 32],
        expiry: Option<u32>,
        one_time: bool,
        description: Option<&str>,
    ) -> Result<Invoice, Error> {
        if one_time && !self.one_time_receives {
            return Err(Error::Invalid(
                "this wallet receives only at its main address: no one-time invoice".into(),
            ));
        }
        let (mut order, _) = self
            .receipt_order(
                url,
                self.address(),
                amount,
                digest,
                expiry,
                FEATURE_POINT_LOCKS,
            )
            .await?;
        let keysets = if one_time {
            self.hub_keyset_ids(url)?
        } else {
            Vec::new()
        };
        let tip = self.tip()?;
        let main = self.address();
        let invoice = self.store.write(|tx| {
            let keys = if one_time {
                if one_time_orders(tx, &keysets, tip, &main, true)?.len() >= MAX_OPEN_ONE_TIME {
                    return Err(Error::Invalid(
                        "too many open one-time invoices at this hub".into(),
                    ));
                }
                let request = request_key(&order.reference);
                order.recipient = self.address_for_request(tx, &request)?;
                self.owner_keys(receive_owners::request_owner(tx, &request)?)?
            } else {
                self.owner_keys(None)?
            };
            let (invoice, sig) = Invoice::issue(order, &keys)?;
            tx.execute(
                "INSERT INTO receipt_invoices(invoice,signature) VALUES(?1,?2)",
                params![invoice.to_bytes().as_slice(), sig.0.as_slice()],
            )?;
            if let Some(description) = description {
                licash_store::component_in(tx, TEXTS, TEXTS_VERSION, TEXTS_SCHEMA)
                    .map_err(|e| Error::Setup(e.to_string()))?;
                tx.execute(
                    "INSERT INTO invoice_texts(invoice,url,description) VALUES(?1,?2,?3)",
                    params![invoice.to_bytes().as_slice(), url, description],
                )?;
            }
            Ok(invoice)
        })?;
        Ok(invoice)
    }

    fn hub_keyset_ids(&self, url: &str) -> Result<Vec<[u8; 32]>, Error> {
        let (hub, _) = self.hub(&hub_url(url)?)?;
        Ok(self.keysets(hub)?.iter().map(|k| *k.id()).collect())
    }

    /// The one-time owner `order`'s recipient is, if this wallet issued
    /// the order to one: its record and its address must agree.
    fn one_time_owner(&self, order: &Order) -> Result<Option<u32>, Error> {
        let Some(number) = self.owner_of_request(&request_key(&order.reference))? else {
            return Ok(None);
        };
        Ok((self.owner_keys(Some(number))?.address() == order.recipient).then_some(number))
    }

    /// Whether `order` is made out to this wallet, at its main address or
    /// an owner it took for the invoice.
    pub(super) fn owns_order(&self, order: &Order) -> Result<bool, Error> {
        Ok(order.recipient == self.address() || self.one_time_owner(order)?.is_some())
    }

    /// The owner that receives under `order`: none for the main address,
    /// else the invoice's one-time owner. Never the main owner for a
    /// recipient that is not its address.
    pub(super) fn order_owner(&self, order: &Order) -> Result<Option<u32>, Error> {
        if order.recipient == self.address() {
            return Ok(None);
        }
        self.one_time_owner(order)?.map(Some).ok_or_else(|| {
            Error::Invalid("no owner of this wallet receives for this invoice".into())
        })
    }

    /// The keys that open the receipt notices of `url`: the main owner's
    /// and those of every one-time invoice at that hub not expired yet,
    /// paid or not, as another payer may still pay it.
    pub(super) fn notice_keys(&self, url: &str) -> Result<Vec<Cow<'_, OwnerKeys>>, Error> {
        let keysets = self.hub_keyset_ids(url)?;
        let tip = self.tip()?;
        let main = self.address();
        let orders = self
            .store
            .read(|c| one_time_orders(c, &keysets, tip, &main, false))?;
        let mut keys = vec![self.owner_keys(None)?];
        for order in &orders {
            if let Some(number) = self.one_time_owner(order)? {
                keys.push(self.owner_keys(Some(number))?);
            }
        }
        Ok(keys)
    }

    /// Every invoice issued, newest first, with its state and, if kept,
    /// the text that shows it again.
    pub(super) fn invoice_list(&self) -> Result<Value, Error> {
        let tip = self.tip()?;
        let main = self.address();
        let rows = self.store.read(|c| {
            let texts = licash_store::component_version(c, TEXTS)
                .map_err(|e| Error::Setup(e.to_string()))?
                .is_some();
            let mut query = c.prepare(if texts {
                "SELECT i.invoice, i.selected, t.url, t.description
                 FROM receipt_invoices i LEFT JOIN invoice_texts t ON t.invoice = i.invoice
                 ORDER BY i.rowid DESC"
            } else {
                "SELECT invoice, selected, NULL, NULL FROM receipt_invoices ORDER BY rowid DESC"
            })?;
            let rows = query.query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Option<Vec<u8>>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let hubs = self.hubs()?;
        let mut list = Vec::new();
        for (blob, selected, url, description) in rows {
            let invoice = Invoice::from_bytes(&blob)?;
            let order = invoice.order();
            let url = url.or_else(|| {
                hubs.iter()
                    .find(|(_, info)| {
                        info.keysets()
                            .is_ok_and(|sets| sets.iter().any(|k| k.id() == &order.keyset))
                    })
                    .map(|(url, _)| url.clone())
            });
            let text = match (&url, &description) {
                (Some(url), Some(description)) => Some(
                    Offer {
                        url: url.clone(),
                        id: None,
                        data: hex::encode(blob),
                        description: description.clone(),
                    }
                    .text()?,
                ),
                _ => None,
            };
            let state = if selected.is_some() {
                "paid"
            } else if tip.is_some_and(|tip| order.expiry <= tip) {
                "expired"
            } else {
                "open"
            };
            list.push(json!({
                "id": hex::encode(order.reference),
                "text": text,
                "amount_msat": order.amount.msat(),
                "description": description,
                "expiry": order.expiry,
                "url": url,
                "state": state,
                "paid": selected.map(hex::encode),
                "one_time": order.recipient != main,
            }));
        }
        Ok(Value::Array(list))
    }
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::Response;

    struct Offline;

    impl Transport for Offline {
        async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
            Err("offline".into())
        }
    }

    #[tokio::test]
    async fn a_wallet_of_an_extra_code_makes_no_one_time_invoice_and_never_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut wallet = Wallet::create(
            &dir.path().join("w.sqlite"),
            &[1; 32],
            ChainProfile::Core30DefaultRegtest,
            Offline,
        )
        .unwrap();
        wallet.one_time_receives = false;
        let refused = wallet
            .issue_invoice("http://hub", Msat::sats(1), [0; 32], None, true, Some(""))
            .await;
        assert!(matches!(
            refused,
            Err(Error::Invalid(m)) if m.contains("no one-time invoice")
        ));
        assert_eq!(wallet.invoice_list().unwrap(), json!([]));
    }
}
