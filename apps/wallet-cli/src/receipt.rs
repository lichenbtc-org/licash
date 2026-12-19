//! `licash-wallet receipt`: payments that come back with the payee's
//! signed acceptance, by an invoice the payee issues (a point lock) or by
//! an order the payer sends to a static address (a signature lock).

use std::path::Path;

use anyhow::{bail, Context};
use licash::{
    crypto::Signature,
    receipt::{Invoice, Order},
    spend::ProposalId,
};
use licash_transport::Http;
use licash_wallet::Wallet;
use serde_json::json;

use crate::{bytes, decode, lock_json, only_hub, read_file, refresh, richest, say, show};

#[derive(clap::Subcommand)]
pub enum ReceiptCommand {
    /// Issue an invoice, to hand a payer, whose payment returns your signature.
    ///
    /// Prints the invoice in hex (public: hand it to the payer). The payer pays it with `receipt pay`; you accept the payment
    /// with `receipt accept <lock id> --invoice <invoice>`, and only then
    /// does the payer hold your signature of the order. The invoice signs
    /// the order only: it names no lock, so the payer shows the lock it paid
    /// with the receipt.
    Invoice {
        amount: licash_wallet::Msat,
        /// A digest of what is bought, in 32 bytes of hex [default: zeros].
        #[arg(long)]
        description: Option<String>,
        /// The hub the receipt is paid at [default: the only one trusted].
        #[arg(long)]
        hub: Option<String>,
        /// The height the lock expires at [default: the latest the hub
        /// admits].
        #[arg(long)]
        expiry: Option<u32>,
    },
    /// Pay an invoice: lock its amount to the signature it promises.
    ///
    /// The lock pays once the invoice's issuer accepts it, which hands you
    /// its signature (`receipt export`); else it returns to you once it
    /// expires. An invoice is paid once.
    Pay {
        /// The invoice, in hex, or @FILE holding it.
        invoice: String,
        /// Through this hub [default: the one holding the most].
        #[arg(long)]
        hub: Option<String>,
    },
    /// Pay a static address, to be paid only once its owner signs the order.
    ///
    /// Prints the lock's id and the order in hex. The payee knows neither
    /// from the lock alone: hand it both, for it accepts with `receipt
    /// accept <lock id> --order <order>`. The signature names this lock, so
    /// it is the receipt of this payment and no other of the same order.
    Send {
        address: String,
        amount: licash_wallet::Msat,
        /// A digest of what is bought, in 32 bytes of hex [default: zeros].
        #[arg(long)]
        description: Option<String>,
        /// Through this hub [default: the one holding the most].
        #[arg(long)]
        hub: Option<String>,
        /// The height the lock expires at [default: the latest the hub
        /// admits].
        #[arg(long)]
        expiry: Option<u32>,
    },
    /// Take the payment of lock ID, signing and revealing the acceptance.
    ///
    /// Name what it pays exactly, as an invoice you issued or an order
    /// you were handed with the lock's id: refused unless the lock pays
    /// that amount, to this wallet, by that deadline. Accepting reveals
    /// your signature to the hub and the payer, who may show it. With no
    /// contract of yours at the hub, you trust it for the whole amount until
    /// the lock settles: it may refuse to pay what you disclosed.
    #[command(group(clap::ArgGroup::new("accepted").required(true).args(["invoice", "order"])))]
    Accept {
        id: String,
        /// The invoice, in hex, or @FILE holding it.
        #[arg(long)]
        invoice: Option<String>,
        /// The order, in hex, or @FILE holding it.
        #[arg(long)]
        order: Option<String>,
        /// The hub holding the lock [default: the only one trusted].
        #[arg(long)]
        hub: Option<String>,
    },
    /// Print the signature a paid lock returned, in hex.
    ///
    /// Of a payment made with `receipt pay` or `receipt send`, once the
    /// payee accepted it and `resume` followed the lock to paid.
    Export { id: String },
    /// Check a signature against its invoice, or its order and lock, offline.
    ///
    /// An invoice's signature accepts the order alone. An order's names the
    /// lock too (give the lock's id with `--lock`): the same order paid
    /// twice has two signatures, each valid for its own lock only. Neither
    /// proves that the payer paid it: the lock's id is opaque and only the
    /// hub's records of it tell.
    #[command(group(clap::ArgGroup::new("signed").required(true).args(["invoice", "order"])))]
    Verify(Verify),
}

