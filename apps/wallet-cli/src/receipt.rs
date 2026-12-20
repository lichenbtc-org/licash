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
use licash_wallet::{verify_receipt_proof, HubId, Msat, PaymentCode, SwapLimits, Wallet};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    bytes, decode, lock_json, only_hub, pay::go_ahead, read_file, refresh, richest, say, show,
};

/// What a shareable invoice or offer starts with.
const OFFER: &str = "licash-receipt:";
const PROOF: &str = "licash-proof:";
const COMPACT_OFFER: &str = "licashreceipt1";
const COMPACT_PROOF: &str = "licashproof1";

/// Whether `text` starts with `prefix`, ignoring ASCII case.
fn starts_with_ignoring_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Whether `text` is a compact `kind` text: an optional `licash:` scheme,
/// then `kind` or `t` and `kind`, in any one case. The wallet reads the
/// text itself, untouched.
fn is_compact(text: &str, kind: &str) -> bool {
    let text = text.trim();
    let body = match starts_with_ignoring_case(text, "licash:") {
        true => &text["licash:".len()..],
        false => text,
    };
    starts_with_ignoring_case(body, kind)
        || body
            .strip_prefix(['t', 'T'])
            .is_some_and(|rest| starts_with_ignoring_case(rest, kind))
}

/// Whether `text` is a shareable invoice, in the legacy or the compact form.
pub fn is_offer(text: &str) -> bool {
    text.trim().starts_with(OFFER) || is_compact(text, COMPACT_OFFER)
}

/// Whether `text` is a proof, in the legacy or the compact form.
fn is_proof(text: &str) -> bool {
    text.trim().starts_with(PROOF) || is_compact(text, COMPACT_PROOF)
}

