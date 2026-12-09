//! Notes and Lightning operations of the worker's open wallet.

use licash_mobile::{
    history::{lightning_activity, lightning_invoice, received_activity},
    LightningInvoice,
};
use licash_wallet::{
    hub_ways, Background, Error, HubWays, Msat, Payable, PaymentCode, PaymentNote, ProviderKind,
    ProviderOffer, Wallet, REFERENCE_AMOUNT,
};
use serde_json::{json, Value};

use web_time::Instant;

use std::collections::HashMap;

use crate::{
    fetch::Fetch, health::Looked, history::history, identities, nostr_ops::Nostr, onchain, views::*,
};

pub type WebWallet = Wallet<Fetch>;
pub const NO_PAYER: &str = "no swap provider pays Lightning invoices from a hub you trust now";

pub fn hubs(wallet: &WebWallet) -> Result<Vec<Hub>, Failure> {
    Ok(wallet
        .hubs()?
        .into_iter()
        .map(|(url, info)| Hub::of(url, &info, wallet.network()))
        .collect())
}

/// The hubs the deploy names that answer, then those announced on Nostr
/// (also on the relays `relays`) that answer as the key that announced them,
/// each hub once, in the order [`FoundHub::ranked`] gives by what the swap
/// providers `providers` and those announced advertise. Providers not
/// answering leave the hubs without ways, in the order found.
pub async fn discover(
    wallet: &WebWallet,
    deploy: &[String],
    providers: &[String],
    nostr: &Nostr,
    relays: &[String],
) -> Vec<FoundHub> {
    let mut found = Vec::new();
    let mut addresses = Vec::new();
    for url in deploy {
        if let Ok(info) = wallet.hub_info(url).await {
            addresses.push(info.address);
            let hub = Hub::of(url.clone(), &info, wallet.network());
            found.push((
                FoundHub {
                    name: host(url),
                    hub,
                    ways: None,
                },
                info,
            ));
        }
    }
    for (name, url, info) in nostr.hubs(wallet, relays).await {
        if addresses.contains(&info.address) {
            continue;
        }
        addresses.push(info.address);
        let hub = Hub::of(url.clone(), &info, wallet.network());
        found.push((
            FoundHub {
                name: name.or_else(|| host(&url)),
                hub,
                ways: None,
            },
            info,
        ));
    }
    if found.is_empty() {
        return Vec::new();
    }
    let infos = nostr.provider_infos(wallet, providers).await;
    FoundHub::ranked(found, infos.as_deref())
}

/// The ways in and out of the hub at `url` for [`REFERENCE_AMOUNT`], as the
/// providers last asked advertise them: none if the hub is not trusted or
/// no provider was asked.
pub fn hub_ways_of(
    wallet: &WebWallet,
    nostr: &Nostr,
    url: &str,
) -> Result<Option<HubWays>, Failure> {
    let Some(providers) = nostr.kept_infos() else {
        return Ok(None);
    };
    Ok(wallet
        .hubs()?
        .into_iter()
        .find(|(kept, _)| kept == url)
        .map(|(_, info)| hub_ways(&info.address, &providers, REFERENCE_AMOUNT)))
}

fn host(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
}

pub fn balance(wallet: &WebWallet) -> Result<Balance, Failure> {
    let mut balance = Balance::default();
    for hub in wallet.balance()? {
        balance.notes_msat = balance.notes_msat.saturating_add(hub.available.msat());
        balance.notes_pending_msat = balance
            .notes_pending_msat
            .saturating_add(hub.pending.msat());
    }
    onchain::count_held(wallet, chain_tip(wallet), &mut balance)?;
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX));
    balance.opening_coins =
        licash_mobile::sending::deposited(wallet, &onchain::opening_coins(wallet, now)?)?;
    Ok(balance)
}

/// The chain's height as the vaults last saw it, or the last block the
/// wallet looked in: 0 if neither is known.
#[cfg(feature = "vaults")]
fn chain_tip(wallet: &WebWallet) -> u32 {
    crate::vault::vaults().tip(wallet)
}

#[cfg(not(feature = "vaults"))]
fn chain_tip(_: &WebWallet) -> u32 {
    0
}