#[derive(clap::Args)]
pub struct Verify {
    /// The signature, in hex (64 bytes).
    signature: String,
    /// The invoice it accepts, in hex, or @FILE holding it.
    #[arg(long)]
    invoice: Option<String>,
    /// The order it accepts, in hex, or @FILE holding it.
    #[arg(long, requires = "lock")]
    order: Option<String>,
    /// The id of the lock of the order's payment.
    #[arg(long, requires = "order")]
    lock: Option<String>,
}

pub async fn run(wallet: &Wallet<Http>, command: ReceiptCommand, json: bool) -> anyhow::Result<()> {
    match command {
        ReceiptCommand::Invoice {
            amount,
            description,
            hub,
            expiry,
        } => {
            let hub = hub_or_only(wallet, hub)?;
            let description = description_arg(description)?;
            let invoice = wallet
                .receipt_invoice(&hub, amount, description, expiry)
                .await?;
            let order = invoice.order();
            let text = hex::encode(invoice.to_bytes());
            show(
                json,
                json!({
                    "invoice": text, "hub": hub, "amount": say::json_sat(order.amount),
                    "expiry": order.expiry, "description": hex::encode(order.description),
                }),
                text,
            );
        }
        ReceiptCommand::Pay { invoice, hub } => {
            let invoice = invoice_arg(&invoice)?;
            let hub = hub_or_richest(wallet, hub)?;
            let lock = wallet.pay_receipt_invoice(&hub, &invoice).await?;
            show(json, lock_json(&lock), format!("lock {}", lock.id));
        }
        ReceiptCommand::Send {
            address,
            amount,
            description,
            hub,
            expiry,
        } => {
            let payee = decode(&address)?;
            let description = description_arg(description)?;
            let hub = hub_or_richest(wallet, hub)?;
            let (lock, order) = wallet
                .send_for_receipt(&hub, payee, amount, description, expiry)
                .await?;
            let order = hex::encode(order.to_bytes());
            if !json {
                eprintln!("hand the payee the lock id and the order: it accepts with both");
            }
            let mut shown = lock_json(&lock);
            shown["order"] = order.clone().into();
            show(json, shown, format!("lock {}\norder {order}", lock.id));
        }
        ReceiptCommand::Accept {
            id,
            invoice,
            order,
            hub,
        } => {
            let hub = hub_or_only(wallet, hub)?;
            let received = match (invoice, order) {
                (Some(invoice), None) => {
                    let invoice = invoice_arg(&invoice)?;
                    wallet.accept_receipt_invoice(&hub, &id, &invoice).await?
                }
                (None, Some(order)) => {
                    let order = order_arg(&order)?;
                    wallet.accept_receipt_order(&hub, &id, &order).await?
                }
                _ => bail!("name the invoice or the order, not both"),
            };
            let refreshed = refresh(wallet).await;
            show(
                json,
                json!({
                    "id": received.id, "hub": received.hub,
                    "amount": say::json_sat(received.amount), "refreshed": refreshed,
                }),
                format!("received {}", say::sat(received.amount)),
            );
        }
        ReceiptCommand::Export { id } => {
            let signature = wallet.signed_receipt(&id)?.with_context(|| {
                format!("no receipt yet: lock {id} is not paid (`resume` follows it)")
            })?;
            let signature = hex::encode(signature.0);
            show(json, json!({ "id": id, "signature": signature }), signature);
        }
        ReceiptCommand::Verify(args) => return verify(&args, json),
    }
    Ok(())
}

/// Check a signature offline: nothing of the wallet is read.
pub fn verify(args: &Verify, json: bool) -> anyhow::Result<()> {
    let mut signature = [0; 64];
    hex::decode_to_slice(args.signature.trim(), &mut signature)
        .context("a signature is 64 bytes in hex")?;
    let signature = Signature(signature);
    let (kind, lock) = match (&args.invoice, &args.order, &args.lock) {
        (Some(invoice), None, None) => {
            invoice_arg(invoice)?
                .verify_receipt(&signature)
                .context("not the invoice's signature")?;
            ("invoice", None)
        }
        (None, Some(order), Some(lock)) => {
            let id = bytes(lock).context("a lock id is 32 bytes in hex")?;
            order_arg(order)?
                .verify_acceptance(&ProposalId::from_bytes(id), &signature)
                .context("not the order's signature for this lock")?;
            ("order", Some(hex::encode(id)))
        }
        _ => bail!("name an invoice, or an order with its lock"),
    };
    show(
        json,
        json!({ "valid": true, "kind": kind, "lock": lock }),
        match &lock {
            Some(lock) => format!("valid: the order was accepted as lock {lock}"),
            None => "valid: the invoice was accepted".into(),
        },
    );
    Ok(())
}

