//! `licash-wallet receive`: what a payer needs to pay this wallet (its
//! payment code, a Lightning invoice, an address on Bitcoin for a deposit,
//! its code on Bitcoin, its Licash address), or a payment or a bearer note
//! handed over, taken.

use std::path::Path;

use anyhow::{bail, Context};
use licash_api::Payment;
use licash_nostr::{
    wallet::{
        deposit_providers_with, rank_deposit, rank_receive, receive_providers_with,
        receiving_through, Announcements,
    },
    Route,
};
use licash_transport::Http;
use licash_wallet::{DepositState, Error, Msat, Wallet};
use serde_json::json;

use crate::{say, show, show_qr};

#[derive(clap::Args)]
pub struct Args {
    /// AMOUNT in sat to ask for, or what was handed over to take: a FILE
    /// holding a payment or a bearer note (`-` for stdin; `./100` for a file
    /// named as a number), or the TEXT of a bearer note itself.
    #[arg(value_name = "AMOUNT|FILE|TEXT")]
    what: Option<String>,
    /// Instead of the code, a Lightning invoice paying this wallet AMOUNT in
    /// notes, made by a swap provider, its fee on top (its hash on stderr).
    /// `resume` takes the payment once made. Hubs make no invoices.
    #[arg(long, group = "kind")]
    lightning: bool,
    /// Instead, an address on Bitcoin and the exact amount to pay it, its
    /// fee on top, as a BIP21 URI (the deposit's hash on stderr): AMOUNT in
    /// notes through a swap provider once paid. `resume --chain` takes the
    /// notes once the payment confirmed.
    #[arg(long, group = "kind")]
    deposit: bool,
    /// Instead, the code to pay on Bitcoin, `bitcoin:...`: the wallet's
    /// silent payment address and a fallback address. `onchain scan` finds
    /// what they pay.
    #[arg(long, group = "kind")]
    onchain: bool,
    /// Instead, the wallet's Licash address, which `pay` pays by a payment
    /// printed to hand over.
    #[arg(long, group = "kind")]
    address: bool,
    /// A hub to be paid at. For a code, preferred first; repeat it for
    /// more, the first three named [default: those whose contracts have the
    /// most room to protect more, then those holding the least]. For an
    /// invoice or a deposit, the one [default: where a provider takes it].
    #[arg(long)]
    hub: Vec<String>,
    /// For an invoice or a deposit, through the swap provider at this URL,
    /// which sees the amount and which payments go to this wallet
    /// [default: of those announced on Nostr, the cheapest].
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
    /// Extra code N instead of the wallet's own (`code list`), naming no
    /// mailbox.
    #[arg(long, conflicts_with_all = ["onchain", "address", "lightning", "deposit"])]
    extra: Option<u32>,
    /// Also draw it as a QR code, on a terminal; a code in upper case,
    /// which a QR code holds in fewer modules.
    #[arg(long)]
    qr: bool,
    /// What an invoice says to its payer, up to 100 characters: the
    /// provider and its Lightning node read it too.
    #[arg(long, requires = "lightning")]
    memo: Option<String>,
    /// Taking a payment or a bearer note, trust the hub it names if it is
    /// not trusted yet.
    #[arg(long)]
    trust: bool,
}

/// What `args` asks for, of the wallet at `path`.
pub async fn run(
    wallet: &Wallet<Http>,
    path: &Path,
    route: Route,
    args: Args,
    json: bool,
) -> anyhow::Result<()> {
    let amount = match args.what.as_deref() {
        None => None,
        Some(what) => match what.parse::<Msat>() {
            Ok(amount) => Some(amount),
            Err(_) => {
                if args.lightning || args.deposit || args.onchain || args.address {
                    bail!("{what}: an AMOUNT in sat");
                }
                return take(wallet, &route, what, args.trust, json).await;
            }
        },
    };
    let hub = || -> anyhow::Result<Option<String>> {
        match &args.hub[..] {
            [] => Ok(None),
            [hub] => Ok(Some(hub.clone())),
            _ => bail!("one --hub for an invoice or a deposit"),
        }
    };
    if args.lightning {
        let amount = amount.context("an AMOUNT for the invoice")?;
        return invoice(wallet, &route, amount, (hub()?, &args), json).await;
    }
    if args.deposit {
        let amount = amount.context("an AMOUNT for the deposit")?;
        if !amount.is_whole_sat() {
            bail!("on Bitcoin, whole satoshis: not {}", say::sat(amount));
        }
        return deposit(wallet, &route, amount.sat_floor(), (hub()?, &args), json).await;
    }
    if args.address {
        if amount.is_some() {
            bail!("a Licash address asks for no amount: the payer chooses it");
        }
        let address = crate::encode(&wallet.address());
        show_qr(args.qr && !json, &address);
        show(json, json!({ "address": address }), address.clone());
        return Ok(());
    }
    if args.onchain {
        let mut code = wallet.onchain_code(true)?;
        code.amount = amount;
        let text = if args.qr { code.qr() } else { code.to_string() };
        show_qr(args.qr && !json, &text);
        show(json, json!({ "code": text, "onchain": true }), text.clone());
        return Ok(());
    }
    let hubs = match args.hub.is_empty() {
        false => args.hub,
        true => crate::contract::code_hubs(wallet, path)?,
    };
    if hubs.is_empty() {
        bail!("no hub: `licash-wallet hub add URL` trusts one");
    }
    let mut code = match args.extra {
        Some(index) => wallet.extra_code(index, &hubs)?,
        None => wallet.payment_code(&hubs)?,
    };
    code.amount = amount;
    let licash = code.licash.as_ref().expect("a Licash code");
    let mailbox = licash.mailbox.is_some();
    let text = if args.qr { code.qr() } else { code.to_string() };
    if !mailbox && args.extra.is_none() {
        eprintln!(
            "warning: none of its hubs names mailbox relays: payments they do not keep are handed over"
        );
    }
    let named: Vec<&String> = licash.locations.iter().map(|(_, url)| url).collect();
    show_qr(args.qr && !json, &text);
    show(
        json,
        json!({ "code": text, "hubs": named, "mailbox": mailbox, "onchain": false }),
        text.clone(),
    );
    Ok(())
}

