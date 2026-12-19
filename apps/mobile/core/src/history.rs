//! The history of a wallet, a line's details and the notes it spent and
//! made, read from the SDK's wallet over any transport: the lines and how
//! they are told, with no I/O of their own, for the native wallet
//! (`crate::Wallet`) and the browser's to share.
//!
//! What only an app can tell (the times of blocks, the contracts it keeps,
//! the coins it holds aside) comes in [`HistoryParts`] and [`DetailsParts`].

use std::collections::{HashMap, HashSet};

use bitcoin::{OutPoint, Txid};
use licash_wallet::{
    Bearer, BearerState, BridgeDust, CodeActivity, DepositState, DustState, Msat, PartTo,
    PaymentCode, PaymentNote, PayoutProgress, PayoutState, Swap, SwapState, Transport,
};

use crate::{
    onchain_msat, sending, Activity, Details, Kind, LicashError, LightningInvoice, LockStep,
    NoteLine, NotesOf, NotesPaid, Onchain, PaidTo, PayoutSteps, State, BEARER_MEMO,
    BEARER_TAKEN_BACK, BEARER_TAKEN_BACK_MEMO, BRIDGE_TOP_UP_MEMO, MOVE_REFUND_MEMO,
};

/// What [`history`] cannot read from the wallet.
pub struct HistoryParts<'a> {
    /// The times the blocks of the coins found claim, by height: none
    /// where not learned.
    pub times: HashMap<u32, i64>,
    /// What the coins held for a challenge's fee are held under: the txid of
    /// no transaction.
    pub aside: Vec<Txid>,
    /// The transactions contracts paid the wallet back by as they closed,
    /// each with its contract's hub.
    pub returning: HashMap<Txid, String>,
    /// Every contract, as a line of the history.
    pub contracts: Vec<Activity>,
    /// The lines of the payments taken at the wallet's extra codes, and the
    /// ids of the payments they paid on to the wallet, not shown themselves.
    pub code_lines: (Vec<Activity>, HashSet<String>),
    /// Each contract whose funded part came back as notes: its hub, what
    /// she funded and when it began ([`issued_receipts`]). Those notes are
    /// no line of their own: their contract's line says them.
    pub funded: Vec<(String, u64, i64)>,
    /// The coins contracts' fundings spent, with their values: each keeps
    /// its line, as received, once its spend is in a block and the wallet
    /// lists it no more ([`funding_coins`]).
    pub deposits: Vec<(OutPoint, u64)>,
    /// Whether the refund `txid` made of a deposit was found in a block.
    pub refund_found: &'a dyn Fn(Txid) -> bool,
}

/// What [`details`] cannot read from the wallet.
pub struct DetailsParts<'a> {
    /// The chain's height as last seen: 0 if not seen.
    pub tip: u32,
    /// What the coins held for a challenge's fee are held under.
    pub aside: &'a dyn Fn() -> Result<Vec<Txid>, LicashError>,
    /// More of the line of the contract `id`, if any.
    pub contract: &'a dyn Fn(&str) -> Result<Option<Details>, LicashError>,
}

/// What a payment's note says on its line: the note of a bridge top-up names
/// the account's key, so it says what it was instead.
fn sent_memo(text: String) -> String {
    if licash_api::bridge::is_deposit_note(&text) {
        BRIDGE_TOP_UP_MEMO.to_string()
    } else {
        text
    }
}

