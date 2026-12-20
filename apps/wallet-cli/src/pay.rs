//! `licash-wallet pay`: whatever the payer was handed, read as the app reads
//! what it scans ([`Wallet::target`]), paid the way it asks. A payment code
//! is paid in notes, a Lightning invoice or address through a swap
//! provider, an address on Bitcoin by a payout, and a Licash address in hex
//! by a payment printed to hand over. Fees within the limit are paid at
//! once; more is asked on a terminal, else refused.

use std::{
    io::{IsTerminal, Write},
    path::PathBuf,
};

use anyhow::{bail, Context};
use licash_nostr::{
    wallet::{invoice_providers_with, Announcements},
    Route,
};
use licash_transport::Http;
use licash_wallet::{
    in_lane, Error, Lane, Msat, Payable, PaymentNote, ProviderKind, ProviderOffer, SwapLimits,
    Target, ViaQuote, Wallet,
};

use crate::{payout, receipt, say, Paying};

#[derive(clap::Args)]
pub struct Args {
    /// A payment code, a Lightning invoice, Lightning Address or LNURL, an
    /// address on Bitcoin or a `bitcoin:` code, or a Licash address.
    target: String,
    /// In satoshis [default: what TARGET asks for].
    amount: Option<Msat>,
    /// Show what it pays and costs, and ask before paying.
    #[arg(long, env = "LICASH_WALLET_ASK",
          value_parser = clap::builder::BoolishValueParser::new())]
    ask: bool,
    /// All its fees at most, in sat, a swap's included [default: 1% and
    /// 100, on Bitcoin 1% and 2000]. A payment costing more is asked about
    /// on a terminal, else refused.
    #[arg(long)]
    max_fee: Option<Msat>,
    /// From notes at this hub [default: chosen]. Not for payment codes,
    /// paid at a hub they name.
    #[arg(long, value_name = "HUB")]
    from: Option<String>,
    /// Through the swap provider at this URL [default: of those announced
    /// on Nostr, the cheapest, the next tried if it fails].
    #[arg(long, value_name = "URL", env = "LICASH_WALLET_PROVIDER")]
    via: Option<String>,
    /// A relay to find a provider on [default: those the wallet's hubs
    /// name]. Repeat it, or separate relays with commas, for more.
    #[arg(
        long = "relay",
        value_name = "URL",
        env = "LICASH_WALLET_RELAYS",
        value_delimiter = ',',
        conflicts_with = "via"
    )]
    relays: Vec<String>,
    /// Write the payment here instead of to stdout, if not sent.
    #[arg(long, short)]
    out: Option<PathBuf>,
    /// Also show the payment ID and the hub's full URL.
    #[arg(long)]
    details: bool,
    /// A few words for the payee, sealed for it alone: refused at a hub
    /// that would not keep them with the payment. Payment codes only; a
    /// code with a reference sends it, and refuses any other note.
    #[arg(long)]
    pub note: Option<String>,
    /// Tell the payee this wallet's payment code, as `receive` writes it,
    /// proved this wallet's to the payee alone: so that it knows who paid
    /// and may pay back. Payment codes only.
    #[arg(long)]
    pub share_code: bool,
    /// Tell the payee extra code N instead (`code list`), as `--share-code`
    /// does this wallet's own.
    #[arg(long, conflicts_with = "share_code")]
    pub share_extra: Option<u32>,
    /// Pay a payment code without what its hub asks to keep the payment
    /// for the payee (2 sat in all by default), for micropayments: one
    /// paying less is not kept, but mailed at once to the code's mailbox,
    /// or written out to hand over. Payment codes only; refused for one
    /// with a reference.
    #[arg(long)]
    no_keep: bool,
    /// Pay a Licash payment code for a signed receipt, locked until the payee
    /// accepts it: refused if the code is not a Licash code. A
    /// `licash-receipt:` invoice needs no flag.
    #[arg(long)]
    require_receipt: bool,
    /// What the receipt is for, in plain text (at most 160 bytes), with
    /// `--require-receipt`.
    #[arg(long, visible_alias = "memo", requires = "require_receipt")]
    text: Option<String>,
    /// Lightning: seconds to wait for the payment to end; `resume` follows
    /// it after.
    #[arg(long, default_value_t = 60)]
    wait: u64,
    /// Bitcoin: the fee rate the claim is budgeted at least, in sat/vB
    /// [default: the chain's estimate within 6 blocks, at least 1].
    #[arg(long)]
    fee_rate: Option<u64>,
    /// Bitcoin: the chain to find the provider's coin on and broadcast the
    /// claim to, a Bitcoin Core node as `http://user:password@127.0.0.1:8332`
    /// or Esplora as `esplora+https://esplora.example/api`.
    #[arg(long, env = "LICASH_WALLET_CHAIN")]
    chain: Option<String>,
}