/// Take what `what` hands over: the text of a bearer note, a bearer drop
/// code (the note is fetched from the relays it names), or the file at
/// that path (stdin for `-`) holding a payment, or a bearer note's text or
/// the parts of its animated QR code, one a line. Its hub is trusted if
/// `trust` and it is not yet.
async fn take(
    wallet: &Wallet<Http>,
    route: &Route,
    what: &str,
    trust: bool,
    json: bool,
) -> anyhow::Result<()> {
    let path = Path::new(what);
    if let Ok(code) = what.trim().parse::<licash_wallet::BearerDrop>() {
        return crate::bearer::take_drop(wallet, route, &code, trust, json).await;
    }
    match what.trim().parse::<licash_wallet::BearerNote>() {
        Ok(note) => return crate::bearer::take(wallet, note, trust, json).await,
        // Meant as a note's text, not as a file's name.
        Err(e) if !path.exists() && looks_like_bearer(what) => {
            return Err(anyhow::Error::from(e).context("not a bearer note"));
        }
        Err(_) => {}
    }
    let text = crate::read(path)?;
    if let Ok(code) = text.trim().parse::<licash_wallet::BearerDrop>() {
        return crate::bearer::take_drop(wallet, route, &code, trust, json).await;
    }
    if !text.trim_start().starts_with('{') {
        let note = crate::bearer::note_from(&text)
            .context("not a payment, and not a bearer note either")?;
        return crate::bearer::take(wallet, note, trust, json).await;
    }
    take_payment(wallet, &text, trust, json).await
}

/// Whether `what` starts as the text of a bearer note (or one of its parts)
/// does: `licash:` or `ur:`.
fn looks_like_bearer(what: &str) -> bool {
    let start = what.trim_start().to_ascii_lowercase();
    start.starts_with("licash:") || start.starts_with("ur:")
}

/// Take the payment in `text` and refresh its notes, trusting the hub it
/// names if `trust`.
async fn take_payment(
    wallet: &Wallet<Http>,
    text: &str,
    trust: bool,
    json: bool,
) -> anyhow::Result<()> {
    let payment: Payment = serde_json::from_str(text).context("not a payment")?;
    let received = match wallet.receive(&payment) {
        Err(Error::UnknownHub(hub)) if trust => {
            wallet.add_hub(&hub).await?;
            wallet.receive(&payment)?
        }
        Err(e @ Error::UnknownHub(_)) => bail!("{e}, or receive with --trust"),
        received => received?,
    };
    let refreshed = crate::refresh(wallet).await;
    let amount = received.amount;
    show(
        json,
        json!({
            "id": received.id, "hub": received.hub, "amount": say::json_sat(amount),
            "refreshed": refreshed,
        }),
        format!("received {}", say::sat(amount)),
    );
    Ok(())
}

/// The relays to find a provider on: `given`, else those the hubs name.
fn relays(wallet: &Wallet<Http>, given: &[String]) -> anyhow::Result<Vec<String>> {
    crate::payout::relays_or_hubs(wallet, given.to_vec())
}