/// Everything paid and received, coins on Bitcoin not moved yet first,
/// then the newest first.
pub fn history<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    parts: HistoryParts<'_>,
) -> Result<Vec<Activity>, LicashError> {
    let mut history = Vec::new();
    let me = wallet.address();
    let notes = wallet.payment_notes()?;
    // A payment to itself that pays no amount of its own accord (a refresh of
    // the notes its hub knew the amounts of, a reshaping) is a line of notes
    // kept private, told apart from the rest by its payee: the apps show them
    // in advanced mode only. One that pays an amount to itself was asked for:
    // it is shown as paid to oneself. A price paid to a hub for an object of
    // the backup is its own line, shown in every mode.
    // A bearer note is the line of the payment that made it; the payment
    // that swept one into the wallet is a receipt, marked as one.
    let bearers = wallet.bearers()?;
    let made: HashMap<&str, &Bearer> = bearers
        .iter()
        .filter_map(|b| Some((b.paid.as_deref()?, b)))
        .collect();
    let sweeps: HashMap<&str, &Bearer> = bearers
        .iter()
        .filter_map(|b| Some((b.swept.as_deref()?, b)))
        .collect();
    for sent in wallet.sends()? {
        let bearer = made.get(sent.id.as_str());
        let to_self = sent.payee == me;
        let kind = match bearer {
            _ if sent.dust_donation => Kind::DustDonation,
            Some(_) => Kind::Bearer,
            None if sent.paid_hub => Kind::HubBackup,
            None if to_self && sent.maintenance => Kind::Refreshed,
            None if to_self => Kind::SentToSelf,
            None => Kind::Sent,
        };
        let (state, detail) = match bearer {
            Some(b) => bearer_state(b),
            None => match sent.state {
                licash_wallet::State::Done => (State::Done, sent.hub),
                licash_wallet::State::Abandoned(why) => (State::Failed, why),
                _ => (State::Pending, sent.hub),
            },
        };
        let memo = notes
            .get(&sent.id)
            .and_then(|n| n.text.clone())
            .map(sent_memo);
        // A donation is all fee to its hub: shown as what was given.
        let (amount, fee) = match sent.dust_donation {
            true => (sent.fee, Msat::ZERO),
            false => (sent.amount, sent.fee),
        };
        history.push(Activity {
            id: sent.id,
            kind,
            state,
            amount_msat: amount.msat(),
            fee_msat: fee.msat(),
            detail,
            at: Some(sent.created_at),
            memo,
            from: None,
            code: None,
            to: None,
        });
    }
    history.extend(wallet.bridge_dust()?.into_iter().map(bridge_dust_activity));
    let deposits = wallet.deposits()?;
    let invoices = wallet.invoices()?;
    // A move's notes, and an invoice's, are received under its lock:
    // shown as the move or the invoice.
    let locks = deposits.iter().filter_map(|d| d.lock.as_ref());
    let locks = locks.chain(invoices.iter().filter_map(|i| i.lock.as_ref()));
    let locks: Vec<&String> = locks.collect();
    let receipts = wallet.receipts()?.into_iter();
    let receipts = receipts.filter(|r| !locks.contains(&&r.id));
    history.extend(receipts.map(|r| {
        let line = received_activity(&r, notes.get(&r.id));
        match sweeps.get(r.id.as_str()) {
            Some(bearer) => swept_activity(line, bearer),
            None => line,
        }
    }));
    // An invoice is a payment once paid: its hub locked notes to it.
    let paid = invoices.iter().filter(|i| i.lock.is_some());
    history.extend(paid.map(invoice_activity));
    // A move its hub never answered moved nothing.
    let answered = deposits
        .iter()
        .filter(|d| d.terms.is_some() || d.state == DepositState::Open);
    history.extend(answered.map(|d| {
        let mut activity = moved_activity(d);
        // Its refund made, not yet found in a block.
        if let DepositState::Refunded(txid) = &d.state {
            if !(parts.refund_found)(*txid) {
                activity.detail = format!("refund {txid} on its way");
            }
        }
        activity
    }));
    for lock in wallet.locks()? {
        if let Some(via) = &lock.via {
            history.push(lightning_activity(&lock, &via.invoice));
        }
    }
    history.extend(payout_activities(wallet)?);
    history.extend(swap_activities(wallet)?);
    history.extend(parts.contracts);
    // A coin is a line of its own: received, whatever became of it.
    let coin_line = |outpoint: OutPoint, value: u64, height: u32, state: State| {
        let (kind, detail) = match parts.returning.get(&outpoint.txid) {
            Some(hub) => (Kind::Closed, hub.clone()),
            None => (Kind::Onchain, format!("block {height}")),
        };
        let refunded = deposits
            .iter()
            .any(|d| matches!(&d.state, DepositState::Refunded(txid) if *txid == outpoint.txid));
        Activity {
            id: outpoint.to_string(),
            kind,
            state,
            amount_msat: onchain_msat(value),
            fee_msat: 0,
            detail,
            // Its block's: until learned, with those under way first.
            at: parts.times.get(&height).copied(),
            memo: refunded.then(|| MOVE_REFUND_MEMO.to_string()),
            from: None,
            code: None,
            to: None,
        }
    };
    // What the wallet sent is told by what it wrote down when it sent: of
    // its transactions of its coins, a move to notes, a contract's funding
    // and a send look alike, and are told by what they were made for.
    let sent = sending::made(wallet)?;
    let sent_by: HashSet<Txid> = sent.iter().map(|s| s.txid).collect();
    for coin in wallet.silent_coins()? {
        let state = match coin.spending {
            Some(by) if !parts.aside.contains(&by) && !sent_by.contains(&by) => State::Pending,
            _ => State::Done,
        };
        history.push(coin_line(coin.outpoint, coin.value, coin.height, state));
    }
    for send in sent {
        // Once its spend is in a block the wallet no longer lists the coin.
        let (coin, value, height) = send.coin;
        let id = coin.to_string();
        if !history.iter().any(|a| a.id == id) {
            history.push(coin_line(coin, value, height, State::Done));
        }
        let (state, at) = match send.height {
            Some(_) => (State::Done, Some(send.at)),
            None => (State::Pending, None),
        };
        history.push(Activity {
            id: send.txid.to_string(),
            kind: Kind::SentOnchain,
            state,
            amount_msat: onchain_msat(send.paid),
            fee_msat: onchain_msat(send.fee.unwrap_or(0)),
            detail: send.to,
            at,
            memo: None,
            from: None,
            code: None,
            to: None,
        });
    }
    // The coin that paid a contract's funding: the wallet lists it no more
    // once the spend is in a block, the contract's record keeps it.
    let missing: Vec<(OutPoint, u64)> = (parts.deposits.iter().copied())
        .filter(|(outpoint, _)| !history.iter().any(|a| a.id == outpoint.to_string()))
        .collect();
    for (coin, value, height) in funding_coins(wallet, &missing)? {
        history.push(coin_line(coin, value, height, State::Done));
    }
    // A payment an extra code took, rather than what it paid on.
    let (at_codes, swept) = parts.code_lines;
    history.retain(|a| a.kind != Kind::Received || !swept.contains(&a.id));
    history.extend(at_codes);
    // Her part of a coin a contract took, back as notes: not a payment, and
    // no line: its contract's line says it, her coin's the rest.
    let funded = parts.funded.iter().map(|(h, f, at)| (h.as_str(), *f, *at));
    let issued = issued_receipts(&history, funded);
    history.retain(|a| !issued.contains(&a.id));
    history.sort_by_key(|a| (a.at.is_some(), std::cmp::Reverse(a.at)));
    Ok(history)
}