/// Pay what `args` names, `note` sealed for the payee of a payment code.
pub async fn run(
    wallet: &Wallet<Http>,
    route: Route,
    args: Args,
    note: &PaymentNote,
    json: bool,
) -> anyhow::Result<()> {
    let text = args.target.trim();
    if text.starts_with(receipt::OFFER) {
        return pay_receipt_offer(wallet, text, &args, note, json).await;
    }
    if args.require_receipt {
        return pay_for_receipt(wallet, text, &args, note, json).await;
    }
    // A Licash address is hex, which nothing else read is.
    let target = match wallet.target(text) {
        Err(_) if hex::decode(text).is_ok() => return send(wallet, &args, json).await,
        target => target?,
    };
    let for_codes = |target: &str| {
        if note.text.is_some() || note.from.is_some() || args.no_keep {
            bail!("--note, --share-code, --share-extra and --no-keep are for payment codes, not {target}");
        }
        Ok(())
    };
    match target {
        Target::Code { code, .. } | Target::Visit { code } => {
            if args.from.is_some() || args.via.is_some() {
                bail!("--from and --via: a payment code is paid at a hub it names");
            }
            if code.reference.is_some() {
                if args.no_keep {
                    bail!("--no-keep: a payment code with a reference is kept at its hub for the payee");
                }
                code.note(note)?;
            }
            wallet.skip_keeping(args.no_keep);
            let how = Paying {
                max_fee: args.max_fee,
                out: args.out.as_deref(),
                json,
                details: args.details,
                note,
                ask: args.ask,
            };
            // An operation the owner asked for, as the app's: its requests
            // on a lane of their own, and a spare lane to its hub made
            // meanwhile for the notes' refreshing to take at once.
            let paying = crate::pay(wallet, &route, text, args.amount, how);
            in_lane(Lane::Operation, paying).await
        }
        Target::Invoice(invoice) => {
            for_codes("invoices")?;
            if args.amount.is_some_and(|a| a != invoice.amount) {
                bail!(
                    "the invoice asks for {}: no other amount",
                    say::sat(invoice.amount)
                );
            }
            lightning(wallet, &route, invoice, args, json).await
        }
        Target::Lnurl { payee } => {
            for_codes("Lightning Addresses")?;
            let amount = args
                .amount
                .with_context(|| format!("an AMOUNT to pay {payee}: it says none"))?;
            let pay = wallet.lnurl_pay_request(text).await?;
            let request = wallet.lnurl_invoice(&pay, amount).await?;
            let invoice = wallet.read_invoice(&request)?;
            lightning(wallet, &route, invoice, args, json).await
        }
        Target::Bitcoin { address, amount } => {
            for_codes("addresses on Bitcoin")?;
            let amount = match (args.amount, amount) {
                (Some(given), Some(asked)) if given != Msat::sats(asked) => {
                    bail!("the code asks for {asked} sat, not {}", say::sat(given))
                }
                (Some(given), _) if !given.is_whole_sat() => {
                    bail!("on Bitcoin, whole satoshis: not {}", say::sat(given))
                }
                (Some(given), _) => given.sat_floor(),
                (None, Some(asked)) => asked,
                (None, None) => bail!("an AMOUNT to pay {address}: it says none"),
            };
            let chain = args.chain.as_deref().context(
                "paying on Bitcoin needs --chain (or LICASH_WALLET_CHAIN): the chain the \
                 provider's coin is found on, the wallet's claim broadcast to",
            )?;
            let named = args.from.is_some();
            let from = match args.from {
                Some(from) => from,
                None => crate::richest_but(wallet, "")?,
            };
            let provider = match args.via {
                Some(url) => payout::Provider::At(url),
                None => payout::Provider::Announced(args.relays, route),
            };
            let paying = (provider, from.as_str(), address.as_str());
            let fees = (args.max_fee, args.fee_rate);
            payout::pay(
                wallet,
                chain,
                paying,
                amount,
                fees,
                (args.ask, json),
                !named,
            )
            .await
        }
        Target::Bearer(_) => {
            bail!(
                "a bearer note is taken, not paid: `licash-wallet receive` takes it (its text, \
                 a file holding it, or - for stdin)"
            )
        }
        Target::Payment => bail!("a payment to take, not to pay: `licash-wallet receive` takes it"),
        Target::Drop(_) => {
            bail!("a bearer drop code is taken, not paid: `licash-wallet receive` takes it")
        }
    }
}