pub fn payment_code(wallet: &WebWallet, amount_msat: Option<u64>) -> Result<Code, Failure> {
    let hubs = wallet
        .hubs()?
        .into_iter()
        .map(|(url, _)| url)
        .collect::<Vec<_>>();
    let mut code = wallet.payment_code(&hubs)?;
    code.amount = amount_msat.filter(|n| *n != 0).map(Msat::from_msat);
    Ok(code.into())
}

fn pay_at(
    wallet: &WebWallet,
    text: &str,
    amount_msat: Option<u64>,
) -> Result<(PaymentCode, String, Msat), Failure> {
    let code: PaymentCode = text.trim().parse().map_err(Failure::invalid)?;
    code.check(wallet.network()).map_err(Failure::invalid)?;
    let amount = match (amount_msat.map(Msat::from_msat), code.amount) {
        (Some(amount), Some(asked)) if amount != asked => {
            return Err(Failure::invalid(format!(
                "the code asks for {asked}, not {amount}"
            )));
        }
        (Some(amount), _) | (None, Some(amount)) => amount,
        (None, None) => return Err(Failure::invalid("how much to pay: the code does not say")),
    };
    if let Some(licash) = &code.licash {
        if let Some(hub) = wallet.hub_to_pay(licash, amount)? {
            return Ok((code, hub, amount));
        }
    }
    let none = format!("no hub it names is one trusted holding {amount} and the fee");
    let onchain = code.silent.as_ref().map(ToString::to_string).or_else(|| {
        code.address
            .as_ref()
            .map(|a| a.assume_checked_ref().to_string())
    });
    Err(Failure::invalid(onchain.map_or_else(
        || none.clone(),
        |to| format!("{none}: pay {to} on Bitcoin"),
    )))
}

pub fn pay_quote(
    wallet: &WebWallet,
    code: &str,
    amount_msat: Option<u64>,
) -> Result<PayQuote, Failure> {
    let (_, hub, amount) = pay_at(wallet, code, amount_msat)?;
    let fee = wallet.send_fee(&hub, amount)?;
    Ok(PayQuote {
        hub,
        amount_msat: amount.msat(),
        fee_msat: fee.msat(),
        trusted: true,
        ..PayQuote::default()
    })
}

/// [`pay_quote`] of all the notes at the one hub the code names holding the
/// most, whole sat of it, as [`licash_mobile::sendall::all`] solves: paid
/// then as any amount is.
pub fn pay_all_quote(wallet: &WebWallet, code: &str) -> Result<PayQuote, Failure> {
    let code: PaymentCode = code.trim().parse().map_err(Failure::invalid)?;
    let all = licash_mobile::sendall::all(wallet, &code)?;
    Ok(PayQuote {
        hub: all.hub,
        amount_msat: all.amount.msat(),
        fee_msat: all.fee.msat(),
        trusted: true,
        ..PayQuote::default()
    })
}

pub async fn pay(
    wallet: &WebWallet,
    text: &str,
    amount_msat: Option<u64>,
    note: Option<String>,
    share: Option<u32>,
) -> Result<Paid, Failure> {
    if share.is_some_and(|share| share != 0) {
        return Err(Failure::invalid(
            "extra payment codes are not in the web wallet",
        ));
    }
    let (code, hub, amount) = pay_at(wallet, text, amount_msat)?;
    let code = code
        .licash
        .ok_or_else(|| Failure::invalid("not a Licash code"))?;
    let text = note
        .filter(|n| !n.trim().is_empty())
        .as_deref()
        .map(licash_wallet::note_text)
        .transpose()?;
    let paid = wallet
        .pay_code_saying(&hub, &code, amount, &PaymentNote { text, from: None })
        .await?;
    // A payment its hub does not keep is mailed to its payee's mailbox at
    // once, if the code names one; else, or if no relay takes it, mailed
    // again by the rounds, and handed over meanwhile.
    let (mut delivered, mut undelivered) = (false, None);
    if !paid.kept {
        match crate::nostr_ops::deliver(wallet).await {
            Ok(mailing) => {
                delivered = mailing.mailed.contains(&paid.id);
                undelivered = mailing
                    .failed
                    .into_iter()
                    .find_map(|(id, why)| (id == paid.id).then_some(why));
            }
            Err(error) => undelivered = Some(error.to_string()),
        }
    }
    let handover = if paid.kept || delivered {
        None
    } else {
        Some(serde_json::to_string(&paid.payment).map_err(Failure::failed)?)
    };
    Ok(Paid {
        id: paid.id,
        amount_msat: amount.msat(),
        hub,
        kept: paid.kept,
        delivered,
        handover,
        undelivered,
    })
}