/// A donation to a bridge's operator as a line: the bridge's URL its
/// `detail`, nothing paid on top.
fn bridge_dust_activity(d: BridgeDust) -> Activity {
    let state = match d.state {
        DustState::Pending => State::Pending,
        DustState::Done => State::Done,
        DustState::Failed => State::Failed,
    };
    Activity {
        id: d.id,
        kind: Kind::DustDonation,
        state,
        amount_msat: d.amount.msat(),
        fee_msat: 0,
        detail: d.url,
        at: Some(d.created_at),
        memo: None,
        from: None,
        code: None,
        to: None,
    }
}

/// Of `deposits`, the coins contracts' fundings spent, each with its value
/// and block, as the wallet's journal found it: the coin is listed no more
/// once its spend is in a block, but the journal keeps every coin found.
/// One it never found is left out.
pub fn funding_coins<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    deposits: &[(OutPoint, u64)],
) -> Result<Vec<(OutPoint, u64, u32)>, LicashError> {
    if deposits.is_empty() {
        return Ok(Vec::new());
    }
    let journal = wallet.journal()?;
    Ok(deposits
        .iter()
        .filter_map(|(outpoint, value)| {
            let found = journal.coins.iter().find(|c| c.txid == outpoint.txid);
            Some((*outpoint, *value, found?.height))
        })
        .collect())
}

/// The notes the line of the history of `kind` and `id` spent, and
/// those it made the wallet's: none for a line on Bitcoin alone, nor
/// before its notes are locked or taken.
pub fn notes_of<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    kind: Kind,
    id: String,
) -> Result<NotesOf, LicashError> {
    let unknown = || LicashError::invalid(format!("nothing in the history is {id}"));
    let operations: Vec<String> = match kind {
        Kind::Sent
        | Kind::Received
        | Kind::Funded
        | Kind::Lightning
        | Kind::Refreshed
        | Kind::HubBackup
        | Kind::SentToSelf
        | Kind::Bearer => vec![id.clone()],
        Kind::DustDonation => match wallet.sends()?.iter().any(|s| s.id == id) {
            true => vec![id.clone()],
            false => Vec::new(),
        },
        Kind::Moved => {
            let deposit = wallet.deposits()?.into_iter().find(|d| d.hash == id);
            deposit.ok_or_else(unknown)?.lock.into_iter().collect()
        }
        Kind::Invoice => {
            let invoice = wallet.invoices()?.into_iter().find(|i| i.hash == id);
            invoice.ok_or_else(unknown)?.lock.into_iter().collect()
        }
        Kind::Payout => {
            let payout = wallet.payouts()?.into_iter().find(|p| p.hash == id);
            payout.ok_or_else(unknown)?.lock.into_iter().collect()
        }
        // Its lock spends at one hub, the provider's lock it claims
        // makes notes at the other.
        Kind::Swap => {
            let swap = wallet.swaps()?.into_iter().find(|s| s.hash == id);
            let swap = swap.ok_or_else(unknown)?;
            swap.lock.into_iter().chain(swap.theirs).collect()
        }
        Kind::Onchain | Kind::Closed | Kind::Contract | Kind::SentOnchain => Vec::new(),
    };
    let me = wallet.address();
    let mut notes = licash_wallet::OperationNotes::default();
    let mut paid = Vec::new();
    for operation in &operations {
        let of = wallet.operation_notes(operation)?;
        // Its notes spent are at its hub.
        if let Some(hub) = of.spent.first().map(|n| n.hub.clone()) {
            for part in wallet.operation_parts(operation)? {
                let to = match &part.to {
                    PartTo::Payee(payee) if *payee == me => PaidTo::Itself,
                    PartTo::Payee(_) => PaidTo::Payee,
                    PartTo::Hub => PaidTo::Hub,
                    _ => PaidTo::Kept,
                };
                paid.push(NotesPaid {
                    to,
                    hub: hub.clone(),
                    amount_msat: part.amount.msat(),
                });
            }
        }
        notes.spent.extend(of.spent);
        notes.made.extend(of.made);
    }
    let itself: Vec<String> = wallet
        .sends()?
        .into_iter()
        .filter(|s| s.payee == me)
        .map(|s| s.id)
        .collect();
    let line = |n: licash_wallet::NoteRecord| NoteLine {
        made_by_itself: itself.contains(&n.made_by),
        known_to_hub: n.known_to_hub,
        id: n.id,
        hub: n.hub,
        amount_msat: n.amount.msat(),
        made_by: n.made_by,
        spent_by: n.spent_by,
        gone: n.gone,
        added_at: n.added_at,
    };
    Ok(NotesOf {
        spent: notes.spent.into_iter().map(line).collect(),
        made: notes.made.into_iter().map(line).collect(),
        paid,
    })
}