#[derive(clap::Subcommand)]
pub enum ReceiptCommand {
    /// Issue an invoice, to hand a payer, whose payment returns your signature.
    ///
    /// Prints the invoice in hex (public: hand it to the payer). The payer pays it with `receipt pay`; you accept the payment
    /// with `receipt accept <lock id> --invoice <invoice>`, and only then
    /// does the payer hold your signature of the order. The invoice signs
    /// the order only: it names no lock, so the payer shows the lock it paid
    /// with the receipt.
    ///
    /// With `--text` (or `--memo`) it is a shareable invoice instead: a
    /// `licash-receipt:` text any Licash wallet or app pays, naming in
    /// plain text what is bought.
    Invoice {
        amount: licash_wallet::Msat,
        /// A digest of what is bought, in 32 bytes of hex [default: zeros].
        #[arg(long)]
        description: Option<String>,
        /// Make a shareable invoice, naming what is bought in plain text (at
        /// most 160 bytes). Its expiry is the hub's latest.
        #[arg(long, visible_alias = "memo", conflicts_with_all = ["description", "expiry"])]
        text: Option<String>,
        /// The hub the receipt is paid at [default: the only one trusted].
        #[arg(long)]
        hub: Option<String>,
        /// The height the lock expires at [default: the latest the hub
        /// admits].
        #[arg(long)]
        expiry: Option<u32>,
        /// Receive under a one-time owner made for this invoice alone, so
        /// that no key of it links to the wallet's address or its other
        /// invoices. At most 8 are open at a hub. Shareable invoices only.
        #[arg(long, requires = "text")]
        one_time: bool,
    },
    /// List the invoices this wallet issued, newest first.
    ///
    /// Reads only what the wallet holds. An invoice is `open`, `paid` (a
    /// payment was accepted) or `expired`. A shareable one prints again with
    /// `--json`, under `text`.
    Invoices,
    /// Pay an invoice: lock its amount to the signature it promises.
    ///
    /// The lock pays once the invoice's issuer accepts it, which hands you
    /// its signature (`receipt export`); else it returns to you once it
    /// expires. An invoice is paid once.
    ///
    /// A shareable invoice (`licash-receipt:...`) is paid as `pay` pays it:
    /// its fees shown, held to `--max-fee`, and the hub it names is the one.
    Pay {
        /// The invoice, in hex, or a `licash-receipt:` text, or @FILE holding
        /// either.
        invoice: String,
        /// Through this hub [default: the one holding the most]. Not for a
        /// shareable invoice, which names its hub.
        #[arg(long)]
        hub: Option<String>,
        #[command(flatten)]
        fees: Fees,
    },
    /// Pay a static address, to be paid only once its owner signs the order.
    ///
    /// Prints the lock's id and the order in hex. The payee knows neither
    /// from the lock alone: hand it both, for it accepts with `receipt
    /// accept <lock id> --order <order>`. The signature names this lock, so
    /// it is the receipt of this payment and no other of the same order.
    ///
    /// With `--text` (or `--memo`) the address is a Licash payment code,
    /// the order names what is bought in plain text, and it is sent to the
    /// payee's mailbox at once: it prints the `licash-receipt:` text to hand
    /// over if it could not be.
    Send {
        address: String,
        amount: licash_wallet::Msat,
        /// A digest of what is bought, in 32 bytes of hex [default: zeros].
        #[arg(long)]
        description: Option<String>,
        /// Name what is bought in plain text (at most 160 bytes), to send a
        /// shareable order to a payment code.
        #[arg(long, visible_alias = "memo", conflicts_with_all = ["description", "expiry"])]
        text: Option<String>,
        /// Through this hub [default: the one holding the most].
        #[arg(long)]
        hub: Option<String>,
        /// The height the lock expires at [default: the latest the hub
        /// admits].
        #[arg(long)]
        expiry: Option<u32>,
        #[command(flatten)]
        fees: Fees,
    },
    /// Take the payment of lock ID, signing and revealing the acceptance.
    ///
    /// Name what it pays exactly, as an invoice you issued or an order
    /// you were handed with the lock's id: refused unless the lock pays
    /// that amount, to this wallet, by that deadline. Accepting reveals
    /// your signature to the hub and the payer, who may show it. With no
    /// contract of yours at the hub, you trust it for the whole amount until
    /// the lock settles: it may refuse to pay what you disclosed.
    ///
    /// The terms come from what the payee holds: `--invoice` or `--order`
    /// in hex, `--discovered` for the offer the payer's wallet mailed (or
    /// that `receipt list` shows), or `--offer` for one pasted (it names the
    /// lock, so no ID).
    #[command(group(clap::ArgGroup::new("accepted").required(true)
        .args(["invoice", "order", "offer", "discovered"])))]
    Accept {
        #[arg(required_unless_present = "offer", conflicts_with = "offer")]
        id: Option<String>,
        /// The invoice, in hex, or @FILE holding it.
        #[arg(long)]
        invoice: Option<String>,
        /// The order, in hex, or @FILE holding it.
        #[arg(long)]
        order: Option<String>,
        /// A `licash-receipt:` offer the payer handed over, or @FILE holding
        /// it.
        #[arg(long)]
        offer: Option<String>,
        /// The offer for lock ID the payer's wallet mailed.
        #[arg(long)]
        discovered: bool,
        /// The hub holding the lock [default: the only one trusted].
        #[arg(long, conflicts_with_all = ["offer", "discovered"])]
        hub: Option<String>,
    },
    /// The receipts of this wallet: payments made and offers to accept.
    ///
    /// Collects what hubs hold for it and follows its locks first, unless
    /// `--offline`, which reads only what the wallet holds.
    List {
        /// Read nothing from any hub.
        #[arg(long)]
        offline: bool,
    },
    /// Print the signature a paid lock returned, in hex.
    ///
    /// Of a payment made with `receipt pay` or `receipt send`, once the
    /// payee accepted it and `resume` followed the lock to paid. With
    /// `--proof`, a `licash-proof:` text instead, which `receipt verify`
    /// checks alone, offline: hand it to whoever asks for proof.
    Export {
        id: String,
        /// Print the proof text, naming what was paid and bought.
        #[arg(long)]
        proof: bool,
    },
    /// Check a signature against its invoice, or its order and lock, offline.
    ///
    /// Or a `licash-proof:` text (`receipt export --proof`) by itself, in
    /// place of the signature, or @FILE holding it.
    ///
    /// An invoice's signature accepts the order alone. An order's names the
    /// lock too (give the lock's id with `--lock`): the same order paid
    /// twice has two signatures, each valid for its own lock only. Neither
    /// proves that the payer paid it: the lock's id is opaque and only the
    /// hub's records of it tell.
    #[command(group(clap::ArgGroup::new("signed").args(["invoice", "order"])))]
    Verify(Verify),
}