pub async fn receive(wallet: &WebWallet, payment: &str, trust: bool) -> Result<Activity, Failure> {
    let payment: licash_api::Payment =
        serde_json::from_str(payment.trim()).map_err(|_| Failure::invalid("not a payment"))?;
    let received = match wallet.receive(&payment) {
        Err(Error::UnknownHub(url)) if trust => {
            wallet.add_hub(&url).await?;
            wallet.receive(&payment)?
        }
        received => received?,
    };
    if let Err(error) = wallet.refresh().await {
        tracing::info!(%error, "notes received stay as they are for now");
    }
    Ok(received_activity(
        &received,
        wallet.payment_note(&received.id)?.as_ref(),
    ))
}

/// The payments the hubs and the mailbox hold for the wallet, what went wrong
/// that the person must know, and how the connections answered.
pub async fn collect(
    wallet: &WebWallet,
    nostr: &Nostr,
) -> Result<(Vec<Activity>, Vec<String>, Looked), Failure> {
    if wallet.hubs()?.is_empty() {
        return Ok((Vec::new(), Vec::new(), Looked::default()));
    }
    let mut inbox = wallet.collect_inbox().await?;
    let mut errors = Vec::new();
    // A hub not answering is not a problem: the connections say, as the
    // hubs are asked again what they serve, which hubs answer.
    let mut looked = Looked::default();
    // Then the mailbox: what hubs did not keep for the wallet, mailed to it.
    let (mailed, problems, relays) = nostr.collect_mail(wallet).await;
    errors.extend(problems.into_iter().map(|p| format!("mailbox: {p}")));
    looked.relays = relays;
    inbox.received.extend(mailed);
    if !inbox.received.is_empty() {
        if let Err(error) = wallet.refresh().await {
            errors.push(error.to_string());
        }
    }
    let notes = wallet.payment_notes()?;
    // What the wallet's extra codes took and paid on to it, as the Android
    // core tells it: the lines of the payments taken at a code, rather than
    // those they paid on.
    let codes = &inbox.codes;
    let (at_codes, swept) = if codes.received.is_empty() && codes.swept.is_empty() {
        Default::default()
    } else {
        identities::code_lines(wallet)?
    };
    let taken: Vec<&String> = codes.received.iter().map(|(_, r)| &r.id).collect();
    let received = inbox
        .received
        .iter()
        .filter(|r| !swept.contains(&r.id))
        .map(|r| received_activity(r, notes.get(&r.id)))
        .chain(at_codes.into_iter().filter(|a| taken.contains(&&a.id)))
        .collect();
    Ok((received, errors, looked))
}

pub async fn invoice_offers(
    wallet: &WebWallet,
    providers: &[String],
    invoice: &Payable,
) -> Result<Vec<InvoiceQuote>, Failure> {
    let mut found = Vec::new();
    for balance in wallet.balance()? {
        if balance.available <= invoice.amount {
            continue;
        }
        for provider in providers {
            if let Ok(quote) = wallet
                .invoice_quote_via(provider, &balance.hub, &invoice.request, Msat::MAX)
                .await
            {
                found.push((balance.hub.clone(), provider.clone(), quote));
            }
        }
    }
    // All the hubs' together, in the order the market ranks them.
    let offer = |(_, url, quote): &(String, String, licash_wallet::ViaQuote)| {
        ProviderOffer::invoice(url, quote)
    };
    let ranked = wallet.rank_providers(ProviderKind::Invoice, "", invoice.amount, found, offer)?;
    let offers: Vec<InvoiceQuote> = (ranked.into_iter())
        .map(|(hub, url, quote)| InvoiceQuote {
            hub,
            amount_msat: invoice.amount.msat(),
            fee_msat: quote.costs().msat(),
            description: invoice.description.clone(),
            provider: ViaProvider {
                url,
                name: None,
                fee_msat: quote.fee.msat(),
                lock_fee_msat: quote.lock_fee.msat(),
                refund_blocks: quote.refund_blocks,
            },
        })
        .collect();
    if offers.is_empty() {
        return Err(Failure::invalid(NO_PAYER));
    }
    Ok(offers)
}