/// More of the line of the history of `kind` and `id`: what it cost
/// and where it stands on Bitcoin, as far as the wallet looked. A coin
/// the wallet does not hold is one on its way, in no block yet.
pub fn details<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    kind: Kind,
    id: String,
    parts: DetailsParts<'_>,
) -> Result<Details, LicashError> {
    let unknown = || LicashError::invalid(format!("nothing in the history is {id}"));
    match kind {
        Kind::Sent | Kind::Refreshed | Kind::HubBackup | Kind::SentToSelf | Kind::Bearer => {
            let sent = wallet.sends()?.into_iter().find(|s| s.id == id);
            let hub = sent.ok_or_else(unknown)?.hub;
            Ok(Details::Notes { hub })
        }
        Kind::DustDonation => {
            let sent = wallet.sends()?.into_iter().find(|s| s.id == id);
            let hub = match sent {
                Some(sent) => sent.hub,
                None => {
                    (wallet.bridge_dust()?.into_iter().find(|d| d.id == id))
                        .ok_or_else(unknown)?
                        .url
                }
            };
            Ok(Details::Notes { hub })
        }
        Kind::Received | Kind::Funded => {
            let got = wallet.receipts()?.into_iter().find(|r| r.id == id);
            // Else one an extra code took.
            let got = match got {
                Some(got) => Some(got),
                None => (wallet.code_activity()?.into_iter())
                    .flat_map(|at| at.received)
                    .find(|r| r.id == id),
            };
            let hub = got.ok_or_else(unknown)?.hub;
            Ok(Details::Notes { hub })
        }
        Kind::Lightning => {
            let lock = wallet.locks()?.into_iter().find(|l| l.id == id);
            let lock = lock.ok_or_else(unknown)?;
            let via = lock.via.clone().ok_or_else(unknown)?;
            let (preimage, failure) = match &lock.state {
                licash_wallet::LockState::Paid(p) => (Some(hex::encode(p)), None),
                licash_wallet::LockState::Abandoned(why)
                | licash_wallet::LockState::Refused(why)
                | licash_wallet::LockState::Voided(why) => (None, Some(why.clone())),
                _ => (None, lock.failure.clone()),
            };
            // Only a provider's payment waits for its lock to expire.
            let under_way = matches!(
                lock.state,
                licash_wallet::LockState::Requested | licash_wallet::LockState::Locked
            );
            let refund_blocks = match under_way {
                true => (wallet.hubs()?.into_iter())
                    .find(|(url, _)| *url == lock.hub)
                    .map(|(_, info)| licash_wallet::refund_blocks(&info, lock.expiry)),
                false => None,
            };
            Ok(Details::Lightning {
                hub: lock.hub,
                invoice: via.invoice,
                preimage,
                failure,
                provider: via.provider,
                expiry: Some(lock.expiry),
                refund_blocks,
            })
        }
        Kind::Moved => {
            let deposit = wallet.deposits()?.into_iter().find(|d| d.hash == id);
            moved_details(wallet, deposit.ok_or_else(unknown)?)
        }
        Kind::Invoice => {
            let invoice = wallet.invoices()?.into_iter().find(|i| i.hash == id);
            let invoice = lightning_invoice(&invoice.ok_or_else(unknown)?, None);
            Ok(Details::Invoice {
                hub: invoice.hub,
                invoice: invoice.request,
                asks_msat: invoice.asks_msat,
                failure: invoice.reason,
            })
        }
        Kind::Payout => payout_details(wallet, &id, parts.tip),
        Kind::Swap => swap_details(wallet, &id),
        Kind::Contract => (parts.contract)(&id)?.ok_or_else(unknown),
        Kind::SentOnchain => {
            let txid: Txid = id.parse().map_err(|_| unknown())?;
            let sent = sending::made(wallet)?.into_iter().find(|s| s.txid == txid);
            let sent = sent.ok_or_else(unknown)?;
            Ok(Details::SentOnchain {
                to: sent.to,
                tx: Onchain {
                    txid: id,
                    fee: sent.fee,
                    height: sent.height,
                    confirmations: confirmations(sent.height, wallet.silent_next()?),
                },
            })
        }
        Kind::Onchain | Kind::Closed => {
            let outpoint: OutPoint = id.parse().map_err(|_| unknown())?;
            let mut coins = wallet.silent_coins()?.into_iter();
            let mut coin = coins.find(|c| c.outpoint == outpoint);
            // Sent whole to an address: spent by the send, never moving, and
            // its block as it was written down once the wallet lists it no
            // more.
            let send = sending::made(wallet)?;
            let send = send.into_iter().find(|s| s.coin.0 == outpoint);
            if let Some(c) = coin.as_mut().filter(|_| send.is_some()) {
                c.spending = None;
            }
            // Held for a challenge's fee: no transaction moves it.
            let aside = (parts.aside)()?;
            if let Some(c) = coin
                .as_mut()
                .filter(|c| c.spending.is_some_and(|by| aside.contains(&by)))
            {
                c.spending = None;
            }
            // Else the block the journal found it in: the coin a contract's
            // funding spent, which the wallet lists no more.
            let mut contract = false;
            let height = match (&coin, &send) {
                (Some(c), _) => Some(c.height),
                (None, Some(s)) => Some(s.coin.2),
                (None, None) => {
                    let found = funding_coins(wallet, &[(outpoint, 0)])?;
                    contract = !found.is_empty();
                    found.first().map(|(.., height)| *height)
                }
            };
            let tx = Onchain {
                txid: outpoint.txid.to_string(),
                fee: None,
                height,
                confirmations: confirmations(height, wallet.silent_next()?),
            };
            Ok(Details::Coin {
                tx,
                vout: outpoint.vout,
                change: coin.as_ref().is_some_and(|c| c.change),
                moving: coin.and_then(|c| c.spending).map(|t| t.to_string()),
                sent_by: send.map(|s| s.txid.to_string()),
                contract,
            })
        }
    }
}