/// What a payment of a shareable receipt may cost.
#[derive(clap::Args)]
pub struct Fees {
    /// All its fees at most, in sat [default: 1% and 100]. A payment costing
    /// more is asked about on a terminal, else refused. Shareable receipts
    /// only.
    #[arg(long)]
    max_fee: Option<Msat>,
    /// Show what it locks and costs, and ask before paying. Shareable
    /// receipts only.
    #[arg(long, env = "LICASH_WALLET_ASK",
          value_parser = clap::builder::BoolishValueParser::new())]
    ask: bool,
}

impl Fees {
    pub fn new(max_fee: Option<Msat>, ask: bool) -> Self {
        Self { max_fee, ask }
    }

    fn unused(&self) -> anyhow::Result<()> {
        if self.max_fee.is_some() {
            bail!("--max-fee is for shareable receipts: use --text, or a licash-receipt: invoice");
        }
        Ok(())
    }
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
            text: Some(text),
            hub,
            one_time,
            ..
        } => {
            let hub = hub_or_only(wallet, hub)?;
            let made = action(
                wallet,
                json!({"action": "invoice", "url": hub, "amount_msat": amount.msat(),
                    "description": text, "one_time": one_time}),
            )
            .await?;
            let offer = made["text"].as_str().context("an invoice text")?.to_owned();
            let shown = json!({
                "text": offer, "hub": hub, "amount": say::json_sat(amount),
                "expiry": made["expiry"], "description": text, "one_time": one_time,
            });
            show(json, shown, offer);
        }
        ReceiptCommand::Invoice {
            amount,
            description,
            hub,
            expiry,
            ..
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
        ReceiptCommand::Invoices => {
            let items = action(wallet, json!({"action": "invoices"})).await?;
            let tip = wallet.tip()?;
            let lines: Vec<String> = items.as_array().map_or_else(Vec::new, |a| {
                a.iter().map(|i| invoice_line(i, tip)).collect()
            });
            let text = match lines.is_empty() {
                true => "no invoices".to_owned(),
                false => lines.join("\n"),
            };
            show(json, items, text);
        }
        ReceiptCommand::Pay { invoice, hub, fees } => {
            let shared = text_arg(&invoice, "invoice")?;
            if is_offer(&shared) {
                if hub.is_some() {
                    bail!("--hub: a shareable invoice names the hub it is paid at");
                }
                return pay_offer(wallet, &shared, (fees.max_fee, fees.ask), json).await;
            }
            fees.unused()?;
            let invoice =
                Invoice::from_bytes(&decode_hex(&shared, "invoice")?).context("not an invoice")?;
            let hub = hub_or_richest(wallet, hub)?;
            let lock = wallet.pay_receipt_invoice(&hub, &invoice).await?;
            show(json, lock_json(&lock), format!("lock {}", lock.id));
        }
        ReceiptCommand::Send {
            address,
            amount,
            text: Some(text),
            hub,
            fees,
            ..
        } => {
            let hub = hub_for_code(wallet, &address, hub)?;
            send_code(wallet, (&address, amount, &text), &hub, fees, json).await?;
        }
        ReceiptCommand::Send {
            address,
            amount,
            description,
            hub,
            expiry,
            fees,
            ..
        } => {
            fees.unused()?;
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
            offer,
            discovered,
            hub,
        } => {
            let received = match (invoice, order, offer, discovered) {
                (Some(invoice), None, None, false) => {
                    let (hub, id) = (hub_or_only(wallet, hub)?, id.context("a lock ID")?);
                    let invoice = invoice_arg(&invoice)?;
                    wallet.accept_receipt_invoice(&hub, &id, &invoice).await?
                }
                (None, Some(order), None, false) => {
                    let (hub, id) = (hub_or_only(wallet, hub)?, id.context("a lock ID")?);
                    let order = order_arg(&order)?;
                    wallet.accept_receipt_order(&hub, &id, &order).await?
                }
                (None, None, Some(offer), false) => {
                    let text = text_arg(&offer, "offer")?;
                    return accept_offer(wallet, &text, json).await;
                }
                (None, None, None, true) => {
                    let id = id.context("a lock ID")?;
                    let text = discovered_offer(wallet, &id).await?;
                    return accept_offer(wallet, &text, json).await;
                }
                _ => bail!("name the invoice, the order or the offer, only one"),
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
        ReceiptCommand::List { offline } => {
            let kind = if offline { "local" } else { "sync" };
            let items = action(wallet, json!({ "action": kind })).await?;
            let lines = items
                .as_array()
                .map_or_else(Vec::new, |a| a.iter().map(receipt_line).collect::<Vec<_>>());
            let text = match lines.is_empty() {
                true => "no receipts".to_owned(),
                false => lines.join("\n"),
            };
            show(json, items, text);
        }
        ReceiptCommand::Export { id, proof: true } => {
            let items = action(wallet, json!({"action": "local"})).await?;
            let item = items
                .as_array()
                .and_then(|a| {
                    a.iter()
                        .find(|i| i["id"] == id.as_str() && i["incoming"] == false)
                })
                .with_context(|| format!("no receipt of lock {id}: `receipt list` shows them"))?;
            let proof = item["receipt"].as_str().with_context(|| {
                format!("no receipt yet: lock {id} is not paid (`resume` follows it)")
            })?;
            show(json, json!({ "id": id, "proof": proof }), proof.to_owned());
        }
        ReceiptCommand::Export { id, proof: false } => {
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

/// Run receipt action `request` on the wallet.
async fn action(wallet: &Wallet<Http>, request: Value) -> anyhow::Result<Value> {
    let reply = wallet.receipt_action(&request.to_string()).await?;
    serde_json::from_str(&reply).context("a receipt action's reply")
}

/// What paying a shareable receipt locks and costs, as the wallet quotes
/// it now: the payment may not exceed it.
#[derive(Deserialize)]
struct Preview {
    fee_msat: u64,
    locked_msat: u64,
    expiry: u64,
    amount_msat: u64,
    url: String,
}

/// Preview `preview`, agree to what it costs (within `--max-fee` or the
/// usual limit, else as asked), and run `request` held to the quote.
async fn pay_quoted(
    wallet: &Wallet<Http>,
    (preview, mut request): (Value, Value),
    (max_fee, ask): (Option<Msat>, bool),
    json: bool,
) -> anyhow::Result<()> {
    let quote: Preview = serde_json::from_value(action(wallet, preview).await?)
        .context("a receipt payment's quote")?;
    let (amount, fee) = (
        Msat::from_msat(quote.amount_msat),
        Msat::from_msat(quote.fee_msat),
    );
    let limit = max_fee.unwrap_or(SwapLimits::usual(amount).fee);
    let what = format!(
        "Paying {} at {} locks {} and costs {} in fees",
        say::sat(amount),
        quote.url,
        say::sat(Msat::from_msat(quote.locked_msat)),
        say::fee_of(fee, amount)
    );
    go_ahead(&what, fee, limit, ask, json)?;
    request["max_fee_msat"] = quote.fee_msat.into();
    request["max_locked_msat"] = quote.locked_msat.into();
    request["expiry"] = quote.expiry.into();
    let sent = action(wallet, request).await?;
    let offer = sent["text"].as_str().context("an offer text")?.to_owned();
    if !json {
        match sent["delivered"].as_bool() {
            Some(true) => eprintln!("delivered to the payee's mailbox"),
            _ => eprintln!(
                "not delivered yet: hand the payee this text, or `receipt list` mails it again"
            ),
        }
    }
    show(json, sent, offer);
    Ok(())
}

/// Pay the shareable invoice `text`.
pub async fn pay_offer(
    wallet: &Wallet<Http>,
    text: &str,
    fees: (Option<Msat>, bool),
    json: bool,
) -> anyhow::Result<()> {
    let preview = json!({"action": "preview", "text": text});
    let request = json!({"action": "pay", "text": text});
    pay_quoted(wallet, (preview, request), fees, json).await
}

/// Send `amount` to the Licash payment code `code` at `hub`, for a receipt
/// of `text`.
pub async fn send_code(
    wallet: &Wallet<Http>,
    (code, amount, text): (&str, Msat, &str),
    hub: &str,
    fees: Fees,
    json: bool,
) -> anyhow::Result<()> {
    let terms = json!({"url": hub, "code": code.trim(), "amount_msat": amount.msat(),
        "description": text});
    let (mut preview, mut request) = (terms.clone(), terms);
    preview["action"] = "preview".into();
    request["action"] = "send".into();
    pay_quoted(wallet, (preview, request), (fees.max_fee, fees.ask), json).await
}

/// The hub to pay the code at: `hub`, else the one holding the most of
/// those the code names that the wallet trusts.
pub fn hub_for_code(
    wallet: &Wallet<Http>,
    code: &str,
    hub: Option<String>,
) -> anyhow::Result<String> {
    if let Some(hub) = hub {
        return Ok(hub);
    }
    let named = match code.trim().parse::<PaymentCode>() {
        Ok(PaymentCode {
            licash: Some(licash),
            ..
        }) => licash.hubs,
        _ => Vec::new(),
    };
    let trusted: Vec<String> = wallet
        .hubs()?
        .into_iter()
        .filter(|(_, info)| named.is_empty() || named.contains(&HubId::of(&info.address)))
        .map(|(url, _)| url)
        .collect();
    wallet
        .balance()?
        .into_iter()
        .filter(|b| trusted.contains(&b.hub))
        .max_by_key(|b| b.available)
        .map(|b| b.hub)
        .context("no trusted hub that the code names: `hub add URL` trusts one, --hub names it")
}

/// The offer for lock `id` that a payer mailed.
async fn discovered_offer(wallet: &Wallet<Http>, id: &str) -> anyhow::Result<String> {
    let items = action(wallet, json!({"action": "list"})).await?;
    let found = items
        .as_array()
        .and_then(|a| a.iter().find(|i| i["id"] == id && i["incoming"] == true));
    let found = found.with_context(|| {
        format!("no offer for lock {id} was mailed: ask the payer for it, and use --offer")
    })?;
    Ok(found["text"].as_str().context("an offer text")?.to_owned())
}

/// Accept the offer `text`.
async fn accept_offer(wallet: &Wallet<Http>, text: &str, json: bool) -> anyhow::Result<()> {
    let seen = action(wallet, json!({"action": "inspect", "text": text})).await?;
    let accepted = action(wallet, json!({"action": "accept", "text": text})).await?;
    let amount = Msat::from_msat(seen["amount_msat"].as_u64().context("an amount")?);
    let refreshed = refresh(wallet).await;
    show(
        json,
        json!({
            "id": accepted["id"], "url": seen["url"],
            "amount": say::json_sat(amount), "refreshed": refreshed,
        }),
        format!("received {}", say::sat(amount)),
    );
    Ok(())
}

/// One line of `receipt list`.
fn receipt_line(item: &Value) -> String {
    let id = item["id"].as_str().unwrap_or("?");
    let direction = if item["incoming"] == true {
        "in "
    } else {
        "out"
    };
    let amount = Msat::from_msat(item["amount_msat"].as_u64().unwrap_or(0));
    let mut notes = String::new();
    if item["stale"] == true {
        notes.push_str("  stale");
    }
    if item["incoming"] == false && item["delivered"] == false {
        notes.push_str("  not delivered");
    }
    format!(
        "{id}  {direction}  {}  {}  {}{notes}",
        item["state"].as_str().unwrap_or("?"),
        say::sat(amount),
        item["description"].as_str().unwrap_or(""),
    )
}

/// One line of `receipt invoices`: an open invoice shows its time left,
/// at ten minutes a block, once the wallet knows the chain's tip.
fn invoice_line(item: &Value, tip: Option<u32>) -> String {
    let state = item["state"].as_str().unwrap_or("?");
    let amount = Msat::from_msat(item["amount_msat"].as_u64().unwrap_or(0));
    let left = match (state, item["expiry"].as_u64(), tip) {
        ("open", Some(expiry), Some(tip)) => {
            let blocks = expiry.saturating_sub(u64::from(tip));
            match blocks.div_ceil(6) {
                0 | 1 => "  under 1h left".to_owned(),
                hours => format!("  {hours}h left"),
            }
        }
        ("open", Some(expiry), None) => format!("  expires at block {expiry}"),
        _ => String::new(),
    };
    let kind = if item["one_time"] == true {
        "  one-time"
    } else {
        ""
    };
    format!(
        "{state}  {}  {}{left}{kind}  {}",
        say::sat(amount),
        item["description"].as_str().unwrap_or("(no text)"),
        item["id"].as_str().unwrap_or("?"),
    )
}

/// Check a signature offline: nothing of the wallet is read.
pub fn verify(args: &Verify, json: bool) -> anyhow::Result<()> {
    if args.invoice.is_none() && args.order.is_none() {
        return verify_proof(&args.signature, json);
    }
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

/// Check a `licash-proof:` text, or @FILE holding it, offline.
fn verify_proof(arg: &str, json: bool) -> anyhow::Result<()> {
    let text = text_arg(arg, "proof")?;
    if !is_proof(&text) {
        bail!(
            "name a licash-proof: or licashproof1 text, or a signature with an invoice, or an order with its lock"
        );
    }
    let mut proved = verify_receipt_proof(&text).context("not a valid proof")?;
    proved["valid"] = true.into();
    let said = match (
        proved["amount_msat"].as_u64(),
        proved["description"].as_str(),
    ) {
        (Some(amount), Some(what)) => format!(
            "valid: the payee accepted {} for {what:?}",
            say::sat(Msat::from_msat(amount))
        ),
        _ => "valid".to_owned(),
    };
    show(json, proved, said);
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

/// `arg` trimmed, or the file `@FILE` holding it.
fn text_arg(arg: &str, what: &str) -> anyhow::Result<String> {
    let text = match arg.strip_prefix('@') {
        Some(file) => read_file(Path::new(file)).with_context(|| format!("the {what} file"))?,
        None => arg.to_owned(),
    };
    Ok(text.trim().to_owned())
}

fn decode_hex(text: &str, what: &str) -> anyhow::Result<Vec<u8>> {
    hex::decode(text.trim()).with_context(|| format!("an {what} is hex"))
}

/// The bytes of `arg`: hex, or `@FILE` holding it.
fn hex_arg(arg: &str, what: &str) -> anyhow::Result<Vec<u8>> {
    decode_hex(&text_arg(arg, what)?, what)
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

    #[test]
    fn offers_are_told_by_their_legacy_or_compact_prefix() {
        for yes in [
            "licash-receipt:{}",
            " licashreceipt1qq\n",
            "LICASHRECEIPT1QQ",
            "tlicashreceipt1qq",
            "TLICASHRECEIPT1QQ",
            "licash:licashreceipt1qq",
            "LICASH:TLICASHRECEIPT1QQ",
        ] {
            assert!(is_offer(yes), "{yes}");
            assert!(!is_proof(yes), "{yes}");
        }
        for no in [
            "",
            "licash:",
            "licash:abc",
            "LICASH-RECEIPT:{}",
            "licashproof1qq",
            "licashreceipt",
            "xlicashreceipt1qq",
            "ttlicashreceipt1qq",
            "é",
            "licash:é",
        ] {
            assert!(!is_offer(no), "{no}");
        }
    }

    #[test]
    fn proofs_are_told_by_their_legacy_or_compact_prefix() {
        for yes in [
            "licash-proof:ab:licash-receipt:{}",
            "licashproof1qq",
            "LICASHPROOF1QQ",
            "tlicashproof1qq",
            "licash:LICASHPROOF1QQ",
            "licash:tlicashproof1qq",
        ] {
            assert!(is_proof(yes), "{yes}");
            assert!(!is_offer(yes), "{yes}");
        }
        for no in [
            "",
            "ab",
            "licash:ab",
            "licashreceipt1qq",
            "licash-receipt:{}",
        ] {
            assert!(!is_proof(no), "{no}");
        }
    }
}