/// An invoice paying the wallet `amount` at `hub`, made by the provider at
/// `--via`, else by the one announced that asks least (or a little more if
/// it pays its own invoices there in notes, as the app chooses).
async fn invoice(
    wallet: &Wallet<Http>,
    route: &Route,
    amount: Msat,
    (hub, args): (Option<String>, &Args),
    json: bool,
) -> anyhow::Result<()> {
    let memo = args.memo.as_deref();
    let (via, hub) = match (&args.via, hub) {
        (Some(via), Some(hub)) => (via.clone(), hub),
        (Some(via), None) => (via.clone(), crate::only_hub(wallet)?),
        (None, hub) => {
            let relays = relays(wallet, &args.relays)?;
            let announced = Announcements::default();
            // Its fee, whether paid in notes, at which hub, through which.
            let mut offers = Vec::new();
            for (at, _) in wallet.hubs()? {
                if hub
                    .as_deref()
                    .is_some_and(|h| h.trim_end_matches('/') != at.trim_end_matches('/'))
                {
                    continue;
                }
                let found = receive_providers_with(wallet, &announced, (&relays, route), &at);
                let found = match found.await {
                    Ok(found) => found,
                    Err(e) => {
                        tracing::info!(hub = %at, "no provider takes payments: {e:#}");
                        continue;
                    }
                };
                let usable: Vec<_> = (found.into_iter())
                    .filter(|p| (p.offer.terms.min..=p.offer.max).contains(&amount))
                    .collect();
                // Of each hub, the one the market ranks first.
                let ranked = rank_receive(wallet, &at, amount, usable)?;
                if let Some(p) = ranked.into_iter().next() {
                    let fee = p.offer.terms.fee.due(amount);
                    offers.push((fee, p.offer.notes, at.clone(), p.url));
                }
            }
            let fees: Vec<(Msat, bool)> = offers.iter().map(|o| (o.0, o.1)).collect();
            let best = receiving_through(&fees, amount).with_context(|| {
                format!(
                    "no provider announced has this wallet paid {} over Lightning: hubs make \
                     no invoices themselves",
                    say::sat(amount)
                )
            })?;
            let (_, _, at, via) = offers.swap_remove(best);
            (via, at)
        }
    };
    let invoice = wallet.invoice_through(&via, &hub, amount, memo).await?;
    eprintln!("invoice {}", invoice.hash);
    let request = invoice.request.clone().unwrap_or_default();
    show_qr(args.qr && !json && !request.is_empty(), &request);
    show(json, crate::invoice_json(&invoice), request);
    Ok(())
}

/// A deposit of `amount` sat in notes at `hub` for a coin paid on Bitcoin,
/// through the provider at `--via`, else each announced taking it, in the
/// order the market ranks them, until one answers.
async fn deposit(
    wallet: &Wallet<Http>,
    route: &Route,
    amount: u64,
    (hub, args): (Option<String>, &Args),
    json: bool,
) -> anyhow::Result<()> {
    let offers = match (&args.via, hub) {
        (Some(via), Some(hub)) => vec![(0, hub, via.clone())],
        (Some(via), None) => vec![(0, crate::only_hub(wallet)?, via.clone())],
        (None, hub) => {
            let relays = relays(wallet, &args.relays)?;
            let announced = Announcements::default();
            // What the coin pays, at which hub, through which.
            let mut offers = Vec::new();
            for (at, _) in wallet.hubs()? {
                if hub
                    .as_deref()
                    .is_some_and(|h| h.trim_end_matches('/') != at.trim_end_matches('/'))
                {
                    continue;
                }
                let found = deposit_providers_with(wallet, &announced, (&relays, route), &at);
                let found = match found.await {
                    Ok(found) => found,
                    Err(e) => {
                        tracing::info!(hub = %at, "no provider takes deposits: {e:#}");
                        continue;
                    }
                };
                let usable: Vec<_> = (found.into_iter())
                    .filter(|p| {
                        let terms = &p.offer.terms;
                        (terms.min..=terms.max.min(p.offer.max)).contains(&amount)
                    })
                    .collect();
                // Each hub's in the order the market ranks them.
                let ranked = rank_deposit(wallet, &at, amount, usable)?;
                offers.extend(
                    ranked
                        .into_iter()
                        .map(|p| (p.offer.terms.pays(amount), at.clone(), p.url)),
                );
            }
            if offers.is_empty() {
                bail!(
                    "no provider announced takes a deposit of {amount} sat on Bitcoin: hubs \
                     take none themselves"
                );
            }
            offers
        }
    };
    let mut failed = None;
    for (_, hub, via) in &offers {
        let deposit = match wallet.deposit_through(via, hub, amount).await {
            Ok(deposit) => deposit,
            Err(e) => {
                tracing::info!(provider = %via, "no deposit: {e}");
                failed.get_or_insert(e);
                continue;
            }
        };
        let text = match (&deposit.terms, &deposit.state) {
            (Some(terms), DepositState::Open) => {
                eprintln!(
                    "deposit {}: pay exactly {} sat, confirmed by block {}; refundable after block {}",
                    deposit.hash, terms.pays, terms.fund_by, terms.timeout
                );
                crate::bip21(&terms.address, terms.pays)
            }
            _ => {
                show(
                    json,
                    crate::deposit_json(&deposit),
                    crate::deposit_line(&deposit),
                );
                bail!(
                    "deposit {}: {}",
                    deposit.hash,
                    crate::deposit_state(&deposit.state)
                )
            }
        };
        show_qr(args.qr && !json, &text);
        show(json, crate::deposit_json(&deposit), text);
        return Ok(());
    }
    Err(failed.context("no provider takes the deposit")?.into())
}