/// A move's terms, and its payment: the wallet's own transaction paying
/// its address, unless its hub saw another pay it.
fn moved_details<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    deposit: licash_wallet::Deposit,
) -> Result<Details, LicashError> {
    let next = wallet.silent_next()?;
    let terms = deposit.terms.as_ref();
    // Checked against the network when the hub answered.
    let script = terms
        .and_then(|t| t.address.parse::<bitcoin::Address<_>>().ok())
        .map(|a| a.assume_checked().script_pubkey());
    let spends = match &script {
        Some(script) => wallet.silent_spends_paying(script)?,
        None => Vec::new(),
    };
    let funding = deposit.funding;
    let spend = spends
        .into_iter()
        .rev()
        .find(|s| funding.is_none_or(|(outpoint, _)| outpoint.txid == s.tx.compute_txid()));
    let payment = match (spend, funding) {
        (Some(spend), _) => {
            // Its hub may have seen it confirm before the wallet looked.
            let height = spend.height.or(funding.map(|(_, height)| height));
            Some(Onchain {
                txid: spend.tx.compute_txid().to_string(),
                fee: spend.fee,
                height,
                confirmations: confirmations(height, next),
            })
        }
        (None, Some((outpoint, height))) => Some(Onchain {
            txid: outpoint.txid.to_string(),
            fee: None,
            height: Some(height),
            confirmations: confirmations(Some(height), next),
        }),
        (None, None) => None,
    };
    let refund = match &deposit.state {
        DepositState::Refunded(txid) => Some(*txid),
        _ => None,
    };
    let came_back = match refund {
        Some(txid) => wallet
            .silent_coins()?
            .into_iter()
            .find(|c| c.outpoint.txid == txid)
            .map(|c| c.value),
        None => None,
    };
    // A payment made for notes never added is the wallet's again at the
    // deposit's timeout.
    let waiting = matches!(deposit.state, DepositState::Canceled(_)) && payment.is_some();
    let refund_blocks = match (waiting, terms.map(|t| t.timeout), next) {
        (true, Some(timeout), Some(next)) => Some(timeout.saturating_sub(next)),
        _ => None,
    };
    let waiting = wallet.deposit_waiting(&deposit.hash).is_some();
    Ok(Details::Moved {
        pays: terms.map(|t| t.pays),
        address: terms.map(|t| t.address.clone()),
        fund_by: terms.map(|t| t.fund_by),
        timeout: terms.map(|t| t.timeout),
        hub: deposit.hub,
        hash: deposit.hash,
        provider: deposit.provider,
        payment,
        depth: None,
        refund: refund.map(|txid| txid.to_string()),
        came_back,
        refund_blocks,
        waiting,
    })
}

/// The payouts, as lines of the history.
fn payout_activities<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<Activity>, LicashError> {
    let locks = wallet.locks()?;
    let fee = |p: &licash_wallet::Payout| {
        let lock = p
            .lock
            .as_ref()
            .and_then(|id| locks.iter().find(|l| &l.id == id));
        lock.map_or(Msat::ZERO, |l| l.fee)
    };
    Ok(wallet
        .payouts()?
        .iter()
        .map(|p| payout_activity(p, fee(p)))
        .collect())
}

/// More of the payout of `hash`, `tip` the chain's height as last seen.
fn payout_details<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hash: &str,
    tip: u32,
) -> Result<Details, LicashError> {
    let payout = wallet.payouts()?.into_iter().find(|p| p.hash == hash);
    let payout =
        payout.ok_or_else(|| LicashError::invalid(format!("nothing in the history is {hash}")))?;
    let failure = match &payout.state {
        PayoutState::Failed(why) => Some(why.clone()),
        _ => None,
    };
    let locks = wallet.locks()?;
    let lock = payout.lock.as_ref();
    let lock_fee = lock
        .and_then(|id| locks.iter().find(|l| &l.id == id))
        .map_or(Msat::ZERO, |l| l.fee);
    Ok(Details::Payout {
        hub: payout.from,
        provider: payout.provider,
        address: payout.address,
        coin: payout.funding.map(|o| o.txid.to_string()),
        claim: payout.claim.map(|t| t.to_string()),
        failure,
        progress: payout_steps(wallet.payout_progress(hash)?, tip),
        provider_fee_msat: payout.fee.msat(),
        claim_fee: payout.settlement.map_or(payout.budget, |s| s.fee),
        lock_fee_msat: lock_fee.msat(),
        quoted_amount: payout.amount,
        quoted_claim_fee: payout.budget,
        settlement_known: payout.settlement.is_some(),
    })
}

/// The steps of `progress`, `tip` the chain's height as last seen.
fn payout_steps(progress: PayoutProgress, tip: u32) -> PayoutSteps {
    let (lock, lock_expiry) = match progress.lock {
        Some((state, expiry)) => {
            let step = match state {
                licash_wallet::LockState::Requested => LockStep::Requested,
                licash_wallet::LockState::Locked => LockStep::Locked,
                licash_wallet::LockState::Paid(_) => LockStep::Paid,
                licash_wallet::LockState::Refunded => LockStep::Refunded,
                licash_wallet::LockState::Abandoned(_) => LockStep::Abandoned,
                licash_wallet::LockState::Refused(_) => LockStep::Refused,
                licash_wallet::LockState::Voided(_) => LockStep::Voided,
                // A state of a later library: under way still.
                _ => LockStep::Requested,
            };
            (Some(step), Some(expiry))
        }
        None => (None, None),
    };
    PayoutSteps {
        lock,
        lock_expiry,
        timeout: progress.timeout,
        claim_by: progress.claim_by,
        coin: progress.coin.map(|t| t.to_string()),
        coin_height: progress.coin_height,
        claim: progress.claim.map(|t| t.to_string()),
        claim_height: progress.claim_height,
        depth: progress.depth,
        tip,
    }
}