pub async fn pay_invoice(
    wallet: &WebWallet,
    providers: &[String],
    invoice: &Payable,
    hub: &str,
    provider: &str,
    max_fee: Msat,
    lock_fee: Msat,
) -> Result<Activity, Failure> {
    let most = max_fee.saturating_add(lock_fee);
    let locked = || -> Result<Vec<String>, Failure> {
        Ok(wallet.locks()?.into_iter().map(|lock| lock.id).collect())
    };
    let before = locked()?;
    let error = match wallet
        .pay_invoice_via_within(provider, hub, &invoice.request, max_fee, Some(most))
        .await
    {
        Ok(lock) => return Ok(lightning_activity(&lock, &invoice.request)),
        Err(error) => error,
    };
    if matches!(error, Error::FeeRose { .. }) || locked()? != before {
        return Err(error.into());
    }
    // Refused before anything was locked: told to the market.
    let _ = wallet.provider_declined(ProviderKind::Invoice, provider);
    let offers = invoice_offers(wallet, providers, invoice)
        .await
        .unwrap_or_default();
    for other in offers {
        if other.fee_msat > most.msat() || (other.provider.url == provider && other.hub == hub) {
            continue;
        }
        let maximum = Msat::from_msat(other.provider.fee_msat);
        match wallet
            .pay_invoice_via_within(
                &other.provider.url,
                &other.hub,
                &invoice.request,
                maximum,
                Some(most),
            )
            .await
        {
            Ok(lock) => return Ok(lightning_activity(&lock, &invoice.request)),
            Err(error) if locked()? != before => return Err(error.into()),
            Err(_) => {
                let _ = wallet.provider_declined(ProviderKind::Invoice, &other.provider.url);
            }
        }
    }
    Err(error.into())
}