/// Refuse what a receipt payment cannot take: `--from` unless it is paid
/// to a code (`named`, else the invoice names its hub), and always the
/// rest of what pays notes or a payout.
fn receipt_alone(args: &Args, note: &PaymentNote, named: bool) -> anyhow::Result<()> {
    if args.from.is_some() && !named {
        bail!("--from: a shareable invoice names the hub it is paid at");
    }
    if args.via.is_some() || args.out.is_some() || args.no_keep {
        bail!("--via, --out and --no-keep: a receipt is paid at a hub, to the payee's mailbox");
    }
    if note.text.is_some() || note.from.is_some() {
        bail!("--note, --share-code and --share-extra are not sent with a receipt");
    }
    Ok(())
}

/// Pay the shareable invoice `text`, as `receipt pay` does.
async fn pay_receipt_offer(
    wallet: &Wallet<Http>,
    text: &str,
    args: &Args,
    note: &PaymentNote,
    json: bool,
) -> anyhow::Result<()> {
    receipt_alone(args, note, false)?;
    if args.text.is_some() {
        bail!("--text: a shareable invoice says what it is for");
    }
    if args.amount.is_some() {
        bail!("the invoice names its amount: no other");
    }
    receipt::pay_offer(wallet, text, (args.max_fee, args.ask), json).await
}

/// Pay the Licash payment code `code` for a receipt, as `receipt send` does.
async fn pay_for_receipt(
    wallet: &Wallet<Http>,
    code: &str,
    args: &Args,
    note: &PaymentNote,
    json: bool,
) -> anyhow::Result<()> {
    receipt_alone(args, note, true)?;
    let asked = code.parse::<licash_wallet::PaymentCode>()?.amount;
    let amount = args
        .amount
        .or(asked)
        .context("an AMOUNT to pay for a receipt: the code says none")?;
    let hub = receipt::hub_for_code(wallet, code, args.from.clone())?;
    let fees = receipt::Fees::new(args.max_fee, args.ask);
    let text = args.text.as_deref().unwrap_or_default();
    receipt::send_code(wallet, (code, amount, text), &hub, fees, json).await
}

/// Pay `args.amount` to a Licash address, printing the payment to hand the
/// payee (its id on stderr). Its fee is held to `--max-fee` (else the usual
/// limit), what is quoted asked about when over it ([`go_ahead`]); a hub
/// raising it after is paid the raise only if agreed to ([`crate::accept_raise`]).
async fn send(wallet: &Wallet<Http>, args: &Args, json: bool) -> anyhow::Result<()> {
    let payee = crate::decode(&args.target)?;
    let amount = args
        .amount
        .context("an AMOUNT to pay a Licash address: it says none")?;
    let hub = match &args.from {
        Some(hub) => hub.clone(),
        None => crate::richest(wallet)?,
    };
    let limit = args.max_fee.unwrap_or(SwapLimits::usual(amount).fee);
    let fee = wallet.plain_send_fee(&hub, amount)?;
    let what = format!(
        "Paying {} from {hub} costs {} in fees",
        say::sat(amount),
        say::fee_of(fee, amount)
    );
    go_ahead(&what, fee, limit, args.ask, json)?;
    let agreed = if args.ask || fee > limit { fee } else { limit };
    let paid = match wallet.send_within(&hub, &payee, amount, agreed).await {
        Err(e @ Error::FeeRose { .. }) => {
            let raised = crate::accept_raise(e, json)?;
            wallet.send_within(&hub, &payee, amount, raised).await?
        }
        paid => paid?,
    };
    eprintln!("payment {}", paid.id);
    crate::write_payment(&paid.payment, args.out.as_deref())?;
    crate::refresh(wallet).await;
    Ok(())
}