/// The line of the history of `payout`: what the address gets, and what
/// it costs on top, `lock_fee` the hub's; nothing once it failed, its
/// notes back once its lock expires.
pub fn payout_activity(payout: &licash_wallet::Payout, lock_fee: Msat) -> Activity {
    let fee = crate::onchain(payout.settlement.map_or(payout.budget, |s| s.fee))
        .saturating_add(payout.fee)
        .saturating_add(lock_fee);
    let (state, detail, fee) = match &payout.state {
        PayoutState::Done => (State::Done, payout.address.clone(), fee),
        PayoutState::Failed(why) => (State::Failed, why.clone(), Msat::ZERO),
        _ => (State::Pending, payout.address.clone(), fee),
    };
    Activity {
        id: payout.hash.clone(),
        kind: Kind::Payout,
        state,
        amount_msat: onchain_msat(payout.settlement.map_or(payout.amount, |s| s.amount)),
        fee_msat: fee.msat(),
        detail,
        at: Some(payout.created_at),
        memo: None,
        from: None,
        code: None,
        to: None,
    }
}

/// The moves between the wallet's hubs, as lines of the history.
fn swap_activities<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<Activity>, LicashError> {
    let locks = wallet.locks()?;
    let fee = |s: &Swap| {
        let lock = s
            .lock
            .as_ref()
            .and_then(|id| locks.iter().find(|l| &l.id == id));
        lock.map_or(Msat::ZERO, |l| l.fee)
    };
    Ok(wallet
        .swaps()?
        .iter()
        .map(|s| swap_activity(s, fee(s)))
        .collect())
}

/// More of the move of `hash`.
fn swap_details<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hash: &str,
) -> Result<Details, LicashError> {
    let swap = wallet.swaps()?.into_iter().find(|s| s.hash == hash);
    let swap =
        swap.ok_or_else(|| LicashError::invalid(format!("nothing in the history is {hash}")))?;
    let failure = match &swap.state {
        SwapState::Failed(why) => Some(why.clone()),
        _ => None,
    };
    let locks = wallet.locks()?;
    let lock = (swap.lock.as_ref()).and_then(|id| locks.iter().find(|l| &l.id == id));
    let lock_fee = lock.map_or(Msat::ZERO, |l| l.fee);
    Ok(Details::Swap {
        from: swap.from,
        to: swap.to,
        provider: swap.provider,
        lock: swap.lock,
        theirs: swap.theirs,
        failure,
        provider_fee_msat: swap.fee.msat(),
        lock_fee_msat: lock_fee.msat(),
        expiry: lock.map(|l| l.expiry),
    })
}

/// The line of the history of `swap`: what reaches the other hub, and
/// what it costs on top, `lock_fee` the hub's; nothing once it failed, its
/// notes back once its lock expires.
pub fn swap_activity(swap: &Swap, lock_fee: Msat) -> Activity {
    let (state, detail) = match &swap.state {
        SwapState::Done => (State::Done, swap.to.clone()),
        SwapState::Failed(why) => (State::Failed, why.clone()),
        _ => (State::Pending, swap.to.clone()),
    };
    let fee = match state {
        State::Failed => Msat::ZERO,
        _ => swap.fee.saturating_add(lock_fee),
    };
    Activity {
        id: swap.hash.clone(),
        kind: Kind::Swap,
        state,
        amount_msat: swap.amount.msat(),
        fee_msat: fee.msat(),
        detail,
        at: Some(swap.created_at),
        memo: None,
        from: None,
        code: None,
        to: None,
    }
}

/// The receipts among `history`'s lines that are the notes a contract's hub
/// issued the wallet of the coin it funded the contract with: its funded
/// part, back as notes. Of `funded`, each contract whose notes were
/// received, as its hub, what she funded and when it began. Nothing the
/// wallet keeps says which receipt it is, so each contract takes the
/// earliest after it began that is of its hub and of exactly its amount
/// (in sat), none twice.
pub fn issued_receipts<'a>(
    history: &[Activity],
    funded: impl IntoIterator<Item = (&'a str, u64, i64)>,
) -> HashSet<String> {
    let mut taken = HashSet::new();
    for (hub, amount, began) in funded.into_iter().filter(|(_, amount, _)| *amount > 0) {
        let hub = hub.trim_end_matches('/');
        let found = history
            .iter()
            .filter(|a| a.kind == Kind::Received && a.state == State::Done)
            .filter(|a| a.amount_msat == onchain_msat(amount))
            .filter(|a| a.detail.trim_end_matches('/') == hub)
            .filter(|a| a.at.is_some_and(|at| at >= began))
            .filter(|a| !taken.contains(&a.id))
            .min_by_key(|a| a.at);
        if let Some(found) = found {
            taken.insert(found.id.clone());
        }
    }
    taken
}

/// What a bearer note made here shows as: [`Kind::Bearer`] says which, its
/// state where it stands, and its detail the note's id, or `taken back`, or
/// why it failed.
fn bearer_state(bearer: &Bearer) -> (State, String) {
    match bearer.state {
        BearerState::Failed => (State::Failed, bearer.reason.clone().unwrap_or_default()),
        BearerState::Taken if bearer.made => (State::Done, BEARER_TAKEN_BACK.into()),
        BearerState::Taken | BearerState::Claimed => (State::Done, bearer.id.clone()),
        _ => (State::Pending, bearer.id.clone()),
    }
}