fn before_fee(fee: licash_api::Fee, total: Msat) -> Msat {
    let (mut low, mut high) = (0, total.msat());
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let amount = Msat::from_msat(mid);
        if amount
            .checked_add(fee.due(amount))
            .is_some_and(|cost| cost <= total)
        {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    Msat::from_msat(low)
}

/// Whether any of `providers` takes payments over Lightning for the wallet at a
/// hub it trusts now: what Receive asks to offer Lightning.
pub async fn takes_lightning(wallet: &WebWallet, providers: &[String]) -> Result<bool, Failure> {
    for (hub, _) in wallet.hubs()? {
        for provider in providers {
            if wallet.receive_offer(provider, &hub).await.is_ok() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub async fn ask_invoice(
    wallet: &WebWallet,
    providers: &[String],
    amount: Msat,
    memo: Option<String>,
    exact: bool,
    code: Option<u32>,
) -> Result<LightningInvoice, Failure> {
    let memo = memo
        .filter(|m| !m.trim().is_empty())
        .map(|m| licash_api::memo(&m).map_err(|p| Failure::invalid(p.message)))
        .transpose()?;
    let mut best = None;
    for (hub, _) in wallet.hubs()? {
        let mut usable = Vec::new();
        for provider in providers {
            let Ok(offer) = wallet.receive_offer(provider, &hub).await else {
                continue;
            };
            // An invoice for an extra code asks `amount` of the payer, as the
            // Android core does: its notes are made of what is left of it.
            if exact
                && code.is_none()
                && !offer
                    .info
                    .features
                    .iter()
                    .any(|f| f == licash_api::swaps::FEATURE_RECEIVE_EXACT)
            {
                continue;
            }
            let paid = if exact {
                before_fee(offer.terms.fee, amount)
            } else {
                amount
            };
            if paid.is_zero() || !(offer.terms.min..=offer.max).contains(&paid) {
                continue;
            }
            usable.push((provider.as_str(), offer, paid));
        }
        // Of each hub, the one the market ranks first; of those, as before,
        // the cheapest, paid in notes if as cheap.
        let offer = |(url, offer, _): &(&str, licash_wallet::ReceiveOffer, Msat)| {
            ProviderOffer::receive(url, offer, amount)
        };
        let ranked = wallet.rank_providers(ProviderKind::Receive, &hub, amount, usable, offer)?;
        if let Some((provider, offer, paid)) = ranked.into_iter().next() {
            let key = (offer.terms.fee.due(paid), !offer.notes);
            if best
                .as_ref()
                .is_none_or(|(cheapest, _, _, _)| key < *cheapest)
            {
                best = Some((key, hub.clone(), provider, paid));
            }
        }
    }
    let Some((_, hub, provider, paid)) = best else {
        let what = if exact {
            format!("an invoice of {amount}")
        } else {
            amount.to_string()
        };
        return Err(Failure::invalid(format!(
            "no swap provider takes {what} over Lightning at a hub you trust now"
        )));
    };
    let result = if let Some(index) = code {
        wallet
            .invoice_at_code(index, provider, &hub, paid, memo.as_deref())
            .await
    } else if exact {
        wallet
            .invoice_exact_through(provider, &hub, amount.msat(), memo.as_deref(), None)
            .await
    } else {
        wallet
            .invoice_through(provider, &hub, amount, memo.as_deref())
            .await
    };
    invoice_now(wallet, result, code)
}

pub fn invoice_now(
    wallet: &WebWallet,
    result: Result<licash_wallet::Invoice, Error>,
    code: Option<u32>,
) -> Result<LightningInvoice, Failure> {
    match result {
        Ok(invoice) => Ok(lightning_invoice(&invoice, None)),
        Err(Error::Pending { id, reason }) => {
            let invoices = match code {
                Some(index) => wallet.code_invoices(index)?,
                None => wallet.invoices()?,
            };
            match invoices.iter().find(|i| i.hash == id) {
                Some(invoice) => Ok(lightning_invoice(invoice, Some(reason))),
                None => Err(Failure::Pending { reason }),
            }
        }
        Err(error) => Err(error.into()),
    }
}

fn snapshot(wallet: &WebWallet) -> Result<Value, Failure> {
    let invoices: Vec<_> = wallet
        .invoices()?
        .iter()
        .map(|i| lightning_invoice(i, None))
        .collect();
    Ok(json!([
        balance(wallet)?,
        hubs(wallet)?,
        history(wallet, &HashMap::new())?,
        invoices
    ]))
}

/// What a round made of the wallet: whether it changed, the problem the
/// person must know of, if any, and how the connections answered.
pub struct Round {
    pub changed: bool,
    pub problem: Option<String>,
    pub looked: Looked,
}

pub async fn round(wallet: &WebWallet, nostr: &Nostr, relearn: bool) -> Round {
    let _background = Background::enter();
    let mut errors = Vec::new();
    let mut looked = Looked::default();
    let before = snapshot(wallet);
    if relearn {
        match wallet.hubs() {
            Ok(hubs) => {
                for (hub, _) in hubs {
                    let asked = Instant::now();
                    let answered = wallet.refresh_hub(&hub).await.is_ok();
                    let took = u64::try_from(asked.elapsed().as_millis()).unwrap_or(u64::MAX);
                    looked.hubs.push((hub, answered.then_some(took)));
                }
            }
            Err(error) => errors.push(error.to_string()),
        }
    }
    let mut changed = false;
    match wallet.resume().await {
        Ok(resumed) => {
            changed |= !resumed.paid.is_empty() || !resumed.abandoned.is_empty();
            errors.extend(resumed.pending.into_iter().map(|(_, reason)| reason));
        }
        Err(error) => errors.push(error.to_string()),
    }
    // Bearer notes left being made or taken, finished: none recovered.
    licash_mobile::bearers::resume(wallet).await;
    match collect(wallet, nostr).await {
        Ok((received, failed, answered)) => {
            changed |= !received.is_empty();
            errors.extend(failed);
            looked.relays = answered.relays;
        }
        Err(error) => errors.push(error.to_string()),
    }
    // Every note its hub knows the amount of, as the Android core's resume:
    // a contract's funded notes, and those a hub did not answer for before.
    if let Err(error) = wallet.refresh().await {
        tracing::info!(%error, "notes stay as they are for now");
    }
    // Payments owed mailboxes that no relay took yet, or that their payees
    // did not collect from hubs in time (the wallet's own records say which).
    if wallet.delivering().is_ok_and(|due| due > 0) {
        match crate::nostr_ops::deliver(wallet).await {
            Ok(mailing) => changed |= !mailing.mailed.is_empty(),
            Err(error) => errors.push(error.to_string()),
        }
    }
    nostr.refresh_providers(wallet).await;
    match (before, snapshot(wallet)) {
        (Ok(before), Ok(after)) => changed |= before != after,
        (Err(error), _) | (_, Err(error)) => errors.push(error.to_string()),
    }
    Round {
        changed,
        problem: (!errors.is_empty()).then(|| errors.join("\n")),
        looked,
    }
}