/// One way to pay an invoice: through the provider at `url`, from notes at
/// `hub`, as it quoted.
struct Offer {
    hub: String,
    url: String,
    quote: ViaQuote,
}

/// Pay `invoice` through the provider at `--via`, else the first the market
/// ranks of those announced that pay it, the next ones tried while nothing was locked
/// (as the app does), then follow it for `--wait` seconds.
async fn lightning(
    wallet: &Wallet<Http>,
    route: &Route,
    invoice: Payable,
    args: Args,
    json: bool,
) -> anyhow::Result<()> {
    let request = &invoice.request;
    let offers = match &args.via {
        Some(url) => {
            let hub = match &args.from {
                Some(hub) => hub.clone(),
                None => crate::richest(wallet)?,
            };
            let quote = wallet.invoice_quote_via(url, &hub, request, Msat::MAX);
            let quote = match quote.await {
                // No hub alone pays it: from several, or refused as before.
                Err(Error::Insufficient { .. }) if args.from.is_none() => {
                    return lightning_from_any(wallet, url, &invoice, &args, json).await;
                }
                quote => quote?,
            };
            vec![Offer {
                hub,
                url: url.clone(),
                quote,
            }]
        }
        None => offers(wallet, route, &invoice, args.from.as_deref(), args.relays).await?,
    };
    let limit = args
        .max_fee
        .unwrap_or(SwapLimits::usual(invoice.amount).fee);
    let chosen = &offers[0];
    let costs = chosen.quote.costs();
    let what = format!(
        "Paying {} through {} from {} costs {} in fees",
        say::sat(invoice.amount),
        chosen.url,
        chosen.hub,
        say::fee_of(costs, invoice.amount)
    );
    go_ahead(&what, costs, limit, args.ask, json)?;
    let mut agreed = limit.max(costs);
    let locks = || crate::parts::ids(wallet);
    let before = locks()?;
    let mut failed = None;
    for Offer { hub, url, quote } in &offers {
        if quote.costs() > agreed {
            continue;
        }
        let pay = |agreed| wallet.pay_invoice_via_within(url, hub, request, agreed, Some(agreed));
        let paid = match pay(agreed).await {
            // Asked more as it locks: the same provider again, if agreed.
            Err(e @ Error::FeeRose { .. }) => {
                agreed = crate::accept_raise(e, json)?;
                pay(agreed).await
            }
            paid => paid,
        };
        match paid {
            Ok(lock) => return crate::pay_invoice(wallet, lock, &before, args.wait, json).await,
            Err(e) if matches!(e, Error::FeeRose { .. }) || locks()? != before => {
                return Err(e.into())
            }
            Err(e) => {
                tracing::info!(provider = %url, "paying the invoice failed, nothing locked: {e}");
                if let Err(told) = wallet.provider_declined(ProviderKind::Invoice, url) {
                    tracing::warn!(provider = %url, "not recorded that it declined: {told}");
                }
                failed.get_or_insert(e);
            }
        }
    }
    Err(failed.context("no provider pays the invoice")?.into())
}