fn hub_or_only(wallet: &Wallet<Http>, hub: Option<String>) -> anyhow::Result<String> {
    hub.map_or_else(|| only_hub(wallet), Ok)
}

fn hub_or_richest(wallet: &Wallet<Http>, hub: Option<String>) -> anyhow::Result<String> {
    hub.map_or_else(|| richest(wallet), Ok)
}

fn description_arg(description: Option<String>) -> anyhow::Result<[u8; 32]> {
    match description {
        Some(description) => bytes(&description).context("a description"),
        None => Ok([0; 32]),
    }
}

/// The bytes of `arg`: hex, or `@FILE` holding it.
fn hex_arg(arg: &str, what: &str) -> anyhow::Result<Vec<u8>> {
    let text = match arg.strip_prefix('@') {
        Some(file) => read_file(Path::new(file)).with_context(|| format!("the {what} file"))?,
        None => arg.to_owned(),
    };
    hex::decode(text.trim()).with_context(|| format!("an {what} is hex"))
}

fn invoice_arg(arg: &str) -> anyhow::Result<Invoice> {
    Invoice::from_bytes(&hex_arg(arg, "invoice")?).context("not an invoice")
}

fn order_arg(arg: &str) -> anyhow::Result<Order> {
    Order::from_bytes(&hex_arg(arg, "order")?).context("not an order")
}

#[cfg(test)]
mod tests {
    use licash::{address::OwnerKeys, amount::Msat, spend::ChainProfile};

    use super::*;

    fn invoice() -> (Invoice, Signature) {
        let keys = OwnerKeys::from_seed(&[1; 32]).unwrap();
        let order = Order::new(
            keys.address(),
            [7; 32],
            ChainProfile::Core30Signet,
            900_000,
            Msat::sats(21),
            [0; 32],
        );
        Invoice::issue(order, &keys).unwrap()
    }

    fn verifying(signature: String, invoice: Option<String>) -> anyhow::Result<()> {
        let args = Verify {
            signature,
            invoice,
            order: None,
            lock: None,
        };
        verify(&args, true)
    }

    #[test]
    fn an_invoices_signature_verifies_offline_and_nothing_else_does() {
        let (invoice, signature) = invoice();
        let text = hex::encode(invoice.to_bytes());
        verifying(hex::encode(signature.0), Some(text.clone())).unwrap();

        let mut other = signature.0;
        other[63] ^= 1;
        let refused = verifying(hex::encode(other), Some(text.clone())).unwrap_err();
        assert!(format!("{refused:#}").contains("not the invoice's signature"));
        let refused = verifying("00".repeat(63), Some(text.clone())).unwrap_err();
        assert!(format!("{refused:#}").contains("64 bytes in hex"));
        let refused = verifying(hex::encode(signature.0), Some(text[2..].into())).unwrap_err();
        assert!(format!("{refused:#}").contains("not an invoice"));
        let refused = verifying(hex::encode(signature.0), Some("zz".into())).unwrap_err();
        assert!(format!("{refused:#}").contains("invoice is hex"));
    }

    #[test]
    fn an_orders_signature_names_its_lock() {
        let (invoice, _) = invoice();
        let order = invoice.order();
        let args = |lock: &str| Verify {
            signature: "00".repeat(64),
            invoice: None,
            order: Some(hex::encode(order.to_bytes())),
            lock: Some(lock.into()),
        };
        let refused = verify(&args("abc"), true).unwrap_err();
        assert!(format!("{refused:#}").contains("32 bytes in hex"));
        let refused = verify(&args(&"11".repeat(32)), true).unwrap_err();
        assert!(format!("{refused:#}").contains("not the order's signature for this lock"));
    }
}