/// `line`, the receipt of a sweep of `bearer`, marked as one (made here and
/// recovered, or taken from someone) and told as a payment is: the note's
/// amount, and what taking it cost as the fee, so that the amount less the
/// fee is what reached the balance.
pub fn swept_activity(mut line: Activity, bearer: &Bearer) -> Activity {
    let memo = if bearer.made {
        BEARER_TAKEN_BACK_MEMO
    } else {
        BEARER_MEMO
    };
    let face = bearer.amount.msat().max(line.amount_msat);
    line.fee_msat = face - line.amount_msat;
    line.amount_msat = face;
    line.memo = Some(memo.into());
    line
}

/// The line of the history of `received`, saying what its `note` says.
pub fn received_activity(
    received: &licash_wallet::Received,
    note: Option<&PaymentNote>,
) -> Activity {
    let from = note.and_then(|n| n.from.clone()).map(|licash| PaymentCode {
        address: None,
        amount: None,
        silent: None,
        licash: Some(licash),
        reference: None,
        memo: None,
    });
    Activity {
        id: received.id.clone(),
        kind: Kind::Received,
        state: State::Done,
        amount_msat: received.amount.msat(),
        fee_msat: 0,
        detail: received.hub.clone(),
        at: Some(received.received_at),
        memo: note.and_then(|n| n.text.clone()),
        from: from.map(|code| code.to_string()),
        code: None,
        to: None,
    }
}

/// The line of the history of `lock`, paying `invoice`: what the invoice
/// asks, and the fee: the provider's and the hub's, on
/// top once paid, or while under way; the hub's refund fee once refunded;
/// none if given up. A provider's payment that failed is under way until
/// its lock expires, and says so.
pub fn lightning_activity(lock: &licash_wallet::Lock, invoice: &str) -> Activity {
    use licash_wallet::LockState;
    let payable = licash_wallet::Payable::read(invoice).ok();
    let asked = payable.as_ref().map_or(lock.amount, |p| p.amount);
    let asked = asked.min(lock.amount);
    let expected = lock.amount - asked + lock.fee;
    let (state, detail, fee) = match &lock.state {
        LockState::Paid(_) => (
            State::Done,
            lock.hub.clone(),
            lock.cost.map_or(expected, |c| c.saturating_sub(asked)),
        ),
        LockState::Refunded => (
            State::Failed,
            lock.failure.clone().unwrap_or_else(|| "refunded".into()),
            lock.cost.unwrap_or_default(),
        ),
        LockState::Abandoned(why) | LockState::Refused(why) => {
            (State::Failed, why.clone(), Msat::ZERO)
        }
        LockState::Voided(why) => (State::Failed, why.clone(), lock.cost.unwrap_or_default()),
        LockState::Locked if lock.via.is_some() && lock.failure.is_some() => (
            State::Pending,
            format!(
                "not paid ({}): back after block {}",
                lock.failure.as_deref().unwrap_or_default(),
                lock.expiry
            ),
            expected,
        ),
        _ => (State::Pending, lock.hub.clone(), expected),
    };
    Activity {
        id: lock.id.clone(),
        kind: Kind::Lightning,
        state,
        amount_msat: asked.msat(),
        fee_msat: fee.msat(),
        detail,
        at: Some(lock.created_at),
        memo: payable.and_then(|p| p.description),
        from: None,
        code: None,
        to: lock.via.as_ref().and_then(|v| v.lightning_address.clone()),
    }
}

/// An invoice the wallet asked for, as it stands; `waiting`, why its hub
/// is yet to answer, if it is.
pub fn lightning_invoice(
    invoice: &licash_wallet::Invoice,
    waiting: Option<String>,
) -> LightningInvoice {
    use licash_wallet::InvoiceState;
    let (state, reason) = match &invoice.state {
        InvoiceState::Received => (State::Done, None),
        InvoiceState::Canceled(why) => (State::Failed, Some(why.clone())),
        _ => (State::Pending, waiting),
    };
    let request = invoice.request.clone();
    let asks = request.as_deref().map(licash_wallet::Payable::read);
    LightningInvoice {
        hash: invoice.hash.clone(),
        hub: invoice.hub.clone(),
        amount_msat: invoice.amount.msat(),
        asks_msat: asks.and_then(Result::ok).map(|p| p.amount.msat()),
        request,
        state,
        reason,
    }
}

/// The line of the history of an invoice paid to the wallet: its notes,
/// when they came, and no fee, which the payer pays.
pub fn invoice_activity(invoice: &licash_wallet::Invoice) -> Activity {
    let shown = lightning_invoice(invoice, None);
    Activity {
        id: shown.hash,
        kind: Kind::Invoice,
        state: shown.state,
        amount_msat: shown.amount_msat,
        fee_msat: 0,
        detail: shown.reason.unwrap_or(shown.hub),
        at: Some(invoice.received_at.unwrap_or(invoice.created_at)),
        memo: invoice.memo.clone(),
        from: None,
        code: None,
        to: None,
    }
}

/// The blocks confirming a transaction in block `height`, the wallet
/// having looked in those before `next`.
pub fn confirmations(height: Option<u32>, next: Option<u32>) -> u32 {
    match (height, next) {
        (Some(height), Some(next)) => next.saturating_sub(height).max(1),
        (Some(_), None) => 1,
        (None, _) => 0,
    }
}