/// Pay `invoice` through the provider at `url` from the hubs holding notes,
/// as many as it takes: its fees are known once it locks, so `--max-fee`
/// (or the usual) bounds them, and what is paid is shown by hub.
async fn lightning_from_any(
    wallet: &Wallet<Http>,
    url: &str,
    invoice: &Payable,
    args: &Args,
    json: bool,
) -> anyhow::Result<()> {
    let limit = (args.max_fee).unwrap_or(SwapLimits::usual(invoice.amount).fee);
    let what = format!(
        "Paying {} through {url} from several hubs, its fees at most {}",
        say::sat(invoice.amount),
        say::sat(limit)
    );
    confirm(&what, args.ask)?;
    let before = crate::parts::ids(wallet)?;
    let pay = |agreed| wallet.pay_invoice_via_any(url, &invoice.request, agreed);
    let lock = match pay(limit).await {
        Err(e @ Error::FeeRose { .. }) => pay(crate::accept_raise(e, json)?).await?,
        paid => paid?,
    };
    crate::pay_invoice(wallet, lock, &before, args.wait, json).await
}

/// The ways to pay `invoice` through the providers announced on `relays`
/// (else those the hubs name), from notes at each hub holding more than it
/// asks (or `from` alone), each hub's in the order the market ranks them
/// ([`licash_wallet::Wallet::rank_offers`]): refused if none.
async fn offers(
    wallet: &Wallet<Http>,
    route: &Route,
    invoice: &Payable,
    from: Option<&str>,
    relays: Vec<String>,
) -> anyhow::Result<Vec<Offer>> {
    let relays = payout::relays_or_hubs(wallet, relays)?;
    let announced = Announcements::default();
    let from = from.map(|f| f.trim_end_matches('/'));
    let mut found = Vec::new();
    for balance in wallet.balance()? {
        if from.is_some_and(|f| f != balance.hub.trim_end_matches('/'))
            || balance.available <= invoice.amount
        {
            continue;
        }
        let at = (&relays[..], route);
        let providers = invoice_providers_with(
            wallet,
            &announced,
            at,
            &balance.hub,
            &invoice.request,
            Msat::MAX,
        );
        match providers.await {
            Ok(providers) => found.extend(providers.into_iter().map(|p| Offer {
                hub: balance.hub.clone(),
                url: p.url,
                quote: p.quote,
            })),
            Err(e) => tracing::info!(hub = %balance.hub, "no provider pays the invoice: {e:#}"),
        }
    }
    // All the hubs' together: a provider that declined waits last.
    let offer = |o: &Offer| ProviderOffer::invoice(&o.url, &o.quote);
    let offers = wallet.rank_providers(ProviderKind::Invoice, "", invoice.amount, found, offer)?;
    if offers.is_empty() {
        bail!(
            "no provider announced pays the invoice from a hub holding more than {}: \
             hubs pay no invoices themselves; name one with --via to pay from several hubs",
            say::sat(invoice.amount)
        );
    }
    Ok(offers)
}

/// Whether to go on paying `fees`, as `what` says, `limit` the most agreed
/// to beforehand: at once within it, unless `ask`. Over it, asked on a
/// terminal (unless printing JSON without `ask`), else refused naming the
/// --max-fee that pays it.
pub(crate) fn go_ahead(
    what: &str,
    fees: Msat,
    limit: Msat,
    ask: bool,
    json: bool,
) -> anyhow::Result<()> {
    let terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if fees > limit {
        let over = format!("{what}, more than --max-fee {}", say::arg(limit));
        if terminal && (ask || !json) {
            return agree(&over);
        }
        bail!("{over}: pay again with --max-fee {}", say::arg(fees));
    }
    match (ask, terminal) {
        (false, _) => Ok(()),
        (true, true) => agree(what),
        (true, false) => bail!("--ask: no terminal to ask on"),
    }
}

/// Ask whether to go ahead with `what`, if `ask`: a payment of no fees
/// limited.
pub(crate) fn confirm(what: &str, ask: bool) -> anyhow::Result<()> {
    go_ahead(what, Msat::ZERO, Msat::MAX, ask, false)
}

/// Ask the owner on the terminal whether to go ahead with `what`.
pub(crate) fn agree(what: &str) -> anyhow::Result<()> {
    eprint!("{}. Go ahead? [y/N] ", licash_api::text::terminal(what));
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    match answer.trim() {
        "y" | "Y" | "yes" => Ok(()),
        _ => bail!("not done, as answered"),
    }
}