/// The line of the history of a move of Bitcoin to notes.
pub fn moved_activity(deposit: &licash_wallet::Deposit) -> Activity {
    let (state, detail) = match &deposit.state {
        DepositState::Received => (State::Done, deposit.hub.clone()),
        DepositState::Canceled(why) if deposit.funding.is_some() => {
            (State::Failed, format!("refund due: {why}"))
        }
        DepositState::Canceled(why) => (State::Failed, why.clone()),
        DepositState::Refunded(txid) => (State::Failed, format!("refunded in {txid}")),
        _ => (State::Pending, deposit.hub.clone()),
    };
    let pays = deposit.terms.as_ref().map_or(deposit.amount, |t| t.pays);
    Activity {
        id: deposit.hash.clone(),
        kind: Kind::Moved,
        state,
        amount_msat: onchain_msat(deposit.amount),
        fee_msat: onchain_msat(pays.saturating_sub(deposit.amount)),
        detail,
        at: Some(deposit.created_at),
        memo: None,
        from: None,
        code: None,
        to: None,
    }
}

/// The lines of the history of the payments taken at the extra codes of
/// `activity`, and the ids of the payments they paid on to the wallet, not
/// shown themselves.
pub fn code_lines(activity: &[CodeActivity]) -> (Vec<Activity>, HashSet<String>) {
    let swept = activity.iter().flat_map(|at| at.swept.iter());
    let swept = swept.map(|s| s.id.clone()).collect();
    (activity.iter().flat_map(lines).collect(), swept)
}

/// The lines of the payments taken at the code of `at`: each paid on to
/// the wallet with those taken before it and not yet paid on, the fee of
/// paying them on said with the last of them; pending until the payment
/// on is done.
fn lines(at: &CodeActivity) -> Vec<Activity> {
    let mut received: Vec<_> = at.received.iter().collect();
    received.sort_by_key(|r| r.received_at);
    let mut swept: Vec<_> = at.swept.iter().collect();
    swept.sort_by_key(|s| s.created_at);
    let mut lines = Vec::new();
    let mut taken = received.into_iter().peekable();
    for sweep in swept {
        let mut group = Vec::new();
        while let Some(r) = taken.next_if(|r| r.received_at <= sweep.created_at) {
            group.push(r);
        }
        let done = sweep.state == licash_wallet::State::Done;
        let last = group.len().saturating_sub(1);
        for (i, r) in group.into_iter().enumerate() {
            let fee = if i == last { sweep.fee } else { Msat::ZERO };
            lines.push(line(at, r, fee, done));
        }
    }
    lines.extend(taken.map(|r| line(at, r, Msat::ZERO, false)));
    lines
}

fn line(at: &CodeActivity, received: &licash_wallet::Received, fee: Msat, done: bool) -> Activity {
    let note = at.notes.get(&received.id);
    let from = note.and_then(|n| n.from.clone()).map(|licash| {
        licash_wallet::PaymentCode {
            address: None,
            amount: None,
            silent: None,
            licash: Some(licash),
            reference: None,
            memo: None,
        }
        .to_string()
    });
    Activity {
        id: received.id.clone(),
        kind: Kind::Received,
        state: if done { State::Done } else { State::Pending },
        amount_msat: received.amount.msat(),
        fee_msat: fee.msat(),
        detail: received.hub.clone(),
        at: Some(received.received_at),
        memo: note.and_then(|n| n.text.clone()),
        from,
        code: Some(at.code.label.clone()),
        to: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_higher_claim_fee_reduces_the_recorded_payout_without_changing_the_total() {
        let txid = "34".repeat(32).parse().unwrap();
        let mut payout = licash_wallet::Payout {
            hash: "56".repeat(32),
            provider: "provider".into(),
            from: "hub".into(),
            address: "address".into(),
            amount: 10_000,
            budget: 930,
            fee: Msat::sats(51),
            lock: None,
            funding: None,
            claim: Some(txid),
            settlement: None,
            state: PayoutState::Done,
            created_at: 1,
        };
        let activity = |p: &licash_wallet::Payout| payout_activity(p, Msat::from_msat(1_100));
        let quoted = activity(&payout);
        assert_eq!(quoted.amount_msat, 10_000_000);
        payout.settlement = Some(licash_wallet::PayoutSettlement {
            txid,
            amount: 330,
            fee: 10_600,
            miner_fee: 10_800,
        });
        let paid = activity(&payout);
        assert_eq!(paid.amount_msat, 330_000);
        assert_eq!(paid.fee_msat, 10_652_100);
        assert_eq!(
            paid.amount_msat + paid.fee_msat,
            quoted.amount_msat + quoted.fee_msat
        );
    }

    #[test]
    fn a_bridge_top_up_is_named_not_shown_with_the_key_of_its_account() {
        let note = licash_api::bridge::deposit_note(&"ab".repeat(32));
        assert_eq!(sent_memo(note), BRIDGE_TOP_UP_MEMO);
        assert_eq!(sent_memo("for the rent".into()), "for the rent");
        assert_eq!(
            sent_memo("licash bridge deposited".into()),
            "licash bridge deposited"
        );
    }

    #[test]
    fn a_donation_to_a_bridge_is_a_line_of_what_was_given_by_its_state_with_no_fee() {
        let line = |state| {
            bridge_dust_activity(BridgeDust {
                id: "ab".repeat(32),
                url: "https://bridge.example".into(),
                amount: Msat::from_msat(800),
                created_at: 7,
                state,
            })
        };
        for (dust, shown) in [
            (DustState::Pending, State::Pending),
            (DustState::Done, State::Done),
            (DustState::Failed, State::Failed),
        ] {
            let line = line(dust);
            assert_eq!(line.state, shown);
            assert_eq!(line.kind, Kind::DustDonation);
            assert_eq!(
                (line.amount_msat, line.fee_msat, line.at),
                (800, 0, Some(7))
            );
            assert_eq!(line.detail, "https://bridge.example");
            assert_eq!(line.id, "ab".repeat(32));
        }
    }
}
